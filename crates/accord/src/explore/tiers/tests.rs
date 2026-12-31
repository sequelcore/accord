use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use super::{Verdict, both, calls, induct, induct_with, search, with_members};
use crate::{Outcome, Solvers, verify};

/// The registered suite, with each valid machine's expected `k`.
const VALID: [(&str, usize); 10] = [
    ("escrow", 1),
    ("token-bucket", 1),
    ("session", 1),
    ("order", 1),
    ("breaker", 1),
    ("queue", 1),
    ("lock", 1),
    ("shutdown", 2),
    ("handshake", 3),
    ("payout", 4),
];
/// Each planted fault with the events its shortest run is expected to take.
const FAULTS: [(&str, usize); 5] = [
    ("bucket-overfill", 2),
    ("escrow-refund", 3),
    ("lock-upgrade", 3),
    ("handshake-resume", 5),
    ("breaker-probes", 8),
];
const BOUNDARY: [&str; 4] = ["quorum", "deep-fault", "node-list", "liveness"];

fn read(folder: &str, name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/design/measurements/2026-12-30-tiered-machine-experiment/suite")
        .join(folder)
        .join(format!("{name}.accord"));
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn solvers() -> Solvers {
    Solvers::from_env().expect("Z3 and cvc5 are available")
}

/// A verdict without its details, its run in source terms.
fn shown(verdict: &Verdict, run: impl Fn(&super::Broken) -> Vec<String>) -> String {
    match verdict {
        Verdict::Proved { k } => format!("Proved k={k}"),
        Verdict::Refuted(broken) => {
            format!("Refuted by {}: {}", run(broken).join(" "), broken.how)
        }
        Verdict::Undecided(reason) => format!("Undecided: {reason}"),
        Verdict::Unsupported(reason) => format!("Unsupported: {reason}"),
    }
}

/// Both tiers' verdict and Tier 2's own, on `source`.
fn verdicts(source: &str) -> (String, String) {
    with_members(source, |members| {
        let show = |verdict| shown(&verdict, |broken| calls(members, broken));
        (
            show(both(members, &solvers())),
            show(induct(members, false, &solvers())),
        )
    })
    .expect("the machine is accepted")
}

/// A counter with `init` and `event` in place, that must stay under 10.
fn counter(init: &str, event: &str) -> String {
    format!(
        "machine Counter {{
    state {{
        n: i32,
    }}

    init start{init}

    event move{event}

    invariant small: n < 10
}}
"
    )
}

#[test]
fn a_bounded_counter_is_proved() {
    let source = counter(
        "() { next { n: 0 } }",
        "()\n requires n < 9 { next { n: n + 1 } }",
    );
    let (both, alone) = verdicts(&source);
    assert_eq!(both, "Proved k=1");
    assert_eq!(alone, "Proved k=1");
}

#[test]
fn both_tiers_find_the_same_shortest_run() {
    let source = counter(
        "() { next { n: 7 } }",
        "()\n requires n < 10 { next { n: n + 1 } }",
    );
    let (both, alone) = verdicts(&source);
    let run = "Refuted by start() move() move() move(): invariant small: n < 10";
    assert_eq!(both, run);
    assert_eq!(alone, run);
}

#[test]
fn an_init_can_break_the_machine() {
    let source = counter(
        "(by: i32)\n requires by >= 0 and by <= 10 { next { n: by } }",
        "()\n requires n < 9 { next { n: n + 1 } }",
    );
    let (both, alone) = verdicts(&source);
    assert_eq!(both, "Refuted by start(10): invariant small: n < 10");
    assert_eq!(alone, both);
}

/// The invariant holds of every state, but the event's own arithmetic fails.
#[test]
fn a_reachable_overflow_breaks_the_machine() {
    let source = counter(
        "() { next { n: 0 } }",
        "(by: i32) { next { n: if by + n > 0 { 0 } else { 1 } } }",
    );
    let (both, alone) = verdicts(&source);
    assert!(both.starts_with("Refuted by start() move("), "{both}");
    assert!(alone.starts_with("Refuted by start() move("), "{alone}");
}

