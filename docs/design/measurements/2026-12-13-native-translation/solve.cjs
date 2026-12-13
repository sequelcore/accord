const { spawnSync } = require("node:child_process"),
  fs = require("node:fs"),
  assert = require("node:assert/strict");
const engines = [
  [process.env.ACCORD_Z3, "-in", "-smt2"],
  [process.env.ACCORD_CVC5, "--lang=smt2", "--produce-models"],
];
const queries = [];
function answer(r, model) {
  if (r.error?.code === "ETIMEDOUT") return "timeout";
  if (r.error || r.status !== 0 || r.stderr.trim()) return "error";
  const s = r.stdout.trim();
  if (/^(sat|unsat|unknown)$/.test(s))
    return model && s === "sat" ? "error" : s;
  return model && /^sat\s+\((?:\s*\(x\d+\s+#[bx][0-9a-fA-F]+\)\s*)+\)$/.test(s)
    ? "sat"
    : "error";
}
function classify(a, b) {
  for (const x of ["error", "timeout", "unknown"])
    if (a === x || b === x) return x;
  return a === b ? a : "disagreement";
}
for (const [a, b, want] of [
  ["unknown", "unsat", "unknown"],
  ["sat", "unsat", "disagreement"],
  ["unsat\n(error)", "unsat", "error"],
  ["unsat", "unknown", "unknown"],
]) {
  const parse = (stdout) => answer({ status: 0, stdout, stderr: "" }, false);
  assert.equal(classify(parse(a), parse(b)), want);
}
function query(
  name,
  s,
  predicate,
  expected,
  { model = false, timeout = 10000 } = {},
) {
  const script = [
    "(set-logic QF_BV)",
    "(set-option :produce-models true)",
    ...s.args.map((a) => "(declare-const " + a + " (_ BitVec " + s.iw + "))"),
    "(assert " + predicate + ")",
    "(check-sat)",
    ...(model ? ["(get-value (" + s.args.join(" ") + "))"] : []),
    "(exit)",
    "",
  ].join("\n");
  assert(!queries.some((q) => q.name === name));
  fs.writeFileSync("out/" + name + ".smt2", script);
  const outputs = engines.map(([cmd, ...args]) => {
    const t = Date.now(),
      r = spawnSync(cmd, args, { input: script, encoding: "utf8", timeout });
    return {
      ans: answer(r, model),
      ms: Date.now() - t,
      out: r.stdout,
      err: r.stderr,
      error: r.error?.code,
    };
  });
  const result = classify(...outputs.map((o) => o.ans));
  queries.push({ name, result, expected, outputs });
  fs.writeFileSync("out/queries.json", JSON.stringify(queries, null, 2));
  assert.equal(result, expected, name + JSON.stringify(outputs));
  if (model)
    return outputs.map((o) => {
      const entries = [...o.out.matchAll(/\((x\d+)\s+#([bx])([\da-fA-F]+)\)/g)];
      assert.equal(entries.length, s.args.length);
      return s.args.map((a) => {
        const [, , base, digits] = entries.find((e) => e[1] === a);
        assert.equal(digits.length * (base === "b" ? 1 : 4), s.iw);
        return (s.input === "u8" ? BigInt.asUintN : BigInt.asIntN)(
          s.iw,
          BigInt("0" + base + digits),
        ).toString();
      });
    });
}
module.exports = { query, queries };
