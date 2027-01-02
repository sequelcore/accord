//! What the conformance cases leave open about machines: how events with
//! parameters and calls are explored, what an exploration that cannot finish
//! says, and what the receipt and `build` do with a machine.

use accord::{Outcome, Refutation, Report, Solvers, Stopped, build, receipt, verify};

const DIAL: &str = "pub enum Mode { Idle, Busy }

machine Dial {
    state {
        level: i32,
        mode: Mode,
    }

    init start(initial: i32)
        requires initial >= 0 and initial <= 2
    {
        next { level: initial, mode: Idle }
    }

    event set(to: i32, flag: Bool)
        requires to >= 0 and to <= 12
    {
        if flag {
            next { level: to, mode: Busy }
        } else {
            next { level: to }
        }
    }

    invariant bounded: level <= 10
}
";

fn report(source: &str) -> Report {
    let solvers = Solvers::from_env().expect("Z3 and cvc5 are available");
    verify(source, &solvers).expect("the machine is accepted")
}

fn clauses_of(report: &Report) -> Vec<(&str, &Outcome)> {
    report
        .verdicts
        .iter()
        .map(|v| (v.clause.as_str(), &v.outcome))
        .collect()
}

#[test]
fn an_event_with_parameters_is_refuted_by_the_shortest_run() {
    let report = report(DIAL);
    let preserves = report
        .verdicts
        .iter()
        .find(|v| v.clause.contains("`set` preserves"))
        .expect("the event preserves its invariants");
    let Outcome::Refuted {
        evidence: Refutation::Trace(steps),
    } = &preserves.outcome
    else {
        panic!("not refuted by a run: {:?}", preserves.outcome);
    };
    let calls: Vec<&str> = steps.iter().map(|s| s.call.as_str()).collect();
    assert_eq!(calls, ["start(0)", "set(to: 11, flag: false)"]);
    // The run answers every question the solvers left open, so the
    // explorer stops there.
    let exploration = preserves.exploration.as_ref().expect("annotated");
    assert_eq!(exploration.stopped, Stopped::Answered);
    assert!(!exploration.complete);
}

#[test]
fn a_parameter_without_known_values_leaves_exploration_incomplete() {
    let source = DIAL.replace("requires to >= 0 and to <= 12", "requires to >= 0");
    let report = report(&source);
    let allowed = report
        .verdicts
        .iter()
        .find(|v| v.clause.contains("`set` is allowed"))
        .expect("the event is allowed somewhere");
    assert!(
        matches!(allowed.outcome, Outcome::Undecided { .. }),
        "the solvers' state is not a run: {:?}",
        clauses_of(&report)
    );
    let exploration = allowed.exploration.as_ref().expect("annotated");
    assert!(!exploration.complete);
}

#[test]
fn the_receipt_names_the_outcome_and_the_exploration() {
    let source = "machine Pair {
    state { x: i32, y: i32 }
    init start() { next { x: 0, y: 0 } }
    event step() requires x < 3 { next { x: x + 1, y: y + 1 } }
    invariant y_bounded: y <= 3
}
";
    let report = report(source);
    let json: serde_json::Value =
        serde_json::from_str(&receipt::json(&report, "pair")).expect("JSON");
    assert_eq!(json["receipt"], 19);
    let definition = &json["definitions"][0];
    assert_eq!(definition["kind"], "machine");
    let stuck = definition["obligations"]
        .as_array()
        .expect("obligations")
        .iter()
        .find(|o| o["outcome"] == "not_inductive")
        .expect("one obligation is not inductive");
    assert_eq!(stuck["kind"], "invariant");
    assert_eq!(stuck["exploration"]["complete"], true);
    assert_eq!(json["diagnostics"][0]["code"], "ACC0015");
    assert_eq!(json["diagnostics"][0]["action"], "add_helper_invariant");
    assert_eq!(json["standing"], "incomplete");
}

