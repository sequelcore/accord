const assert = require("node:assert/strict");
const width = (t) => Number(t.slice(1));
const bv = (n, w) => "(_ bv" + BigInt.asUintN(w, BigInt(n)) + " " + w + ")";
function bounds(t) {
  const n = 1n << BigInt(width(t) - (t === "u8" ? 0 : 1));
  return [t === "u8" ? 0n : -n, n - 1n];
}
function source(f) {
  const input = f.args[0].type,
    w = width(f.type),
    iw = width(input);
  const args = f.args.map((a, i) => {
    assert.equal(a.type, input);
    return "x" + i;
  });
  const names = f.args.map((a) => a.name);
  const pure = (v) => ({ v, stop: "false" });
  function evaluate(e, t) {
    const [op, a, b, c] = e,
      k = width(t),
      [min, max] = bounds(t);
    if (op === "var") {
      assert.equal(t, input);
      assert(names.includes(a));
      return pure(args[names.indexOf(a)]);
    }
    if (op === "lit" || (op === "neg" && a[0] === "lit")) {
      const n = op === "lit" ? BigInt(a) : -BigInt(a[1]);
      assert(n >= min && n <= max);
      return pure(bv(n, k));
    }
    if (op === "if") {
      const test = predicate(a),
        l = evaluate(b, t),
        r = evaluate(c, t);
      const pick = (key) => "(ite " + test + " " + l[key] + " " + r[key] + ")";
      return { v: pick("v"), stop: pick("stop") };
    }
    const l = op === "neg" ? pure(bv(0, k)) : evaluate(a, t),
      r = evaluate(op === "neg" ? a : b, t);
    const ext = (x) =>
      "((_ " +
      (t === "u8" ? "zero" : "sign") +
      "_extend " +
      k +
      ") " +
      x.v +
      ")";
    const cmd = { "+": "bvadd", "-": "bvsub", neg: "bvsub", "*": "bvmul" }[op];
    assert(cmd);
    const wide = "(" + cmd + " " + ext(l) + " " + ext(r) + ")";
    return {
      v: "((_ extract " + (k - 1) + " 0) " + wide + ")",
      stop:
        "(or " +
        l.stop +
        " " +
        r.stop +
        " (bvslt " +
        wide +
        " " +
        bv(min, 2 * k) +
        ") (bvsgt " +
        wide +
        " " +
        bv(max, 2 * k) +
        "))",
    };
  }
  function predicate([op, a, b]) {
    if (op === "and") return "(and " + predicate(a) + " " + predicate(b) + ")";
    const x = evaluate(a, input),
      y = evaluate(b, input);
    assert.equal(x.stop, "false");
    assert.equal(y.stop, "false");
    const cmp = { "<": "lt", "<=": "le", ">": "gt", ">=": "ge" }[op];
    const cmd = cmp
      ? (input === "u8" ? "bvu" : "bvs") + cmp
      : { "==": "=", "!=": "distinct" }[op];
    assert(cmd);
    return "(" + cmd + " " + x.v + " " + y.v + ")";
  }
  const domain = f.requires.length
    ? "(and " + f.requires.map(predicate).join(" ") + ")"
    : "true";
  const { v, stop } = evaluate(f.body, f.type);
  return { args, w, iw, input, domain, val: v, stop, index: f.index };
}
module.exports = { source, bv, bounds };
