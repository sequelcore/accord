//! A runtime operation is replaceable: the caller's proofs know only its
//! result's type, so one caller, checked once, runs the same against the
//! real `file_size` and against a scripted provider that gives values the
//! real one never does, a negative size included. Its obligations don't
//! depend on the provider, and two calls through a wrapper stay two values,
//! whether their evidence is fresh or reused from the ledger.

use std::collections::VecDeque;
use std::sync::Mutex;

use super::{FILE_SIZE, Scripted, Std};
use crate::interpret::{Host, Value, launch};
use crate::syntax::Program;
use crate::{Outcome, Report, Solvers, Sources};

/// The caller: a policy, proved about every `FileSize`, and the wrapper that
/// gives it the provider's answer.
const CALLER: &str = include_str!("../../../../conformance/cases/file-size-policy.accord");

/// The caller with a claim that two calls through the wrapper agree, which
/// no proof may establish: each call is a value of its own.
fn with_agreement() -> String {
    format!(
        "{CALLER}
fn agree(path: Text) -> Bool / {{ files_read }}
    ensures result
{{
    admitted(path: path) == admitted(path: path)
}}
"
    )
}

/// A provider of `file_size` that gives each value of `sizes` in turn.
struct Replacement {
    sizes: Mutex<VecDeque<Value>>,
}

impl Replacement {
    fn new(sizes: Vec<Value>) -> Replacement {
        Replacement {
            sizes: Mutex::new(sizes.into()),
        }
    }
}

impl Host for Replacement {
    fn call(&self, name: &str, args: &[(String, Value)]) -> Result<Value, String> {
        match (name, args) {
            ("file_size", [(_, Value::Text(_))]) => self
                .sizes
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| "the scripted provider has no more sizes".to_string()),
            _ => Err(format!("the scripted provider has no `{name}`")),
        }
    }

    fn chunk(&self, _: &Value) -> Result<Option<Vec<u8>>, String> {
        Err("the scripted provider has no chunks".to_string())
    }
}

fn size(variant: &str, bytes: Option<i128>) -> Value {
    let fields = bytes
        .map(|b| vec![("bytes".to_string(), Value::Int(b))])
        .unwrap_or_default();
    Value::Variant(FILE_SIZE.to_string(), variant.to_string(), fields)
}

fn admitted(bytes: i128) -> Value {
    Value::Variant(
        "Admission".to_string(),
        "Admitted".to_string(),
        vec![("bytes".to_string(), Value::Int(bytes))],
    )
}

fn refused() -> Value {
    Value::Variant("Admission".to_string(), "Refused".to_string(), Vec::new())
}

fn checked(source: &str, solvers: &Solvers) -> (Program, Report) {
    let sources = Sources::files(vec![("main.accord".to_string(), source.to_string())]);
    let (program, names) = crate::package::program_of(&sources).unwrap();
    let report = crate::report(&program, None, &names, solvers);
    (program, report)
}

/// Runs `function` of `program` on `path` with `host` as the runtime.
fn call(program: &Program, function: &str, path: &str, host: &dyn Host) -> Value {
    let f = program
        .functions
        .iter()
        .find(|f| f.name == function)
        .unwrap();
    let given = [("path".to_string(), Value::Text(path.to_string()))];
    launch(f, &given, &program.functions, None, host).unwrap()
}

/// Each obligation as it would gate a run: its function, kind, clause,
/// script and outcome.
fn obligations(report: &Report) -> Vec<(String, String, String, String, String)> {
    report
        .verdicts
        .iter()
        .map(|v| {
            (
                v.function.clone(),
                v.kind.name().to_string(),
                v.clause.clone(),
                v.key.clone(),
                format!("{:?}", v.outcome),
            )
        })
        .collect()
}