#[test]
fn only_a_proved_pub_machine_is_written_as_typescript() {
    let solvers = Solvers::from_env().expect("Z3 and cvc5 are available");
    let build_of = |source: &str| {
        build(
            &accord::Sources::files(vec![("dial.accord".to_string(), source.to_string())]),
            &solvers,
        )
    };
    // `bounded` is refuted, so nothing is written.
    let built = build_of(DIAL).expect("the program is accepted");
    assert!(built.modules.is_none());
    let proved = DIAL.replace("level <= 10", "level <= 12");
    let built = build_of(&proved.replace("machine Dial", "pub machine Dial"))
        .expect("the program is accepted");
    let modules = built.modules.expect("every obligation is proved");
    assert!(
        modules[0]
            .source
            .contains("export function set(state$: Dial")
    );
    // A machine without `pub` writes nothing.
    let built = build_of(&proved).expect("the program is accepted");
    let modules = built.modules.expect("every obligation is proved");
    assert!(!modules[0].source.contains("Dial"));
}

#[test]
fn names_that_would_collide_in_a_module_are_refused() {
    let solvers = Solvers::from_env().expect("Z3 and cvc5 are available");
    let source = "pub fn start() -> i32 { 1 }
pub machine M {
    state { x: i32 }
    init start() { next { x: 0 } }
}
";
    let Err(refusal) = build(
        &accord::Sources::files(vec![("m.accord".to_string(), source.to_string())]),
        &solvers,
    ) else {
        panic!("colliding names were built");
    };
    assert!(refusal.message.contains("start"), "{}", refusal.message);
}

#[test]
fn an_enum_and_a_machine_may_not_share_an_exported_type_name() {
    let solvers = Solvers::from_env().expect("Z3 and cvc5 are available");
    let source = "pub enum M { A }
pub machine M {
    state { x: i32 }
    init start() { next { x: 0 } }
}
";
    let Err(refusal) = build(
        &accord::Sources::files(vec![("m.accord".to_string(), source.to_string())]),
        &solvers,
    ) else {
        panic!("colliding type names were built");
    };
    assert!(refusal.message.contains("type M"), "{}", refusal.message);
}

/// Writes the modules `source` builds to a folder of its own and runs
/// `script`, a module that imports `./m.ts`, in Node; returns its output.
fn node(source: &str, script: &str) -> String {
    let solvers = Solvers::from_env().expect("Z3 and cvc5 are available");
    let built = build(
        &accord::Sources::files(vec![("m.accord".to_string(), source.to_string())]),
        &solvers,
    )
    .expect("the program is accepted");
    let modules = built.modules.expect("every obligation is proved");
    let dir = std::env::temp_dir().join(format!(
        "accord-machines-{}-{}",
        std::process::id(),
        script.len()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder");
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}\n").expect("written");
    for module in &modules {
        std::fs::write(dir.join(&module.name), &module.source).expect("written");
    }
    std::fs::write(dir.join("run.mjs"), script).expect("written");
    let node = std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".to_string());
    let output = std::process::Command::new(node)
        .arg("--experimental-strip-types")
        .arg(dir.join("run.mjs"))
        .output()
        .expect("Node runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
    String::from_utf8(output.stdout).expect("text")
}

#[test]
fn a_state_is_read_once_and_the_event_runs_on_what_was_checked() {
    let source = "pub machine Counter {
    state { presses: i32 }
    init start() { next { presses: 0 } }
    event press() requires presses < 100 { next { presses: presses + 1 } }
    event keep() { next { } }
    fn doubled() -> i32 { presses }
    invariant pressed: presses >= 0 and presses <= 100
}
";
    let out = node(
        source,
        "import * as m from './m.ts';
const attack = () => { let reads = 0; return { get presses() { return reads++ === 0 ? 5 : -5; } }; };
console.log(JSON.stringify([
  m.press(attack()).presses,
  m.keep(attack()).presses,
  m.doubled(attack()),
]));
",
    );
    assert_eq!(out.trim(), "[6,5,5]");
}

#[test]
fn list_arguments_are_dense_and_read_once_before_the_observer_runs() {
    let out = node(
        "pub machine Sample {
    state { fallback: i64 }
    init start() { next { fallback: 0 } }
    fn first(xs: List<i64>) -> i64 {
        if length(xs) == 0 { fallback } else { xs[0] }
    }
    fn flags(xs: List<List<Bool>>) -> List<List<Bool>> { xs }
}
",
        "import * as m from './m.ts';
import assert from 'node:assert/strict';
const state = m.start();
let reads = 0;
const xs = [5];
Object.defineProperty(xs, 0, { get() { return ++reads === 1 ? 5 : 9; } });
console.log(m.first(state, xs));
assert.throws(() => m.flags(state, [new Array(1)]), TypeError);
",
    );
    assert_eq!(out.trim(), "5");
}

