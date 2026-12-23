"""Pairs the times of `run.py time` within each block.

    python3 summary.py <time.csv>

For each workload: each layout's median time when called directly, what
callbacks cost each layout, and the tree's time over the split arrays' under
each way of calling. Ratios are medians of the blocks' own, with their
quartiles. A workload is marked `reversed` where the two ways of calling put
the layouts in opposite orders and neither's quartiles include 1.
"""
import collections
import csv
import statistics
import sys

times = collections.defaultdict(dict)
with open(sys.argv[1], encoding="utf-8") as file:
    for row in csv.DictReader(file):
        key = row["workload"], int(row["size"]), int(row["repeats"])
        times[key].setdefault(int(row["block"]), {})[row["layout"], row["dispatch"]] = int(row["nanoseconds"])


def ratio(blocks, over, under):
    return statistics.quantiles([b[over] / b[under] for b in blocks], n=4)


def written(r):
    return f"{r[1]:.2f} ({r[0]:.2f}–{r[2]:.2f})"


SD, SA, SC, TD, TC = ("split", "direct"), ("split", "again"), ("split", "callback"), ("tree", "direct"), ("tree", "callback")
print("| Workload | Size | Split, ms | Tree, ms | Same executable twice | Callback/direct, split | Callback/direct, tree"
      " | Tree/split, direct | Tree/split, callback | |")
print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |")
for (name, size, _), by_block in sorted(times.items()):
    blocks = list(by_block.values())
    split, tree = (statistics.median(b[c] for b in blocks) / 1e6 for c in (SD, TD))
    direct, callback = ratio(blocks, TD, SD), ratio(blocks, TC, SC)
    apart = direct[2] < 1 < callback[0] or callback[2] < 1 < direct[0]
    print(f"| {name} | {size} | {split:.3f} | {tree:.3f} | {written(ratio(blocks, SA, SD))} | {written(ratio(blocks, SC, SD))}"
          f" | {written(ratio(blocks, TC, TD))} | {written(direct)} | {written(callback)}"
          f" | {'reversed' if apart else ''} |")
