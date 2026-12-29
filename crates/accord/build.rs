//! Builds the native runtime (`crates/accord-runtime`) as a static library
//! with `panic = "unwind"`, for `accord` to embed and link into each native
//! executable: a request that stops unwinds to the worker serving it, which
//! goes on to the next. A browser serves none and can't unwind, so there it
//! is `panic = "abort"`. rustc is run directly, not Cargo: the library uses no other
//! crate, and Cargo can't give one package of a workspace its own panic
//! strategy. It holds SQLite, which `libsqlite3-sys` builds in the folder
//! Cargo gives as `DEP_SQLITE3_LIB_DIR`, except in a browser, which has none.
//!
//! Sets `ACCORD_RUNTIME_LIBRARY` to the library's path and
//! `ACCORD_RUNTIME_LINK` to the system libraries it needs, as rustc's
//! `native-static-libs` lists them, separated by spaces.

use std::path::PathBuf;
use std::process::Command;

use sha2::{Digest, Sha256};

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
    let mut command = Command::new(rustc);
    let browser = target.contains("wasm32");
    if !browser {
        let folder = std::env::var("DEP_SQLITE3_LIB_DIR").expect("set by libsqlite3-sys");
        command
            .arg("-L")
            .arg(format!("native={folder}"))
            .args(["-l", "static=sqlite3"]);
    }
    let built = command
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
            if browser {
                "panic=abort"
            } else {
                "panic=unwind"
            },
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
    let archive = std::fs::read(&library).expect("the runtime archive was built");
    let hash = Sha256::digest(&archive);
    println!("cargo::rustc-env=ACCORD_RUNTIME_HASH={hash:x}");
}
