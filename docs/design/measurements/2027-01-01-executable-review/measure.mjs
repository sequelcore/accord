// Run on a Windows x64 host. The build and the hand-written control share
// clang's linker and process startup. Only the comparison body is independent.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash, generateKeyPairSync, sign, verify } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = fileURLToPath(new URL(".", import.meta.url));
const [, , compiler, destination] = process.argv;
assert(compiler && destination, "usage: node measure.mjs <accord> <new output directory>");
assert.equal(process.platform, "win32");
assert.equal(process.arch, "x64");
const accord = resolve(compiler);
const out = resolve(destination);
mkdirSync(out);
const start = Date.now();
const deadline = start + 30 * 60_000;
const digest = bytes => createHash("sha256").update(bytes).digest("hex");
const read = path => readFileSync(path, "utf8").replaceAll("\r\n", "\n");
const hashFile = path => digest(readFileSync(path));
let invocations = 0;
let launches = 0;

function invoke(command, args, cwd, allowed) {
    if (command === accord) assert(++invocations <= 40);
    const timeout = deadline - Date.now();
    assert(timeout > 0, "elapsed time budget exceeded");
    const r = spawnSync(command, args, {
        cwd, timeout, encoding: "utf8", windowsHide: true,
        env: { ...process.env, ACCORD_LEDGER_DIR: join(cwd, "ledger") },
    });
    if (r.error) throw r.error;
    assert(allowed.includes(r.status), [command, ...args, r.status, r.stderr, r.stdout].join("\n"));
    return r;
}

function write(dir, name, data) {
    writeFileSync(join(dir, name + ".json"), JSON.stringify(data, null, 2) + "\n");
}

function checked(dir, args, allowed) {
    const r = invoke(accord, [...args, "--json"], dir, allowed);
    return { status: r.status, value: JSON.parse(r.stdout) };
}

const base = read(join(here, "threshold.accord"));
function edit(input, before, after) {
    assert.equal(input.split(before).length, 2, before);
    return input.replace(before, after);
}
const exact = "result == (if n >= 10 { 0 } else { 1 })";
const loose = edit(base, exact, "result == 0 implies n >= 10");
const shifted = source => edit(source, "\n    if n >= 10", "\n    if n > 10");
const machine = `machine Limit {
    state { n: i32, }
    init start() { next { n: 0 } }
    event add()
        requires n < 10
    {
        next { n: n + 1 }
    }
    invariant cap: n <= 10
    invariant nonnegative: n >= 0
}
`;
const programs = {
    base, same: base,
    rewrite: edit(base, exact, "result == (if n < 10 { 1 } else { 0 })"),
    loose,
    narrow: edit(edit(base, "0 <= n", "1 <= n"), "if n > 255", "if n < 1 or n > 255"),
    fewer: edit(base, "example threshold(n: 11) == 0\n", ""),
    revised: edit(edit(loose, "\n    if n >= 10", "\n    if n > 11"), "11) == 0", "11) == 1"),
    wrong: shifted(base),
    shifted: shifted(loose),
    machine,
    dropped: edit(machine, "    invariant cap: n <= 10\n", ""),
};
const runs = {};
for (const [name, program] of Object.entries(programs)) {
    const dir = join(out, name);
    mkdirSync(dir);
    const path = join(dir, "main.accord");
    writeFileSync(path, program);
    const check = checked(dir, ["check", "main.accord", "--cross-check"], [0, 1, 3]);
    write(dir, "check", check.value);
    assert.equal(check.value.receipt, 19, name);
    // A valid but underspecified contract can itself produce a review finding.
    if (["loose", "revised", "shifted"].includes(name) && check.status === 3) {
        assert(check.value.diagnostics.some(d => d.code === "ACC0006"));
        assert(check.value.definitions.every(d => d.obligations.every(o => o.outcome === "proved")));
    } else {
        assert.equal(check.status, name === "wrong" ? 1 : 0, name);
    }
    const d = check.value.definitions.find(d => d.name === "threshold" || d.name === "Limit");
    assert(d, name);
    assert(d.examples.every(e => e.run === "passed"), name);
    if (name === "wrong") {
        assert(d.obligations.some(o => o.outcome === "refuted" &&
            o.counterexample.some(v => v.name === "n" && v.value === "10")),
            "missing computation fault at the threshold");
    }
    runs[name] = { dir, path, definition: d, report: check.value };
}
const comparisons = [];
function compare(a, b, verdict, change, exampleChanges = []) {
    const prev = runs[a];
    const next = runs[b];
    const diff = checked(out, ["diff", prev.path, next.path], [0, 1, 3]);
    const report = diff.value;
    write(out, a + "-" + b, report);
    assert.equal(report.verdict, verdict, b);
    assert.equal(diff.status, { kept: 0, weakened: 1, undecided: 3 }[verdict]);
    const member = [...report.functions, ...report.machines].find(d => d.name === next.definition.name);
    assert.equal(member?.change, change, b);
    assert.deepEqual(report.examples.map(e => e.change).sort(), exampleChanges.toSorted(), b);
    const d = next.definition;
    const sameReview = prev.definition.review_hash === d.review_hash;
    if (b === "same") assert(sameReview);
    comparisons.push({
        before: a, after: b, verdict, change, examples: exampleChanges,
        witness: member.loosening, sameReview, sameDefinition: prev.definition.hash === d.hash,
        standing: d.standing, strength: d.strength,
    });
    return member.loosening;
}

