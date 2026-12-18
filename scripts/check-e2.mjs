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

function run(command, ...args) {
  return execFileSync(command, args, { encoding: "utf8", stdio: "pipe" });
}

function build(name) {
  const source = `conformance/programs/e2-${name}`;
  const directory = join(work, name);
  // Build and run can both succeed with an incomplete receipt.
  console.log(`Cross-checking ${source}`);
  run(accord, "check", source, "--cross-check");
  run(accord, "build", source, "--out", directory);
  return [
    (...args) => run(accord, "run", source, "--", ...args),
    (...args) => run(process.execPath, join(directory, "accord-main.ts"), ...args),
  ];
}

try {
  const [interpret, node] = build("scorer");
  assert.equal(controls.length, 3);
  const observations = join(work, "observations.json");
  const inputs = [observations, `${review}/answer-key.json`, `${review}/allocation.csv`];
  for (const [i, { rows, expected }] of controls.entries()) {
    writeFileSync(observations, JSON.stringify(rows));
    const output = node(...inputs);
    const report = JSON.parse(output);
    assert.equal(report.complete, expected.complete);
    assert.equal(report.pass_mark_met, expected.pass_mark_met);
    if (i === 0) {
      assert.ok(output === interpret(...inputs), "scorer output differs between runtimes");
      // The two generators draw different samples. For this control even
      // the interval endpoints agree after parsing the JSON numbers.
      assert.deepEqual(report, golden("control"));
    }
    console.log(`Scored ${rows.length} observations, pass mark ${report.pass_mark_met}`);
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
  }
  for (const check of build("materials")) {
    process.stdout.write(check(accord));
  }
} finally {
  rmSync(work, { recursive: true, force: true });
}
