"""Checks on Windows, in short groups, that the time of the `operations`
workloads grows with their repeats, and compares the layouts where it does,
as protocol.md says.

    python3 matched.py faults <built> <new csv>
    python3 matched.py load   <built> <load file>
    python3 matched.py check  <built> <new csv> <seed> <load file> targets|short|long
    python3 matched.py judge  <csv>...
    python3 matched.py time   <built> <new csv> <seed> <load file> <check csv>...
    python3 matched.py report <run 1.csv> <run 2.csv>

`built` is what `run.py build` of the call-path experiment makes, and `load
file` what its `run.py load` writes meanwhile. The folders of that experiment,
the one before it and the first check must be beside this one. Nothing of
theirs is changed. A CSV ending in `.gz` is read compressed.
"""
import collections
import csv
import ctypes
import importlib.util
import os
from pathlib import Path
import random
import statistics
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent


def beside(name, path):
    found = importlib.util.spec_from_file_location(name, HERE.parent / path)
    module = importlib.util.module_from_spec(found)
    found.loader.exec_module(module)
    return module


scaling = beside("scaling", "2026-12-22-windows-scaling/scaling.py")
calls = scaling.calls()
ALLOCATORS, LAYOUTS, WAYS = scaling.ALLOCATORS, scaling.LAYOUTS, scaling.WAYS

# The repeats timed, by allocator and layout: split arrays, then the tree.
REPEATS = {
    ("small", 2048): {"system": (80, 80), "mimalloc": (40, 40)},
    ("keys", 2048): {"system": (12000000, 10000), "mimalloc": (12000000, 10000)},
    ("small", 256): {"system": (400, 400), "mimalloc": (4000, 2000)},
    ("duos", 2048): {"system": (4, 24), "mimalloc": (4, 40)},
    ("small", 4): {"system": (200000, 200000), "mimalloc": (400000, 400000)},
    ("small", 32): {"system": (20000, 10000), "mimalloc": (40000, 40000)},
    ("replace", 32): {"system": (500000, 400000), "mimalloc": (500000, 500000)},
    ("replace", 256): {"system": (500000, 200000), "mimalloc": (500000, 500000)},
    ("replace", 2048): {"system": (200000, 100000), "mimalloc": (200000, 400000)},
    ("duos", 256): {"system": (120, 300), "mimalloc": (200, 400)},
    ("apart", 2048): {"system": (10000, 4000), "mimalloc": (10000, 4000)},
    ("shared", 2048): {"system": (40000, 400000), "mimalloc": (40000, 400000)},
}
TARGETS = {("small", 2048), ("keys", 2048), ("small", 256), ("duos", 2048)}
# Four workloads a set, which fit its budget.
SHORT = {("small", 4), ("small", 32), ("replace", 32), ("replace", 256)}
SETS = {"targets": TARGETS, "short": SHORT, "long": set(REPEATS) - TARGETS - SHORT}
BLOCKS, TIMED = 20, 20
ATTEMPTS = 20
# Seconds a set or a run may take, waiting for a quiet machine included.
BUDGET = 60 * 60
# How far two runs of one executable may differ, the call-path experiment's.
BAND = (0.95, 1.05)
HEADER = ("allocator,workload,size,layout,dispatch,block,placement,attempt,busy,place,role,repeats,nanoseconds,faults,cpu_ms,"
          "group_ms").split(",")


def repeats(allocator, cell, layout):
    return REPEATS[cell][allocator][LAYOUTS.index(layout)]


def configurations(cells=None):
    for allocator in ALLOCATORS:
        for cell in REPEATS if cells is None else sorted(cells):
            for layout in LAYOUTS:
                for way in WAYS:
                    yield allocator, cell, layout, way


def sample(args, report, env):
    """The nanoseconds between a program's marks, its output, the page faults
    of its whole process and the milliseconds of processor it used."""
    report.unlink(missing_ok=True)
    process = subprocess.Popen([str(a) for a in args], env={**os.environ, **env, "ACCORD_PROBE_OUT": str(report)},
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, creationflags=subprocess.HIGH_PRIORITY_CLASS)
    said, wrong = process.communicate()
    if process.returncode or wrong:
        sys.exit(f"{args[0]}: {process.returncode} {wrong[:300]}")
    handle = ctypes.c_void_p(int(process._handle))
    # PROCESS_MEMORY_COUNTERS: its own size, the faults, then sizes.
    counters = (ctypes.c_uint32 * 18)()
    times = [ctypes.c_uint64() for _ in range(4)]
    if not (ctypes.windll.psapi.GetProcessMemoryInfo(handle, counters, ctypes.sizeof(counters))
            and ctypes.windll.kernel32.GetProcessTimes(handle, *map(ctypes.byref, times))):
        sys.exit("no counters")
    marks = [int(line.split(" ")[2]) for line in report.read_text().splitlines() if line.startswith("mark ")]
    return marks[1] - marks[0], said, counters[1], (times[2].value + times[3].value) / 10_000


