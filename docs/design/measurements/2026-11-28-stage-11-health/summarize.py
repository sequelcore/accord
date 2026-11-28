"""Summarizes measure.py's JSON: what the identical targets cost on each side,
the outcomes on each side, and the slowest targets after.

    python -I summarize.py <result.json>
"""
import collections
import json
import statistics
import sys

data = json.load(open(sys.argv[1], encoding="utf-8"))


def live(entry, side):
    e = entry.get(side)
    return e if isinstance(e, dict) else None


same = {n: e for n, e in data.items() if e.get("same") and live(e, "before") and live(e, "after")}
print(f"targets: {len(data)}; on both sides and identical: {len(same)}")
for side in ("before", "after"):
    obligations = sum(e[side]["obligations"] for e in same.values())
    seconds = sum(e[side]["median_s"] for e in same.values())
    print(f"  identical, {side}: {obligations} obligations, {seconds:.1f} s, {1000 * seconds / obligations:.0f} ms each")
changed = [n for n, e in same.items() if e["before"]["outcomes"] != e["after"]["outcomes"]]
print(f"  identical targets whose outcomes changed: {changed or 'none'}")
ratios = sorted(e["after"]["median_s"] / e["before"]["median_s"] for e in same.values())
print(f"  ratio after/before per target: median {statistics.median(ratios):.2f}, from {ratios[0]:.2f} to {ratios[-1]:.2f}")
spread = []
for e in same.values():
    for side in ("before", "after"):
        t = e[side]["times_s"]
        spread.append((max(t) - min(t)) / statistics.median(t))
print(f"  run-to-run spread (max-min)/median: median {statistics.median(spread):.2f}, max {max(spread):.2f}")
outliers = [(n, e["after"]["median_s"] / e["before"]["median_s"]) for n, e in same.items()
            if not 0.8 <= e["after"]["median_s"] / e["before"]["median_s"] <= 1.25]
for n, r in sorted(outliers, key=lambda x: x[1]):
    print(f"    {n}: {same[n]['before']['median_s']} s -> {same[n]['after']['median_s']} s ({r:.2f})")

changed_targets = {n: e for n, e in data.items() if live(e, "before") and live(e, "after") and not e.get("same")}
print(f"on both sides, changed: {len(changed_targets)}")
for n, e in sorted(changed_targets.items()):
    b, a = e["before"], e["after"]
    print(f"  {n}: {b['obligations']} -> {a['obligations']} obligations, {b['median_s']} s -> {a['median_s']} s, {b['outcomes']} -> {a['outcomes']}")

for side in ("before", "after"):
    totals = collections.Counter()
    seconds = 0.0
    targets = 0
    for e in data.values():
        if live(e, side):
            totals.update(e[side]["outcomes"])
            seconds += e[side]["median_s"]
            targets += 1
    n = sum(totals.values())
    print(f"{side}: {targets} targets, {n} obligations, {seconds:.1f} s; outcomes {dict(sorted(totals.items()))}")
    for kind in ("undecided", "weak_callee"):
        names = [k for k, e in data.items() if live(e, side) and e[side]["outcomes"].get(kind)]
        if names:
            print(f"  {kind}: " + ", ".join(f"{k} ({data[k][side]['outcomes'][kind]})" for k in names))

new = {n: e["after"] for n, e in data.items() if live(e, "after") and "before" not in e}
obligations = sum(e["obligations"] for e in new.values())
seconds = sum(e["median_s"] for e in new.values())
print(f"new in after: {len(new)} targets, {obligations} obligations, {seconds:.1f} s, {1000 * seconds / max(obligations, 1):.0f} ms each")
print("slowest after:")
for n, e in sorted(((n, e["after"]) for n, e in data.items() if live(e, "after")), key=lambda x: -x[1]["median_s"])[:8]:
    print(f"  {n}: {e['median_s']} s, {e['obligations']} obligations, runs {e['times_s']}")
