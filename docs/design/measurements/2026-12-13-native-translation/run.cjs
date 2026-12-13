const fs = require("node:fs"),
  assert = require("node:assert/strict"),
  cp = require("node:child_process");
const { source, bv, bounds } = require("./source.cjs"),
  { target } = require("./target.cjs");
const { query, queries } = require("./solve.cjs"),
  { probe, replay, replays } = require("./replay.cjs");
const start = Date.now(),
  read = (f) => fs.readFileSync(f, "utf8"),
  write = (f, x) => fs.writeFileSync("out/" + f, x);
for (const l of read("frozen.txt").trim().split(/\r?\n/)) {
  const [h, f] = l.split(" ");
  assert.equal(
    require("node:crypto")
      .createHash("sha256")
      .update(fs.readFileSync(f))
      .digest("hex"),
    h.toLowerCase(),
  );
}
fs.mkdirSync("out");
const { controls } = require("./plan.json"),
  inventory = {},
  results = [];
const coverage = Object.fromEntries(
  Object.keys(controls).map((n) => [n, "not run"]),
);
process.on("exit", () =>
  write("coverage.json", JSON.stringify(coverage, null, 2)),
);
function frozen(s, kind) {
  const [min, max] = bounds(s.input),
    b = (n) => bv(n, s.iw);
  switch (kind) {
    case "all":
      return "true";
    case "belowMax":
      return "(distinct x0 " + b(max) + ")";
    case "aboveMin":
      return "(distinct x0 " + b(min) + ")";
    case "box":
      return (
        "(and " +
        s.args
          .map(
            (a) =>
              "(bvsge " +
              a +
              " " +
              b(-999) +
              ") (bvsle " +
              a +
              " " +
              b(999) +
              ")",
          )
          .join(" ") +
        ")"
      );
    case "singleton":
      return "(and (= x0 " + b(3037000499) + ") (= x1 " + b(3037000499) + "))";
    default:
      throw Error(kind);
  }
}
function behavior(id, n, body, diff, model = inventory[n].s) {
  const { mod, stem, xs } = inventory[n],
    s = model;
  const t = target(body, s, mod);
  const stop = "(distinct " + s.stop + " " + t.stop + ")";
  const value =
    "(and (not " +
    s.stop +
    ") (not " +
    t.stop +
    ") (distinct " +
    s.val +
    " " +
    t.val +
    "))";
  const pred = "(and " + s.domain + " (or " + stop + " " + value + "))";
  const witnesses = query(id + "-behavior", s, pred, diff ? "sat" : "unsat", {
    model: diff,
  });
  if (id !== "narrow") replay(id, n, stem, s, mod, body, witnesses || xs, diff);
  results.push([id, diff ? "mismatch" : id === "narrow" ? "masked" : "agree"]);
  console.log(id, results.at(-1)[1], witnesses || "");
}
for (const [n, [stem, type, kind, samples]] of Object.entries(controls)) {
  coverage[n] = "incomplete";
  const text = probe(stem, n),
    s = source(JSON.parse(text)),
    mod = probe(stem);
  write(n + ".json", text);
  write(stem + ".module", mod);
  const pieces = mod.split("; " + n + "\n");
  assert.equal(pieces.length, 2);
  const body = pieces[1].split("\n}")[0] + "\n}";
  assert.equal(s.input, type);
  assert.equal(s.args.length, samples[0].split(" ").length);
  assert.equal(s.w, n.startsWith("compare_") ? 32 : s.iw);
  query(n + "-domain", s, s.domain, "sat");
  query(
    n + "-range",
    s,
    "(distinct " + s.domain + " " + frozen(s, kind) + ")",
    "unsat",
  );
  const xs = [],
    checks = samples.map((line) => {
      const x = line.split(" "),
        ref = probe(stem, n, ...x);
      if (ref !== "excluded") xs.push(x);
      const p =
        ref === "excluded"
          ? "(not " + s.domain + ")"
          : "(and " +
            s.domain +
            " " +
            (ref === "stop"
              ? s.stop
              : "(and (not " +
                s.stop +
                ") (= " +
                s.val +
                " " +
                bv(ref, s.w) +
                "))") +
            ")";
      return (
        "(and " +
        s.args.map((a, i) => "(= " + a + " " + bv(x[i], s.iw) + ")").join(" ") +
        " (not " +
        p +
        "))"
      );
    });
  assert(xs.length);
  query(n + "-source", s, "(or " + checks.join(" ") + ")", "unsat");
  inventory[n] = { s, mod, body, xs, stem };
  try {
    behavior(n, n, body, false);
    coverage[n] = "agree";
  } catch (error) {
    coverage[n] = error.message;
    throw error;
  }
}
const mutations = [
  ["operand", "grow", ", i32 1)", ", i32 2)"],
  ["signedness", "less", "llvm.usub", "llvm.ssub"],
  [
    "reverse",
    "spread",
    /label (%then\.\d+), label (%else\.\d+)/,
    "label $2, label $1",
  ],
  ["missing", "grow", /br i1 %[^,]+,/, "br i1 false,"],
  ["pilot", "spread", "icmp sge", "icmp uge"],
  [
    "phi",
    "compare_u8",
    /\[ 1, (%then\.\d+) \], \[ 0, (%else\.\d+) \]/,
    "[ 0, $1 ], [ 1, $2 ]",
  ],
  ["negation", "flip", "i64 0, i64 %param.0", "i64 1, i64 %param.0"],
  ["multiply", "product", "i64 %param.0, i64 %param.1", "i64 %param.0, i64 1"],
];
let missing;
for (const [id, n, from, to] of mutations) {
  const orig = inventory[n].body,
    body = orig.replace(from, to);
  assert.notEqual(body, orig);
  behavior(id, n, body, true);
  if (id === "missing") missing = body;
}
const { stem, body, s } = inventory.grow;
for (const [id, req] of [
  ["narrow", "n < 2147483647"],
  ["impossible", "n < 0 and n >= 0"],
]) {
  const file = "out/" + id;
  write(
    id + ".accord",
    read(stem + ".accord").replace("-> i32", "-> i32\n    requires " + req),
  );
  const changed = source(JSON.parse(probe(file, "grow")));
  assert.equal(changed.val, s.val);
  assert.equal(changed.stop, s.stop);
  query(
    id + "-lost",
    s,
    "(and " + s.domain + " (not " + changed.domain + "))",
    "sat",
  );
  query(
    id + "-domain",
    changed,
    changed.domain,
    id === "narrow" ? "sat" : "unsat",
  );
  if (id === "narrow") behavior(id, "grow", missing, false, changed);
  else results.push([id, "refused"]);
}
for (const [name, edited, why] of [
  [
    "poison",
    body.replace(/ret i32 %\S+/, "ret i32 poison"),
    /unsupported operand poison/,
  ],
  [
    "instruction",
    body.replace("entry:", "entry:\n  %unused = freeze i32 0"),
    /freeze/,
  ],
]) {
  write(name + ".body", edited);
  assert.throws(() => target(edited, s, inventory.grow.mod), why);
  results.push([name, "unsupported"]);
}
query("timeout", s, s.domain, "timeout", { timeout: 1 });
const versions = [
  process.version,
  ...[
    "rustc",
    "cargo",
    "clang",
    process.env.ACCORD_Z3,
    process.env.ACCORD_CVC5,
  ].map(
    (cmd) =>
      cp
        .execFileSync(cmd, ["--version"], { encoding: "utf8" })
        .split(/\r?\n/)[0],
  ),
];
assert.match(versions[4], /^Z3 version 5\.4\.1\b/);
assert.match(versions[5], /^cvc5 1\.4\.2\b/);
const summary = {
  versions,
  ms: Date.now() - start,
  results,
  replays,
  queries: queries.length,
};
write("results.json", JSON.stringify(summary, null, 2));
console.log(
  versions,
  results.length,
  queries.length,
  replays.length,
  summary.ms,
);