compare("base", "same", "kept", "equivalent");
compare("base", "rewrite", "kept", "equivalent");
const weakness = compare("base", "loose", "weakened", "weaker");
assert(weakness.allows);
const domain = compare("base", "narrow", "weakened", "weaker");
assert.deepEqual(domain.rejects, [{ name: "n", value: "0" }]);
compare("base", "fewer", "weakened", "equivalent", ["removed"]);
compare("loose", "revised", "weakened", "equivalent", ["removed", "added"]);
compare("loose", "base", "kept", "stronger");
compare("machine", "dropped", "weakened", "weaker");
compare("base", "wrong", "kept", "equivalent");
compare("base", "shifted", "weakened", "weaker");
write(out, "comparisons", comparisons);

function build(name) {
    const { dir, report } = runs[name];
    const bad = name === "wrong";
    const r = invoke(accord, ["build", "main.accord", "--target", "native", "--out", "build"],
        dir, bad ? [1] : [0]);
    const path = file => join(dir, "build", file);
    if (bad) {
        assert(!existsSync(path("main.exe")));
        write(dir, "refusal", { status: r.status, reason: r.stderr });
        return;
    }
    const receiptPath = path("main.receipt.json");
    const receipt = JSON.parse(read(receiptPath));
    assert.equal(receipt.native.equivalence, "tested");
    // Builds omit the mutation review. Compare the source identities and
    // evidence they share, and keep both sets of review identities.
    const common = r => r.definitions.map(d => ({
        name: d.name, hash: d.hash,
        obligations: d.obligations.map(o => [o.key, o.outcome]),
        examples: d.examples.map(e => [e.text, e.run]),
    }));
    assert.deepEqual(common(receipt), common(report));
    const reviews = r => r.definitions.map(d => [d.name, d.review_hash]);
    write(dir, "reviews", { check: reviews(report), build: reviews(receipt) });
    const exe = path(receipt.native.executable);
    assert.equal(exe, path("main.exe"));
    return { exe, record: {
        source: hashFile(runs[name].path), receipt: hashFile(receiptPath),
        ir: hashFile(path(receipt.native.ir)), executable: hashFile(exe),
    } };
}

build("wrong");
const good = build("base");
const other = build("shifted");
assert.notEqual(good.record.executable, other.record.executable);

// Fixed-order byte strings make the four local identifiers unambiguous.
// The key is separate from the material presented for verification.
const { publicKey, privateKey } = generateKeyPairSync("ed25519");
const message = record => Buffer.from(JSON.stringify([
    record.source, record.receipt, record.ir, record.executable,
]));
const seal = record => sign(null, message(record), privateKey);
const signature = seal(good.record);
const swapped = { ...good.record, executable: other.record.executable };
const defenses = {
    authorized: verify(null, message(good.record), publicKey, signature),
    sameReceipt: good.record.receipt === swapped.receipt,
    againstBaseline: hashFile(other.exe) === good.record.executable,
    selfReported: hashFile(other.exe) === swapped.executable,
    againstSignature: verify(null, message(swapped), publicKey, signature),
    wronglyApproved: verify(null, message(swapped), publicKey, seal(swapped)),
};
assert.deepEqual(defenses, { authorized: true, sameReceipt: true, againstBaseline: false,
    selfReported: true, againstSignature: false, wronglyApproved: true });
write(out, "authentication", { good: good.record, other: other.record, defenses });

const assembly = join(out, "direct.exe");
invoke(process.env.ACCORD_CLANG ?? "clang",
    [join(here, "threshold.s"), "-o", assembly], out, [0]);
function execute(exe) {
    const mismatches = [];
    for (let count = 0; count <= 256; count++) {
        assert(++launches <= 1100);
        const expected = count > 255 ? 2 : Number(count < 10);
        const actual = invoke(exe, Array(count).fill("x"), out, [0, 1, 2]).status;
        if (actual !== expected) mismatches.push({ count, expected, actual });
    }
    return mismatches;
}
const results = {
    correct: execute(good.exe), shifted: execute(other.exe), assembly: execute(assembly),
};
write(out, "execution", {
    results, launches, invocations, elapsedMs: Date.now() - start,
    node: process.version, compiler: hashFile(accord), assembly: hashFile(assembly),
});
assert.deepEqual(results.correct, []);
assert.deepEqual(results.shifted, [{ count: 10, expected: 0, actual: 1 }]);
assert.deepEqual(results.assembly, []);
console.log({ invocations, launches, results, defenses });
