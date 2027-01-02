#!/usr/bin/env python3
"""Runs the trial that README.md beside this file describes.

    trial.py <wc.ll> <safety-net.ll> <new output folder> [--jobs N]
    trial.py --self-test

Needs clang-21, opt-21, llvm-extract-21 and alive-tv v21.0 on the PATH.
Exits 0 once every check has a recorded result, whatever the results are,
1 if the trial is invalid and 2 if it can't start.
"""

import argparse
import concurrent.futures
import hashlib
import json
import os
import pathlib
import platform
import re
import shutil
import signal
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
LLVM = "21"
ALIVE2 = "v21.0"
WALL_SECONDS = 120
ALIVE_FLAGS = [
    "--smt-to=20000",
    "--smt-max-mem=2048",
    "--smt-random-seed=0",
    "--src-unroll=4",
    "--tgt-unroll=4",
    # Solve even when both sides print the same, and never pass a source
    # that is always undefined.
    "--always-verify",
    "--fail-src-ub",
    # Prints the sizes of Alive2's memory model.
    "--dbg",
]
STATUSES = ["validated", "refuted", "undecided", "unsupported", "tool_failure"]
# Nothing else from the caller reaches clang, which obeys several variables.
ENVIRONMENT = {"PATH": os.environ.get("PATH", ""), "HOME": "/tmp", "LC_ALL": "C.UTF-8"}
if "LD_LIBRARY_PATH" in os.environ:
    ENVIRONMENT["LD_LIBRARY_PATH"] = os.environ["LD_LIBRARY_PATH"]


class CannotStart(Exception):
    pass


class ToolFailed(Exception):
    pass


def sha256(data):
    return hashlib.sha256(data).hexdigest()


# Reading the IR Accord wrote


DEFINITION = re.compile(
    r"^define (?:internal )?([^\n]+?) @([\w.]+)\(([^\n]*)\) \{\n(.*?)^\}\n", re.M | re.S
)


def split_parameters(text):
    parts, depth, start = [], 0, 0
    for at, char in enumerate(text):
        depth += (char in "{[(<") - (char in "}])>")
        if char == "," and depth == 0:
            parts.append(text[start:at].strip())
            start = at + 1
    last = text[start:].strip()
    return parts + [last] if last else parts


def leaves(ty, types):
    """The scalar types `ty` is made of."""
    while "%" in ty:
        ty = re.sub(r"%[\w.]+", lambda name: types[name.group(0)], ty)
    return {word for word in re.findall(r"[A-Za-z_]\w*", ty) if word != "x"} or {"empty"}


def definitions(text):
    """Every function defined in `text`, in order, each with its class."""
    types = dict(re.findall(r"^(%[\w.]+) = type (.*)$", text, re.M))
    found = []
    for match in DEFINITION.finditer(text):
        result, name, parameters, _ = match.groups()
        signature = [result]
        for parameter in split_parameters(parameters):
            signature.append(re.sub(r"\s+%[\w.]+$", "", parameter))
        scalars = set().union(*(leaves(ty, types) for ty in signature))
        other = sorted(word for word in scalars if not re.fullmatch(r"i\d+", word))
        if other:
            kind = "excluded"
        elif all(re.fullmatch(r"i\d+", ty) for ty in signature):
            kind = "integer"
        else:
            kind = "integer record"
        before = text[: match.start()].rsplit("\n", 2)[-2] if match.start() else ""
        found.append({
            "function": name,
            "label": before[2:] if before.startswith("; ") else None,
            "class": kind,
            "excluded": f"its signature uses {', '.join(other)}" if other else None,
            "span": match.span(),
        })
    if len(found) != len(re.findall(r"^define ", text, re.M)):
        raise CannotStart("some `define` lines weren't read")
    if len({item["function"] for item in found}) != len(found):
        raise CannotStart("two functions share a name")
    return found


def plant(text, found, edit):
    """`text` with `edit` made, and the name of the function it is in."""
    named = [item for item in found if item["label"] == edit["function"]]
    if len(named) != 1:
        raise CannotStart(f"{edit['id']}: {len(named)} functions labelled {edit['function']}")
    start, end = named[0]["span"]
    lines = text[start:end].split("\n")
    places = [at for at, line in enumerate(lines) if line.strip() == edit["find"]]
    if len(places) != 1:
        raise CannotStart(f"{edit['id']}: {len(places)} lines are `{edit['find']}`")
    lines[places[0]] = "  " + edit["replace"]
    return text[:start] + "\n".join(lines) + text[end:], named[0]["function"]


