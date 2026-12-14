//! A spec function has no contract: its callers are proved through its
//! body, so all it claims is that the body is defined for every input. Its
//! standing comes from its own obligations alone, none included, and a
//! caller is verified only when every spec function it rests on is.
use std::path::PathBuf;

use accord::{DefinitionKind, Report, Solvers, Standing, receipt, verify, verify_program};

fn check(source: &str) -> Report {
    verify(source, &Solvers::from_env().expect("solvers")).expect("checked")
}

fn standings(report: &Report) -> Vec<(&str, Standing)> {
    report
        .definitions
        .iter()
        .map(|d| (d.name.as_str(), d.standing))
        .collect()
}

fn conformance(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../conformance")
        .join(path)
}

const IDENTITY: &str = "spec fn identity(x: Bool) -> Bool { x }\n";

/// sequelcore/accord#193: every obligation proved, yet the file was
/// incomplete because the spec function had no evidence of its own.
#[test]
fn a_caller_proved_through_a_defined_spec_function_is_verified() {
    let source = format!(
        "{IDENTITY}\nfn copy(x: Bool) -> Bool\n    ensures result == identity(x: x)\n{{ x }}\n"
    );
    let report = check(&source);
    assert_eq!(
        standings(&report),
        [
            ("identity", Standing::Verified),
            ("copy", Standing::Verified)
        ]
    );
    assert_eq!(report.standing, Standing::Verified);
    let copy = &report.definitions[1];
    assert!(copy.unverified_callees.is_empty() && copy.unverified_specs.is_empty());

    let json: serde_json::Value =
        serde_json::from_str(&receipt::json(&report, "copy.accord")).expect("JSON");
    assert_eq!(json["receipt"], 16);
    let identity = &json["definitions"][0];
    assert_eq!(identity["kind"], "spec_function");
    assert_eq!(identity["signature"], "spec fn identity(x: Bool) -> Bool");
    assert_eq!(
        identity["specification"],
        serde_json::json!([{"line": 1, "text": "{ x }"}]),
        "the body is the definition callers rely on"
    );
    let limits: Vec<&str> = identity["not_proved"]
        .as_array()
        .expect("limits")
        .iter()
        .map(|l| l["kind"].as_str().expect("a kind"))
        .collect();
    for kind in ["no_postcondition", "no_examples", "mutation_not_run"] {
        assert!(!limits.contains(&kind), "{kind} in {limits:?}");
    }
    assert!(limits.contains(&"spec_unfolding"), "{limits:?}");
    assert_eq!(json["diagnostics"], serde_json::json!([]));

    let text = receipt::text(&report);
    let identity = text
        .split("standing     identity")
        .next()
        .expect("identity's view");
    assert!(
        identity.contains("function     spec fn identity(x: Bool) -> Bool"),
        "{identity}"
    );
    assert!(
        identity.contains("specification line 1: { x }"),
        "{identity}"
    );
    assert!(
        identity.contains(
            "defined      identity: for every input (0 obligations: none of its operations can fail)"
        ),
        "{identity}"
    );
    for absent in [
        "specification none declared",
        "examples     none declared",
        "open_cases   not searched",
        "strength     not run",
    ] {
        assert!(!identity.contains(absent), "{absent} in\n{identity}");
    }
}

#[test]
fn a_caller_that_breaks_its_spec_function_fails_alone() {
    let source = format!(
        "{IDENTITY}\nfn negate(x: Bool) -> Bool\n    ensures result == identity(x: x)\n{{ not x }}\n"
    );
    let report = check(&source);
    assert_eq!(
        standings(&report),
        [
            ("identity", Standing::Verified),
            ("negate", Standing::Failed)
        ]
    );
}

