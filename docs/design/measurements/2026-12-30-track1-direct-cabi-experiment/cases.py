import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import shutil
from concurrent.futures import ThreadPoolExecutor

root = Path(sys.argv[1]).resolve()
accord = root / "compiler/target/debug/accord.exe"
probe = root / "bench/target/release/probe.exe"
e2 = root / "e2"
manifest = e2 / "binding.json"
os.environ.update(ACCORD_LEDGER_DIR=str(root / "functional"), ACCORD_JOBS="2")


def run(*args, code=0, data=None):
    p = subprocess.run(args, input=data, capture_output=True)
    if p.returncode != code:
        raise RuntimeError(args, p.returncode, p.stdout[-1500:], p.stderr[-500:])
    return p


def check(path, code=0):
    return run(accord, "check", path, "--cross-check", "--json", code=code)


def facts(case):
    label, name, clause = case
    target = root / ("e2-" + label)
    shutil.copytree(e2, target)
    bind(name, pins[name], clause, target / "binding.json")
    env = dict(os.environ, ACCORD_LEDGER_DIR=str(root / ("proof-" + label)))
    p = subprocess.run([accord, "check", target, "--cross-check", "--json"],
                       env=env, capture_output=True)
    print(p.stderr.decode().strip(), flush=True)
    (root / (label + ".json")).write_bytes(p.stdout)
    assert p.returncode == 0 and f"resolved {name} {pins[name]} " in p.stderr.decode()
    receipt = json.loads(p.stdout)
    assert receipt["standing"] == "verified"
    defs = receipt["definitions"]
    hashes = {(d["file"], d["name"]): d["hash"] for d in defs}
    assert len(hashes) == len(defs)
    obligations = [(i, {k: v for k, v in o.items() if k != "reused"})
                   for i, d in enumerate(defs) for o in d["obligations"]]
    keys = [o["key"] for _, o in obligations]
    assert all(keys) and all(o["outcome"] == "proved" for _, o in obligations)
    print(label, len(hashes), len(obligations), len(set(keys)),
          sum(o["reused"] for d in defs for o in d["obligations"]), flush=True)
    return hashes, obligations, keys


for fault in ("short", "utf8", "post", "variant", "range"):
    assert run(probe, fault, code=4).stdout == b""
    print(fault, 4)
assert run(probe, "hash", data=b"abc").stdout == hashlib.sha256(b"abc").hexdigest().encode()
fixture = root / "fixture.accord"
fixture.write_text("""runtime fn write_stdout(text: Text) -> Bool / { stdout }
fn fixture(bytes: Bytes) -> Text
    ensures length(result) == 64
{ "0000000000000000000000000000000000000000000000000000000000000000" }
fn main(args: List<Text>) -> i32 / { stdout } {
    if write_stdout(text: fixture(bytes: [])) { 0 } else { 1 }
}
""")
impossible = root / "impossible.accord"
impossible.write_text(fixture.read_text().replace("length(result) == 64", "false"))
assert b'"refuted"' in check(impossible, 1).stdout
example = root / "example.accord"
for value, code in [(1, 0), (1, 0), (0, 1)]:
    example.write_text(f"fn tick() -> i64 {{ {value} }}\nexample tick() == 1\n")
    result = check(example, code)
    if code:
        print("edited example", json.loads(result.stdout)["standing"])

folder = root / "fixture.native"
if not folder.exists():
    run(accord, "build", fixture, "--target", "native", "--out", folder)
fixed = folder / "fixture.exe"
assert run(fixed).stdout == b"0" * 64
pins = {name: hashlib.sha256(path.read_bytes()).hexdigest()
        for name, path in [("fixture", fixed), ("rust", accord), ("aws-lc", probe)]}


def bind(name, pin, clause="exact64", path=manifest):
    path.write_text(json.dumps(dict(provider=name, sha256=pin, ensures=clause)))


for name, pin, clause, reason in [
    ("", "", "", "missing binding"),
    ("unknown", pins["rust"], "exact64", "unknown provider"),
    ("rust", "0" * 64, "exact64", "wrong artifact hash"),
    ("rust", pins["rust"], "exact63", "incompatible contract"),
]:
    bind(name, pin, clause)
    if not name:
        manifest.write_text("{}")
    assert check(e2, 2).stderr.startswith(reason.encode())
    print(reason, 2, flush=True)

cases = [(name, name, "exact64") for name in pins]
cases.append(("changed", "aws-lc", "atLeast63"))
with ThreadPoolExecutor(max_workers=4) as pool:
    *results, control = pool.map(facts, cases)
assert results[0] == results[1] == results[2]
before, _, keys = results[2]
after, _, changed = control
print("hash changes", [k for k in before if before[k] != after[k]])
print("query changes", len(set(keys)-set(changed)), len(set(changed)-set(keys)))
assert before != after and set(keys) != set(changed)
bind("aws-lc", pins["aws-lc"])
