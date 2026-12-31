"""Prints each machine's median, minimum and maximum from run-N.tsv files."""

import csv
import statistics
import sys

for path in sys.argv[1:]:
    print(path)
    groups = {}
    with open(path, encoding="utf-8", newline="") as file:
        for row in csv.DictReader(file, delimiter="\t", quoting=csv.QUOTE_NONE):
            key = (row["folder"], row["machine"], row["what"])
            groups.setdefault(key, []).append(row)
    for key, rows in groups.items():
        times = [float(row["ms"]) for row in rows]
        outcomes = sorted({row["outcome"] for row in rows})
        print(*key, len(rows), f"{statistics.median(times):.1f}",
              f"{min(times):.1f}", f"{max(times):.1f}", " || ".join(outcomes), sep="\t")
