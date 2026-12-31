"""From the repository root, prepare a fresh scratch tree."""
import shutil
import sys
from pathlib import Path

root = Path(sys.argv[1])
here = Path(__file__).parent
bench = root / "bench"
(bench / "src").mkdir(parents=True, exist_ok=True)
for name in ("Cargo.toml", "Cargo.lock"):
    shutil.copy(here / name, bench)
shutil.copy(here / "probe.rs", bench / "src/main.rs")
src = root / "compiler"
shutil.copytree("crates", src / "crates")
for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml"):
    shutil.copy(name, src)
shutil.copytree("conformance/programs/e2-materials", root / "e2")
shutil.copytree("conformance/packages/e2-data", root / "packages/e2-data")
manifest = root / "e2/accord.toml"
manifest.write_text(manifest.read_text().replace("../../packages", "../packages"))

main = src / "crates/accord/src/main.rs"
hook = "    let standalone = (!target.is_dir()).then(|| sources.packages[0].files[0].1.as_str());"
text = main.read_text()
assert text.count(hook) == 1
main.write_text(text.replace(hook, """
    let mut sources = sources;
    if target.is_dir() {
        let contract = match binding::resolve(target) {
            Ok(contract) => contract,
            Err(reason) => return misused(reason),
        };
        let mut count = 0;
        for package in &mut sources.packages {
            for (_, source) in &mut package.files {
                let op = "runtime fn sha256(bytes: Bytes) -> Text";
                count += source.matches(op).count();
                *source = source.replace(op, &contract);
            }
        }
        if count != 1 { return misused("expected one SHA declaration"); }
    }
""" + hook) + "\nmod binding;\n")
shutil.copy(here / "binding.rs", main.with_name("binding.rs"))
