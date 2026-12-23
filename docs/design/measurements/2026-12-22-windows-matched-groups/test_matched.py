"""Tests of the rules on made-up times. The verdict on growth is the first
check's, which has tests of its own.

    python3 test_matched.py
"""
from pathlib import Path
import random
import tempfile
import unittest
from unittest import mock

import matched

BLOCKS = matched.BLOCKS


def row(**changed):
    whole = dict(allocator="system", workload="keys", size="2048", layout="split", dispatch="inline", block="0", placement="0",
                 attempt="0", busy="3", place="0", role="grow", repeats="8000000", nanoseconds="5000000", faults="100", cpu_ms="5",
                 group_ms="100")
    return {**whole, **{k: str(v) for k, v in changed.items()}}


def grown(time, cells=None, blocks=BLOCKS):
    """Rows of a check in which `share` of the configuration's repeats take
    `time(layout, share)` milliseconds."""
    rows = []
    for allocator, (name, size), layout, way in matched.configurations(cells or {("keys", 2048)}):
        n = matched.repeats(allocator, (name, size), layout)
        for block in range(blocks):
            for k in (n // 2, n, 2 * n):
                noise = 1 + 0.004 * ((7 * block + k) % 5 - 2)
                rows.append(row(allocator=allocator, workload=name, size=size, layout=layout, dispatch=way, block=block,
                                repeats=k, nanoseconds=int(time(layout, k / n) * noise * 1e6)))
    return rows


def timed(ratio, again=1.0, noise=0.004, blocks=matched.TIMED):
    """Rows of a timing run whose tree takes `ratio` times as long a repeat."""
    rows, draw = [], random.Random(1)
    for block in range(blocks):
        for layout, scale in (("split", 1.0), ("tree", ratio)):
            n = matched.repeats("system", ("keys", 2048), layout)
            for role, extra in (("first", 1.0), ("again", again)):
                shift = 1 + draw.uniform(-2, 2) * noise
                rows.append(row(layout=layout, role=role, block=block, repeats=n, nanoseconds=int(n * 10 * scale * extra * shift)))
    return rows


class Limits(unittest.TestCase):
    def test_the_limits_are_the_first_checks(self):
        self.assertEqual((matched.scaling.LOWER, matched.scaling.UPPER, matched.scaling.BUSY, matched.scaling.LEAST),
                         (1.9, 2.1, 25, 1_000_000))
        self.assertGreaterEqual(BLOCKS, 15)
        # Every code offset has as many blocks as another.
        self.assertEqual(BLOCKS % 5, 0)
        self.assertEqual(matched.TIMED % 5, 0)

    def test_every_count_can_be_passed(self):
        for allocator, cell, layout, _ in matched.configurations():
            n = matched.repeats(allocator, cell, layout)
            for k in (n // 2, n, 2 * n):
                self.assertEqual(n % 2, 0)
                self.assertTrue(k < 1000 or k % 1000 == 0, (cell, k))
                # Windows takes 32,767 characters.
                self.assertLess(max(k // 1000, cell[1]), 30000)

    def test_replaced_values_stay_where_the_program_and_the_model_agree(self):
        # `replace` stores the number of each repeat, and `mixed` in the
        # program gives 0 for a value above 1,000,002. The model has no such
        # limit.
        for allocator, (name, size), layout, _ in matched.configurations():
            if name == "replace":
                self.assertLessEqual(2 * matched.repeats(allocator, (name, size), layout), 1_000_002)

    def test_every_workload_is_in_one_set_of_four(self):
        self.assertEqual(sorted(cell for cells in matched.SETS.values() for cell in cells), sorted(matched.REPEATS))
        self.assertEqual({len(cells) for cells in matched.SETS.values()}, {4})

    def test_the_configurations_are_every_layout_call_and_allocator(self):
        found = list(matched.configurations({("small", 256)}))
        self.assertEqual(len(found), 12)
        self.assertEqual(len(set(found)), 12)


class Checks(unittest.TestCase):
    def verdict(self, rows):
        return matched.accepted_cells(matched.verdicts(rows, {("keys", 2048)}))

    def test_work_in_proportion_is_accepted_under_both_allocators(self):
        self.assertEqual(self.verdict(grown(lambda layout, share: 80 * share)), {("system", ("keys", 2048)), ("mimalloc", ("keys", 2048))})

    def test_a_hoisted_loop_is_not_accepted(self):
        self.assertEqual(self.verdict(grown(lambda layout, share: 80)), set())

    def test_growth_faster_than_the_repeats_is_not_accepted(self):
        self.assertEqual(self.verdict(grown(lambda layout, share: 80 * share ** 2)), set())

    def test_one_layout_that_fails_sets_its_workload_apart(self):
        rows = grown(lambda layout, share: 80 * share + (50 if layout == "split" else 0))
        self.assertEqual(self.verdict(rows), set())

    def test_a_missing_block_is_not_filled_in(self):
        whole = grown(lambda layout, share: 80 * share)
        short = [r for r in whole if not (r["allocator"] == "system" and r["dispatch"] == "callback" and r["block"] == "7")]
        self.assertEqual(self.verdict(short), {("mimalloc", ("keys", 2048))})

    def test_the_last_attempt_of_each_group_counts_and_a_busy_one_never(self):
        rows = grown(lambda layout, share: 80 * share)
        one = [r for r in rows if r["block"] == "0" and r["layout"] == "split" and r["dispatch"] == "inline" and r["allocator"] == "system"]
        busy = [{**r, "busy": "60", "nanoseconds": "1"} for r in one]
        for r in one:
            r["attempt"] = "1"
        self.assertEqual(len(self.verdict(busy + rows)), 2)
        # A group whose every attempt was busy has no block.
        for r in one:
            r["busy"] = "25"
        self.assertEqual(self.verdict(busy + rows), {("mimalloc", ("keys", 2048))})


class Ratios(unittest.TestCase):
    cell = ("system", ("keys", 2048), "inline")

    def found(self, *runs):
        return matched.compared([matched.pairs(rows) for rows in runs])[self.cell]

    def test_a_ratio_is_of_the_time_a_repeat_takes(self):
        found = self.found(timed(1.5), timed(1.5))
        self.assertAlmostEqual(found["ratios"][0][0], 1.5, delta=0.02)
        self.assertEqual(found["verdict"], "split faster")
        self.assertEqual(self.found(timed(0.7), timed(0.7))["verdict"], "tree faster")

    def test_an_interval_that_holds_one_settles_nothing(self):
        self.assertEqual(self.found(timed(1.0), timed(1.0))["verdict"], "undecided")

    def test_runs_that_disagree_settle_nothing(self):
        self.assertEqual(self.found(timed(1.5), timed(0.7))["verdict"], "undecided")

    def test_identical_programs_that_differ_make_it_unusable(self):
        self.assertEqual(self.found(timed(1.5), timed(1.5, again=1.08))["verdict"], "unusable")

    def test_identical_programs_too_noisy_to_compare_make_it_unusable(self):
        self.assertEqual(self.found(timed(1.5), timed(1.5, noise=0.08))["verdict"], "unusable")

    def test_a_missing_block_makes_it_incomplete(self):
        self.assertEqual(self.found(timed(1.5), timed(1.5, blocks=matched.TIMED - 1))["verdict"], "incomplete")


class Faults(unittest.TestCase):
    def test_faults_of_the_start_are_taken_away(self):
        # 1,000 faults to start, 3 for each repeat after the first.
        counts = {k: 1000 + 3 * (k - 1) for k in (1, 40, 80, 160)}
        self.assertEqual(matched.per_repeat(counts), {40: 3, 80: 3, 160: 3})

    def test_faults_in_steps_show(self):
        counts = {1: 1000, 40: 1000, 80: 9000}
        self.assertEqual(matched.per_repeat(counts)[40], 0)
        self.assertGreater(matched.per_repeat(counts)[80], 100)


class Load(unittest.TestCase):
    def test_a_group_is_rejected_by_a_reading_that_ends_after_it(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "load.txt"
            path.write_text("3\n4\n", encoding="ascii")
            quiet = matched.Readings(path)
            start = quiet.end()

            def later(_):
                with open(path, "a", encoding="ascii") as file:
                    file.write("40\n")

            with open(path, "a", encoding="ascii") as file:
                file.write("5\n")
            with mock.patch("time.sleep", later):
                self.assertEqual(matched.busiest(quiet, start), 40)

    def test_a_run_ends_when_the_readings_do(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "load.txt"
            path.write_text("3\n", encoding="ascii")
            quiet = matched.Readings(path)
            quiet.SILENT = 0.2
            with self.assertRaises(SystemExit):
                quiet.lines(quiet.end(), 1)

    def test_waiting_for_a_quiet_machine_ends_with_the_time(self):
        class Busy:
            START = 15

            def end(self):
                return 0

            def lines(self, start, least):
                return [90] * least

        with self.assertRaises(matched.OutOfTime):
            matched.settle(Busy(), matched.time.monotonic() + 0.05)


class Attempts(unittest.TestCase):
    """The groups a run keeps, with made-up samples and load."""

    def ran(self, loads):
        key = ("system", ("small", 2048), "split", "inline")
        loads = iter(loads)
        with tempfile.TemporaryDirectory() as folder:
            load = Path(folder) / "load.txt"
            load.write_text("1\n", encoding="ascii")
            out = Path(folder) / "out.csv"
            with (mock.patch.object(matched, "sample", lambda *_: (5_000_000, b"right", 100, 5.0)),
                  mock.patch.object(matched, "settle", lambda *_: None),
                  mock.patch.object(matched, "busiest", lambda *_: next(loads)), mock.patch.object(matched.calls, "pinned"),
                  mock.patch.object(matched.calls, "workload", lambda *_: "right"), mock.patch("builtins.print")):
                runner = matched.Runner(Path(folder), out, "1", load)
                runner.run(2, [key], lambda _: [("grow", "split", "inline", k) for k in (40, 80, 160)])
            return matched.read(out), runner.given_up, key

    def test_every_attempt_is_written_and_a_busy_group_runs_again(self):
        rows, given_up, _ = self.ran([25, 24, 3])
        self.assertEqual([(r["block"], r["attempt"], r["busy"]) for r in rows[::3]], [("0", "0", "25"), ("0", "1", "24"), ("1", "0", "3")])
        self.assertEqual(given_up, set())

    def test_twenty_busy_attempts_end_one_configuration(self):
        rows, given_up, key = self.ran([99] * 20)
        self.assertEqual(len(rows), 60)
        self.assertEqual(given_up, {key})


if __name__ == "__main__":
    unittest.main()
