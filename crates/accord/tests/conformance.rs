//! Runs every case in `conformance/cases` and compares each obligation's
//! outcome with the `// expect:` line the case declares.

use std::fs;
use std::path::PathBuf;

use accord::{Openness, Outcome, Refutation, Run, Solvers, verify};

mod parallel;

fn cases() -> Vec<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/cases");
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
        .expect("conformance/cases exists")
        .map(|entry| entry.expect("readable entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "accord"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no conformance cases found");
    paths
}

fn expected(source: &str) -> Vec<String> {
    let line = source.lines().next().unwrap_or_default();
    let list = line
        .strip_prefix("// expect:")
        .expect("a case starts with an `// expect:` line");
    list.split(',')
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

/// Each obligation's outcome, then each example's run, in source order.
fn outcomes(report: &accord::Report) -> Vec<String> {
    report
        .verdicts
        .iter()
        .map(|r| kind(&r.outcome).to_string())
        .chain(report.examples.iter().map(|e| {
            match e.run {
                Run::Passed => "passed",
                Run::Failed { .. } => "failed",
            }
            .to_string()
        }))
        .collect()
}

/// The optional `// open:` line on line 2: each contract's openness, in source
/// order, for the functions with an `ensures`.
fn expected_openness(source: &str) -> Option<Vec<String>> {
    let line = source.lines().nth(1)?;
    let list = line.strip_prefix("// open:")?;
    Some(
        list.split(',')
            .map(|item| item.trim().to_string())
            .collect(),
    )
}

fn openness_kind(openness: &Openness) -> &'static str {
    match openness {
        Openness::Determined => "determined",
        Openness::Open { .. } => "open",
        Openness::Undecided { .. } => "undecided",
        Openness::Blocked => "blocked",
    }
}

fn kind(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Proved { .. } => "proved",
        Outcome::Refuted { .. } => "refuted",
        Outcome::Undecided { .. } => "undecided",
        Outcome::Unsupported { .. } => "unsupported",
        Outcome::WeakCallee { .. } => "weak_callee",
        Outcome::NotInductive { .. } => "not_inductive",
        Outcome::Blocked => "blocked",
    }
}

#[test]
fn a_runtime_map_key_is_rejected_at_the_signature() {
    let source = include_str!("../../../conformance/cases/map-key-runtime.accord");
    let solvers = Solvers::from_env().expect("Z3 and cvc5 are available");
    let diagnostic = verify(source, &solvers).expect_err("runtime handle as a key");
    assert_eq!(diagnostic.line, 5);
    assert_eq!(
        diagnostic.message,
        "`Map<Chunks, Bool>` can't hold a runtime type's value"
    );
}

#[test]
fn an_escaping_handle_is_rejected_with_what_to_do_instead() {
    let solvers = Solvers::from_env().expect("Z3 and cvc5 are available");
    for (source, line, message) in [
        (
            include_str!("../../../conformance/cases/handle-return-chunks.accord"),
            8,
            "`input` gives `Chunks`, an open input",
        ),
        (
            include_str!("../../../conformance/cases/handle-return-opened.accord"),
            11,
            "`opened` gives `Opened`, which holds `Chunks`, an open input",
        ),
        (
            include_str!("../../../conformance/cases/handle-return-items.accord"),
            9,
            "`lines` gives `Items`, an open input",
        ),
    ] {
        let diagnostic = verify(source, &solvers).expect_err("an escaping handle");
        assert_eq!(diagnostic.line, line);
        assert_eq!(
            diagnostic.message,
            format!(
                "{message}: an input stays in the function that opened it, which closes it when it returns, so pass it down to the functions that read it instead of giving it back"
            )
        );
    }
}

#[test]
fn fold_cycles_are_rejected_by_the_recursion_check() {
    let solvers = Solvers::from_env().expect("solvers");
    for (source, reason) in [
        (
            include_str!("../../../conformance/cases/fold-step-recursive.accord"),
            "`counted` calls itself as a `fold` step",
        ),
        (
            include_str!("../../../conformance/cases/fold-step-recursive-measured.accord"),
            "`counted` calls itself as a `fold` step",
        ),
        (
            include_str!("../../../conformance/cases/fold-step-mutual.accord"),
            "`read` calls itself through another function",
        ),
        (
            include_str!("../../../conformance/cases/fold-until-recursive.accord"),
            "`read` calls itself through another function",
        ),
        (
            include_str!("../../../conformance/cases/fold-from-recursive.accord"),
            "`read` calls itself: give it a `decreases` measure",
        ),
    ] {
        let diagnostic = verify(source, &solvers).expect_err(reason);
        assert!(diagnostic.message.starts_with(reason), "{diagnostic:?}");
    }
}

