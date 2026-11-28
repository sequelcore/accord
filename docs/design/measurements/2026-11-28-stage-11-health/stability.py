"""Runs each captured query under perturbations that don't change what it
says, and classifies it by how the answers vary, as Mariposa does (Zhou et
al., 2023, https://github.com/secure-foundations/mariposa).

Variants, for each solver, with the options Accord passes (Z3 `-smt2
-t:10000`, cvc5 `--lang smt2 --mbqi --tlimit-per=10000`): the query as
captured; 5 random seeds (Z3 `smt.random_seed=N sat.random_seed=N`, cvc5
`--seed=N --sat-random-seed=N`); and the assertions shuffled, with 5 seeds.
That is 11 runs per query and solver.

A query is stable when every run gives the same answer, `sat` or `unsat`;
unstable when the runs give different answers; unsolvable when no run gives
either. A stable query is slow when its slowest run takes 5 s or more.

    python -I stability.py <captured folder> <out.csv> [--jobs 4]

Prints a summary per solver; one row per run goes to <out.csv>. The captured
folder holds one folder of queries per target (capture.sh); each query is
named <target>/<file>.
"""
import argparse
import collections
import csv
import os
import random
import subprocess
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor

SEEDS = range(1, 6)
SHUFFLES = range(1, 6)
DECISIVE = {"sat", "unsat"}


def commands(text):
    """The top-level commands, with comments and strings respected."""
    out, depth, start, i = [], 0, None, 0
    while i < len(text):
        c = text[i]
        if c == ";":
            i = text.find("\n", i)
            i = len(text) if i < 0 else i
            continue
        if c == '"':
            i += 1
            while i < len(text) and not (text[i] == '"' and text[i + 1 : i + 2] != '"'):
                i += 2 if text[i] == '"' else 1
        elif c == "|":
            i = text.index("|", i + 1)
        elif c == "(":
            if depth == 0:
                start = i
            depth += 1
        elif c == ")":
            depth -= 1
            if depth == 0:
                out.append(text[start : i + 1])
        i += 1
    return out


def shuffle(text, seed):
    """Every declaration in its place, the assertions before the first
    `check-sat` in a random order, and everything from it on unchanged."""
    cmds = commands(text)
    first = next(i for i, c in enumerate(cmds) if c.startswith("(check-sat"))
    head, tail = cmds[:first], cmds[first:]
    asserts = [c for c in head if c.startswith("(assert")]
    rest = [c for c in head if not c.startswith("(assert")]
    random.Random(seed).shuffle(asserts)
    return "\n".join(rest + asserts + tail) + "\n"


def solve(solver, path, extra):
    exe = os.environ["ACCORD_Z3" if solver == "z3" else "ACCORD_CVC5"]
    base = ["-smt2", "-t:10000"] if solver == "z3" else ["--lang", "smt2", "--mbqi", "--tlimit-per=10000"]
    start = time.perf_counter()
    try:
        done = subprocess.run([exe, *base, *extra, path], capture_output=True, text=True, timeout=60)
        lines = done.stdout.replace("\r", "").strip().split("\n")
        out = lines[0] if lines[0] else f"exit{done.returncode & 0xFFFFFFFF:x}"
        if done.stderr.startswith("cvc5 interrupted"):
            out = "timeout"
    except subprocess.TimeoutExpired:
        out = "hang"
    return out, round((time.perf_counter() - start) * 1000)


def variants(solver):
    yield "base", None, []
    for n in SEEDS:
        yield f"seed{n}", None, (
            [f"smt.random_seed={n}", f"sat.random_seed={n}"] if solver == "z3" else [f"--seed={n}", f"--sat-random-seed={n}"]
        )
    for n in SHUFFLES:
        yield f"shuffle{n}", n, []


def classify(answers):
    if len(set(answers)) == 1 and answers[0] in DECISIVE:
        return "stable"
    return "unstable" if DECISIVE & set(answers) else "unsolvable"


def main():
    p = argparse.ArgumentParser()
    p.add_argument("folder")
    p.add_argument("out")
    p.add_argument("--jobs", type=int, default=4)
    a = p.parse_args()
    # Accord also starts Z3 once with no query, to check that it runs.
    names = sorted(
        f"{t}/{f}" for t in os.listdir(a.folder) if os.path.isdir(os.path.join(a.folder, t))
        for f in os.listdir(os.path.join(a.folder, t))
        if f.endswith(".smt2") and "(check-sat" in open(os.path.join(a.folder, t, f), encoding="utf-8").read()
    )
    with tempfile.TemporaryDirectory() as scratch, ThreadPoolExecutor(a.jobs) as pool:
        jobs = []
        for name in names:
            text = open(os.path.join(a.folder, name), encoding="utf-8").read()
            for solver in ("z3", "cvc5"):
                for variant, seed, extra in variants(solver):
                    path = os.path.join(a.folder, name)
                    if seed is not None:
                        path = os.path.join(scratch, f"{variant}-{name.replace('/', '_')}")
                        if not os.path.exists(path):
                            with open(path, "w", newline="\n", encoding="utf-8") as f:
                                f.write(shuffle(text, seed))
                    jobs.append((name, solver, variant, pool.submit(solve, solver, path, extra)))
        rows = [(n, s, v, *f.result()) for n, s, v, f in jobs]
    with open(a.out, "w", newline="") as f:
        csv.writer(f, lineterminator="\n").writerows(rows)
    runs = collections.defaultdict(list)
    for n, s, v, answer, ms in rows:
        runs[(n, s)].append((answer, ms))
    for solver in ("z3", "cvc5"):
        classes = collections.defaultdict(list)
        for (n, s), rs in sorted(runs.items()):
            if s != solver:
                continue
            answers = [r[0] for r in rs]
            cls = classify(answers)
            if cls == "stable" and max(r[1] for r in rs) >= 5000:
                cls = "stable, slow"
            classes[cls].append(f"{n} {dict(collections.Counter(answers))}")
        total = sum(len(v) for v in classes.values())
        print(f"{solver}: {total} queries: " + ", ".join(f"{k} {len(v)}" for k, v in sorted(classes.items())))
        for k in ("unstable", "stable, slow"):
            for line in classes.get(k, []):
                print(f"  {k}: {line}")
        unsolvable = collections.Counter(tuple(sorted(set(r[0] for r in runs[(x.split()[0], solver)]))) for x in classes.get("unsolvable", []))
        for answers, count in unsolvable.items():
            print(f"  unsolvable, answering {'/'.join(answers)}: {count}")


if __name__ == "__main__":
    main()
