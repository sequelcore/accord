//! `accord build`: each case in `conformance/typescript` is a program in its
//! `src` folder. The modules it emits must equal its `out` folder exactly, and
//! a case without an `out` folder must be refused.

use std::fs;
use std::path::{Path, PathBuf};

use accord::{Solvers, build};

/// The files in `dir` with extension `extension`, by name, each with its text.
fn files(dir: &Path, extension: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("{}: {error}", dir.display()))
        .map(|entry| entry.expect("readable entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == extension))
        .map(|path| {
            let name = path.file_name().expect("a name").to_string_lossy();
            (
                name.into_owned(),
                fs::read_to_string(&path).expect("readable file"),
            )
        })
        .collect();
    found.sort();
    found
}

#[test]
fn every_case_emits_exactly_its_expected_modules() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/typescript");
    let mut cases: Vec<PathBuf> = fs::read_dir(&root)
        .expect("conformance/typescript exists")
        .map(|entry| entry.expect("readable entry").path())
        .filter(|path| path.is_dir())
        .collect();
    cases.sort();
    assert!(!cases.is_empty(), "no TypeScript cases found");
    for case in cases {
        let sources = accord::Sources::files(files(&case.join("src"), "accord"));
        let built = build(&sources, &solvers)
            .unwrap_or_else(|diagnostic| panic!("{}: {diagnostic:?}", case.display()));
        let expected = case.join("out");
        match built.modules {
            None => assert!(
                !expected.exists(),
                "{}: refused, standing {:?}",
                case.display(),
                built.report.standing
            ),
            Some(modules) => {
                assert!(
                    expected.exists(),
                    "{}: emitted, expected a refusal",
                    case.display()
                );
                // By name, as the expected modules are read.
                let mut got: Vec<(String, String)> = modules
                    .into_iter()
                    .map(|module| (module.name, module.source))
                    .collect();
                got.sort();
                let want = files(&expected, "ts");
                let names = |all: &[(String, String)]| -> Vec<String> {
                    all.iter().map(|(name, _)| name.clone()).collect()
                };
                assert_eq!(names(&got), names(&want), "{}", case.display());
                for ((name, got), (_, want)) in got.iter().zip(&want) {
                    assert_eq!(got, want, "{}/{name}", case.display());
                }
            }
        }
    }
}

#[test]
fn a_runtime_declaration_the_runtime_lacks_is_refused_before_anything_is_written() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    for (source, says) in [
        (
            "runtime type Clock\n\npub fn yes(ok: Bool) -> Bool\n{\n    ok\n}\n",
            "`accord build` provides no runtime type `Clock`",
        ),
        (
            "runtime fn width(text: Text) -> i64\n\npub fn yes(ok: Bool) -> Bool\n{\n    ok\n}\n",
            "`accord build` provides no runtime function `width`",
        ),
    ] {
        let refused = build(
            &accord::Sources::files(vec![("rule.accord".to_string(), source.to_string())]),
            &solvers,
        )
        .expect_err("refused");
        assert!(refused.message.contains(says), "{refused:?}");
    }
}

#[test]
fn a_group_builds_a_map() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let source = "pub fn reviewers(names: List<Text>) -> i64\n    ensures result <= length(names)\n{\n    length(group n in names by n)\n}\n";
    let built = build(
        &accord::Sources::files(vec![("group.accord".to_string(), source.to_string())]),
        &solvers,
    )
    .expect("group builds");
    assert!(built.modules.is_some());
}

#[test]
fn a_call_with_effects_inside_a_quantifier_is_refused_before_anything_is_written() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let source = "runtime fn write_stdout(text: Text) -> Bool / { stdout }\n\npub fn all_written(lines: List<Text>) -> Bool / { stdout }\n{\n    all line in lines: write_stdout(text: line)\n}\n";
    let refused = build(
        &accord::Sources::files(vec![("rule.accord".to_string(), source.to_string())]),
        &solvers,
    )
    .expect_err("refused");
    assert!(
        refused.message.contains(
            "doesn't write a call with effects inside `all`, `any` or `count` as TypeScript yet"
        ),
        "{refused:?}"
    );
}

