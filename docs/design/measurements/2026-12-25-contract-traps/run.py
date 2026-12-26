"""Check every probe with `accord` and print what each check reported.

Usage: python run.py <accord> <output.json> [<probe prefix>...]

Each probe is copied to an empty folder, so no ledger is reused, and checked
twice: `accord check --json` for the receipt and `accord check` for the
warnings only the text view prints. ACCORD_Z3 and ACCORD_CVC5 name the
solvers.
"""

import concurrent.futures
import json
import pathlib
import shutil
import subprocess
import sys
import tempfile

HERE = pathlib.Path(__file__).resolve().parent


def call(accord, *arguments):
    return subprocess.run(
        [accord, "check", *arguments], capture_output=True, encoding="utf-8", check=False
    )


def observe(accord, probe):
    with tempfile.TemporaryDirectory() as folder:
        target = pathlib.Path(folder, probe.name)
        (shutil.copytree if probe.is_dir() else shutil.copyfile)(probe, target)
        receipt = call(accord, str(target), "--json")
        text = call(accord, str(target))
    document = json.loads(receipt.stdout)
    # A standard library's definitions aren't the probe's.
    definitions = [d for d in document["definitions"] if not d["name"].startswith("std.")]
    return {
        "exit": receipt.returncode,
        "standing": document["standing"],
        "rejected": [d["message"] for d in document["diagnostics"] if "message" in d],
        "codes": sorted({d["code"] for d in document["diagnostics"]}),
        "warnings": [l for l in text.stdout.splitlines() if l.startswith("warning")],
        "definitions": {
            d["name"]: {
                "standing": d["standing"],
                "obligations": [f"{o['kind']}: {o['outcome']}" for o in d["obligations"]],
                "examples": [e["run"] for e in d["examples"]],
                "openness": next((k for k in d["openness"] or {} if k != "free"), None),
                "free": (d["openness"] or {}).get("free", []),
                "survivors": len((d["strength"] or {}).get("survivors", [])),
                "specification": [c["text"] for c in d["specification"]],
                "not_proved": [limit["kind"] for limit in d["not_proved"]],
            }
            for d in definitions
        },
    }


def main():
    accord = str(pathlib.Path(sys.argv[1]).resolve())
    wanted = tuple(sys.argv[3:]) or ("",)
    probes = sorted(p for p in (HERE / "probes").iterdir() if p.name.startswith(wanted))
    # Each check runs both solvers and its mutants on several threads.
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        observed = dict(zip((p.stem for p in probes), pool.map(lambda p: observe(accord, p), probes)))
    text = json.dumps(observed, indent=2, ensure_ascii=True) + "\n"
    pathlib.Path(sys.argv[2]).write_text(text, encoding="utf-8", newline="\n")
    for name, o in observed.items():
        outcomes = "; ".join(
            f"{n} {d['standing']}, {d['openness'] or 'no ensures'}, {d['survivors']} survivors"
            for n, d in o["definitions"].items()
        )
        print(f"{name}: exit {o['exit']}, {o['standing'] or o['rejected']}, {len(o['warnings'])} warnings | {outcomes}")


if __name__ == "__main__":
    main()
