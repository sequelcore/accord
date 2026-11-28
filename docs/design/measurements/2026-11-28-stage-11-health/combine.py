"""Reads stability.py's runs and answers two questions per target.

1. Stability of what Accord concludes: Accord asks both solvers, so a query is
   settled in a run when either answers `sat` or `unsat`. Per variant, the
   pair of answers either settles the query the same way as the query as
   captured, settles it the other way (a contradiction), or settles nothing.
2. Where the time goes: in the query as captured, the time each solver took,
   and how much of it was a solver running to its limit (9.5 s or more) while
   the other had already answered.

    python -I combine.py <stability.csv>
"""
import collections
import csv
import sys

LIMIT_MS = 9500
runs = collections.defaultdict(dict)
for name, solver, variant, answer, ms in csv.reader(open(sys.argv[1], newline="")):
    runs[name].setdefault(variant, {})[solver] = (answer, int(ms))


def settled(pair):
    answers = {pair[s][0] for s in ("z3", "cvc5")} & {"sat", "unsat"}
    return "both" if len(answers) == 2 else (answers.pop() if answers else None)


by_target = collections.defaultdict(lambda: collections.Counter())
flips = []
for name, variants in sorted(runs.items()):
    target = name.split("/")[0]
    base = settled(variants["base"])
    others = [settled(v) for k, v in variants.items() if k != "base"]
    t = by_target[target]
    t["queries"] += 1
    if base is None:
        t["unsettled"] += 1
        if any(o for o in others):
            flips.append((name, "settled only under a perturbation", collections.Counter(others)))
    elif base == "both" or any(o not in (base, None) for o in others):
        flips.append((name, f"contradiction (base {base})", collections.Counter(others)))
        t["contradiction"] += 1
    elif any(o is None for o in others):
        flips.append((name, f"base {base}, lost under a perturbation", collections.Counter(others)))
        t["lost sometimes"] += 1
    else:
        t["stable"] += 1
    z3, cvc5 = variants["base"]["z3"], variants["base"]["cvc5"]
    t["z3 s"] += z3[1] / 1000
    t["cvc5 s"] += cvc5[1] / 1000
    for me, other in ((z3, cvc5), (cvc5, z3)):
        if me[1] >= LIMIT_MS and other[0] in ("sat", "unsat"):
            t["waited s"] += me[1] / 1000
            t["waits"] += 1
    if z3[1] >= LIMIT_MS and cvc5[1] >= LIMIT_MS:
        t["both at limit"] += 1

total = collections.Counter()
print(f"{'target':40} queries stable lost unsettled contra | z3 s  cvc5 s | limit-waits (s) both-at-limit")
for target, t in sorted(by_target.items(), key=lambda x: -(x[1]["z3 s"] + x[1]["cvc5 s"])):
    total.update(t)
    print(f"{target:40} {t['queries']:7} {t['stable']:6} {t['lost sometimes']:4} {t['unsettled']:9} {t['contradiction']:6} |"
          f" {t['z3 s']:5.0f} {t['cvc5 s']:6.0f} | {t['waits']:3} ({t['waited s']:5.0f}) {t['both at limit']:3}")
t = total
print(f"{'all':40} {t['queries']:7} {t['stable']:6} {t['lost sometimes']:4} {t['unsettled']:9} {t['contradiction']:6} |"
      f" {t['z3 s']:5.0f} {t['cvc5 s']:6.0f} | {t['waits']:3} ({t['waited s']:5.0f}) {t['both at limit']:3}")
print("\nqueries whose conclusion varies:")
for name, what, others in flips:
    print(f"  {name}: {what}; perturbations {dict(others)}")