#[test]
fn a_table_that_misses_a_state_breaks_the_machine() {
    let source = counter(
        "() { next { n: 0 } }",
        "() decide {
        | n > 0 => next { n: 0 }
        | n < 0 => next { n: 0 }
    }",
    );
    let (both, alone) = verdicts(&source);
    assert!(both.starts_with("Refuted by start() move():"), "{both}");
    assert!(alone.starts_with("Refuted by start() move():"), "{alone}");
}

/// With no way to start, no run breaks anything: that must not prove it.
#[test]
fn a_machine_that_never_starts_is_not_proved() {
    let source = counter(
        "(by: i32)\n requires by > 0 and by < 0 { next { n: 0 } }",
        "() { next { n: n } }",
    );
    let (both, alone) = verdicts(&source);
    assert!(both.starts_with("Undecided: no init"), "{both}");
    assert!(alone.starts_with("Undecided: no init"), "{alone}");
}

/// Without comparing states, a path that repeats one would satisfy the step
/// for every k.
#[test]
fn an_unreachable_loop_of_states_does_not_block_induction() {
    let source = "machine Loop {
    state {
        at: i32,
    }

    init start() {
        next { at: 0 }
    }

    event stay()
        requires at == 5
    {
        next { at: 5 }
    }

    event leave()
        requires at == 5
    {
        next { at: 10 }
    }

    invariant never: at != 10
}
";
    let (both, alone) = verdicts(source);
    assert_eq!(both, "Proved k=2");
    assert_eq!(alone, "Proved k=2");
}

#[test]
fn what_the_scripts_do_not_model_is_unsupported() {
    let source = "machine Counter {
    state {
        n: i32,
    }

    init start() {
        next { n: 0 }
    }

    fn doubled() -> i32
        requires n >= 0 and n < 10
    {
        n * 2
    }

    event move()
        requires n < 9
    {
        next { n: if doubled() > 10 { 0 } else { n + 1 } }
    }

    invariant small: 0 <= n and n < 10
}
";
    let (both, alone) = verdicts(source);
    assert!(both.starts_with("Unsupported: "), "{both}");
    assert!(alone.starts_with("Unsupported: "), "{alone}");
}

/// Each event numbers its enums on its own, so a parameter's enum in one can
/// share a name with another's.
#[test]
fn enums_numbered_differently_are_never_confused() {
    let source = "enum Color { Red, Green }
enum Shape { Round, Square, Flat }

machine Pair {
    state {
        n: i32,
    }

    init start() {
        next { n: 0 }
    }

    event paint(color: Color) {
        next { n: if color == Red { 0 } else { 1 } }
    }

    event shape(shape: Shape) {
        next { n: if shape == Flat { 2 } else { 1 } }
    }

    invariant small: n < 2
}
";
    let (both, alone) = verdicts(source);
    assert!(both.starts_with("Refuted by start() shape("), "{both}");
    assert_eq!(
        alone,
        "Unsupported: two events number their enums differently"
    );
}

/// The registered outcomes. The k and the number of events are the
/// expectations the record made before the first run.
#[test]
fn the_suite_ends_as_registered() {
    for (name, k) in VALID {
        let (both, alone) = verdicts(&read("valid", name));
        assert_eq!(both, format!("Proved k={k}"), "{name}");
        assert_eq!(alone, both, "{name}");
    }
    for (name, events) in FAULTS {
        with_members(&read("faults", name), |members| {
            let broken = search(members).broken.expect(name);
            assert_eq!(broken.steps.len(), events + 1, "{name}");
            // Tier 2 looks no deeper than its k, and must not prove these.
            let alone = induct(members, false, &solvers());
            assert!(
                matches!(alone, Verdict::Refuted(_) | Verdict::Undecided(_)),
                "{name}"
            );
        })
        .expect("the machine is accepted");
    }
    for name in ["quorum", "deep-fault"] {
        let (both, alone) = verdicts(&read("boundary", name));
        assert!(both.starts_with("Undecided: "), "{name}: {both}");
        assert!(alone.starts_with("Undecided: "), "{name}: {alone}");
    }
    for name in ["node-list", "liveness"] {
        assert!(with_members(&read("boundary", name), |_| ()).is_err());
    }
}

