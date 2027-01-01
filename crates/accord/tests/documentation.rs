//! Check the source readers copy. Fences marked `accord excerpt` need
//! surrounding declarations or a package and are not standalone programs.
use accord::{ObligationKind, Outcome, Refutation, Run, Solvers, Standing, verify};
use std::fs;
use std::process::Command;

const README: &str = include_str!("../../../README.md");
const LEARN: &str = include_str!("../../../docs/learn.md");
const RECEIPT: &str = include_str!("../../../docs/receipt.md");
const RUN: &str = include_str!("../../../docs/run.md");
const NATIVE: &str = include_str!("../../../docs/native.md");
const REFERENCE: [&str; 7] = [
    include_str!("../../../docs/syntax.md"),
    include_str!("../../../docs/contracts.md"),
    include_str!("../../../docs/types.md"),
    include_str!("../../../docs/expressions.md"),
    include_str!("../../../docs/effects.md"),
    include_str!("../../../docs/machines.md"),
    include_str!("../../../docs/misreadings.md"),
];

fn programs(page: &str) -> Vec<String> {
    blocks(page, "```accord")
}

fn blocks(page: &str, fence: &str) -> Vec<String> {
    let mut lines = page.lines();
    let mut programs = Vec::new();
    while let Some(line) = lines.next() {
        if line.trim() == fence {
            let mut source = String::new();
            loop {
                let line = lines.next().expect("unclosed Accord fence");
                if line.trim() == "```" {
                    break;
                }
                source.push_str(line);
                source.push('\n');
            }
            assert!(!source.trim().is_empty(), "empty Accord fence");
            programs.push(source);
        }
    }
    programs
}

#[test]
fn agent_reference_excerpts_form_one_verified_program() {
    let page = include_str!("../../../docs/LLM.md");
    let source = blocks(page, "```accord excerpt").join("\n");
    let solvers = Solvers::from_env().expect("solvers");
    let report = verify(&source, &solvers).expect("agent reference checks");
    assert_eq!(report.standing, Standing::Verified, "{report:?}");
    assert_eq!(report.definitions.len(), 2);
    assert_eq!(report.examples.len(), 2);
}

fn program(page: &str) -> String {
    let [source] = programs(page).try_into().expect("one complete program");
    source
}

#[test]
fn readme_proves_the_contract_and_overflow_check_and_runs_the_example() {
    let solvers = Solvers::from_env().expect("solvers");
    let report = verify(&program(README), &solvers).expect("README checks");
    assert_eq!(report.standing, Standing::Verified);
    let kinds: Vec<_> = report.verdicts.iter().map(|v| &v.kind).collect();
    assert_eq!(
        kinds,
        [&ObligationKind::Postcondition, &ObligationKind::Overflow]
    );
    assert_eq!(report.examples.len(), 1);
}

#[test]
fn tutorial_proves_the_refund_limit_and_checks_both_branches() {
    let solvers = Solvers::from_env().expect("solvers");
    let source = program(LEARN);
    let report = verify(&source, &solvers).expect("refund example checks");
    assert_eq!(report.standing, Standing::Verified);
    assert_eq!(report.examples.len(), 2);
    assert_eq!(report.verdicts.len(), 3);
    let faulty = source.replace("if requested <= paid", "if requested < 500");
    let report = verify(&faulty, &solvers).expect("tutorial edit checks");
    assert_eq!(
        report
            .verdicts
            .iter()
            .filter(|v| matches!(v.outcome, Outcome::Refuted { .. }))
            .count(),
        2
    );
    assert!(
        report
            .examples
            .iter()
            .all(|example| example.run == Run::Passed)
    );
}

