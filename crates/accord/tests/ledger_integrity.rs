//! Adversarial tests for the evidence ledger (#258): no stale, forged,
//! corrupted, or cross-project ledger entry may change a verification receipt
//! compared with a check on an empty ledger.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use accord::{Outcome, Report, Solvers, Sources, Standing, verify, verify_program};
use serde_json::Value;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "accord-ledger-integrity-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn solvers() -> Solvers {
    Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)")
}

/// Strips `"reused"` fields from a JSON receipt so a warm-ledger receipt can
/// be compared directly against an empty-ledger receipt.
fn strip_reused(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("reused");
            map.values_mut().for_each(strip_reused);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_reused),
        _ => {}
    }
}

fn normalized_receipt(report: &Report, file: &str) -> Value {
    let mut value: Value =
        serde_json::from_str(&accord::receipt::json(report, file)).expect("valid JSON receipt");
    strip_reused(&mut value);
    value
}

fn assert_matches_empty(source: &str, warm_solvers: &Solvers, cold_solvers: &Solvers, label: &str) {
    let warm = verify(source, warm_solvers).expect("warm check succeeds");
    let cold = verify(source, cold_solvers).expect("cold check succeeds");
    assert_eq!(
        normalized_receipt(&warm, "case.accord"),
        normalized_receipt(&cold, "case.accord"),
        "warm ledger receipt differed from empty ledger ({label})"
    );
}

fn evidence_files(ledger_dir: &Path) -> Vec<PathBuf> {
    let dir = ledger_dir.join("evidence");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .flat_map(|e| std::fs::read_dir(e.path()).unwrap().flatten())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
        .collect()
}

fn copy_dir_all(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).expect("create destination dir");
    for entry in std::fs::read_dir(src).expect("read source dir") {
        let entry = entry.expect("dir entry");
        let target = dst.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_dir_all(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy file");
        }
    }
}

// ---------------------------------------------------------------------------
// 1. Editing a callee's contract or body while the caller stays unchanged
// ---------------------------------------------------------------------------

#[test]
fn callee_contract_edit_invalidates_caller_verdict() {
    let ledger = TempDir::new("callee-contract");
    let cold = solvers();
    let warm = cold.clone().with_ledger(ledger.path());

    let strong = "fn step(x: i32) -> i32
    requires x < 100
    ensures result == x + 1
{
    x + 1
}

fn caller(x: i32) -> i32
    requires x < 100
    ensures result == x + 1
{
    step(x: x)
}
";
    let weak = strong.replace(
        "ensures result == x + 1\n{\n    x + 1",
        "ensures result > x\n{\n    x + 1",
    );

    let first = verify(strong, &warm).unwrap();
    assert_eq!(first.standing, Standing::Verified);

    // Weakening the callee's contract while the caller is unchanged must not
    // reuse the caller's old proof.
    assert_matches_empty(&weak, &warm, &cold, "weakened callee contract");
    let after_weak = verify(&weak, &warm).unwrap();
    assert_eq!(after_weak.standing, Standing::Incomplete);

    // Strengthening it back must match an empty ledger as Verified.
    assert_matches_empty(strong, &warm, &cold, "restored callee contract");
}

#[test]
fn callee_body_edit_invalidates_replayed_counterexample() {
    let ledger = TempDir::new("callee-body-replay");
    let cold = solvers();
    let warm = cold.clone().with_ledger(ledger.path());

    // Callee's contract allows 0, so caller's `result > 0` cannot be proved.
    // When callee's body returns 0, replay refutes caller; when callee's body
    // returns 1, replay cannot refute it, so caller is WeakCallee.
    let returns_zero = "fn helper(x: i32) -> i32
    ensures result >= 0
{
    0
}

fn caller(x: i32) -> i32
    ensures result > 0
{
    helper(x: x)
}
";
    let returns_one = returns_zero.replace("{\n    0\n}", "{\n    1\n}");

    let first = verify(returns_zero, &warm).unwrap();
    assert_eq!(first.standing, Standing::Failed);
    assert_matches_empty(&returns_one, &warm, &cold, "callee body 0 -> 1");

    // And in the reverse direction: WeakCallee -> Refuted.
    let ledger_rev = TempDir::new("callee-body-replay-rev");
    let warm_rev = cold.clone().with_ledger(ledger_rev.path());
    let first_rev = verify(&returns_one, &warm_rev).unwrap();
    assert_eq!(first_rev.standing, Standing::Incomplete);
    assert_matches_empty(returns_zero, &warm_rev, &cold, "callee body 1 -> 0");
}

