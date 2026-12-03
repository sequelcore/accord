"""Counts `.expect(` calls and `#[allow(` / `#[expect(` attributes in library
code, skipping everything after a file's `#[cfg(test)]` and files that are
only compiled for tests (a `#[cfg(test)] mod name;` in their parent).

    python -I expects.py <worktree> [<worktree> ...]
"""
import pathlib
import re
import sys

for side in sys.argv[1:]:
    src = pathlib.Path(side) / "crates" / "accord" / "src"
    test_only = set()
    for p in src.rglob("*.rs"):
        text = p.read_text(encoding="utf-8")
        for m in re.finditer(r"#\[cfg\(test\)\]\s*(?:pub(?:\(\w+\))?\s+)?mod\s+(\w+)\s*;", text):
            base = p.parent if p.name in ("mod.rs", "lib.rs", "main.rs") else p.parent / p.stem
            test_only.add(base / f"{m.group(1)}.rs")
    expects, attrs = [], []
    for p in sorted(src.rglob("*.rs")):
        if p in test_only or any(t.with_suffix("") in p.parents for t in test_only):
            continue
        for n, line in enumerate(p.read_text(encoding="utf-8").splitlines(), 1):
            if line.strip().startswith("#[cfg(test)]"):
                break
            rel = p.relative_to(src)
            if ".expect(" in line:
                expects.append(f"{rel}:{n}")
            if re.search(r"#!?\[(allow|expect)\(", line):
                attrs.append(f"{rel}:{n}: {line.strip()}")
    print(f"{side}: {len(expects)} .expect calls, {len(attrs)} allow/expect attributes")
    print("  " + " ".join(expects))
    for a in attrs:
        print("  " + a)