# Reading what Alive2 says


SUMMARY = re.compile(
    r"^Summary:\n"
    r"  (\d+) correct transformations\n"
    r"  (\d+) incorrect transformations\n"
    r"  (\d+) failed-to-prove transformations\n"
    r"  (\d+) Alive2 errors\n",
    re.M,
)
CORRECT = "Transformation seems to be correct!"
WRONG = "Transformation doesn't verify!"
RULE = "-" * 40


def classify(text, code):
    """The status and reason in alive-tv's output for one function. Its
    exit code only says whether it had an error of its own, so the code can
    contradict the words but never decide a status."""
    summaries = SUMMARY.findall(text)
    if len(summaries) != 1:
        return "tool_failure", f"{len(summaries)} summaries, exit code {code}"
    correct, wrong, failed, errors = map(int, summaries[0])
    if correct + wrong + failed + errors != 1:
        return "tool_failure", f"the summary counts {correct + wrong + failed + errors} functions"
    if code != (1 if errors else 0):
        return "tool_failure", f"exit code {code} contradicts the summary"
    reasons = re.findall(r"^ERROR: (.*)$", text, re.M)
    reasons += [f"approximated: {what}" for what in re.findall(r"^ - (.*)$", text, re.M)]
    reason = "; ".join(reasons)
    says_correct, says_wrong = text.count(CORRECT), text.count(WRONG)
    if correct:
        if says_correct != 1 or says_wrong or reasons or "always UB" in text:
            return "tool_failure", f"the summary says correct, the report doesn't: {reason}"
        return "validated", None
    if says_correct or not reasons:
        return "tool_failure", "the summary and the report disagree"
    if wrong:
        return ("refuted", reason) if says_wrong == 1 else ("tool_failure", reason)
    if failed:
        return "undecided", reason
    if "Could not translate" in reason or "doesn't type check" in reason:
        return "unsupported", reason
    return "tool_failure", reason


def changed(text):
    """Whether the bodies of the two functions Alive2 compared print
    differently. Their attributes aren't compared here."""
    parts = text.split(f"\n{RULE}\n")
    if len(parts) != 2 or parts[1].count("\n=>\n") != 1:
        return None
    bodies = []
    for side in parts[1].split("\n=>\n"):
        body = re.search(r"^define [^\n]*\n(.*?)^\}", side + "\n", re.M | re.S)
        if not body:
            return None
        bodies.append(body.group(1))
    return bodies[0] != bodies[1]


def memory_model(text):
    return {
        name: int(value)
        for name, value in re.findall(r"^(num_nonlocals|bits_\w+|max_access_size): (\d+)$", text, re.M)
    }


# Running the tools


def run(command, timeout=300):
    """Runs `command`: its exit code, or None once `timeout` stops it with
    everything it started, its two outputs and the seconds it took."""
    started = time.monotonic()
    process = subprocess.Popen(
        [str(part) for part in command],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=ENVIRONMENT,
        start_new_session=True,
    )
    try:
        out, err = process.communicate(timeout=timeout)
        code = process.returncode
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGKILL)
        out, err = process.communicate()
        code = None
    seconds = round(time.monotonic() - started, 3)
    return code, out.decode("utf8", "replace"), err.decode("utf8", "replace"), seconds


def must(command):
    code, out, err, _ = run(command)
    if code != 0:
        raise ToolFailed(f"{pathlib.Path(str(command[0])).name} ended with {code}: {err.strip()[:2000]}")
    return out, err


