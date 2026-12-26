//! A diagnostic about one file of a folder names that file, even when an
//! earlier file declares a type on the same line.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A new folder with `a.accord`, valid, and `b.accord` as given; each
/// declares a type on line 1. Removed when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str, second: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("accord-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a temporary folder");
        std::fs::write(path.join("a.accord"), "enum Good { X, Y }\n").expect("a.accord");
        std::fs::write(path.join("b.accord"), second).expect("b.accord");
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn check(folder: &Path, flags: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_accord"))
        .arg("check")
        .arg(folder)
        .args(flags)
        .output()
        .expect("the accord binary runs")
}

/// `accord check` rejects `second`, as `b.accord`, at its line 1 with
/// `message`, both as text and as JSON.
fn rejected_in_the_second_file(name: &str, second: &str, message: &str) {
    let folder = Folder::new(name, second);
    let place = folder.0.join("b.accord").display().to_string();

    let output = check(&folder.0, &[]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(4), "{stderr}");
    assert!(
        stderr.contains(&format!("{place}:1: {message}")),
        "{stderr}"
    );

    let output = check(&folder.0, &["--json"]);
    let receipt: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("the receipt is JSON");
    let diagnostic = &receipt["diagnostics"][0];
    assert_eq!(diagnostic["file"], place.as_str(), "{receipt}");
    assert_eq!(diagnostic["line"], 1, "{receipt}");
}

#[test]
fn a_repeated_variant_is_reported_in_its_own_file() {
    rejected_in_the_second_file(
        "repeated-variant",
        "enum Bad { A, A }\n",
        "`Bad` lists `A` twice",
    );
}

#[test]
fn an_unknown_type_is_reported_in_its_own_file() {
    rejected_in_the_second_file(
        "unknown-type",
        "record Bad { field: Missing }\n",
        "unknown type `Missing`",
    );
}
