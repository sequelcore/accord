const { execFileSync, spawnSync } = require("node:child_process"),
  fs = require("node:fs"),
  assert = require("node:assert/strict");
const replays = [];
const probe = (...args) =>
  execFileSync("./target/debug/probe.exe", args, {
    encoding: "utf8",
    timeout: 10000,
  }).trim();
function replay(id, n, stem, s, module, body, xs, diff) {
  const path = "out/" + id;
  const sym = "@accord.fn." + s.index;
  const lines = module
    .split("\n")
    .filter((l) => /^(@accord\.message\.|declare )/.test(l));
  lines.push(
    body,
    "define i64 @probe(" + s.args.map((x) => "i64 %" + x).join(", ") + ") {",
  );
  if (s.iw < 64)
    for (const x of s.args)
      lines.push("%arg" + x + " = trunc i64 %" + x + " to i" + s.iw);
  lines.push(
    "%r = call i" +
      s.w +
      " " +
      sym +
      "(" +
      s.args
        .map((x) => "i" + s.iw + " %" + (s.iw < 64 ? "arg" : "") + x)
        .join(", ") +
      ")",
  );
  if (s.w < 64)
    lines.push(
      "%wide = " + (s.w === 8 ? "zext" : "sext") + " i" + s.w + " %r to i64",
    );
  lines.push("ret i64 " + (s.w === 64 ? "%r" : "%wide"), "}", "");
  fs.writeFileSync(path + ".ll", lines.join("\n"));
  fs.writeFileSync(
    path + ".c",
    "#include <stdio.h>\n#include <stdlib.h>\nvoid accord_stop(void*p,long long n){exit(4);}\nextern long long probe(" +
      s.args.map(() => "long long").join(",") +
      ');\nint main(int argc,char**argv){printf("%lld",probe(' +
      s.args.map((_, i) => "strtoll(argv[" + (i + 1) + "],0,10)").join(",") +
      "));return 0;}\n",
  );
  execFileSync("clang", [
    "-O0",
    "-Wno-override-module",
    path + ".ll",
    path + ".c",
    "-o",
    path + ".exe",
  ]);
  for (const x of xs) {
    const ref = probe(stem, n, ...x);
    assert.notEqual(ref, "excluded");
    const r = spawnSync("./" + path + ".exe", x, {
      encoding: "utf8",
      timeout: 3000,
    });
    assert([0, 4].includes(r.status));
    const actual = r.status === 4 ? "stop" : r.stdout.trim();
    assert(/^(stop|-?\d+)$/.test(actual));
    replays.push({ id, n, x, ref, actual });
    assert.equal(ref !== actual, diff);
  }
}
module.exports = { replay, replays, probe };
