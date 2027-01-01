//! `accord build --target native`: each case in `conformance/native` is a
//! program, `main.accord`, built as a native executable in a temporary
//! folder. A case with an `unproved` file has an obligation that isn't
//! proved, so `accord build` refuses it; the unit tests in `native.rs`
//! build it without the proof. A case with a `refused` file must be
//! refused: `accord build`
//! exits 4, its standard error is that file's text, and nothing is written.
//! Any other case is built and run with no arguments, and must give the exit
//! code in `exit` and the standard output and standard error in `stdout` and
//! `stderr` (a missing file is empty). `accord run` must give the same, so
//! the native executable is compared with the interpreter.
//!
//! The executable needs clang, found as `accord build` finds it: named by
//! `ACCORD_CLANG` or on the `PATH`, within the LLVM range Accord supports.
//! Without one these tests say so and pass, except in CI (`CI` set), where
//! they fail.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn read(path: &Path) -> String {
    match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => panic!("{}: {error}", path.display()),
    }
}

fn text(bytes: Vec<u8>, what: &str) -> String {
    String::from_utf8(bytes).unwrap_or_else(|_| panic!("UTF-8 {what}"))
}

fn cases() -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/native");
    let mut cases: Vec<PathBuf> = fs::read_dir(&root)
        .expect("conformance/native exists")
        .map(|entry| entry.expect("readable entry").path())
        .filter(|path| path.is_dir() && !path.join("unproved").is_file())
        .collect();
    cases.sort();
    assert!(!cases.is_empty(), "no cases in conformance/native");
    cases
}

/// A fresh temporary folder holding a copy of `case`'s program, so the
/// ledger and the output land outside the repository.
fn folder_for(case: &Path, name: &str) -> PathBuf {
    let dir = fresh_folder(name);
    fs::copy(case.join("main.accord"), dir.join("main.accord")).expect("main.accord copied");
    dir
}

fn fresh_folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("accord-native-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a temporary folder");
    dir
}

fn accord(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_accord"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("accord runs")
}

fn build(dir: &Path) -> Output {
    accord(
        dir,
        &["build", "main.accord", "--target", "native", "--out", "bin"],
    )
}

/// Whether `output`, a build's, failed for want of a clang in range: then
/// outside CI the caller stops, having said why.
fn without_clang(output: &Output) -> bool {
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.code() != Some(4) || !stderr.contains("[ACC0017]") {
        return false;
    }
    assert!(
        std::env::var_os("CI").is_none(),
        "CI must have a clang in range: {stderr}"
    );
    eprintln!("native tests skipped: {stderr}");
    true
}

/// The first flag or metadata in `ir` that assumes a proof, outside its
/// comments and string constants, where the source's own words appear.
fn proof_flag(ir: &str) -> Option<&'static str> {
    ir.lines().find_map(|line| {
        let code = line.split(';').next().unwrap_or("");
        let code = match code.find("c\"") {
            Some(at) => &code[..at],
            None => code,
        };
        let words: Vec<&str> = code
            .split(|c: char| c.is_whitespace() || c == ',')
            .collect();
        ["nsw", "nuw", "unreachable"]
            .into_iter()
            .find(|flag| words.contains(flag))
            .or_else(|| code.contains("!range").then_some("!range"))
    })
}

#[test]
fn a_flag_that_assumes_a_proof_is_found_outside_comments_and_strings() {
    assert_eq!(proof_flag("  %x = add nsw i32 %a, %b"), Some("nsw"));
    assert_eq!(proof_flag("  unreachable"), Some("unreachable"));
    assert_eq!(
        proof_flag("  %v = load i8, ptr %p, !range !0"),
        Some("!range")
    );
    assert_eq!(proof_flag("; answer"), None);
    assert_eq!(
        proof_flag("@m = private constant [12 x i8] c\"nsw unreachable\""),
        None
    );
    assert_eq!(proof_flag("  %x = add i32 %a, %b"), None);
}

