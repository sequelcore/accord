//! A receipt is evidence only if checking the same file again gives the same
//! receipt, byte for byte: the same outcomes, keys, hashes, counterexamples,
//! witnesses, open cases and surviving mutants.

use accord::{Solvers, receipt, verify};

#[test]
fn duplicate_obligations_reuse_only_earlier_evidence() {
    let source = "fn zebra(x: i32) -> i32 ensures result == x { x }
fn middle(x: i32) -> i32 ensures result != x { x }
fn apple(y: i32) -> i32 ensures result == y { y }
fn last(y: i32) -> i32 ensures result != y { y }";
    let dir = std::env::temp_dir().join(format!("accord-duplicates-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let solvers = Solvers::from_env().unwrap().with_ledger(&dir);
    for warm in [false, true] {
        let report = verify(source, &solvers).unwrap();
        let flags: Vec<_> = report
            .verdicts
            .iter()
            .map(|v| (v.function.as_str(), v.reused))
            .collect();
        assert_eq!(
            flags,
            [
                ("zebra", warm),
                ("middle", warm),
                ("apple", true),
                ("last", true)
            ]
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn exploration_and_both_solver_batches_keep_machine_member_order() {
    use accord::ObligationKind::{Allowed, Invariant, Overflow};

    let source = include_str!("../../../conformance/cases/machine-dead-event-fault.accord");
    let report = verify(source, &Solvers::from_env().unwrap()).unwrap();
    let order: Vec<_> = report.verdicts.iter().map(|v| (v.kind, v.line)).collect();
    assert_eq!(
        order,
        [
            (Invariant, 12),
            (Invariant, 16),
            (Allowed, 16),
            (Overflow, 20),
            (Overflow, 22),
            (Invariant, 26),
            (Allowed, 26),
        ]
    );
    assert!(
        report.verdicts[2]
            .exploration
            .as_ref()
            .unwrap()
            .trace
            .is_some()
    );
    assert!(matches!(
        report.verdicts[6].outcome,
        accord::Outcome::Refuted { .. }
    ));
}

#[test]
fn functions_keep_source_order_across_independent_searches_and_mutants() {
    let source = "fn zebra() -> i32 ensures result >= 0 { 5 }
fn unreachable(x: i32) -> i32 requires x > 0 and x < 0 { x }
fn plain(x: i32) -> i32 { x }
fn apple() -> i32 ensures result >= 0 { 2 }
fn empty(x: i32) -> i32 requires x != x { x }";
    let sources = accord::Sources::files(vec![("cases.accord".into(), source.into())]);
    let solvers = Solvers::from_env().unwrap().with_mutation();
    let report = accord::verify_program(&sources, None, &solvers).unwrap();
    let openness: Vec<_> = report
        .openness
        .iter()
        .map(|d| d.function.as_str())
        .collect();
    assert_eq!(openness, ["zebra", "apple"]);
    assert_eq!(
        accord::empty_domains(&sources, None, &report, &solvers).unwrap(),
        ["unreachable", "empty"]
    );
    let survivors: Vec<_> = report
        .strength
        .iter()
        .map(|s| {
            let results: Vec<_> = s.survivors.iter().map(|m| m.mutant.as_str()).collect();
            (s.function.as_str(), s.tried, results)
        })
        .collect();
    assert_eq!(
        survivors,
        [("zebra", 2, vec!["6", "4"]), ("apple", 2, vec!["3", "1"])]
    );
}

/// The questions are asked at once, so their answers arrive in any order.
#[test]
fn idle_ensures_keep_source_order_and_name_a_clause_once() {
    let source = "fn zebra(n: i64) -> i64
    requires n > 0
    ensures n < 0 implies result == 1
    ensures n > 5 implies result == n
    ensures (n == 0 implies result == 2) and (n == -1 implies result == 3)
{ n }
fn empty(n: i64) -> i64
    requires n > 0 and n < 0
    ensures n == 7 implies result == 1
{ n }
fn apple(n: u8) -> u8
    ensures n > 255 implies result == 1
{ n }
fn middle(n: i64) -> i64
    requires n > 0
    ensures n > 1 implies n < 1 implies result == 1
{ n }";
    let sources = accord::Sources::files(vec![("cases.accord".into(), source.into())]);
    let solvers = Solvers::from_env().unwrap();
    let report = accord::verify_program(&sources, None, &solvers).unwrap();
    for _ in 0..3 {
        let idle = accord::idle_ensures(&sources, None, &report, &solvers).unwrap();
        let named: Vec<_> = idle.iter().map(|i| (i.function.as_str(), i.line)).collect();
        assert_eq!(
            named,
            [("zebra", 3), ("zebra", 5), ("apple", 12), ("middle", 16)]
        );
    }
}

/// Cases whose receipts hold every kind of model the solvers give.
const CASES: [&str; 6] = [
    "proof-outcome",          // witnesses, an open case and surviving mutants
    "decide-fault",           // a counterexample to coverage
    "overflow-fault",         // integer counterexamples
    "list-in-fault",          // a list read back from a model
    "text-accented-fault",    // a text read back from a model
    "decide-otherwise-fault", // a row no input reaches
];

#[test]
fn checking_a_file_twice_gives_the_same_receipt() {
    for case in CASES {
        let path = format!(
            "{}/../../conformance/cases/{case}.accord",
            env!("CARGO_MANIFEST_DIR")
        );
        let source = std::fs::read_to_string(&path).expect("the case");
        let receipt = || {
            let solvers = Solvers::from_env()
                .expect("Z3 and cvc5 are available (see conformance/README.md)")
                .with_mutation();
            let report = verify(&source, &solvers).expect("the case checks");
            receipt::json(&report, case)
        };
        let (first, second) = (receipt(), receipt());
        assert_eq!(first, second, "{case}'s receipt changed between two checks");
    }
}
