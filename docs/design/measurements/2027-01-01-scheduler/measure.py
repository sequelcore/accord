"""Windows comparison for #286. See README.md for the decision rule."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess

ROOT = Path(__file__).resolve().parents[4]
REVISIONS = ("64a92fb", "78063f2")
WORKLOADS = ("identical", "distinct", "mixed", "primed", "isolated")
SIZES = (1, 4, 8)
ROUNDS = 12


def source(index):
    if index < 0:
        return b"fn flip(x: Bool) -> Bool ensures result == (not x) { true }\n"
    return (f"fn clamp(x: i32) -> i32\n"
            f"    ensures result == (if x < {index} {{ {index} }} else {{ x }})\n"
            f"{{ if x < {index} {{ {index} }} else {{ x }} }}\n").encode()


def write(path, value):
    with path.open("x", encoding="utf8") as out:
        json.dump(value, out, indent=2)


def hash_file(path):
    return sha256(path.read_bytes()).hexdigest()


def instrument(folder, revision):
    path = folder / "crates/accord/src/solver/pool.rs"
    code = path.read_text(encoding="utf8")

    def before(anchor, line):
        nonlocal code
        if code.count(anchor) != 1:
            raise RuntimeError(f"changed instrumentation site: {anchor}")
        code = code.replace(anchor, line + "\n" + anchor)

    before("    let mut marker = format!(\"__ACCORD_SENTINEL_",
           '    eprintln!("MEASURE_QUERY {} {}", program.display(), crate::identity::hash(&query.script));')
    if revision == REVISIONS[0]:
        before("        let available = self.available.lock().unwrap();",
               "        let clock = std::time::Instant::now();")
        before("        Permit(self.clone())", '        eprintln!("MEASURE_WAIT {}", clock.elapsed().as_nanos());')
    else:
        before("        self.capacity.lock().unwrap().polling = false;",
               '        eprintln!("MEASURE_WAIT {}", start.elapsed().as_nanos());')
    path.write_bytes(code.encode())


def prepare(work):
    work.mkdir()
    for rev in REVISIONS:
        archive = work / (rev + ".tar")
        subprocess.run(["git", "archive", "-o", archive, rev], cwd=ROOT, check=True)
        folder = work / rev
        folder.mkdir()
        subprocess.run(["tar", "-xf", "../" + archive.name], cwd=folder, check=True)
        for tag in ("original", "traced"):
            if tag == "traced":
                instrument(folder, rev)
            subprocess.run(["cargo", "build", "--release", "--locked", "--bin", "accord"],
                           cwd=folder, check=True)
            shutil.copyfile(folder / "target/release/accord.exe", work / f"{rev}-{tag}.exe")


def inputs(scenario, size):
    if scenario == "distinct":
        return list(range(1, size + 1))
    if scenario == "mixed":
        return [-1 if i % 3 == 0 else (1 if i % 3 == 1 else i + 2) for i in range(size)]
    return [1] * size


def expected(value):
    return 1 if value < 0 else 0


def receipt(path, value):
    reused = 0

    def normalize(obj):
        nonlocal reused
        if isinstance(obj.get("reused"), bool):
            reused += int(obj.pop("reused"))
        return obj

    report = json.loads(path.read_bytes(), object_hook=normalize)
    verdicts = [o["outcome"] for d in report["definitions"] for o in d["obligations"]]
    if verdicts != ["refuted" if value < 0 else "proved"]:
        raise RuntimeError((path, verdicts))
    return sha256(json.dumps(report, sort_keys=True).encode()).hexdigest(), reused


def measure(work, tag, reference, rev, round_id, scenario, size, values):
    import _winapi
    from windows_job import batch

    folder = work / tag / f"{round_id}-{scenario}-{size}-{rev}"
    folder.mkdir(parents=True)
    binary = work / f"{rev}-{tag}.exe"
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith("ACCORD_")}
    env.update({k: str(Path(os.environ[k]).resolve(strict=True)) for k in ("ACCORD_Z3", "ACCORD_CVC5")})
    clients = []
    for n, value in enumerate(values):
        client = folder / str(n)
        client.mkdir()
        (client / "case.accord").write_bytes(source(value))
        ledger = folder / ("ledger" if scenario != "isolated" else f"ledger{n}")
        ledger.mkdir(exist_ok=True)
        if rev == REVISIONS[0]:
            _winapi.CreateJunction(str(ledger), str(client / ".accord"))
        clients.append((client, dict(env, ACCORD_LEDGER_DIR=str(ledger))))
    if scenario == "primed":
        prime = batch(binary, clients[:1])
        first = clients[0][0] / "receipt.json"
        if prime["codes"] != [0] or receipt(first, 1)[0] != reference[1]:
            raise RuntimeError("primer failed")
        first.rename(folder / "prime.json")
        (clients[0][0] / "profile.log").rename(folder / "prime.log")
    result = batch(binary, clients)
    queries, waits, reused = [], [], []
    for value, code, (folder, _) in zip(values, result["codes"], clients, strict=True):
        if code != expected(value):
            raise RuntimeError((folder, code))
        identity, hits = receipt(folder / "receipt.json", value)
        if reference.setdefault(value, identity) != identity:
            raise RuntimeError(f"receipt mismatch in {folder}")
        if scenario == "primed" and not hits:
            raise RuntimeError(f"priming failed in {folder}")
        reused.append(hits)
        for row in (folder / "profile.log").read_text(encoding="utf8").splitlines():
            if row.startswith("MEASURE_QUERY "):
                queries.append(row)
            elif row.startswith("MEASURE_WAIT "):
                waits.append(int(row.split()[1]))
    result.update(revision=rev, tag=tag, scenario=scenario, size=size, round=round_id, reused=reused)
    if tag == "traced":
        if scenario != "primed" and (not queries or not waits):
            raise RuntimeError("missing trace")
        result.update(queries=len(queries), duplicates=len(queries) - len(set(queries)),
                      acquisition_ms=sum(waits) / 1e6)
    return result


def run(work, smoke):
    env = {var: hash_file(Path(os.environ[var])) for var in ("ACCORD_Z3", "ACCORD_CVC5")}
    env["sources"] = {v: sha256(source(v)).hexdigest() for v in [-1, *range(1, 9)]}
    env["binaries"] = {f.name: hash_file(f) for f in work.glob("*.exe")}
    group = work / ("smoke" if smoke else "measurement")
    group.mkdir()
    write(group / "builds.json", env)
    reference = {}
    for tag in ("original", "traced"):
        for rev in REVISIONS:
            for value in env["sources"]:
                measure(work, tag, reference, rev, group.name + "-reference", f"input{value}", 1, [value])
        for n in range(1 if smoke or tag == "traced" else ROUNDS):
            for scenario in WORKLOADS:
                for size in SIZES:
                    for rev in REVISIONS[::1 if n % 2 == 0 else -1]:
                        row = measure(work, tag, reference, rev, f"{group.name}-{n}", scenario, size,
                                      inputs(scenario, size))
                        with (group / "results.jsonl").open("a", encoding="utf8") as out:
                            print(json.dumps(row), file=out)
            print(tag, n + 1, flush=True)
    write(group / "references.json", reference)


def report(work):
    group = work / "measurement"
    if not (group / "references.json").exists():
        raise RuntimeError("incomplete measurement")
    rows = [json.loads(s) for s in (group / "results.jsonl").read_text().splitlines()]
    passed = True
    print("workload clients build metric median q1 q3 worst")
    for scenario in WORKLOADS:
        for size in SIZES:
            pairs = []
            for rev in REVISIONS:
                matched = [r for r in rows if (r["scenario"], r["size"], r["revision"]) == (scenario, size, rev)]
                sample = [r for r in matched if r["tag"] == "original"]
                if [r["round"] for r in sample] != [f"measurement-{i}" for i in range(ROUNDS)]:
                    raise RuntimeError("missing or repeated round")
                pairs.append(sample)
                for metric in ("cpu_ms", "wall_ms", "peak_job_bytes"):
                    times = [r[metric] for r in sample]
                    q1, median, q3 = statistics.quantiles(times, method="inclusive")
                    print(scenario, size, rev, metric, median, q1, q3, max(times))
                trace, = [r for r in matched if r["tag"] == "traced"]
                print(scenario, size, rev, "trace", trace["queries"], trace["duplicates"], trace["acquisition_ms"])
                print(scenario, size, rev, "reused", sum(sum(r["reused"]) for r in sample))
            old, new = pairs
            for metric in ("cpu_ms", "wall_ms", "peak_job_bytes"):
                deltas = [b[metric] - a[metric] for a, b in zip(old, new, strict=True)]
                q1, median, q3 = statistics.quantiles(deltas, method="inclusive")
                print(scenario, size, "paired_delta", metric, median, q1, q3, max(deltas))
            if scenario == "identical" and size in (4, 8):
                cpu = [statistics.median(r["cpu_ms"] for r in s) for s in pairs]
                tail = [max(r["wall_ms"] for r in s) for s in pairs]
                passed &= cpu[0] > 0 and cpu[1] <= 0.90 * cpu[0] and tail[1] <= 1.10 * tail[0]
    print("meets registered threshold:", passed)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("step", choices=["prepare", "smoke", "measure", "report"])
    parser.add_argument("folder", type=Path)
    args = parser.parse_args()
    work = args.folder.resolve()
    if args.step != "report" and work.is_relative_to(ROOT):
        parser.error("use a fresh folder outside this checkout")
    if args.step == "prepare":
        prepare(work)
    elif args.step == "report":
        report(work)
    else:
        run(work, args.step == "smoke")