const EXE: &str = std::env::consts::EXE_SUFFIX;

#[test]
fn every_case_builds_and_runs_as_the_interpreter_runs_it() {
    for case in cases() {
        let name = case.file_name().expect("a name").to_string_lossy();
        let dir = folder_for(&case, &name);
        let built = build(&dir);
        if without_clang(&built) {
            return;
        }
        let stdout = text(built.stdout, "build output");
        let stderr = text(built.stderr, "build errors");
        let refused = case.join("refused");
        if refused.is_file() {
            assert_eq!(built.status.code(), Some(4), "{name}: refused; {stderr}");
            assert_eq!(stderr, read(&refused), "{name}: why it is refused");
            assert_eq!(stdout, "", "{name}: nothing written");
            assert!(!dir.join("bin").exists(), "{name}: no output folder");
            let _ = fs::remove_dir_all(&dir);
            continue;
        }
        assert_eq!(built.status.code(), Some(0), "{name}: built; {stderr}");
        let bin = Path::new("bin");
        let written: Vec<&str> = stdout.lines().collect();
        let expected = [
            bin.join(format!("main{EXE}")),
            bin.join("main.ll"),
            bin.join("main.receipt.json"),
        ];
        assert_eq!(
            written,
            expected
                .iter()
                .map(|path| path.to_str().expect("a UTF-8 path"))
                .collect::<Vec<_>>(),
            "{name}: the paths written"
        );
        let ir = read(&dir.join("bin/main.ll"));
        if let Some(flag) = proof_flag(&ir) {
            panic!("{name}: the IR relies on a proof through `{flag}`");
        }
        assert!(
            ir.contains("declare void @accord_stop(ptr, i64) cold noreturn\n"),
            "{name}: the IR declares the runtime's stop as one that never returns"
        );
        let native = Command::new(dir.join("bin").join(format!("main{EXE}")))
            .current_dir(&dir)
            .output()
            .expect("the executable runs");
        let interpreted = accord(&dir, &["run", "main.accord"]);
        let want = (
            Some(
                read(&case.join("exit"))
                    .trim()
                    .parse::<i32>()
                    .unwrap_or_else(|_| panic!("{name}: `exit` holds a number")),
            ),
            read(&case.join("stdout")),
            read(&case.join("stderr")),
        );
        for (executor, output) in [("native", native), ("accord run", interpreted)] {
            let got = (
                output.status.code(),
                text(output.stdout, "output"),
                text(output.stderr, "errors"),
            );
            assert_eq!(got, want, "{name} ({executor}): exit, stdout, stderr");
        }
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn native_receipt_preserves_both_vacuity_warnings() {
    let dir = fresh_folder("vacuity");
    fs::write(
        dir.join("main.accord"),
        "fn impossible(n: i32) -> i32 requires n > 0 requires n < 0 ensures result == 7 { n }
fn idle(n: i32) -> i32 requires n > 0 ensures n == 0 implies result != n { n }
fn main(args: List<Text>) -> i32 { 0 }",
    )
    .unwrap();
    let built = build(&dir);
    if without_clang(&built) {
        fs::remove_dir_all(dir).unwrap();
        return;
    }
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let receipt: serde_json::Value =
        serde_json::from_str(&read(&dir.join("bin/main.receipt.json"))).expect("JSON");
    for code in ["ACC0019", "ACC0020"] {
        assert!(
            receipt["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == code),
            "{code}: {}",
            receipt["diagnostics"]
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_receipt_records_the_clang_that_built_the_executable() {
    let case = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/native/zero");
    let dir = folder_for(&case, "receipt");
    let built = build(&dir);
    if without_clang(&built) {
        return;
    }
    assert_eq!(
        built.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let receipt: serde_json::Value =
        serde_json::from_str(&read(&dir.join("bin/main.receipt.json"))).expect("JSON");
    assert_eq!(receipt["receipt"], 19);
    // The check's record, as `accord check --json` gives it: `main` has no
    // obligation, so nothing is proved of it.
    assert_eq!(receipt["standing"], "unverified");
    assert_eq!(receipt["definitions"][0]["name"], "main");
    let native = &receipt["native"];
    assert_eq!(native["executable"], format!("main{EXE}"));
    assert_eq!(native["ir"], "main.ll");
    assert_eq!(native["equivalence"], "tested");
    let version = native["clang"].as_str().expect("clang's version");
    let major: u32 = version
        .split('.')
        .next()
        .and_then(|major| major.parse().ok())
        .unwrap_or_else(|| panic!("a version: {version}"));
    assert!((20..=23).contains(&major), "{version}");
    assert_eq!(
        native["trusted"],
        serde_json::json!(["ir_generator", "clang", "native_runtime"])
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_receipt_says_main_trusts_the_runtime_functions_and_the_fold_it_runs() {
    let case =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/run/fold-observer");
    let dir = folder_for(&case, "runtime-trusted");
    let built = build(&dir);
    if without_clang(&built) {
        return;
    }
    assert_eq!(
        built.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let receipt: serde_json::Value =
        serde_json::from_str(&read(&dir.join("bin/main.receipt.json"))).expect("JSON");
    let main = receipt["definitions"]
        .as_array()
        .expect("definitions")
        .iter()
        .find(|d| d["name"] == "main")
        .expect("main's record");
    let kinds: Vec<&str> = main["not_proved"]
        .as_array()
        .expect("what isn't proved")
        .iter()
        .filter_map(|limit| limit["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"runtime_trusted"), "{kinds:?}");
    assert!(kinds.contains(&"fold_trusted"), "{kinds:?}");
    let _ = fs::remove_dir_all(&dir);
}

/// A `fold` holds one chunk at a time, so its memory stays flat however
/// long its input: `wc -c`, built natively, counts 512 MiB of standard
/// input with its address space limited to 64 MiB. The limit is Linux's
/// `ulimit -v`, which macOS doesn't enforce and Windows doesn't have.
#[cfg(target_os = "linux")]
#[test]
fn a_fold_reads_more_input_than_its_memory_holds() {
    use std::io::Write;
    use std::process::Stdio;

    const MIB: usize = 1 << 20;
    let case = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/run/wc-bytes");
    let dir = folder_for(&case, "flat");
    let built = build(&dir);
    if without_clang(&built) {
        return;
    }
    assert_eq!(
        built.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let mut child = Command::new("sh")
        .arg("-c")
        .arg("ulimit -v 65536 && exec \"$0\" -c")
        .arg(dir.join("bin/main"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("sh runs");
    let mut stdin = child.stdin.take().expect("a pipe");
    let writer = std::thread::spawn(move || {
        let block = vec![b'x'; MIB];
        for _ in 0..512 {
            if stdin.write_all(&block).is_err() {
                break;
            }
        }
    });
    let output = child.wait_with_output().expect("the executable runs");
    writer.join().expect("the input is written");
    assert_eq!(
        (
            output.status.code(),
            text(output.stdout, "output"),
            text(output.stderr, "errors")
        ),
        (Some(0), format!("{}\n", 512 * MIB), String::new())
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Exercise the real optimizer, including the two full-size Experiment B
/// cases. The frozen large outputs run on every CI job. Set ACCORD_WC_ORACLE
/// to a release CLI to also interpret all 128 MiB (several CPU hours).
#[test]
fn proved_byte_fold_matches_checked_native_and_interpreter() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/programs/wc");
    let dir = std::env::temp_dir().join(format!("accord-fold-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let cli = env!("CARGO_BIN_EXE_accord");
    let mut variants = vec![];
    for (name, mode) in [
        ("checked", Some("0")),
        ("scalar", Some("scalar")),
        ("fused", None),
    ] {
        let mut cmd = Command::new(cli);
        cmd.env_remove("ACCORD_OPT_PROOFS")
            .env_remove("ACCORD_BACKEND");
        if let Some(mode) = mode {
            cmd.env("ACCORD_OPT_PROOFS", mode);
        }
        let output = cmd
            .current_dir(&dir)
            .arg("build")
            .arg(&root)
            .args(["--target", "native", "--out", name])
            .output()
            .unwrap();
        if without_clang(&output) {
            return;
        }
        assert!(output.status.success(), "{output:?}");
        let ir = read(&dir.join(name).join("wc.ll"));
        let scan = ir
            .split_once("; scan\n")
            .unwrap()
            .1
            .split_once("\n}")
            .unwrap()
            .0;
        assert_eq!(proof_flag(&ir), None);
        assert_eq!(scan.contains("with.overflow"), name == "checked");
        assert_eq!(
            scan.contains("ascii.fold:"),
            name == "fused" && cfg!(target_endian = "little")
        );
        assert!(scan.contains("@accord.depth"));
        assert_eq!(
            scan.matches("call void @accord_stop").count(),
            if name == "checked" { 3 } else { 1 }
        );
        variants.push(
            dir.join(name)
                .join(format!("wc{}", std::env::consts::EXE_SUFFIX)),
        );
    }
    let mut edges: Vec<u8> = (0..128).collect();
    edges.extend_from_slice(b"\xff\xc0\x80\xed\xa0\x80");
    edges.extend_from_slice("\u{3000}abc\u{a0}\u{1f642}\n".as_bytes());
    edges.extend_from_slice(b"\xe2\x80");
    fs::write(dir.join("edges.txt"), edges).unwrap();
    let mut boundary = vec![b'a'; 65535];
    boundary.extend_from_slice("\u{1f642}\u{3000}tail\n".as_bytes());
    fs::write(dir.join("boundary.txt"), boundary).unwrap();
    let mut pattern = b"Accord counts words and columns\twith ASCII text. ".repeat(20);
    pattern.extend_from_slice(
        "caf\u{e9}\u{a0}\u{3b4}\u{3bf}\u{3ba}\u{3b9}\u{3bc}\u{3ae}\u{3000}\u{754c}\u{1f642}\r\n"
            .as_bytes(),
    );
    let size = 64 * 1024 * 1024;
    fs::write(
        dir.join("64m.txt"),
        &pattern.repeat(size / pattern.len() + 1)[..size],
    )
    .unwrap();
    let oracle = std::env::var_os("ACCORD_WC_ORACLE");
    for (flag, file, expected) in [
        ("-lwcm", "edges.txt", "  2   6 135 149 edges.txt\n"),
        ("-L", "edges.txt", "103 edges.txt\n"),
        (
            "-lwcm",
            "boundary.txt",
            "    1     2 65542 65547 boundary.txt\n",
        ),
        (
            "-lwcm",
            "64m.txt",
            "   66378 10819729 66113194 67108864 64m.txt\n",
        ),
        ("-L", "64m.txt", "1130 64m.txt\n"),
    ] {
        let compare = |cmd: &mut Command| {
            let out = cmd
                .current_dir(&dir)
                .env("LC_ALL", "C.UTF-8")
                .env_remove("POSIXLY_CORRECT")
                .args([flag, file])
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(0), "{cmd:?} {out:?}");
            assert!(out.stderr.is_empty(), "{cmd:?} {out:?}");
            assert_eq!(out.stdout, expected.as_bytes(), "{cmd:?}");
        };
        for exe in &variants {
            compare(&mut Command::new(exe));
        }
        if file != "64m.txt" || oracle.is_some() {
            compare(
                Command::new(oracle.as_deref().unwrap_or(cli.as_ref()))
                    .arg("run")
                    .arg(&root),
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
