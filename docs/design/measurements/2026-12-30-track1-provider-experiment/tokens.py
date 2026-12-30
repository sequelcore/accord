"""Count a source projection only. The proposed grammar is not accepted yet."""
from pathlib import Path
import re

files = Path("conformance/programs/e2-materials")
pattern = re.compile(r'//[^\n]*|"(?:\\.|[^"\\])*"|\w+|->|=>|==|!=|>=|<=|::|\S')
def count(text):
    return sum(not t.startswith("//") for t in pattern.findall(text))

base = sum(count(p.read_text()) for p in files.glob("*.accord"))
main = (files / "main.accord").read_text()
caps = dict(files_read="FilesRead", files_write="FilesWrite", process="Process",
            stdout="Stdout", stderr="Stderr")
ops = {name: [] for name in [*caps.values(), "Crypto"]}
def declaration(match):
    signature, effect = match.groups()
    if signature.startswith("fn utf8("):
        return ""
    cap = "FilesRead" if signature.startswith("fn items(") else caps[effect] if effect else "Crypto"
    if cap == "Crypto":
        assert signature.startswith("fn sha256(")
        signature += " ensures length(result) == 64"
    ops[cap].append(signature)
    return ""

candidate = re.sub(r"^runtime (fn [^/\n]+?)(?: / \{ (\w+) \})?$",declaration,main,flags=re.M)
candidate = candidate.replace("runtime type ", "type ")
def effects(match):
    signature, existing = match.groups()
    names = [caps[e] for e in existing.split(", ")] if existing else []
    if signature.split("(")[0] in {"fn "+s for s in
            ("digest_texts","digest_files","sources","hashes","generate","run","main")}:
        names.append("Crypto")
    return signature + (" / { "+", ".join(names)+" }" if names else "")

candidate = re.sub(r"^(fn [^/\n{]+?)(?: / \{ ([\w, ]+) \})?$",effects,candidate,flags=re.M)
for cap, methods in ops.items():
    assert methods
    candidate += "\ncapability "+cap+" { "+"\n".join(methods)+" }"
candidate += '\nprovider Zeros for Crypto { fn sha256(bytes: Bytes) -> Text { "'+'0'*64+'" } }'
candidate += '\nprovider AwsLc for Crypto = foreign "crypto_awslc" / {}'
candidate += "\nbundle Production { "+", ".join(c+" = std.host."+c for c in caps.values())
candidate += ", Crypto = AwsLc }\nbind main with Production"
assert "runtime fn" not in candidate
delta = count(candidate)-count(main)
print(base,base+delta,delta,100*delta/base)
print(*[line for line in candidate.splitlines() if "Crypto" in line],sep="\n")