#[test]
fn fields_named_state_and_where_build_and_import() {
    let source = "pub machine Odd {
    state { state: i32, where: i32 }
    init start() { next { state: 0, where: 1 } }
    event swap() { next { state: where, where: state } }
    invariant small: state >= 0 and state <= 1 and where >= 0 and where <= 1
}
";
    let out = node(
        source,
        "import * as m from './m.ts';
const s = m.swap(m.start());
console.log(JSON.stringify(s));
",
    );
    assert_eq!(out.trim(), "{\"state\":1,\"where\":0}");
}

#[test]
fn an_event_s_let_is_written_once_and_read_by_each_field() {
    let source = "record Pair { small: i32, large: i32 }
fn sorted(a: i32, b: i32) -> Pair
    ensures result.small <= result.large
    ensures (result.small == a and result.large == b) or (result.small == b and result.large == a)
{
    if a <= b { Pair { small: a, large: b } } else { Pair { small: b, large: a } }
}
pub machine Range {
    state { low: i32, high: i32 }
    init start() { next { low: 0, high: 0 } }
    event widen(a: i32, b: i32)
        requires a >= 0 and a <= 3 and b >= 0 and b <= 3
    {
        let pair = sorted(a: a, b: b)
        if pair.small == pair.large {
            next { }
        } else {
            let smallest = pair.small
            next { low: smallest, high: pair.large }
        }
    }
    invariant ordered: low <= high
}
";
    let out = node(
        source,
        "import * as m from './m.ts';
console.log(JSON.stringify([m.widen(m.start(), 3, 1), m.widen(m.start(), 2, 2)]));
",
    );
    assert_eq!(
        out.trim(),
        "[{\"low\":1,\"high\":3},{\"low\":0,\"high\":0}]"
    );
}

const STEPPED: &str = "machine Pair {
    state { x: i32, y: i32 }
    init start() { next { x: 0, y: 0 } }
    event bump(by: i32)
        requires x < 3 and by >= 1 and by <= 1
    {
        next { x: x + by, y: y + by }
    }
    invariant y_bounded: y <= 3
}
";

#[test]
fn every_input_a_receipt_names_is_typed() {
    let json: serde_json::Value =
        serde_json::from_str(&receipt::json(&report(STEPPED), "pair")).expect("JSON");
    let stuck = json["definitions"][0]["obligations"]
        .as_array()
        .expect("obligations")
        .iter()
        .find(|o| o["outcome"] == "not_inductive")
        .expect("one obligation is not inductive");
    let names: Vec<&str> = stuck["counterexample"]
        .as_array()
        .expect("inputs")
        .iter()
        .map(|input| {
            assert_eq!(input["valid"], true, "{input}");
            input["name"].as_str().expect("a name")
        })
        .collect();
    assert!(
        names.contains(&"by"),
        "the event's parameter is named: {names:?}"
    );
    let allowed = json["definitions"][0]["obligations"]
        .as_array()
        .expect("obligations")
        .iter()
        .find(|o| o["kind"] == "allowed" && o["outcome"] == "proved")
        .expect("the event is allowed");
    assert_eq!(allowed["witness"][0]["name"], "by");
    assert_eq!(allowed["witness"][0]["valid"], true);
}