#[test]
fn callee_body_edit_invalidates_mutant_witness() {
    let ledger = TempDir::new("callee-body-mutant");
    let cold = solvers().with_mutation();
    let warm = cold.clone().with_ledger(ledger.path());

    // `caller` has a weak contract `result >= 0` so mutating `helper(x) + 1`
    // to `helper(x) - 1` (or `helper(x) + 0`) can survive depending on what
    // `helper` actually returns. When `helper` returns `x`, mutating `+` or
    // `>` separates on `x`; when `helper` changes to return `0`, the old
    // witness may no longer separate them.
    let returns_five = "fn helper(x: i32) -> i32
    requires x >= 0 and x < 10
    ensures result >= 0 and result < 10
{
    5
}

fn caller(x: i32) -> i32
    requires x >= 0 and x < 10
    ensures result >= 0
{
    if helper(x: x) == 5 { 1 } else { 0 }
}
";
    let returns_zero = returns_five.replace("{\n    5\n}", "{\n    0\n}");

    let first = verify(returns_five, &warm).unwrap();
    assert!(
        first
            .strength
            .iter()
            .any(|s| s.function == "caller" && !s.survivors.is_empty()),
        "expected surviving mutants for caller: {:?}",
        first.strength
    );
    assert_matches_empty(
        &returns_zero,
        &warm,
        &cold,
        "callee body edit with mutation",
    );

    // Reverse direction as well.
    let ledger_rev = TempDir::new("callee-body-mutant-rev");
    let warm_rev = cold.clone().with_ledger(ledger_rev.path());
    let _ = verify(&returns_zero, &warm_rev).unwrap();
    assert_matches_empty(
        returns_five,
        &warm_rev,
        &cold,
        "callee body edit with mutation (rev)",
    );
}

#[test]
fn transitive_callee_body_edit_invalidates_replayed_counterexample() {
    let ledger = TempDir::new("transitive-callee");
    let cold = solvers();
    let warm = cold.clone().with_ledger(ledger.path());

    let leaf_zero = "fn leaf(x: i32) -> i32
    ensures result >= 0
{
    0
}

fn mid(x: i32) -> i32
    ensures result >= 0
{
    leaf(x: x)
}

fn caller(x: i32) -> i32
    ensures result > 0
{
    mid(x: x)
}
";
    let leaf_one = leaf_zero.replace("{\n    0\n}", "{\n    1\n}");

    let _ = verify(leaf_zero, &warm).unwrap();
    assert_matches_empty(&leaf_one, &warm, &cold, "transitive callee body edit");
}

// ---------------------------------------------------------------------------
// 2. Moving, renaming and reordering definitions and files
// ---------------------------------------------------------------------------

