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
            .contains("`start$` is declared twice in the module this file becomes"),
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
runtime fn items(chunks: Chunks, separator: u8) -> Items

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
    match fold name in items(chunks: stdin_chunks(), separator: 0) from r = Seen {{ names: 0 }}: seen(r: r, name: name){until} {{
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
    let node = std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".into());
    let output = std::process::Command::new(node)
        .current_dir(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/typescript/maps/out"),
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
