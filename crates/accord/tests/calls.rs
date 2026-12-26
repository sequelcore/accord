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

/// `source`, a program from [`folding`], reading items instead of chunks:
/// `held` splits its input at each `separator` byte, to at most `limit`.
fn over_items(source: &str, separator: u8, limit: i64) -> String {
    let items = format!("items(chunks: stdin_chunks(), separator: {separator}, limit: {limit})");
    source
        .replace("record Tally", "runtime type Items\nruntime fn items(chunks: Chunks, separator: u8, limit: i64) -> Items\n\nrecord Tally")
        .replace("fold chunk in stdin_chunks()", &format!("fold chunk in {items}"))
        .replace("chunk: Bytes", "chunk: Text")
}

#[test]
fn an_empty_chunk_refutes_no_until() {
    let until = "ratio(1, r.n) == rat(5)";
    let step = "fn step(r: Tally, chunk: Bytes) -> Tally
{
    Tally { n: length(chunk) }
}";
    // The step's contract allows 0; a chunk that would give it doesn't come.
    let found = outcome(&folding(step, "true", until), "nonzero denominator");
    assert!(
        matches!(found, accord::Outcome::WeakCallee { .. }),
        "{found:?}"
    );
    let exact = step.replace(
        "Tally\n{",
        "Tally\n    ensures result.n == length(chunk)\n{",
    );
    let found = outcome(&folding(&exact, "true", until), "nonzero denominator");
    assert!(
        matches!(found, accord::Outcome::Proved { .. }),
        "a chunk holds a byte: {found:?}"
    );
    // The largest chunk holds 65536 bytes.
    for (n, proved) in [(65536, false), (65537, true)] {
        let until = format!("ratio(1, r.n - {n}) == rat(5)");
        let found = outcome(&folding(&exact, "true", &until), "nonzero denominator");
        assert_eq!(
            matches!(found, accord::Outcome::Proved { .. }),
            proved,
            "{n}: {found:?}"
        );
    }
}

#[test]
fn an_item_its_reader_never_gives_refutes_no_until() {
    let refuted = |name: &str, separator: u8, limit: i64| {
        let step = format!(
            "fn step(r: Tally, chunk: Text) -> Tally
    ensures result.n == 0 implies chunk == {name}
{{
    Tally {{ n: if chunk == {name} {{ 0 }} else {{ 1 }} }}
}}"
        );
        let source = folding(&step, "true", "ratio(1, r.n) == rat(5)");
        match outcome(
            &over_items(&source, separator, limit),
            "nonzero denominator",
        ) {
            accord::Outcome::Refuted { .. } => true,
            accord::Outcome::WeakCallee { .. } => false,
            other => panic!("{name} {separator} {limit}: {other:?}"),
        }
    };
    // `limit` counts bytes: "é" holds two.
    for (name, separator, limit, given) in [
        ("\"abcd\"", 10, 4, true),
        ("\"abcd\"", 10, 3, false),
        ("\"é\"", 10, 2, true),
        ("\"é\"", 10, 1, false),
        ("\"\"", 10, 1, true),
        ("\"\"", 10, 0, false),
        ("\"a\\nb\"", 0, 4, true),
        ("\"a\\nb\"", 10, 4, false),
        ("\"é\"", 0xc3, 4, false),
    ] {
        assert_eq!(
            refuted(name, separator, limit),
            given,
            "{name} split at {separator}, at most {limit} bytes"
        );
    }
}

#[test]
fn a_caller_may_give_a_fold_any_items() {
    let step = "fn step(r: Tally, chunk: Text) -> Tally
{
    Tally { n: length(chunk) }
}";
    let source = over_items(&folding(step, "true", "ratio(1, r.n) == rat(5)"), 10, 3)
        .replace(
            "items(chunks: stdin_chunks(), separator: 10, limit: 3)",
            "names",
        )
        .replace(
            "fn held() -> Bool / { stdin }",
            "fn held(names: Items) -> Bool / { input }",
        );
    let found = outcome(&source, "nonzero denominator");
    assert!(
        matches!(found, accord::Outcome::Refuted { .. }),
        "{found:?}"
    );
}

#[test]
fn a_step_that_folds_runs_when_its_folds_until_is_refuted() {
    let step = "fn inner(q: Tally, chunk: Bytes) -> Tally
{
    Tally { n: 9 }
}

fn step(r: Tally, chunk: Bytes) -> Tally / { stdin }
    requires 0 <= r.n
    ensures 0 <= result.n
{
    let start = Tally { n: if r.n < 9 { r.n + 1 } else { r.n } }
    match fold piece in stdin_chunks() from q = start: inner(q: q, chunk: piece) until q.n == 9 {
        | Ended(last)                          => Tally { n: if last.n < 0 { 0 } else { last.n } }
        | Interrupted(state: last, message: _) => Tally { n: 0 }
    }
}";
    let check = |n: i64| {
        outcome(
            &folding(step, "true", &format!("ratio(1, r.n - {n}) == rat(5)")),
            "nonzero denominator",
        )
    };
    let found = check(1);
    assert!(
        matches!(found, accord::Outcome::Refuted { .. }),
        "the inner `fold` gives its first state when the input ended: {found:?}"
    );
    // The inner `fold` found the input ended, so no second chunk comes.
    let found = check(2);
    assert!(
        matches!(found, accord::Outcome::WeakCallee { .. }),
        "{found:?}"
    );
}

#[test]
fn a_generic_functions_until_is_refuted_with_its_item() {
    let step = "fn step(r: Tally, chunk: Bytes) -> Tally
{
    Tally { n: 1 }
}";
    let source = folding(step, "true", "ratio(1, r.n - 1) == rat(5)").replace(
        "fn held() -> Bool / { stdin }",
        "fn held<A: Eq>(a: A) -> Bool / { stdin }",
    );
    let accord::Outcome::Refuted {
        evidence: accord::Refutation::Counterexample(inputs),
    } = outcome(&source, "nonzero denominator")
    else {
        panic!("the first step gives 1");
    };
    let names: Vec<&str> = inputs.iter().map(|(name, _)| name.as_str()).collect();
    let [a, item] = names[..] else {
        panic!("the parameter and the item: {inputs:?}");
    };
    assert_eq!(a, "a");
    assert!(
        item.starts_with("every chunk of `fold chunk in"),
        "{inputs:?}"
    );
}

#[test]
fn what_a_folds_step_calls_of_the_runtime_is_its_functions_too() {
    let solvers = Solvers::from_env().expect("solvers");
    let step = "runtime fn write_stdout(text: Text) -> Bool / { stdout }

fn step(r: Tally, chunk: Bytes) -> Tally / { stdout }
{
    Tally { n: if write_stdout(text: \"a\") { 1 } else { 2 } }
}";
    // With an `until` or without one.
    for until in [" until r.n == 2", ""] {
        let source = folding(step, "true", "r.n == 2")
            .replace(" until r.n == 2", until)
            .replace(
                "fn held() -> Bool / { stdin }",
                "fn held() -> Bool / { stdin, stdout }",
            );
        let report = verify(&source, &solvers).expect("checked");
        let held = report
            .definitions
            .iter()
            .find(|d| d.name == "held")
            .expect("`held` is reported");
        let dependencies: Vec<(&str, bool)> = held
            .runtime_dependencies
            .iter()
            .map(|d| (d.name.as_str(), d.direct))
            .collect();
        assert!(
            dependencies.contains(&("stdin_chunks", true)),
            "{until:?}: {dependencies:?}"
        );
        assert!(
            dependencies.contains(&("write_stdout", false)),
            "{until:?}: {dependencies:?}"
        );
    }
}
