"""Compares compiled map and set operations with `model.py`.

    python3 run.py source <accord> <tsc> <new folder> [original]
    python3 run.py native <experimental accord> <new folder>
    python3 run.py faults <experimental accord> <new folder>
    python3 run.py owners <controls accord> <new folder>
    python3 run.py work <experimental accord> <new folder>
    python3 run.py time <experimental accord> <new folder> <seed>

`source` needs a compiler without the experiment. With `original` it expects
the three deviations of `982de87a`, which this experiment recorded, and
without it none. `owners` needs the compiler `controls.diff` gives, and the
others the one `experiment.diff` gives. `work` counts and `time` times the
same workloads, in builds of their own, and each writes a CSV file to its
folder. ACCORD_Z3, ACCORD_CVC5, ACCORD_CLANG and ACCORD_NODE are set as
AGENTS.md says. Exits 1 at any result that isn't expected here.
"""
import collections
import concurrent.futures as futures
import json
import os
from pathlib import Path
import random
import re
import shutil
import subprocess
import sys

import model

HERE = Path(__file__).resolve().parent
CONFIGURATIONS = [(layout, dispatch) for layout in ("split", "tree") for dispatch in ("direct", "callback")]

wrong = []


def expect(label, got, want, quiet=False):
    good = got == want
    if not good:
        wrong.append(label)
        print(f"WRONG {label}: {str(got)[:110]!r} where {str(want)[:110]!r} is expected")
    elif not quiet:
        print(f"ok    {label}")
    return good


def run(args, cwd, env=None, **options):
    env = {**os.environ, **(env or {})}
    try:
        done = subprocess.run([str(a) for a in args], cwd=cwd, env=env, capture_output=True, timeout=120, **options)
    except subprocess.TimeoutExpired:
        # A planted fault can leave a program that never ends.
        return "no end", "", ""
    return done.returncode, done.stdout.decode("utf-8", "replace"), done.stderr.decode("utf-8", "replace")


def histories(seeds, length=250):
    for kind in ("ints", "rows", "places"):
        for keys in (6, 64):
            for seed in range(seeds):
                yield f"{kind}/{keys}/{seed}", *model.history(kind, seed, length, keys)


SHAPES = "TTFFFTTTFFF " * 100 + "\n"
SINGLE = {
    "operations": model.OPERATIONS, "effects": model.EFFECTS, "operand": model.OPERAND,
    "ownership": model.OWNERSHIP, "shapes": SHAPES,
}

# What each lookup's obligation must come to. The check is of the source,
# so no native layout or lowering can change it.
GUARDS = {
    "guarded": ("m: Map<i64, Bool>, k: i64", "if k in m { m[k] } else { false }", "proved"),
    "unguarded": ("m: Map<i64, Bool>, k: i64", "m[k]", "refuted"),
    "other": ("m: Map<i64, Bool>, n: Map<i64, Bool>, k: i64", "if k in n { m[k] } else { false }", "refuted"),
}


