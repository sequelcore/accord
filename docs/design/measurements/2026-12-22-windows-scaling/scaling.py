"""Checks that the time of the workloads set apart on Windows grows with their
repeats, and times again those that pass, as protocol.md says.

    python3 scaling.py idle  <load file>
    python3 scaling.py check <built> <new csv> <seed> <load file> [others]
    python3 scaling.py judge <csv> [others]
    python3 scaling.py time  <built> <check csv> <new csv> <seed> <load file>
    python3 scaling.py report <run 1.csv> <run 2.csv>

`built` is what `run.py build` of the call-path experiment makes, and `load
file` what its `run.py load` writes meanwhile. Both experiments' folders must
be beside this one. Nothing of theirs is changed. `judge` exits 1 when a
workload stays set apart, and `time` leaves it out. `others` names the
workloads that weren't set apart, at the repeats they were timed with.
"""
import collections
import csv
import gzip
import importlib.util
import math
from pathlib import Path
import random
import statistics
import sys

CALLS = Path(__file__).resolve().parent.parent / "2026-12-21-native-call-paths"

ALLOCATORS = ("system", "mimalloc")
LAYOUTS = ("split", "tree")
WAYS = ("inline", "indirect", "callback")
# The workloads set apart, with the repeats that are timed in each layout.
APART = {("small", 2048): {"split": 640, "tree": 640}, ("keys", 2048): {"split": 3200000, "tree": 20000}}
# The rest of the `operations` suite, as it was timed. In `versions` the
# history grows, so its time isn't proportional and it has no verdict here.
OTHERS = {(name, size): dict.fromkeys(LAYOUTS, n) for name, size, n in (
    ("small", 4, 100000), ("small", 32, 10000), ("small", 256, 1000), ("replace", 32, 200000), ("replace", 256, 200000),
    ("replace", 2048, 40000), ("duos", 256, 200), ("duos", 2048, 10), ("apart", 2048, 5000), ("shared", 2048, 50000))}
SETS = {"apart": (APART, 15), "others": (OTHERS, 5)}
TIMED = 20
# Twice the repeats must take twice as long, within what a fixed cost of 5%
# of the timed run would change.
LOWER, UPPER = 1.9, 2.1
# Nanoseconds the least repeats must take: 10,000 ticks of the clock.
LEAST = 1_000_000
BUSY = 25
DRAWS = 1000
CONFIGURATIONS = tuple((layout, way) for layout in LAYOUTS for way in WAYS)


def counts(n):
    return n // 2, n, 2 * n


def growth(samples, n, few, many):
    """The median over blocks of the time of `many` repeats over that of
    `few`, with a 95% interval that draws code offsets and then blocks."""
    offsets = collections.defaultdict(list)
    for block, times in samples.items():
        offsets[block % 5].append(math.log(times[many] / times[few]))
    groups = list(offsets.values())
    draw = random.Random(f"{n} {few} {many}")
    medians = []
    for _ in range(DRAWS):
        values = []
        for _ in groups:
            group = draw.choice(groups)
            values += draw.choices(group, k=len(group))
        medians.append(statistics.median(values))
    medians.sort()
    middle = statistics.median([v for group in groups for v in group])
    return tuple(math.exp(v) for v in (middle, medians[int(0.025 * DRAWS)], medians[int(0.975 * DRAWS) - 1]))


def judged(samples, n, blocks=15):
    """The verdict on one configuration's times, by block and repeats, and
    the two ratios it rests on."""
    if set(samples) != set(range(blocks)) or any(set(times) != set(counts(n)) for times in samples.values()):
        return "incomplete", []
    half, whole, twice = counts(n)
    found = [growth(samples, n, half, whole), growth(samples, n, whole, twice)]
    if statistics.median(times[half] for times in samples.values()) < LEAST:
        return "fails", found
    if any(high < LOWER or low > UPPER for _, low, high in found):
        return "fails", found
    if all(LOWER < low and high < UPPER for _, low, high in found):
        return "passes", found
    return "undecided", found


