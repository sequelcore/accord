"""Runs each captured query on Z3 and cvc5 with Accord's options, a long time
limit, and statistics on, and records the answer, the seconds and the resource
units each solver used.

    python -I units.py <captured folder> <out.csv> --seconds 30 --jobs 4

Z3: -in -smt2 -t:<ms> -st          (reads :rlimit-count)
cvc5: --lang smt2 --mbqi --tlimit-per=<ms> --stats-internal -   (reads resource::resourceUnitsUsed)
"""
import argparse
import csv
import os
import re
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor

Z3_UNITS = re.compile(r":rlimit-count\s+(\d+)")
CVC5_UNITS = re.compile(r"resource::resourceUnitsUsed = (\d+)")


def first_answer(text):
    for line in text.splitlines():
        line = line.strip()
        if line in ("sat", "unsat", "unknown"):
            return line
    return "none"


def run(solver, path, ms):
    query = open(path, "rb").read()
    if solver == "z3":
        args = [os.environ["ACCORD_Z3"], "-in", "-smt2", f"-t:{ms}", "-st"]
        pattern = Z3_UNITS
    else:
        args = [os.environ["ACCORD_CVC5"], "--lang", "smt2", "--mbqi", f"--tlimit-per={ms}", "--stats-internal", "-"]
        pattern = CVC5_UNITS
    start = time.perf_counter()
    try:
        done = subprocess.run(args, input=query, capture_output=True, timeout=ms / 1000 + 30)
        out = done.stdout.decode("utf-8", "replace") + done.stderr.decode("utf-8", "replace")
    except subprocess.TimeoutExpired:
        out = ""
    seconds = time.perf_counter() - start
    units = pattern.findall(out)
    return first_answer(out), seconds, int(units[-1]) if units else -1


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("captured")
    parser.add_argument("out")
    parser.add_argument("--seconds", type=int, default=30)
    parser.add_argument("--jobs", type=int, default=4)
    args = parser.parse_args()
    ms = args.seconds * 1000
    work = []
    for target in sorted(os.listdir(args.captured)):
        folder = os.path.join(args.captured, target)
        if not os.path.isdir(folder):
            continue
        for name in sorted(os.listdir(folder)):
            if name.endswith(".smt2"):
                for solver in ("z3", "cvc5"):
                    work.append((target, name, solver, os.path.join(folder, name)))
    with ThreadPoolExecutor(args.jobs) as pool:
        results = list(pool.map(lambda w: (w, run(w[2], w[3], ms)), work))
    with open(args.out, "w", newline="") as f:
        writer = csv.writer(f)
        writer.writerow(["target", "query", "solver", "answer", "seconds", "units"])
        for (target, name, solver, _), (answer, seconds, units) in results:
            writer.writerow([target, name, solver, answer, f"{seconds:.3f}", units])
    print(f"{len(results)} runs written to {args.out}")


if __name__ == "__main__":
    main()
