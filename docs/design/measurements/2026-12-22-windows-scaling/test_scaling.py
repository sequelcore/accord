"""Tests of the scaling verdict on made-up times.

    python3 test_scaling.py
"""
import unittest

import scaling

N = 1000


def samples(time, noise=0.004):
    """Fifteen blocks of a configuration whose `k` repeats take `time(k)`."""
    return {block: {k: int(time(k) * (1 + noise * ((7 * block + k // 500) % 5 - 2)))
                    for k in (N // 2, N, 2 * N)} for block in range(15)}


def verdict(time, **more):
    return scaling.judged(samples(time, **more), N)[0]


class Verdicts(unittest.TestCase):
    def test_work_in_proportion_passes(self):
        self.assertEqual(verdict(lambda k: 50_000 * k), "passes")

    def test_a_small_fixed_cost_passes(self):
        # 2% of the timed run.
        self.assertEqual(verdict(lambda k: 1_000_000 + 50_000 * k), "passes")

    def test_a_large_fixed_cost_fails(self):
        self.assertEqual(verdict(lambda k: 10_000_000 + 50_000 * k), "fails")

    def test_a_removed_loop_fails(self):
        self.assertEqual(verdict(lambda k: 50_000_000), "fails")

    def test_work_done_once_fails(self):
        self.assertEqual(verdict(lambda k: 50_000_000 + 10 * k), "fails")

    def test_growth_faster_than_the_repeats_fails(self):
        # The first check had no upper bound, and passes all three.
        self.assertEqual(verdict(lambda k: 50 * k * k), "fails")
        self.assertEqual(verdict(lambda k: 50_000 * k + (15_000_000 if k >= N else 0)), "fails")
        self.assertEqual(verdict(lambda k: 50_000 * k + (30_000_000 if k > N else 0)), "fails")

    def test_a_late_fall_fails(self):
        self.assertEqual(verdict(lambda k: 50_000 * min(k, N)), "fails")

    def test_times_too_short_for_the_clock_fail(self):
        self.assertEqual(verdict(lambda k: 50 * k), "fails")

    def test_noise_that_hides_the_answer_is_undecided(self):
        self.assertEqual(verdict(lambda k: 50_000 * k, noise=0.06), "undecided")

    def test_growth_at_the_limit_is_undecided(self):
        # Twice the repeats take 1.9 times as long, the lower limit.
        self.assertEqual(verdict(lambda k: (k / N) ** 0.926 * 5e7), "undecided")

    def test_a_missing_block_or_count_is_refused(self):
        whole = samples(lambda k: 50_000 * k)
        short = {block: times for block, times in whole.items() if block}
        self.assertEqual(scaling.judged(short, N)[0], "incomplete")
        del whole[3][N]
        self.assertEqual(scaling.judged(whole, N)[0], "incomplete")


class Cells(unittest.TestCase):
    ways = scaling.CONFIGURATIONS

    def test_one_configuration_that_does_not_pass_sets_the_cell_apart(self):
        for bad in ("fails", "undecided", "incomplete"):
            for one in self.ways:
                self.assertFalse(scaling.accepted({way: "passes" for way in self.ways} | {one: bad}))

    def test_a_configuration_that_did_not_run_sets_the_cell_apart(self):
        self.assertTrue(scaling.accepted({way: "passes" for way in self.ways}))
        self.assertFalse(scaling.accepted({way: "passes" for way in self.ways[1:]}))
        self.assertFalse(scaling.accepted({}))


class Files(unittest.TestCase):
    def rows(self, **changed):
        row = dict(allocator="system", workload="keys", size="2048", repeats=str(N), block="0", placement="0",
                   attempt="0", busy="3", place="0", layout="split", dispatch="inline", nanoseconds="5")
        return [row, {**row, **changed}]

    def test_the_last_quiet_attempt_is_used(self):
        rows = self.rows(attempt="1", nanoseconds="7")
        rows[0]["busy"] = "90"
        self.assertEqual(scaling.gathered(rows)["system", "keys", 2048]["split", "inline"], {0: {N: 7}})

    def test_an_attempt_on_a_busy_machine_is_never_used(self):
        with self.assertRaises(ValueError):
            scaling.gathered(self.rows(attempt="1", busy="25"))

    def test_each_layout_keeps_its_own_last_attempt(self):
        rows = self.rows(layout="tree", attempt="2")
        found = scaling.gathered(rows)["system", "keys", 2048]
        self.assertEqual(set(found), {("split", "inline"), ("tree", "inline")})

    def test_a_sample_given_twice_is_refused(self):
        with self.assertRaises(ValueError):
            scaling.gathered(self.rows())


if __name__ == "__main__":
    unittest.main()