#[test]
fn a_requires_that_calls_a_spec_function_is_refused_before_anything_is_written() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let source = "spec fn small(n: i64) -> Bool\n{\n    n < 10\n}\n\npub fn grow(n: i64) -> i64\n    requires small(n: n)\n{\n    n + 1\n}\n";
    let refused = build(
        &accord::Sources::files(vec![("rule.accord".to_string(), source.to_string())]),
        &solvers,
    )
    .expect_err("refused");
    assert!(
        refused
            .message
            .contains("doesn't write a `requires` that calls a spec function as TypeScript yet"),
        "{refused:?}"
    );
}

#[test]
fn a_pub_spec_function_is_never_written() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let source = "pub spec fn positive(n: i32) -> Bool\n{\n    n > 0\n}\n\npub fn above_zero(n: i32) -> Bool\n    ensures result == positive(n)\n{\n    n > 0\n}\n";
    let built = build(
        &accord::Sources::files(vec![("rule.accord".to_string(), source.to_string())]),
        &solvers,
    )
    .expect("written");
    let modules = built.modules.expect("every obligation proved");
    let module = &modules[0].source;
    assert!(module.contains("export function aboveZero("), "{module}");
    assert!(!module.contains("positive"), "{module}");
}

#[test]
fn what_a_fold_gives_is_written_with_a_name_typescript_spells() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let source = "machine Tally {\n    state {\n        n: i64,\n    }\n\n    init start() {\n        next { n: 0 }\n    }\n}\n\npub fn report(fed: Fed<Tally>) -> i64\n{\n    match fed {\n        | Ended(t)                         => t.n\n        | Interrupted(state: t, message: _) => t.n\n    }\n}\n";
    let built = build(
        &accord::Sources::files(vec![("rule.accord".to_string(), source.to_string())]),
        &solvers,
    )
    .expect("written");
    let modules = built.modules.expect("every obligation proved");
    let module = &modules[0].source;
    assert!(
        module.contains("export function report(fed: Fed$Tally): number"),
        "{module}"
    );
}

#[test]
fn a_fold_whose_machine_shares_a_name_with_a_function_is_refused() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let source = "runtime type Chunks\n\nruntime fn stdin_chunks() -> Chunks / { stdin }\n\nmachine Tally {\n    state {\n        n: i64,\n    }\n\n    init start() {\n        next { n: 0 }\n    }\n\n    event take(chunk: Bytes)\n        requires n + length(chunk) <= 1000\n    {\n        next { n: n + length(chunk) }\n    }\n}\n\nfn start() -> i64\n{\n    0\n}\n\npub fn size() -> i64 / { stdin }\n{\n    match fold chunk in stdin_chunks() from Tally.start(): take(chunk: chunk) {\n        | Ended(t) => t.n + start()\n        | Interrupted(state: t, message: _) => t.n\n    }\n}\n";
    let refused = build(
        &accord::Sources::files(vec![("rule.accord".to_string(), source.to_string())]),
        &solvers,
    )
    .expect_err("refused");
    assert!(
        refused
            .message
            .contains("`fn$start` is declared twice in the module this file becomes"),
        "{refused:?}"
    );
}

