const { target } = require("./target.cjs"),
  { source } = require("./source.cjs"),
  assert = require("node:assert/strict");
const { probe, replay, replays } = require("./replay.cjs");
const s = source(JSON.parse(probe("overflow-add-i32", "grow")));
const mod = probe("overflow-add-i32");
const orig = mod.split("; grow\n")[1].split("\n}")[0] + "\n}";
const changed = orig.replace(
  "  br label %start",
  "  %lo = load i8, ptr %slot.0\n  store i32 0, ptr %slot.0\n  store i8 %lo, ptr %slot.0\n  br label %start",
);
replay("partial", "grow", "overflow-add-i32", s, mod, changed, [["256"]], true);
console.log(replays);
assert.throws(() => target(changed, s, mod), /memory width/);
for (const bad of [
  orig.replace("i64 23)", "i64 300)"),
  orig.replace("@accord.message.0, i64 23", "@accord.message.1, i64 20"),
]) {
  assert.throws(() => target(bad, s, mod), /invalid stop buffer length/);
}