#[test]
fn moving_renaming_and_reordering_definitions_and_files_matches_empty_ledger() {
    let ledger = TempDir::new("move-rename-reorder");
    let cold = solvers();
    let warm = cold.clone().with_ledger(ledger.path());

    let a_orig = "enum Mode { Fast, Slow }
fn flip(m: Mode) -> Mode
    ensures result != m
decide {
    | m == Fast => Slow
    | otherwise => Fast
}
";
    let b_orig = "fn bump(n: i32) -> i32
    requires n >= 0 and n < 50
    ensures result == n + 1
{
    n + 1
}
";
    let orig_sources = Sources::files(vec![
        ("a.accord".to_string(), a_orig.to_string()),
        ("b.accord".to_string(), b_orig.to_string()),
    ]);
    let first = verify_program(&orig_sources, None, &warm).unwrap();
    assert_eq!(first.standing, Standing::Verified);

    // Move `bump` into `z.accord`, rename everything, and reorder files.
    let z_moved = "fn inc(k: i32) -> i32
    requires k >= 0 and k < 50
    ensures result == k + 1
{
    k + 1
}

enum Speed { Quick, Calm }
fn toggle(s: Speed) -> Speed
    ensures result != s
decide {
    | s == Quick => Calm
    | otherwise  => Quick
}
";
    let moved_sources = Sources::files(vec![("z.accord".to_string(), z_moved.to_string())]);
    let warm_moved = verify_program(&moved_sources, None, &warm).unwrap();
    let cold_moved = verify_program(&moved_sources, None, &cold).unwrap();
    assert_eq!(
        normalized_receipt(&warm_moved, "folder"),
        normalized_receipt(&cold_moved, "folder"),
        "moved/renamed/reordered program differed from empty ledger"
    );
}

// ---------------------------------------------------------------------------
// 3. Copying a project, with its `.accord/`, to another path
// ---------------------------------------------------------------------------

#[test]
fn copying_project_with_ledger_to_another_path_matches_empty_ledger() {
    let root = TempDir::new("copy-project");
    let proj_a = root.path().join("project_a");
    let proj_b = root.path().join("nested").join("project_b");
    let proj_c = root.path().join("project_c");
    std::fs::create_dir_all(&proj_a).unwrap();

    let source = "fn safe_inc(x: i32) -> i32
    requires x >= 0 and x < 100
    ensures result == x + 1
{
    x + 1
}
";
    std::fs::write(proj_a.join("main.accord"), source).unwrap();

    let bin = env!("CARGO_BIN_EXE_accord");
    let run_check = |dir: &Path| -> Value {
        let out = Command::new(bin)
            .env("ACCORD_LEDGER_DIR", dir.join(".accord"))
            .args(["check", &dir.to_string_lossy(), "--json"])
            .output()
            .expect("run accord check");
        assert!(
            out.status.success(),
            "accord check failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut json: Value =
            serde_json::from_slice(&out.stdout).expect("valid JSON receipt from CLI");
        strip_reused(&mut json);
        if let Value::Object(ref mut map) = json {
            map.remove("file");
        }
        json
    };

    // Populate proj_a/.accord/
    let _ = run_check(&proj_a);
    assert!(proj_a.join(".accord").join("evidence").is_dir());

    // Copy proj_a (including .accord/) to proj_b, and source-only to proj_c.
    copy_dir_all(&proj_a, &proj_b);
    std::fs::create_dir_all(&proj_c).unwrap();
    std::fs::write(proj_c.join("main.accord"), source).unwrap();

    let warm_receipt = run_check(&proj_b);
    let cold_receipt = run_check(&proj_c);
    assert_eq!(warm_receipt, cold_receipt);

    // Edit proj_b after copying and ensure it still matches a fresh check.
    let broken = source.replace("x + 1\n}", "x + 2\n}");
    std::fs::write(proj_b.join("main.accord"), &broken).unwrap();
    let proj_d = root.path().join("project_d");
    std::fs::create_dir_all(&proj_d).unwrap();
    std::fs::write(proj_d.join("main.accord"), &broken).unwrap();

    let run_check_any_status = |dir: &Path| -> (Option<i32>, Value) {
        let out = Command::new(bin)
            .env("ACCORD_LEDGER_DIR", dir.join(".accord"))
            .args(["check", &dir.to_string_lossy(), "--json"])
            .output()
            .expect("run accord check");
        let mut json: Value =
            serde_json::from_slice(&out.stdout).expect("valid JSON receipt from CLI");
        strip_reused(&mut json);
        if let Value::Object(ref mut map) = json {
            map.remove("file");
        }
        (out.status.code(), json)
    };

    assert_eq!(run_check_any_status(&proj_b), run_check_any_status(&proj_d));
}

// ---------------------------------------------------------------------------
// 4. Changing solver binaries or versions between runs
// ---------------------------------------------------------------------------

/// Writes a small wrapper script around `real_z3` that prints `version_line`
/// for `--version` (when `Some`) and otherwise forwards all arguments to
/// `real_z3`.
fn write_z3_wrapper(
    dir: &Path,
    name: &str,
    real_z3: &Path,
    version_override: Option<&str>,
) -> PathBuf {
    #[cfg(windows)]
    {
        let script = dir.join(format!("{name}.cmd"));
        let real = real_z3.to_string_lossy();
        let body = match version_override {
            Some(ver) => format!(
                "@echo off\r\nif \"%~1\"==\"--version\" (\r\n  echo {ver}\r\n  exit /b 0\r\n)\r\n\"{real}\" %*\r\n"
            ),
            None => format!("@echo off\r\nrem wrapper binary\r\n\"{real}\" %*\r\n"),
        };
        std::fs::write(&script, body).expect("write z3 cmd wrapper");
        script
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join(name);
        let real = real_z3.to_string_lossy();
        let body = match version_override {
            Some(ver) => format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n  printf '%s\\n' '{ver}'\n  exit 0\nfi\nexec \"{real}\" \"$@\"\n"
            ),
            None => format!("#!/bin/sh\n# wrapper binary\nexec \"{real}\" \"$@\"\n"),
        };
        std::fs::write(&script, body).expect("write z3 sh wrapper");
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();
        script
    }
}