def find_tools():
    tools = {}
    for name in [f"clang-{LLVM}", f"opt-{LLVM}", f"llvm-extract-{LLVM}", "alive-tv"]:
        path = shutil.which(name)
        if not path:
            raise CannotStart(f"{name} isn't on the PATH")
        said = "".join(must([path, "--version"]))
        version = re.search(r"(?:clang|LLVM) version (\d+)(\.\S+)", said)
        if not version or version.group(1) != LLVM:
            raise CannotStart(f"{name} isn't from LLVM {LLVM}: {said.strip()}")
        real = pathlib.Path(path).resolve()
        tools[name] = {
            "path": path,
            "llvm": version.group(1) + version.group(2),
            "sha256": sha256(real.read_bytes()),
        }
    # `--help` may exit with any code. Only the words identify the build.
    _, out, err, _ = run([tools["alive-tv"]["path"], "--help"])
    version = re.search(r"^version (\S+)", out + err, re.M)
    if not version or version.group(1) != ALIVE2:
        found = version.group(1) if version else "none"
        raise CannotStart(f"alive-tv must be {ALIVE2}, built from a clean checkout of that tag: {found}")
    tools["alive-tv"]["alive2"] = version.group(1)
    return tools


class Trial:
    def __init__(self, tools, out, jobs):
        self.path = {name: tool["path"] for name, tool in tools.items()}
        self.ir = out / "ir"
        self.logs = out / "logs"
        self.jobs = jobs
        self.ir.mkdir(parents=True)
        self.logs.mkdir()

    def clang(self, source, target, *flags):
        must([self.path[f"clang-{LLVM}"], "--no-default-config", "-O2", "-S", "-emit-llvm",
              "-Wno-override-module", *flags, source, "-o", target])

    def target(self, text, name):
        """Writes `text` as a module for this machine, not optimized: clang
        gives it the triple and data layout it has in a build."""
        written = self.ir / f"{name}.accord.ll"
        written.write_bytes(text.encode("utf8"))
        module = self.ir / f"{name}.ll"
        self.clang(written, module, "-Xclang", "-disable-llvm-passes")
        return module

    def isolate(self, module, function, name):
        """`function` alone. What it calls and every mutable global become
        declarations. Constants keep their values."""
        alone = self.ir / f"{name}.source.ll"
        must([self.path[f"llvm-extract-{LLVM}"], "-S", "--keep-const-init",
              f"--func={function}", module, "-o", alone])
        return alone

    def optimize(self, source, name):
        optimized = self.ir / f"{name}.O2.ll"
        self.clang(source, optimized)
        return optimized

    def loops(self, module):
        _, err = must([self.path[f"opt-{LLVM}"], "-disable-output", "-passes=print<loops>", module])
        return len(re.findall(r"^\s*(?:Parallel )?Loop at depth \d+", err, re.M))

    def compare(self, check, source, target):
        """Asks Alive2 whether `target` refines `source`, and records it."""
        command = [self.path["alive-tv"], *ALIVE_FLAGS, f"--func={check['function']}", source, target]
        code, out, err, seconds = run(command, WALL_SECONDS)
        log = self.logs / f"{check['id']}.txt"
        log.write_text(f"$ {' '.join(map(str, command))}\n{out}\n[stderr]\n{err}\n[exit {code}]\n", "utf8")
        if code is None:
            status, reason = "undecided", f"no answer in {WALL_SECONDS} seconds"
        else:
            status, reason = classify(out, code)
        loops = {"source": self.loops(source), "target": self.loops(target)}
        return {
            **check,
            "status": status,
            "reason": reason,
            "seconds": seconds,
            "changed": changed(out),
            "loops": loops,
            "bounded": any(loops.values()),
            "memory_model": memory_model(out),
            "log": f"logs/{log.name}",
        }

    def all(self, work):
        """Runs each (check, function giving its two modules) in turn. A
        tool that fails is that check's result."""
        def one(item):
            check, modules = item
            try:
                return self.compare(check, *modules())
            except ToolFailed as error:
                return {**check, "status": "tool_failure", "reason": str(error), "seconds": None}

        with concurrent.futures.ThreadPoolExecutor(self.jobs) as pool:
            return list(pool.map(one, work))


