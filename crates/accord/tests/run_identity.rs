//! `accord run` after one of its tools is replaced in place by another file
//! of the same path, size and modification time. Evidence from the old tool
//! must not let the program run, so the tools are told apart by their bytes.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Mutex;
#[path = "fixtures/tools.rs"]
mod tools;
use tools::{identity, solver};

/// Exits with 7 once its two contracts are proved and its example passes.
const PROGRAM: &str = "fn same(x: i32) -> i32 ensures result == x { x }
example same(3) == 3
fn main(args: List<Text>) -> i32 ensures result == 7 { same(x: 7) }
";

/// Held while a test writes and starts executables. On Linux a child another
/// thread is starting can briefly hold a file open for writing, and that
/// file can't be run meanwhile.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

struct Fixture(PathBuf);

impl Fixture {
    fn new(label: &str) -> Self {
        let name = format!("accord-run-identity-{}-{label}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("ledger")).unwrap();
        fs::write(dir.join("main.accord"), PROGRAM).unwrap();
        Self(dir)
    }

    fn run(&self, accord: &Path, tools: &[(&str, &Path)]) -> Output {
        let mut command = Command::new(accord);
        command
            .arg("run")
            .arg(self.0.join("main.accord"))
            .env("ACCORD_LEDGER_DIR", self.0.join("ledger"));
        for name in [
            "ACCORD_LEDGER",
            "ACCORD_EXAMPLE_CACHE",
            "ACCORD_BACKEND",
            "ACCORD_PROFILE",
        ] {
            command.env_remove(name);
        }
        command.envs(tools.iter().copied());
        command.output().unwrap()
    }

    /// How many entries of every kind the ledger holds.
    fn entries(&self) -> usize {
        fn count(dir: &Path) -> usize {
            fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .map(|path| match path.is_dir() {
                    true => count(&path),
                    false => usize::from(path.extension().is_some_and(|e| e == "json")),
                })
                .sum()
        }
        count(&self.0.join("ledger"))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_replaced_solver_must_prove_the_program_again() {
    let _held = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let accord = Path::new(env!("CARGO_BIN_EXE_accord"));
    for (variable, name) in [("ACCORD_Z3", "z3"), ("ACCORD_CVC5", "cvc5")] {
        let fixture = Fixture::new(name);
        let real = std::env::var(variable).unwrap_or_else(|_| name.to_string());
        let path = solver(&fixture.0, &real, false);
        let before = identity(&path);
        let tools = [(variable, path.as_path())];

        let first = fixture.run(accord, &tools);
        assert_eq!(first.status.code(), Some(7), "{name}: {first:?}");
        let entries = fixture.entries();
        assert!(entries > 0, "{name}: nothing was stored");

        solver(&fixture.0, &real, true);
        assert_eq!(identity(&path), before, "{name}: the files look alike");
        let replaced = fixture.run(accord, &tools);
        assert_eq!(replaced.status.code(), Some(3), "{name}: {replaced:?}");
        let errors = String::from_utf8_lossy(&replaced.stderr);
        assert!(errors.contains(": not run: "), "{name}: {errors}");

        // The first solver's evidence is still there, and still its own.
        solver(&fixture.0, &real, false);
        let entries = fixture.entries();
        let restored = fixture.run(accord, &tools);
        assert_eq!(restored.status.code(), Some(7), "{name}: {restored:?}");
        assert_eq!(fixture.entries(), entries, "{name}: decided again");
    }
}

/// Bytes after an executable's own change its identity and not what it does.
/// macOS is left out: they would break the signature it checks.
#[cfg(not(target_os = "macos"))]
#[test]
fn a_rebuilt_compiler_reuses_nothing() {
    let _held = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new("compiler");
    let file = if cfg!(windows) {
        "accord.exe"
    } else {
        "accord"
    };
    let mut bytes = fs::read(env!("CARGO_BIN_EXE_accord")).unwrap();
    bytes.push(b'1');
    let path = tools::tool(&fixture.0, file, &bytes);
    let before = identity(&path);

    let first = fixture.run(&path, &[]);
    assert_eq!(first.status.code(), Some(7), "{first:?}");
    let entries = fixture.entries();
    assert!(entries > 0, "nothing was stored");
    let again = fixture.run(&path, &[]);
    assert_eq!(again.status.code(), Some(7), "{again:?}");
    assert_eq!(fixture.entries(), entries, "the same build decided again");

    *bytes.last_mut().unwrap() = b'2';
    tools::tool(&fixture.0, file, &bytes);
    assert_eq!(identity(&path), before, "the files look alike");
    let rebuilt = fixture.run(&path, &[]);
    assert_eq!(rebuilt.status.code(), Some(7), "{rebuilt:?}");
    assert_eq!(
        fixture.entries(),
        2 * entries,
        "the other build stores each result under its own identity"
    );
}
