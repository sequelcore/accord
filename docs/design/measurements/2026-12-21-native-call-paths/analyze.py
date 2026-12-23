"""The ratios protocol.md asks for, from the two runs of `run.py time`.

    python3 analyze.py <run 1.csv> <run 2.csv> [<workload>/<size>...]
    python3 analyze.py bytes <memory.csv>

Each ratio pairs two configurations of one workload within a block, so it
uses one code offset and nearly one moment. A figure is the median of the
blocks' ratios, with a 95% bootstrap interval that draws code offsets first
and then blocks. A suite with one offset draws only blocks. Both runs are
always shown, never pooled. In the notes, `unusable` marks a workload whose
identical executables differ and `reversal` one where two ways of calling put
the layouts in opposite orders, by the rules protocol.md fixes.

The workloads named after the runs failed the scaling check on that system.
Their ratios are shown apart and are never a reversal.
"""
import collections
import csv
import gzip
import math
import random
import statistics
import sys

DRAWS = 1000
BAND = (0.95, 1.05)


def opened(path):
    return gzip.open(path, "rt", encoding="utf-8") if path.endswith(".gz") else open(path, encoding="utf-8")


def placement(row):
    """The code offset a sample ran at. The first runs call the column `pad`
    and give the replay the offset of its block, but only one replay was
    built for each allocator, so all its samples ran at one offset."""
    if "placement" in row:
        return int(row["placement"])
    return 0 if row["suite"] == "rational" else int(row["pad"])


def read(path):
    """Nanoseconds by suite and workload, then block, then configuration."""
    cells = collections.defaultdict(lambda: collections.defaultdict(dict))
    placements = {}
    with opened(path) as file:
        for row in csv.DictReader(file):
            block = int(row["block"])
            placements[row["suite"], block] = placement(row)
            cell = row["suite"], row["allocator"], row["workload"], row["size"]
            cells[cell][block][row["layout"], row["dispatch"]] = int(row["nanoseconds"])
    return cells, placements


def by_placement(cell, blocks, placements, over, under):
    """The logarithm of each block's ratio, grouped by code offset."""
    groups = collections.defaultdict(list)
    for block, times in blocks.items():
        groups[placements[cell[0], block]].append(math.log(times[over]) - math.log(times[under]))
    return list(groups.values())


def interval(cell, blocks, placements, over, under):
    """The median ratio of one configuration over another, and its interval."""
    groups = by_placement(cell, blocks, placements, over, under)
    # The first reports drew by this name, so what they had right stays.
    draw = random.Random(repr((cell, [over], [under])))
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


def side(found):
    return -1 if found[2] < 1 else 1 if found[1] > 1 else 0


def shown(both):
    return "<br>".join(f"{m:.2f} ({low:.2f}–{high:.2f})" for m, low, high in both)


ORDER = ["direct", "inline", "noinline", "indirect", "callback", "callback23", "inline-cmov", "indirect-cmov"]
PAIRS = (("inline", "indirect"), ("inline", "noinline"), ("direct", "callback"), ("inline", "callback"), ("inline-cmov", "indirect-cmov"))


def ratios(runs, cell, over, under):
    """The ratio of two configurations in each run."""
    return [interval(cell, cells[cell], placements, over, under) for cells, placements in runs]


def opposite(a, b):
    """Whether two ratios lie on opposite sides of 1 in both runs."""
    return all(side(x) * side(y) == -1 for x, y in zip(a, b))


def table(runs, inside, verdicts):
    """The two tables of one suite and allocator. Counts its reversals in
    `verdicts`, which is None for workloads that can't have any."""
    suite, allocator = inside[0][:2]
    first = runs[0][0][inside[0]][0]
    ways = sorted((way for layout, way in first if layout == "split" and way != "inline-again"), key=ORDER.index)
    print("Tree's time over the split arrays'. Run 1 is above run 2.\n")
    print("| Workload | Size | Split inline, ms | " + " | ".join(ways) + " | Same file twice: split | Same file twice: tree | |")
    print("| --- | ---: | ---: |" + " ---: |" * (len(ways) + 2) + " --- |")
    others = [way for way in ways if way != "inline"]
    costs = []
    for cell in inside:
        found = {way: ratios(runs, cell, ("tree", way), ("split", way)) for way in ways}
        again = {layout: ratios(runs, cell, (layout, "inline-again"), (layout, "inline")) for layout in ("split", "tree")}
        notes = []
        if verdicts is None:
            notes.append("failed scaling")
        else:
            if any(f[2] < BAND[0] or f[1] > BAND[1] for both in again.values() for f in both):
                notes.append("unusable")
            for a, b in PAIRS:
                if a in found and b in found and opposite(found[a], found[b]):
                    notes.append(f"reversal {a}/{b}")
                    verdicts[suite, allocator, a, b] += "unusable" not in notes
        base = [statistics.median(b["split", "inline"] for b in cells[cell].values()) / 1e6 for cells, _ in runs]
        print(f"| {cell[2]} | {cell[3]} | {'<br>'.join(f'{x:.1f}' for x in base)} | " + " | ".join(shown(found[w]) for w in ways)
              + f" | {shown(again['split'])} | {shown(again['tree'])} | {', '.join(notes)} |")
        costs.append(f"| {cell[2]} | {cell[3]} | " + " | ".join(
            shown(ratios(runs, cell, (layout, way), (layout, "inline"))) for way in others for layout in ("split", "tree")) + " |")
    print("\nEach way of calling over `inline`, in one layout.\n")
    print("| Workload | Size | " + " | ".join(f"{way}: {layout}" for way in others for layout in ("split", "tree")) + " |")
    print("| --- | ---: |" + " ---: |" * (2 * len(others)))
    print("\n".join(costs))


