"""Run after prepare.py and the two scratch builds. Requires pinned solvers."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

root = Path(sys.argv[1]).resolve()
accord = root / "instrument/debug/accord.exe"
aws = root / "target/release/probe.exe"
os.environ.update(ACCORD_JOBS="2", ACCORD_LEDGER_DIR=str(root / "cases-cache"))

def run(*args, code=0):
    p = subprocess.run(args, capture_output=True)
    if p.returncode != code:
        raise RuntimeError(args, p.returncode, p.stdout[-1200:], p.stderr[-1200:])
    return p

def source(name, text):
    file = root / (name + ".accord")
    file.write_text(text)
    return file

def native(file):
    folder = file.with_suffix(".native")
    run(accord, "build", file, "--target", "native", "--out", folder)
    return folder / (file.stem + ".exe")

def sha(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()

def bind(name, files, pins):
    if name not in files or sha(files[name]) != pins[name]:
        raise ValueError("binding rejected")
    os.environ.update(PROBE_BIND=name, PROBE_EXE=str(files[name]))

def shared(file, expected):
    folder = file.with_suffix(".ts")
    run(accord, "build", file, "--out", folder)
    outputs = [run(accord, "run", file).stdout,
               run("node", folder / "accord-main.ts").stdout, run(native(file)).stdout]
    print(file.name, outputs, flush=True)
    assert outputs == [expected] * 3

stdout = "runtime fn write_stdout(text: Text) -> Bool / { stdout }\n"
fixture = '''fn fixture(bytes: Bytes) -> Text
    ensures length(result) == 64
{ "''' + "0"*64 + '''" }
fn main(args: List<Text>) -> i32 / { stdout } {
    if write_stdout(text: fixture(bytes: [])) { 0 } else { 1 }
}
'''
if __name__ == "__main__":
    for fault in ("short", "utf8", "post", "variant", "range"):
        result = run(aws, fault, code=4)
        assert not result.stdout
        print(fault, result.returncode)
    impossible = source("impossible", stdout + fixture.replace("length(result) == 64", "false"))
    check = run(accord, "check", impossible, "--json", code=1)
    assert b'"refuted"' in check.stdout
    print("impossible refuted")
    fixed = native(source("fixture", stdout + fixture))
    files = {"rust": accord, "fixture": fixed, "aws": aws}
    pins = {name: sha(file) for name, file in files.items()}
    print(pins, flush=True)
    for name, proposed in [("missing", pins), ("aws", dict(pins, aws="0"*64))]:
        try:
            bind(name, files, proposed)
        except ValueError:
            print(name, "rejected")
        else:
            raise AssertionError(name)
    clock = '''fn now_ms(tick: i64) -> i64
    ensures tick >= 0 implies result >= 0
    open when true
{ tick }
fn expired(deadline: i64, tick: i64) -> Bool
    ensures tick >= 0 and deadline == 0 implies result
    open when true
{
    now_ms(tick: tick) >= deadline
}
fn trace() -> Text {
    if not expired(deadline: 3600000, tick: 3599999)
        and expired(deadline: 3600000, tick: 3600000)
        and expired(deadline: 3600000, tick: 3600001)
        and not expired(deadline: 3600000, tick: 1) { "0110" } else { "wrong" }
}
example trace() == "0110"
'''
    cache = os.environ["ACCORD_LEDGER_DIR"]
    os.environ["ACCORD_LEDGER_DIR"] = tempfile.mkdtemp(dir=root)
    for body, status, count in [(clock,0,1),(clock,0,0),(clock.replace("{ tick }","{ 0 }"),1,1)]:
        p = run(accord,"check",source("example",body),"--json",code=status)
        print("example",p.returncode,p.stderr.count(b"PROBE EXECUTE"), flush=True)
        assert p.stderr.count(b"PROBE EXECUTE") == count
    os.environ["ACCORD_LEDGER_DIR"] = cache
    main = '''fn main(args: List<Text>) -> i32 / { stdout } {
    if write_stdout(text: trace()) { 0 } else { 1 }
}
'''
    shared(source("clock",stdout + clock + main),b"0110")
    bind("rust",files,pins)
    digest = '''runtime fn sha256(bytes: Bytes) -> Text
runtime fn utf8(text: Text) -> Bytes
'''
    abc = hashlib.sha256(b"abc").hexdigest().encode()
    shared(source("digest",stdout + digest + main.replace("trace()", 'sha256(bytes: utf8(text: "abc"))')),abc)
    os.environ["ACCORD_LEDGER_DIR"] = str(root / "cache")
    for name in files:
        bind(name,files,pins)
        p = run(accord,"check",root/"e2","--cross-check","--json")
        (root/(name+".json")).write_bytes(p.stdout)
        result = run(accord,"run",root/"e2","--","probe").stdout
        print(name,result,flush=True)
        assert result == (b"0"*64 if name=="fixture" else abc)