#[test]
fn every_case_gives_its_declared_outcomes() {
    // Cross-checking, every run from an init is also judged against what
    // the solvers proved, so a disagreement between them fails a case here.
    let solvers = Solvers::from_env()
        .expect("Z3 and cvc5 are available (see conformance/README.md)")
        .with_cross_check();
    let failures: Vec<String> = parallel::in_parallel(&cases(), |path| {
        let mut failures = Vec::new();
        let source = fs::read_to_string(path).expect("readable case");
        let want = expected(&source);
        let report = verify(&source, &solvers);
        let got: Vec<String> = match &report {
            Ok(report) => outcomes(report),
            Err(_) => vec!["error".to_string()],
        };
        if got != want {
            failures.push(format!(
                "{}: expected {want:?}, got {got:?}",
                path.display()
            ));
        }
        if let (Some(want), Ok(report)) = (expected_openness(&source), &report) {
            let got: Vec<String> = report
                .openness
                .iter()
                .map(|d| openness_kind(&d.openness).to_string())
                .collect();
            if got != want {
                failures.push(format!(
                    "{}: expected openness {want:?}, got {got:?}",
                    path.display()
                ));
            }
        }
        // Every refutation names a value for each parameter.
        for result in report.iter().flat_map(|report| &report.verdicts) {
            if let Outcome::Refuted {
                evidence: Refutation::Counterexample(counterexample),
            } = &result.outcome
                && counterexample.is_empty()
            {
                failures.push(format!(
                    "{}: refutation of `{}` has no counterexample",
                    path.display(),
                    result.clause
                ));
            }
        }
        failures
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(
        failures.is_empty(),
        "conformance failures:\n{}",
        failures.join("\n")
    );
}

/// Each folder in `conformance/programs` is one program: every file in it is
/// checked with the others' declarations and the packages its `accord.toml`
/// imports in view, against its own lines; a program that is rejected gives
/// each of its files `error`.
#[test]
fn every_program_gives_its_declared_outcomes() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/programs");
    let mut folders: Vec<PathBuf> = fs::read_dir(&root)
        .expect("conformance/programs exists")
        .map(|entry| entry.expect("readable entry").path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    assert!(!folders.is_empty(), "no conformance programs found");
    let mut checks = Vec::new();
    for folder in folders {
        let mut files: Vec<(String, String)> = fs::read_dir(&folder)
            .expect("readable folder")
            .map(|entry| entry.expect("readable entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "accord"))
            .map(|path| {
                let name = path
                    .file_name()
                    .expect("a name")
                    .to_string_lossy()
                    .into_owned();
                (name, fs::read_to_string(&path).expect("readable file"))
            })
            .collect();
        files.sort();
        let program = accord::load(&folder);
        for (name, source) in files {
            checks.push((folder.clone(), program.clone(), name, source));
        }
    }
    let failures: Vec<String> =
        parallel::in_parallel(&checks, |(folder, program, name, source)| {
            let mut failures = Vec::new();
            let want = expected(source);
            let report = program
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|program| accord::verify_program(program, Some(name), &solvers));
            let got: Vec<String> = match &report {
                Ok(report) => outcomes(report),
                Err(_) => vec!["error".to_string()],
            };
            if got != want {
                failures.push(format!(
                    "{}/{name}: expected {want:?}, got {got:?}",
                    folder.display()
                ));
            }
            if let (Some(want), Ok(report)) = (expected_openness(source), &report) {
                let got: Vec<String> = report
                    .openness
                    .iter()
                    .map(|d| openness_kind(&d.openness).to_string())
                    .collect();
                if got != want {
                    failures.push(format!(
                        "{}/{name}: expected openness {want:?}, got {got:?}",
                        folder.display()
                    ));
                }
            }
            failures
        })
        .into_iter()
        .flatten()
        .collect();
    assert!(
        failures.is_empty(),
        "conformance failures:\n{}",
        failures.join("\n")
    );
}

/// Each folder in `conformance/packages` holds packages. Each package is
/// checked as a program's root, with every package it imports, and each of
/// its files against its own lines; a program that is rejected gives each of
/// its files `error`.
#[test]
fn every_package_gives_its_declared_outcomes() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/packages");
    let mut packages: Vec<PathBuf> = fs::read_dir(&root)
        .expect("conformance/packages exists")
        .flat_map(|case| fs::read_dir(case.expect("readable entry").path()).expect("a case"))
        .map(|entry| entry.expect("readable entry").path())
        .filter(|path| path.is_dir())
        .collect();
    packages.sort();
    assert!(!packages.is_empty(), "no conformance packages found");
    let failures: Vec<String> = parallel::in_parallel(&packages, |package| {
        let mut failures = Vec::new();
        let program = accord::load(package);
        let mut files: Vec<PathBuf> = fs::read_dir(package)
            .expect("readable package")
            .map(|entry| entry.expect("readable entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "accord"))
            .collect();
        files.sort();
        for path in files {
            let name = path.file_name().expect("a name").to_string_lossy();
            let want = expected(&fs::read_to_string(&path).expect("readable file"));
            let report = program
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|program| accord::verify_program(program, Some(&name), &solvers));
            let got: Vec<String> = match &report {
                Ok(report) => outcomes(report),
                Err(_) => vec!["error".to_string()],
            };
            if got != want {
                failures.push(format!(
                    "{}: expected {want:?}, got {got:?}",
                    path.display()
                ));
            }
        }
        failures
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(
        failures.is_empty(),
        "conformance failures:\n{}",
        failures.join("\n")
    );
}

#[test]
fn traversing_one_stream_twice_can_return_different_counts() {
    // The run suite checks all three executors print 6 0 and exit with 3.
    // Plant the false claim only here: an unproved obligation blocks execution.
    let source = include_str!("../../../conformance/run/stream-twice/main.accord").replace(
        "-> i32 / { files_read, stdout }",
        "-> i32 / { files_read, stdout } ensures result != 3",
    );
    let alias = source.replace(
        "let b = total(chunks: c)",
        "let copy = c\n            let b = total(chunks: copy)",
    );
    let bound = source.replace("let b = total(chunks: c)", "let b = a");
    let dir = std::env::temp_dir().join(format!("accord-stream-proof-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let solvers = Solvers::from_env()
        .unwrap()
        .with_cross_check()
        .with_ledger(&dir);
    // Seed the ledger with the valid proof for one read used twice.
    for warm in [false, true] {
        for program in [&bound, &source, &alias] {
            let report = verify(program, &solvers).unwrap();
            let main = report
                .verdicts
                .iter()
                .find(|v| v.function == "main")
                .unwrap();
            if program == &bound {
                assert!(matches!(main.outcome, Outcome::Proved { .. }), "{main:?}");
                assert_eq!(main.reused, warm);
            } else {
                assert!(
                    matches!(main.outcome, Outcome::Undecided { .. }),
                    "{main:?}"
                );
                assert!(!main.reused);
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_form_repeats_the_runtime_calls_of_its_condition_and_value() {
    // None of these wrappers declares an effect, so `check` accepts the calls.
    let head = "runtime type Chunks
runtime fn stdin_chunks() -> Chunks / { stdin }
runtime fn coin() -> Bool
runtime fn coins() -> List<Bool>
fn toss() -> Bool { coin() }
fn tosses() -> List<Bool> { coins() }
record Tally { xs: List<i64> }
fn step(r: Tally, chunk: Bytes) -> Tally { r }
fn alike(xs: List<Bool>) -> Bool
    requires (all x in xs: x) or (all x in xs: not x)
{ true }
";
    let solvers = Solvers::from_env().unwrap();
    let outcomes_of_f = |body: &str| {
        let report = verify(&format!("{head}{body}"), &solvers).unwrap();
        let of_f = report
            .verdicts
            .into_iter()
            .filter(|v| v.function == "f" || v.clause.contains("alike("));
        let outcomes: Vec<_> = of_f.map(|v| v.outcome).collect();
        assert!(!outcomes.is_empty(), "{body}");
        outcomes
    };
    for repeated in [
        "fn f(xs: List<i64>) -> Bool { alike(xs: for x in xs: toss()) }",
        "fn f(xs: List<i64>) -> Bool { alike(xs: for k in indices(xs): not toss()) }",
        "fn f(xs: List<i64>) -> List<i64> requires length(xs) == 2 ensures length(result) != 1
{ for x in xs where toss(): x }",
        "fn f(xs: List<i64>) -> i64 requires xs == [1, 1] ensures result != 1
{ sum x in xs where toss(): x }",
        "fn f(xs: List<i64>) -> Map<Bool, List<i64>> ensures not (true in result and false in result)
{ group x in xs by toss() }",
        "fn f(xs: List<i64>) -> List<i64> requires length(xs) == 2 ensures length(result) != 1
{ sort x in xs where toss() by x }",
        "fn f(first: Tally) -> Fed<Tally> / { stdin }
{
    fold chunk in stdin_chunks() from r = first: step(r: r, chunk: chunk) until alike(xs: for x in r.xs: toss())
}",
        "machine Counter {
    state { flag: Bool, }
    init start() { next { flag: true } }
    event step_once() { next { } }
    fn f(xs: List<i64>) -> Bool { alike(xs: for x in xs: toss()) }
    invariant ok: flag
}",
    ] {
        for outcome in outcomes_of_f(repeated) {
            assert!(
                matches!(outcome, Outcome::Unsupported { .. }),
                "{outcome:?}: {repeated}"
            );
        }
    }
    // The range and a `let` before the form are evaluated once.
    for once in [
        "fn f(xs: List<i64>) -> Bool { let b = toss() alike(xs: for x in xs: b) }",
        "fn f() -> List<Bool> ensures length(result) >= 0 { for x in tosses(): x }",
    ] {
        for outcome in outcomes_of_f(once) {
            assert!(
                matches!(outcome, Outcome::Proved { .. }),
                "{outcome:?}: {once}"
            );
        }
    }
}

#[test]
fn generic_lookup_has_one_proof_and_concrete_witnesses() {
    let solvers = Solvers::from_env().unwrap();
    for (source, faults) in [
        (
            include_str!("../../../conformance/cases/generic-find.accord"),
            0,
        ),
        (
            include_str!("../../../conformance/cases/generic-find-fault.accord"),
            4,
        ),
    ] {
        let report = verify(source, &solvers).unwrap();
        assert_eq!(outcomes(&report), expected(source));
        let json: serde_json::Value =
            serde_json::from_str(&accord::receipt::json(&report, "find.accord")).unwrap();
        assert_eq!(json["receipt"], 19);
        let defs = json["definitions"].as_array().unwrap();
        assert_eq!(defs[0]["scope"]["kind"], "parametric");
        assert_eq!(defs[0]["scope"]["parameters"][0]["bound"], "Ord");
        let mut count = 0;
        for d in defs {
            for o in d["obligations"].as_array().unwrap() {
                if o["outcome"] == "refuted" {
                    count += 1;
                    assert_eq!(o["stand_in"]["K"], "i64");
                    assert_eq!(o["stand_in"]["V"], "Bool");
                    assert!(
                        o["counterexample"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .all(|i| i["valid"] == true)
                    );
                }
            }
        }
        assert_eq!(count, faults);
    }
}

#[test]
fn generic_diagnostics_explain_the_repair() {
    let solvers = Solvers::from_env().unwrap();
    for (case, message) in [
        ("ord", "Declare K: Ord in find's type parameters"),
        ("eq", "Declare V: Eq in find's type parameters"),
        ("unknown", "unknown bound"),
        ("duplicate", "twice"),
        ("arity", "type argument"),
        ("growth", "recursive"),
    ] {
        let source = fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../conformance/cases/generic-error-{case}.accord"
        )))
        .unwrap();
        let d = verify(&source, &solvers).unwrap_err();
        assert!(d.message.contains(message), "{case}: {d:?}");
    }
}

#[test]
fn nested_generic_witnesses_are_readable_and_concrete() {
    let solvers = Solvers::from_env().unwrap();
    let report = verify(
        "enum Maybe<T> { Absent, Present(value: T) }
        fn wrong<T: Eq>(m: Maybe<T>) -> Bool ensures result { m == Absent }",
        &solvers,
    )
    .unwrap();
    let receipt: serde_json::Value =
        serde_json::from_str(&accord::receipt::json(&report, "test")).unwrap();
    let input = &receipt["definitions"][0]["obligations"][0]["counterexample"][0];
    assert_eq!(input["valid"], true, "{input}");
    assert_eq!(input["type"]["name"], "Maybe<i64>");
    assert_eq!(input["value"]["variant"], "Present");
}

#[test]
fn generic_bounds_propagate_through_calls_and_data() {
    let solvers = Solvers::from_env().unwrap();
    for source in [
        "fn less<T: Ord>(a: T, b: T) -> Bool { a < b } fn bad<K: Eq>(x: K) -> Bool { less(a: x, b: x) }",
        "record Key<T: Ord> { value: T } fn bad<K>(x: Key<K>) -> Bool { true }",
        "record Key<A> { value: A } fn bad<K>(x: Key<K>) -> Bool { x < x }",
    ] {
        let d = verify(source, &solvers).unwrap_err();
        assert!(
            d.message
                .contains("Declare K: Ord in bad's type parameters"),
            "{d:?}"
        );
    }
    for source in [
        "record Key<T: Ord> { value: T } fn bad(x: Key<List<Bool>>) -> Bool { true }",
        "record Growing<T> { next: Growing<List<T>> }",
        "fn f<T>(a: T) -> Bool { g([a]) } fn g<T>(b: T) -> Bool { f([b]) }",
    ] {
        assert!(verify(source, &solvers).is_err(), "{source}");
    }
    let source = include_str!("../../../conformance/cases/generic-find.accord");
    let unconstrained = source
        .lines()
        .filter(|l| !l.contains("ensures"))
        .collect::<Vec<_>>()
        .join("\n")
        .replace("V: Eq", "V");
    assert_eq!(
        outcomes(&verify(&unconstrained, &solvers).unwrap()),
        ["proved", "passed", "passed", "passed", "passed"]
    );
}
