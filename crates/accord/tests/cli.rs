//! Black-box checks of the `accord` command.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A temporary folder, removed when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(test: &str) -> Folder {
        let root = std::env::temp_dir().join(format!("accord-cli-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a temporary folder");
        Folder(root)
    }

    /// Writes a file, and the folders it is in.
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("created");
        std::fs::write(&path, text).expect("written");
        path
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).expect("a file")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `accord` in `folder`, and gives its exit code, standard output and
/// standard error.
fn accord_in(folder: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_accord"))
        .args(args)
        .current_dir(folder)
        .output()
        .expect("the accord binary runs");
    (
        output.status.code(),
        String::from_utf8(output.stdout).expect("UTF-8"),
        String::from_utf8(output.stderr).expect("UTF-8"),
    )
}

fn accord(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_accord"))
        .args(args)
        .output()
        .expect("the accord binary runs")
}

#[test]
fn text_check_profiles_each_phase_on_stderr() {
    let folder = Folder::new("profile");
    let source = folder.write(
        "main.accord",
        "fn same(x: i32) -> i32 ensures result == x { x }",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_accord"))
        .arg("check")
        .arg(source)
        .env("ACCORD_PROFILE", "1")
        .env("ACCORD_LEDGER_DIR", &folder.0)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    let phases: Vec<_> = stderr
        .lines()
        .filter(|line| !line.starts_with("accord profile: "))
        .map(|line| {
            let (phase, duration) = line
                .strip_prefix("accord profile ")
                .unwrap()
                .split_once('=')
                .unwrap();
            assert!(duration.strip_suffix("ms").unwrap().parse::<f64>().is_ok());
            phase
        })
        .collect();
    assert_eq!(
        phases,
        [
            "ledger_open",
            "frontend",
            "normalize",
            "obligations",
            "decisions",
            "examples",
            "openness",
            "mutation",
            "verify",
            "empty_domains",
            "idle_ensures",
            "warnings",
        ]
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("accord profile"));
}

#[test]
fn unavailable_slot_directory_is_a_setup_error() {
    let folder = Folder::new("blocked-slots");
    folder.write("accord/slots", "not a directory");
    folder.write(".cache/accord/slots", "not a directory");
    assert_slot_setup_error(&folder);
}

#[test]
fn unavailable_slot_file_is_a_setup_error() {
    let folder = Folder::new("blocked-slot-file");
    folder.write("accord/slots/slot-00.lock/child", "");
    folder.write(".cache/accord/slots/slot-00.lock/child", "");
    assert_slot_setup_error(&folder);
}

fn assert_slot_setup_error(folder: &Folder) {
    let source = folder.write(
        "main.accord",
        "fn same(x: i32) -> i32 ensures result == x { x }",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_accord"))
        .env("LOCALAPPDATA", &folder.0)
        .env("HOME", &folder.0)
        .arg("check")
        .arg(source)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(4));
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("solver slots")
    );
}

#[test]
fn concurrent_check_settings_and_worktree_reuse() {
    let folder = Folder::new("shared-check");
    let source = "fn same(x: i32) -> i32 ensures result == x { x }";
    let a = folder.write("a/main.accord", source);
    let b = folder.write("b/main.accord", source);
    let run = |path: &Path, cache: &str, jobs: &str, flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_accord"))
            .env("ACCORD_LEDGER_DIR", folder.0.join(cache))
            .env("ACCORD_JOBS", jobs)
            .arg("check")
            .arg(path)
            .arg("--json")
            .args(flags)
            .output()
            .unwrap()
    };
    for flags in [
        &["--jobs", "0"][..],
        &["--jobs", "-1"],
        &["--jobs"],
        &["--jobs", "1", "--jobs", "2"],
    ] {
        assert_eq!(run(&a, "shared", "1", flags).status.code(), Some(2));
    }
    assert_eq!(run(&a, "shared", "bad", &[]).status.code(), Some(2));
    for (path, cache, expected) in [
        (&a, "shared", false),
        (&b, "shared", true),
        (&b, "isolated", false),
    ] {
        let out = run(path, cache, "bad", &["--jobs", "1"]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let receipt: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            receipt["definitions"][0]["obligations"][0]["reused"],
            expected
        );
        assert!(!path.parent().unwrap().join(".accord").exists());
    }
}