#[test]
fn a_helper_invariant_is_support_not_a_claim() {
    let source = STEPPED.replace(
        "    invariant y_bounded",
        "    helper invariant together: x == y
    invariant y_bounded",
    );
    let report = report(&source);
    let json: serde_json::Value =
        serde_json::from_str(&receipt::json(&report, "pair")).expect("JSON");
    let machine = &json["definitions"][0];
    assert_eq!(machine["specification"].as_array().map(Vec::len), Some(1));
    assert_eq!(machine["support"].as_array().map(Vec::len), Some(1));
    assert!(
        machine["support"][0]["text"]
            .as_str()
            .is_some_and(|t| t.starts_with("helper invariant"))
    );
    assert!(receipt::text(&report).contains("support      line"));
    assert_eq!(machine["standing"], "verified");
}

#[test]
fn a_machine_s_hash_covers_roles_and_helpers() {
    let hash = |source: &str| report(source).definitions[0].hash.clone();
    let base = "machine M {
    state { x: i32 }
    init a() { next { x: 0 } }
    event b() { next { x: 0 } }
    invariant i: x >= 0
}
";
    let second_init = base.replace("event b()", "init b()");
    let helper = base.replace("    invariant i", "    helper invariant i");
    assert_ne!(hash(base), hash(&second_init));
    assert_ne!(hash(base), hash(&helper));
    assert_eq!(
        hash(base),
        hash(&base.replace("invariant i", "invariant j"))
    );
}

/// An observer whose parameter the explorer can't enumerate, so no run tries
/// it.
const GAUGE: &str = "machine Gauge {
    state { on: Bool }
    init start() { next { on: true } }
    fn scaled(failures: i64) -> Bool
        requires failures >= 0
    {
        failures * 100 > 5
    }
    invariant always: on or not on
}
";

/// A machine whose every parameter is enumerated, with an invariant that
/// needs a helper to be inductive.
const PAIR: &str = "machine Pair {
    state { x: i32, y: i32 }
    init start() { next { x: 0, y: 0 } }
    event step() requires x < 3 { next { x: x + 1, y: y + 1 } }
    invariant y_bounded: y <= 3
}
";

#[test]
fn not_inductive_names_a_parameter_no_run_could_try_and_suggests_bounding_it() {
    let text = receipt::text(&report(GAUGE));
    assert!(
        text.contains("the explorer couldn't enumerate `failures`"),
        "{text}"
    );
    assert!(
        text.contains("bound `failures` with a `requires`"),
        "{text}"
    );
    assert!(!text.contains("a helper invariant may settle it"), "{text}");
    assert!(text.contains("explored 1 state, all of them"), "{text}");

    // Every parameter enumerated: the solvers' state is what no run reaches.
    let text = receipt::text(&report(PAIR));
    assert!(text.contains("a helper invariant may settle it"), "{text}");
    assert!(!text.contains("couldn't enumerate"), "{text}");
    assert!(text.contains("explored 4 states"), "{text}");
}

/// A counter that grows on every step, so every state is new, with every
/// obligation proved by the solvers.
const COUNTER: &str = "machine Counter {
    state { n: i64 }
    init start() { next { n: 0 } }
    event tick() requires n < 1000000000 { next { n: n + 1 } }
    invariant counted: n >= 0
}
";

/// The `allowed` obligation of `event`, which consults the explorer.
fn allowed<'a>(report: &'a Report, event: &str) -> &'a accord::Verdict {
    report
        .verdicts
        .iter()
        .find(|v| v.clause.contains(&format!("`{event}` is allowed")))
        .expect("the event is allowed somewhere")
}

