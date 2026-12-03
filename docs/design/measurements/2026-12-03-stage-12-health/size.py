"""Counts Rust lines and files under crates/ on each side, lists the largest
files, and the top-level module dependency edges (`crate::<module>` uses).

    python -I size.py <before worktree> <after worktree>
"""
import pathlib
import re
import sys

for side in sys.argv[1:]:
    root = pathlib.Path(side) / "crates"
    files = [p for p in root.rglob("*.rs") if "target" not in p.parts]
    sizes = sorted(((sum(1 for _ in p.open(encoding="utf-8")), p) for p in files), reverse=True)
    print(f"{side}: {sum(s for s, _ in sizes)} lines in {len(files)} files")
    for s, p in sizes[:4]:
        print(f"  {s} {p.relative_to(root)}")
    src = root / "accord" / "src"
    edges = set()
    for p in src.rglob("*.rs"):
        rel = p.relative_to(src)
        top = rel.parts[0].removesuffix(".rs")
        for m in re.findall(r"crate::(\w+)", p.read_text(encoding="utf-8")):
            if m != top:
                edges.add((top, m))
    print(f"  module edges: {len(edges)}")
    print("  " + " ".join(f"{a}->{b}" for a, b in sorted(edges)))
