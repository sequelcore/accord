"""Runs every query in a folder with Accord's Z3 and cvc5 flags and budgets,
at most two solver processes at once, and prints one line per query.
Usage: py -3 -I run.py QUERY_DIR Z3 CVC5"""
import concurrent.futures
import pathlib
import subprocess
import sys
import time

folder, z3, cvc5 = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3]
FLAGS = {"z3": [z3, "-in", "-smt2", "-t:30000", "rlimit=15000000"],
         "cvc5": [cvc5, "--lang", "smt2", "--mbqi", "--tlimit-per=30000", "--rlimit-per=1000000", "-"]}


def run(job):
    path, solver = job
    start = time.monotonic()
    try:
        done = subprocess.run(FLAGS[solver], input=path.read_text(), capture_output=True,
                              text=True, timeout=40)
        lines = done.stdout.strip().splitlines() or [done.stderr.strip()[:60] or "?"]
        answer = lines[0]
    except subprocess.TimeoutExpired:
        answer = "killed"
    return path.stem, solver, answer, time.monotonic() - start


jobs = [(p, s) for p in sorted(folder.glob("*.smt2")) for s in ("z3", "cvc5")]
results = {}
with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
    for name, solver, answer, secs in pool.map(run, jobs):
        results.setdefault(name, {})[solver] = f"{answer} ({secs:.1f}s)"
for name in sorted(results):
    print(f"{name}\tz3={results[name]['z3']}\tcvc5={results[name]['cvc5']}")
