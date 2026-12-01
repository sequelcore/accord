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
        let sources = files(&case.join("src"), "accord");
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
                let got: Vec<(String, String)> = modules
                    .into_iter()
                    .map(|module| (module.name, module.source))
                    .collect();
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
fn a_runtime_declaration_is_refused_before_anything_is_written() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    for source in [
        "runtime type Chunks

pub fn yes(ok: Bool) -> Bool
{
    ok
}
",
        "runtime fn width(text: Text) -> i64

pub fn yes(ok: Bool) -> Bool
{
    ok
}
",
    ] {
        let refused = build(&[("rule.accord".to_string(), source.to_string())], &solvers)
            .expect_err("refused");
        assert!(
            refused
                .message
                .contains("doesn't write a runtime declaration as TypeScript yet"),
            "{refused:?}"
        );
    }
}

#[test]
fn a_function_with_effects_is_refused_before_anything_is_written() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let source = "pub fn status(ok: Bool) -> i32 / { stderr }
{
    if ok { 0 } else { 1 }
}
";
    let refused =
        build(&[("rule.accord".to_string(), source.to_string())], &solvers).expect_err("refused");
    assert!(
        refused
            .message
            .contains("doesn't write a function with effects as TypeScript yet"),
        "{refused:?}"
    );
}

#[test]
fn bytes_are_refused_before_anything_is_written() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let sources = [
        "pub fn size(data: Bytes) -> i64\n{\n    length(data)\n}\n",
        "pub fn low(a: u8) -> Bool\n{\n    a < 10\n}\n",
        "record Chunk {\n    data: Bytes,\n    last: Bool,\n}\n\npub fn last(chunk: Chunk) -> Bool\n{\n    chunk.last\n}\n",
    ];
    for source in sources {
        let refused = build(&[("rule.accord".to_string(), source.to_string())], &solvers)
            .expect_err("refused");
        assert!(
            refused
                .message
                .contains("doesn't write `u8` or `Bytes` as TypeScript yet"),
            "{refused:?}"
        );
    }
}

#[test]
fn a_requires_that_calls_a_spec_function_is_refused_before_anything_is_written() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let source = "spec fn small(n: i64) -> Bool\n{\n    n < 10\n}\n\npub fn grow(n: i64) -> i64\n    requires small(n: n)\n{\n    n + 1\n}\n";
    let refused =
        build(&[("rule.accord".to_string(), source.to_string())], &solvers).expect_err("refused");
    assert!(
        refused
            .message
            .contains("doesn't write a `requires` that calls a spec function as TypeScript yet"),
        "{refused:?}"
    );
}

#[test]
fn what_a_fold_gives_is_refused_before_anything_is_written() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let source = "machine Tally {\n    state {\n        n: i64,\n    }\n\n    init start() {\n        next { n: 0 }\n    }\n}\n\npub fn report(fed: Fed<Tally>) -> i64\n{\n    match fed {\n        | Ended(t)                         => t.n\n        | Interrupted(state: t, message: _) => t.n\n    }\n}\n";
    let refused =
        build(&[("rule.accord".to_string(), source.to_string())], &solvers).expect_err("refused");
    assert!(
        refused
            .message
            .contains("doesn't write a `Fed<Tally>` as TypeScript yet"),
        "{}",
        refused.message
    );
}