#[test]
fn exploring_stops_once_every_obligation_that_needs_a_run_has_one() {
    let report = report(COUNTER);
    let tick = allowed(&report, "tick");
    assert!(
        matches!(tick.outcome, Outcome::Proved { .. }),
        "{:?}",
        tick.outcome
    );
    let exploration = tick.exploration.as_ref().expect("annotated");
    assert_eq!(exploration.stopped, Stopped::Answered);
    assert_eq!(exploration.states, 1, "{exploration:?}");
    assert!(!exploration.complete);
    let json: serde_json::Value =
        serde_json::from_str(&receipt::json(&report, "counter")).expect("JSON");
    let tick = json["definitions"][0]["obligations"]
        .as_array()
        .expect("obligations")
        .iter()
        .find(|o| o["kind"] == "allowed")
        .expect("the allowed obligation");
    assert_eq!(tick["exploration"]["stopped"], "answered");
    assert!(tick["exploration"]["calls"].as_u64() > Some(0), "{tick}");
}

#[test]
fn the_cross_check_runs_the_machine_against_what_the_solvers_proved() {
    // Every obligation of the proved dial is the solvers'; only the cross
    // check explores past the first state that allows `set`.
    let proved = DIAL.replace("level <= 10", "level <= 12");
    let solvers = Solvers::from_env()
        .expect("Z3 and cvc5 are available")
        .with_cross_check();
    let report = verify(&proved, &solvers).expect("the machine is accepted");
    let exploration = allowed(&report, "set")
        .exploration
        .as_ref()
        .expect("annotated");
    assert_eq!(exploration.stopped, Stopped::Exhausted);
    assert!(exploration.complete);
    assert_eq!(exploration.states, 26);
}

#[test]
fn a_chunk_is_explored_on_a_few_samples_and_the_receipt_says_so() {
    let source = "machine Tally {
    state { bytes: i64 }
    init start() { next { bytes: 0 } }
    event take(chunk: Bytes)
        requires bytes + length(chunk) <= 1000
    {
        next { bytes: bytes + length(chunk) }
    }
    invariant counted: bytes >= 0 and bytes <= 1000
}
";
    let report = report(source);
    let exploration = allowed(&report, "take")
        .exploration
        .as_ref()
        .expect("annotated");
    assert_eq!(exploration.sampled, ["take(chunk)"]);
    assert!(!exploration.complete);
    let text = receipt::text(&report);
    assert!(
        text.contains("it tried `take(chunk)` only on a few samples"),
        "{text}"
    );
}

/// The JSON receipt's not_inductive obligation and the diagnostic it gives.
fn not_inductive_json(source: &str, name: &str) -> (serde_json::Value, serde_json::Value) {
    let json: serde_json::Value =
        serde_json::from_str(&receipt::json(&report(source), name)).expect("JSON");
    let obligation = json["definitions"][0]["obligations"]
        .as_array()
        .expect("obligations")
        .iter()
        .find(|o| o["outcome"] == "not_inductive")
        .expect("one obligation is not inductive")
        .clone();
    (obligation, json["diagnostics"][0].clone())
}

#[test]
fn the_json_receipt_names_an_unenumerated_parameter_and_routes_to_bounding_it() {
    let (obligation, diagnostic) = not_inductive_json(GAUGE, "gauge");
    assert_eq!(obligation["unenumerated"], serde_json::json!(["failures"]));
    assert_eq!(diagnostic["code"], "ACC0016", "{diagnostic}");
    assert_eq!(diagnostic["action"], "bound_parameter");

    let (obligation, diagnostic) = not_inductive_json(PAIR, "pair");
    assert_eq!(obligation["unenumerated"], serde_json::json!([]));
    assert_eq!(diagnostic["code"], "ACC0015", "{diagnostic}");
    assert_eq!(diagnostic["action"], "add_helper_invariant");
}

