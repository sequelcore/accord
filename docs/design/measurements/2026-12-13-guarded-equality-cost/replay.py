"""Replays queries measure.py captured, at most two solver processes at a time.

    py -3 -I replay.py OUT --solvers DIR LANE/CASE/LABEL...   (writes OUT/replay.tsv)

Each query is sent to the solver it was captured from, with the arguments Accord
gave it, and killed 5 s past Accord's 30 s limit, as Accord's own backstop does.
Version probes are skipped. This measures solver work only: no ledger, no
interpreter, no mutation verdicts.
"""

import argparse
import concurrent.futures
import pathlib
import subprocess
import time

p = argparse.ArgumentParser()
p.add_argument("out")
p.add_argument("--solvers", required=True)
p.add_argument("runs", nargs="+")
a = p.parse_args()
out = pathlib.Path(a.out)
root = pathlib.Path(a.solvers)
exe = {"z3": sorted(root.rglob("z3.exe"))[0], "cvc5": sorted(root.rglob("cvc5.exe"))[0]}

jobs = []
for run in a.runs:
    lane, case, label = run.split("/")
    for f in sorted((out / lane / case / f"queries-{label}").glob("*.smt2")):
        args = f.with_suffix(".args").read_text().split()
        if "--version" in args:
            continue
        jobs.append((run, f.name.split("-")[0], args, f))


def solve(job):
    run, solver, args, f = job
    t0 = time.monotonic()
    try:
        r = subprocess.run([str(exe[solver]), *args], input=f.read_bytes(), capture_output=True, timeout=35)
        reply = (r.stdout.split() or [b"none"])[0].decode()
    except subprocess.TimeoutExpired:
        reply = "killed"
    return f"{run}\t{solver}\t{f.stem}\t{reply}\t{(time.monotonic() - t0) * 1000:.0f}"


with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
    rows = list(pool.map(solve, jobs))
(out / "replay.tsv").write_text("run\tsolver\tquery\treply\tms\n" + "\n".join(rows) + "\n")
print("\n".join(rows))
