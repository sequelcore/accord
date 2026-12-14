"""Tabulates a measure.py run: py -3 -I summarize.py OUT  (writes OUT/summary.txt).

Per case and run: standing, each obligation's outcome and whether it was
reused, mutants tried/undecided, openness, wall time, ledger entries, and the
solver queries split into those whose text hashes to an obligation's receipt
key ("obligation") and the rest (mutants, openness and other checks).
Version probes (`--version`) are not counted as queries.
"""

import hashlib
import json
import pathlib
import sys

out = pathlib.Path(sys.argv[1])
prov = json.loads((out / "provenance.json").read_text())
lines = [f"# provenance: {json.dumps(prov)}", ""]


def queries(folder, keys):
    rows = []
    for f in sorted(folder.glob("*.smt2")):
        stem = f.with_suffix("")
        args = pathlib.Path(f"{stem}.args").read_text().strip()
        if "--version" in args:
            continue
        text = f.read_text()
        times = dict(l.split() for l in pathlib.Path(f"{stem}.time").read_text().split("\n") if l.strip())
        ms = (int(times["end"]) - int(times["start"])) / 1e6 if "end" in times else None
        reply = pathlib.Path(f"{stem}.reply").read_text().split()
        reply = reply[0] if reply else "none"
        kind = "obligation" if hashlib.sha256(text.encode()).hexdigest() in keys else "other"
        rows.append((f.name.split("-")[0], kind, reply, ms, int(times["start"]), int(times.get("end", times["start"]))))
    return rows


def peak(rows):
    """The most solver processes running at once, from the logged start and end times."""
    events = sorted([(r[4], 1) for r in rows] + [(r[5], -1) for r in rows], key=lambda e: (e[0], e[1]))
    now = top = 0
    for _, d in events:
        now += d
        top = max(top, now)
    return top


def agg(rows, solver, kind):
    sel = [r for r in rows if r[0] == solver and r[1] == kind]
    by = {}
    for r in sel:
        by[r[2]] = by.get(r[2], 0) + 1
    total = sum(r[3] or 0 for r in sel) / 1000
    return f"{len(sel)} q {total:.1f}s " + ",".join(f"{k}:{v}" for k, v in sorted(by.items()))


for lane in sorted(p for p in out.iterdir() if p.name.startswith("lane-")):
    for case in sorted(lane.iterdir()):
        lines.append(f"## {lane.name} / {case.name}")
        for meta in sorted(case.glob("*.meta")):
            label = meta.stem
            m = json.loads(meta.read_text())
            try:
                r = json.loads((case / f"{label}.json").read_text(encoding="utf-8-sig"))
            except ValueError:
                lines.append(f"  {label}: no JSON receipt, exit={m['exit']}")
                continue
            keys, obls, strength, open_ = set(), [], {}, []
            for d in r.get("definitions", []):
                for o in d.get("obligations", []):
                    keys.add(o["key"])
                    obls.append(f"{o['kind']}:{o['outcome']}{'*' if o['reused'] else ''}")
                s = d.get("strength") or {}
                for k in ("tried", "caught", "undecided", "not_tried"):
                    strength[k] = strength.get(k, 0) + s.get(k, 0)
                open_.append(str((d.get("openness") or {}).get("determined")))
            rows = queries(case / f"queries-{label}", keys)
            reused = sum(o.endswith("*") for o in obls)
            lines.append(f"  {label}: standing={r.get('standing')} wall={m['wall_s']}s "
                         f"ledger_after={m['ledger_entries_after']} reused={reused}/{len(obls)} "
                         f"determined={','.join(open_)} mutants={strength} peak_solvers={peak(rows)}")
            lines.append(f"    obligations: {' '.join(obls)}")
            for solver in ("z3", "cvc5"):
                lines.append(f"    {solver:4} obligation: {agg(rows, solver, 'obligation')} | "
                             f"other: {agg(rows, solver, 'other')}".rstrip())
        lines.append("")
(out / "summary.txt").write_text("\n".join(lines).rstrip() + "\n")
print("\n".join(lines))
