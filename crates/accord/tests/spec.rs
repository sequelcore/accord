//! A spec function has no contract: its callers are proved through its
//! body, so all it claims is that the body is defined for every input. Its
//! standing comes from its own obligations alone, none included, and a
//! caller is verified only when every spec function it rests on is.
use std::path::PathBuf;

use accord::{DefinitionKind, Outcome, Report, Solvers, Standing, receipt, verify, verify_program};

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
    assert_eq!(json["receipt"], 17);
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
        // What keeps a function from verified is its own undecided search
        // for an open case, or a function that has that; never a spec function.
        if definition.standing != Standing::Verified {
            let searched = report
                .openness
                .iter()
                .find(|o| o.function == definition.name)
                .map(|o| &o.openness);
            assert!(
                matches!(searched, Some(accord::Openness::Undecided { .. }))
                    || !definition.unverified_callees.is_empty(),
                "{definition:?}"
            );
            for callee in &definition.unverified_callees {
                let callee = report
                    .definitions
                    .iter()
                    .find(|d| &d.name == callee)
                    .expect("a callee in the file");
                assert_ne!(callee.kind, DefinitionKind::SpecFunction, "{definition:?}");
            }
        }
    }
    assert!(
        report
            .verdicts
            .iter()
            .all(|v| matches!(v.outcome, Outcome::Proved { .. }))
    );
}

const NONTERMINATING: &str = "spec fn bad(n: i64) -> i64
    decreases n
{
    bad(n: n) + 1
}

fn zero(n: i64) -> i64
    ensures result == 0
    ensures bad(n: n) == bad(n: n) + 1
{ 0 }
";

/// A spec function that isn't defined can prove a contradiction about
/// itself, so what its callers prove through it is blocked, not proved.
#[test]
fn an_obligation_resting_on_an_undefined_spec_function_is_blocked() {
    let report = check(NONTERMINATING);
    let outcomes: Vec<_> = report
        .verdicts
        .iter()
        .filter(|v| v.function == "zero")
        .map(|v| &v.outcome)
        .collect();
    assert_eq!(outcomes, [&Outcome::Blocked, &Outcome::Blocked]);
    assert_eq!(
        standings(&report),
        [("bad", Standing::Failed), ("zero", Standing::Incomplete)]
    );
    let text = receipt::text(&report);
    assert!(
        text.contains("blocked      zero (line 9): ensures bad(n: n) == bad(n: n) + 1"),
        "{text}"
    );
    assert!(
        text.contains("(0 of 3 obligations proved"),
        "a blocked obligation isn't counted as proved:\n{text}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&receipt::json(&report, "bad.accord")).expect("JSON");
    let obligation = &json["definitions"][1]["obligations"][1];
    assert_eq!(obligation["outcome"], "blocked", "{obligation}");
    assert_eq!(
        json["definitions"][1]["unverified_specs"],
        serde_json::json!(["bad"]),
        "the definition names what each blocked proof rests on"
    );
}

/// `bad` contradicts itself, so both solvers find no input for either row of
/// `choose`, though `n == 0` reaches the first without calling `bad`.
const UNREACHABLE_ROW: &str = "spec fn bad(n: i64) -> i64
    decreases n
{
    bad(n: n) + 1
}

fn choose(n: i64) -> Bool
    requires if n == 0 { true } else { bad(n: n) == 0 }
decide {
    | n == 0 => true
    | otherwise => false
}
";

/// The outcomes of `function`'s obligations, in source order.
fn outcomes<'a>(report: &'a Report, function: &str) -> Vec<&'a Outcome> {
    report
        .verdicts
        .iter()
        .filter(|v| v.function == function)
        .map(|v| &v.outcome)
        .collect()
}

/// That no input reaches a row is the solvers' conclusion alone, as a proof
/// is, so it is withheld too: the row isn't reported unreachable, and
/// `choose` doesn't fail by it.
#[test]
fn a_refutation_that_no_input_exists_through_an_undefined_spec_function_is_blocked() {
    let report = check(UNREACHABLE_ROW);
    assert_eq!(
        outcomes(&report, "choose"),
        [&Outcome::Blocked, &Outcome::Blocked, &Outcome::Blocked]
    );
    assert_eq!(
        standings(&report),
        [("bad", Standing::Failed), ("choose", Standing::Incomplete)]
    );
    let text = receipt::text(&report);
    assert!(!text.contains("no input reaches it"), "{text}");
    assert!(
        text.contains("Accord currently withholds solver conclusions for the whole definition."),
        "{text}"
    );
    let json = receipt::json(&report, "choose.accord");
    assert!(!json.contains("no_such_input"), "{json}");
}

/// The text receipt warns of `requires` no input meets only when both
/// solvers find none, and that too is withheld through `bad`.
#[test]
fn requires_resting_on_an_undefined_spec_function_are_not_reported_empty() {
    let sources = accord::Sources {
        packages: vec![accord::Package {
            name: String::new(),
            dependencies: Vec::new(),
            files: vec![("choose.accord".to_string(), UNREACHABLE_ROW.to_string())],
        }],
    };
    let solvers = Solvers::from_env().expect("solvers");
    let report = verify(UNREACHABLE_ROW, &solvers).expect("checked");
    assert_eq!(
        accord::empty_domains(&sources, None, &report, &solvers).expect("checked"),
        Vec::<String>::new()
    );
}