#[test]
fn one_caller_holds_its_policy_against_the_real_and_a_scripted_file_size() {
    let solvers = Solvers::from_env().unwrap();
    let dir = std::env::temp_dir().join(format!("accord-substitution-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("thirteen.txt");
    std::fs::write(&file, "thirteen byte").unwrap();
    let path = |p: &std::path::Path| p.display().to_string();

    // The real provider: a regular file, a folder and a missing name.
    let (program, real_report) = checked(CALLER, &solvers);
    assert!(real_report.permits_execution(), "{real_report:?}");
    let real = Std::new(Scripted::new(Vec::new()), &program);
    let missing = dir.join("missing.txt");
    assert_eq!(
        call(&program, "admitted", &path(&file), &real),
        admitted(13)
    );
    assert_eq!(call(&program, "admitted", &path(&dir), &real), refused());
    assert_eq!(
        call(&program, "admitted", &path(&missing), &real),
        refused()
    );

    // A scripted provider gives values the real one never gives for these
    // names, a negative size among them, and the same caller refuses each.
    let (program, scripted_report) = checked(CALLER, &solvers);
    assert!(scripted_report.permits_execution());
    let scripted = Replacement::new(vec![
        size("Regular", Some(i128::from(i64::MIN))),
        size("Regular", Some(-1)),
        size("Unknown", None),
        size("Other", None),
        size("Regular", Some(0)),
        size("Regular", Some(i128::from(i64::MAX))),
    ]);
    for expected in [
        refused(),
        refused(),
        refused(),
        refused(),
        admitted(0),
        admitted(i128::from(i64::MAX)),
    ] {
        assert_eq!(
            call(&program, "admitted", &path(&file), &scripted),
            expected
        );
    }

    // The proofs that allowed both runs are the same proofs: no obligation
    // mentions the provider.
    assert_eq!(obligations(&real_report), obligations(&scripted_report));
    assert!(
        real_report
            .verdicts
            .iter()
            .all(|v| matches!(v.outcome, Outcome::Proved { .. }))
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_policy_that_admits_an_unknown_size_is_refuted() {
    let solvers = Solvers::from_env().unwrap();
    let faulty = CALLER.replace(
        "| Unknown        => Refused",
        "| Unknown        => Admitted(bytes: 0)",
    );
    assert_ne!(faulty, CALLER);
    let (program, report) = checked(&faulty, &solvers);
    assert!(!report.permits_execution());
    let unknown = report
        .verdicts
        .iter()
        .find(|v| v.clause == "ensures size == Unknown implies result == Refused")
        .unwrap();
    let Outcome::Refuted {
        evidence: crate::Refutation::Counterexample(inputs),
    } = &unknown.outcome
    else {
        panic!("{unknown:?}");
    };
    assert_eq!(
        inputs,
        &vec![("size".to_string(), "FileSize.Unknown".to_string())]
    );
    // The counterexample is what a scripted provider can give.
    let scripted = Replacement::new(vec![size("Unknown", None)]);
    assert_eq!(call(&program, "admitted", "any", &scripted), admitted(0));
}

#[test]
fn two_calls_through_the_wrapper_stay_two_values_with_fresh_and_reused_evidence() {
    let source = with_agreement();
    let bound = source.replace(
        "admitted(path: path) == admitted(path: path)",
        "let once = admitted(path: path)\n    once == once",
    );
    let dir =
        std::env::temp_dir().join(format!("accord-substitution-ledger-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let solvers = Solvers::from_env().unwrap().with_ledger(&dir);
    let agreement = |report: &Report| {
        report
            .verdicts
            .iter()
            .find(|v| v.function == "agree")
            .unwrap()
            .clone()
    };
    let mut keys = std::collections::HashSet::new();
    for warm in [false, true] {
        for program in [&bound, &source] {
            let v = agreement(&checked(program, &solvers).1);
            assert_eq!(keys.insert(v.key.clone()), !warm);
            if program == &bound {
                assert!(matches!(v.outcome, Outcome::Proved { .. }), "{v:?}");
                assert_eq!(v.reused, warm);
            } else {
                // Never proved, and never taken from the bound call's proof.
                assert!(matches!(v.outcome, Outcome::Undecided { .. }), "{v:?}");
                assert!(!v.reused);
            }
        }
    }
    // And the claim is false: a provider may answer the two calls apart.
    let (program, _) = checked(&source, &solvers);
    let scripted = Replacement::new(vec![size("Regular", Some(7)), size("Unknown", None)]);
    assert_eq!(
        call(&program, "agree", "any", &scripted),
        Value::Bool(false)
    );
    std::fs::remove_dir_all(dir).unwrap();
}
