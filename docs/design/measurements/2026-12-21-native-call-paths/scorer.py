"""The keys the scorer's four histograms receive, in order.

    python3 scorer.py <checkout> <accord> <node> <new folder>

Writes a file of operations for each input: one line for each of the 40,000
insertions, holding the histogram and the exact key. The samples are drawn
here in integer milliseconds and Python's fractions, without Accord. The
unchanged scorer then runs on the same input as generated TypeScript, and the
interval ends it reports must be those of the histograms written here.

The inputs are those the proposal in native-collections.md calls D0, D2 and
D6. Durations come from a 32-bit linear congruential generator with
multiplier 1664525, increment 1013904223 and first state 0x51A000 + n.
"""
import collections
import decimal
from fractions import Fraction
import hashlib
import json
from pathlib import Path
import subprocess
import sys

DRAWS = 10000
REVIEW = Path("docs/design/e2-human-review")
SECONDS = {0: lambda u: 60, 2: lambda u: 45 + u % 31, 6: lambda u: (30000 + u % 60001) / 1000}


def durations(rows, case):
    state = 0x51A000 + case
    for row in rows:
        state = (1664525 * state + 1013904223) % 2**32
        row["seconds"] = SECONDS[case](state)
        if row["first_valid_seconds"] is not None:
            row["first_valid_seconds"] = min(row["first_valid_seconds"], row["seconds"])
    return rows


def operations(rows):
    """The keys, as pairs of the histogram and the difference in it."""
    plan = []
    for arm in ("code", "specification", "review"):
        strata = {}
        for row in sorted(rows, key=lambda r: (r["reviewer"], r["task"])):
            if row["arm"] == arm:
                strata.setdefault(row["stratum"], {}).setdefault(row["reviewer"], []).append(row)
        plan.append([[(sum(bool(r["claims"]) for r in of), sum(round(r["seconds"] * 1000) for r in of))
                      for _, of in sorted(people.items())] for people in strata.values()])
    seed = 4607
    for _ in range(DRAWS):
        speeds = []
        for strata in plan:
            found = time = 0
            for people in strata:
                for _ in people:
                    seed = seed * 48271 % 2147483647
                    hits, spent = people[(seed - 1) % len(people)]
                    found, time = found + hits, time + spent
            speeds.append(Fraction(60000 * found, time))
        code, specification, review = speeds
        # The controls hold no wrong claim, so both error rates are zero.
        yield from ((0, review - code), (1, Fraction(0)), (2, review - specification), (3, Fraction(0)))


def end(histogram, rank):
    for key in sorted(histogram):
        if rank < histogram[key]:
            return key
        rank -= histogram[key]
    return Fraction(0)


def main():
    checkout, accord, node, out = (Path(p).absolute() for p in sys.argv[1:])
    out.mkdir(parents=True)
    calls = json.loads((checkout / REVIEW / "golden/self-test.json").read_text(encoding="utf-8"))
    rows = calls["test_complete_positive_control_and_false_positive_guardrail"][0]["rows"]
    (out / "package.json").write_text('{"type": "module"}')
    subprocess.run([accord, "build", checkout / "conformance/programs/e2-scorer", "--out", out / "scorer"],
                   check=True, capture_output=True)
    for case in SECONDS:
        given = durations(json.loads(json.dumps(rows)), case)
        path = out / f"D{case}.json"
        path.write_text(json.dumps(given, separators=(",", ":")), newline="\n")
        ran = list(operations(given))
        histograms = [collections.Counter() for _ in range(4)]
        for which, key in ran:
            histograms[which][key] += 1
        said = subprocess.run([node, out / "scorer/accord-main.ts", path, checkout / REVIEW / "answer-key.json",
                               checkout / REVIEW / "allocation.csv"], check=True, capture_output=True).stdout
        contrasts = json.loads(said, parse_float=decimal.Decimal, parse_int=decimal.Decimal)["contrasts"]
        last = Fraction(DRAWS - 1)
        for at, (name, reported) in enumerate(sorted(contrasts.items())):
            for which, field in ((2 * at, "rate_difference_interval"), (2 * at + 1, "false_positive_difference_interval")):
                want = [end(histograms[which], last * Fraction(p, 80)) for p in (1, 79)]
                got = [Fraction(x) for x in reported[field]]
                if any(abs(a - b) > Fraction(1, 10**20) for a, b in zip(got, want, strict=True)):
                    sys.exit(f"D{case} {name} {field}: the scorer gives {got}, the keys here {want}")
        text = "".join(f"{which} {key.numerator}/{key.denominator}\n" for which, key in ran)
        (out / f"D{case}.ops").write_text(text, newline="\n")
        text = "".join(f"{which} {key.numerator}/{key.denominator} {n}\n"
                       for which, histogram in enumerate(histograms) for key, n in sorted(histogram.items()))
        (out / f"D{case}.expected").write_text(text, newline="\n")
        digest = hashlib.sha256((out / f"D{case}.ops").read_bytes()).hexdigest()
        print(f"D{case}: {[len(h) for h in histograms]} distinct keys, operations sha256 {digest}; the scorer agrees")


if __name__ == "__main__":
    main()
