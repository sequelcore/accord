const fs = require("node:fs"),
  path = require("node:path"),
  cp = require("node:child_process"),
  assert = require("node:assert/strict"),
  crypto = require("node:crypto");
const { revision, controls } = require("./plan.json");
const tmp = fs.mkdtempSync(
  path.join(require("node:os").tmpdir(), "accord-translation-"),
);
console.log("Evidence directory", tmp);
const run = (cmd, args) => cp.execFileSync(cmd, args, { stdio: "inherit" });
const root = cp
  .execFileSync("git", ["rev-parse", "--show-toplevel"], { encoding: "utf8" })
  .trim();
const fixtures = [...new Set(Object.values(controls).map(([stem]) => stem))];
run("git", [
  "-C",
  root,
  "archive",
  "-o",
  path.join(tmp, "snapshot.tar"),
  revision,
  "Cargo.toml",
  "Cargo.lock",
  "rust-toolchain.toml",
  "crates",
  ...fixtures.map((f) => "conformance/native/" + f + "/main.accord"),
]);
process.chdir(tmp);
process.env.CARGO_TARGET_DIR = path.join(tmp, "target");
run("tar", ["-xf", "snapshot.tar"]);
for (const stem of fixtures)
  fs.copyFileSync(
    "conformance/native/" + stem + "/main.accord",
    stem + ".accord",
  );
for (const f of [
  "bridge.rs",
  "probe.rs",
  "plan.json",
  "frozen.txt",
  "source.cjs",
  "target.cjs",
  "solve.cjs",
  "replay.cjs",
  "run.cjs",
  "challenge.cjs",
  "reproduce.cjs",
])
  fs.copyFileSync(path.join(__dirname, f), f);
fs.appendFileSync(
  "crates/accord/src/native.rs",
  '\ninclude!("../../../bridge.rs");\n',
);
fs.mkdirSync("crates/accord/src/bin", { recursive: true });
fs.copyFileSync("probe.rs", "crates/accord/src/bin/probe.rs");
run("cargo", ["build", "--offline", "--locked", "--bin", "probe"]);
run(process.execPath, ["run.cjs"]);
run(process.execPath, ["challenge.cjs"]);
const result = JSON.parse(fs.readFileSync("out/results.json"));
const q = JSON.parse(fs.readFileSync("out/queries.json"));
assert.equal(q.length, 62);
assert.equal(
  q.filter((x) => x.outputs.every((o) => o.ans === x.expected)).length,
  62,
);
assert.equal(result.results.filter(([, v]) => v === "agree").length, 12);
assert.equal(result.results.filter(([, v]) => v === "mismatch").length, 8);
assert.equal(result.replays.length, 55);
assert.equal(result.replays.filter((x) => x.ref !== x.actual).length, 16);
const digest = (f) =>
  crypto.createHash("sha256").update(fs.readFileSync(f)).digest("hex");
const files = [
  ...fs.readdirSync(".").filter((f) => fs.statSync(f).isFile()),
  ...fs.readdirSync("out").map((f) => "out/" + f),
  "target/debug/probe.exe",
];
const hashes =
  files
    .sort()
    .map((f) => digest(f) + "  " + f)
    .join("\n") + "\n";
fs.writeFileSync("hashes.txt", hashes);
const stable = files
  .filter((f) => !/\.(exe|tar)$|\/(queries|results)\.json$/.test(f))
  .sort();
fs.writeFileSync(
  "stable.txt",
  stable.map((f) => digest(f) + "  " + f).join("\n") + "\n",
);
console.log("Stable files SHA-256", digest("stable.txt"));