def accepted(verdicts):
    """Whether a workload's times may be compared under one allocator: every
    layout and way of calling ran and passed."""
    return all(verdicts.get(way) == "passes" for way in CONFIGURATIONS)


def gathered(rows):
    """Nanoseconds by cell, configuration, block and repeats, from the last
    attempt of each group, which must have seen a quiet machine."""
    def group_of(row):
        return row["allocator"], row["workload"], row["size"], row["block"], row["layout"]

    last = {}
    for row in rows:
        last[group_of(row)] = max(last.get(group_of(row), 0), int(row["attempt"]))
    found = collections.defaultdict(lambda: collections.defaultdict(lambda: collections.defaultdict(dict)))
    for row in rows:
        if int(row["attempt"]) != last[group_of(row)]:
            continue
        if int(row["busy"]) >= BUSY:
            raise ValueError(f"the machine was busy: {row}")
        times = found[row["allocator"], row["workload"], int(row["size"])][row["layout"], row["dispatch"]][int(row["block"])]
        if int(row["repeats"]) in times:
            raise ValueError(f"a sample given twice: {row}")
        times[int(row["repeats"])] = int(row["nanoseconds"])
    return found


def opened(path):
    return gzip.open(path, "rt", encoding="utf-8") if path.suffix == ".gz" else open(path, encoding="utf-8")


def verdicts_of(path, which):
    cells, blocks = SETS[which]
    with opened(path) as file:
        found = gathered(list(csv.DictReader(file)))
    return {(allocator, *cell): {(layout, way): judged(found[allocator, *cell][layout, way], repeats[layout], blocks)
                                 for layout, way in CONFIGURATIONS}
            for allocator in ALLOCATORS for cell, repeats in cells.items()}


def kept(ways):
    return accepted({way: verdict for way, (verdict, _) in ways.items()})


def judge(path, which="apart"):
    """Prints each verdict. Whether every workload passed."""
    cells = verdicts_of(path, which)
    print("| Allocator | Workload | Layout | Call | Half to all | All to twice | Verdict |")
    print("| --- | --- | --- | --- | ---: | ---: | --- |")
    for (allocator, name, size), ways in cells.items():
        for (layout, way), (verdict, ratios) in ways.items():
            shown = [f"{m:.3f} ({low:.3f}–{high:.3f})" for m, low, high in ratios] or ["", ""]
            print(f"| {allocator} | {name} {size} | {layout} | {way} | {shown[0]} | {shown[1]} | {verdict} |")
    print()
    for (allocator, name, size), ways in cells.items():
        print(f"- {name} {size}, {allocator}: {'accepted' if kept(ways) else 'not accepted'}")
    return all(map(kept, cells.values()))


def calls():
    """The call-path experiment's harness."""
    found = importlib.util.spec_from_file_location("call_paths", CALLS / "run.py")
    run = importlib.util.module_from_spec(found)
    found.loader.exec_module(run)
    return run


def idle(load):
    """Whether the machine was quiet for the last two minutes."""
    readings = [int(line) for line in load.read_text(encoding="ascii").split("\n")[:-1]][-480:]
    share = sum(r < 15 for r in readings) / max(1, len(readings))
    print(f"{len(readings)} readings, median {statistics.median(readings or [100])}%, {share:.0%} below 15%")
    return len(readings) == 480 and share >= 0.9