class Readings(calls.Quiet):
    """The load readings, which must keep coming. Without this a run would
    wait for ever once `load` ends."""
    SILENT = 10

    def lines(self, start, least):
        size, seen = self.end(), time.monotonic()
        while True:
            with open(self.path, encoding="ascii") as file:
                file.seek(start)
                found = [int(line) for line in file.read().split("\n")[:-1]]
            if len(found) >= least:
                return found
            if self.end() != size:
                size, seen = self.end(), time.monotonic()
            elif time.monotonic() - seen > self.SILENT:
                sys.exit("the load readings stopped")
            time.sleep(0.1)


def busiest(quiet, start):
    """The highest reading that overlaps a group begun at `start` and ended
    just now. The reading under way holds the group's last moments."""
    quiet.lines(quiet.end(), 1)
    return max(quiet.lines(start, 1))


class OutOfTime(Exception):
    pass


def settle(quiet, deadline):
    """Waits until a second and a half has passed below the limit to start,
    unless the time for the whole run ends first."""
    while time.monotonic() < deadline:
        if max(quiet.lines(quiet.end(), 6)) < quiet.START:
            return
    raise OutOfTime


class Runner:
    """Runs groups of samples on a quiet machine and writes every attempt."""

    def __init__(self, built, out, seed, load):
        self.built, self.out, self.draw = built, out, random.Random(int(seed))
        self.quiet, self.wanted = Readings(load), {}
        self.report, self.given_up, self.again = out.with_suffix(".report"), set(), 0
        calls.pinned()

    def group(self, file, key, block, samples, deadline):
        """Runs `samples` of a role, layout, call and repeats, in random order,
        again if a reading reached the limit, at most `ATTEMPTS` times. `key`
        names what then stays without this block."""
        allocator, (name, size) = key[:2]
        pad = calls.PADS[block % len(calls.PADS)]
        for attempt in range(ATTEMPTS):
            settle(self.quiet, deadline)
            start, begun, rows = self.quiet.end(), time.perf_counter(), []
            for place, (role, layout, way, k) in enumerate(self.draw.sample(samples, len(samples))):
                env = {"ACCORD_PROBE_FILL": "x" * self.draw.randrange(4096)}
                args = calls.command(self.built, None, "workloads", allocator, (name, size, k), layout, way, pad)
                taken, said, faults, used = sample(args, self.report, env)
                if said != self.wanted[name, size, k]:
                    sys.exit(f"wrong output: {name} {size} {k} {layout} {way}")
                rows.append((layout, way, place, role, k, taken, faults, used))
            lasted, busy = (time.perf_counter() - begun) * 1000, busiest(self.quiet, start)
            for layout, way, place, role, k, taken, faults, used in rows:
                file.write(f"{allocator},{name},{size},{layout},{way},{block},{pad},{attempt},{busy},{place},{role},{k},{taken},{faults},"
                           f"{used:.0f},{lasted:.0f}\n")
            file.flush()
            if busy < scaling.BUSY:
                return
            self.again += 1
        self.given_up.add(key)

    def run(self, blocks, keys, samples):
        """`samples(key)` for each key in each block, within the budget."""
        # The expected output is worked out before any group, since that
        # keeps a processor busy, for half a second in `keys`.
        for key in keys:
            for _, _, _, k in samples(key):
                self.wanted.setdefault((*key[1], k), str(calls.workload(*key[1], k)).encode())
        begun = time.monotonic()
        deadline = begun + BUDGET
        with open(self.out, "x", encoding="utf-8", newline="\n") as file:
            file.write(",".join(HEADER) + "\n")
            block = 0
            try:
                for block in range(blocks):
                    for key in self.draw.sample(keys, len(keys)):
                        if key not in self.given_up:
                            self.group(file, key, block, samples(key), deadline)
            except OutOfTime:
                print(f"stopped in block {block}: out of time")
        self.report.unlink(missing_ok=True)
        print(f"{(time.monotonic() - begun) / 60:.0f} minutes, {self.again} groups run again; given up: {sorted(self.given_up) or 'none'}")


def check(built, out, seed, load, which):
    keys = list(configurations(SETS[which]))

    def samples(key):
        allocator, cell, layout, way = key
        n = repeats(allocator, cell, layout)
        return [("grow", layout, way, k) for k in scaling.counts(n)]

    Runner(built, out, seed, load).run(BLOCKS, keys, samples)


def read(*paths):
    rows = []
    for path in paths:
        with scaling.opened(path) as file:
            rows += csv.DictReader(file)
    return rows


