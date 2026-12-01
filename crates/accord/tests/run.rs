//! `accord run`: each case in `conformance/run` is a program, `main.accord`,
//! with the arguments it is given (`args`, one per line) and its standard
//! input (`stdin`, empty when missing), run in a folder that holds the files
//! in its `files` folder, and the exit code
//! (`exit`), standard output (`stdout`) and standard error (`stderr`) it
//! must give; a missing `stdout` or `stderr` must be empty.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn read(path: &Path) -> String {
    match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => panic!("{}: {error}", path.display()),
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
        let mut child = Command::new(env!("CARGO_BIN_EXE_accord"))
            .current_dir(&dir)
            .arg("run")
            .arg("main.accord")
            .args(args.lines())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the accord binary runs");
        let input = read(&case.join("stdin"));
        let mut stdin = child.stdin.take().expect("a piped standard input");
        // A program may stop before it reads all of it.
        let _ = stdin.write_all(input.as_bytes());
        drop(stdin);
        let output = child.wait_with_output().expect("the run ends");
        let _ = fs::remove_dir_all(&dir);
        let stdout = String::from_utf8(output.stdout).expect("UTF-8 output");
        let stderr = String::from_utf8(output.stderr).expect("UTF-8 errors");
        let exit: i32 = read(&case.join("exit"))
            .trim()
            .parse()
            .unwrap_or_else(|_| panic!("{name}: `exit` holds a number"));
        assert_eq!(
            output.status.code(),
            Some(exit),
            "{name}: exit code; stderr: {stderr}"
        );
        assert_eq!(stdout, read(&case.join("stdout")), "{name}: stdout");
        assert_eq!(stderr, read(&case.join("stderr")), "{name}: stderr");
    }
}
