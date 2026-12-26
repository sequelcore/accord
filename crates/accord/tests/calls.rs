//! A caller's proofs assume its callees' contracts, so it is verified only
//! when every function it calls is, and the receipt names those that aren't.
use accord::{Solvers, Sources, Standing, receipt, verify, verify_program};

const CALLEE: &str = "fn successor(n: i32) -> i32
    requires n < 100
    ensures result == n + 1
{
    n + 2
}
";

const CALLER: &str = "fn twice(n: i32) -> i32
    requires n >= 0 and n < 50
    ensures result == n + 2
{
    successor(successor(n))
}
";

#[test]
fn a_caller_of_an_unverified_function_is_not_verified() {
    let solvers = Solvers::from_env().expect("solvers");
    let report = verify(&format!("{CALLEE}\n{CALLER}"), &solvers).expect("checked");
    let [successor, twice] = &report.definitions[..] else {
        panic!("two definitions");
    };
    assert_eq!(successor.standing, Standing::Failed);
    assert!(
        report
            .verdicts
            .iter()
            .filter(|v| v.function == "twice")
            .all(|v| matches!(v.outcome, accord::Outcome::Proved { .. })),
        "its own obligations hold through the callee's contract"
    );
    assert_eq!(twice.standing, Standing::Incomplete);
    assert_eq!(twice.unverified_callees, ["successor"]);
    let json: serde_json::Value =
        serde_json::from_str(&receipt::json(&report, "calls.accord")).expect("JSON");
    let findings = json["diagnostics"].as_array().expect("diagnostics");
    assert!(
        findings
            .iter()
            .any(|d| d["code"] == "ACC0014" && d["function"] == "twice"),
        "{findings:?}"
    );
    assert!(receipt::text(&report).contains("twice: incomplete (calls `successor`, not verified)"));
}

#[test]
fn a_file_is_judged_with_the_callees_another_file_declares() {
    let solvers = Solvers::from_env().expect("solvers");
    let sources = Sources::files(vec![
        ("callee.accord".to_string(), CALLEE.to_string()),
        ("caller.accord".to_string(), CALLER.to_string()),
    ]);
    let report = verify_program(&sources, Some("caller.accord"), &solvers).expect("checked");
    let names: Vec<&str> = report.definitions.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(
        names,
        ["twice"],
        "only the checked file's functions are reported"
    );
    assert!(report.verdicts.iter().all(|v| v.function == "twice"));
    assert_eq!(report.definitions[0].standing, Standing::Incomplete);
    assert_eq!(report.definitions[0].unverified_callees, ["successor"]);
}

#[test]
fn a_witness_through_a_call_names_only_parameters() {
    let solvers = Solvers::from_env().expect("solvers");
    let source = "fn successor(n: i32) -> i32
    requires n < 100
    ensures result == n + 1
{
    n + 1
}

fn above_fifty(n: i32) -> Bool
    requires n < 100
decide {
    | successor(n) > 50 => true
    | otherwise         => false
}
";
    let report = verify(source, &solvers).expect("checked");
    let witnesses: Vec<_> = report
        .verdicts
        .iter()
        .filter_map(|v| match &v.outcome {
            accord::Outcome::Proved {
                witness: Some(inputs),
            } => Some(inputs),
            _ => None,
        })
        .collect();
    assert_eq!(witnesses.len(), 2, "both rows are reached");
    for inputs in witnesses {
        let names: Vec<&str> = inputs.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["n"]);
    }
}

/// `held`, which folds `step` over an input's chunks until `until`, or gives
/// `false` unless `guard` holds.
fn folding(step: &str, guard: &str, until: &str) -> String {
    format!(
        "runtime type Chunks
runtime fn stdin_chunks() -> Chunks / {{ stdin }}
runtime fn pick(n: i64) -> i64

record Tally {{
    n: i64,
}}

{step}

fn picked(n: i64) -> i64 {{
    pick(n: n)
}}

fn of_tally(n: i64) -> Bool
    requires n == 2
{{
    ratio(n, n) == rat(1)
}}

fn held() -> Bool / {{ stdin }}
{{
    let first = Tally {{ n: 0 }}
    if {guard} {{
        match fold chunk in stdin_chunks() from r = first: step(r: r, chunk: chunk) until {until} {{
            | Ended(last)                          => last.n == 0
            | Interrupted(state: last, message: _) => last.n == 0
        }}
    }} else {{
        false
    }}
}}
"
    )
}