def trial(programs, edits, tools, out, jobs):
    work = Trial(tools, out, jobs)
    modules, excluded, census, checks = {}, [], {}, []

    for program, text in programs.items():
        found = definitions(text)
        modules[program] = work.target(text, program)
        # What a build compiles: the whole module, where LLVM can inline a
        # function away. These names are counted, never compared.
        whole = work.optimize(modules[program], f"{program}.whole")
        left = set(re.findall(r'^define [^\n]*?@"?([\w.]+)"?\(', whole.read_text("utf8"), re.M))
        names = {item["function"] for item in found}
        census[program] = {
            "defined": len(names),
            "left_after_O2": sorted(names & left),
            "eliminated_by_O2": sorted(names - left),
            "added_by_O2": sorted(left - names),
        }
        for item in found:
            row = {"program": program, **{key: item[key] for key in ("function", "label", "class")}}
            row["left_in_whole_module"] = item["function"] in left
            if item["excluded"]:
                excluded.append({**row, "reason": item["excluded"]})
                continue
            row["id"] = f"{program}.{item['function']}"

            def pair(row=row, program=program):
                alone = work.isolate(modules[program], row["function"], row["id"])
                return alone, work.optimize(alone, row["id"])

            checks.append((row, pair))
    functions = work.all(checks)

    planted = []
    for edit in edits:
        text = programs[edit["program"]]
        edited, function = plant(text, definitions(text), edit)

        def prepare(edit=edit, edited=edited, function=function):
            module = work.target(edited, f"edit.{edit['id']}")
            return work.isolate(module, function, f"edit.{edit['id']}")

        original = f"{edit['program']}.{function}"
        for variant in ("direct", "optimized"):
            row = {
                "id": f"edit.{edit['id']}.{variant}",
                "edit": edit["id"],
                "program": edit["program"],
                "function": function,
                "label": edit["function"],
                "variant": variant,
                "expected": edit[variant],
            }

            def pair(variant=variant, prepare=prepare, original=original):
                with_edit = prepare()
                # Direct: the original, then the edit in place of LLVM's
                # output. Optimized: the edit, then LLVM's output for the
                # original, so the difference crosses real optimized code.
                if variant == "direct":
                    return work.ir / f"{original}.source.ll", with_edit
                return with_edit, work.ir / f"{original}.O2.ll"

            planted.append((row, pair))
    # In turn, since both variants write the edit's module.
    direct = work.all(planted[0::2])
    optimized = work.all(planted[1::2])
    edits_run = [row for two in zip(direct, optimized) for row in two]
    return functions, excluded, census, edits_run


def judge(functions, edits):
    """Applies the rule README.md froze. It recommends nothing."""
    decided = [row for row in functions if row["status"] in ("validated", "refuted")]
    faults = [row for row in edits if row["expected"] == "refuted"]
    harmless = [row for row in edits if row["expected"] == "validated"]
    missed = [row["id"] for row in faults if row["status"] == "validated"]
    uncaught = [row["id"] for row in faults if row["status"] != "refuted"]
    # If LLVM's own output is refuted, so is whatever is compared with it.
    refuted = {row["id"] for row in functions if row["status"] == "refuted"}
    unexpected = [
        row["id"] for row in harmless
        if row["status"] == "refuted"
        and not (row.get("variant") == "optimized" and f"{row['program']}.{row['function']}" in refuted)
    ]
    failures = [row["id"] for row in functions + edits if row["status"] == "tool_failure"]
    enough = bool(functions) and 2 * len(decided) >= len(functions)
    return {
        "valid": bool(functions) and bool(faults) and not failures and not unexpected,
        "tool_failures": failures,
        "harmless_edits_refuted": unexpected,
        "functions": len(functions),
        "decided": len(decided),
        "decided_at_least_half": enough,
        "faults": len(faults),
        "faults_validated": missed,
        "faults_not_refuted": uncaught,
        "stopping_rule_drops_it": bool(missed) or not enough,
    }


def table(header, rows):
    def cell(value):
        return "" if value is None else str(value).replace("|", "\\|").replace("\n", " ")

    lines = ["| " + " | ".join(header) + " |", "| " + " | ".join("---" for _ in header) + " |"]
    return "\n".join(lines + ["| " + " | ".join(map(cell, row)) + " |" for row in rows])


