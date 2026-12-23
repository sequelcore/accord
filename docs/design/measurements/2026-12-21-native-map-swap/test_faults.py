"""Tests of what counts as catching a planted fault.

    python3 -m unittest test_faults
"""
import unittest

import model
from run import FAULTS, FREED, OVERFLOW, SINGLE, Seen, counted_repeats, passed, unlike

BY_NAME = {fault.name: fault for fault in FAULTS}
_, HISTORY = model.history("rows", 0, 250, 64)
HELD = "held step 2: a value counts 2, 1 values and 0 variables hold it"
FREE = "held step 2: a value counts 1, 2 values and 0 variables hold it"


def lost(history):
    """The history with one entry gone from the last map written."""
    head, _, last = history.rstrip("\n").rpartition("#")
    size, _, entries = last.partition(" ")
    return f"{head}#{int(size) - 1} {entries.partition(';')[2]}\n"


def ended(program, words):
    return f"{program}.accord: the native runtime stopped: {words}\n"


def sanitized(kind):
    return f"==1==ERROR: AddressSanitizer: {kind}0x602000000010 at pc 0x5\n"


# How each fault looks when its own check finds it.
CAUGHT = {
    "wrong-operand": Seen(0, "FT\n", "", []),
    "reversed-effects": Seen(0, model.EFFECTS_REVERSED, "", []),
    "no-guard": Seen(1, "", sanitized(OVERFLOW), []),
    "lost-child": Seen(0, lost(HISTORY), "", ["step 1 alive 2"]),
    "extra-retain": Seen(4, HISTORY, ended("histories", "values never freed: 3"), [HELD]),
    "held-until-exit": Seen(0, HISTORY, "", [HELD]),
    "missing-retain": Seen(1, HISTORY[:43], sanitized(FREED), []),
    "nested-leak": Seen(4, model.OWNERSHIP, ended("ownership", "values never freed: 5"), [HELD]),
    "borrowed-key": Seen(1, "", sanitized(FREED), []),
    "reversed-order": Seen(0, model.OPERATIONS_REVERSED, "", []),
    "shared-skip": Seen(0, SINGLE["shapes"].replace("TTFFFTTTFFF", "TTFFFTTTFTF"), "", []),
    "no-balance": Seen(0, SINGLE["shapes"], "", ["structure step 9: 0 against 3"]),
}


def want(fault):
    return HISTORY if fault.program == "histories" else SINGLE.get(fault.program, "")


class Caught(unittest.TestCase):
    def check(self, name, seen):
        fault = BY_NAME[name]
        return unlike(fault, "split", seen, want(fault))

    def test_every_fault_has_its_own_failure(self):
        self.assertEqual(set(CAUGHT), set(BY_NAME))
        for name, seen in CAUGHT.items():
            with self.subTest(name):
                self.assertEqual(self.check(name, seen), "")
                self.assertTrue(all(passed(check, seen, want(BY_NAME[name])) for check in BY_NAME[name].passes.split()))

    def test_nothing_else_counts(self):
        others = {
            "a right run": lambda fault: Seen(0, want(fault), "", []),
            "no end": lambda fault: Seen("no end", "", "", ["no report"]),
            "a crash": lambda fault: Seen(-11, "", "", ["no report"]),
            "a crash on Windows": lambda fault: Seen(0xC0000005, "", "", ["no report"]),
            "a crash after the output": lambda fault: Seen(-11, want(fault), "", CAUGHT[fault.name].report),
            "another stop": lambda fault: Seen(
                4, CAUGHT[fault.name].stdout, ended(fault.program, "the memory ran out"), CAUGHT[fault.name].report),
            "another output": lambda fault: Seen(0, "something else\n", "", []),
            "no output": lambda fault: Seen(0, "", "", []),
            "another report": lambda fault: Seen(1, "", sanitized("stack-overflow on address "), []),
            "a leak report": lambda fault: Seen(1, "", "ERROR: LeakSanitizer: detected memory leaks\n", []),
            "no observer": lambda fault: CAUGHT[fault.name]._replace(report=["no report"]) if fault.check != "sanitizer"
            else Seen(0, "", "", ["no report"]),
        }
        for name, fault in BY_NAME.items():
            for what, other in others.items():
                with self.subTest(name, seen=what):
                    self.assertNotEqual(self.check(name, other(fault)), "")

    def test_a_count_below_its_holders_is_no_leak(self):
        for name in ("extra-retain", "held-until-exit", "nested-leak"):
            self.assertIn("counts 1, 2 values", self.check(name, CAUGHT[name]._replace(report=[HELD, FREE])))

    def test_wrong_output_before_a_sanitizer_report(self):
        self.assertNotEqual(self.check("missing-retain", CAUGHT["missing-retain"]._replace(stdout="#9 ")), "")

    def test_a_read_through_null_is_not_any_crash(self):
        def reported(name, layout, where):
            words = f"==1==ERROR: AddressSanitizer: {where} (pc 0x5 bp 0x7)\n"
            return unlike(BY_NAME[name], layout, Seen(1, "", words, []), "")

        for system in ("SEGV", "access-violation"):
            for layout in ("split", "tree"):
                self.assertEqual(reported("no-guard", layout, f"{system} on unknown address 0x000000000000"), "")
                self.assertNotEqual(reported("no-guard", layout, f"{system} on unknown address 0x7ffe00000010"), "")
                self.assertNotEqual(reported("missing-retain", layout, f"{system} on unknown address 0x000000000000"), "")

    def test_a_lost_entry_is_not_a_changed_one(self):
        self.assertFalse(model.lost("#2 1,a,;2,b,;\n", "#2 1,a,;2,c,;\n"))
        self.assertFalse(model.lost("#2 1,a,;2,b,;\n", "#2 1,a,;\n"))
        self.assertTrue(model.lost("#2 1,a,;2,b,;\n", "#1 1,a,;\n"))


class Counting(unittest.TestCase):
    def test_counted_runs_ask_for_every_key_as_often(self):
        for size in (4, 32, 256, 2048):
            for name in ("replace", "hits", "misses"):
                n = counted_repeats(name, size)
                self.assertEqual((n >= max(size, 100), n % size), (True, 0))


if __name__ == "__main__":
    unittest.main()