/// A `fold` of names that counts them in `seen`, whose `requires` ends with
/// `step_requires`, stopping when `until` holds.
fn names_fold(step_requires: &str, until: &str) -> String {
    format!(
        "runtime type Chunks
runtime type Items

runtime fn stdin_chunks() -> Chunks / {{ stdin }}
runtime fn items(chunks: Chunks, separator: u8, limit: i64) -> Items

record Seen {{
    names: i64,
}}

fn seen(r: Seen, name: Text) -> Seen
    requires 0 <= r.names and r.names < 1000000{step_requires}
{{
    Seen {{ names: if r.names < 999999 {{ r.names + 1 }} else {{ r.names }} }}
}}

fn main(args: List<Text>) -> i32 / {{ stdin }}
{{
    match fold name in items(chunks: stdin_chunks(), separator: 0, limit: 65536) from r = Seen {{ names: 0 }}: seen(r: r, name: name){until} {{
        | Ended(last) => 0
        | Interrupted(state: last, message: _) => 1
    }}
}}
"
    )
}

/// A `fold` of chunks through a private machine, with `invariant` among its
/// declarations and `take`'s `requires` ending with `take_requires`.
fn chunks_fold(invariant: &str, take_requires: &str) -> String {
    format!(
        "runtime type Chunks

runtime fn stdin_chunks() -> Chunks / {{ stdin }}

machine Counter {{
    state {{
        bytes: i64,
    }}
{invariant}
    init start() {{
        next {{ bytes: 0 }}
    }}

    event take(chunk: Bytes)
        requires bytes + length(chunk) <= 1000{take_requires}
    {{
        next {{ bytes: bytes + length(chunk) }}
    }}
}}

fn main(args: List<Text>) -> i32 / {{ stdin }}
{{
    match fold chunk in stdin_chunks() from Counter.start(): take(chunk: chunk) {{
        | Ended(t) => 0
        | Interrupted(state: t, message: _) => 1
    }}
}}
"
    )
}

const COUNTER: &str = "machine Counter {\n    state {\n        n: i64,\n    }\n\n    init start() {\n        next { n: 0 }\n    }\n";

#[test]
fn modules_check_maps_and_sets_at_runtime() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let cases = [
        (
            "a map in an exported function's requires",
            "pub fn allowed(k: i64) -> Bool\n    requires k in insert(Map.empty, k, true)\n{\n    true\n}\n".to_string(),
        ),
        (
            "a set in an exported function's requires",
            "pub fn allowed(k: i64) -> Bool\n    requires length(insert(Set.empty, k)) == 1\n{\n    true\n}\n".to_string(),
        ),
        (
            "a set inside `all` in an exported function's requires",
            "pub fn allowed(xs: List<i64>) -> Bool\n    requires all x in xs: x in insert(Set.empty, x)\n{\n    true\n}\n".to_string(),
        ),
        (
            "a set in a public machine's invariant",
            format!("pub {COUNTER}\n    invariant member: n in insert(Set.empty, n)\n}}\n"),
        ),
        (
            "a set in a public machine's event's requires",
            format!(
                "pub {COUNTER}\n    event bump(k: i64)\n        requires k in insert(Set.empty, k) and k == 1\n    {{\n        next {{ n: n }}\n    }}\n}}\n"
            ),
        ),
        (
            "a set in a fold step's requires",
            names_fold(" and r.names in insert(Set.empty, r.names)", ""),
        ),
        (
            "a set in a fold's until",
            names_fold("", " until r.names in insert(Set.empty, r.names)"),
        ),
        (
            "a set in the requires of the event a fold applies",
            chunks_fold("", " and bytes in insert(Set.empty, bytes)"),
        ),
    ];
    for (what, source) in cases {
        let built = build(
            &accord::Sources::files(vec![("rule.accord".to_string(), source)]),
            &solvers,
        )
        .expect(what);
        assert!(
            built.modules.is_some(),
            "{what}: {:?}",
            built.report.standing
        );
    }
}

