//! `accord run`: each case in `conformance/run` is a program, `main.accord`,
//! with the arguments it is given (`args`, one per line) and its standard
//! input (`stdin`, empty when missing), run in a folder that holds the files
//! in its `files` folder, and the exit code
//! (`exit`), standard output (`stdout`) and standard error (`stderr`) it
//! must give; a missing `stdout` or `stderr` must be empty.
//!
//! Each case is also built as TypeScript with `accord build`, and when it is
//! written, its `accord-main.ts` runs in Node on the same input and must
//! give the same exit code and standard output. Its standard error must be
//! the same too, except where `accord run` reports why it stopped
//! (`main.accord: …`): there the module must exit 4 and say why in its own
//! words. A program `accord build` refuses must be one `accord run` rejects
//! too. When `ACCORD_TSC` names a TypeScript compiler, every module written
//! is typechecked under `scripts/typecheck`'s settings.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn read(path: &Path) -> String {
    match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => panic!("{}: {error}", path.display()),
    }
}

/// Runs `command` in `dir` with `input` on its standard input.
fn run_with(mut command: Command, dir: &Path, input: &str) -> Output {
    let mut child = command
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the command runs");
    let mut stdin = child.stdin.take().expect("a piped standard input");
    // A program may stop before it reads all of it.
    let _ = stdin.write_all(input.as_bytes());
    drop(stdin);
    child.wait_with_output().expect("the run ends")
}

fn text(bytes: Vec<u8>, what: &str) -> String {
    String::from_utf8(bytes).unwrap_or_else(|_| panic!("UTF-8 {what}"))
}

/// What a case must give.
struct Expected {
    exit: i32,
    stdout: String,
    stderr: String,
}

/// Builds the case in `dir` as TypeScript and, when it is written, runs it
/// in Node and compares what it gives with `want`.
fn check_typescript(name: &str, dir: &Path, args: &[&str], input: &str, want: &Expected) {
    let built = Command::new(env!("CARGO_BIN_EXE_accord"))
        .current_dir(dir)
        .args(["build", "main.accord", "--out", "ts"])
        .output()
        .expect("accord build runs");
    let out = dir.join("ts");
    if !out.join("accord-main.ts").is_file() {
        let stderr = text(built.stderr, "build errors");
        // Not proved, or rejected: `accord run` didn't run it either.
        assert!(
            want.stderr.contains("[ACC") || want.stderr.contains(": not run:"),
            "{name}: `accord build` wrote no program, though `accord run` ran it: {stderr}"
        );
        return;
    }
    fs::write(out.join("package.json"), "{\"type\":\"module\"}\n").expect("written");
    let node = std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".to_string());
    let mut command = Command::new(&node);
    command
        .arg("--experimental-strip-types")
        .arg("--disable-warning=ExperimentalWarning")
        .arg(out.join("accord-main.ts"))
        .args(args);
    let output = run_with(command, dir, input);
    let stdout = text(output.stdout, "output");
    let stderr = text(output.stderr, "errors");
    if want.stderr.starts_with("main.accord: ") {
        assert_eq!(
            output.status.code(),
            Some(4),
            "{name} in Node: exit code; stderr: {stderr}"
        );
        assert!(!stderr.is_empty(), "{name} in Node: says why it stopped");
    } else {
        assert_eq!(
            output.status.code(),
            Some(want.exit),
            "{name} in Node: exit code; stderr: {stderr}"
        );
        assert_eq!(stderr, want.stderr, "{name} in Node: stderr");
    }
    assert_eq!(stdout, want.stdout, "{name} in Node: stdout");
    if let Ok(tsc) = std::env::var("ACCORD_TSC") {
        let settings =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/typecheck/tsconfig.json");
        let config = format!(
            "{{\"extends\": {:?}, \"include\": [\"*.ts\"]}}",
            settings.display().to_string()
        );
        fs::write(out.join("tsconfig.json"), config).expect("written");
        let checked = Command::new(&tsc)
            .arg("-p")
            .arg(out.join("tsconfig.json"))
            .output()
            .unwrap_or_else(|error| panic!("`{tsc}` runs: {error}"));
        assert!(
            checked.status.success(),
            "{name}: the modules don't typecheck:\n{}",
            String::from_utf8_lossy(&checked.stdout)
        );
    }
}

#[test]
fn every_case_runs_as_expected() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/run");
    let mut cases: Vec<PathBuf> = fs::read_dir(&root)
        .expect("conformance/run exists")
        .map(|entry| entry.expect("readable entry").path())
        .filter(|path| path.is_dir())
        .collect();
    cases.sort();
    assert!(!cases.is_empty(), "no run cases found");
    let mut in_node = 0;
    for case in cases {
        let name = case.file_name().expect("a name").to_string_lossy();
        // A copy, so the ledger a run keeps lands outside the repository.
        let dir = std::env::temp_dir().join(format!("accord-run-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a temporary folder");
        fs::copy(case.join("main.accord"), dir.join("main.accord")).expect("main.accord copied");
        if let Ok(files) = fs::read_dir(case.join("files")) {
            for file in files {
                let file = file.expect("readable entry").path();
                let name = file.file_name().expect("a name");
                fs::copy(&file, dir.join(name)).expect("a case's file copied");
            }
        }
        let args = read(&case.join("args"));
        let args: Vec<&str> = args.lines().collect();
        let input = read(&case.join("stdin"));
        let mut command = Command::new(env!("CARGO_BIN_EXE_accord"));
        command.arg("run").arg("main.accord").args(&args);
        let output = run_with(command, &dir, &input);
        let stdout = text(output.stdout, "output");
        let stderr = text(output.stderr, "errors");
        let want = Expected {
            exit: read(&case.join("exit"))
                .trim()
                .parse()
                .unwrap_or_else(|_| panic!("{name}: `exit` holds a number")),
            stdout: read(&case.join("stdout")),
            stderr: read(&case.join("stderr")),
        };
        assert_eq!(
            output.status.code(),
            Some(want.exit),
            "{name}: exit code; stderr: {stderr}"
        );
        assert_eq!(stdout, want.stdout, "{name}: stdout");
        assert_eq!(stderr, want.stderr, "{name}: stderr");
        check_typescript(&name, &dir, &args, &input, &want);
        if dir.join("ts").join("accord-main.ts").is_file() {
            in_node += 1;
        }
        let _ = fs::remove_dir_all(&dir);
    }
    assert!(in_node > 0, "no case ran in Node");
}