#[test]
fn breaking_the_contract_keeps_the_example_passing() {
    let solvers = Solvers::from_env().expect("solvers");
    let original = program(README);
    let (_, excerpt) = RECEIPT
        .split_once("## Break a contract")
        .expect("contract exercise")
        .1
        .split_once("```accord excerpt\n")
        .expect("replacement");
    let (body, _) = excerpt.split_once("\n```").expect("end of replacement");
    for (source, kind, value) in [
        (
            original.replace("    n + 1", body),
            ObligationKind::Postcondition,
            "0",
        ),
        (
            original.replace("    requires n < 100\n", ""),
            ObligationKind::Overflow,
            "2147483647",
        ),
    ] {
        let report = verify(&source, &solvers).expect("exercise checks");
        assert_eq!(report.examples[0].run, Run::Passed);
        assert_eq!(report.verdicts.len(), 2);
        let (failed, proved) = if report.verdicts[0].kind == kind {
            (&report.verdicts[0], &report.verdicts[1])
        } else {
            (&report.verdicts[1], &report.verdicts[0])
        };
        assert_eq!(failed.kind, kind);
        assert_eq!(
            failed.outcome,
            Outcome::Refuted {
                evidence: Refutation::Counterexample(vec![("n".to_owned(), value.to_owned())]),
            }
        );
        assert!(matches!(proved.outcome, Outcome::Proved { .. }));
    }
}

#[test]
fn run_guide_proves_the_maximum_and_the_output_length() {
    let solvers = Solvers::from_env().expect("solvers");
    let report = verify(&program(RUN), &solvers).expect("run guide checks");
    assert_eq!(report.standing, Standing::NoPostcondition);
    for (name, expected) in [
        ("larger", Standing::Verified),
        ("main", Standing::NoPostcondition),
    ] {
        let definition = report.definitions.iter().find(|d| d.name == name).unwrap();
        assert_eq!(definition.standing, expected, "{name}");
    }
    assert_eq!(report.examples.len(), 1);
    assert_eq!(report.verdicts.len(), 3);
}

#[test]
fn reference_examples_meet_their_obligations_and_pass_their_examples() {
    let solvers = Solvers::from_env().expect("solvers");
    let examples: Vec<_> = REFERENCE.iter().flat_map(|page| programs(page)).collect();
    assert_eq!(examples.len(), 15);
    for source in examples {
        let report = verify(&source, &solvers).unwrap_or_else(|e| panic!("{source}\n{e:?}"));
        for verdict in report.verdicts {
            assert!(
                matches!(verdict.outcome, Outcome::Proved { .. }),
                "{source}\n{verdict:?}"
            );
        }
        for example in report.examples {
            assert_eq!(example.run, Run::Passed, "{source}");
        }
    }
}

/// `tests/cabi.rs` builds it and runs the guide's Python: that needs clang.
#[test]
fn native_guide_proves_what_its_library_exports() {
    let solvers = Solvers::from_env().expect("solvers");
    let [_, parcel] = programs(NATIVE).try_into().expect("two programs");
    let report = verify(&parcel, &solvers).expect("the library checks");
    assert_eq!(report.verdicts.len(), 2);
    for verdict in report.verdicts {
        assert!(
            matches!(verdict.outcome, Outcome::Proved { .. }),
            "{verdict:?}"
        );
    }
}

#[test]
fn documented_programs_run_with_the_expected_output_and_exit_code() {
    let dir = std::env::temp_dir().join(format!("accord-docs-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("temporary folder");
    fs::write(dir.join("seats.accord"), program(RUN)).expect("run guide");
    let [light, _] = programs(NATIVE).try_into().expect("two programs");
    fs::write(dir.join("light.accord"), light).expect("native guide");
    for (file, args, code, stdout) in [
        ("seats.accord", &["Ada", "Ben", "Cam"][..], 0, "3\n"),
        ("seats.accord", &["Ada"][..], 0, "2\n"),
        ("light.accord", &[][..], 4, ""),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_accord"))
            .current_dir(&dir)
            .args(["run", file])
            .args(args)
            .output()
            .expect("accord run");
        assert_eq!(output.status.code(), Some(code), "{file}: {output:?}");
        assert!(output.stderr.is_empty(), "{file}: {output:?}");
        assert_eq!(output.stdout, stdout.as_bytes(), "{file}");
    }
    fs::remove_dir_all(dir).expect("remove temporary programs and ledgers");
}