def source(accord, tsc, out, which=""):
    """The interpreter, the obligations and the generated TypeScript."""
    if which not in ("", "original"):
        sys.exit(f"no such compiler: {which}")
    original = which == "original"
    for name, (params, body, want) in GUARDS.items():
        (out / f"{name}.accord").write_text(f"fn read({params}) -> Bool {{ {body} }}\n")
        _, receipt, _ = run([accord, "check", f"{name}.accord", "--cross-check"], out)
        found = [line.split(" ")[0] for line in receipt.splitlines() if "`m[k]` is a key of its map" in line
                 and line.startswith(("proved ", "refuted "))]
        expect(f"obligation: {name}", found, [want])
    (out / "package.json").write_text('{"type": "module"}')
    settings = Path(tsc).absolute().parents[2] / "tsconfig.json"
    config = {"extends": str(settings), "include": ["*/*.ts"]}
    (out / "tsconfig.json").write_text(json.dumps(config))
    programs = [*SINGLE, "histories"]
    for name in programs:
        shutil.copy(HERE / "programs" / f"{name}.accord", out)
        code, _, words = run([accord, "build", f"{name}.accord", "--out", name], out)
        expect(f"TypeScript builds: {name}", (code, words), (0, ""))
    code, words, _ = run([tsc, "-p", "tsconfig.json"], out)
    # At first `keys` of a map or set of `u8` gave a plain array where the
    # module declares a `Uint8Array`.
    lines = [line for line in words.splitlines() if line[:1] != " "]
    expect("TypeScript type checks" + (" but for keys of `u8`" if original else ""),
           (code != 0, [re.sub(r"\(.*?: error (TS\d+):.*", r" \1", line) for line in lines]),
           (True, ["operations/operations.ts TS2740"]) if original else (False, []))
    # At first a function called `read` met the generated module's own
    # `read$` once the module indexed a text.
    clash = out / "clash"
    clash.mkdir()
    (clash / "clash.accord").write_text('pub fn read(t: Text) -> Text { if length(t) > 0 { t[0] } else { "" } }\n')
    (clash / "package.json").write_text('{"type": "module"}')
    (clash / "tsconfig.json").write_text(json.dumps({"extends": str(settings), "include": ["out/*.ts"]}))
    expect("clash builds", run([accord, "build", "clash.accord", "--out", "out"], clash)[0], 0)
    code, words, _ = run([tsc, "-p", "tsconfig.json"], clash)
    expect("a function called `read`" + (" clashes" if original else ""),
           (code != 0, sorted(set(re.findall(r"error TS2300: (.*)", words))) if original else words),
           (True, ["Duplicate identifier 'read$'."]) if original else (False, ""))
    node = os.environ.get("ACCORD_NODE", "node")
    for name, want in SINGLE.items():
        # At first both executors swapped the operands of map and set
        # membership.
        if name == "effects" and original:
            want = model.EFFECTS_SWAPPED
        expect(f"interpreter: {name}", run([accord, "run", f"{name}.accord"], out), (0, want, ""))
        expect(f"TypeScript: {name}", run([node, f"{name}/accord-main.ts"], out), (0, want, ""))
    ran = list(histories(5))

    def both(history):
        _, args, _ = history
        return (run([accord, "run", "histories.accord", *args], out),
                run([node, "histories/accord-main.ts", *args], out))

    with futures.ThreadPoolExecutor() as pool:
        for (label, args, want), (interpreted, node_ran) in zip(ran, pool.map(both, ran)):
            expect(f"interpreter: {label}", interpreted, (0, want, ""), True)
            expect(f"TypeScript: {label}", node_ran, (0, want, ""), True)
    print(f"      {len(ran)} histories of 250 operations in each executor")


def compile_native(accord, out, name, layout, dispatch, build="plain", **more):
    """The executable, or the build's words. `build` is `plain`, `observe`
    (counters, holders and structure) or `sanitize`."""
    folder = out / "-".join([name, layout, dispatch, build, *more.values()])
    folder.mkdir(parents=True)
    shutil.copy(HERE / "programs" / f"{name}.accord", folder)
    env = {"ACCORD_PROBE_LAYOUT": layout, "ACCORD_PROBE_DISPATCH": dispatch}
    if build != "plain":
        env[f"ACCORD_PROBE_{build.upper()}"] = "1"
    env |= {f"ACCORD_PROBE_{key.upper()}": value for key, value in more.items()}
    code, _, words = run([accord, "build", f"{name}.accord", "--target", "native", "--out", "bin"], folder, env)
    return folder / "bin" / name if code == 0 else f"{code}: {words}"


def observed(executable, args):
    """A run, and what the observer said of it."""
    report = executable.parent / f"report-{abs(hash(tuple(args)))}"
    ran = run([executable, *args], executable.parent, {"ACCORD_PROBE_OUT": str(report)})
    lines = report.read_text().splitlines() if report.exists() else ["no report"]
    report.unlink(missing_ok=True)
    return ran, lines


