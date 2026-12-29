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
    println!("cargo::rustc-check-cfg=cfg(accord_shared_runtime)");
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
    let mut command = Command::new(&rustc);
    let browser = target.contains("wasm32");
    if !browser {
        let folder = std::env::var("DEP_SQLITE3_LIB_DIR").expect("set by libsqlite3-sys");
        command
            .arg("-L")
            .arg(format!("native={folder}"))
            .args(["-l", "static=sqlite3"]);
    }
    if target.contains("windows-msvc") {
        shared(&source, &out, &target, &rustc);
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

fn shared(source: &std::path::Path, out: &std::path::Path, target: &str, rustc: &std::ffi::OsStr) {
    use std::fs;
    if std::env::var("CARGO_CFG_TARGET_FEATURE")
        .unwrap_or_default()
        .split(',')
        .any(|f| f == "crt-static")
    {
        return;
    }
    let sqlite =
        PathBuf::from(std::env::var_os("DEP_SQLITE3_LIB_DIR").unwrap()).join("sqlite3.lib");
    println!("cargo::rerun-if-changed={}", sqlite.display());
    let mut cmd = Command::new(rustc);
    cmd.args([
        "--edition=2024",
        "--crate-type",
        "cdylib",
        "--crate-name",
        "accord_runtime",
        "--target",
        target,
        "-Cpanic=unwind",
        "-Copt-level=3",
        "-Ccodegen-units=1",
        "-Cdebuginfo=0",
        "-Clink-arg=/Brepro",
    ]);
    cmd.arg(format!(
        "--remap-path-prefix={}=accord-runtime-src",
        source.display()
    ));
    if let Some(linker) = std::env::var_os("RUSTC_LINKER") {
        let mut arg = std::ffi::OsString::from("-Clinker=");
        arg.push(linker);
        cmd.arg(arg);
    }
    let mut hash = Sha256::new();
    let version = Command::new(rustc).arg("-vV").output().unwrap();
    assert!(version.status.success());
    hash.update(version.stdout);
    for arg in cmd.get_args() {
        hash.update(arg.as_encoded_bytes());
        hash.update([0]);
    }
    fn sources(root: &std::path::Path, dir: &std::path::Path, hash: &mut Sha256) {
        let mut paths: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                sources(root, &path, hash);
            } else {
                hash.update(
                    path.strip_prefix(root)
                        .unwrap()
                        .as_os_str()
                        .as_encoded_bytes(),
                );
                hash.update([0]);
                hash.update(Sha256::digest(fs::read(path).unwrap()));
            }
        }
    }
    sources(source, source, &mut hash);
    hash.update(Sha256::digest(fs::read(&sqlite).unwrap()));
    let digest = format!("{:x}", hash.finalize());
    let short = &digest[..24];
    let name = format!("accord_runtime-{short}.dll");
    // rustc embeds this exact basename in the import library.
    let status = cmd
        .arg(format!("-Cextra-filename=-{short}"))
        .arg("-L")
        .arg(sqlite.parent().unwrap())
        .args(["-l", "static=sqlite3", "--out-dir"])
        .arg(out)
        .arg(source.join("lib.rs"))
        .status()
        .unwrap();
    assert!(status.success(), "runtime DLL build failed");
    let dll_path = out.join(&name);
    let import_path = out.join(format!("{name}.lib"));
    let mut built_hash = Sha256::new();
    built_hash.update(fs::read(&dll_path).unwrap());
    built_hash.update(fs::read(&import_path).unwrap());
    let built_digest = format!("{:x}", built_hash.finalize());
    println!("cargo::rustc-cfg=accord_shared_runtime");
    println!("cargo::rustc-env=ACCORD_RUNTIME_DLL={}", dll_path.display());
    println!(
        "cargo::rustc-env=ACCORD_RUNTIME_IMPORT_LIB={}",
        import_path.display()
    );
    println!("cargo::rustc-env=ACCORD_RUNTIME_DLL_NAME={name}");
    println!("cargo::rustc-env=ACCORD_RUNTIME_DLL_HASH={built_digest}");
}
