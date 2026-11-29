"""Summarizes units.csv: per solver, the resource units of queries settled
(sat or unsat) and how fast units are spent, to choose a resource limit.

    python -I analyze.py units.csv
"""
import csv
import statistics
import sys
from collections import defaultdict

rows = list(csv.DictReader(open(sys.argv[1])))
by = defaultdict(list)
for r in rows:
    r["seconds"] = float(r["seconds"])
    r["units"] = int(r["units"])
    by[r["solver"]].append(r)

for solver, runs in by.items():
    settled = [r for r in runs if r["answer"] in ("sat", "unsat")]
    unsettled = [r for r in runs if r["answer"] not in ("sat", "unsat")]
    missing = [r for r in runs if r["units"] < 0]
    print(f"== {solver}: {len(runs)} queries, {len(settled)} settled, {len(unsettled)} not, {len(missing)} without a unit count")
    for limit in (10, 20):
        within = [r for r in settled if r["seconds"] <= limit]
        units = sorted(r["units"] for r in within)
        if units:
            print(f"  settled within {limit:>2} s: {len(within)}; units max {units[-1]:,}, p99 {units[int(len(units) * 0.99) - 1]:,}, median {units[len(units) // 2]:,}")
    late = [r for r in settled if r["seconds"] > 10]
    print(f"  settled only after 10 s: {len(late)}")
    for r in sorted(late, key=lambda r: r["seconds"]):
        print(f"    {r['target']}/{r['query']} {r['answer']} {r['seconds']:.1f} s {r['units']:,} units")
    print("  the 12 settled queries with the most units:")
    for r in sorted(settled, key=lambda r: -r["units"])[:12]:
        print(f"    {r['target']}/{r['query']} {r['answer']} {r['seconds']:.2f} s {r['units']:,} units")
    rates = [r["units"] / r["seconds"] for r in runs if r["seconds"] >= 2 and r["units"] > 0]
    if rates:
        q = statistics.quantiles(rates, n=10)
        print(f"  units per second (runs of 2 s or more, n={len(rates)}): p10 {q[0]:,.0f}, median {statistics.median(rates):,.0f}, p90 {q[-1]:,.0f}")
    timed_out = [r for r in unsettled if r["seconds"] >= 19 and r["units"] > 0]
    if timed_out:
        u = sorted(r["units"] for r in timed_out)
        print(f"  units spent by the {len(u)} queries stopped at 20 s: min {u[0]:,}, median {u[len(u) // 2]:,}, max {u[-1]:,}")
    quick_unknown = [r for r in unsettled if r["seconds"] < 19]
    print(f"  unsettled before 20 s (unknown or crash): {len(quick_unknown)}")
