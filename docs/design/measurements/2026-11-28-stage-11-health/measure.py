"""Times `accord check --json` before and after a change, on every conformance
case and program each side has, with no ledger, and counts each obligation's
outcome. Prints a JSON summary.

    python -I measure.py <before accord> <before conformance> <after accord> <after conformance> <runs>

Each conformance folder is copied to a temporary folder first, so the ledger
each check writes beside its target never reaches a checkout. A case whose
first line is `// expect: error`, or a program the compiler rejects, has no
obligation and is skipped. For each target, each side runs once as a warm-up;
then the sides alternate, before then after, <runs> times, each run with its
ledger deleted, so drift in the machine's load falls on both sides alike. A
target whose files are byte for byte the same on both sides is marked
`same`.
"""
import collections
import hashlib
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time


def targets(root):
    found = {}
    cases = os.path.join(root, "cases")
    for name in sorted(os.listdir(cases)):
        path = os.path.join(cases, name)
        if name.endswith(".accord"):
            with open(path, encoding="utf-8") as f:
                if f.readline().strip() != "// expect: error":
                    found[f"cases/{name}"] = path
    programs = os.path.join(root, "programs")
    for name in sorted(os.listdir(programs)):
        path = os.path.join(programs, name)
        if os.path.isdir(path):
            found[f"programs/{name}"] = path
    return found


def digest(path):
    h = hashlib.sha256()
    # A program's ledger, which each check writes in its folder, isn't part of it.
    files = [path] if os.path.isfile(path) else sorted(
        os.path.join(d, f) for d, _, fs in os.walk(path) for f in fs
        if ".accord" not in os.path.relpath(d, path).split(os.sep)
    )
    for f in files:
        h.update(os.path.relpath(f, path).encode())
        with open(f, "rb") as data:
            h.update(data.read())
    return h.hexdigest()


def ledger(path):
    folder = path if os.path.isdir(path) else os.path.dirname(path)
    return os.path.join(folder, ".accord")


def once(accord, path):
    shutil.rmtree(ledger(path), ignore_errors=True)
    start = time.perf_counter()
    done = subprocess.run([accord, "check", path, "--json"], capture_output=True, text=True)
    elapsed = time.perf_counter() - start
    if done.returncode == 4 and json.loads(done.stdout)["status"] == "rejected":
        return elapsed, None
    if done.returncode not in (0, 1, 3):
        sys.exit(f"{path}: exit {done.returncode}\n{done.stdout}\n{done.stderr}")
    return elapsed, json.loads(done.stdout)


def outcomes(report):
    return dict(sorted(collections.Counter(
        o["outcome"] for d in report["definitions"] for o in d["obligations"]
    ).items()))


def main():
    before_bin, before_conf, after_bin, after_conf = map(os.path.abspath, sys.argv[1:5])
    runs = int(sys.argv[5])
    with tempfile.TemporaryDirectory() as work:
        sides = {}
        for side, accord, conformance in (("before", before_bin, before_conf), ("after", after_bin, after_conf)):
            root = os.path.join(work, side)
            shutil.copytree(conformance, root, ignore=shutil.ignore_patterns(".accord"))
            sides[side] = (accord, targets(root))
        names = sorted(set(sides["before"][1]) | set(sides["after"][1]))
        summary = {}
        for name in names:
            present = [s for s in ("before", "after") if name in sides[s][1]]
            entry, reports, times = {}, {}, {s: [] for s in present}
            for s in present:
                accord, found = sides[s]
                reports[s] = once(accord, found[name])[1]
            live = [s for s in present if reports[s] is not None]
            for _ in range(runs):
                for s in live:
                    accord, found = sides[s]
                    times[s].append(once(accord, found[name])[0])
            for s in present:
                if reports[s] is None:
                    entry[s] = "rejected"
                    continue
                entry[s] = {
                    "median_s": round(statistics.median(times[s]), 3),
                    "times_s": [round(t, 3) for t in times[s]],
                    "obligations": sum(outcomes(reports[s]).values()),
                    "outcomes": outcomes(reports[s]),
                }
            if len(present) == 2:
                entry["same"] = digest(sides["before"][1][name]) == digest(sides["after"][1][name])
            summary[name] = entry
            print(name, file=sys.stderr, flush=True)
    print(json.dumps(summary, indent=1))


if __name__ == "__main__":
    main()