#[test]
fn default_cache_reuses_proofs_across_worktrees_without_solver_queries() {
    let temp = TempDir::new("user-cache");
    let ticks = temp.path().join("queries");
    let wrap = |name: &str, variable: &str| {
        let real = std::env::var_os(variable)
            .map(PathBuf::from)
            .unwrap_or_else(|| name.into());
        #[cfg(windows)]
        let path = {
            let path = temp.path().join(format!("count-{name}.cmd"));
            std::fs::write(&path, format!("@echo off\r\nif not \"%~1\"==\"--version\" echo query>>\"{}\"\r\n\"{}\" %*\r\n",ticks.display(),real.display())).unwrap();
            path
        };
        #[cfg(unix)]
        let path = {
            use std::os::unix::fs::PermissionsExt;
            let path = temp.path().join(format!("count-{name}"));
            std::fs::write(&path, format!("#!/bin/sh\nif [ \"$1\" != --version ]; then echo query >> '{}' ; fi\nexec '{}' \"$@\"\n",ticks.display(),real.display())).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        path
    };
    let z3 = wrap("z3", "ACCORD_Z3");
    let cvc5 = wrap("cvc5", "ACCORD_CVC5");
    let check = |name: &str| {
        let dir = temp.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(
            dir.join("main.accord"),
            "fn same(x: i32) -> i32 ensures result == x { x }",
        )
        .unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_accord"))
            .env_remove("ACCORD_LEDGER_DIR")
            .env("LOCALAPPDATA", temp.path())
            .env("XDG_CACHE_HOME", temp.path())
            .env("ACCORD_Z3", &z3)
            .env("ACCORD_CVC5", &cvc5)
            .arg("check")
            .arg(&dir)
            .arg("--json")
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert!(!dir.join(".accord").exists());
        let receipt: Value = serde_json::from_slice(&result.stdout).unwrap();
        receipt["definitions"][0]["obligations"][0]["reused"]
            .as_bool()
            .unwrap()
    };
    assert!(!check("first"));
    let cold = std::fs::read(&ticks).unwrap();
    assert!(!cold.is_empty());
    assert!(check("second"));
    assert_eq!(std::fs::read(&ticks).unwrap(), cold);
}

#[test]
fn changing_solver_version_or_binary_invalidates_ledger() {
    let temp = TempDir::new("solver-change");
    let ledger = temp.path().join("ledger");
    std::fs::create_dir_all(&ledger).unwrap();

    let source = "fn ok(x: i32) -> i32
    requires x >= 0 and x < 10
    ensures result == x + 1
{
    x + 1
}
example ok(1) == 2
";
    let base_solvers = solvers();
    let warm = base_solvers.clone().with_ledger(&ledger);
    let first = verify(source, &warm).unwrap();
    assert_eq!(first.standing, Standing::Verified);
    assert!(
        verify(source, &warm)
            .unwrap()
            .verdicts
            .iter()
            .all(|v| v.reused)
    );

    // Locate the real z3 binary from env or PATH so we can wrap it.
    let real_z3 = std::env::var_os("ACCORD_Z3")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "z3.exe" } else { "z3" }));

    // (a) Different `--version` string must invalidate the ledger.
    let diff_ver = write_z3_wrapper(
        temp.path(),
        "z3_diff_ver",
        &real_z3,
        Some("Z3 version 9.9.9 - 64 bit"),
    );
    // (b) Different binary file with the SAME `--version` string must also invalidate the ledger.
    let same_ver = write_z3_wrapper(temp.path(), "z3_same_ver", &real_z3, None);

    let bin = env!("CARGO_BIN_EXE_accord");
    let project = temp.path().join("proj");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("main.accord"), source).unwrap();

    // Isolate this run from earlier checks using the same wrappers.
    let init = Command::new(bin)
        .env("ACCORD_LEDGER_DIR", temp.path().join("cli-cache"))
        .args(["check", &project.to_string_lossy(), "--json"])
        .output()
        .expect("initial cli check");
    assert!(init.status.success());

    for (label, wrapper) in [
        ("different solver version", diff_ver),
        ("different solver binary with same version", same_ver),
    ] {
        let out = Command::new(bin)
            .env("ACCORD_LEDGER_DIR", temp.path().join("cli-cache"))
            .env("ACCORD_PROFILE", "1")
            .env("ACCORD_Z3", &wrapper)
            .args(["check", &project.to_string_lossy(), "--json"])
            .output()
            .expect("cli check with wrapped solver");
        assert!(
            out.status.success(),
            "{label} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let receipt: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
        let reused_any = receipt["definitions"][0]["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["reused"].as_bool() == Some(true));
        assert!(
            !reused_any,
            "{label} must not reuse ledger entries from another solver binary"
        );
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .any(|line| line == "accord profile: example executions=0"),
            "{label} should still reuse the pure example pass: {out:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// 5. Hand-edited, truncated, or forged entries and cross-project ledgers
// ---------------------------------------------------------------------------

#[test]
fn truncated_and_corrupted_entries_are_ignored_and_recomputed() {
    let ledger = TempDir::new("corrupt-entries");
    let cold = solvers();
    let warm = cold.clone().with_ledger(ledger.path());

    let source = "fn bad(x: i32) -> i32
    ensures result > 0
{
    x
}
";
    let _ = verify(source, &warm).unwrap();
    let files = evidence_files(ledger.path());
    assert!(!files.is_empty(), "expected ledger files to be written");

    for payload in [
        "",
        "{\"proved\":",
        "not json at all",
        "[]",
        "{\"other\": 1}",
        "{\"refuted\": [[\"p0\"]]}",
    ] {
        for file in &files {
            std::fs::write(file, payload).unwrap();
        }
        let report = verify(source, &warm).unwrap();
        assert!(
            report.verdicts.iter().all(|v| !v.reused),
            "corrupt payload `{payload}` must never be counted as reused"
        );
        assert_eq!(
            normalized_receipt(&report, "case.accord"),
            normalized_receipt(&verify(source, &cold).unwrap(), "case.accord"),
            "corrupt payload `{payload}` changed the receipt"
        );
    }
}

#[test]
fn hand_edited_forged_entry_cannot_turn_failure_into_proof() {
    let ledger = TempDir::new("forged-proof");
    let cold = solvers();
    let warm = cold.clone().with_ledger(ledger.path());

    let failing = "fn bad(x: i32) -> i32
    requires x < 100
    ensures result == x + 1
{
    x
}
";
    let first = verify(failing, &warm).unwrap();
    assert_eq!(first.standing, Standing::Failed);

    let files = evidence_files(ledger.path());
    assert!(!files.is_empty());

    // Overwrite every ledger entry for `bad` with a forged `proved` payload.
    for file in &files {
        std::fs::write(file, "{\"proved\":null}").unwrap();
    }

    let after_forged = verify(failing, &warm).unwrap();
    assert_eq!(
        after_forged.standing,
        Standing::Failed,
        "forged ledger entry turned a failing contract into {:?}",
        after_forged.standing
    );
    assert!(
        after_forged.verdicts.iter().all(|v| !v.reused),
        "forged ledger entry must not be counted as reused"
    );
    assert_eq!(
        normalized_receipt(&after_forged, "case.accord"),
        normalized_receipt(&verify(failing, &cold).unwrap(), "case.accord")
    );
}

#[test]
fn copied_proved_entry_under_another_key_cannot_forge_proof() {
    let ledger = TempDir::new("swapped-key");
    let cold = solvers();
    let warm = cold.clone().with_ledger(ledger.path());

    let ok = "fn ok(x: i32) -> i32 ensures result == x { x }";
    let bad = "fn bad(x: i32) -> i32 requires x < 100 ensures result == x + 1 { x }";

    assert_eq!(verify(ok, &warm).unwrap().standing, Standing::Verified);
    let ok_files = evidence_files(ledger.path());
    assert!(!ok_files.is_empty());
    let ok_bytes = std::fs::read(&ok_files[0]).unwrap();

    let bad_ledger = TempDir::new("swapped-key-bad");
    let warm_bad = cold.clone().with_ledger(bad_ledger.path());
    assert_eq!(verify(bad, &warm_bad).unwrap().standing, Standing::Failed);
    let bad_files = evidence_files(bad_ledger.path());
    assert!(!bad_files.is_empty());

    // Plant the legitimately written `proved` entry from `ok` into `bad`'s key.
    for file in &bad_files {
        std::fs::write(file, &ok_bytes).unwrap();
    }

    let after = verify(bad, &warm_bad).unwrap();
    assert_eq!(
        after.standing,
        Standing::Failed,
        "swapping a valid proved entry into another key must not prove it"
    );
    assert!(after.verdicts.iter().all(|v| !v.reused));
    assert_eq!(
        normalized_receipt(&after, "case.accord"),
        normalized_receipt(&verify(bad, &cold).unwrap(), "case.accord")
    );
}

#[test]
fn ledger_copied_from_another_project_matches_empty_ledger() {
    let ledger_a = TempDir::new("other-proj-a");
    let ledger_b = TempDir::new("other-proj-b");
    let cold = solvers();
    let warm_a = cold.clone().with_ledger(ledger_a.path());

    let proj_a = "fn ok(x: i32) -> i32 ensures result == x { x }
fn bad(x: i32) -> i32 ensures result > 0 { x }
";
    let _ = verify(proj_a, &warm_a).unwrap();
    // Plant a forged entry inside proj_a's ledger as well.
    let proj_a_files = evidence_files(ledger_a.path());
    for file in &proj_a_files {
        let text = std::fs::read_to_string(file).unwrap();
        if text.contains("refuted") {
            std::fs::write(file, "{\"proved\":null}").unwrap();
        }
    }

    copy_dir_all(ledger_a.path(), ledger_b.path());
    let warm_b = cold.clone().with_ledger(ledger_b.path());
    let proj_b = "fn other(y: i32) -> i32 ensures result > 0 { y }
fn same_ok(z: i32) -> i32 ensures result == z { z }
";
    assert_matches_empty(proj_b, &warm_b, &cold, "ledger copied from another project");
}

// ---------------------------------------------------------------------------
// 6. Two definitions whose queries collide (#178)
// ---------------------------------------------------------------------------

#[test]
fn colliding_effectful_and_pure_queries_match_empty_ledger() {
    let independent = include_str!("../../../conformance/cases/runtime-wrapper-fault.accord");
    let bound = include_str!("../../../conformance/cases/runtime-wrapper-bound.accord");
    let pure = "fn one() -> u8 { 0 }
fn same() -> Bool ensures result { one() == one() }
";
    let cold = solvers();
    let cold_receipts: Vec<Value> = [independent, bound, pure]
        .iter()
        .map(|s| normalized_receipt(&verify(s, &cold).unwrap(), "case.accord"))
        .collect();

    for (idx, order) in [[0, 1, 2], [2, 1, 0], [1, 0, 2]].into_iter().enumerate() {
        let ledger = TempDir::new(&format!("collide-{idx}"));
        let warm = cold.clone().with_ledger(ledger.path());
        for &i in &order {
            let src = [independent, bound, pure][i];
            let report = verify(src, &warm).unwrap();
            assert_eq!(
                normalized_receipt(&report, "case.accord"),
                cold_receipts[i],
                "colliding query order {order:?} index {i} differed from empty ledger"
            );
        }
        // Second pass with fully warmed ledger.
        for &i in &order {
            let src = [independent, bound, pure][i];
            let report = verify(src, &warm).unwrap();
            assert_eq!(
                normalized_receipt(&report, "case.accord"),
                cold_receipts[i],
                "second pass order {order:?} index {i} differed from empty ledger"
            );
        }
    }
}

#[test]
fn blocked_spec_and_verified_definition_sharing_script_match_empty_ledger() {
    let ledger = TempDir::new("blocked-collision");
    let cold = solvers();
    let warm = cold.clone().with_ledger(ledger.path());

    // `good` is verified; `uses_bad_spec` has the same trivial postcondition
    // but calls an unverified spec function (out-of-bounds index is refuted),
    // so its obligation must be withheld as Blocked even when `good`'s proof
    // is in the ledger.
    let source = "spec fn bad_spec(items: List<i32>) -> i32 { items[0] }

fn good(x: List<i32>) -> List<i32>
    ensures result == x
{
    x
}

fn uses_bad_spec(x: List<i32>) -> List<i32>
    requires bad_spec(items: x) == bad_spec(items: x)
    ensures result == x
{
    x
}
";
    let first = verify(source, &warm).unwrap();
    assert_eq!(first.standing, Standing::Failed);
    assert!(
        first
            .verdicts
            .iter()
            .any(|v| v.function == "uses_bad_spec" && matches!(v.outcome, Outcome::Blocked))
    );
    assert_matches_empty(source, &warm, &cold, "blocked vs verified collision");
}

// ---------------------------------------------------------------------------
// A `fold`'s `until`, whose replay reads more than its script does
// ---------------------------------------------------------------------------

/// `name`, which starts a `fold` at `first`, with `limit` for its step, and
/// stops it at `until`.
fn stopping(name: &str, first: &str, limit: &str, until: &str) -> String {
    format!(
        "
fn {name}() -> Bool / {{ stdin }}
{{
    let first = Tally {{ n: {first} }}
    match fold chunk in stdin_chunks() from r = first: step(r: r, chunk: chunk, limit: {limit}) until {until} {{
        | Ended(last)                          => last.n == 0
        | Interrupted(state: last, message: _) => last.n == 0
    }}
}}
"
    )
}

/// Each step adds one, up to `limit`, which its contract doesn't say.
const COUNTING: &str = "runtime type Chunks
runtime fn stdin_chunks() -> Chunks / { stdin }

record Tally {
    n: i64,
}

fn step(r: Tally, chunk: Bytes, limit: i64) -> Tally
    requires 0 <= r.n and 0 <= limit
    ensures 0 <= result.n
{
    Tally { n: if r.n < limit { r.n + 1 } else { r.n } }
}
";

/// The outcomes of `name`'s obligation that a denominator isn't zero.
fn denominator<'a>(report: &'a Report, name: &str) -> &'a Outcome {
    let found: Vec<_> = report
        .verdicts
        .iter()
        .filter(|v| v.function == name && v.clause.contains("nonzero denominator"))
        .collect();
    let [verdict] = found[..] else {
        panic!("`{name}` divides once: {:?}", report.verdicts);
    };
    &verdict.outcome
}

/// Pairs of folds, as [`stopping`] takes them, that ask the solvers one
/// question about a step that gives 3: a run of the first `fold` gets there,
/// and none of the second does.
const REACHING: [[(&str, &str, &str); 2]; 3] = [
    [
        ("0", "9", "r.n == 9 or ratio(1, r.n - 3) == rat(5)"),
        ("0", "9", "r.n == 1 or ratio(1, r.n - 3) == rat(5)"),
    ],
    [
        ("0", "9", "ratio(1, r.n - 3) == rat(5)"),
        ("4", "9", "ratio(1, r.n - 3) == rat(5)"),
    ],
    [
        ("0", "9", "ratio(1, r.n - 3) == rat(5)"),
        ("0", "2", "ratio(1, r.n - 3) == rat(5)"),
    ],
];

#[test]
fn an_edit_to_a_folds_until_first_or_arguments_invalidates_its_replay() {
    for (case, [failing, safe]) in REACHING.into_iter().enumerate() {
        for order in [[failing, safe], [safe, failing]] {
            let dir = TempDir::new("until-edit");
            let warm = solvers().with_ledger(dir.path());
            for (first, limit, until) in order {
                let source = format!("{COUNTING}{}", stopping("held", first, limit, until));
                let report = verify(&source, &warm).expect("checked");
                let outcome = denominator(&report, "held");
                assert_eq!(
                    matches!(outcome, Outcome::Refuted { .. }),
                    (first, limit, until) == failing,
                    "case {case}, {first} {limit} {until}: {outcome:?}"
                );
                assert_matches_empty(&source, &warm, &solvers(), until);
            }
        }
    }
}

#[test]
fn two_folds_that_ask_the_solvers_one_question_keep_their_own_outcomes() {
    for (case, [failing, safe]) in REACHING.into_iter().enumerate() {
        for order in [
            [("fails", failing), ("holds", safe)],
            [("holds", safe), ("fails", failing)],
        ] {
            let mut source = COUNTING.to_string();
            for (name, (first, limit, until)) in order {
                source += &stopping(name, first, limit, until);
            }
            let dir = TempDir::new("until-twins");
            let warm = solvers().with_ledger(dir.path());
            for run in ["empty", "filled"] {
                let report = verify(&source, &warm).expect("checked");
                let (fails, holds) = (denominator(&report, "fails"), denominator(&report, "holds"));
                assert!(
                    matches!(fails, Outcome::Refuted { .. })
                        && matches!(holds, Outcome::WeakCallee { .. }),
                    "case {case}, {run} ledger: {fails:?}, {holds:?}"
                );
            }
            assert_matches_empty(&source, &warm, &solvers(), "two folds");
        }
    }
}

#[test]
fn an_edit_inside_a_nested_fold_invalidates_what_a_run_gave() {
    let nested = |until: &str| {
        format!(
            "{COUNTING}
fn inner(q: Tally, chunk: Bytes) -> Tally
{{
    Tally {{ n: 1 }}
}}

fn outer(r: Tally, chunk: Bytes, limit: i64) -> Tally / {{ stdin }}
    ensures 0 <= result.n
{{
    match fold piece in stdin_chunks() from q = r: inner(q: q, chunk: piece) until {until} {{
        | Ended(last)                          => Tally {{ n: 3 }}
        | Interrupted(state: last, message: _) => Tally {{ n: 0 }}
    }}
}}
{}",
            stopping("held", "0", "9", "ratio(1, r.n - 3) == rat(5)")
                .replace("step(r: r", "outer(r: r")
        )
    };
    let dir = TempDir::new("until-nested");
    let warm = solvers().with_ledger(dir.path());
    for until in ["q.n == 1", "q.n == 2"] {
        let source = nested(until);
        let report = verify(&source, &warm).expect("checked");
        let verdict = report
            .verdicts
            .iter()
            .find(|v| v.function == "held" && v.clause.contains("nonzero denominator"))
            .expect("`held` divides");
        assert!(
            matches!(verdict.outcome, Outcome::Refuted { .. }),
            "{until}: {:?}",
            verdict.outcome
        );
        assert!(!verdict.reused, "a run reads the inner `until`: {until}");
    }
}