def native(accord, out):
    jobs = [(name, layout, dispatch, build)
            for name in (*SINGLE, "histories") for layout, dispatch in CONFIGURATIONS
            for build in ("plain", "observe", "sanitize")]
    jobs += [("stops", *configuration, build) for configuration in CONFIGURATIONS for build in ("plain", "sanitize")]
    with futures.ThreadPoolExecutor() as pool:
        built = dict(zip(jobs, pool.map(lambda job: compile_native(
            accord, out, *job, **({"unproved": "1"} if job[0] == "stops" else {})), jobs)))
    failed = {job: words for job, words in built.items() if isinstance(words, str)}
    if not expect("native builds", failed, {}):
        return
    for name, want in SINGLE.items():
        for layout, dispatch in CONFIGURATIONS:
            label = f"{name} {layout} {dispatch}"
            for build in ("plain", "sanitize"):
                got = run([built[name, layout, dispatch, build]], out)
                expect(f"{build}: {label}", got, (0, want, ""), build == "sanitize")
            got, report = observed(built[name, layout, dispatch, "observe"], [])
            expect(f"observe: {label}", got, (0, want, ""), True)
            steps = {"ownership": 5, "shapes": 100}.get(name, 0)
            expect(f"holders: {label}", violations(report), [], True)
            expect(f"steps: {label}", sum(line.startswith("step ") for line in report), steps, True)
    # Left to right, and the first operand that can't be evaluated stops.
    for which, message in model.STOPS.items():
        want = (4, "", f"stops.accord: {message}\n") if message else (0, "10\n", "")
        for configuration in CONFIGURATIONS:
            for build in ("plain", "sanitize"):
                executable = built["stops", *configuration, build]
                got = run([executable, which], out, {"ASAN_OPTIONS": "detect_leaks=1"})
                # An intentional stop exits without unwinding. Report live
                # allocations separately, then verify the stop's exit status
                # and exact diagnostic with only the leak check disabled.
                if (build == "sanitize" and message and got[0] == 1
                        and got[1] == "" and got[2].startswith(want[2])
                        and "ERROR: LeakSanitizer: detected memory leaks" in got[2]
                        and "ERROR: AddressSanitizer" not in got[2]):
                    print(f"      live at stop {which} {configuration}: {got[2].strip().splitlines()[-1]}")
                    got = run([executable, which], out, {"ASAN_OPTIONS": "detect_leaks=0"})
                expect(f"stop {which} {configuration} {build}", got, want, True)
        code, stdout, stderr = run([accord, "run", "stops.accord", which],
                                   built["stops", *CONFIGURATIONS[0], "plain"].parents[1],
                                   {"ACCORD_PROBE_UNPROVED": "1"})
        # The experiment is built on the original compiler, whose interpreter
        # evaluates the map of `k in m` first.
        swapped = (4, "", f"stops.accord: {model.OVER['r']}\n") if which == "has" else want
        expect(f"interpreter stop {which}", (code, stdout, stderr), swapped, True)
    ran = list(histories(60))
    steps = 0

    def all_builds(history):
        _, args, _ = history
        results = []
        for configuration in CONFIGURATIONS:
            for build in ("plain", "sanitize"):
                results.append((configuration, build, run([built["histories", *configuration, build], *args], out), None))
            results.append((configuration, "observe",
                            *observed(built["histories", *configuration, "observe"], args)))
        return results

    with futures.ThreadPoolExecutor() as pool:
        for (label, args, want), results in zip(ran, pool.map(all_builds, ran)):
            puts = sum(arg[0] == "p" for arg in args[1:])
            for configuration, build, got, report in results:
                expect(f"{build}: {label} {configuration}", got, (0, want, ""), True)
                if report is not None:
                    expect(f"holders: {label} {configuration}", violations(report), [], True)
                    seen = sum(line.startswith("step ") for line in report)
                    steps += seen
                    expect(f"steps: {label} {configuration}", seen, puts, True)
    print(f"      {len(ran)} histories of 250 operations, in 4 configurations and 3 builds; {steps} heap checks")


def violations(report):
    return [line for line in report if line.startswith(("held ", "structure ", "no report"))]


# Each fault the experimental compiler can plant, the program that meets it,
# the check that must reject it and what that check must find. `contents` is
# the output against the model, `holders` the count of each value against who
# holds it, `structure` the layout's own rules, `exit` the runtime's count of
# values alive at exit, `sanitizer` a report of AddressSanitizer. Where
# `passes` names a check, that check alone would have missed the fault, which
# is why there are two.
#
# A fault is caught only by the failure written here. A crash, a run without
# end, another report or another output is a wrong result, even in the build
# whose check should have failed.
Fault = collections.namedtuple("Fault", "name program check passes finds")
Seen = collections.namedtuple("Seen", "code stdout stderr report")

# What AddressSanitizer says of each. The last is a read through a null
# pointer, or of a field a few bytes past one, in the words of either system.
FREED = "heap-use-after-free on address "
OVERFLOW = "heap-buffer-overflow on address "
NOWHERE = "(?:SEGV|access-violation) on unknown address 0x0*[0-9a-f]{1,3} "

