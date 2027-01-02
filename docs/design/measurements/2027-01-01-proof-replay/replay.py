"""Exercise the frozen, local postconditions only. See README.md."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
import statistics
import subprocess
import tempfile
import time

HERE = Path(__file__).resolve().parent
CASES = ("next", "fault", "list-equal")
CAP = 1024 * 1024
Z3 = ["z3", "-in", "-smt2", "parallel.enable=false", "smt.random_seed=0",
      "sat.random_seed=0", "rlimit=15000000"]
CVC5 = ["cvc5", "--lang", "smt2", "--mbqi", "--rlimit-per=1000000"]
PRODUCE = [*CVC5, "--safe-mode=safe", "--dump-proofs"]
LIMIT = 30
# Only the rules present in the two frozen, independently checked proofs.
RULES = frozenset(b"""and_elim arith_poly_norm arith_poly_norm_rel
    arith-elim-gt arith-elim-leq bool-double-not-elim cong contra
    eq_resolve evaluate nary_cong refl symm trans""".split())


def invoke(cmd, data=b"", *, timeout=LIMIT):
    start = time.monotonic_ns()
    try:
        result = subprocess.run(cmd, input=data, capture_output=True, timeout=timeout)
    except (OSError, subprocess.TimeoutExpired) as error:
        return None, b"", str(error), (time.monotonic_ns() - start) / 1e6
    ms = (time.monotonic_ns() - start) / 1e6
    return result.returncode, result.stdout, result.stderr.decode(errors="replace"), ms


def formula(raw):
    # Keep every original command through the single satisfiability query.
    first, sep, tail = raw.partition(b"(check-sat)\n")
    if not sep or not re.fullmatch(rb"\(get-value \([a-z0-9 ]+\)\)\n\(get-info :reason-unknown\)\n", tail):
        raise ValueError("unexpected query trailer")
    return first + sep


def steps(data, query):
    """The intentionally small, flat CPC subset observed in these inputs.

    Reject unknown top-level forms before starting a checker. No quoting,
    comments, paths, options, signatures, additional rules or local scopes.
    Ethos must check the terms and their connection to the reference.
    """
    if not data or len(data) > CAP:
        return None
    lines = data.split(b"\n")
    if lines[:2] != [b"unsat", b"("] or lines[-2:] != [b")", b""]:
        return None
    declarations = set()
    expected = {s for s in query.splitlines() if s.startswith(b"(declare-const ")}
    for line in lines[2:-2]:
        if not re.fullmatch(rb"[A-Za-z0-9_ @().:<>+*=/-]+", line):
            return None
        if line in expected and line not in declarations:
            declarations.add(line)
        elif re.match(rb"^\(define @t\d+ \(\) ", line):
            pass
        elif re.match(rb"^\(assume @p\d+ ", line):
            pass
        elif re.match(rb"^\(step @p\d+ ", line):
            rule = re.findall(rb":rule ([^ )]+)", line)
            if len(rule) != 1 or rule[0] not in RULES:
                return None
        else:
            return None
        depth = 0
        for i, char in enumerate(line):
            depth += int(char == 40) - int(char == 41)
            if depth < 0 or (depth == 0 and i < len(line) - 1):
                return None
        if depth:
            return None
    if declarations != expected or not re.match(rb"^\(step @p\d+ false :rule ", lines[-3]):
        return None
    # --reference already binds the input symbols. Repeating their
    # declarations in the proof creates new symbols, so even a genuine
    # assumption would no longer refer to the one in the original query.
    return b"\n".join(line for line in lines[2:-2] if line not in expected) + b"\n"


def check(certificate, raw, checker, work, timeout=LIMIT):
    start = time.monotonic_ns()
    key, contents = certificate
    if sha256(raw).digest() != key:
        return "wrong key", None
    query = formula(raw)
    proof = steps(contents, query)
    if proof is None:
        return "rejected format", None
    reference = work / "original.smt2"
    # Ethos reserves .eo inputs for signatures. Never enable signature
    # parsing on the solver's proof.
    evidence = work / "candidate.cpc"
    reference.write_bytes(query)
    evidence.write_bytes(proof)
    status, out, err, _ = invoke(
        [*checker, "--require-proof-of-false", f"--reference={reference}", str(evidence)],
        timeout=timeout,
    )
    ms = (time.monotonic_ns() - start) / 1e6
    if status == 0 and out.strip() == b"correct" and not err.strip():
        return "confirmed", ms
    return f"miss {status} {out[:180]!r} {err[:520]}", ms


def accepted(status, first, second):
    return status == "confirmed" and first == second == "unsat"


def controls(raw, genuine, wrong, checker, work):
    key = sha256(raw).digest()
    attack = genuine.replace(b":rule evaluate", b":rule trust", 1)
    if attack == genuine:
        raise ValueError("trust control did not apply")
    # Keep valid syntax, but cite a nonexistent premise in the final step.
    damaged = re.sub(rb":premises \([^)]+\)\)\n\)\n$", b":premises (@p9999))\n)\n", genuine)
    if damaged == genuine:
        raise ValueError("corruption control did not apply")
    end = genuine.rfind(b"(step ")
    def addition(data):
        return genuine[:end] + data + b"\n" + genuine[end:]

    trials = {
        "bad-premise": damaged,
        "unknown-rule": genuine.replace(b":rule evaluate", b":rule unregistered", 1),
        "extra-assumption": addition(b"(assume @p123 false)"),
        "include": addition(b'(include "untrusted.eo")'),
        "reset": addition(b"(reset)"),
        "two-commands": addition(b"(define @t101 () true)(reset)"),
        "trust": attack,
        "truncated": genuine[:end] + b")\n",
        "oversized": b" " * (CAP + 1),
        "missing": b"",
    }
    outcomes = {name: check((key, data), raw, checker, work)[0] for name, data in trials.items()}
    # A digest is an index, not an authenticator. Test the checker even with
    # the digest rewritten to point to the faulty function.
    outcomes["wrong-key"] = check((key, genuine), wrong, checker, work)[0]
    outcomes["relabelled"] = check((sha256(wrong).digest(), genuine), wrong, checker, work)[0]
    other = (HERE / "list-equal.smt2").read_bytes()
    outcomes["other-theorem"] = check((key, genuine), other, checker, work)[0]
    outcomes["other-relabelled"] = check((sha256(other).digest(), genuine), other, checker, work)[0]
    outcomes["absent-checker"] = check((key, genuine), raw, [str(work / "absent")], work)[0]
    outcomes["timeout"] = check((key, genuine), raw, checker, work, timeout=0)[0]
    for name, status in outcomes.items():
        if status == "confirmed":
            raise ValueError(f"control escaped: {name}")
    if outcomes["unknown-rule"] != "rejected format":
        raise ValueError("unexpected rule reached the proof checker")
    for a, b in [("unsat", "sat"), ("sat", "unsat"), ("unknown", "unsat"), ("", "")]:
        if accepted("confirmed", a, b):
            raise ValueError("disagreement control escaped")
    return outcomes


def solve(command, query):
    rc, out, err, ms = invoke(command, query)
    head = out.partition(b"\n")[0]
    if rc != 0 or err or head not in (b"sat", b"unsat"):
        raise RuntimeError((command[0], rc, out[:180], err[:180]))
    if command != PRODUCE and out.strip() != head:
        raise RuntimeError("extra output from a solver")
    return head.decode(), out, ms


def run(name, checker, work):
    raw = (HERE / f"{name}.smt2").read_bytes()
    key = sha256(raw).digest()
    query = formula(raw)
    commands = [("z3", Z3), ("cvc5", CVC5), ("generate", PRODUCE)]
    expected = "sat" if name == "fault" else "unsat"
    # Z3 emits a different proof language. Inspect, but don't count it as
    # checked evidence or include this diagnostic call in the timing.
    if expected == "unsat":
        status, z3proof, err, _ = invoke([*Z3, "proof=true"], query + b"(get-proof)\n")
        if status != 0 or not z3proof.startswith(b"unsat\n(") or err or b"(error" in z3proof:
            raise RuntimeError(("Z3 proof unavailable", status, z3proof[:200], err[:180]))
        print(json.dumps(dict(name=name, z3_proof_bytes=len(z3proof) - 6)))

    times = []
    confirmations = 0
    for number in range(5):
        order = number % len(commands)
        outputs = {}
        elapsed = {}
        for label, cmd in commands[order:] + commands[:order]:
            answer, out, elapsed[label] = solve(cmd, query)
            outputs[label] = answer, out
        a, b, c = [outputs[k][0] for k, _ in commands]
        if not a == b == c == expected:
            raise RuntimeError(("unexpected solve", name, a, b, c))
        candidate = outputs["generate"][1]
        status, ms = check((key, candidate), raw, checker, work)
        confirmed = accepted(status, a, b)
        confirmations += int(confirmed)
        if ms is not None:
            elapsed["checker"] = ms
        if expected == "sat" and (confirmed or status == "confirmed"):
            raise ValueError("a faulty program was confirmed")
        if name == "next" and number == 0:
            faulty = (HERE / "fault.smt2").read_bytes()
            print(json.dumps(dict(controls=controls(raw, candidate, faulty, checker, work))))
        print(json.dumps(dict(name=name, round=number + 1, key=key.hex(), status=status,
                              accepted=confirmed, bytes=len(candidate) if c == "unsat" else 0, ms=elapsed)))
        times.append(elapsed)
    print(json.dumps(dict(name=name, medians={
        key: statistics.median(row[key] for row in times) for key in times[0]
        if all(key in row for row in times)
    })))
    return confirmations == (0 if expected == "sat" else len(times))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("signatures", type=Path, help="cvc5-1.5.0/proofs/eo/cpc")
    args = parser.parse_args()
    sig = args.signatures.resolve()
    checker = ["ethos", f"--include={sig / 'Cpc.eo'}", f"--include={sig / 'expert/CpcExpert.eo'}"]
    with tempfile.TemporaryDirectory() as directory:
        complete = [run(case, checker, Path(directory)) for case in CASES]
    if not all(complete):
        raise SystemExit("Incomplete replay. See individual misses above.")