#[test]
fn a_map_or_a_set_only_the_proofs_read_is_no_obstacle() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    // No module checks these, so each program is written without them.
    let cases = [
        (
            "a map in an ensures",
            "pub fn allowed(k: i64) -> Bool\n    ensures result == (k in insert(Map.empty, k, true))\n{\n    true\n}\n".to_string(),
        ),
        (
            "a map in a private function's requires",
            "fn allowed(k: i64) -> Bool\n    requires k in insert(Map.empty, k, true)\n{\n    true\n}\n\npub fn use_it(k: i64) -> Bool\n{\n    allowed(k: k)\n}\n".to_string(),
        ),
        (
            "a set in a private machine's invariant",
            format!(
                "{COUNTER}\n    invariant member: n in insert(Set.empty, n)\n}}\n\npub fn yes() -> Bool\n{{\n    true\n}}\n"
            ),
        ),
        (
            "a set in the invariant of the machine a fold feeds",
            chunks_fold("\n    invariant small: bytes in insert(Set.empty, bytes)\n", ""),
        ),
    ];
    for (what, source) in cases {
        let built = build(
            &accord::Sources::files(vec![("rule.accord".to_string(), source)]),
            &solvers,
        )
        .unwrap_or_else(|diagnostic| panic!("{what}: {diagnostic:?}"));
        let modules = built
            .modules
            .unwrap_or_else(|| panic!("{what}: {:?}", built.report.standing));
        let module = modules
            .iter()
            .find(|m| m.name == "rule.ts")
            .expect("the file's module");
        assert!(
            !module.source.contains("insert"),
            "{what}: {}",
            module.source
        );
    }
}

#[test]
fn text_boundary_counts_the_last_character_and_refuses_the_next() {
    runs(
        "text",
        r#"
        import assert from "node:assert/strict";
        import { width } from "./words.ts";
        assert.equal(width("\u{2FFFF}"), 1);
        assert.throws(() => width("\u{30000}"), RangeError);
        // JavaScript strings can also hold a lone UTF-16 surrogate.
        assert.throws(() => width("\uD800"), RangeError);
        "#,
    );
}

#[test]
fn keyed_boundaries_check_order_shape_and_exact_rationals() {
    let script = r#"
        import assert from "node:assert/strict";
        import { buckets, fractions, prices, same, size, tally } from "./maps.ts";
        const a = {num: 1n, den: 3n}, b = {num: 1n, den: 2n};
        assert.deepEqual(buckets([b, a, {...b}]), [[a, [1]], [b, [0, 2]]]);
        assert.deepEqual(fractions([b], a), [a, b]);
        assert.deepEqual(prices([[a, b]], {...a}), b);
        assert.throws(() => prices([[a, {num: 2n, den: 4n}]], a), RangeError);
        assert.throws(() => fractions([b, a], a), TypeError);
        assert.throws(() => fractions([a, {...a}], b), TypeError);
        assert.throws(() => size(Array(1)), TypeError);
        assert.throws(() => same([[1, ["z", "a"]]], []), TypeError);
        for (const bad of [[["k"]], [["k", 1, 2]], [["k", 1], ["k", 2]], [["z", 1], ["a", 2]]]) {
          assert.throws(() => tally(bad, "k"), TypeError);
        }
    "#;
    runs("maps", script);
}

/// Runs `script` in Node beside the modules the case `case` expects.
fn runs(case: &str, script: &str) {
    let node = std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".into());
    let output = std::process::Command::new(node)
        .current_dir(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("../../conformance/typescript/{case}/out")),
        )
        .args([
            "--experimental-strip-types",
            "--input-type=module",
            "-e",
            script,
        ])
        .output()
        .expect("Node runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn the_keys_of_bytes_are_a_fresh_uint8array() {
    runs(
        "maps",
        r#"
        import assert from "node:assert/strict";
        import { digits, large, listed, marked, members } from "./maps.ts";
        const held = Object.freeze([2, 9, 200]);
        const bytes = members(held);
        assert.ok(bytes instanceof Uint8Array);
        assert.deepEqual(bytes, Uint8Array.of(2, 9, 200));
        bytes[0] = 7;
        assert.deepEqual(members(held), Uint8Array.of(2, 9, 200));
        assert.deepEqual(marked([[0, true], [255, false]]), Uint8Array.of(0, 255));
        assert.deepEqual(members([]), new Uint8Array(0));
        assert.deepEqual(large(held), ["200"]);
        assert.deepEqual(digits(Uint8Array.of(9, 200)), ["9", "200"]);
        assert.equal(listed(held, 9, Uint8Array.of(2, 9, 200)), true);
        assert.equal(listed(held, 9, Uint8Array.of(9, 2, 200)), false);
        assert.throws(() => listed(held, 3, Uint8Array.of(3)), RangeError);
        "#,
    );
}

