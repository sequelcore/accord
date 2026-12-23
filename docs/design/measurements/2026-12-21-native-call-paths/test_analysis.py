"""Tests of how the runs are analyzed and checked, on made-up times.

    python3 -m unittest test_analysis
"""
import contextlib
import importlib.util
import io
from pathlib import Path
import tempfile
import unittest

import analyze

# The first experiment's `run.py`, which this one imports, has the same name.
found = importlib.util.spec_from_file_location("call_paths", Path(__file__).with_name("run.py"))
run = importlib.util.module_from_spec(found)
found.loader.exec_module(run)

HEADER = "suite,allocator,workload,size,repeats,block,{},attempt,busy,place,layout,dispatch,nanoseconds\n"
WAYS = ("inline", "indirect", "inline-again")


class Files(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def file(self, rows, column="pad", name="run.csv"):
        path = self.folder / name
        path.write_text(HEADER.format(column) + "".join(",".join(map(str, row)) + "\n" for row in rows), encoding="utf-8")
        return str(path)

    @staticmethod
    def rows(suite, blocks, tree=lambda block, way: 100, workload="hits", size=4):
        return [(suite, "system", workload, size, 1, block, run.PADS[block % 5], 0, 0, 0, layout, way,
                 100 if layout == "split" else tree(block, way))
                for block in range(blocks) for layout in run.LAYOUTS for way in WAYS]


class Placement(Files):
    def test_archived_replay_has_one_placement(self):
        _, placements = analyze.read(self.file(self.rows("rational", 10)))
        self.assertEqual(set(placements.values()), {0})

    def test_archived_native_suites_have_five(self):
        _, placements = analyze.read(self.file(self.rows("isolation", 10)))
        self.assertEqual(set(placements.values()), set(run.PADS))

    def test_new_runs_name_the_placement_they_used(self):
        _, placements = analyze.read(self.file(self.rows("rational", 10), "placement"))
        self.assertEqual(set(placements.values()), set(run.PADS))

    def test_one_placement_draws_blocks(self):
        cells, placements = analyze.read(self.file(self.rows("rational", 10)))
        (cell, blocks), = cells.items()
        groups = analyze.by_placement(cell, blocks, placements, ("tree", "inline"), ("split", "inline"))
        self.assertEqual([len(group) for group in groups], [10])


class Reports(Files):
    def report(self, *failed, tree=lambda block, way: 50 if way == "indirect" else 200):
        paths = [self.file(self.rows("operations", 10, tree, "keys", 2048), name=f"{k}.csv") for k in (1, 2)]
        with contextlib.redirect_stdout(io.StringIO()) as out:
            analyze.report(paths, failed)
        return out.getvalue()

    def test_a_reversal_counts(self):
        self.assertIn("- operations, system, inline/indirect: 1", self.report())

    def test_a_workload_that_failed_scaling_does_not(self):
        text = self.report("keys/2048")
        self.assertNotIn("inline/indirect: 1", text)
        main, apart = text.split("## Set apart")
        self.assertNotIn("| keys |", main)
        self.assertIn("| keys |", apart)

    def test_a_misspelled_failure_is_refused(self):
        with self.assertRaises(SystemExit):
            self.report("keys/2084")


class Scaling(unittest.TestCase):
    """Times at half, all and twice the repeats."""

    def test_work_in_proportion_passes(self):
        self.assertEqual(run.growth((113, 226, 449)), "grows")

    def test_a_fixed_cost_fails_and_is_named(self):
        # The first is Windows' split arrays in `small` at 2,048 entries.
        self.assertEqual(run.growth((37.4, 59.0, 102.2)), "fixed cost")
        self.assertEqual(run.growth((100, 110, 130)), "fixed cost")

    def test_a_removed_loop_fails(self):
        self.assertEqual(run.growth((5, 5, 5)), "no growth")
        self.assertEqual(run.growth((5, 4.9, 5.1)), "no growth")

    def test_work_done_once_fails(self):
        self.assertEqual(run.growth((5, 6, 6.1)), "no growth")

    def test_growth_faster_than_the_repeats_passes(self):
        self.assertEqual(run.growth((10, 40, 160)), "grows")

    def test_the_threshold_is_the_protocols(self):
        self.assertEqual(run.growth((10, 16, 28)), "fixed cost")
        self.assertEqual(run.growth((10, 16.1, 28.3)), "grows")


class Counting(unittest.TestCase):
    def test_counted_runs_ask_for_every_key_as_often(self):
        for name, size, n in run.COUNTED:
            if name in ("replace", "hits", "misses"):
                self.assertEqual((n >= size, n % size), (True, 0), (name, size))


if __name__ == "__main__":
    unittest.main()