def report(results):
    yes = {True: "yes", False: "no", None: "unknown"}
    parts = ["# Results", "", "Written by `trial.py`. Don't edit.", "", "## Functions", ""]
    counts = []
    for program in results["inputs"]:
        for kind in ("integer", "integer record"):
            rows = [row for row in results["functions"] if (row["program"], row["class"]) == (program, kind)]
            tally = [sum(row["status"] == status for row in rows) for status in STATUSES]
            counts.append([program, kind, len(rows), *tally])
    parts += [table(["Program", "Class", "Functions", *STATUSES], counts), ""]
    parts += [table(
        ["Program", "Function", "Class", "Result", "Changed by -O2", "Loops before, after", "Left in the whole module", "Seconds", "Reason"],
        [[row["program"], f"{row['label']} ({row['function']})", row["class"], row["status"], yes[row.get("changed")],
          "{source}, {target}".format(**row["loops"]) if "loops" in row else None,
          yes[row["left_in_whole_module"]], row["seconds"], row["reason"]] for row in results["functions"]],
    ), "", "## Planted edits", ""]
    parts += [table(
        ["Edit", "Compared", "Expected", "Result", "Seconds", "Reason"],
        [[row["edit"], row["variant"], row["expected"], row["status"], row["seconds"], row["reason"]] for row in results["edits"]],
    ), "", "## Whole module", ""]
    parts += [table(
        ["Program", "Defined", "Left after -O2", "Eliminated"],
        [[program, row["defined"], len(row["left_after_O2"]), len(row["eliminated_by_O2"])] for program, row in results["whole_module"].items()],
    ), "", "## Excluded functions", ""]
    reasons = {}
    for row in results["excluded"]:
        key = (row["program"], row["reason"])
        reasons[key] = reasons.get(key, 0) + 1
    parts += [table(["Program", "Reason", "Functions"], [[*key, count] for key, count in sorted(reasons.items())])]
    parts += ["", "`results.json` names each one.", "", "## Rule", "", "```json", json.dumps(results["rule"], indent=2), "```", ""]
    return "\n".join(parts)


# Faults planted in this reader


def self_test():
    def summary(*counts):
        names = ["correct transformations", "incorrect transformations", "failed-to-prove transformations", "Alive2 errors"]
        return "Summary:\n" + "".join(f"  {count} {name}\n" for count, name in zip(counts, names))

    def said(report, *counts):
        return f"\n{RULE}\ndefine i1 @f() {{\n  ret i1 1\n}}\n=>\ndefine i1 @f() {{\n  ret i1 1\n}}\n{report}\n\n{summary(*counts)}"

    good, bad = said(CORRECT, 1, 0, 0, 0), said(f"{WRONG}\n\nERROR: Value mismatch\n", 0, 1, 0, 0)
    for text, code, expected in [
        (good, 0, "validated"),
        (bad, 0, "refuted"),
        (said("ERROR: Timeout", 0, 0, 1, 0), 0, "undecided"),
        (said("ERROR: Source function is always UB", 0, 0, 1, 0), 0, "undecided"),
        ("ERROR: Unsupported type: x\nERROR: Could not translate 'f' to Alive IR\n" + summary(0, 0, 0, 1), 1, "unsupported"),
        # Exit code 0 proves nothing.
        ("", 0, "tool_failure"),
        (summary(0, 0, 0, 0), 0, "tool_failure"),
        (said(CORRECT, 2, 0, 0, 0), 0, "tool_failure"),
        (good, 1, "tool_failure"),
        (good, -9, "tool_failure"),
        (good + summary(1, 0, 0, 0), 0, "tool_failure"),
        (said(f"{WRONG}\n\nERROR: Value mismatch\n", 1, 0, 0, 0), 0, "tool_failure"),
        (said(CORRECT, 0, 1, 0, 0), 0, "tool_failure"),
        (said("WARNING: Source function is always UB.\n" + CORRECT, 1, 0, 0, 0), 0, "tool_failure"),
        (summary(0, 0, 0, 1), 1, "tool_failure"),
    ]:
        got = classify(text, code)
        assert got[0] == expected, (expected, got, text)
    assert changed(good) is False
    assert changed(good.replace("ret i1 1", "ret i1 0", 1)) is True
    assert changed("") is None

    ir = (
        "%r = type { i64, i1 }\n%n = type { i32, %r }\n%p = type { i32, ptr }\n"
        "; a\ndefine internal i1 @a(i8 %x) {\n  ret i1 %x\n}\n\n"
        "; b\ndefine internal %n @b(%r %x, i64 %y) {\n  ret i1 %x\n}\n"
        "define internal i1 @c(%p %x) {\n  ret i1 %x\n}\n"
        "define void @d() {\n  ret void\n}\n"
    )
    found = definitions(ir)
    assert [item["class"] for item in found] == ["integer", "integer record", "excluded", "excluded"]
    assert [item["label"] for item in found] == ["a", "b", None, None]
    assert found[2]["excluded"] == "its signature uses ptr"
    edit = {"id": "e", "function": "a", "find": "ret i1 %x", "replace": "ret i1 false"}
    edited, name = plant(ir, found, edit)
    assert name == "a" and edited == ir.replace("ret i1 %x", "ret i1 false", 1)
    for change in ({"function": "z"}, {"find": "ret i1 %z"}):
        try:
            plant(ir, found, {**edit, **change})
        except CannotStart:
            continue
        raise AssertionError(f"planted {change}")

    function = {"id": "f", "status": "validated"}
    fault = {"id": "x", "status": "refuted", "expected": "refuted"}
    harmless = {"id": "h", "status": "validated", "expected": "validated"}
    clean = judge([function], [fault, harmless])
    assert clean["valid"] and not clean["stopping_rule_drops_it"]
    missed = judge([function], [{**fault, "status": "validated"}, harmless])
    assert missed["stopping_rule_drops_it"] and missed["faults_validated"] == ["x"]
    unknown = {**function, "status": "undecided"}
    assert judge([function, unknown, unknown], [fault])["stopping_rule_drops_it"]
    assert judge([function], [{**fault, "status": "undecided"}])["faults_not_refuted"] == ["x"]
    assert not judge([function], [fault, {**harmless, "status": "refuted"}])["valid"]
    assert not judge([{**function, "status": "tool_failure"}], [fault])["valid"]