def quiet_rows(rows, key):
    """The rows of the last attempt of each group, when it was quiet."""
    last = {}
    for row in rows:
        last[key(row)] = max(last.get(key(row), 0), int(row["attempt"]))
    return [row for row in rows if int(row["attempt"]) == last[key(row)] and int(row["busy"]) < scaling.BUSY]


def configuration(row):
    return row["allocator"], (row["workload"], int(row["size"])), row["layout"], row["dispatch"]


def verdicts(rows, cells):
    """The first check's verdict on each configuration, from its last quiet
    attempts, with the growths it rests on."""
    found = collections.defaultdict(lambda: collections.defaultdict(dict))
    for row in quiet_rows(rows, lambda r: (configuration(r), r["block"])):
        found[configuration(row)][int(row["block"])][int(row["repeats"])] = int(row["nanoseconds"])
    return {key: scaling.judged(found[key], repeats(key[0], key[1], key[2]), BLOCKS) for key in configurations(cells)}


def accepted_cells(found):
    """The allocator and workload pairs whose every layout and call passed."""
    cells = {key[:2] for key in found}
    return {cell for cell in cells if all(verdict == "passes" for key, (verdict, _) in found.items() if key[:2] == cell)}


def judge(*paths):
    rows = read(*paths)
    seen = {(row["workload"], int(row["size"])) for row in rows}
    found = verdicts(rows, seen)
    faults = collections.defaultdict(list)
    for row in quiet_rows(rows, lambda r: (configuration(r), r["block"])):
        faults[configuration(row), int(row["repeats"])].append(int(row["faults"]))
    print("| Allocator | Workload | Layout | Call | Repeats | Half to all | All to twice | Page faults at half, all and twice | Verdict |")
    print("| --- | --- | --- | --- | ---: | ---: | ---: | ---: | --- |")
    for key, (verdict, growths) in found.items():
        allocator, (name, size), layout, way = key
        n = repeats(allocator, (name, size), layout)
        shown = [f"{m:.3f} ({low:.3f}–{high:.3f})" for m, low, high in growths] or ["", ""]
        counted = ", ".join(f"{statistics.median(faults[key, k] or [0]):,.0f}" for k in scaling.counts(n))
        print(f"| {allocator} | {name} {size} | {layout} | {way} | {n:,} | {shown[0]} | {shown[1]} | {counted} | {verdict} |")
    passed = accepted_cells(found)
    print()
    for allocator, (name, size) in dict.fromkeys(key[:2] for key in found):
        print(f"- {name} {size}, {allocator}: {'accepted' if (allocator, (name, size)) in passed else 'not accepted'}")


def compare(built, out, seed, load, *checked):
    """Times the layouts of each workload that was accepted, in groups of
    both layouts with one call, each executable twice."""
    rows = read(*checked)
    passed = accepted_cells(verdicts(rows, {(row["workload"], int(row["size"])) for row in rows}))
    if not passed:
        sys.exit("no workload was accepted, so nothing is timed")
    keys = [(*cell, way) for cell in sorted(passed) for way in WAYS]

    def samples(key):
        allocator, cell, way = key
        return [(role, layout, way, repeats(allocator, cell, layout)) for layout in LAYOUTS for role in ("first", "again")]

    Runner(built, out, seed, load).run(TIMED, keys, samples)


def pairs(rows):
    """Nanoseconds a repeat takes, by workload and call, block, layout and
    role."""
    def key(row):
        return row["allocator"], (row["workload"], int(row["size"])), row["dispatch"]

    found = collections.defaultdict(lambda: collections.defaultdict(dict))
    for row in quiet_rows(rows, lambda r: (key(r), r["block"])):
        found[key(row)][int(row["block"])][row["layout"], row["role"]] = int(row["nanoseconds"]) / int(row["repeats"])
    return found


def ratio(blocks, over, under):
    """The median over blocks of one time over another, with its interval, as
    the first check takes a growth."""
    return scaling.growth({b: {0: times[under], 1: times[over]} for b, times in blocks.items()}, "ratio", 0, 1)


def compared(runs):
    found = {}
    for key in dict.fromkeys(key for run in runs for key in run):
        blocks = [run.get(key, {}) for run in runs]
        if any(set(b) != set(range(TIMED)) or any(len(times) != 4 for times in b.values()) for b in blocks):
            found[key] = {"ratios": [], "same": [], "verdict": "incomplete"}
            continue
        ratios = [ratio(b, ("tree", "first"), ("split", "first")) for b in blocks]
        same = [ratio(b, (layout, "again"), (layout, "first")) for b in blocks for layout in LAYOUTS]
        if any(low < BAND[0] or high > BAND[1] for _, low, high in same):
            verdict = "unusable"
        elif all(low > 1 for _, low, _ in ratios):
            verdict = "split faster"
        elif all(high < 1 for _, _, high in ratios):
            verdict = "tree faster"
        else:
            verdict = "undecided"
        found[key] = {"ratios": ratios, "same": same, "verdict": verdict}
    return found


