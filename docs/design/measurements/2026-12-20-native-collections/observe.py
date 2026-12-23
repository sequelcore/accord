"""Run from the repository root. Exit nonzero for any unexpected observation."""
import json
from pathlib import Path
import subprocess
import sys

compiler = Path(sys.argv[1]).resolve(strict=True)
out = Path(sys.argv[2]).resolve()
out.mkdir(parents=True, exist_ok=False)
ts = Path("scripts/typecheck").resolve()
failures = []


def run(label, *args):
    p = subprocess.run(args, cwd=out, capture_output=True, encoding="utf-8")
    (out / (label + ".log")).write_text(p.stdout + p.stderr, encoding="utf-8")
    return p.returncode, p.stdout


def expect(label, got, want):
    if got != want:
        failures.append(label)
    print(label, repr(got), "OK" if got == want else f"expected {want!r}")


def build(name, source):
    src = name + ".accord"
    (out / src).write_text(source, encoding="utf-8")
    status, _ = run(name + "-build", compiler, "build", src, "--out", name)
    if status:
        raise RuntimeError(f"See {name}-build.log")
    return src


build("values", """
pub fn has_one(xs: List<i64>) -> Bool { 1 in xs }
example has_one(xs: [1]) == true
example has_one(xs: [2]) == false
pub fn nested(xs: List<List<Text>>) -> Bool { ["x"] in xs }
example nested(xs: [["x"]]) == true
example nested(xs: [["y"]]) == false
pub fn set_keys(s: Set<u8>) -> Bytes { keys(s) }
pub fn map_keys(m: Map<u8, Bool>) -> Bytes { keys(m) }
pub fn shadow(probe_key: List<i64>) -> Bool { 1 in probe_key }
example shadow(probe_key: [1]) == true
""")
status, receipt = run("values-check", compiler, "check", "values.accord", "--cross-check")
# Neither byte function has a contract or example. Both should stay unverified.
expect("incomplete receipt", status, 3)
expect("examples", sum(line.startswith("passed ") for line in receipt.splitlines()), 5)
for fn in ("map_keys", "set_keys"):
    expect(fn, f"{fn}: unverified" in receipt, True)
(out / "package.json").write_text('{"type":"module"}', encoding="utf-8")
(out / "tsconfig.json").write_text(json.dumps({
    "extends": (ts / "tsconfig.json").as_posix(),
    "include": ["values/*.ts"],
}), encoding="utf-8")
expect("tsc", run("tsc", "node", ts / "node_modules/typescript/bin/tsc",
                  "-p", "tsconfig.json")[0], 0)
(out / "observe.mjs").write_text("""
import { hasOne, nested, setKeys, mapKeys, shadow } from "./values/values.ts";
const bytes = v => [v instanceof Uint8Array, ...v];
let result;
try { result = shadow([1]); } catch (error) { result = error.name; }
console.log(JSON.stringify([hasOne([1]), hasOne([2]), nested([["x"]]),
  nested([["y"]]), bytes(setKeys([1, 2])), bytes(mapKeys([[1, true], [2, false]])), result]));
""", encoding="utf-8")
status, raw = run("values-node", "node", "observe.mjs")
expect("node", status, 0)
for label, got, want in zip(
    ["integer", "absent integer", "nested", "absent nested", "set keys", "map keys", "shadow"],
    json.loads(raw), [True, False, True, False, [True, 1, 2], [True, 1, 2], True], strict=True
):
    expect(label, got, want)

for name, rhs in [("items", '[write_stdout(text: "R")]'),
                  ("members", 'insert(Set.empty, write_stdout(text: "R"))'),
                  ("mapping", 'insert(Map.empty, write_stdout(text: "R"), true)')]:
    src = build(name, """
runtime fn write_stdout(text: Text) -> Bool / { stdout }
fn main(args: List<Text>) -> i32 / { stdout } {
    if write_stdout(text: "L") in """ + rhs + """ { 0 } else { 1 }
}
""")
    expect(name + " interpreter", run(name + "-run", compiler, "run", src), (0, "LR"))
    expect(name + " TypeScript", run(name + "-node", "node", name + "/accord-main.ts"), (0, "LR"))

for name, body in [("guarded", "if k in m { m[k] } else { false }"),
                   ("unguarded", "m[k]")]:
    src = name + ".accord"
    (out / src).write_text("fn read(m: Map<i64, Bool>, k: i64) -> Bool { " + body + " }\n",
                           encoding="utf-8")
    status, receipt = run(name, compiler, "check", src, "--cross-check")
    expect(name, status, 0 if name == "guarded" else 1)
    verdict = "proved" if name == "guarded" else "refuted"
    expect(name + " obligation", sum(
        line.startswith(verdict + " ") and "`m[k]` is a key of its map" in line
        for line in receipt.splitlines()
    ), 1)

print(len(failures), "mismatches", failures)
sys.exit(bool(failures))
