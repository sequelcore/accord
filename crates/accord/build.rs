//! Builds the native runtime (`crates/accord-runtime`) as a static library
//! with `panic = "abort"`, for `accord` to embed and link into each native
//! executable. rustc is run directly, not Cargo: the library has no
//! dependencies, and Cargo can't give one package of a workspace its own
//! panic strategy.
//!
//! Sets `ACCORD_RUNTIME_LIBRARY` to the library's path and
//! `ACCORD_RUNTIME_LINK` to the system libraries it needs, as rustc's
//! `native-static-libs` lists them, separated by spaces.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("set by Cargo"));
    let source = manifest.join("../accord-runtime/src");
    println!("cargo::rerun-if-changed={}", source.display());
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("set by Cargo"));
    let target = std::env::var("TARGET").expect("set by Cargo");
    let library = out.join(if target.contains("msvc") {
        "accord_runtime.lib"
    } else {
        "libaccord_runtime.a"
    });
    let rustc = std::env::var_os("RUSTC").expect("set by Cargo");
    let built = Command::new(rustc)
        .args([
            "--edition",
            "2024",
            "--crate-type",
            "staticlib",
            "--crate-name",
            "accord_runtime",
            "--target",
            &target,
            "-C",
            "panic=abort",
            "-C",
            "opt-level=3",
            "-C",
            "codegen-units=1",
            "-C",
            "debuginfo=0",
            "--print",
            "native-static-libs",
            "-o",
        ])
        .arg(&library)
        .arg(source.join("lib.rs"))
        .output()
        .expect("rustc runs");
    let errors = String::from_utf8_lossy(&built.stderr);
    assert!(
        built.status.success(),
        "the native runtime doesn't build:\n{errors}"
    );
    let link = errors
        .lines()
        .find_map(|line| line.split_once("native-static-libs: "))
        .map(|(_, libraries)| libraries.trim().to_string())
        .expect("rustc lists the native runtime's system libraries");
    println!(
        "cargo::rustc-env=ACCORD_RUNTIME_LIBRARY={}",
        library.display()
    );
    println!("cargo::rustc-env=ACCORD_RUNTIME_LINK={link}");
}