FAULTS = [
    Fault("wrong-operand", "operand", "contents", "holders", lambda want, got: got == model.OPERAND_SWAPPED),
    Fault("reversed-effects", "effects", "contents", "holders", lambda want, got: got == model.EFFECTS_REVERSED),
    # Without its guard a lookup reads the null pointer that says the key is
    # missing. Where LLVM sees that no program may, it drops that case, and
    # split arrays read outside their values instead.
    Fault("no-guard", "stops", "sanitizer", "", {"split": f"{OVERFLOW}|{NOWHERE}", "tree": NOWHERE}),
    Fault("lost-child", "histories", "contents", "holders", model.lost),
    Fault("extra-retain", "histories", "holders", "contents", "leak"),
    Fault("held-until-exit", "histories", "holders", "contents exit", "kept"),
    Fault("missing-retain", "histories", "sanitizer", "", {"split": FREED, "tree": FREED}),
    Fault("nested-leak", "ownership", "holders", "contents", "leak"),
    Fault("borrowed-key", "histories", "sanitizer", "", {"split": FREED, "tree": FREED}),
    Fault("reversed-order", "operations", "contents", "holders", lambda want, got: got == model.OPERATIONS_REVERSED),
    Fault("shared-skip", "shapes", "contents", "holders", model.skipped),
    Fault("no-balance", "shapes", "structure", "contents holders", r"structure step \d+: \d+ against \d+"),
]

HOLDS = re.compile(r"held step \d+: a value counts (\d+), (\d+) values and (\d+) variables hold it")


def unlike(fault, layout, seen, want):
    """How a run differs from what `fault` must cause there, or nothing."""
    code, stdout, stderr, report = seen
    if fault.check == "sanitizer":
        found = re.search(r"ERROR: AddressSanitizer: (.*)", stderr)
        if not found or not re.match(fault.finds[layout], found[1]):
            return f"AddressSanitizer reports {found[1][:60] if found else 'nothing'}"
        # It stops the program with 1. What was written before is right.
        return "" if code == 1 and want.startswith(stdout) else f"exit code {code}, or wrong output before the report"
    # A leak alone changes how a run ends, and only in these words.
    ends = (4, True) if fault.finds == "leak" else (0, True)
    said = re.fullmatch(rf"{fault.program}\.accord: the native runtime stopped: values never freed: [1-9]\d*\n", stderr)
    if (code, bool(said) if code else stderr == "") != ends:
        return f"ends with {code}: {stderr[:80]!r}"
    if report and report[0] == "no report":
        return "no report"
    held, broken = ([line for line in report if line.startswith(word)] for word in ("held ", "structure "))
    if fault.check == "contents":
        if held or broken:
            return f"the observer reports {(held + broken)[0]!r}"
        return "" if stdout != want and fault.finds(want, stdout) else f"output {stdout[:60]!r}"
    if stdout != want:
        return f"output {stdout[:60]!r}"
    if fault.check == "structure":
        odd = [line for line in broken if not re.fullmatch(fault.finds, line)] + held
        return repr(odd[0]) if odd else "" if broken else "no structure is broken"
    # Each of these counts is above who holds the value, never below.
    counts = [HOLDS.fullmatch(line) for line in held]
    odd = [line for line, m in zip(held, counts) if not m or int(m[1]) <= int(m[2]) + int(m[3])] + broken
    return repr(odd[0]) if odd else "" if held else "every count is right"


def passed(check, seen, want):
    """Whether a check on its own accepts a run."""
    return {
        "contents": seen.stdout == want,
        "holders": seen.report[:1] != ["no report"] and not any(line.startswith("held ") for line in seen.report),
        "exit": (seen.code, seen.stderr) == (0, ""),
    }[check]


def faults(accord, out):
    label, history, wanted = next(h for h in histories(1) if h[0] == "rows/64/0")
    jobs = [(fault, layout, dispatch) for fault in FAULTS for layout, dispatch in CONFIGURATIONS
            # Split arrays have nothing to balance.
            if (fault.name, layout) != ("no-balance", "split")]

    def make(job):
        fault, layout, dispatch = job
        return compile_native(accord, out, fault.program, layout, dispatch,
                              "sanitize" if fault.check == "sanitizer" else "observe", fault=fault.name,
                              **({"unproved": "1"} if fault.program == "stops" else {}))

    with futures.ThreadPoolExecutor() as pool:
        built = list(pool.map(make, jobs))
    for (fault, layout, dispatch), executable in zip(jobs, built):
        if isinstance(executable, str):
            expect(f"{fault.name} {layout} {dispatch} builds", executable, "")
            continue
        args = history if fault.program == "histories" else ["missing"] if fault.program == "stops" else []
        want = wanted if fault.program == "histories" else SINGLE.get(fault.program, "")
        if fault.check == "sanitizer":
            seen = Seen(*run([executable, *args], out), [])
        else:
            ran, report = observed(executable, args)
            seen = Seen(*ran, report)
        why = unlike(fault, layout, seen, want)
        missed = [check for check in fault.passes.split() if not passed(check, seen, want)]
        expect(f"{fault.name} {layout} {dispatch}: rejected by {fault.check}", why or missed, [])
    print(f"      {len(FAULTS)} faults in {len(jobs)} combinations")


