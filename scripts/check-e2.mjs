// Exercise the real command lines with synthetic observations only.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const accord = resolve(process.argv[2] ?? "target/release/accord");
const review = "docs/design/e2-human-review";
const golden = name => JSON.parse(readFileSync(`${review}/golden/${name}.json`, "utf8"));
const tests = golden("self-test");
const controls = tests.test_complete_positive_control_and_false_positive_guardrail;
const work = mkdtempSync(join(tmpdir(), "accord-e2-"));
const exeSuffix = process.platform === "win32" ? ".exe" : "";

function run(command, ...args) {
  return execFileSync(command, args, { encoding: "utf8", stdio: "pipe" });
}

function build(name) {
  const source = `conformance/programs/e2-${name}`;
  const tsDir = join(work, `${name}-ts`);
  const nativeDir = join(work, `${name}-native`);
  // Build and run can both succeed with an incomplete receipt.
  console.log(`Cross-checking ${source}`);
  run(accord, "check", source, "--cross-check");
  run(accord, "build", source, "--out", tsDir);
  run(accord, "build", source, "--target", "native", "--out", nativeDir);
  const nativeExe = join(nativeDir, `e2-${name}${exeSuffix}`);
  return [
    (...args) => run(accord, "run", source, "--", ...args),
    (...args) => run(process.execPath, join(tsDir, "accord-main.ts"), ...args),
    (...args) => run(nativeExe, ...args),
  ];
}

try {
  const [interpret, node, native] = build("scorer");
  assert.equal(controls.length, 3);
  const observations = join(work, "observations.json");
  const inputs = [observations, `${review}/answer-key.json`, `${review}/allocation.csv`];
  for (const [i, { rows, expected }] of controls.entries()) {
    writeFileSync(observations, JSON.stringify(rows));
    const nodeOut = node(...inputs);
    const nativeOut = native(...inputs);
    assert.equal(nativeOut, nodeOut, "scorer output differs between Node and native");
    const report = JSON.parse(nativeOut);
    assert.equal(report.complete, expected.complete);
    assert.equal(report.pass_mark_met, expected.pass_mark_met);
    if (i === 0) {
      assert.equal(nativeOut, interpret(...inputs), "scorer output differs between interpreter and native");
      // The two generators draw different samples. For this control even
      // the interval endpoints agree after parsing the JSON numbers.
      assert.deepEqual(report, golden("control"));
    }
    console.log(`Scored ${rows.length} observations (Node + native), pass mark ${report.pass_mark_met}`);
  }
  // The old unit tests used invented reviewer assignments. Transfer only
  // the measurements to a real slot so an allocation error cannot pass them.
  const slot = controls[0].rows.find(row => row.first_valid_seconds === null);
  assert.ok(slot);
  const invalid = tests.test_invalid_measurements_are_rejected;
  assert.equal(invalid.length, 4);
  for (const { rows: [{ seconds, confidence }] } of invalid) {
    writeFileSync(observations, JSON.stringify([{ ...slot, seconds, confidence }]));
    assert.throws(() => node(...inputs), { status: 1, stderr: /^Invalid observations,/ });
    assert.throws(() => native(...inputs), { status: 1, stderr: /^Invalid observations,/ });
  }
  const [matInterp, matNode, matNative] = build("materials");
  const interpOut = matInterp(accord);
  const nodeOut = matNode(accord);
  const nativeOut = matNative(accord);
  assert.equal(nativeOut, nodeOut, "materials output differs between Node and native");
  assert.equal(nativeOut, interpOut, "materials output differs between interpreter and native");
  process.stdout.write(nativeOut);
} finally {
  rmSync(work, { recursive: true, force: true });
}
