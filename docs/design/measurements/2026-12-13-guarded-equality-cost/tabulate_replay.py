"""Totals a replay.tsv per run and solver, and checks each replayed reply
against the reply captured during the original check.

    py -3 -I tabulate_replay.py OUT   (reads OUT/replay.tsv, writes OUT/replay-summary.txt)
"""

import collections
import csv
import pathlib
import sys

out = pathlib.Path(sys.argv[1])
rows = list(csv.DictReader((out / "replay.tsv").open(), delimiter="\t"))
agg = collections.defaultdict(lambda: {"q": 0, "ms": 0, "replies": collections.Counter(), "differ": []})
for r in rows:
    lane, case, label = r["run"].split("/")
    captured = (out / lane / case / f"queries-{label}" / f"{r['query']}.reply").read_text().split()
    captured = captured[0] if captured else "none"
    a = agg[(r["run"], r["solver"])]
    a["q"] += 1
    a["ms"] += int(r["ms"])
    a["replies"][r["reply"]] += 1
    if captured != r["reply"]:
        a["differ"].append(f"{r['query']}: captured {captured}, replayed {r['reply']}")
lines = ["run\tsolver\tqueries\tsolver_s\treplies\treplies_differing_from_capture"]
for (run, solver), a in sorted(agg.items()):
    replies = ",".join(f"{k}:{v}" for k, v in sorted(a["replies"].items()))
    lines.append(f"{run}\t{solver}\t{a['q']}\t{a['ms'] / 1000:.1f}\t{replies}\t{len(a['differ'])}")
    lines.extend(f"  {d}" for d in a["differ"])
(out / "replay-summary.txt").write_text("\n".join(lines) + "\n")
print("\n".join(lines))