#[test]
fn version_prints_the_package_version() {
    let output = accord(&["--version"]);
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        format!("accord {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn unknown_arguments_are_a_usage_error() {
    let output = accord(&["--nope"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("usage"));
}

#[test]
fn no_arguments_is_a_usage_error() {
    assert_eq!(accord(&[]).status.code(), Some(2));
}

fn case(name: &str) -> String {
    format!(
        "{}/../../conformance/cases/{name}.accord",
        env!("CARGO_MANIFEST_DIR")
    )
}

#[test]
fn check_exits_0_when_every_obligation_is_proved() {
    let output = accord(&["check", &case("choice")]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("1 of 1 definitions verified"), "{stdout}");
    assert!(stdout.contains("2 of 2 obligations proved"), "{stdout}");
    assert!(!stdout.contains("review_hash"), "{stdout}");
    assert!(!stdout.lines().any(|l| l.starts_with("proved")), "{stdout}");
    assert!(
        stdout.contains("standing     the file: verified"),
        "{stdout}"
    );
}

#[test]
fn check_leads_with_failures_and_keeps_the_full_review_in_verbose_mode() {
    let folder = Folder::new("failure-first");
    folder.write(
        "mixed.accord",
        "fn good(x: Bool) -> Bool ensures result == x { x }
fn unchecked(x: Bool) -> Bool { x }
fn loose(x: Bool) -> Bool ensures result implies x { x }
fn wrong(x: Bool) -> Bool
    ensures result == x
{
    false
}
",
    );
    let (code, brief, stderr) = accord_in(&folder.0, &["check", "."]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(brief.starts_with("function     fn wrong(x: Bool) -> Bool (mixed.accord)"));
    let problem = brief
        .find("refuted      wrong (line 5): ensures result == x")
        .unwrap();
    let witness = brief.find("fails with x = true").unwrap();
    assert_eq!(
        brief.lines().nth(1),
        Some("refuted      wrong (line 5): ensures result == x"),
        "{brief}"
    );
    let open = brief
        .find("standing     loose (mixed.accord): incomplete")
        .unwrap();
    let missing = brief
        .find("standing     unchecked (mixed.accord): unverified")
        .unwrap();
    let diagnostic = brief
        .find("diagnostic   ACC0002 wrong: inspect_counterexample (/definitions/3/obligations/0) (mixed.accord:5)")
        .unwrap();
    let summary = brief.find("1 of 4 definitions verified").unwrap();
    assert!(
        problem < witness && witness < open && open < missing,
        "{brief}"
    );
    assert!(missing < summary && diagnostic < summary, "{brief}");
    assert!(
        diagnostic < brief.find("diagnostic   ACC0006 loose").unwrap(),
        "{brief}"
    );
    assert!(brief.contains("standing     the folder: failed"), "{brief}");
    assert!(!brief.contains("fn good("), "{brief}");

    let (code, full, stderr) = accord_in(&folder.0, &["check", ".", "--verbose", "--cross-check"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(full.starts_with("function     fn good(x: Bool) -> Bool (mixed.accord)"));
    assert_eq!(full.matches("review_hash  ").count(), 4, "{full}");
    assert!(full.contains("proved       good (line 1): ensures result == x"));
    assert!(full.contains("fails with x = true"));
    assert!(full.contains("standing     the folder: failed"));
}

#[test]
fn check_takes_each_flag_once_in_any_order() {
    let output = accord(&["check", &case("choice"), "--cross-check", "--json"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("the receipt is JSON");
    assert_eq!(receipt["standing"], "verified");
    let twice = accord(&["check", &case("choice"), "--cross-check", "--cross-check"]);
    assert_eq!(twice.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&twice.stderr).contains("--cross-check"));
    for (first, second) in [
        ("--verbose", "--verbose"),
        ("--json", "--verbose"),
        ("--verbose", "--json"),
    ] {
        let output = accord(&["check", &case("choice"), first, second]);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("--verbose"));
    }
}

#[test]
fn check_json_writes_the_versioned_receipt() {
    let output = accord(&["check", &case("example-fault"), "--json"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("the receipt is JSON");
    assert_eq!(receipt["receipt"], 19);
    assert_eq!(receipt["standing"], "failed");
    let larger = &receipt["definitions"][0];
    assert_eq!(larger["name"], "larger");
    assert_eq!(larger["standing"], "failed");
    assert_eq!(larger["hash"].as_str().map(str::len), Some(64));
    let obligations = larger["obligations"].as_array().expect("obligations");
    assert_eq!(obligations.len(), 2);
    assert!(obligations.iter().all(|o| o["outcome"] == "proved"));
    assert_eq!(larger["examples"][0]["run"], "failed");
    assert_eq!(larger["examples"][0]["reason"], "it gives 5, not 2");
    assert_eq!(larger["examples"][1]["run"], "passed");
    // Both `ensures` together pin the result, so no mutant survives.
    assert!(larger["strength"]["tried"].as_u64() > Some(0), "{larger}");
    assert_eq!(
        larger["strength"]["survivors"].as_array().map(Vec::len),
        Some(0)
    );
}

#[test]
fn check_reports_intent_as_unchecked_and_does_not_count_it_as_evidence() {
    let output = accord(&["check", &case("intent"), "--json"]);
    assert_eq!(output.status.code(), Some(3));
    let receipt: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("the receipt is JSON");
    let definitions = receipt["definitions"].as_array().expect("definitions");
    assert_eq!(definitions[0]["intent"], "Returns false.");
    assert_eq!(definitions[0]["standing"], "verified");
    assert_eq!(
        definitions[1]["intent"],
        "This statement has not been checked."
    );
    assert_eq!(definitions[1]["standing"], "unverified");
    assert!(definitions[1]["obligations"].as_array().unwrap().is_empty());
    assert!(definitions[2].get("intent").is_some_and(|v| v.is_null()));

    let text = accord(&["check", &case("intent"), "--verbose"]);
    assert_eq!(text.status.code(), Some(3));
    let text = String::from_utf8(text.stdout).expect("text receipt");
    assert!(
        text.contains("intent       verified_flag (unchecked): Returns false."),
        "{text}"
    );
    assert!(
        text.contains("intent       intent_only (unchecked): This statement has not been checked."),
        "{text}"
    );
    assert!(
        text.contains("intent       without_intent: not declared"),
        "{text}"
    );
}

/// Every command that needs the solvers rejects the program the same way
/// when they can't be found, as a receipt for `check --json`.
#[test]
fn missing_solvers_reject_the_program_with_exit_code_4() {
    let dir = std::env::temp_dir().join(format!("accord-no-solvers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    let file = dir.join("main.accord");
    std::fs::write(&file, "fn main(args: List<Text>) -> i32\n{\n    0\n}\n").expect("written");
    let file = file.to_string_lossy().into_owned();
    let out = dir.join("out").to_string_lossy().into_owned();
    let missing = dir.join("no-such-z3").to_string_lossy().into_owned();
    let commands: [&[&str]; 5] = [
        &["check", &file],
        &["check", &file, "--json"],
        &["build", &file, "--out", &out],
        &["build", &file, "--target", "native", "--out", &out],
        &["run", &file],
    ];
    let outputs: Vec<_> = commands
        .iter()
        .map(|args| {
            Command::new(env!("CARGO_BIN_EXE_accord"))
                .args(*args)
                .env("ACCORD_Z3", &missing)
                .output()
                .expect("the accord binary runs")
        })
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    for (args, output) in commands.iter().zip(&outputs) {
        assert_eq!(output.status.code(), Some(4), "{args:?}");
        let said = if args.contains(&"--json") {
            &output.stdout
        } else {
            &output.stderr
        };
        let said = String::from_utf8_lossy(said);
        assert!(said.contains("ACCORD_Z3 names no file"), "{args:?}: {said}");
        assert!(said.contains("ACC0009"), "{args:?}: {said}");
    }
}

#[test]
fn check_exits_3_when_nothing_is_checked() {
    let dir = std::env::temp_dir().join(format!("accord-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    let file = dir.join("nothing.accord");
    std::fs::write(&file, "fn same(a: Bool) -> Bool\n{\n    a\n}\n").expect("written");
    let output = accord(&["check", &file.to_string_lossy()]);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(output.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&output.stdout).contains("unverified"));
}

#[test]
fn check_distinguishes_examples_and_safety_from_postconditions() {
    let path = case("receipt-standing");
    let brief = accord(&["check", &path]);
    assert_eq!(brief.status.code(), Some(0));
    let short = String::from_utf8_lossy(&brief.stdout);
    for name in ["safe", "sampled"] {
        assert!(
            short.contains(&format!("standing     {name}: no_postcondition")),
            "{short}"
        );
    }
    assert!(short.contains("2 of 4 definitions verified"), "{short}");
    assert!(short.contains("the file: no_postcondition"), "{short}");
    let text = accord(&["check", &path, "--verbose"]);
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert_eq!(text.status.code(), Some(0), "{text:?}");
    let output = accord(&["check", &path, "--json"]);
    assert_eq!(output.status.code(), Some(0));
    let receipt: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let definitions = receipt["definitions"].as_array().unwrap();
    assert_eq!(definitions.len(), 4);
    for (d, (name, standing)) in definitions.iter().zip([
        ("safe", "no_postcondition"),
        ("sampled", "no_postcondition"),
        ("specified", "verified"),
        ("caller", "verified"),
    ]) {
        assert_eq!(d["name"], name);
        assert_eq!(d["standing"], standing);
        assert_eq!(d["unverified_callees"], serde_json::json!([]));
        assert!(
            stdout.contains(&format!("standing     {name}: {standing}")),
            "{stdout}"
        );
    }
    assert_eq!(receipt["standing"], "no_postcondition");
    assert!(stdout.contains("standing     the file: no_postcondition"));
}

#[test]
fn a_helper_without_ensures_still_builds_and_runs() {
    let folder = Folder::new("helper");
    folder.write("main.accord", "fn zero() -> i32 { 0 }\nexample zero() == 0\nfn main(args: List<Text>) -> i32 { zero() }\n");
    for args in [
        &["build", "main.accord", "--out", "built"][..],
        &["run", "main.accord"],
    ] {
        let (code, stdout, stderr) = accord_in(&folder.0, args);
        assert_eq!(code, Some(0), "{args:?}: {stdout}{stderr}");
    }
}

#[test]
fn check_reports_only_proved_vacuity_with_source_evidence() {
    let output = accord(&["check", &case("receipt-vacuity"), "--json"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let j: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let warnings: Vec<_> = j["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| matches!(d["code"].as_str(), Some("ACC0019" | "ACC0020")))
        .collect();
    assert_eq!(warnings.len(), 2, "{}", j["diagnostics"]);
    for (warning, code, name, line, pointer) in [
        (
            warnings[0],
            "ACC0019",
            "impossible",
            3,
            "/definitions/0/specification",
        ),
        (
            warnings[1],
            "ACC0020",
            "reachable",
            14,
            "/definitions/1/specification/2",
        ),
    ] {
        assert_eq!(warning["code"], code);
        assert_eq!(warning["function"], name);
        assert_eq!(warning["line"], line);
        assert_eq!(warning["severity"], "warning");
        assert_eq!(warning["action"], "review_specification");
        assert_eq!(warning["evidence"], pointer);
        assert!(j.pointer(pointer).is_some());
    }
    assert_eq!(j["standing"], "verified");
}

/// A proof under `requires` no input meets covers no call.
#[test]
fn check_warns_when_no_input_meets_the_requires_and_changes_nothing_else() {
    let dir = std::env::temp_dir().join(format!("accord-empty-domain-{}", std::process::id()));
    std::fs::create_dir(&dir).expect("a new temporary folder");
    let vacuous = dir.join("vacuous.accord");
    let source = "fn identity(x: i32) -> i32
    requires x > 0
    requires x < 0
    ensures result != x
{
    x
}
";
    std::fs::write(&vacuous, source).expect("written");
    let admitted = dir.join("admitted.accord");
    let control = source
        .replace("    requires x < 0\n", "")
        .replace("result != x", "result == x");
    std::fs::write(&admitted, control).expect("written");
    let check = |file: &std::path::Path, json: bool| {
        let path = file.to_string_lossy();
        let mut args = vec!["check", path.as_ref()];
        if json {
            args.push("--json");
        }
        let output = accord(&args);
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        (output.status.code(), stdout)
    };
    let (text, json) = (check(&vacuous, false), check(&vacuous, true));
    let control = check(&admitted, false);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(text.0, Some(0), "the proof's standing doesn't change");
    assert!(
        text.1.starts_with(
            "warning      identity: no input satisfies all its `requires` clauses\n             \
             The proof covers no calls. Check the requirements.\n"
        ),
        "{}",
        text.1
    );
    assert!(
        text.1.contains("standing     the file: verified"),
        "{}",
        text.1
    );
    assert_eq!(json.0, Some(0));
    let receipt: serde_json::Value = serde_json::from_str(&json.1).unwrap();
    assert_eq!(receipt["diagnostics"][0]["code"], "ACC0019");
    assert_eq!(control.0, Some(0));
    assert!(!control.1.contains("warning"), "{}", control.1);
}

/// An `implies` whose left side no input meets says nothing, whether the
/// `requires`, the type or the left side itself rules the input out. The
/// proof stands and both views warn.
#[test]
fn check_warns_of_an_implies_no_input_reaches_and_changes_nothing_else() {
    for (name, line, clause) in [
        (
            "misread-premise-excluded",
            8,
            "ensures quantity == 0 implies result == 0",
        ),
        (
            "misread-premise-width",
            6,
            "ensures reading > 3000000000 implies result == 0",
        ),
        (
            "misread-premise-contradiction",
            8,
            "ensures state == Paid and state == Refunded implies result",
        ),
    ] {
        let output = accord(&["check", &case(name)]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(0), "{name}: {stdout}");
        assert_eq!(stdout.matches("warning      ").count(), 1, "{stdout}");
        assert!(
            stdout.contains(&format!(
                ": no input satisfies the left side of an `implies`\n             \
                 line {line}: {clause}\n             \
                 That part of the clause claims nothing. Check its condition.\n"
            )),
            "{stdout}"
        );
        let json = accord(&["check", &case(name), "--json"]);
        assert_eq!(json.status.code(), Some(0));
        let receipt: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
        let warning = receipt["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["code"] == "ACC0020")
            .unwrap();
        assert_eq!(warning["line"], line);
        assert_eq!(
            receipt
                .pointer(warning["evidence"].as_str().unwrap())
                .unwrap()["text"],
            clause
        );
    }
}

/// A left side some input meets, or one that reads `result`, isn't warned
/// of; nor is one that only a function no input reaches makes idle, which
/// has its own warning; nor is one that a solver leaves open.
#[test]
fn check_warns_of_no_implies_that_can_claim_something() {
    let dir = std::env::temp_dir().join(format!("accord-idle-ensures-{}", std::process::id()));
    std::fs::create_dir(&dir).expect("a new temporary folder");
    let file = dir.join("live.accord");
    let source = "fn sign(n: i64, on: Bool) -> i64
    requires n >= 0
    ensures n == 0 implies on implies result == 0
    ensures result < 0 implies n > 5
    ensures (n > 0 implies result == 1) and (not on implies result >= 0)
{
    if n == 0 { 0 } else { 1 }
}

fn never(n: i64) -> i64
    requires n > 0 and n < 0
    ensures n == 4 implies result == 9
{
    n
}
";
    std::fs::write(&file, source).expect("written");
    let output = accord(&["check", &file.to_string_lossy()]);
    let nested = source.replace("implies on implies", "implies n > 3 implies");
    std::fs::write(&file, nested).expect("written");
    let nested = accord(&["check", &file.to_string_lossy()]);
    let _ = std::fs::remove_dir_all(&dir);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.matches("warning      ").count(), 1, "{stdout}");
    assert!(
        stdout.contains("warning      never: no input satisfies all its `requires` clauses\n"),
        "{stdout}"
    );
    assert!(stdout.starts_with("function     fn sign("), "{stdout}");
    let stdout = String::from_utf8_lossy(&nested.stdout);
    assert!(
        stdout.contains("line 3: ensures n == 0 implies n > 3 implies result == 0\n"),
        "{stdout}"
    );
}

/// Each name a contract would misread is rejected with what it is taken for.
#[test]
fn check_says_what_a_rejected_name_would_be_taken_for() {
    for (name, message) in [
        ("parameter-twice", "`second` has the parameter `n` twice"),
        (
            "machine-parameter-twice",
            "`turn` has the parameter `to` twice",
        ),
        (
            "parameter-named-as-variant",
            "`Passed` is a variant of `Outcome`: a value needs another name",
        ),
        (
            "parameter-named-as-type",
            "`Outcome` is a type: a value needs another name",
        ),
        (
            "type-parameter-named-as-type",
            "the type `Light` is already defined",
        ),
        (
            "function-named-as-variant",
            "`Below` is a variant of `Bound`: a function needs another name",
        ),
        (
            "match-binder-named-as-function",
            "`cap` names a field here and isn't compared with `cap()`: give it another name, or `_`",
        ),
    ] {
        let output = accord(&["check", &case(name)]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(4), "{name}: {stderr}");
        assert!(stderr.contains(message), "{name}: {stderr}");
    }
}

/// Both solvers find no input meets `choose`'s `requires` only through a spec
/// function that contradicts itself, so the warning is withheld, as the
/// receipt's conclusions are.
#[test]
fn check_withholds_the_warning_when_the_requires_rest_on_an_undefined_spec_function() {
    let json = accord(&["check", &case("spec-fn-row-blocked-fault"), "--json"]);
    let receipt: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert!(
        !receipt["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| matches!(d["code"].as_str(), Some("ACC0019" | "ACC0020")))
    );
    let output = accord(&["check", &case("spec-fn-row-blocked-fault")]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "`bad` fails:\n{stdout}");
    assert!(!stdout.contains("warning"), "{stdout}");
    assert!(
        stdout.contains("standing     choose: incomplete"),
        "{stdout}"
    );
}

#[test]
fn check_exits_1_and_shows_the_counterexample_when_one_is_refuted() {
    let output = accord(&["check", &case("identity-fault")]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("refuted"), "{stdout}");
    assert!(stdout.contains("fails with a = "), "{stdout}");
}

#[test]
fn check_shows_a_witness_for_each_reached_row_and_says_when_no_input_reaches_one() {
    let output = accord(&["check", &case("decide-otherwise-fault")]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("reached with light = Light."), "{stdout}");
    assert!(stdout.contains("no input reaches it"), "{stdout}");
}

#[test]
fn check_exits_1_and_says_why_when_an_example_fails() {
    let output = accord(&["check", &case("example-fault")]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("failed"), "{stdout}");
    assert!(stdout.contains("it gives 5, not 2"), "{stdout}");
}

#[test]
fn joining_a_text_and_an_integer_names_both_types() {
    let output = accord(&["check", &case("text-concat-mixed")]);
    assert_eq!(output.status.code(), Some(4));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(":6: `word + n` mixes `Text` and `i32`"),
        "{stderr}"
    );
}

#[test]
fn check_exits_4_and_names_the_line_when_the_file_is_rejected() {
    let output = accord(&["check", &case("unknown-name")]);
    assert_eq!(output.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&output.stderr).contains(":3: unknown name `b`"));
}

#[test]
fn check_exits_4_when_the_file_is_missing() {
    assert_eq!(
        accord(&["check", "no-such-file.accord"]).status.code(),
        Some(4)
    );
}

fn write(dir: &std::path::Path, name: &str, text: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, text).expect("written");
    path.to_string_lossy().into_owned()
}

#[test]
fn a_clause_s_text_ends_with_its_expression_when_more_follows_on_its_line() {
    let dir = std::env::temp_dir().join(format!("accord-one-line-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    let file = write(
        &dir,
        "twice.accord",
        "pub fn twice(total: i32) -> i32\n    requires total <= 100 and total >= 0 ensures result >= total { total + total }\n",
    );
    let checked = accord(&["check", &file, "--verbose"]);
    let out = dir.join("out");
    let built = accord(&["build", &file, "--out", &out.to_string_lossy()]);
    let module = std::fs::read_to_string(out.join("twice.ts"));
    let lamp = write(
        &dir,
        "lamp.accord",
        "machine Lamp {
    state { on: Bool }
    init start() { next { on: true } }
    invariant always: on or not on }
",
    );
    let machine = accord(&["check", &lamp, "--verbose"]);
    let _ = std::fs::remove_dir_all(&dir);

    let machine = String::from_utf8_lossy(&machine.stdout);
    assert!(
        machine
            .lines()
            .any(|l| l == "specification line 4: invariant always: on or not on"),
        "{machine}"
    );

    let stdout = String::from_utf8_lossy(&checked.stdout);
    let specification: Vec<&str> = stdout
        .lines()
        .filter(|l| l.starts_with("specification"))
        .collect();
    assert_eq!(
        specification,
        [
            "specification line 2: requires total <= 100 and total >= 0",
            "specification line 2: ensures result >= total",
        ],
        "{stdout}"
    );
    assert_eq!(
        built.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let module = module.expect("the module is written");
    assert!(
        module.contains("throw new RangeError(\"twice: requires total <= 100 and total >= 0\");"),
        "{module}"
    );
}

#[test]
fn ledger_hits_distinguish_withheld_and_refuted_conclusions() {
    let dir = std::env::temp_dir().join(format!("accord-hits-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let file = write(
        &dir,
        "bad.accord",
        "spec fn bad(n: i64) -> i64 decreases n { bad(n: n) + 1 }
fn choose(n: i64) -> Bool
    requires if n == 0 { true } else { bad(n: n) == 0 }
decide {
    | n == 0 => true
    | otherwise => false
}
",
    );
    let cold = accord(&["check", &file]);
    let warm = accord(&["check", &file]);
    let json = accord(&["check", &file, "--json"]);
    std::fs::remove_dir_all(&dir).unwrap();
    for output in [&cold, &warm, &json] {
        assert_eq!(output.status.code(), Some(1), "{output:?}");
    }
    let text = String::from_utf8(warm.stdout).unwrap();
    assert!(
        text.contains("4 reused from the ledger (3 blocked, 1 refuted)"),
        "{text}"
    );
    assert_eq!(text.matches("[ledger result withheld]").count(), 3);
    let receipt: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    for (i, outcome) in ["refuted", "blocked"].iter().enumerate() {
        let obligations = receipt["definitions"][i]["obligations"].as_array().unwrap();
        assert_eq!(obligations.len(), [1, 3][i]);
        for o in obligations {
            assert_eq!(o["outcome"], *outcome);
            assert_eq!(o["reused"], true);
        }
    }
}

#[test]
fn diff_reports_the_changed_spec_and_its_callers_contract() {
    let dir = std::env::temp_dir().join(format!("accord-spec-diff-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let source = "spec fn double(x: i64) -> i64 { x + x }
fn twice(x: i64) -> i64 requires x >= 0 and x <= 1000 ensures result == double(x: x) { x + x }
";
    let old = write(&dir, "old.accord", source);
    let new = write(&dir, "new.accord", &source.replacen("x + x", "x * 3", 1));
    let text = accord(&["diff", &old, &new]);
    let json = accord(&["diff", &old, &new, "--json"]);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(text.status.code(), Some(1), "{text:?}");
    assert!(String::from_utf8_lossy(&text.stdout).contains("spec body changed: double"));
    assert_eq!(json.status.code(), Some(1));
    let doc: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(doc["functions"][0]["spec_body_changed"], true);
    assert_eq!(
        doc["functions"][0]["contract_callers"],
        serde_json::json!(["twice"])
    );
    assert_eq!(doc["functions"][1]["change"], "incomparable");
    assert!(doc["functions"][1]["loosening"]["allows"].is_object());
}

#[test]
fn diff_exits_by_whether_a_contract_got_weaker() {
    let dir = std::env::temp_dir().join(format!("accord-diff-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    let strict = write(
        &dir,
        "strict.accord",
        "fn same(a: Bool) -> Bool\n    ensures result == a\n{\n    a\n}\n",
    );
    let loose = write(
        &dir,
        "loose.accord",
        "fn same(a: Bool) -> Bool\n    ensures result or not result\n{\n    a\n}\n",
    );
    let broken = write(
        &dir,
        "broken.accord",
        "fn same(a: Bool) -> Bool\n{\n    b\n}\n",
    );
    let weaker = accord(&["diff", &strict, &loose]);
    let stronger = accord(&["diff", &loose, &strict]);
    let json = accord(&["diff", &strict, &loose, "--json"]);
    let both_stdin = accord(&["diff", "-", "-"]);
    let missing = accord(&["diff", &strict, "no-such-file.accord"]);
    let rejected = accord(&["diff", &strict, &broken]);
    let folder = accord(&["diff", &strict, &dir.to_string_lossy()]);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(weaker.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&weaker.stdout).contains("weaker       same"));
    assert_eq!(stronger.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&stronger.stdout).contains("stronger     same"));

    assert_eq!(json.status.code(), Some(1));
    let document: serde_json::Value = serde_json::from_slice(&json.stdout).expect("JSON");
    assert_eq!(document["comparison"], 3);
    assert_eq!(document["verdict"], "weakened");
    assert_eq!(document["functions"][0]["change"], "weaker");
    assert!(document["functions"][0]["loosening"]["allows"].is_object());

    assert_eq!(both_stdin.status.code(), Some(2));
    assert_eq!(missing.status.code(), Some(4));
    assert_eq!(rejected.status.code(), Some(4));
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("broken.accord:3: unknown name `b`")
    );
    // All three files in the folder declare `same`.
    assert_eq!(folder.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&folder.stderr).contains("declared more than once"));
}

#[test]
fn check_takes_a_folder_as_one_program() {
    let folder = format!(
        "{}/../../conformance/programs/shared-enum",
        env!("CARGO_MANIFEST_DIR")
    );
    let whole = accord(&["check", &folder, "--verbose"]);
    let stdout = String::from_utf8_lossy(&whole.stdout);
    assert_eq!(whole.status.code(), Some(3), "{stdout}");
    assert!(
        stdout.contains("standing     must_stop (stop.accord): verified"),
        "{stdout}"
    );
    assert!(
        stdout.contains("standing     the folder: incomplete"),
        "{stdout}"
    );

    // A file on its own doesn't see its folder: `Light` is declared beside it.
    let alone = accord(&["check", &format!("{folder}/next.accord")]);
    assert_eq!(alone.status.code(), Some(4));
    let stderr = String::from_utf8_lossy(&alone.stderr);
    assert!(
        stderr.contains("next.accord:3: unknown type `Light`"),
        "{stderr}"
    );

    let twice = accord(&[
        "check",
        &format!(
            "{}/../../conformance/programs/duplicate-name",
            env!("CARGO_MANIFEST_DIR")
        ),
    ]);
    assert_eq!(twice.status.code(), Some(4));
    assert!(
        String::from_utf8_lossy(&twice.stderr)
            .contains("b.accord:2: `same` is declared more than once")
    );
}

#[test]
fn check_takes_a_package_with_every_package_it_imports() {
    let main = format!(
        "{}/../../conformance/packages/import/main",
        env!("CARGO_MANIFEST_DIR")
    );
    let whole = accord(&["check", &main, "--verbose"]);
    let stdout = String::from_utf8_lossy(&whole.stdout);
    assert!(
        stdout.contains("fn review.name(arm: review.Arm) -> Text (review/review.accord)"),
        "{stdout}"
    );
    assert!(
        stdout.contains("fn label(arm: review.Arm) -> Text (main.accord)"),
        "{stdout}"
    );

    // A file that imports is checked with its package, whose `accord.toml`
    // lists what it imports.
    let alone = accord(&["check", &format!("{main}/main.accord")]);
    assert_eq!(alone.status.code(), Some(4));
    let stderr = String::from_utf8_lossy(&alone.stderr);
    assert!(
        stderr.contains("main.accord:2: a file that imports `review` is checked with its package"),
        "{stderr}"
    );

    let out = std::env::temp_dir().join(format!("accord-package-{}", std::process::id()));
    let built = accord(&["build", &main, "--out", &out.to_string_lossy()]);
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    assert!(out.join("main.ts").is_file());
    assert!(out.join("review/review.ts").is_file());
    std::fs::remove_dir_all(out).expect("remove generated modules");
}

fn typescript_case(name: &str) -> String {
    format!(
        "{}/../../conformance/typescript/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

#[test]
fn build_writes_each_module_and_lists_it() {
    let out = std::env::temp_dir().join(format!("accord-build-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let source = format!("{}/src", typescript_case("imports"));
    let output = accord(&["build", &source, "--out", &out.to_string_lossy()]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let listed = String::from_utf8_lossy(&output.stdout);
    for name in ["light.ts", "stop.ts"] {
        assert!(listed.contains(name), "{listed}");
        let expected = format!("{}/out/{name}", typescript_case("imports"));
        assert_eq!(
            std::fs::read_to_string(out.join(name)).expect("written"),
            std::fs::read_to_string(expected).expect("expected")
        );
    }
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn every_execution_path_requires_the_whole_program_to_pass() {
    let folder = Folder::new("execution");
    // Every entry point uses the same source. Even an unused definition
    // must block every one of them.
    for (claim, allowed) in [("result == x", true), ("result > x", false)] {
        folder.write(
            "gate.accord",
            &format!(
                r#"runtime type Chunks
enum Reply {{ Answered(text: Text), Refused(reason: Text) }}
fn unused(x: i32) -> i32 ensures {claim} {{ x }}
pub fn code() -> i32 {{ 7 }}
fn main(args: List<Text>) -> i32 {{ code() }}
fn handle(body: Chunks) -> Reply / {{ input }} {{ Answered(text: "ok") }}"#
            ),
        );
        let (code, _, err) = accord_in(&folder.0, &["run", "gate.accord"]);
        assert_eq!(code, Some(if allowed { 7 } else { 1 }), "{err}");
        if !allowed {
            assert!(err.contains("not run: an obligation isn't proved"), "{err}");
        }
        // Command::output closes stdin. A proved server announces its
        // loopback address before EOF stops it. A refusal must never bind.
        let (code, stdout, err) = accord_in(
            &folder.0,
            &["serve", "gate.accord", "--shutdown-on-stdin-eof"],
        );
        assert_eq!(code, Some(if allowed { 0 } else { 1 }), "{err}");
        if allowed {
            assert!(stdout.starts_with("listening on 127.0.0.1:"), "{stdout}");
        } else {
            assert!(stdout.is_empty(), "unproved server started: {stdout}");
            assert!(err.contains("not run: an obligation isn't proved"), "{err}");
        }
        let executable = format!("gate{}", std::env::consts::EXE_SUFFIX);
        for (target, entry, artifact) in [
            ("typescript", None, "gate.ts".to_string()),
            ("native", None, executable.clone()),
            ("native", Some("handle"), executable),
            ("c", None, accord::native::cabi::file_name("gate")),
        ] {
            let path = entry.unwrap_or(target);
            let out = format!("{path}-{allowed}");
            let mut args = vec!["build", "gate.accord", "--target", target, "--out", &out];
            if let Some(entry) = entry {
                args.extend(["--entry", entry]);
            }
            let (code, _, err) = accord_in(&folder.0, &args);
            if target != "typescript"
                && err.contains("[ACC0017]")
                && std::env::var_os("CI").is_none()
            {
                eprintln!("{path} unavailable: {err}");
                continue;
            }
            let dir = folder.0.join(out);
            if allowed {
                assert_eq!(code, Some(0), "{path}: {err}");
                assert!(dir.join(artifact).is_file(), "{path} wrote no artifact");
            } else {
                assert_eq!(code, Some(1), "{path}: {err}");
                assert!(
                    err.contains("nothing written: an obligation isn't proved"),
                    "{path}: {err}"
                );
                assert!(!dir.exists(), "{path} wrote output for an unproved program");
            }
        }
    }
}

#[test]
fn build_exits_1_and_writes_nothing_when_an_obligation_is_refuted() {
    let out = std::env::temp_dir().join(format!("accord-refused-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let source = format!("{}/src/wrong.accord", typescript_case("refused"));
    let output = accord(&["build", &source, "--out", &out.to_string_lossy()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("nothing written"));
    assert!(!out.exists());
}

#[test]
fn build_without_an_output_folder_is_a_usage_error() {
    let output = accord(&["build", &typescript_case("imports")]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn build_names_a_rejected_file_as_given_and_a_folder_s_file_within_it() {
    let out = std::env::temp_dir().join(format!("accord-rejected-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let file = case("call-unknown");
    let alone = accord(&["build", &file, "--out", &out.to_string_lossy()]);
    assert_eq!(alone.status.code(), Some(4));
    let stderr = String::from_utf8_lossy(&alone.stderr);
    assert!(
        stderr.starts_with(&format!("{file}:4: unknown function `successor`")),
        "{stderr}"
    );

    let folder = format!(
        "{}/../../conformance/programs/duplicate-name",
        env!("CARGO_MANIFEST_DIR")
    );
    let whole = accord(&["build", &folder, "--out", &out.to_string_lossy()]);
    assert_eq!(whole.status.code(), Some(4));
    let stderr = String::from_utf8_lossy(&whole.stderr);
    let place = std::path::Path::new(&folder).join("b.accord");
    assert!(
        stderr.starts_with(&format!("{}:2: ", place.display())),
        "{stderr}"
    );
    assert!(!out.exists());
}

#[test]
fn a_caller_of_the_runtime_is_verified_and_lists_it_as_trusted() {
    let output = accord(&["check", &case("runtime-let"), "--json"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("the receipt is JSON");
    let same = &receipt["definitions"][0];
    assert_eq!(same["name"], "same");
    assert_eq!(same["standing"], "verified");
    assert_eq!(same["signature"], "fn same() -> Bool / { stdin }");
    let limits = same["not_proved"].as_array().expect("limits");
    assert!(
        limits.iter().any(|l| l["kind"] == "runtime_trusted"),
        "{limits:?}"
    );
}

fn native_case(name: &str) -> String {
    format!(
        "{}/../../conformance/native/{name}/main.accord",
        env!("CARGO_MANIFEST_DIR")
    )
}

/// Runs `accord` with `ACCORD_CLANG` set to `clang`.
fn accord_with_clang(args: &[&str], clang: &std::ffi::OsStr) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_accord"))
        .args(args)
        .env("ACCORD_CLANG", clang)
        .output()
        .expect("the accord binary runs")
}

#[test]
fn build_s_flags_each_come_once_with_a_value_and_a_known_target() {
    let source = native_case("zero");
    let out = std::env::temp_dir().join(format!("accord-flags-{}", std::process::id()));
    let out = out.to_string_lossy();
    for (args, says) in [
        (vec!["--out", &out, "--target"], "usage"),
        (
            vec!["--out", &out, "--target", "wasm"],
            "typescript, native or c",
        ),
        (
            vec!["--target", "native", "--target", "native", "--out", &out],
            "usage",
        ),
        (vec!["--out", &out, "--out", &out], "usage"),
        (vec!["--out", &out, "--bogus"], "usage"),
        (vec!["--target", "native"], "usage"),
        (vec!["--target", "c"], "usage"),
        (
            vec!["--target", "c", "--entry", "main", "--out", &out],
            "`--entry` needs `--target native`",
        ),
    ] {
        let mut line = vec!["build", source.as_str()];
        line.extend(args.iter().copied());
        let output = accord(&line);
        assert_eq!(output.status.code(), Some(2), "{line:?}");
        assert!(output.stdout.is_empty(), "{line:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(says), "{line:?}: {stderr}");
    }
    assert!(!std::path::Path::new(out.as_ref()).exists());
}

#[test]
fn build_s_target_typescript_writes_what_build_writes_without_it() {
    let base = std::env::temp_dir().join(format!("accord-target-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let source = format!("{}/src", typescript_case("imports"));
    let plain = base.join("plain");
    let named = base.join("named");
    let first = accord(&["build", &source, "--out", &plain.to_string_lossy()]);
    let second = accord(&[
        "build",
        &source,
        "--target",
        "typescript",
        "--out",
        &named.to_string_lossy(),
    ]);
    assert_eq!(first.status.code(), Some(0));
    assert_eq!(second.status.code(), Some(0));
    for name in ["light.ts", "stop.ts"] {
        assert_eq!(
            std::fs::read(plain.join(name)).expect("written"),
            std::fs::read(named.join(name)).expect("written")
        );
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// Each way a C library isn't built has its own exit code, and writes
/// nothing. `tests/cabi.rs` builds and calls the ones that are.
#[test]
fn a_c_library_refused_writes_nothing_and_says_why() {
    let folder = Folder::new("c-refused");
    let build = |name: &str, source: &str| {
        std::fs::write(folder.0.join(name), source).expect("written");
        accord_in(&folder.0, &["build", name, "--target", "c", "--out", "out"])
    };
    for (name, source, code, says) in [
        (
            "refuted.accord",
            "pub fn f(n: i64) -> i64 { n + 1 }",
            1,
            "nothing written",
        ),
        (
            "unsupported.accord",
            "pub fn f(m: Map<i64, i64>) -> i64 { 0 }",
            4,
            "unsupported.accord:1: a C library doesn't export `f` yet: in the parameter `m`",
        ),
        (
            "nothing.accord",
            "fn f(n: i64) -> i64 { n }",
            4,
            "no `pub fn` to export",
        ),
        (
            "my-lib.accord",
            "pub fn f(n: i64) -> i64 { n }",
            4,
            "`my-lib`, from the file's or folder's name",
        ),
    ] {
        let (got, stdout, stderr) = build(name, source);
        assert_eq!(got, Some(code), "{name}: {stderr}");
        assert!(stderr.contains(says), "{name}: {stderr}");
        assert_eq!(stdout, "", "{name}");
        assert!(!folder.0.join("out").exists(), "{name}");
    }
    let (_, _, stderr) = build("rat.accord", "pub fn f(x: Rat) -> i64 { 0 }");
    assert!(stderr.contains("[ACC0018]"), "{stderr}");
    let missing = folder.0.join("no-such-clang");
    let output = accord_with_clang(
        &[
            "build",
            &native_case("zero"),
            "--target",
            "c",
            "--out",
            &folder.0.join("out").to_string_lossy(),
        ],
        missing.as_os_str(),
    );
    assert_eq!(output.status.code(), Some(4));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("[ACC0017]"), "{stderr}");
    assert!(!folder.0.join("out").exists());
}

#[test]
fn a_native_build_without_clang_says_how_to_name_one_and_writes_nothing() {
    let out = std::env::temp_dir().join(format!("accord-noclang-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let missing = std::env::temp_dir().join("accord-no-such-clang");
    let output = accord_with_clang(
        &[
            "build",
            &native_case("zero"),
            "--out",
            &out.to_string_lossy(),
            "--target",
            "native",
        ],
        missing.as_os_str(),
    );
    assert_eq!(output.status.code(), Some(4));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ACCORD_CLANG"), "{stderr}");
    assert!(stderr.contains("[ACC0017]"), "{stderr}");
    assert!(!out.exists());
}

#[test]
fn a_native_build_refuses_a_program_that_isn_t_clang_in_range() {
    let out = std::env::temp_dir().join(format!("accord-notclang-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    // `accord --version` answers, but not as clang does.
    let output = accord_with_clang(
        &[
            "build",
            &native_case("zero"),
            "--target",
            "native",
            "--out",
            &out.to_string_lossy(),
        ],
        std::ffi::OsStr::new(env!("CARGO_BIN_EXE_accord")),
    );
    assert_eq!(output.status.code(), Some(4));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("LLVM 20 to 23"), "{stderr}");
    assert!(stderr.contains("[ACC0017]"), "{stderr}");
    assert!(!out.exists());
}

#[test]
fn init_writes_a_package_that_checks_and_runs() {
    let folder = Folder::new("init");
    let (code, listed, stderr) = accord_in(&folder.0, &["init", "My App-2"]);
    assert_eq!(code, Some(0), "{stderr}");
    for file in ["accord.toml", "main.accord", ".gitignore"] {
        let path = Path::new("My App-2").join(file);
        assert!(listed.contains(&*path.to_string_lossy()), "{listed}");
    }
    assert_eq!(
        folder.read("My App-2/accord.toml"),
        "[package]\nname = \"my_app_2\"\n"
    );
    assert_eq!(folder.read("My App-2/.gitignore"), ".accord/\n");

    let package = folder.0.join("My App-2");
    for args in [&["check"][..], &["fmt", "--check"], &["run"]] {
        let (code, stdout, stderr) = accord_in(&package, args);
        assert_eq!(code, Some(0), "{args:?}: {stdout}{stderr}");
    }
}

#[test]
fn init_overwrites_nothing() {
    for (index, file) in ["accord.toml", "main.accord"].iter().enumerate() {
        let folder = Folder::new(&format!("init-kept-{index}"));
        folder.write(file, "mine");
        let (code, stdout, stderr) = accord_in(&folder.0, &["init"]);
        assert_eq!((code, stdout.as_str()), (Some(4), ""), "{stderr}");
        assert!(
            stderr.contains(&format!("{file}: already exists")),
            "{stderr}"
        );
        assert_eq!(folder.read(file), "mine");
        let files = std::fs::read_dir(&folder.0).expect("a folder").count();
        assert_eq!(files, 1, "nothing is written beside it");
    }
}

#[test]
fn init_lists_the_ledger_once_in_a_gitignore() {
    for (index, (before, after)) in [
        ("/target\n", "/target\n.accord/\n"),
        ("/target", "/target\n.accord/\n"),
        ("/target\r\n", "/target\r\n.accord/\r\n"),
        ("/.accord\n", "/.accord\n"),
        ("a\n.accord/", "a\n.accord/"),
    ]
    .iter()
    .enumerate()
    {
        let folder = Folder::new(&format!("init-ignored-{index}"));
        folder.write(".gitignore", before);
        let (code, _, stderr) = accord_in(&folder.0, &["init", "."]);
        assert_eq!(code, Some(0), "{stderr}");
        assert_eq!(folder.read(".gitignore"), *after);
        // `.` has the name of the folder it is.
        let name = format!("name = \"accord_cli_init_ignored_{index}_");
        assert!(folder.read("accord.toml").contains(&name));
    }
}

#[test]
fn init_refuses_a_folder_that_can_t_name_a_package() {
    let folder = Folder::new("init-name");
    for name in ["2nd", "std", "fn"] {
        let (code, _, stderr) = accord_in(&folder.0, &["init", name]);
        assert_eq!(code, Some(4), "{stderr}");
        assert!(stderr.contains("can't be made a package's"), "{stderr}");
        assert!(!folder.0.join(name).exists());
    }
    for args in [&["init", "--bogus"][..], &["init", "a", "b"]] {
        assert_eq!(accord_in(&folder.0, args).0, Some(2), "{args:?}");
    }
}

#[test]
fn a_command_without_a_path_takes_the_package_it_is_run_in() {
    let folder = Folder::new("default");
    let toml = "[package]\nname = \"app\"\n";
    folder.write("accord.toml", toml);
    folder.write(
        "main.accord",
        "fn main(args: List<Text>) -> i32\n    ensures result == 0\n{\n    0\n}\n",
    );
    folder.write("below/notes.txt", "");
    for args in [
        &["check"][..],
        &["check", "--cross-check"],
        &["fmt"],
        &["fmt", "--check"],
        &["build", "--out", "built"],
        &["run"],
    ] {
        let (code, stdout, stderr) = accord_in(&folder.0, args);
        assert_eq!(code, Some(0), "{args:?}: {stdout}{stderr}");
    }
    assert!(folder.0.join("built/main.ts").is_file());
    let (code, stdout, stderr) = accord_in(&folder.0, &["check", "--json"]);
    assert_eq!(code, Some(0), "{stderr}");
    let receipt: serde_json::Value = serde_json::from_str(&stdout).expect("the receipt is JSON");
    assert_eq!(receipt["standing"], "verified");
    // It is found, and has no `handle`.
    let (code, _, stderr) = accord_in(&folder.0, &["serve", "--once"]);
    assert_eq!(code, Some(4), "{stderr}");
    assert!(stderr.contains("handle"), "{stderr}");
    for args in [&["check", "--bogus"][..], &["build"], &["serve", "--bogus"]] {
        assert_eq!(accord_in(&folder.0, args).0, Some(2), "{args:?}");
    }

    // A folder without its own `accord.toml` isn't one, whatever is above it.
    for args in [
        &["check"][..],
        &["check", "--json"],
        &["fmt"],
        &["fmt", "--check"],
        &["build", "--out", "built"],
        &["run"],
        &["serve"],
        &["serve", "--once"],
    ] {
        let (code, stdout, stderr) = accord_in(&folder.0.join("below"), args);
        assert_eq!((code, stdout.as_str()), (Some(2), ""), "{args:?}: {stderr}");
        assert!(
            stderr.contains("the current folder has no `accord.toml`"),
            "{args:?}: {stderr}"
        );
        assert!(stderr.contains("usage"), "{args:?}: {stderr}");
    }
}

#[test]
fn a_problem_in_a_dependency_is_reported_where_the_file_is() {
    let folder = Folder::new("dependency");
    let listing = |name: &str, dependency: &str, path: &str| {
        format!(
            "[package]\nname = \"{name}\"\n[dependencies]\n{dependency} = {{ path = \"{path}\" }}\n"
        )
    };
    folder.write("app/accord.toml", &listing("app", "lib", "../deps/lib"));
    folder.write("app/main.accord", "fn two() -> i64 { 2 }\n");
    let manifest = folder.write("deps/lib/accord.toml", &listing("lib", "base", "../base"));
    folder.write("deps/lib/lib.accord", "pub fn one() -> i64 { 1 }\n");
    folder.write("deps/base/accord.toml", "[package]\nname = \"base\"\n");
    let source = folder.write("deps/base/base.accord", "\nfn f(a: Missing) -> i64 { 1 }\n");

    // The path before the message, and the message with its line.
    let rejected = || {
        let (code, _, stderr) = accord_in(&folder.0, &["check", "app"]);
        assert_eq!(code, Some(4), "{stderr}");
        let at = stderr
            .find(".accord:")
            .map(|at| at + ".accord".len())
            .or_else(|| stderr.find(".toml:").map(|at| at + ".toml".len()))
            .unwrap_or_else(|| panic!("no file is named: {stderr}"));
        let (path, message) = stderr.split_at(at);
        let path = std::fs::canonicalize(folder.0.join(path));
        (
            path.unwrap_or_else(|error| panic!("{error}: {stderr}")),
            message.to_string(),
        )
    };
    let real = |path: &Path| std::fs::canonicalize(path).expect("a file");

    let (path, message) = rejected();
    assert_eq!(path, real(&source), "{message}");
    assert!(message.starts_with(":2: "), "{message}");
    let (_, stdout, _) = accord_in(&folder.0, &["check", "app", "--json"]);
    let receipt: serde_json::Value = serde_json::from_str(&stdout).expect("the receipt is JSON");
    let file = receipt["diagnostics"][0]["file"].as_str().expect("a file");
    assert_eq!(real(&folder.0.join(file)), real(&source));

    // A dependency's own dependency is missing.
    std::fs::remove_dir_all(folder.0.join("deps/base")).expect("removed");
    let (path, message) = rejected();
    assert_eq!(path, real(&manifest), "{message}");
    assert!(message.contains("the dependency `base`"), "{message}");

    // Its manifest doesn't parse.
    folder.write("deps/lib/accord.toml", "[package]\n!\n");
    let (path, message) = rejected();
    assert_eq!(path, real(&manifest), "{message}");
    assert!(message.starts_with(":2: "), "{message}");
}

#[test]
fn empty_domain_warning_does_not_hang_on_deep_spec_requires() {
    let folder = Folder::new("deep-empty-domain");
    folder.write(
        "deep.accord",
        "spec fn down(n: i64) -> Bool\n\
         \tdecreases n\n\
         {\n\
         \tif n <= 0 { true } else { down(n: n - 1) }\n\
         }\n\n\
         fn impossible(x: i64) -> i64\n\
         \trequires down(n: 1000000000) and x > 0 and x < 0\n\
         \tensures result == x\n\
         {\n\
         \tx\n\
         }\n",
    );
    let started = std::time::Instant::now();
    let (code, stdout, stderr) = accord_in(&folder.0, &["check", "deep.accord"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("impossible") && stdout.contains("no input"),
        "expected empty-domain warning on stdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "empty-domain check took {:?}",
        started.elapsed()
    );
}

#[test]
fn build_reuses_the_shared_ledger_and_rejects_a_tampered_entry() {
    let folder = Folder::new("build-ledger");
    folder.write(
        "ok.accord",
        "fn double(x: i32) -> i32\n\
         \trequires x >= 0 and x <= 1000\n\
         \tensures result == x + x\n\
         {\n\
         \tx + x\n\
         }\n\n\
         fn main(args: List<Text>) -> i32 {\n\
         \tdouble(x: 0)\n\
         }\n",
    );
    let ledger = folder.0.join("ledger");
    let run_with_ledger = |args: &[&str], fast: bool| {
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_accord"));
        cmd.current_dir(&folder.0)
            .env("ACCORD_LEDGER_DIR", &ledger)
            .args(args);
        if fast {
            cmd.env("ACCORD_DEV_FAST", "1");
        }
        let output = cmd.output().expect("accord runs");
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let (code, _, stderr) = run_with_ledger(&["check", "ok.accord"], false);
    assert_eq!(code, Some(0), "{stderr}");

    let (code, _, stderr) = run_with_ledger(
        &[
            "build",
            "ok.accord",
            "--target",
            "native",
            "--out",
            "built1",
        ],
        true,
    );
    assert_eq!(code, Some(0), "{stderr}");
    let receipt_text =
        std::fs::read_to_string(folder.0.join("built1/ok.receipt.json")).expect("receipt");
    let receipt: serde_json::Value = serde_json::from_str(&receipt_text).expect("receipt JSON");
    assert!(
        receipt.to_string().contains("\"reused\":true"),
        "expected build to reuse ledger entries: {receipt}"
    );

    // Tamper every cached entry and verify build ignores it and re-decides cleanly.
    let mut tampered = 0usize;
    let evidence_dir = ledger.join("evidence");
    if let Ok(shards) = std::fs::read_dir(&evidence_dir) {
        for shard in shards.flatten() {
            if let Ok(entries) = std::fs::read_dir(shard.path()) {
                for entry in entries.flatten() {
                    if entry.path().is_file() {
                        std::fs::write(entry.path(), b"corrupted").expect("tamper");
                        tampered += 1;
                    }
                }
            }
        }
    }
    assert!(tampered > 0, "expected ledger entries to tamper");
    let (code, _, stderr) = run_with_ledger(
        &[
            "build",
            "ok.accord",
            "--target",
            "native",
            "--out",
            "built2",
        ],
        true,
    );
    assert_eq!(code, Some(0), "{stderr}");
}