/// The machine whose state, members and invariant are `members`, where
/// `LARGE` stands for the `requires` that give `a`, `b` and `c` 201 values
/// each: more combinations than the explorer tries.
fn large(members: &str) -> Report {
    let bounds = "requires 0 <= a and a <= 200 and 0 <= b and b <= 200 and 0 <= c and c <= 200";
    report(&format!(
        "machine Large {{\n{}\n}}\n",
        members.replace("LARGE", bounds)
    ))
}

fn exploration(verdict: &accord::Verdict) -> &accord::Exploration {
    verdict.exploration.as_ref().expect("annotated")
}

/// The witness of a proved event, and the calls of the run that shows it.
fn shown(verdict: &accord::Verdict) -> (Vec<&str>, usize) {
    let Outcome::Proved { witness: Some(w) } = &verdict.outcome else {
        panic!("not proved with a witness: {:?}", verdict.outcome);
    };
    let run = exploration(verdict).trace.as_ref().expect("a run");
    (w.iter().map(|(_, v)| v.as_str()).collect(), run.len())
}

#[test]
fn an_event_with_too_many_combinations_is_allowed_by_its_first() {
    let report = report(include_str!(
        "../../../conformance/cases/machine-large-product.accord"
    ));
    let add = allowed(&report, "add");
    assert_eq!(shown(add), (vec!["0", "0", "0"], 2));
    assert_eq!(exploration(add).stopped, Stopped::Answered);
    assert_eq!(exploration(add).states, 1);
    assert!(exploration(add).calls < 10, "{:?}", exploration(add));
    assert!(!exploration(add).complete);
}

#[test]
fn the_solvers_suggest_the_one_combination_that_is_allowed() {
    let report = report(
        "machine Lock {
    state { opened: i64 }
    init start() { next { opened: 0 } }
    event unlock(a: i64, b: i64, c: i64, d: i64, e: i64)
        requires 0 <= a and a <= 1000 and 0 <= b and b <= 1000 and 0 <= c and c <= 1000
        requires 0 <= d and d <= 1000 and 0 <= e and e <= 1000
        requires a - 777 == 0 and b - 333 == 0 and c - 555 == 0 and d - 111 == 0 and e - 999 == 0
    {
        next { opened: opened }
    }
    invariant counted: opened >= 0
}
",
    );
    let open = allowed(&report, "unlock");
    assert_eq!(shown(open), (vec!["777", "333", "555", "111", "999"], 2));
}

#[test]
fn the_solvers_are_asked_about_the_states_reached() {
    // They can choose any `total`, but only 37 is reached.
    let report = large(
        "state { total: i64 }
    init start() { next { total: 37 } }
    event hit(a: i64, b: i64, c: i64)
        LARGE
        requires a - total == 13 and b - a == 5 and c - b == 7
    {
        next { total: total }
    }
    invariant bounded: 0 <= total and total <= 100",
    );
    assert_eq!(shown(allowed(&report, "hit")), (vec!["50", "55", "62"], 2));
}

#[test]
fn a_large_event_is_tried_in_states_far_from_the_init() {
    let report = large(
        "state { total: i64 }
    init start() { next { total: 0 } }
    event tick() requires total < 100 { next { total: total + 1 } }
    event late(a: i64, b: i64, c: i64)
        LARGE
        requires total >= 100
    {
        next { total: total }
    }
    invariant bounded: 0 <= total and total <= 100",
    );
    assert_eq!(shown(allowed(&report, "late")), (vec!["0", "0", "0"], 102));
}

#[test]
fn a_suggestion_is_tried_in_more_states_than_the_solvers_are_asked_about() {
    let report = large(
        "state { total: i64 }
    init start() { next { total: 0 } }
    event tick() requires total < 300 { next { total: total + 1 } }
    event late(a: i64, b: i64, c: i64)
        LARGE
        requires total >= 300 and a - 123 == 0 and b - 45 == 0 and c - 67 == 0
    {
        next { total: total }
    }
    invariant bounded: 0 <= total and total <= 300",
    );
    assert_eq!(
        shown(allowed(&report, "late")),
        (vec!["123", "45", "67"], 302)
    );
}