#[test]
fn a_function_or_a_parameter_named_as_a_helper_is_its_own() {
    runs(
        "helper-names",
        r#"
        import assert from "node:assert/strict";
        import * as m from "./helpers.ts";
        const early = { day: 1, points: 7 }, late = { day: 2, points: 1 };
        assert.equal(m.read("😀b"), "😀");
        assert.equal(m.read("cd"), "c");
        assert.equal(m.codePoints("😀b"), 2);
        assert.equal(m.textLength("😀b"), 2);
        assert.equal(m.textSlice("😀b"), "😀");
        assert.equal(m.isText("a"), false);
        assert.equal(m.textLess("a", "b"), true);
        assert.equal(m.lessSlot(early, late), true);
        assert.deepEqual(m.sortBy([late, early]), [early, late]);
        assert.deepEqual(m.groupBy(["b", "a", "b"]), [["a", ["a"]], ["b", ["b", "b"]]]);
        assert.equal(m.equal(early, { ...early }), true);
        assert.equal(m.safe(5), 5);
        assert.equal(m.total([5, 6]), 2);
        assert.equal(m.held(early), 7);
        assert.equal(m.booked([early], late), false);
        assert.equal(m.booked([early], { ...early }), true);
        assert.equal(m.sameItems(["a"], ["b"]), false);
        assert.equal(m.sameIndexed(["a", "b"], ["a", "b"]), true);
        assert.equal(m.sameCalled(["a"], ["a"]), true);
        "#,
    );
}

#[test]
fn membership_compares_what_the_list_holds() {
    runs(
        "membership",
        r#"
        import assert from "node:assert/strict";
        import * as m from "./membership.ts";
        const words = [["a"], ["b", "c"]];
        assert.equal(m.hasWords(words, ["b", "c"]), true);
        assert.equal(m.hasWords(words, ["b"]), false);
        assert.equal(m.hasBytes([Uint8Array.of(1, 2)], Uint8Array.of(1, 2)), true);
        assert.equal(m.hasBytes([Uint8Array.of(1, 2)], Uint8Array.of(2, 1)), false);
        assert.equal(m.sameWords(words, [["a"], ["b", "c"]]), true);
        assert.equal(m.sameWords(words, [["a"], ["b", "d"]]), false);
        assert.equal(m.hasTwo([1, 2]), true);
        assert.equal(m.hasTwo([1]), false);
        assert.equal(m.hasSmallTwo([1, 2]), true);
        assert.equal(m.hasPair([[2], [2, 3]]), true);
        assert.equal(m.held([5, 7], [6, 8], 5, 6), true);
        assert.throws(() => m.held([5, 7], [6, 8], 4, 6), RangeError);
        assert.throws(() => m.held([5, 7], [6, 8], 5, 5), RangeError);
        "#,
    );
}