/// A witness the interpreter replays stands whatever the solvers' context
/// holds: `head` isn't defined for the empty list, so `pick`'s coverage is
/// blocked, and each row's witness, a list that isn't empty, is proved.
#[test]
fn a_replayed_witness_through_an_undefined_spec_function_stands() {
    let report = check(
        "spec fn head(xs: List<i64>) -> i64 { xs[0] }

fn pick(xs: List<i64>) -> Bool
    requires length(xs) > 0 and head(xs: xs) > 0
decide {
    | length(xs) > 1 => true
    | otherwise => false
}
",
    );
    let outcomes = outcomes(&report, "pick");
    assert_eq!(outcomes[0], &Outcome::Blocked, "{outcomes:?}");
    assert!(
        outcomes[1..]
            .iter()
            .all(|o| matches!(o, Outcome::Proved { witness: Some(_) })),
        "{outcomes:?}"
    );
    assert_eq!(
        standings(&report),
        [("head", Standing::Failed), ("pick", Standing::Incomplete)]
    );
}

/// Blocking is a policy for the whole definition: an obligation whose script
/// doesn't need `bad` is withheld alike, and a counterexample the
/// interpreter replays still refutes one.
#[test]
fn every_solver_conclusion_of_a_blocked_definition_is_withheld_alike() {
    let report = check(
        "spec fn bad(n: i64) -> i64
    decreases n
{
    bad(n: n) + 1
}

fn mixed(n: i64) -> i64
    requires n >= 0 and n <= 10
    ensures result == n + 1
    ensures result > n + 5
    ensures bad(n: n) == bad(n: n) + 1
{
    n + 1
}
",
    );
    let lines: Vec<_> = report
        .verdicts
        .iter()
        .filter(|v| v.function == "mixed")
        .map(|v| (v.line, &v.outcome))
        .collect();
    assert_eq!(lines.len(), 4, "{lines:?}");
    for (line, outcome) in lines {
        match line {
            10 => assert!(
                matches!(
                    outcome,
                    Outcome::Refuted {
                        evidence: accord::Refutation::Counterexample(_)
                    }
                ),
                "{outcome:?}"
            ),
            _ => assert_eq!(outcome, &Outcome::Blocked, "line {line}"),
        }
    }
    assert_eq!(report.openness[0].openness, accord::Openness::Blocked);
    assert_eq!(
        standings(&report),
        [("bad", Standing::Failed), ("mixed", Standing::Failed)]
    );
}

/// `unverified_specs` lists the spec functions not proved defined by their
/// own obligations: `wrapper` is defined if `bad` is, so the caller lists
/// `bad` alone, and is blocked through `wrapper` all the same.
#[test]
fn a_caller_lists_the_spec_function_a_wrapper_rests_on() {
    let report = check(
        "spec fn bad(n: i64) -> i64
    decreases n
{
    bad(n: n) + 1
}

spec fn wrapper(n: i64) -> i64 { bad(n: n) }

fn caller(n: i64) -> i64
    ensures result == 0
    ensures wrapper(n: n) == wrapper(n: n) + 1
{ 0 }
",
    );
    assert_eq!(
        standings(&report),
        [
            ("bad", Standing::Failed),
            ("wrapper", Standing::Incomplete),
            ("caller", Standing::Incomplete)
        ]
    );
    assert_eq!(report.definitions[1].unverified_specs, ["bad"]);
    assert_eq!(report.definitions[2].unverified_specs, ["bad"]);
    assert_eq!(
        outcomes(&report, "caller"),
        [&Outcome::Blocked, &Outcome::Blocked]
    );
    assert_eq!(report.openness[0].openness, accord::Openness::Blocked);
}

/// The ledger keeps what the solvers decided, never the withholding, so a
/// reused proof, or a reused proof that no input exists, through an
/// undefined spec function is blocked again.
#[test]
fn a_reused_conclusion_through_an_undefined_spec_function_stays_blocked() {
    let dir = std::env::temp_dir().join(format!("accord-blocked-{}", std::process::id()));
    std::fs::create_dir(&dir).expect("a new temporary folder");
    let solvers = Solvers::from_env().expect("solvers").with_ledger(&dir);
    for (source, function) in [(NONTERMINATING, "zero"), (UNREACHABLE_ROW, "choose")] {
        for warm in [false, true] {
            let report = verify(source, &solvers).expect("checked");
            for verdict in report.verdicts.iter().filter(|v| v.function == function) {
                assert_eq!(verdict.reused, warm, "{verdict:?}");
                assert_eq!(verdict.outcome, Outcome::Blocked, "{verdict:?}");
            }
            assert_eq!(report.definitions[1].standing, Standing::Incomplete);
        }
    }
    std::fs::remove_dir_all(&dir).expect("removed");
}

