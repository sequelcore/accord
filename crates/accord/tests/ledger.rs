//! Stage 3's done-when: changing a body makes exactly its own evidence, and
//! its dependents', stale; a rename changes none. Evidence is stale when its
//! obligation is decided again rather than reused from the ledger.

use std::path::PathBuf;

use accord::{Report, Solvers, verify};

#[test]
fn independent_calls_and_one_bound_call_never_share_evidence() {
    use accord::Outcome;

    let independent = include_str!("../../../conformance/cases/runtime-wrapper-fault.accord");
    let bound = include_str!("../../../conformance/cases/runtime-wrapper-bound.accord");
    // A pure call still generates the old, unnumbered wrapper query.
    let pure = "fn one() -> u8 { 0 }
fn same() -> Bool ensures result { one() == one() }";
    for (i, order) in [
        [independent, bound, pure],
        [bound, independent, pure],
        [pure, independent, bound],
        [pure, bound, independent],
    ]
    .into_iter()
    .enumerate()
    {
        let dir = std::env::temp_dir().join(format!("accord-reads-{}-{i}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let solvers = Solvers::from_env().unwrap().with_ledger(&dir);
        let check = |source: &str| verify(source, &solvers).unwrap().verdicts.remove(0);
        let mut keys = std::collections::HashSet::new();
        for warm in [false, true] {
            for source in order {
                let v = check(source);
                assert_eq!(keys.insert(v.key), !warm);
                if source == independent {
                    assert!(matches!(v.outcome, Outcome::Undecided { .. }));
                    assert!(!v.reused);
                } else {
                    assert!(matches!(v.outcome, Outcome::Proved { .. }));
                    assert_eq!(v.reused, warm);
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

const ORIGINAL: &str = "enum Light { Red, Amber, Green }

fn next(light: Light) -> Light
    ensures result != light
decide {
    | light == Red   => Green
    | light == Green => Amber
    | otherwise      => Red
}

fn add(a: i32, b: i32) -> i32
    requires a + b < 100 and a + b > 0
    ensures result == a + b
{
    a + b
}
";

/// Every name differs from `ORIGINAL`, and `add`'s body is `b + a`.
const RENAMED_AND_CHANGED: &str = "enum Signal { Stop, Wait, Go }

fn advance(s: Signal) -> Signal
    ensures result != s
decide {
    | s == Stop => Go
    | s == Go   => Wait
    | otherwise => Stop
}

fn sum(x: i32, y: i32) -> i32
    requires x + y < 100 and x + y > 0
    ensures result == x + y
{
    y + x
}
";

/// For each function, in order, whether each of its obligations was reused.
fn reuse(report: &Report) -> Vec<(String, Vec<bool>)> {
    report
        .definitions
        .iter()
        .map(|d| {
            let reused = report
                .verdicts
                .iter()
                .filter(|v| v.function == d.name)
                .map(|v| v.reused)
                .collect();
            (d.name.clone(), reused)
        })
        .collect()
}

#[test]
fn a_reachable_row_cannot_prove_coverage_after_an_edit() {
    let dir = std::env::temp_dir().join(format!("accord-polarity-{}", std::process::id()));
    std::fs::create_dir(&dir).expect("isolated ledger");
    let solvers = Solvers::from_env().unwrap().with_ledger(&dir);
    let original = "fn choose(flag: Bool) -> Bool
decide {
    | not flag => true
}
";
    // flag = false witnesses the original row and refutes coverage of
    // the edited table. Both questions send the same script to the solvers.
    let edited = original.replace("not flag", "flag");
    let first = verify(original, &solvers).unwrap();
    let second = verify(&edited, &solvers).unwrap();
    let repeated = verify(&edited, &solvers).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(first.standing, accord::Standing::Failed);
    assert_eq!(second.standing, accord::Standing::Failed);
    assert!(matches!(
        second.verdicts[0].outcome,
        accord::Outcome::Refuted { .. }
    ));
    assert!(!second.verdicts[0].reused);
    assert_eq!(repeated.standing, second.standing);
    assert!(all(&repeated, true));
}

#[test]
fn an_intent_change_updates_the_report_but_reuses_the_proof() {
    let dir = std::env::temp_dir().join(format!("accord-intent-{}", std::process::id()));
    std::fs::create_dir(&dir).expect("new isolated ledger");
    let solvers = Solvers::from_env()
        .expect("Z3 and cvc5 are available (see conformance/README.md)")
        .with_ledger(&dir);
    let original = "fn flag() -> Bool
    intent \"Returns false.\"
    ensures result
{ true }
";
    let first = verify(original, &solvers).expect("first check");
    assert!(all(&first, false));
    assert_eq!(
        first.definitions[0].intent.as_deref(),
        Some("Returns false.")
    );

    let edited = original.replace("Returns false.", "Returns true.");
    let second = verify(&edited, &solvers).expect("intent edit checks");
    assert_eq!(
        second.definitions[0].intent.as_deref(),
        Some("Returns true.")
    );
    assert_eq!(first.definitions[0].hash, second.definitions[0].hash);
    assert_eq!(first.standing, second.standing);
    assert!(all(&second, true), "prose changes no proof obligation");
    let text = accord::receipt::text(&second);
    assert!(text.contains("(unchecked): Returns true."));
    assert!(!text.contains("Returns false."));
    std::fs::remove_dir_all(&dir).expect("remove this test's ledger");
}

fn all(report: &Report, reused: bool) -> bool {
    !report.verdicts.is_empty() && report.verdicts.iter().all(|v| v.reused == reused)
}

#[test]
fn a_change_re_checks_exactly_what_it_touches_and_a_rename_nothing() {
    let dir = std::env::temp_dir().join(format!("accord-ledger-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let solvers = Solvers::from_env()
        .expect("Z3 and cvc5 are available (see conformance/README.md)")
        .with_ledger(&dir);
    let check = |source: &str| verify(source, &solvers).expect("the file checks");

    let first = check(ORIGINAL);
    assert!(all(&first, false), "an empty ledger reuses nothing");
    assert!(
        all(&check(ORIGINAL), true),
        "an unchanged file reuses everything"
    );

    // A body change: only `add`'s evidence is decided again.
    let changed = ORIGINAL.replace("    a + b\n}", "    b + a\n}");
    let after_change = reuse(&check(&changed));
    assert!(after_change[0].1.iter().all(|&r| r), "`next` is reused");
    assert!(after_change[1].1.iter().all(|&r| !r), "`add` is re-checked");

    // Renaming everything in the changed file: nothing is decided again,
    // and results read in the new names.
    let renamed = check(RENAMED_AND_CHANGED);
    assert!(all(&renamed, true), "{:?}", reuse(&renamed));
    assert_eq!(renamed.definitions[0].name, "advance");

    // An enum change reaches only the function that uses it.
    let wider = changed.replace("Green }", "Green, Off }");
    let after_enum = reuse(&check(&wider));
    assert!(after_enum[0].1.iter().any(|&r| !r), "`next` uses `Light`");
    assert!(after_enum[1].1.iter().all(|&r| r), "`add` doesn't");

    // An entry that can't be read is decided again, never trusted.
    for namespace in ["evidence", "manifests"] {
        let path = dir.join(namespace);
        if namespace == "manifests" && !path.exists() {
            continue;
        }
        for shard in std::fs::read_dir(path)
            .expect("the ledger exists")
            .flatten()
        {
            if shard.path().is_dir() {
                for entry in std::fs::read_dir(shard.path()).unwrap().flatten() {
                    if entry.path().extension().is_some_and(|ext| ext == "json") {
                        std::fs::write(entry.path(), "not evidence").expect("written");
                    }
                }
            }
        }
    }
    assert!(all(&check(ORIGINAL), false), "corrupt entries are misses");

    let _ = std::fs::remove_dir_all(&dir);
}

/// The JSON receipt of `source` checked with `solvers`, without the marks
/// of which outcomes came from the ledger, and how many did.
fn receipt(source: &str, solvers: &Solvers) -> (serde_json::Value, usize) {
    let report = verify(source, solvers).expect("the case checks");
    let reused = report.verdicts.iter().filter(|v| v.reused).count();
    let mut value: serde_json::Value =
        serde_json::from_str(&accord::receipt::json(&report, "case.accord")).expect("JSON");
    fn unmark(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                map.remove("reused");
                map.values_mut().for_each(unmark);
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(unmark),
            _ => {}
        }
    }
    unmark(&mut value);
    (value, reused)
}

/// Conformance cases with a decision table, each correct version beside a
/// fault that edits it, so the two ask the solvers the same questions, some
/// of them of opposite polarity. `call-decide` adds a callee's body to the
/// key.
const TABLES: [&str; 12] = [
    "decide",
    "decide-fault",
    "decide-shadowed",
    "decide-shadowed-fault",
    "decide-otherwise",
    "decide-otherwise-fault",
    "decide-arith",
    "decide-arith-fault",
    "example-decide",
    "example-decide-fault",
    "call-decide",
    "proof-outcome-drop-row-fault",
];

/// A ledger is only a cache: checking with one, filled in either order by
/// programs that share scripts, gives the receipt checking without one
/// gives. A case that fails without it is the polarity of
/// `a_reachable_row_cannot_prove_coverage_after_an_edit`.
#[test]
fn a_ledger_filled_in_either_order_changes_no_receipt() {
    // On the stack the compiler's own threads take.
    std::thread::Builder::new()
        .stack_size(accord::STACK)
        .spawn(ledger_filled_in_either_order)
        .expect("a thread")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

fn ledger_filled_in_either_order() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/cases");
    let mut cases: Vec<(&str, String)> = TABLES
        .iter()
        .map(|name| {
            let path = dir.join(format!("{name}.accord"));
            (
                *name,
                std::fs::read_to_string(&path).expect("readable case"),
            )
        })
        .collect();
    // A row one table reaches with `flag = false`, and a table that input
    // misses: the same script, asked of some input and of every input.
    let reached = "fn choose(flag: Bool) -> Bool\ndecide {\n    | not flag => true\n}\n";
    cases.push(("a reachable row", reached.to_string()));
    cases.push(("a table it misses", reached.replace("not flag", "flag")));
    let solvers = Solvers::from_env().expect("Z3 and cvc5 are available");
    let fresh = |order: &str| {
        let dir = std::env::temp_dir().join(format!("accord-order-{order}-{}", std::process::id()));
        std::fs::create_dir(&dir).expect("new isolated ledger");
        (solvers.clone().with_ledger(&dir), dir)
    };
    let cold: Vec<_> = cases.iter().map(|(_, s)| receipt(s, &solvers).0).collect();
    let (forward, forward_dir) = fresh("forward");
    let (reverse, reverse_dir) = fresh("reverse");
    let mut reused = [0; 3];
    let mut differ = Vec::new();
    let mut compare = |pass: usize, index: usize, ledger: &Solvers| {
        let (warm, count) = receipt(&cases[index].1, ledger);
        reused[pass] += count;
        if warm != cold[index] {
            differ.push(format!("pass {pass}: {}", cases[index].0));
        }
    };
    for index in 0..cases.len() {
        compare(0, index, &forward);
    }
    for index in (0..cases.len()).rev() {
        compare(1, index, &reverse);
    }
    // Every case again, now that each of its outcomes may be stored.
    for index in 0..cases.len() {
        compare(2, index, &forward);
    }
    let _ = std::fs::remove_dir_all(forward_dir);
    let _ = std::fs::remove_dir_all(reverse_dir);
    assert!(differ.is_empty(), "receipts differ:\n{}", differ.join("\n"));
    // Each order shared outcomes between cases, and the second pass reused
    // more than the first: the comparisons are of reused outcomes.
    assert!(reused[0] > 0 && reused[1] > 0, "{reused:?}");
    assert!(reused[2] > reused[0], "{reused:?}");
}

#[test]
fn without_a_ledger_nothing_is_reused() {
    let solvers = Solvers::from_env().expect("Z3 and cvc5 are available");
    verify(ORIGINAL, &solvers).expect("the file checks");
    assert!(all(&verify(ORIGINAL, &solvers).expect("checks"), false));
}

#[test]
fn mutant_ledger_entries_do_not_change_ordinary_receipts() {
    // `positive` calls a runtime function; mutating `>=` to `>` breaks its
    // single postcondition and produces the same SMT-LIB script as checking
    // that mutant body directly. Mutation replay (`breaks`) judges the runtime
    // call through assumed call values (`WeakCallee`), whereas an ordinary
    // check replays the runtime call and produces `Refuted`.
    let original = "runtime fn read_byte() -> u8 / { stdin }
fn positive() -> Bool / { stdin }
    ensures result
{
    read_byte() >= 0
}
";
    let mutant_body = original.replace("read_byte() >= 0", "read_byte() > 0");
    let warm_dir = std::env::temp_dir().join(format!("accord-mutant-ord-{}", std::process::id()));
    let cold_dir = std::env::temp_dir().join(format!("accord-mutant-cold-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&warm_dir);
    let _ = std::fs::remove_dir_all(&cold_dir);
    std::fs::create_dir(&warm_dir).unwrap();
    std::fs::create_dir(&cold_dir).unwrap();

    let base = Solvers::from_env().expect("Z3 and cvc5 are available");
    let warm_solvers = base.clone().with_ledger(&warm_dir).with_mutation();
    let mutated = verify(original, &warm_solvers).expect("original verifies with mutation");
    assert_eq!(mutated.standing, accord::Standing::Verified);
    assert!(
        mutated.strength.iter().any(|s| s.caught > 0),
        "mutation should catch the `>` mutant: {:?}",
        mutated.strength
    );

    let warm_report = verify(&mutant_body, &base.clone().with_ledger(&warm_dir)).unwrap();
    let cold_report = verify(&mutant_body, &base.with_ledger(&cold_dir)).unwrap();
    let warm_json = accord::receipt::json(&warm_report, "case.accord");
    let cold_json = accord::receipt::json(&cold_report, "case.accord");
    let _ = std::fs::remove_dir_all(&warm_dir);
    let _ = std::fs::remove_dir_all(&cold_dir);

    assert!(
        matches!(
            warm_report.verdicts[0].outcome,
            accord::Outcome::Refuted { .. }
        ),
        "expected Refuted, got {:?}",
        warm_report.verdicts[0].outcome
    );
    assert_eq!(warm_json, cold_json);
}

#[test]
fn generic_binders_are_positional_and_bounds_bind_evidence() {
    let dir = std::env::temp_dir().join(format!("accord-binders-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let solvers = Solvers::from_env().unwrap().with_ledger(&dir);
    let original = "fn keep<K: Eq>(x: K) -> K ensures result == x { x }";
    let check = |s: &str| verify(s, &solvers).unwrap().verdicts.remove(0);
    let first = check(original);
    let renamed = check(&original.replace('K', "Key"));
    assert_eq!(first.definition, renamed.definition);
    assert!(renamed.reused);
    let changed = check(&original.replace("Eq", "Ord"));
    assert_ne!(first.definition, changed.definition);
    assert!(!changed.reused);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn generic_data_order_and_bounds_bind_evidence() {
    let dir = std::env::temp_dir().join(format!("accord-generic-data-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let solvers = Solvers::from_env().unwrap().with_ledger(&dir);
    let source = "record Pair<T: Eq> { x: T, y: Bool }
        fn keep<K: Ord>(p: Pair<K>) -> Pair<K> ensures result == p { p }";
    let check = |s: &str| verify(s, &solvers).unwrap().verdicts.remove(0);
    let first = check(source);
    for change in [
        source.replace("x: T, y: Bool", "y: Bool, x: T"),
        source.replace("T: Eq", "T: Ord"),
    ] {
        let other = check(&change);
        assert_ne!(first.definition, other.definition, "{change}");
        assert!(!other.reused);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
