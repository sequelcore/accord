use std::path::PathBuf;

use accord::{ObligationKind, Outcome, Report, Solvers, receipt, verify};

struct Fixture(PathBuf, Solvers);

impl Fixture {
    fn new(label: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("accord-manifest-{}-{label}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let solvers = Solvers::from_env().unwrap().with_ledger(&dir);
        Self(dir, solvers)
    }

    fn check(&self, source: &str) -> Report {
        verify(source, &self.1).unwrap()
    }

    fn clear_evidence(&self) {
        std::fs::remove_dir_all(self.0.join("evidence")).unwrap();
    }

    fn manifests(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.0.join("manifests"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_dir())
            .flat_map(|path| std::fs::read_dir(path).unwrap())
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const WITNESS: &str = "fn pick(flag: Bool) -> Bool
    ensures result == flag
decide {
    | flag => true
    | otherwise => false
}
";

fn receipts(mut report: Report) -> (String, String) {
    for verdict in &mut report.verdicts {
        verdict.reused = false;
    }
    (
        receipt::json(&report, "case.accord"),
        receipt::text(&report),
    )
}

#[test]
fn a_manifest_alone_restores_both_receipts() {
    let fixture = Fixture::new("receipts");
    let cold = fixture.check(WITNESS);
    assert!(
        cold.verdicts
            .iter()
            .any(|v| matches!(&v.outcome, Outcome::Proved { witness: Some(_) }))
    );
    fixture.clear_evidence();
    let warm = fixture.check(WITNESS);
    assert!(warm.verdicts.iter().all(|v| v.reused));
    assert!(!fixture.0.join("evidence").exists());
    assert_eq!(receipts(warm), receipts(cold));
}

fn overflow_edit(label: &str, original: &str) {
    let fixture = Fixture::new(label);
    let first = fixture.check(original);
    assert!(
        first
            .verdicts
            .iter()
            .all(|v| matches!(v.outcome, Outcome::Proved { .. }))
    );
    fixture.clear_evidence();
    assert!(fixture.check(original).verdicts.iter().all(|v| v.reused));
    let edited = fixture.check(&original.replace("a + 1", "a + b"));
    assert_ne!(edited.verdicts[0].definition, first.verdicts[0].definition);
    assert!(
        edited
            .verdicts
            .iter()
            .any(|v| v.kind == ObligationKind::Overflow
                && !v.reused
                && matches!(v.outcome, Outcome::Refuted { .. }))
    );
}

#[test]
fn unused_let_collision() {
    overflow_edit(
        "let",
        "fn f(a: u8, b: u8) -> Bool
    requires a < 255
    ensures result
{ let unused = a + 1
  true }
",
    );
}

#[test]
fn match_scrutinee_collision() {
    overflow_edit(
        "match",
        "enum Tag { A(value: u8) }
fn f(a: u8, b: u8) -> Bool
    requires a < 255
    ensures result
{ match Tag.A(value: a + 1) { | A(_) => true } }
",
    );
}

#[test]
fn transitive_spec_body_edit() {
    let fixture = Fixture::new("spec");
    let source = "spec fn leaf(x: Bool) -> Bool { x }
spec fn middle(x: Bool) -> Bool { leaf(x: x) }
fn outer(x: Bool) -> Bool ensures result == middle(x: x) { x }
";
    let first = fixture.check(source);
    fixture.clear_evidence();
    assert!(
        fixture
            .check(source)
            .verdicts
            .iter()
            .any(|v| v.function == "outer" && v.reused)
    );
    let edited = fixture.check(&source.replacen("{ x }", "{ not x }", 1));
    assert_ne!(first.definitions[2].hash, edited.definitions[2].hash);
    assert!(edited.verdicts.iter().any(|v| v.function == "outer"
        && !v.reused
        && matches!(v.outcome, Outcome::Refuted { .. })));
}

#[test]
fn moved_lines_and_rewritten_clauses_refresh_manifest_payloads() {
    let fixture = Fixture::new("layout");
    let original = fixture.check(WITNESS);
    for (index, source) in [
        format!("\n{WITNESS}"),
        WITNESS.replace("result == flag", "flag == result"),
    ]
    .iter()
    .enumerate()
    {
        fixture.clear_evidence();
        let changed = fixture.check(source);
        if index == 0 {
            assert_eq!(changed.definitions[0].hash, original.definitions[0].hash);
        }
        assert_eq!(fixture.manifests().len(), index + 2);
        assert_eq!(
            receipts(changed),
            receipts(Fixture::new(&format!("fresh-{index}")).check(source))
        );
    }
}

#[test]
fn structural_edits_invalidate_the_manifest_even_with_the_same_result() {
    for (i, (declaration, changed, ty)) in [
        (
            "pub record Pair { a: Bool, b: Bool }",
            "pub record Pair { b: Bool, a: Bool }",
            "Pair",
        ),
        ("pub enum Tag { A, B }", "pub enum Tag { B, A }", "Tag"),
        (
            "pub enum Tag { A = \"a\", B = \"b\" }",
            "pub enum Tag { A = \"b\", B = \"a\" }",
            "Tag",
        ),
        (
            "pub enum Tag { A(a: Bool, b: Bool) }",
            "pub enum Tag { A(b: Bool, a: Bool) }",
            "Tag",
        ),
        ("record Pair { a: i32 }", "record Pair { a: i64 }", "Pair"),
    ]
    .into_iter()
    .enumerate()
    {
        let fixture = Fixture::new(&format!("shape-{i}"));
        let source = format!("{declaration}\nfn keep(x: {ty}) -> Bool ensures result {{ true }}");
        let first = fixture.check(&source);
        fixture.clear_evidence();
        let second = fixture.check(&source.replace(declaration, changed));
        assert_ne!(
            first.definitions[0].hash, second.definitions[0].hash,
            "{changed}"
        );
        assert_eq!(fixture.manifests().len(), 2);
        assert!(!second.verdicts[0].reused);
    }
}

#[test]
fn ordinary_body_edit_reuses_the_callers_manifest() {
    let fixture = Fixture::new("ordinary");
    let source = "fn inner(x: Bool) -> Bool ensures result == x { x }
fn outer(x: Bool) -> Bool ensures result == x { inner(x: x) }";
    fixture.check(source);
    fixture.clear_evidence();
    let edited = source.replace("{ x }", "{ not not x }");
    let warm = fixture.check(&edited);
    assert!(
        warm.verdicts
            .iter()
            .any(|v| v.function == "inner" && !v.reused)
    );
    assert!(
        warm.verdicts
            .iter()
            .any(|v| v.function == "outer" && v.reused)
    );
    assert_eq!(fixture.manifests().len(), 3);
    assert_eq!(
        receipts(warm),
        receipts(Fixture::new("ordinary-cold").check(&edited))
    );
}

#[test]
fn a_body_edit_with_no_obligations_needs_no_solver_queries() {
    let fixture = Fixture::new("no-queries");
    let source = "fn inner(x: Bool) -> Bool { x }
fn outer(x: Bool) -> Bool ensures result { let y = inner(x: x)
    y or not y }";
    fixture.check(source);
    fixture.clear_evidence();
    // Start with empty in-memory query caches as well.
    let solvers = Solvers::from_env().unwrap().with_ledger(&fixture.0);
    let warm = verify(&source.replace("{ x }", "{ not x }"), &solvers).unwrap();
    assert_eq!(warm.verdicts.len(), 1);
    assert!(warm.verdicts[0].reused);
    assert!(!fixture.0.join("evidence").exists());
}

#[test]
fn ordinary_contract_edits_invalidate_the_caller() {
    let source = "fn inner(x: i32) -> Bool / { stderr } requires x >= 0 ensures result { true }
fn outer() -> Bool / { stderr, stdout } ensures result { inner(x: 1) }";
    for (label, from, to) in [
        ("requires", "x >= 0", "x > 0"),
        ("ensures", "ensures result", "ensures result == true"),
        ("signature", "i32", "i64"),
        ("effects", "{ stderr }", "{ stdout }"),
    ] {
        let fixture = Fixture::new(label);
        let cold = fixture.check(source);
        fixture.clear_evidence();
        let warm = fixture.check(&source.replacen(from, to, 1));
        assert_ne!(
            cold.definitions[1].hash, warm.definitions[1].hash,
            "{label}"
        );
        assert!(
            warm.verdicts
                .iter()
                .any(|v| v.function == "outer" && !v.reused),
            "{label}"
        );
    }
}

#[test]
fn a_warm_check_matches_a_cold_one_when_a_contract_names_an_equal_declaration() {
    let specs = "spec fn left(n: i64) -> i64 { n }
spec fn right(n: i64) -> i64 { n }
fn need(n: i64, v: i64) -> Bool requires v == NAME(n: n) ensures result { true }
fn target(n: i64, v: i64, w: i64) -> Bool
    requires v == left(n: n) and w == right(n: n)
    ensures result
{ need(n: n, v: v) }";
    let records = "record Left { x: i64 }
record Right { x: i64 }
fn make(v: i64) -> NAME ensures result.x == v { NAME { x: v } }
fn need(r: NAME) -> Bool requires r.x == 0 ensures result { true }
fn target(a: Left, b: Right) -> Bool ensures result { need(r: make(v: 0)) }";
    let keys = |report: &Report| -> Vec<String> {
        let target = report.verdicts.iter().filter(|v| v.function == "target");
        target.map(|v| v.key.clone()).collect()
    };
    for (kind, source, names) in [
        ("specs", specs, ["left", "right"]),
        ("records", records, ["Left", "Right"]),
    ] {
        let [a, b] = names.map(|name| source.replace("NAME", name));
        for (direction, first, second) in [("forward", &a, &b), ("inverse", &b, &a)] {
            let label = format!("equal-{kind}-{direction}");
            let fixture = Fixture::new(&label);
            let before = fixture.check(first);
            assert!(
                before
                    .verdicts
                    .iter()
                    .all(|v| matches!(v.outcome, Outcome::Proved { .. })),
                "{label}"
            );
            fixture.clear_evidence();
            let warm = fixture.check(second);
            let cold = Fixture::new(&format!("{label}-cold")).check(second);
            assert_ne!(keys(&before), keys(&cold), "{label}");
            assert_eq!(keys(&warm), keys(&cold), "{label}");
            assert!(
                warm.verdicts
                    .iter()
                    .filter(|v| v.function == "target")
                    .all(|v| !v.reused),
                "{label}"
            );
            assert_eq!(receipts(warm), receipts(cold), "{label}");
        }
    }
}

#[test]
fn callee_body_edit_rechecks_the_callers_witness() {
    let fixture = Fixture::new("callee");
    let source = "fn test(flag: Bool) -> Bool ensures result == flag { flag }
fn pick(flag: Bool) -> Bool
decide {
    | test(flag: flag) => true
    | otherwise => false
}
";
    let first = fixture.check(source);
    assert!(first.verdicts.iter().any(
        |v| v.function == "pick" && matches!(&v.outcome, Outcome::Proved { witness: Some(_) })
    ));
    fixture.clear_evidence();
    assert!(
        fixture
            .check(source)
            .verdicts
            .iter()
            .any(|v| v.function == "pick"
                && v.reused
                && matches!(&v.outcome, Outcome::Proved { witness: Some(_) }))
    );
    assert!(!fixture.0.join("evidence").exists());
    let second = fixture.check(&source.replace("{ flag }", "{ false }"));
    assert!(
        second
            .verdicts
            .iter()
            .filter(|v| v.function == "pick")
            .all(|v| !v.reused)
    );
    assert_ne!(receipts(first), receipts(second));
}

#[test]
fn machine_fold_reuses_the_manifest_after_a_helper_body_edit() {
    let fixture = Fixture::new("machine-helper");
    let source = include_str!("../../../conformance/cases/fold-init-requires.accord")
        .replace(
            "machine Total",
            "fn keep(x: i64) -> i64 ensures result == x { x }\nmachine Total",
        )
        .replace("next { sum: start }", "next { sum: keep(x: start) }");
    fixture.check(&source);
    fixture.clear_evidence();
    let edited = source.replace("{ x }", "{ if true { x } else { 0 } }");
    let warm = fixture.check(&edited);
    let mut caller = warm.verdicts.iter().filter(|v| v.function == "total");
    assert!(caller.next().is_some_and(|v| v.reused));
    assert!(caller.all(|v| v.reused));
    assert_eq!(
        receipts(warm),
        receipts(Fixture::new("machine-helper-cold").check(&edited))
    );
}

#[test]
fn fold_step_body_edit_reuses_the_callers_manifest() {
    let fixture = Fixture::new("step");
    let source = include_str!("../../../conformance/cases/fold-until.accord");
    fixture.check(source);
    fixture.clear_evidence();
    let edited = source.replace("length(name) <= 100", "length(name) < 99");
    let warm = fixture.check(&edited);
    for caller in ["bounded", "guarded"] {
        let mut verdicts = warm.verdicts.iter().filter(|v| v.function == caller);
        assert!(verdicts.next().is_some_and(|v| v.reused), "{caller}");
        assert!(verdicts.all(|v| v.reused), "{caller}");
    }
    assert_eq!(
        receipts(warm),
        receipts(Fixture::new("step-cold").check(&edited))
    );
}

#[test]
fn fold_manifest_tracks_runtime_calls_in_the_stop_and_step() {
    let source = "runtime type Chunks
runtime type Handle
runtime fn stdin_chunks() -> Chunks / { stdin }
runtime fn coin() -> Bool
runtime fn acquire() -> Handle
runtime fn ready(h: Handle) -> Bool
record Tally { n: i64 }
fn pick() -> i64 { 0 + 0 }
fn middle() -> i64 { pick() + 0 }
fn same(a: i64, b: i64) -> Bool requires a == b ensures result { true }
fn step(r: Tally, chunk: Bytes) -> Tally
    ensures result.n == 1
{ Tally { n: STEP } }
fn target() -> Fed<Tally> / { stdin }
{
    let first = Tally { n: 0 }
    fold chunk in stdin_chunks() from r = first: step(r: r, chunk: chunk) until STOP
}";
    let same = "same(a: pick(), b: pick())";
    for (i, (step, stop, proved)) in [
        ("1", same, false),
        ("1", "same(a: middle(), b: middle())", false),
        (
            "1",
            "if pick() == pick() { true } else { same(a: 0, b: 1) }",
            false,
        ),
        ("1", "pick() - pick() == 0", false),
        (
            "1",
            "rat(1) / (rat(1) + rat(pick()) - rat(pick())) > rat(0)",
            false,
        ),
        ("if ready(h: acquire()) { 1 } else { 1 }", same, false),
        // Only the step's declaration changes, so the proof still succeeds.
        (
            "if pick() == 0 { 1 } else { 1 }",
            "same(a: r.n, b: 1)",
            true,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let fixture = Fixture::new(&format!("fold-runtime-{i}"));
        let original = source.replace("STEP", step).replace("STOP", stop);
        let edited = original.replace("{ 0 + 0 }", "{ if coin() { 0 + 1 } else { 0 + 0 } }");
        let passes = |report: &Report| {
            let mut target = report
                .verdicts
                .iter()
                .filter(|v| v.function == "target")
                .peekable();
            assert!(target.peek().is_some());
            target.all(|v| matches!(v.outcome, Outcome::Proved { .. }))
        };
        assert!(passes(&fixture.check(&original)));
        fixture.clear_evidence();
        let warm = fixture.check(&edited);
        let clean = Fixture::new(&format!("fold-clean-{i}")).check(&edited);
        assert_eq!(passes(&clean), proved, "{stop}");
        assert_eq!(passes(&warm), proved, "{stop}");
        assert_eq!(receipts(warm), receipts(clean), "{stop}");
    }
}

#[test]
fn until_clause_edit() {
    let fixture = Fixture::new("until");
    let source = include_str!("../../../conformance/cases/fold-until.accord");
    fixture.check(source);
    fixture.clear_evidence();
    assert!(
        fixture
            .check(source)
            .verdicts
            .iter()
            .filter(|v| v.function == "bounded")
            .all(|v| v.reused)
    );
    let changed = source.replace(
        "until small(n: r.n + 1)",
        "until r.n + 9223372036854775807 == 0",
    );
    let edited = fixture.check(&changed);
    assert!(
        edited.verdicts.iter().any(|v| v.function == "bounded"
            && !v.reused
            && v.kind == ObligationKind::Overflow
            && !matches!(v.outcome, Outcome::Proved { .. })),
        "{:?}",
        edited.verdicts
    );
}

#[test]
fn mixed_hits_and_misses_keep_source_order() {
    let fixture = Fixture::new("mixed");
    let source = format!(
        "fn first() -> Bool ensures result {{ true }}\nfn middle() -> Bool ensures result {{ true }}\n{WITNESS}"
    );
    fixture.check(&source);
    fixture.clear_evidence();
    let changed = source.replace(
        "middle() -> Bool ensures result { true }",
        "middle() -> Bool ensures result { false }",
    );
    let mixed = fixture.check(&changed);
    assert!(
        mixed
            .verdicts
            .iter()
            .any(|v| v.function == "middle" && !v.reused)
    );
    assert!(
        mixed
            .verdicts
            .iter()
            .filter(|v| v.function != "middle")
            .all(|v| v.reused)
    );
    assert_eq!(
        receipts(mixed),
        receipts(Fixture::new("mixed-cold").check(&changed))
    );
}

#[test]
fn swapped_and_tampered_manifests_are_misses() {
    for swap in [false, true] {
        let fixture = Fixture::new(if swap { "swapped" } else { "tampered" });
        let cold = fixture.check(WITNESS);
        let target = fixture.manifests().pop().unwrap();
        if swap {
            fixture.check(&WITNESS.replace("pick", "choose"));
            let other = fixture
                .manifests()
                .into_iter()
                .find(|path| *path != target)
                .unwrap();
            std::fs::copy(other, target).unwrap();
        } else {
            let raw = std::fs::read_to_string(&target).unwrap();
            let tampered = raw.replace("row_reachability", "coverage");
            assert_ne!(raw, tampered);
            std::fs::write(target, tampered).unwrap();
        }
        fixture.clear_evidence();
        let checked = fixture.check(WITNESS);
        assert!(
            checked
                .verdicts
                .iter()
                .filter(|v| v.kind == ObligationKind::RowReachability)
                .all(|v| !v.reused)
        );
        assert_eq!(receipts(checked), receipts(cold));
    }
}

#[test]
fn cli_bypasses_manifest_reads_and_writes_in_diagnostic_modes() {
    let fixture = Fixture::new("bypass");
    let source = fixture.0.join("case.accord");
    std::fs::write(&source, WITNESS).unwrap();
    let check = |cache: &std::path::Path, flag: Option<&str>, env: Option<(&str, &str)>| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_accord"));
        command
            .arg("check")
            .arg(&source)
            .arg("--json")
            .env("ACCORD_LEDGER_DIR", cache);
        if let Some(flag) = flag {
            command.arg(flag);
        }
        if let Some((key, value)) = env {
            command.env(key, value);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        report["definitions"][0]["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|verdict| verdict["reused"] == true)
    };
    assert!(!check(&fixture.0, None, None));
    fixture.clear_evidence();
    assert!(check(&fixture.0, None, None));
    for (index, (flag, env)) in [
        (Some("--cross-check"), None),
        (None, Some(("ACCORD_MANIFEST", "0"))),
    ]
    .into_iter()
    .enumerate()
    {
        if fixture.0.join("evidence").exists() {
            fixture.clear_evidence();
        }
        assert!(!check(&fixture.0, flag, env), "{flag:?} {env:?}");
        let cold = fixture.0.join(format!("cold-{index}"));
        assert!(!check(&cold, flag, env), "{flag:?} {env:?}");
        assert!(!cold.join("manifests").exists(), "{flag:?} {env:?}");
    }
}

#[test]
fn runtime_types_separate_manifest_keys_and_script_hashes() {
    let first = "runtime type Alpha\nfn id(x: i64) -> i64 ensures result == x { x }\n";
    let second = "runtime type Beta\nfn id(x: i64) -> i64 ensures result == x { x }\n";
    let shared = Fixture::new("runtime-types-shared");
    let fresh = Fixture::new("runtime-types-fresh");
    let _ = shared.check(first);
    let reused = shared.check(second);
    let clean = fresh.check(second);
    assert_eq!(reused.verdicts.len(), clean.verdicts.len());
    for (a, b) in reused.verdicts.iter().zip(&clean.verdicts) {
        assert_eq!(
            a.key, b.key,
            "manifest reused a script hash across runtime types"
        );
    }
    assert_eq!(shared.manifests().len(), 2);
}

fn declaration_edit(label: &str, ty: &str, expression: &str) {
    let fixture = Fixture::new(label);
    let source = format!(
        "spec fn same(x: Bool) -> Bool {{ x }}
fn helper(x: Bool) -> Bool ensures same(x: result) {{ x or not x }}
fn inner(x: {ty}) -> Bool ensures result {{ true }}
fn outer(x: {ty}) -> Bool ensures result {{ inner(x: x) }}"
    );
    fixture.check(&source);
    fixture.clear_evidence();
    let edited = source.replace("{ true }", &format!("{{ {expression} }}"));
    let warm = fixture.check(&edited);
    let cold = Fixture::new(&format!("{label}-cold")).check(&edited);
    let missed = warm
        .verdicts
        .iter()
        .any(|v| v.function == "outer" && !v.reused);
    assert_eq!(receipts(warm), receipts(cold));
    assert!(missed);
}

#[test]
fn callee_map_comparison_changes_declarations() {
    declaration_edit("map", "Map<i64, Bool>", "x == x");
}

#[test]
fn callee_format_rat_changes_declarations() {
    declaration_edit("format", "Rat", "let text = format_rat(x, 2) true");
}

#[test]
fn callee_spec_call_changes_declarations() {
    declaration_edit("spec-call", "Bool", "helper(x: true)");
}