/// Milliseconds that `run` takes, and what it gives.
fn timed<T>(run: impl FnOnce() -> T) -> (f64, T) {
    let start = Instant::now();
    let out = run();
    (start.elapsed().as_secs_f64() * 1e3, out)
}

/// `accord check`'s outcomes on a machine, counted.
fn counted(source: &str, solvers: &Solvers) -> String {
    let report = verify(source, solvers).expect("the machine is accepted");
    let count = |wanted: fn(&Outcome) -> bool| {
        report
            .verdicts
            .iter()
            .filter(|v| wanted(&v.outcome))
            .count()
    };
    format!(
        "{} proved; {} not inductive; {} refuted; {} other",
        count(|o| matches!(o, Outcome::Proved { .. })),
        count(|o| matches!(o, Outcome::NotInductive { .. })),
        count(|o| matches!(o, Outcome::Refuted { .. })),
        count(|o| !matches!(
            o,
            Outcome::Proved { .. } | Outcome::NotInductive { .. } | Outcome::Refuted { .. }
        )),
    )
}

#[test]
fn solver_disagreement_at_k1_fails_closed_even_when_k2_proves() {
    let source = read("valid", "shutdown");
    let solvers = solvers();
    let verdict = with_members(&source, |members| {
        induct_with(members, true, &solvers, |k, script| {
            if k == 1 {
                Err("solvers disagreed: z3 sat, cvc5 unsat".to_string())
            } else {
                solvers.validates_translation(script)
            }
        })
    })
    .expect("shutdown parses and checks");
    assert!(
        matches!(verdict, Verdict::Undecided(ref msg) if msg.contains("solvers disagreed")),
        "solver disagreement at k=1 must fail closed as Undecided"
    );
}

/// The registered measurement. It prints one line for each run: the
/// machine's folder and name, what ran, the run's number, milliseconds and
/// the outcome.
#[test]
#[ignore = "a measurement, run by hand in a release build"]
fn measure() {
    let suite = VALID
        .iter()
        .map(|(name, _)| ("valid", *name))
        .chain(FAULTS.iter().map(|(name, _)| ("faults", *name)))
        .chain(BOUNDARY.iter().map(|name| ("boundary", *name)));
    for (folder, name) in suite {
        let source = read(folder, name);
        let line = |what: &str, run: usize, ms: f64, outcome: String| {
            println!("RUN\t{folder}\t{name}\t{what}\t{run}\t{ms:.3}\t{outcome}");
        };
        let accepted = with_members(&source, |members| {
            for run in 0..31 {
                let (ms, found) = timed(|| search(members));
                let outcome = found.broken.as_ref().map_or_else(
                    || "no run breaks it".to_string(),
                    |b| format!("Refuted by {}: {}", calls(members, b).join(" "), b.how),
                );
                let seen = format!(
                    "{outcome}; {} states, {} calls, complete {}",
                    found.states, found.attempts, found.complete
                );
                line("tier1", run, ms, seen);
            }
            let show = |verdict: &Verdict| shown(verdict, |broken| calls(members, broken));
            for run in 0..15 {
                let fresh = solvers();
                let (ms, verdict) = timed(|| induct(members, false, &fresh));
                line("tier2", run, ms, show(&verdict));
                let fresh = solvers();
                let (ms, verdict) = timed(|| both(members, &fresh));
                line("both", run, ms, show(&verdict));
            }
            for run in 0..5 {
                let fresh = solvers();
                let (ms, outcome) = timed(|| counted(&source, &fresh));
                line("check", run, ms, outcome);
            }
        });
        if let Err(why) = accepted {
            line("rejected", 0, 0.0, why);
        }
    }
}
