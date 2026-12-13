const ok = require("node:assert/strict");
const bv = (n, w) => "(_ bv" + BigInt.asUintN(w, BigInt(n)) + " " + w + ")";
const ite = (p, a, b) => "(ite " + p + " " + a + " " + b + ")";
function target(body, { args, w, iw, index }, moduleText) {
  const messages = new Map();
  for (const [, symbol, length] of moduleText.matchAll(
    /^(@accord\.message\.\d+) = private unnamed_addr constant \[(\d+) x i8\] c"/gm,
  )) {
    ok(!messages.has(symbol));
    messages.set(symbol, length);
  }
  const lines = body
    .trim()
    .split("\n")
    .map((x) => x.trim());
  const [, width, par] = lines
    .shift()
    .match(/^define internal i(\d+) @accord\.fn\.\d+\((.*)\) \{$/);
  ok(lines.length < 300);
  ok(body.includes("@accord.fn." + index + "("));
  ok.equal(+width, w);
  ok.equal(lines.pop(), "}");
  const env = new Map(),
    blocks = new Map(),
    seen = new Set();
  let block;
  ok.equal(par.split(", ").length, args.length);
  par.split(", ").forEach((p, i) => {
    const [t, n] = p.split(" ");
    ok.equal(t, "i" + iw);
    env.set(n, args[i]);
  });
  ok.equal(env.size, args.length);
  for (const l of lines) {
    if (l.endsWith(":")) {
      block = [];
      ok(!blocks.has(l.slice(0, -1)));
      blocks.set(l.slice(0, -1), block);
    } else block.push(l);
  }
  function walk(label, prev, path) {
    ok(!path.includes(label));
    seen.add(label);
    const m = new Map(prev),
      ls = blocks.get(label);
    function get(x, k = w) {
      if (/^-?\d+$/.test(x)) return bv(x, k);
      if (x === "true" || x === "false") return x;
      ok(m.has(x) && m.get(x) != null, "unsupported operand " + x);
      return m.get(x);
    }
    const go = (b) => walk(b, m, [...path, label]);
    for (const [i, l] of ls.entries()) {
      const [id, r] = l.includes(" = ") ? l.split(" = ") : [null, l];
      let a;
      if (r === "alloca i" + iw) m.set(id, null);
      else if ((a = r.match(/^store i(\d+) (\S+), ptr (\S+)$/))) {
        ok.equal(+a[1], iw, "unsupported memory width");
        ok(m.has(a[3]) && m.get(a[3]) === null, "only initial slot stores");
        m.set(a[3], get(a[2], iw));
      } else if ((a = r.match(/^load i(\d+), ptr (\S+)$/))) {
        ok.equal(+a[1], iw, "unsupported memory width");
        m.set(id, get(a[2]));
      } else if (
        (a = r.match(
          /^call \{i(\d+), i1\} @llvm\.([su])(add|sub|mul)\.with\.overflow\.i\1\(i\1 (\S+), i\1 (\S+)\)$/,
        ))
      ) {
        ok.equal(+a[1], w);
        const x = get(a[4]),
          y = get(a[5]),
          add = a[3] === "add",
          v = "(bv" + a[3] + " " + x + " " + y + ")";
        const neg = (x) => "(bvslt " + x + " " + bv(0, w) + ")";
        const extend = (z) => "((_ sign_extend " + w + ") " + z + ")";
        if (a[3] === "mul") ok.equal(a[2], "s");
        const ov =
          a[3] === "mul"
            ? "(distinct (bvmul " +
              extend(x) +
              " " +
              extend(y) +
              ") " +
              extend(v) +
              ")"
            : a[2] === "u"
              ? "(bvult " + (add ? v + " " + x : x + " " + y) + ")"
              : "(and (" +
                (add ? "=" : "distinct") +
                " " +
                neg(x) +
                " " +
                neg(y) +
                ") (distinct " +
                neg(x) +
                " " +
                neg(v) +
                "))";
        m.set(id, [v, ov]);
      } else if ((a = r.match(/^extractvalue \{i\d+, i1\} (\S+), ([01])$/))) {
        ok(Array.isArray(get(a[1])));
        m.set(id, get(a[1])[a[2]]);
      } else if (
        (a = r.match(/^phi i(\d+) \[ (\S+), %(\S+) \], \[ (\S+), %(\S+) \]$/))
      ) {
        ok.equal(+a[1], w);
        ok.equal(i, 0);
        const from = path.at(-1);
        ok((from === a[3]) !== (from === a[5]));
        m.set(id, get(from === a[3] ? a[2] : a[4]));
      } else if (
        (a = r.match(/^icmp ([su](?:ge|gt|le|lt)|eq|ne) i(\d+) (\S+), (\S+)$/))
      ) {
        ok.equal(+a[2], iw, "unsupported comparison width");
        m.set(
          id,
          "(" +
            ({ eq: "=", ne: "distinct" }[a[1]] || "bv" + a[1]) +
            " " +
            get(a[3], iw) +
            " " +
            get(a[4], iw) +
            ")",
        );
      } else if (
        (a = r.match(
          /^call void @accord_stop\(ptr (@accord\.message\.\d+), i64 (\d+)\)$/,
        ))
      ) {
        ok.equal(messages.get(a[1]), a[2], "invalid stop buffer length");
        ok.equal(i, ls.length - 2);
        ok.equal(ls[i + 1], "ret i" + w + " 0");
        return { stop: "true", val: bv(0, w) };
      } else {
        ok.equal(i, ls.length - 1, l);
        if ((a = r.match(/^br label %(\S+)$/))) return go(a[1]);
        if ((a = r.match(/^br i1 (\S+), label %(\S+), label %(\S+)$/))) {
          const p = get(a[1]),
            t = go(a[2]),
            f = go(a[3]);
          return { stop: ite(p, t.stop, f.stop), val: ite(p, t.val, f.val) };
        }
        if ((a = r.match(/^ret i\d+ (\S+)$/)))
          return { stop: "false", val: get(a[1]) };
        throw Error("unsupported " + l);
      }
    }
    throw Error("missing terminator");
  }
  const out = walk("entry", env, []);
  ok.equal(seen.size, blocks.size);
  return out;
}
module.exports = { target };