/// A spec function that isn't defined for some input fails, and its callers
/// wait on it, whether an index or its termination is what breaks.
#[test]
fn a_caller_of_a_spec_function_not_proved_defined_is_not_verified() {
    let index = "spec fn head(xs: List<i64>) -> i64 { xs[0] }

fn first(xs: List<i64>) -> i64
    requires length(xs) > 0
    ensures result == head(xs: xs)
{ xs[0] }
";
    let termination = "spec fn steps_from(n: i64, k: i64) -> i64
    decreases n - k
{
    if k < 0 { 0 } else if k == n { 0 } else { 1 + steps_from(n: n, k: k + 1) }
}

fn zero(n: i64) -> i64
    requires n == 0
    ensures result == steps_from(n: n, k: 0)
{ 0 }
";
    for (source, spec, caller) in [
        (index, "head", "first"),
        (termination, "steps_from", "zero"),
    ] {
        let report = check(source);
        assert_eq!(
            standings(&report),
            [(spec, Standing::Failed), (caller, Standing::Incomplete)]
        );
        let definition = &report.definitions[1];
        assert!(definition.unverified_callees.is_empty());
        assert_eq!(definition.unverified_specs, [spec]);
        let text = receipt::text(&report);
        assert!(
            text.contains(&format!(
                "standing     {caller}: incomplete (rests on spec fn `{spec}`, not proved defined)"
            )),
            "{text}"
        );
        assert!(
            !text.contains("assume that function's contract"),
            "a spec function has no contract to assume:\n{text}"
        );
        let json: serde_json::Value =
            serde_json::from_str(&receipt::json(&report, "spec.accord")).expect("JSON");
        assert!(
            json["diagnostics"]
                .as_array()
                .expect("findings")
                .iter()
                .any(|d| d["code"] == "ACC0014"
                    && d["evidence"] == "/definitions/1/unverified_specs"),
            "{json}"
        );
    }
}

#[test]
fn a_file_of_spec_functions_is_verified_when_each_is_defined() {
    let report = check(&format!(
        "{IDENTITY}\nspec fn sum_to(n: i64) -> i64\n    decreases n\n{{\n    if n <= 0 {{ 0 }} else {{ n + sum_to(n: n - 1) }}\n}}\n"
    ));
    assert_eq!(
        standings(&report),
        [
            ("identity", Standing::Verified),
            ("sum_to", Standing::Verified)
        ]
    );
    assert_eq!(report.standing, Standing::Verified);
    let text = receipt::text(&report);
    assert!(
        text.contains("defined      sum_to: for every input (1 of 1 obligations proved)"),
        "{text}"
    );
}

/// An unused spec function, or one only a `requires` or a `decreases`
/// measure calls, needs nothing of its callers.
#[test]
fn a_spec_function_called_from_any_specification_is_judged_alike() {
    let unused = "spec fn unused(x: Bool) -> Bool { not x }

fn id(x: Bool) -> Bool
    ensures result == x
{ x }
";
    let requires = "spec fn small(x: i64) -> Bool { x < 100 and x > -100 }

fn inc(x: i64) -> i64
    requires small(x: x)
    ensures result == x + 1
{ x + 1 }
";
    let measure = "spec fn gap(n: i64, k: i64) -> i64 { n - k }

fn count_up(n: i64, k: i64) -> i64
    requires 0 <= k and k <= n
    decreases gap(n: n, k: k)
    ensures result == n
{
    if k == n { k } else { count_up(n: n, k: k + 1) }
}
";
    let nested = "spec fn double(x: i64) -> i64 { x + x }
spec fn quad(x: i64) -> i64 { double(x: double(x: x)) }

fn times4(x: i64) -> i64
    requires -1000 < x and x < 1000
    ensures result == quad(x: x)
{
    x + x + x + x
}
";
    for source in [unused, requires, measure, nested] {
        let report = check(source);
        assert!(
            report
                .definitions
                .iter()
                .all(|d| d.standing == Standing::Verified),
            "{source}\n{:?}",
            standings(&report)
        );
        assert_eq!(report.standing, Standing::Verified, "{source}");
    }
}

#[test]
fn an_importer_of_a_pub_spec_function_is_verified() {
    let program = accord::load(&conformance("packages/import/main")).expect("loads");
    let report = verify_program(
        &program,
        Some("main.accord"),
        &Solvers::from_env().expect("solvers"),
    )
    .expect("checked");
    let code = report
        .definitions
        .iter()
        .find(|d| d.name == "code")
        .expect("code is reported");
    assert_eq!(code.standing, Standing::Verified);
    assert!(code.unverified_specs.is_empty());
}

/// Stage 11's checkpoint is proved through spec functions, each defined for
/// every input, so none of them keeps a definition from verified.
#[test]
fn the_semver_program_rests_on_defined_spec_functions() {
    let report = check(
        &std::fs::read_to_string(conformance("programs/semver/compare.accord"))
            .expect("the program"),
    );
    for definition in &report.definitions {
        assert!(definition.unverified_specs.is_empty(), "{definition:?}");
        if definition.kind == DefinitionKind::SpecFunction {
            assert_eq!(definition.standing, Standing::Verified, "{definition:?}");
        }
    }
    assert!(
        report
            .verdicts
            .iter()
            .all(|v| matches!(v.outcome, accord::Outcome::Proved { .. }))
    );
}
