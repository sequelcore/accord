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