#[test]
fn a_large_event_is_tried_in_the_states_another_leads_to() {
    let report = large(
        "state { phase: i64 }
    init start() { next { phase: 0 } }
    event first(a: i64, b: i64, c: i64)
        LARGE
        requires phase == 0
    {
        next { phase: 1 }
    }
    event second(a: i64, b: i64, c: i64)
        LARGE
        requires phase == 1
    {
        next { phase: 1 }
    }
    invariant phases: 0 <= phase and phase <= 1",
    );
    assert_eq!(shown(allowed(&report, "second")), (vec!["0", "0", "0"], 3));
}

#[test]
fn a_large_init_is_tried_on_its_last_values_too() {
    let report = large(
        "state { total: i64 }
    init start(a: i64, b: i64, c: i64)
        LARGE
    {
        next { total: a + b + c }
    }
    event end() requires total == 600 { next { total: 0 } }
    invariant bounded: 0 <= total and total <= 600",
    );
    let end = allowed(&report, "end");
    let Outcome::Proved { .. } = end.outcome else {
        panic!("not proved: {:?}", end.outcome);
    };
    let run = exploration(end).trace.as_ref().expect("a run");
    assert_eq!(run[0].call, "start(a: 200, b: 200, c: 200)");
    assert_eq!(run.len(), 2);
}

#[test]
fn a_run_shows_the_one_combination_that_breaks_an_invariant() {
    let report = large(
        "state { total: i64 }
    init start() { next { total: 0 } }
    event add(a: i64, b: i64, c: i64)
        LARGE
    {
        if a == 123 and b == 45 and c == 67 {
            next { total: -1 }
        } else {
            next { total: total }
        }
    }
    invariant counted: total >= 0",
    );
    let preserves = report
        .verdicts
        .iter()
        .find(|v| v.clause.contains("`add` preserves"))
        .expect("the event preserves its invariants");
    let Outcome::Refuted {
        evidence: Refutation::Trace(steps),
    } = &preserves.outcome
    else {
        panic!("not refuted by a run: {:?}", preserves.outcome);
    };
    let calls: Vec<&str> = steps.iter().map(|s| s.call.as_str()).collect();
    assert_eq!(calls, ["start()", "add(a: 123, b: 45, c: 67)"]);
}

#[test]
fn a_large_event_no_run_allows_is_undecided_and_never_called_explored() {
    // The solvers can't tell that `total` stays even; no state allows `jam`.
    let report = large(
        "state { total: i64 }
    init start() { next { total: 0 } }
    event step() requires total <= 8 { next { total: total + 2 } }
    event odd(a: i64, b: i64, c: i64)
        LARGE
        requires total == 5
    {
        next { total: total }
    }
    event jam(a: i64, b: i64, c: i64)
        LARGE
        requires total < 0
    {
        next { total: total }
    }
    invariant bounded: 0 <= total and total <= 10",
    );
    let odd = allowed(&report, "odd");
    let Outcome::Undecided { reason } = &odd.outcome else {
        panic!("not undecided: {:?}", odd.outcome);
    };
    assert!(
        reason.contains(
            "`a`, `b` and `c` have 8120601 combinations, too many to try each, and `odd` was \
             tried on "
        ),
        "{reason}"
    );
    assert!(!reason.contains("every one of them"), "{reason}");
    assert_eq!(exploration(odd).states, 6);
    assert!(!exploration(odd).complete);
    let jam = allowed(&report, "jam");
    assert!(
        matches!(
            jam.outcome,
            Outcome::Refuted {
                evidence: Refutation::NoSuchInput
            }
        ),
        "{:?}",
        jam.outcome
    );
}