def sampled(run, built, out, draw, quiet, groups):
    """Runs each group of samples of one block, given as its allocator, cell,
    block and list of layouts, calls and repeats, in random order. A group in
    which the machine turned busy runs again. Every attempt is written."""
    report, again = out.with_suffix(".report"), 0
    header = "allocator,workload,size,repeats,block,placement,attempt,busy,place,layout,dispatch,nanoseconds\n"
    with open(out, "x", encoding="utf-8", newline="\n") as file:
        file.write(header)
        for allocator, (name, size), block, samples in groups:
            pad = run.PADS[block % len(run.PADS)]
            for attempt in range(20):
                quiet.wait()
                start, rows = quiet.end(), []
                for place, (layout, way, k) in enumerate(draw.sample(samples, len(samples))):
                    env = {"ACCORD_PROBE_FILL": "x" * draw.randrange(4096)}
                    args = run.command(built, None, "workloads", allocator, (name, size, k), layout, way, pad)
                    taken, said = run.sampled(args, report, env)
                    if said != str(run.workload(name, size, k)).encode():
                        sys.exit(f"wrong output: {name} {size} {k} {layout} {way}")
                    rows.append((k, place, layout, way, taken))
                busy = max(quiet.lines(start, 1))
                for k, place, layout, way, taken in rows:
                    file.write(f"{allocator},{name},{size},{k},{block},{pad},{attempt},{busy},{place},{layout},{way},{taken}\n")
                file.flush()
                if busy < BUSY:
                    break
                again += 1
            else:
                sys.exit("the machine never stayed quiet")
    report.unlink(missing_ok=True)
    print(f"{again} groups run again")


def check(built, out, seed, load, which="apart"):
    run, draw = calls(), random.Random(int(seed))
    run.pinned()
    cells, blocks = SETS[which]
    groups = []
    for block in range(blocks):
        found = [(allocator, cell, block, [(layout, way, k) for way in WAYS for k in counts(repeats[layout])])
                 for allocator in ALLOCATORS for cell, repeats in cells.items() for layout in LAYOUTS]
        groups += draw.sample(found, len(found))
    sampled(run, built, out, draw, run.Quiet(load), groups)


def time(built, checked, out, seed, load):
    """Times what passed, with one executable of each layout twice."""
    passed = [cell for cell, ways in verdicts_of(checked, "apart").items() if kept(ways)]
    if not passed:
        sys.exit("no workload passed the check, so nothing is timed")
    run, draw = calls(), random.Random(int(seed))
    run.pinned()
    groups = []
    for block in range(TIMED):
        found = [(allocator, (name, size), block, [(layout, way, APART[name, size][layout]) for layout in LAYOUTS for way in run.SHORT])
                 for allocator, name, size in passed]
        groups += draw.sample(found, len(found))
    sampled(run, built, out, draw, run.Quiet(load), groups)


def report(*paths):
    """The call-path experiment's tables, of the time each repeat takes."""
    sys.path.insert(0, str(CALLS))
    import analyze
    runs = []
    for path in paths:
        cells = collections.defaultdict(lambda: collections.defaultdict(dict))
        placements = {}
        with opened(path) as file:
            rows = list(csv.DictReader(file))
        placed = {int(row["block"]): int(row["placement"]) for row in rows}
        for (allocator, name, size), ways in gathered(rows).items():
            # As many repeats as split arrays make, in both layouts.
            common = APART[name, size]["split"]
            for way, blocks in ways.items():
                if set(blocks) != set(range(TIMED)):
                    sys.exit(f"blocks are missing: {allocator} {name} {size} {way}")
                for block, times in blocks.items():
                    (repeats, taken), = times.items()
                    cells["operations", allocator, name, str(size)][block][way] = taken * common / repeats
                    placements["operations", block] = placed[block]
        runs.append((cells, placements))
    verdicts = collections.Counter()
    for allocator in ALLOCATORS:
        inside = [cell for cell in runs[0][0] if cell[1] == allocator]
        if inside:
            print(f"\n### {allocator} allocator\n")
            analyze.table(runs, inside, verdicts)
    print("\nReversals in both runs, in usable workloads:", dict(verdicts) or "none")


def main():
    what, *rest = sys.argv[1:]
    which = [p for p in rest if p in SETS]
    seeds = [p for p in rest if p.isdigit()]
    paths = [Path(p).absolute() for p in rest if p not in which + seeds]
    if what == "idle":
        sys.exit(not idle(*paths))
    if what == "judge":
        try:
            sys.exit(not judge(*paths, *which))
        except ValueError as why:
            sys.exit(f"incomplete, so nothing is accepted: {why}")
    if what == "check":
        built, out, load = paths
        check(built, out, *seeds, load, *which)
    elif what == "time":
        built, checked, out, load = paths
        time(built, checked, out, *seeds, load)
    elif what == "report":
        report(*paths)
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
