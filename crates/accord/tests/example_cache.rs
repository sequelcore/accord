//! Exercise the interpreter through the same ledger as a native check.
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

const SAME: &str = "fn same(x: Bool) -> Bool { x }
example same(true) == true
";

struct Fixture(PathBuf);

impl Fixture {
    fn new(label: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("accord-examples-{}-{label}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn command(&self, source: &str) -> Command {
        let path = self.0.join("case.accord");
        fs::write(&path, source).unwrap();
        let mut check = Command::new(env!("CARGO_BIN_EXE_accord"));
        check
            .arg("check")
            .arg(path)
            .arg("--json")
            .env("ACCORD_PROFILE", "1")
            .env("ACCORD_LEDGER_DIR", &self.0)
            .env_remove("ACCORD_LEDGER")
            .env_remove("ACCORD_EXAMPLE_CACHE");
        check
    }

    fn entries(&self) -> Vec<PathBuf> {
        let root = self.0.join("examples");
        if !root.exists() {
            return vec![];
        }
        fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_dir())
            .flat_map(|p| fs::read_dir(p).unwrap())
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check(command: &mut Command, executions: usize, success: bool) -> Value {
    let output = command.output().unwrap();
    assert_eq!(output.status.success(), success, "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr
            .lines()
            .any(|line| line == format!("accord profile: example executions={executions}")),
        "{stderr}"
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn warm_passes_skip_execution_and_preserve_the_receipt() {
    let fixture = Fixture::new("warm");
    let source = format!("{SAME}example same(false) == false\n");
    let cold = check(fixture.command(&source).env_remove("CI"), 2, true);
    assert_eq!(fixture.entries().len(), 2);
    let warm = check(fixture.command(&source).env("CI", "true"), 0, true);
    assert_eq!(warm, cold);
}

fn body_fault(label: &str, source: &str, edit: &str) {
    fn caller(receipt: &Value) -> &Value {
        receipt["definitions"].as_array().unwrap().last().unwrap()
    }

    let fixture = Fixture::new(label);
    let cold = check(&mut fixture.command(source), 1, true);
    let changed = check(&mut fixture.command(edit), 1, false);
    assert_eq!(caller(&cold)["examples"][0]["run"], "passed");
    assert_eq!(caller(&cold)["hash"], caller(&changed)["hash"]);
    assert_eq!(caller(&changed)["examples"][0]["run"], "failed");
    assert_eq!(fixture.entries().len(), 1);
}

#[test]
fn unchanged_contract_cannot_hide_a_direct_body_edit() {
    let source = "fn leaf(x: Bool) -> Bool ensures true open when true { x }
fn caller(x: Bool) -> Bool { leaf(x: x) }
example caller(true) == true";
    body_fault("direct", source, &source.replace("{ x }", "{ not x }"));
}

#[test]
fn unchanged_contract_cannot_hide_a_transitive_body_edit() {
    let source = "fn leaf(x: Bool) -> Bool ensures true open when true { x }
fn middle(x: Bool) -> Bool ensures true open when true { leaf(x: x) }
fn caller(x: Bool) -> Bool { middle(x: x) }
example caller(true) == true";
    body_fault("transitive", source, &source.replace("{ x }", "{ not x }"));
}

#[test]
fn edits_to_arguments_or_expectations_miss_and_failures_always_run() {
    let fixture = Fixture::new("expressions");
    check(&mut fixture.command(SAME), 1, true);
    for edit in [
        SAME.replace("(true)", "(false)"),
        SAME.replace("== true", "== false"),
    ] {
        for _ in 0..2 {
            let receipt = check(&mut fixture.command(&edit), 1, false);
            assert_eq!(receipt["definitions"][0]["examples"][0]["run"], "failed");
            assert_eq!(fixture.entries().len(), 1);
        }
    }
}

#[test]
fn swapped_truncated_and_missing_entries_are_recomputed() {
    let fixture = Fixture::new("corruption");
    let source = format!("{SAME}example same(false) == false\n");
    let cold = check(&mut fixture.command(&source), 2, true);
    let paths = fixture.entries();
    assert_eq!(paths.len(), 2);
    let original = fs::read(&paths[0]).unwrap();
    fs::copy(&paths[1], &paths[0]).unwrap();
    assert_eq!(check(&mut fixture.command(&source), 1, true), cold);
    assert_eq!(fs::read(&paths[0]).unwrap(), original);
    fs::write(&paths[0], &original[..original.len() / 2]).unwrap();
    assert_eq!(check(&mut fixture.command(&source), 1, true), cold);
    fs::remove_file(&paths[0]).unwrap();
    assert_eq!(check(&mut fixture.command(&source), 1, true), cold);
    assert_eq!(check(&mut fixture.command(&source), 0, true), cold);
}

#[test]
fn bypasses_neither_read_nor_publish_passes() {
    let fixture = Fixture::new("bypass");
    check(&mut fixture.command(SAME), 1, true);
    let source = format!("{SAME}example same(false) == false\n");
    check(fixture.command(&source).arg("--cross-check"), 2, true);
    for key in ["ACCORD_LEDGER", "ACCORD_EXAMPLE_CACHE"] {
        check(fixture.command(&source).env(key, "0"), 2, true);
    }
    assert_eq!(fixture.entries().len(), 1);
    check(fixture.command(SAME).env("ACCORD_MANIFEST", "0"), 0, true);
}

#[test]
fn another_compiler_binary_needs_its_own_pass() {
    let fixture = Fixture::new("compiler");
    // The test executable embeds the same compiler as the CLI, with different bytes.
    let solvers = accord::Solvers::from_env().unwrap().with_ledger(&fixture.0);
    let report = accord::verify(SAME, &solvers).unwrap();
    assert_eq!(report.examples[0].run, accord::Run::Passed);
    assert_eq!(fixture.entries().len(), 1);
    check(&mut fixture.command(SAME), 1, true);
    assert_eq!(fixture.entries().len(), 2);
}

#[test]
fn private_variant_positions_bind_the_example_to_the_implementation() {
    let fixture = Fixture::new("variants");
    let source = "enum Tag { A, B }
fn first(x: Tag) -> Bool { x == A }
example first(A) == true";
    check(&mut fixture.command(source), 1, true);
    // Both functions test the first variant and have the same normalized tree.
    let edit = source.replace("A, B", "B, A").replace("x == A", "x == B");
    let receipt = check(&mut fixture.command(&edit), 1, false);
    assert_eq!(receipt["definitions"][0]["examples"][0]["run"], "failed");
}

#[test]
fn generic_target_binds_its_body_and_nested_record_width() {
    let fixture = Fixture::new("generic");
    let solvers = accord::Solvers::from_env().unwrap().with_ledger(&fixture.0);
    let source = "record Item { n: i32 }
record Box { item: Item }
fn pick<T>(a: T, b: T) -> T { a }
example pick(a: Box { item: Item { n: 1 } }, b: Box { item: Item { n: 2 } }) == Box { item: Item { n: 1 } }";
    let run = |program: &str| {
        accord::verify(program, &solvers)
            .unwrap()
            .examples
            .remove(0)
            .run
    };
    assert_eq!(run(source), accord::Run::Passed);
    assert_eq!(fixture.entries().len(), 1);
    assert_eq!(run(&source.replace("i32", "i64")), accord::Run::Passed);
    assert_eq!(fixture.entries().len(), 2);
    assert!(matches!(
        run(&source.replace("{ a }", "{ b }")),
        accord::Run::Failed { .. }
    ));
    assert_eq!(fixture.entries().len(), 2);
}
