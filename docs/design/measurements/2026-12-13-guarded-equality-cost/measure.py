"""Matched before/after cost of guarded collection equality (stage 13.2b).

Runs two compiler builds of the same revision on the same cases, each in two
lanes at once, and records outcomes, per-query solver replies and times, and
ledger reuse:

  lane A: base fresh -> base warm -> proto in base's warm folder (cross-build)
  lane B: proto fresh -> proto warm -> base in proto's warm folder (cross-build)

Each lane runs one `accord check --cross-check --json` at a time under a CPU
affinity of two logical processors. The affinity does not cap Accord's threads:
Accord sizes its mutation pool from the machine's logical processors, not the
affinity mask, so a proved definition's mutants run on half of them, each with
both solvers. summarize.py reports the measured peak of solver processes. The solvers keep Accord's own flags and limits; a logging wrapper only
copies each query, its arguments, its reply and its start and end times.

    py -3 -I measure.py --base BASE.exe --proto PROTO.exe --solvers DIR --out DIR

DIR for --solvers is the folder `scripts/install-solvers.sh` filled. --out must
not exist. Then `py -3 -I summarize.py OUT` writes OUT/summary.txt.
"""

import argparse
import hashlib
import json
import os
import pathlib
import shutil
import subprocess
import sys
import threading
import time

HERE = pathlib.Path(__file__).resolve().parent
CASES = ["order", "set_order", "different_value", "value_fault", "no_equality_fault"]

LOG_SH = r"""#!/bin/bash
# Copies the query, arguments, reply and start/end ns, then runs the solver.
which=$1; shift
mkdir -p "$QLOG"
f="$QLOG/$which-$(date +%s%N)-$$"
echo "start $(date +%s%N)" > "$f.time"
if [ "$which" = z3 ]; then B="$SOLVER_Z3"; else B="$SOLVER_CVC5"; fi
echo "$@" > "$f.args"
tee "$f.smt2" | "$B" "$@" | tee "$f.reply"
echo "end $(date +%s%N)" >> "$f.time"
"""


def find(root, name):
    hits = sorted(root.rglob(name))
    if not hits:
        sys.exit(f"{name} not found under the solvers folder")
    return hits[0]


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run(exe, folder, case, mask, env, label):
    qlog = folder / f"queries-{label}"
    env = dict(env, QLOG=qlog.as_posix())
    t0 = time.monotonic()
    # A string, not a list: list quoting would escape the quotes cmd's `start` needs.
    cmd = f'cmd /c start "" /affinity {mask} /wait /b "{exe}" check {case}.accord --cross-check --json'
    with open(folder / f"{label}.json", "wb") as out, open(folder / f"{label}.err", "wb") as err:
        code = subprocess.call(cmd, cwd=folder, env=env, stdout=out, stderr=err, timeout=1800)
    wall = time.monotonic() - t0
    ledger = folder / ".accord" / "evidence"
    entries = len(list(ledger.glob("*.json"))) if ledger.exists() else 0
    (folder / f"{label}.meta").write_text(
        json.dumps({"exit": code, "wall_s": round(wall, 2), "ledger_entries_after": entries}) + "\n")
    print(f"{label:12} {folder.parent.name}/{case}: exit={code} wall={wall:.1f}s ledger={entries}", flush=True)


def lane(name, first, second, cases, out, mask, env, cross):
    for case in cases:
        folder = out / name / case
        folder.mkdir(parents=True)
        shutil.copy(HERE / "cases" / f"{case}.accord", folder)
        run(first[1], folder, case, mask, env, f"1-fresh-{first[0]}")
        run(first[1], folder, case, mask, env, f"2-warm-{first[0]}")
        if cross:
            run(second[1], folder, case, mask, env, f"3-cross-{second[0]}")


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--base", required=True)
    p.add_argument("--proto", required=True)
    p.add_argument("--solvers", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--cases", nargs="*", default=CASES)
    p.add_argument("--lanes", nargs="*", default=["base", "proto"], choices=["base", "proto"],
                   help="which build runs first in its own lane")
    p.add_argument("--no-cross", action="store_true", help="skip the other build's run in a warm folder")
    p.add_argument("--bash", default=shutil.which("bash") or r"C:\Program Files\Git\usr\bin\bash.exe")
    a = p.parse_args()
    out = pathlib.Path(a.out).resolve()
    out.mkdir(parents=True)
    solvers = pathlib.Path(a.solvers)
    z3, cvc5 = find(solvers, "z3.exe"), find(solvers, "cvc5.exe")
    wrap = out / "wrap"
    wrap.mkdir()
    (wrap / "log.sh").write_text(LOG_SH, newline="\n")
    for which in ("z3", "cvc5"):
        (wrap / f"{which}.cmd").write_text(f'@"{a.bash}" "{(wrap / "log.sh").as_posix()}" {which} %*\r\n')
    # The builds are copied so the ledger's program hash is the copy's bytes.
    bins = {}
    for name, src in (("base", a.base), ("proto", a.proto)):
        dst = out / f"accord-{name}.exe"
        shutil.copy(src, dst)
        bins[name] = dst
    env = dict(os.environ, ACCORD_Z3=str(wrap / "z3.cmd"), ACCORD_CVC5=str(wrap / "cvc5.cmd"),
               SOLVER_Z3=z3.as_posix(), SOLVER_CVC5=cvc5.as_posix())
    versions = {n: subprocess.run([str(x), "--version"], capture_output=True, text=True).stdout.strip()
                for n, x in (("z3", z3), ("cvc5", cvc5))}
    (out / "provenance.json").write_text(json.dumps({
        "base_sha256": sha(bins["base"]), "proto_sha256": sha(bins["proto"]),
        "z3": versions["z3"].splitlines()[0], "cvc5": versions["cvc5"].splitlines()[0],
        "cases": {c: sha(HERE / "cases" / f"{c}.accord") for c in a.cases},
        "lanes": a.lanes, "cross": not a.no_cross,
        "started": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
    }, indent=2) + "\n")
    other = {"base": "proto", "proto": "base"}
    threads = [
        threading.Thread(target=lane, args=(f"lane-{n}-first", (n, bins[n]), (other[n], bins[other[n]]),
                                            a.cases, out, mask, env, not a.no_cross))
        for n, mask in zip(a.lanes, ("3", "C"))
    ]
    for t in threads:
        t.start()
    for t in threads:
        t.join()


if __name__ == "__main__":
    main()