def report(*paths):
    print("| Allocator | Workload | Call | Tree/split, run 1 | Run 2 | Same file twice, widest | Verdict |")
    print("| --- | --- | --- | ---: | ---: | ---: | --- |")
    for (allocator, (name, size), way), found in compared([pairs(read(path)) for path in paths]).items():
        shown = [f"{m:.2f} ({low:.2f}–{high:.2f})" for m, low, high in found["ratios"]] or ["", ""]
        same = found["same"]
        widest = f"{min(low for _, low, _ in same):.2f}–{max(high for _, _, high in same):.2f}" if same else ""
        print(f"| {allocator} | {name} {size} | {way} | {shown[0]} | {shown[1]} | {widest} | {found['verdict']} |")


def per_repeat(counts):
    """The faults each repeat after the first adds, from the counts of whole
    processes. That of one repeat holds the start's."""
    return {k: (count - counts[1]) / (k - 1) for k, count in counts.items() if k > 1}


def faults(built, out):
    """Counts page faults, which another program's load doesn't change, at one
    repeat and at powers of two around the timed ones."""
    calls.pinned()
    probe = out.with_suffix(".report")
    with open(out, "x", encoding="utf-8", newline="\n") as file:
        file.write("allocator,workload,size,layout,dispatch,run,repeats,faults\n")
        for allocator, cell, layout, way in configurations(TARGETS):
            n = repeats(allocator, cell, layout)
            sweep = [1] + [k for k in (n // 4, n // 2, n, 2 * n, 4 * n) if k > 1 and (k < 1000 or k % 1000 == 0) and k < 30_000_000]
            for run in range(3):
                for k in sweep:
                    args = calls.command(built, None, "workloads", allocator, (*cell, k), layout, way, 0)
                    file.write(f"{allocator},{cell[0]},{cell[1]},{layout},{way},{run},{k},{sample(args, probe, {})[2]}\n")
    probe.unlink(missing_ok=True)
    counted = collections.defaultdict(lambda: collections.defaultdict(list))
    for row in read(out):
        counted[configuration(row)][int(row["repeats"])].append(int(row["faults"]))
    print("| Allocator | Workload | Layout | Call | One repeat | Each repeat more, up to so many repeats |\n| --- | --- | --- | --- | ---: | --- |")
    for (allocator, (name, size), layout, way), counts in counted.items():
        middle = {k: statistics.median(v) for k, v in counts.items()}
        each = ", ".join(f"{found:,.4g} at {k:,}" for k, found in per_repeat(middle).items())
        print(f"| {allocator} | {name} {size} | {layout} | {way} | {middle[1]:,.0f} | {each} |")


def load(built, readings):
    """How much of the machine's load is this harness: the readings with
    nothing running, and in groups, with what the samples used themselves."""
    calls.pinned()
    quiet, probe = Readings(readings), readings.with_suffix(".report")
    start = quiet.end()
    idle = quiet.lines(start, 80)
    print(f"nothing running: median {statistics.median(idle)}%, highest {max(idle)}% of {len(idle)} readings")
    for allocator, cell, layout, way in [(a, c, l, "inline") for a in ALLOCATORS for c in sorted(TARGETS) for l in LAYOUTS]:
        n, start, begun, used, harness = repeats(allocator, cell, layout), quiet.end(), time.perf_counter(), 0, time.process_time()
        for _ in range(6):
            for k in scaling.counts(n):
                used += sample(calls.command(built, None, "workloads", allocator, (*cell, k), layout, way, 0), probe, {})[3]
        lasted = (time.perf_counter() - begun) * 1000
        found = quiet.lines(start, 1)
        share = 100 / os.cpu_count() / lasted
        print(f"{allocator} {cell[0]} {cell[1]} {layout}: median {statistics.median(found)}%, highest {max(found)}% of {len(found)}; samples "
              f"{used * share:.0f}%, harness {(time.process_time() - harness) * 1000 * share:.1f}%; a group {lasted / 6:.0f} ms")
    probe.unlink(missing_ok=True)


def main():
    what, *rest = sys.argv[1:] or [""]
    paths = [p if p in SETS or p.isdigit() else Path(p).absolute() for p in rest]
    known = {"faults": faults, "load": load, "check": check, "judge": judge, "time": compare, "report": report}
    if what not in known:
        sys.exit(__doc__)
    known[what](*paths)


if __name__ == "__main__":
    main()
