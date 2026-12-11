"""For each conformance target, whether `accord build` writes TypeScript and
whether `accord build --target native` writes an executable, and if not, the
diagnostic codes it gives. Each target is copied first, so ledgers stay out of
the repository.

    python -I coverage.py <accord> <conformance> <work folder> <jobs> > coverage.json
"""
import concurrent.futures
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys

accord, conformance, work, jobs = sys.argv[1], pathlib.Path(sys.argv[2]), pathlib.Path(sys.argv[3]), int(sys.argv[4])
shutil.rmtree(work, ignore_errors=True)
work.mkdir(parents=True)

targets = []
for p in sorted((conformance / "cases").glob("*.accord")):
    targets.append(("cases/" + p.name, [p]))
for d in sorted(p for p in (conformance / "programs").iterdir() if p.is_dir()):
    targets.append(("programs/" + d.name, sorted(d.glob("*.accord"))))
for d in sorted(p for p in (conformance / "typescript").iterdir() if p.is_dir()):
    targets.append(("typescript/" + d.name, sorted((d / "src").glob("*.accord"))))
for kind in ("native", "run"):
    for d in sorted(p for p in (conformance / kind).iterdir() if p.is_dir()):
        targets.append((f"{kind}/{d.name}", [d / "main.accord"]))


def one(index_target):
    index, (name, files) = index_target
    folder = work / str(index) / "src"
    folder.mkdir(parents=True)
    for f in files:
        shutil.copy(f, folder / f.name)
    source = folder / files[0].name if len(files) == 1 else folder
    result = {"target": name}
    for target, out in (("typescript", "ts"), ("native", "bin")):
        args = [accord, "build", str(source), "--out", str(work / str(index) / out)]
        if target == "native":
            args += ["--target", "native"]
        run = subprocess.run(args, capture_output=True, text=True, encoding="utf-8", errors="replace")
        result[target] = {
            "exit": run.returncode,
            "codes": sorted(set(re.findall(r"\[(ACC\d{4})\]", run.stderr))),
            # The first refusal for what native code doesn't build, its path
            # made relative to the target's copy.
            "first": next(
                (l.replace(str(folder) + os.sep, "") for l in run.stderr.splitlines() if "ACC0018" in l),
                None,
            ),
        }
    return result


with concurrent.futures.ThreadPoolExecutor(jobs) as pool:
    results = list(pool.map(one, enumerate(targets)))
json.dump(results, sys.stdout, indent=1)
