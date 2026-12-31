"""Run from the Accord root with a fresh scratch directory as argument."""
import shutil
import sys
from pathlib import Path

root = Path(sys.argv[1])
bench = root / "bench"
(bench / "src").mkdir(parents=True)
shutil.copy(Path(__file__).with_name("probe.rs"), bench / "src/main.rs")
(bench / "Cargo.toml").write_text("""[package]
name="probe"
version="0.1.0"
edition="2024"
[dependencies]
aws-lc-sys={version="=0.48.0",features=["prebuilt-nasm"]}
""")
src = root / "compiler"
shutil.copytree("crates", src / "crates")
for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml"):
    shutil.copy(name, src)
def edit(path, old, new):
    text = path.read_text()
    assert text.count(old) == 1
    path.write_text(text.replace(old, new))

edit(src / "crates/accord/src/ledger/examples.rs", "let run = execute();",
     'eprintln!("PROBE EXECUTE"); let run = execute();')
edit(src / "crates/accord/src/run/os.rs", "Text(accord_runtime::os::sha256_hex(&bytes(data)?))",
r'''{
    use std::io::Write;
    use std::process::{Command, Stdio};
    let input = bytes(data)?;
    let value = match std::env::var("PROBE_BIND").unwrap().as_str() {
        "rust" => accord_runtime::os::sha256_hex(&input),
        "fixture" | "aws" => {
            let mut child = Command::new(std::env::var_os("PROBE_EXE")?)
                .arg("hash").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
            child.stdin.take()?.write_all(&input).ok()?;
            let output = child.wait_with_output().ok()?;
            if !output.status.success() { std::process::exit(4); }
            String::from_utf8(output.stdout).unwrap_or_else(|_| std::process::exit(4))
        }
        _ => std::process::exit(4),
    };
    if value.chars().count() != 64 { std::process::exit(4); }
    Text(value)
}''')
shutil.copytree("conformance/programs/e2-materials", root / "e2")
shutil.copytree("conformance/packages/e2-data", root / "packages/e2-data")
manifest = root / "e2/accord.toml"
manifest.write_text(manifest.read_text().replace("../../packages", "../packages"))
edit(root / "e2/main.accord", "let xs = arguments(args)", '''let xs = arguments(args)
    if xs == ["probe"] {
        let d = digest_texts(names: ["a"], out: insert(Map.empty, "a", "abc"), i: 0, d: Map.empty)
        if "a" in d { if write_stdout(text: d["a"]) { 0 } else { 1 } } else { 1 }
    } else''')
