//! `accord run`: each case in `conformance/run` is a program, `main.accord`,
//! with the arguments it is given (`args`, one per line), its standard
//! input (`stdin`, empty when missing) and the environment variables it sees
//! (`env`, one `NAME=value` per line), run in a folder that holds the files
//! in its `files` folder, and the exit code
//! (`exit`), standard output (`stdout`) and standard error (`stderr`) it
//! must give; a missing `stdout` or `stderr` must be empty. `stdin.bin` and
//! `stdout.bin`, in place of `stdin` and `stdout`, hold bytes that Git keeps
//! as they are, for a case whose input or output isn't text.
//!
//! Each case is also built as TypeScript with `accord build`, and when it is
//! written, its `accord-main.ts` runs in Node on the same input and must
//! give the same exit code and standard output. Its standard error must be
//! the same too, except where `accord run` reports why it stopped
//! (`main.accord: …`): there the module must exit 4 and say why in its own
//! words. A program `accord build` refuses must be one `accord run` rejects
//! too. When `ACCORD_TSC` names a TypeScript compiler, every module written
//! is typechecked under `scripts/typecheck`'s settings.
//!
//! Each case is also built as a native executable, which must give the same
//! exit code, standard output and standard error, stops included. Native
//! code may refuse only a program `accord run` rejects too, or one whose
//! `native-refused` holds the build's standard error, for what native code
//! doesn't build yet.
//!
//! Each case in `conformance/wc` is laid out the same way, without a
//! program: it runs the `wc` port in `conformance/programs/wc`, under
//! `accord run`, in Node and natively, with `LC_ALL=C.UTF-8` unless its `env` names
//! `LC_ALL`.
//!
//! The variables that choose a locale or POSIX behavior (`LANG`, `LC_ALL`,
//! `LC_CTYPE` and `POSIXLY_CORRECT`) are removed from every run's
//! environment before a case's own are set, so no case depends on the
//! machine running it.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

mod parallel;

fn read(path: &Path) -> String {
    match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => panic!("{}: {error}", path.display()),
    }
}

/// The bytes of `case`'s `<name>.bin`, or else of its text file `name`; empty
/// when it has neither.
fn read_bytes(case: &Path, name: &str) -> Vec<u8> {
    let (raw, plain) = (case.join(format!("{name}.bin")), case.join(name));
    match fs::read(&raw) {
        Ok(bytes) => {
            assert!(
                !plain.exists(),
                "{}: holds both `{name}` and `{name}.bin`",
                case.display()
            );
            bytes
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => read(&plain).into_bytes(),
        Err(error) => panic!("{}: {error}", raw.display()),
    }
}

/// The variables a run sees only when its case sets them.
const MACHINE_VARIABLES: [&str; 4] = ["LANG", "LC_ALL", "LC_CTYPE", "POSIXLY_CORRECT"];

/// A case's input: its arguments, its standard input and its environment.
struct Input {
    args: Vec<String>,
    stdin: Vec<u8>,
    env: Vec<(String, String)>,
}

impl Input {
    /// `case`'s input, with `defaults` for the variables its `env` doesn't
    /// name.
    fn of(case: &Path, defaults: &[(&str, &str)]) -> Self {
        let mut env: Vec<(String, String)> = read(&case.join("env"))
            .lines()
            .map(|line| {
                let (name, value) = line
                    .split_once('=')
                    .unwrap_or_else(|| panic!("{}: `env` holds NAME=value", case.display()));
                (name.to_string(), value.to_string())
            })
            .collect();
        for (name, value) in defaults {
            if !env.iter().any(|(set, _)| set == name) {
                env.push(((*name).to_string(), (*value).to_string()));
            }
        }
        Self {
            args: read(&case.join("args"))
                .lines()
                .map(str::to_string)
                .collect(),
            stdin: read_bytes(case, "stdin"),
            env,
        }
    }
}

/// Runs `command` in `dir` with `input`'s environment and standard input,
/// which a thread writes while this one reads the output: a program that
/// writes as it reads would otherwise stop once both pipes are full.
fn run_with(mut command: Command, dir: &Path, input: &Input) -> Output {
    for name in MACHINE_VARIABLES {
        command.env_remove(name);
    }
    command.envs(input.env.iter().map(|(name, value)| (name, value)));
    let mut child = command
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the command runs");
    let mut stdin = child.stdin.take().expect("a piped standard input");
    std::thread::scope(|scope| {
        scope.spawn(move || {
            // A program may stop before it reads all of it.
            let _ = stdin.write_all(&input.stdin);
        });
        child.wait_with_output().expect("the run ends")
    })
}

fn text(bytes: Vec<u8>, what: &str) -> String {
    String::from_utf8(bytes).unwrap_or_else(|_| panic!("UTF-8 {what}"))
}

/// `bytes` as a failure shows them: as text when they are, else escaped, and
/// cut short when they are many.
fn shown(bytes: &[u8]) -> String {
    const MOST: usize = 4096;
    let start = &bytes[..bytes.len().min(MOST)];
    let start = match std::str::from_utf8(bytes) {
        Ok(_) => format!("{:?}", String::from_utf8_lossy(start)),
        Err(_) => format!("b\"{}\"", start.escape_ascii()),
    };
    if bytes.len() > MOST {
        format!("{start}... ({} bytes)", bytes.len())
    } else {
        start
    }
}

/// Asserts that `what` wrote `want` to standard output.
fn assert_stdout(got: &[u8], want: &[u8], what: &str) {
    let same = got.iter().zip(want).take_while(|(a, b)| a == b).count();
    assert!(
        got == want,
        "{what}: stdout differs after {same} bytes\n  gave: {}\n  want: {}",
        shown(got),
        shown(want)
    );
}

/// What a case must give.
struct Expected {
    exit: i32,
    stdout: Vec<u8>,
    stderr: String,
}

impl Expected {
    fn of(case: &Path, name: &str) -> Self {
        Self {
            exit: read(&case.join("exit"))
                .trim()
                .parse()
                .unwrap_or_else(|_| panic!("{name}: `exit` holds a number")),
            stdout: read_bytes(case, "stdout"),
            stderr: read(&case.join("stderr")),
        }
    }
}

/// The case folders in `conformance/<kind>`, sorted.
fn cases(kind: &str) -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../conformance")
        .join(kind);
    let mut cases: Vec<PathBuf> = fs::read_dir(&root)
        .unwrap_or_else(|_| panic!("conformance/{kind} exists"))
        .map(|entry| entry.expect("readable entry").path())
        .filter(|path| path.is_dir())
        .collect();
    cases.sort();
    assert!(!cases.is_empty(), "no cases in conformance/{kind}");
    cases
}