#[test]
fn a_name_the_writer_uses_or_typescript_reserves_is_its_own() {
    runs(
        "name-collisions",
        r#"
        import assert from "node:assert/strict";
        import * as m from "./names.ts";
        import * as gate from "./gate.ts";
        const third = { num: 1n, den: 3n }, most = { num: 3n, den: 2n };
        assert.equal(m.ratLess(third, most), true);
        assert.equal(m.ratLess(most, third), false);
        assert.deepEqual(m.half(most), { num: 3n, den: 4n });
        assert.equal(m.over(most), true);
        assert.throws(() => m.over(third), RangeError);
        assert.equal(m.echo("a"), "a");
        assert.equal(m.delete(5, 2), 3);
        assert.throws(() => m.delete("5", 2), { name: "TypeError", message: "delete: new must be an i32" });
        const packed = { class: 7, x1: 1 };
        assert.equal(m.unpacked(packed), 7);
        assert.throws(() => m.unpacked({ class: 7, x1: 1.5 }), { message: "unpacked: default.x1 must be an i32" });
        assert.equal(m.grows(1), true);
        assert.equal(m.before(1, 2, 3), true);
        assert.equal(m.before(2, 1, 3), false);
        assert.equal(m.before(1, 3, 2), false);
        assert.equal(m.wide(1, 2, [0, 0]), true);
        assert.equal(m.wide(2, 1, [0, 0]), false);
        assert.equal(m.BigInt([4, 5, 6]), 3);
        assert.deepEqual(m.checkItems(packed), packed);
        assert.deepEqual(m.outerItems(packed), packed);
        assert.equal(m.undefined([1, 0, 2]), 2);
        const started = gate.start();
        assert.deepEqual(started, { open1: 0, new: true });
        assert.deepEqual(gate.state(started, 4), { open1: 4, new: true });
        assert.equal(gate.void(gate.state(started, 4)), 4);
        assert.deepEqual(gate.delete(started), { open1: 0, new: false });
        assert.throws(() => gate.void({ open1: 10, new: true }), RangeError);
        "#,
    );
}

#[test]
fn names_typescript_cannot_keep_apart_are_refused() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    for (source, says) in [
        (
            "pub record Pair { x_1: i32, x1: i32 }\n",
            "two fields of `Pair` would both be `x1` in TypeScript",
        ),
        (
            "pub enum Shape { Dot, Round(x_1: i32, x1: i32) }\n",
            "two fields of `Shape.Round` would both be `x1` in TypeScript",
        ),
        (
            "pub record Pair { é: i32 }\n",
            "the field `é` of `Pair` has no name in TypeScript",
        ),
        (
            "pub fn é(n: i32) -> i32 {\n    n\n}\n",
            "the function `é` has no name in TypeScript",
        ),
        (
            "pub record string { n: i32 }\n",
            "TypeScript reserves the type name `string`",
        ),
    ] {
        let refused = build(
            &accord::Sources::files(vec![("rule.accord".to_string(), source.to_string())]),
            &solvers,
        )
        .expect_err(says);
        assert!(refused.message.contains(says), "{refused:?}");
    }
}

/// A list, record, variant, map or set holds its narrow integers as
/// `number`s, and an integer in a `requires` is a mathematical `bigint`.
#[test]
fn a_requires_reads_its_literals_as_what_the_values_hold() {
    runs(
        "requires-literals",
        r#"
        import assert from "node:assert/strict";
        import * as m from "./literals.ts";
        const bytes = (...items) => Uint8Array.of(...items);
        for (const [f, good, bad] of [
          ["nested", [[[1], [2, 3]]], [[[1], [3, 2]]]],
          ["nestedUnequal", [[[2]]], [[[1]]]],
          ["nestedBytes", [[bytes(1), bytes(2, 3)]], [[bytes(3, 2)]]],
          ["negative", [[[-2]]], [[[2]]]],
          ["computed", [[[2, 3]], 2], [[[2, 3]], 3]],
          ["deep", [[[[2], [3]]]], [[[[3], [2]]]]],
          ["every", [[[3], [2]]], [[[3], [4]]]],
          ["chosen", [[[2]], true], [[[2]], false]],
          ["flat", [[2, 3]], [[2]]],
          ["oneOf", [3], [4]],
          ["pastTheType", [2147483647], undefined],
          ["pastANumber", [2097151], undefined],
          ["bound", [[3], 2], [[3], 3]],
          ["slot", [{ day: 1, points: 2 }], [{ day: 2, points: 2 }]],
          ["day", [{ day: 1, points: 2 }], [{ day: 3, points: 2 }]],
          ["earlier", [{ day: 1, points: 2 }], [{ day: 2, points: 2 }]],
          ["busy", [{ $kind: "busy", day: 1 }], ["idle"]],
          ["mapped", [[[1, [2]]]], [[[1, [3]]]]],
          ["keyed", [[1]], [[1, 2]]],
          ["noSuchBytes", [[bytes(1)]], undefined],
          ["aByteTooWide", undefined, [bytes(1)]],
          ["noSuchKey", [[]], undefined],
          ["noSuchList", undefined, [[[1], [-1294967296]]]],
        ]) {
          if (good) assert.equal(m[f](...good), true, f);
          if (bad) assert.throws(() => m[f](...bad), RangeError, f);
        }
        "#,
    );
}