def flag(runs, cells):
    """What the flag for branches changes when the call stays the same."""
    print("\n### The branch-free flag\n")
    print("The time with `-x86-cmov-converter=false` over the time without, in each layout, then the")
    print("tree's time over the split arrays' without the flag and with it. The protocol names no")
    print("reversal between those two, so the last column only describes the flag.\n")
    print("| Workload | Size | Call | Flag: split | Flag: tree | Tree/split without | Tree/split with | Orders differ |")
    print("| --- | ---: | --- | ---: | ---: | ---: | ---: | --- |")
    for cell in cells:
        for way in ("inline", "indirect"):
            changed = [shown(ratios(runs, cell, (layout, f"{way}-cmov"), (layout, way))) for layout in ("split", "tree")]
            without, flagged = (ratios(runs, cell, ("tree", w), ("split", w)) for w in (way, f"{way}-cmov"))
            print(f"| {cell[2]} | {cell[3]} | `{way}` | {changed[0]} | {changed[1]} | {shown(without)} | {shown(flagged)} | "
                  f"{'yes' if opposite(without, flagged) else ''} |")


def report(paths, failed=()):
    runs = [read(path) for path in paths]
    cells = sorted(runs[0][0], key=lambda c: (c[0], c[1], c[2], int(c[3]) if c[3].isdigit() else 0, c[3]))
    # Only these two suites repeat an operation as the scaling check does.
    apart = [cell for cell in cells if cell[0] in ("isolation", "operations") and f"{cell[2]}/{cell[3]}" in failed]
    unknown = set(failed) - {f"{cell[2]}/{cell[3]}" for cell in apart}
    if unknown:
        sys.exit(f"no such workload: {', '.join(sorted(unknown))}")
    verdicts = collections.Counter()
    groups = list(dict.fromkeys(cell[:2] for cell in cells))
    for suite, allocator in groups:
        print(f"\n### {suite}, {allocator} allocator\n")
        if len({at for (of, _), at in runs[0][1].items() if of == suite}) == 1:
            print("One code offset, so the intervals show only how blocks differ.\n")
        if inside := [cell for cell in cells if cell[:2] == (suite, allocator) and cell not in apart]:
            table(runs, inside, verdicts)
    if flagged := [cell for cell in cells if ("split", "inline-cmov") in runs[0][0][cell][0]]:
        flag(runs, flagged)
    print("\n### Reversals\n\nUsable workloads whose order reverses in both runs, by suite and pair:\n")
    for (suite, allocator, a, b), n in verdicts.items():
        print(f"- {suite}, {allocator}, {a}/{b}: {n}")
    if not verdicts:
        print("- none")
    if apart:
        print("\n## Set apart: failed the scaling check\n")
        print("In split arrays, twice the repeats took less than 1.6 times as long. These times hold a")
        print("cost that doesn't repeat, so their ratios support no conclusion.")
        for suite, allocator in groups:
            if inside := [cell for cell in apart if cell[:2] == (suite, allocator)]:
                print(f"\n### {suite}, {allocator} allocator, set apart\n")
                table(runs, inside, None)


def of_bytes(path):
    peaks = collections.defaultdict(list)
    with opened(path) as file:
        for row in csv.DictReader(file):
            peaks[row["suite"], row["allocator"], row["workload"], row["size"], row["layout"]].append(int(row["peak_bytes"]) / 1e6)
    print("| Suite | Allocator | Workload | Size | Split, MB | Tree, MB |\n| --- | --- | --- | ---: | ---: | ---: |")
    for key in dict.fromkeys(k[:4] for k in peaks):
        print("| " + " | ".join(key) + " | " + " | ".join(f"{statistics.median(peaks[(*key, layout)]):.1f}" for layout in ("split", "tree")) + " |")


if __name__ == "__main__":
    if sys.argv[1] == "bytes":
        of_bytes(sys.argv[2])
    else:
        report(sys.argv[1:3], sys.argv[3:])
