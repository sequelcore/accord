"""For candidate resource limits, estimates per solver how many queries would
settle differently and how long the unsettled ones would run, from units.csv
(runs capped at 20 s).

    python -I project.py units.csv <z3 units> <cvc5 units> <backstop s>

A run that settled within 20 s settles under the limit if its units fit.
A run stopped at 20 s spent units at units/20 per second; it reaches the
limit after limit / rate seconds, or the backstop first.
"""
import csv
import sys

rows = list(csv.DictReader(open(sys.argv[1])))
limits = {"z3": int(sys.argv[2]), "cvc5": int(sys.argv[3])}
backstop = float(sys.argv[4])

for solver, limit in limits.items():
    runs = [r for r in rows if r["solver"] == solver]
    lost, today, after, at_backstop = [], 0.0, 0.0, 0
    for r in runs:
        seconds, units = float(r["seconds"]), int(r["units"])
        settled = r["answer"] in ("sat", "unsat")
        today += min(seconds, 10.0)
        if settled:
            if units > limit:
                lost.append(r)
                after += seconds * limit / units
            else:
                after += seconds
        elif seconds >= 19 and units > 0:
            rate = units / seconds
            t = limit / rate
            if t > backstop:
                at_backstop += 1
                t = backstop
            after += t
        else:
            after += seconds
    print(f"{solver} limit {limit:,}: settled now but over the limit: {len(lost)}; "
          f"unsettled runs ending at the {backstop:.0f} s backstop: {at_backstop}; "
          f"solver time with a 10 s limit {today:,.0f} s, with the resource limit {after:,.0f} s")
    for r in lost:
        print(f"    lost: {r['target']}/{r['query']} {r['answer']} {r['seconds']} s {int(r['units']):,}")