/// What only its value gives a type in TypeScript keeps every variant, and
/// is evaluated as the interpreter does.
#[test]
fn what_typescript_would_infer_keeps_its_type() {
    runs(
        "inferred-types",
        r#"
        import assert from "node:assert/strict";
        import * as m from "./bounds.ts";
        import { chosenElsewhere } from "./elsewhere.ts";
        assert.deepEqual([m.chosen(true, 5), m.chosen(false, 5)], [0, 5]);
        assert.deepEqual([m.swapped(true, 5), m.swapped(false, 5)], [5, 0]);
        assert.deepEqual([m.several(true, true, 9), m.several(false, true, 9), m.several(false, false, 9)], [0, 9, 2]);
        assert.deepEqual([m.someVariants(true, 9), m.someVariants(false, 9)], [0, 9]);
        assert.deepEqual([m.onlyPlain(), m.onlyFields(4)], [3, 4]);
        assert.deepEqual([m.noPlain(true, 4), m.noPlain(false, 4)], [4, -1]);
        assert.deepEqual([m.nested(true, true, 7), m.nested(false, true, 7), m.nested(false, false, 7)], [0, 1, 7]);
        assert.deepEqual(["red", "green", "blue"].map((s) => m.ofMatch(s, 7)), [0, 7, 0]);
        assert.deepEqual([m.boundLet(false, 7), m.constantLet(7), m.plainLet(true), m.plainLet(false)], [7, 7, 1, 2]);
        assert.deepEqual([m.ofField(true, 7), m.ofField(false, 7), m.generic(true, 7), m.generic(false, 7)], [0, 7, 0, 7]);
        assert.deepEqual([m.counted(true, 7), m.counted(false, 7), m.counted(false, 8)], [3, 2, 1]);
        assert.deepEqual([m.allPlain(), m.built([1, 2]), m.sorted([3, 0, 2])], [true, 2, [0, 2, 3]]);
        assert.deepEqual([m.looped(true, 5), m.looped(false, 5), m.loopedLet(5)], [7, 5, 7]);
        const below = { $kind: "below", limit: 9 };
        assert.deepEqual([m.matchedTwice("open"), m.matchedTwice(below)], [1, 9]);
        assert.deepEqual([m.renamed("open", true), m.renamed("open", false), m.renamed(below, true)], [1, 0, 9]);
        assert.deepEqual(["red", "green", "blue"].map(m.testedTwice), [1, 5, 5]);
        assert.deepEqual([m.both("red"), m.both("blue"), m.sameLiterals(true)], [false, false, false]);
        assert.equal(m.required("green", false, 3), 3);
        assert.throws(() => m.required("blue", true, 3), RangeError);
        assert.throws(() => m.required("red", false, 2), RangeError);
        assert.deepEqual([m.literals(0, 0, "a", true), m.literals(2, 0, "a", true)], [6, 5]);
        assert.deepEqual([chosenElsewhere(true, 5), chosenElsewhere(false, 5)], [0, 5]);
        "#,
    );
}