/// A spec function that calls one not proved defined isn't defined either,
/// though it has no obligation of its own.
#[test]
fn a_spec_function_waits_on_the_spec_functions_it_calls() {
    let report = check(
        "spec fn head(xs: List<i64>) -> i64 { xs[0] }\nspec fn twice(xs: List<i64>) -> i64 { head(xs: xs) + head(xs: xs) }\n",
    );
    assert_eq!(
        standings(&report),
        [("head", Standing::Failed), ("twice", Standing::Incomplete)]
    );
    assert_eq!(report.definitions[1].unverified_specs, ["head"]);
    let text = receipt::text(&report);
    assert!(
        text.contains("defined      twice: not proved (0 obligations of its own; it calls a spec function not proved defined)"),
        "{text}"
    );
}

/// The search for an open case proves by the same definitions as a proof, so
/// its finding none, for a contract that rests on a spec function not proved
/// defined, is withheld: blocked, never determined.
#[test]
fn an_open_case_search_resting_on_an_undefined_spec_function_is_blocked() {
    let report = check(
        "spec fn bad(n: i64) -> i64
    decreases n
{
    bad(n: n) + 1
}

fn anything(n: i64) -> i64
    ensures result >= 0 or bad(n: n) == bad(n: n)
{ 0 }
",
    );
    assert_eq!(report.openness[0].openness, accord::Openness::Blocked);
    let text = receipt::text(&report);
    assert!(!text.contains("none outside declared freedoms"), "{text}");
    assert!(
        text.contains("blocked      anything: whether the contract determines the result"),
        "{text}"
    );
    // `unverified_spec` explains it: the search isn't reported as unsettled.
    assert!(!text.contains("openness_undecided"), "{text}");
    let json: serde_json::Value =
        serde_json::from_str(&receipt::json(&report, "open.accord")).expect("JSON");
    let openness = &json["definitions"][1]["openness"];
    assert_eq!(openness["blocked"], true, "{openness}");
    assert!(openness.get("determined").is_none(), "{openness}");
    assert!(openness.get("undecided").is_none(), "{openness}");
    let codes = json.to_string();
    assert!(!codes.contains("ACC0010"), "{codes}");
    assert!(codes.contains("ACC0014"), "{codes}");
}

const MACHINE: &str = "spec fn bad(n: i64) -> i64
    decreases n
{
    bad(n: n) + 1
}

fn keep(a: i32) -> i32
    ensures result == a
    ensures bad(n: 0) == bad(n: 0) + 1
{ a }

machine Counter {
    state {
        value: i32,
    }

    init start() {
        next { value: 0 }
    }

    event set(a: i32)
        requires a >= 0 and a <= 3
    {
        next { value: keep(a: a) }
    }

    event bump()
        requires value < 3
    {
        next { value: value + 1 }
    }

    event never()
        requires value > 3
    {
        next { value: 0 }
    }

    invariant small: value >= 0 and value <= 3
}
";

/// A machine is one definition, and its proofs hold the definitions of the
/// spec functions any member's callees' contracts use: only `set` calls
/// `keep`, yet every member's solver conclusion is withheld, `never` being
/// allowed nowhere included. A run the explorer replays stands: `set` and
/// `bump` are allowed, and an event that breaks the invariant fails it.
#[test]
fn a_machine_that_calls_a_function_resting_on_an_undefined_spec_function_is_blocked() {
    let report = check(MACHINE);
    let machine = report
        .definitions
        .iter()
        .find(|d| d.kind == DefinitionKind::Machine)
        .expect("the machine");
    assert_eq!(machine.unverified_specs, ["bad"], "{machine:?}");
    assert_eq!(machine.standing, Standing::Incomplete);
    let verdicts: Vec<_> = report
        .verdicts
        .iter()
        .filter(|v| v.function == machine.name)
        .collect();
    let allowed: Vec<_> = verdicts
        .iter()
        .filter(|v| v.kind == accord::ObligationKind::Allowed)
        .map(|v| (v.line, &v.outcome))
        .collect();
    assert!(
        matches!(
            allowed[..],
            [
                (21, Outcome::Proved { witness: Some(_) }),
                (27, Outcome::Proved { witness: Some(_) }),
                (33, Outcome::Blocked)
            ]
        ),
        "{allowed:?}"
    );
    for verdict in verdicts
        .iter()
        .filter(|v| v.kind != accord::ObligationKind::Allowed)
    {
        assert_eq!(verdict.outcome, Outcome::Blocked, "{verdict:?}");
    }

    let breaking = MACHINE
        .replace(
            "next { value: 0 }\n    }\n\n    invariant",
            "next { value: 5 }\n    }\n\n    invariant",
        )
        .replace("requires value > 3\n", "");
    let report = check(&breaking);
    let machine = report
        .definitions
        .iter()
        .find(|d| d.kind == DefinitionKind::Machine)
        .expect("the machine");
    assert_eq!(machine.standing, Standing::Failed);
    assert!(
        report.verdicts.iter().any(|v| v.function == machine.name
            && matches!(
                v.outcome,
                Outcome::Refuted {
                    evidence: accord::Refutation::Trace(_)
                }
            )),
        "{:?}",
        report.verdicts
    );
}