# A lookup whose value is said to live in the key and not in the map, for each
# kind of key and value: what the ownership checks must say of it, and what
# happens when they are left out. A key that is counted can be alive when the
# map isn't, one that isn't counted keeps nothing alive, and a value that
# isn't counted is copied, so the program is right all the same.
OWNERS = {
    "counted-key": ("Text", "decimal(7)", "Text", "decimal(9)", "which doesn't hold it", FREED),
    "uncounted-key": ("i64", "7", "Text", "decimal(9)", "which holds no reference", FREED),
    "uncounted-value": ("i64", "7", "i64", "9", "which doesn't hold it", ""),
}


def owner_program(key, k, value, v):
    show = "v" if value == "Text" else "decimal(v)"
    other = "decimal(0)" if value == "Text" else "0"
    return f"""runtime fn write_stdout(text: Text) -> Bool / {{ stdout }}
fn held(m: Map<{key}, {value}>, k: {key}) -> {value} {{ if k in m {{ m[k] }} else {{ {other} }} }}
fn main(args: List<Text>) -> i32 / {{ stdout }} {{
    let v = held(m: insert(Map.empty, {k}, {v}), k: {k})
    if write_stdout(text: {show}) {{ 0 }} else {{ 1 }}
}}
"""


def owners(accord, out):
    for name, (*program, says, finds) in OWNERS.items():
        for layout, dispatch in CONFIGURATIONS:
            def made(**more):
                folder = out / "-".join([name, layout, dispatch, *more])
                folder.mkdir()
                (folder / "held.accord").write_text(owner_program(*program))
                env = {"ACCORD_PROBE_LAYOUT": layout, "ACCORD_PROBE_DISPATCH": dispatch, "ACCORD_PROBE_SANITIZE": "1"}
                env |= {f"ACCORD_PROBE_{key.upper()}": value for key, value in more.items()}
                built = run([accord, "build", "held.accord", "--target", "native", "--out", "bin"], folder, env)
                return built, folder / "bin" / "held"

            label = f"{name} {layout} {dispatch}"
            (code, _, words), executable = made()
            if expect(f"{label}: the right owner builds", (code, words), (0, ""), True):
                expect(f"{label}: the right owner runs", run([executable], out), (0, "9", ""))
            (code, _, words), executable = made(fault="wrong-owner")
            refused = re.search(r"compiler fault: held: b\d+: %\d+ borrows from operand 1, (.*?); this is a bug", words)
            expect(f"{label}: the wrong owner is refused", (code, refused and refused[1], executable.exists()),
                   (101, says, False))
            # The check of counts alone accepts it, and only a run shows it.
            (code, _, words), executable = made(fault="wrong-owner", unchecked="1")
            if expect(f"{label}: unchecked, it builds", (code, words), (0, ""), True):
                code, stdout, stderr = run([executable], out)
                found = re.search(r"ERROR: AddressSanitizer: (.*)", stderr)
                got = (code, bool(found and re.match(finds, found[1])), stdout) if finds else (code, stderr, stdout)
                expect(f"{label}: unchecked, {'it reads freed memory' if finds else 'the copy is right'}", got,
                       (1, True, "") if finds else (0, "", "9"))


# The workloads, each as its name, the map's size and how often it repeats.
SIZES = (4, 32, 256, 2048)
REPEATED = ("small", "replace", "versions", "hits", "misses", "apart", "shared", "keys", "sizes")