/// A fresh temporary folder named for `what`, holding the files in `case`'s
/// `files` folder. Tests in this file run at once and share a process id, so
/// each prefixes `what` with its own kind: `run/wc-file` and `wc/file` must
/// not land in the same folder.
fn folder_for(case: &Path, what: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("accord-run-{}-{what}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a temporary folder");
    if let Ok(files) = fs::read_dir(case.join("files")) {
        for file in files {
            let file = file.expect("readable entry").path();
            let name = file.file_name().expect("a name");
            fs::copy(&file, dir.join(name)).expect("a case's file copied");
        }
    }
    dir
}

/// Runs `module`, an `accord-main.ts`, in Node in `dir`.
fn node(module: &Path, dir: &Path, input: &Input) -> Output {
    let node = std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".to_string());
    let mut command = Command::new(&node);
    command
        .arg("--experimental-strip-types")
        .arg("--disable-warning=ExperimentalWarning")
        .arg(module)
        .args(&input.args);
    run_with(command, dir, input)
}

/// Typechecks the modules in `out` when `ACCORD_TSC` names a compiler.
fn typecheck(name: &str, out: &Path) {
    let Ok(tsc) = std::env::var("ACCORD_TSC") else {
        return;
    };
    let settings =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/typecheck/tsconfig.json");
    let config = format!(
        "{{\"extends\": {:?}, \"include\": [\"**/*.ts\"]}}",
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

#[test]
fn qualified_packages_export_only_checked_functions() {
    let case =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/packages/qualified/main");
    let out = folder_for(&case, "qualified");
    let built = Command::new(env!("CARGO_BIN_EXE_accord"))
        .arg("build")
        .arg(&case)
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    fs::write(out.join("package.json"), "{\"type\":\"module\"}\n").expect("written");
    typecheck("qualified", &out);
    let ran = Command::new(std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".into()))
        .current_dir(&out)
        .args([
            "--experimental-strip-types",
            "--input-type=module",
            "-e",
            r#"
            import assert from "node:assert/strict";
            import * as main from "./same.ts";
            import * as geo from "./geo/same.ts";
            import * as base from "./base/same.ts";
            assert.deepEqual(Object.keys(main), ["quadruple"]);
            assert.deepEqual(Object.keys(geo), ["double", "point"]);
            assert.deepEqual(Object.keys(base), ["same"]);
            assert.equal(main.quadruple(50), 200);
            assert.equal(geo.double(100), 200);
            assert.throws(() => geo.double(101), RangeError);
            assert.throws(() => geo.double("1"), TypeError);
            const p = { side: "left", x: 42 };
            assert.deepEqual(geo.point(p), p);
            assert.throws(() => geo.point({ ...p, side: "bad" }), TypeError);
        "#,
        ])
        .output()
        .unwrap();
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    fs::remove_dir_all(out).unwrap();
}

/// Builds the case in `dir` as TypeScript and, when it is written, runs it
/// in Node and compares what it gives with `want`.
fn check_typescript(name: &str, dir: &Path, input: &Input, want: &Expected) {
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
    let output = node(&out.join("accord-main.ts"), dir, input);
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
    assert_stdout(&output.stdout, &want.stdout, &format!("{name} in Node"));
    typecheck(name, &out);
}

/// Only a missing or unsupported clang outside CI may skip a runnable program.
fn build_native(source: &Path, out: &Path, runnable: bool) -> Option<PathBuf> {
    let built = Command::new(env!("CARGO_BIN_EXE_accord"))
        .arg("build")
        .arg(source)
        .args(["--target", "native", "--out"])
        .arg(out)
        .output()
        .expect("accord build runs");
    let stderr = text(built.stderr, "build errors");
    if built.status.code() == Some(4) && stderr.contains("[ACC0017]") {
        assert!(
            std::env::var_os("CI").is_none(),
            "CI must have a clang in range: {stderr}"
        );
        eprintln!("{}: not built natively: {stderr}", source.display());
        return None;
    }
    let executable = out
        .join(source.file_stem().expect("a name"))
        .with_extension(std::env::consts::EXE_EXTENSION);
    if !runnable && !executable.is_file() {
        return None;
    }
    assert!(
        built.status.success() && executable.is_file(),
        "{}: native build failed ({}): {stderr}",
        source.display(),
        built.status
    );
    Some(executable)
}

fn check_native(name: &str, dir: &Path, input: &Input, want: &Expected) -> bool {
    let runnable = !want.stderr.contains("[ACC") && !want.stderr.contains(": not run:");
    let Some(executable) = build_native(&dir.join("main.accord"), &dir.join("bin"), runnable)
    else {
        return false;
    };
    let mut command = Command::new(&executable);
    command.args(&input.args);
    let output = run_with(command, dir, input);
    if let Some(wrong) = difference(output, want) {
        panic!("{name} (native): {wrong}");
    }
    true
}

/// A native build of the case in `dir`, which must be refused with `want`
/// and write nothing.
fn check_native_refusal(name: &str, dir: &Path, want: &str) {
    let built = Command::new(env!("CARGO_BIN_EXE_accord"))
        .current_dir(dir)
        .args(["build", "main.accord", "--target", "native", "--out", "bin"])
        .output()
        .expect("accord build runs");
    let stderr = text(built.stderr, "build errors");
    assert_eq!(built.status.code(), Some(4), "{name} (native): refused");
    assert_eq!(stderr, want, "{name} (native): why it is refused");
    assert!(!dir.join("bin").exists(), "{name} (native): wrote nothing");
}

#[test]
fn every_case_runs_as_expected() {
    let ran = parallel::in_parallel(&cases("run"), |case| {
        let name = case.file_name().expect("a name").to_string_lossy();
        // A copy, so the ledger a run keeps lands outside the repository.
        let dir = folder_for(case, &format!("run-{name}"));
        fs::copy(case.join("main.accord"), dir.join("main.accord")).expect("main.accord copied");
        let input = Input::of(case, &[]);
        let mut command = Command::new(env!("CARGO_BIN_EXE_accord"));
        command.arg("run").arg("main.accord").args(&input.args);
        let output = run_with(command, &dir, &input);
        let stderr = text(output.stderr, "errors");
        let want = Expected::of(case, &name);
        assert_eq!(
            output.status.code(),
            Some(want.exit),
            "{name}: exit code; stderr: {stderr}"
        );
        assert_stdout(&output.stdout, &want.stdout, &name);
        assert_eq!(stderr, want.stderr, "{name}: stderr");
        check_typescript(&name, &dir, &input, &want);
        let in_node = dir.join("ts").join("accord-main.ts").is_file();
        let refused = case.join("native-refused");
        let native = if refused.is_file() {
            check_native_refusal(&name, &dir, &read(&refused));
            false
        } else {
            check_native(&name, &dir, &input, &want)
        };
        let _ = fs::remove_dir_all(&dir);
        (in_node, native)
    });
    assert!(
        ran.iter().any(|&(in_node, _)| in_node),
        "no case ran in Node"
    );
    let native = ran.iter().filter(|&&(_, native)| native).count();
    eprintln!("{native} cases ran natively");
}

#[test]
fn whole_values_and_child_processes() {
    let dir = folder_for(Path::new("os-runtime"), "os-runtime");
    let input = Input {
        args: vec![std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".into())],
        stdin: Vec::new(),
        env: vec![],
    };
    let want = Expected {
        exit: 0,
        stdout: "ok".into(),
        stderr: String::new(),
    };
    let source = dir.join("main.accord");
    fs::write(&source, include_str!("os-runtime.accord")).unwrap();
    fs::write(
        dir.join("child.cjs"),
        r#"
const fs = require("node:fs");
const arg = process.argv[2];
if (arg === "hang") {
  fs.writeFileSync("pid", String(process.pid));
  setInterval(() => {}, 1000);
} else if (arg === "check") {
  try { process.kill(Number(fs.readFileSync("pid")), 0); process.exit(9); }
  catch (error) { if (error.code !== "ESRCH") throw error; }
} else if (arg === "large") {
  process.stderr.write(Buffer.alloc(16 * 1024 * 1024 + 1));
} else if (arg === "bad") {
  process.stdout.write(Buffer.from([255]));
} else {
  if (process.argv[3] !== "a & b") process.exit(8);
  process.stdout.write("out");
  process.stderr.write("err");
  process.exitCode = Number(arg);
}
"#,
    )
    .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_accord"));
    command.args(["run", "main.accord"]).args(&input.args);
    let output = run_with(command, &dir, &input);
    assert_eq!(difference(output, &want), None);
    assert_eq!(fs::read(dir.join("bytes")).unwrap(), [0, 255, 10]);
    fs::remove_file(dir.join("bytes")).unwrap();
    fs::remove_file(dir.join("pid")).unwrap();
    check_typescript("os-runtime", &dir, &input, &want);
    assert_eq!(fs::read(dir.join("bytes")).unwrap(), [0, 255, 10]);
    fs::remove_file(dir.join("bytes")).unwrap();
    fs::remove_file(dir.join("pid")).unwrap();
    if check_native("os-runtime", &dir, &input, &want) {
        assert_eq!(fs::read(dir.join("bytes")).unwrap(), [0, 255, 10]);
    }
    fs::remove_dir_all(dir).unwrap();
}

/// What `output` gave that `want` doesn't, if anything.
fn difference(output: Output, want: &Expected) -> Option<String> {
    let stderr = text(output.stderr, "errors");
    let got = (output.status.code(), &output.stdout, &stderr);
    let wanted = (Some(want.exit), &want.stdout, &want.stderr);
    (got != wanted).then(|| {
        let [got, wanted] = [got, wanted]
            .map(|(exit, stdout, stderr)| format!("({exit:?}, {}, {stderr:?})", shown(stdout)));
        format!("gave {got}, want {wanted}")
    })
}

#[test]
fn the_wc_port_gives_what_wc_gives() {
    let from = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance");
    // One copy for every case, so its ledger lands outside the repository
    // and the first run's proofs serve the rest.
    let dir = std::env::temp_dir().join(format!("accord-wc-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    // The copies keep their places in conformance, since the program's
    // accord.toml names the widths package by a relative path.
    for folder in ["programs/wc", "packages/wc-data/widths"] {
        let to = dir.join(folder);
        fs::create_dir_all(&to).expect("a temporary folder");
        for entry in fs::read_dir(from.join(folder)).expect("a package") {
            let file = entry.expect("readable entry").path();
            if file
                .extension()
                .is_some_and(|ext| ext == "accord" || ext == "toml")
            {
                fs::copy(&file, to.join(file.file_name().expect("a name"))).expect("copied");
            }
        }
    }
    let program = dir.join("programs/wc");
    let out = program.join("ts");
    let built = Command::new(env!("CARGO_BIN_EXE_accord"))
        .arg("build")
        .arg(&program)
        .arg("--out")
        .arg(&out)
        .output()
        .expect("accord build runs");
    assert!(
        out.join("accord-main.ts").is_file(),
        "the wc port builds: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    fs::write(out.join("package.json"), "{\"type\":\"module\"}\n").expect("written");
    typecheck("wc", &out);
    let native = build_native(&program, &program.join("bin"), true);
    let mut failures = Vec::new();
    for case in cases("wc") {
        let name = case.file_name().expect("a name").to_string_lossy();
        let dir = folder_for(&case, &format!("wc-{name}"));
        let input = Input::of(&case, &[("LC_ALL", "C.UTF-8")]);
        let want = Expected::of(&case, &name);
        let mut command = Command::new(env!("CARGO_BIN_EXE_accord"));
        command.arg("run").arg(&program).args(&input.args);
        if let Some(wrong) = difference(run_with(command, &dir, &input), &want) {
            failures.push(format!("{name}: {wrong}"));
        }
        let in_node = node(&out.join("accord-main.ts"), &dir, &input);
        if let Some(wrong) = difference(in_node, &want) {
            failures.push(format!("{name} in Node: {wrong}"));
        }
        if let Some(executable) = &native {
            let mut command = Command::new(executable);
            command.args(&input.args);
            if let Some(wrong) = difference(run_with(command, &dir, &input), &want) {
                failures.push(format!("{name} natively: {wrong}"));
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }
    let _ = fs::remove_dir_all(&dir);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