/// What a check of `source` settles about its obligation that says `clause`.
fn outcome(source: &str, clause: &str) -> accord::Outcome {
    let solvers = Solvers::from_env().expect("solvers");
    let report = verify(source, &solvers).expect("checked");
    let found: Vec<_> = report
        .verdicts
        .iter()
        .filter(|v| v.function == "held" && v.clause.contains(clause))
        .collect();
    let [verdict] = &found[..] else {
        panic!("one obligation says {clause:?}: {:?}", report.verdicts);
    };
    verdict.outcome.clone()
}

#[test]
fn a_function_rests_on_its_folds_step_and_what_until_calls() {
    let solvers = Solvers::from_env().expect("solvers");
    let failing = "fn step(r: Tally, chunk: Bytes) -> Tally
    ensures result.n == 2
{
    Tally { n: 1 }
}";
    let report = verify(&folding(failing, "true", "of_tally(n: r.n)"), &solvers).expect("checked");
    let held = report
        .definitions
        .iter()
        .find(|d| d.name == "held")
        .expect("`held` is reported");
    assert!(
        report
            .verdicts
            .iter()
            .filter(|v| v.function == "held")
            .all(|v| matches!(v.outcome, accord::Outcome::Proved { .. })),
        "its own obligations hold through the step's contract"
    );
    assert_eq!(held.standing, Standing::Incomplete);
    assert_eq!(held.unverified_callees, ["step"]);

    let step = "fn step(r: Tally, chunk: Bytes) -> Tally
    ensures result.n == 2
{
    Tally { n: 2 }
}";
    let source = folding(step, "true", "of_tally(n: 2)")
        .replace("ratio(n, n) == rat(1)", "ratio(1, n - 2) == rat(1)");
    let report = verify(&source, &solvers).expect("checked");
    let held = report
        .definitions
        .iter()
        .find(|d| d.name == "held")
        .expect("`held` is reported");
    assert_eq!(held.standing, Standing::Incomplete);
    assert_eq!(held.unverified_callees, ["of_tally"]);
}

#[test]
fn an_until_is_refuted_only_by_a_run_of_its_fold() {
    let step = "fn step(r: Tally, chunk: Bytes) -> Tally
    requires 0 <= r.n
    ensures 0 <= result.n
{
    Tally { n: if r.n < 3 { r.n + 1 } else { r.n } }
}";
    // The third step gives 3, and nothing stops the `fold` before it.
    let accord::Outcome::Refuted {
        evidence: accord::Refutation::Counterexample(counterexample),
    } = outcome(
        &folding(step, "true", "ratio(1, r.n - 3) == rat(5)"),
        "nonzero denominator",
    )
    else {
        panic!("the `fold` reaches 3");
    };
    assert!(
        counterexample
            .last()
            .is_some_and(|(name, _)| name.starts_with("every chunk of `fold chunk in")),
        "{counterexample:?}"
    );
    // The step's contract allows 4, which its body never gives; and `until`
    // stops the `fold` at 1, before 3.
    for until in [
        "ratio(1, r.n - 4) == rat(5)",
        "r.n == 1 or ratio(1, r.n - 3) == rat(5)",
    ] {
        let accord::Outcome::WeakCallee { calls, .. } =
            outcome(&folding(step, "true", until), "nonzero denominator")
        else {
            panic!("no run of the `fold` breaks {until:?}");
        };
        assert!(
            calls.iter().any(|(name, _)| name == "step"),
            "{until:?}: {calls:?}"
        );
    }
}

#[test]
fn a_call_in_until_is_another_call_than_the_functions_own() {
    let step = "fn step(r: Tally, chunk: Bytes) -> Tally
{
    r
}";
    let source = folding(step, "picked(n: 1) == 2", "of_tally(n: picked(n: 1))");
    let found = outcome(&source, "meets `of_tally`'s requires");
    assert!(
        !matches!(found, accord::Outcome::Proved { .. }),
        "the runtime may give `until` another value than the guard: {found:?}"
    );
}