def main():
    if sys.argv[1:] == ["--self-test"]:
        self_test()
        print("self-test passed")
        return 0
    parser = argparse.ArgumentParser(description="Alive2 on Accord's LLVM IR")
    parser.add_argument("wc", type=pathlib.Path)
    parser.add_argument("safety_net", type=pathlib.Path)
    parser.add_argument("out", type=pathlib.Path)
    parser.add_argument("--jobs", type=int, default=max(1, min(4, (os.cpu_count() or 2) // 2)))
    given = parser.parse_args()
    try:
        self_test()
        if given.jobs < 1:
            raise CannotStart("--jobs must be at least 1")
        if (platform.system(), platform.machine()) != ("Linux", "x86_64"):
            raise CannotStart("the protocol is for Linux x86_64")
        if given.out.exists() and (not given.out.is_dir() or any(given.out.iterdir())):
            raise CannotStart(f"{given.out} isn't empty: each run keeps its own results")
        data = {"wc": given.wc.read_bytes(), "safety-net": given.safety_net.read_bytes()}
        programs = {name: text.decode("utf8") for name, text in data.items()}
        frozen = (HERE / "faults.json").read_bytes()
        edits = json.loads(frozen)["edits"]
        # Every edit must apply before Alive2 answers anything.
        for edit in edits:
            plant(programs[edit["program"]], definitions(programs[edit["program"]]), edit)
        tools = find_tools()
        started = time.time()
        functions, excluded, census, edits_run = trial(programs, edits, tools, given.out, given.jobs)
    except (CannotStart, ToolFailed, OSError, UnicodeDecodeError) as error:
        print(f"trial.py: {error}", file=sys.stderr)
        return 2
    results = {
        "started": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(started)),
        "seconds": round(time.time() - started, 1),
        "jobs": given.jobs,
        "machine": platform.platform(),
        "inputs": {name: {"sha256": sha256(content), "bytes": len(content)} for name, content in data.items()},
        "protocol": {"trial.py": sha256(pathlib.Path(__file__).read_bytes()), "faults.json": sha256(frozen)},
        "tools": tools,
        "alive_flags": ALIVE_FLAGS,
        "wall_seconds": WALL_SECONDS,
        "rule": judge(functions, edits_run),
        "functions": functions,
        "edits": edits_run,
        "excluded": excluded,
        "whole_module": census,
    }
    (given.out / "results.json").write_text(json.dumps(results, indent=2) + "\n", "utf8")
    (given.out / "results.md").write_text(report(results), "utf8")
    print(json.dumps(results["rule"], indent=2))
    return 0 if results["rule"]["valid"] else 1


if __name__ == "__main__":
    sys.exit(main())