def counted_repeats(name, size):
    """How often a counted run repeats. The first made 100 repeats at every
    size, which at 256 and 2,048 entries ask only for the keys inserted
    first. Those lie nearest a tree's root. So a workload that goes round
    the keys goes round them all."""
    return -(-100 // size) * size if name in ("replace", "hits", "misses") else 100


def workloads(repeat):
    for size in SIZES:
        for name in ("grow", "duos"):
            yield name, size, 0
        for name in REPEATED:
            yield name, size, repeat(name, size)


def marked(executable, workload):
    """What a run wrote, and its two marks' time and counters."""
    name, size, n = workload
    ran, report = observed(executable, [name, "x" * size, "x" * n])
    marks = [line.split(" ")[2:] for line in report if line.startswith("mark ")]
    return ran, [[int(word) for word in mark if word] for mark in marks]


def work(accord, out):
    """Counters. Both ways of calling must do the same work."""
    built = {c: compile_native(accord, out, "workloads", *c, "observe") for c in CONFIGURATIONS}
    for configuration, executable in built.items():
        if not expect(f"builds: {configuration}", isinstance(executable, str), False):
            print(executable)
            return
    columns = [*model.EVENTS, "alive", "alive_bytes"]
    rows = [",".join(["workload", "size", "repeats", "layout", "dispatch", *columns])]
    for workload in workloads(counted_repeats):
        name, size, n = workload
        counted = {}
        for layout, dispatch in CONFIGURATIONS:
            label = f"{name} {size} {layout} {dispatch}"
            ran, marks = marked(built[layout, dispatch], workload)
            expect(f"output: {label}", ran, (0, str(model.workload(*workload)), ""), True)
            start, end = marks
            counts = [b - a for a, b in zip(start[1:], end[1:])]
            counted[layout, dispatch] = counts
            events = dict(zip(columns, counts))
            del events["alive"], events["alive_bytes"]
            for law, holds in model.laws(name, layout, size, n, events).items():
                expect(f"{law}: {label} {events}", holds, True, True)
            rows.append(",".join(map(str, [name, size, n, layout, dispatch, *counts])))
        for layout in ("split", "tree"):
            expect(f"same work: {name} {size} {layout}", counted[layout, "callback"], counted[layout, "direct"], True)
    (out / "work.csv").write_text("\n".join(rows) + "\n")
    print(f"      {len(rows) - 1} runs counted")


def repeats(name, size):
    """How often to repeat, bounded by what an argument can hold. Some runs
    still last only microseconds, as `time.csv` shows."""
    if name in ("hits", "misses"):
        return 100000
    if name == "small":
        return 20000 if size == 4 else 2000 if size == 32 else 200 if size == 256 else 10
    if name in ("replace", "versions"):
        return 20000 if size <= 256 else 5000
    return max(200, 100000 // size)


AGAIN = {("split", "again"): ("split", "direct")}


def time(accord, out, seed, blocks=15):
    """Times uncounted builds, in blocks that each run every configuration
    of a workload once, in an order drawn anew from `seed`. The split arrays
    called directly run twice, the second time as `again`, which shows how
    far two runs of one executable differ. Exploratory: it can show a
    way of calling to matter, not choose a layout."""
    built = {c: compile_native(accord, out, "workloads", *c) for c in CONFIGURATIONS}
    draw = random.Random(int(seed))
    rows = ["workload,size,repeats,block,place,layout,dispatch,nanoseconds"]
    # What a size read costs is lost in the loop round it.
    jobs = [w for w in workloads(repeats) if w[0] != "sizes"]
    wanted = {workload: str(model.workload(*workload)) for workload in jobs}
    for block in range(blocks):
        for workload in draw.sample(jobs, len(jobs)):
            for place, configuration in enumerate(draw.sample([*CONFIGURATIONS, ("split", "again")], 5)):
                ran, marks = marked(built[AGAIN.get(configuration, configuration)], workload)
                expect(f"output: {workload} {configuration}", ran, (0, wanted[workload], ""), True)
                rows.append(",".join(map(str, [*workload, block, place, *configuration, marks[1][0] - marks[0][0]])))
    (out / "time.csv").write_text("\n".join(rows) + "\n")
    print(f"      {len(rows) - 1} runs timed")


def main():
    command, *rest = sys.argv[1:]
    more = [rest.pop()] if command == "time" or command == "source" and len(rest) == 4 else []
    paths = [Path(p).absolute() for p in rest]
    out = paths[-1]
    out.mkdir(parents=True)
    {"source": source, "native": native, "faults": faults, "owners": owners, "work": work, "time": time}[command](*paths, *more)
    print(f"{len(wrong)} unexpected results")
    sys.exit(bool(wrong))


if __name__ == "__main__":
    main()
