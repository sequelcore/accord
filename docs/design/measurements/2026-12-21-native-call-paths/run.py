"""Builds, checks, counts and times the two map layouts under each kind of call.

    python3 run.py native <accord> <new folder> [no-sanitizer]
    python3 run.py faults <accord> <new folder>
    python3 run.py reader <accord> <original accord> <inputs> <new folder>
    python3 run.py work   <accord> <inputs> <new folder>
    python3 run.py build  <accord> <cargo target folder> <mimalloc source> <new folder>
    python3 run.py dispatch <built>
    python3 run.py scaling <built>
    python3 run.py load   <file>
    python3 run.py time   <built> <inputs> <new csv> <seed> <load file> [suite...]
    python3 run.py memory <built> <inputs> <new csv>

`accord` is the experimental compiler: the first experiment's
`experiment.diff`, then `calls.diff`. `inputs` is described in README.md.
The solvers, clang and Node are set as AGENTS.md says. Beside this folder
must be a copy of the first experiment's, whose programs, model and checks
this one uses. Exits 1 at any result that isn't expected here.
"""
import concurrent.futures as futures
import ctypes
import hashlib
import json
import os
from pathlib import Path
import random
import re
import shutil
import statistics
import subprocess
import sys
import types

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "2026-12-21-native-map-swap"))
import run as kit  # noqa: E402
import model  # noqa: E402

expect = kit.expect
LAYOUTS = ("split", "tree")
THIRD = ("inline", "noinline", "indirect")
EVERY = ("direct", *THIRD, "callback")
PADS = (0, 16, 32, 48, 1040)
WINDOWS = os.name == "nt"
EXE = ".exe" if WINDOWS else ""
CPU = 4


def workload(name, size, n):
    """What `workloads.accord` writes: the first model's, with this folder's
    two new workloads."""
    if name == "once":
        a = 0
        for _ in range(n):
            a = model.mixed(a, 7)
        return a
    if name == "duos":
        one = model.workload("duos", size, 0)
        a = 0
        for _ in range(n):
            a = model.mixed(a, one)
        return a
    return model.workload(name, size, n)


def arguments(name, size, n):
    # An argument can't be as long as some repeats are.
    return [name, "x" * size, "k" * (n // 1000) if n >= 1000 and n % 1000 == 0 else "x" * n]


def tool(name):
    """An LLVM tool of the same release as clang."""
    return Path(os.environ["ACCORD_CLANG"]).with_name(name + EXE)


def must(args, cwd, env=None):
    done = subprocess.run([str(a) for a in args], cwd=cwd, env={**os.environ, **(env or {})}, capture_output=True)
    if done.returncode:
        sys.exit(f"{args}\n{done.stdout.decode('utf-8', 'replace')}{done.stderr.decode('utf-8', 'replace')}")
    return done.stdout.decode("utf-8", "replace")


def package(folder, checkout):
    """The generator's receipt reader and the JSON package, unchanged, with
    `reader.accord` as their `main`."""
    generator = checkout / "conformance/programs/e2-materials"
    shutil.copytree(checkout / "conformance/packages/e2-data", folder / "packages/e2-data")
    at = folder / "reader"
    at.mkdir()
    for name in ("wire.accord", "text.accord"):
        shutil.copy(generator / name, at)
    shutil.copy(HERE / "programs/reader.accord", at / "main.accord")
    (at / "accord.toml").write_text('[package]\nname = "receipt"\n\n[dependencies]\njson = { path = "../packages/e2-data/json" }\n')
    return at


def emit(accord, folder, program, layout, dispatch, build="plain"):
    """The IR and executable of one of this folder's two programs."""
    folder.mkdir(parents=True)
    if program == "reader":
        source = package(folder, checkout_of(accord))
    else:
        source = Path(shutil.copy(HERE / "programs" / f"{program}.accord", folder))
    env = {"ACCORD_PROBE_LAYOUT": layout, "ACCORD_PROBE_DISPATCH": dispatch}
    if build != "plain":
        env[f"ACCORD_PROBE_{build.upper()}"] = "1"
    must([accord, "build", source.name, "--target", "native", "--out", "bin"], folder, env)
    return folder / "bin" / f"{program}.ll", folder / "bin" / f"{program}{EXE}"


def checkout_of(accord):
    """The tree the experimental compiler was built from."""
    for parent in accord.parents:
        for tree in (parent, parent / "probe"):
            if (tree / "conformance/packages/e2-data").is_dir():
                return tree
    sys.exit("no checkout above the experimental compiler")


def native(accord, out, *flags):
    kit.CONFIGURATIONS = [(layout, dispatch) for layout in LAYOUTS for dispatch in THIRD]
    # No fault is planted here, so a program that takes long isn't endless.
    def start(*args, **options):
        env = dict(options.pop("env"))
        if WINDOWS and "ASAN_OPTIONS" in env:
            # AddressSanitizer can't look for leaks there, and stops if asked.
            env["ASAN_OPTIONS"] = "detect_leaks=0"
        return subprocess.run(*args, **{**options, "env": env, "timeout": 1800})

    kit.subprocess = types.SimpleNamespace(run=start, TimeoutExpired=subprocess.TimeoutExpired)
    if flags:
        # Where clang can't link the sanitized runtime, its place is taken by
        # a second plain build, so the counts of results stay comparable.
        compile_native = kit.compile_native
        kit.compile_native = lambda a, o, n, l, d, build="plain", **more: compile_native(
            a, o / build, n, l, d, "plain" if build == "sanitize" else build, **more)
    original = kit.compile_native

    def suffixed(*args, **more):
        built = original(*args, **more)
        return built if isinstance(built, str) else built.with_name(built.name + EXE)

    kit.compile_native = suffixed
    kit.native(accord, out)


def faults(accord, out):
    kit.CONFIGURATIONS = [(layout, dispatch) for layout in LAYOUTS for dispatch in THIRD]
    kit.faults(accord, out)


def cased(inputs):
    return [("walk", inputs / "R12.json", 60), ("walk", inputs / "json.json", 4),
            ("walk", inputs / "materials.json", 1), ("parse", inputs / "observations.json", 4)]


def flattened(value, at=""):
    """The facts the reader gives of a definition: each path below it, with
    the raw value or the opening of an object or array."""
    if value in ({}, []) and isinstance(value, (dict, list)):
        yield at, "[]" if isinstance(value, list) else "{}"
    elif isinstance(value, dict):
        yield at, "{"
        for key, inner in value.items():
            yield from flattened(inner, f"{at}/{key}")
    elif isinstance(value, list):
        yield at, "["
        for k, inner in enumerate(value):
            yield from flattened(inner, f"{at}/{k:06}")
    else:
        yield at, value[1:] if isinstance(value, str) and value[:1] == "\0" else json.dumps(value, ensure_ascii=False)


def kept(at):
    """Whether the reader keeps the fact at this path of a definition."""
    first, *rest = at.split("/")
    leaf = at.rsplit("/", 1)[-1]
    deep = len(rest)
    if not rest:
        return True
    if first in ("types", "parameters", "scope", "runtime_dependencies", "trusted_axioms"):
        return deep <= 4
    if first in ("examples", "specification", "not_proved"):
        return deep == 1 or deep == 2 and leaf in ("run", "text", "kind")
    if first == "obligations":
        return (deep == 1 or deep == 2 and leaf in ("outcome", "counterexample", "stand_in")
                or deep == 3 and rest[1] == "stand_in")
    return deep == 1 and leaf in {"openness": ("open", "determined", "free"), "strength": ("survivors",)}.get(first, ())


def walked(path):
    """The definitions' facts in the reader's output, from the receipt."""
    number = "\0".__add__
    receipt = json.loads(path.read_text(encoding="utf-8"), parse_int=number, parse_float=number)
    out = []
    for i, definition in enumerate(receipt["definitions"]):
        facts = [(at[1:], raw) for at, raw in flattened(definition) if at and kept(at[1:])]
        out.append(f"definition {i} {len(facts)}")
        out += [f"  {at}={raw}" for at, raw in sorted(facts, key=lambda fact: fact[0].encode())]
    return out


def rebuilt(lines):
    """The JSON value a parsed document's nodes hold, numbers as written."""
    nodes, last = {}, None
    root = int(lines[0].split(" ")[1])
    for line in lines[1:]:
        if line.startswith("  "):
            key, _, at = line[2:].rpartition("=")
            if isinstance(nodes[last], list):
                assert int(key) == len(nodes[last]), "a place out of order"
                nodes[last].append(int(at))
            else:
                assert not nodes[last] or list(nodes[last])[-1].encode() < key.encode(), "a name out of order"
                nodes[last][key] = int(at)
            continue
        _, at, kind, *rest = line.split(" ", 3)
        assert last is None or last < int(at), "a node out of order"
        last = int(at)
        nodes[last] = {"null": None, "true": True, "false": False, "array": [], "object": {}}.get(kind, (kind, rest and rest[0]))

    def value(at):
        node = nodes.pop(at)
        if isinstance(node, dict):
            return {key: value(inner) for key, inner in node.items()}
        if isinstance(node, list):
            return [value(inner) for inner in node]
        return node

    whole = value(root)
    assert not nodes, "nodes that belong to nothing"
    return whole


def parsed(path):
    def tagged(value):
        if isinstance(value, dict):
            return {k: tagged(v) for k, v in value.items()}
        if isinstance(value, list):
            return [tagged(v) for v in value]
        if isinstance(value, str):
            return ("number", value[1:]) if value[:1] == "\0" else ("text", value)
        return value

    number = "\0".__add__
    return tagged(json.loads(path.read_text(encoding="utf-8"), parse_int=number, parse_float=number))


def reader(accord, original, inputs, out):
    """The generator's reader natively, against the receipts and documents
    read by Python and against the original compiler's two executors."""
    node = os.environ.get("ACCORD_NODE", "node")
    (out / "package.json").write_text('{"type": "module"}')
    source = package(out, checkout_of(accord))
    must([original, "build", source.name, "--out", "ts"], out)
    built = {(layout, dispatch, build): emit(accord, out / f"{layout}-{dispatch}-{build}", "reader", layout, dispatch, build)[1]
             for layout in LAYOUTS for dispatch in EVERY for build in ("plain", "observe")}
    for what, path, _ in cased(inputs):
        label = f"{what} {path.name}"
        code, wanted, words = kit.run([original, "run", source.name, what, path, "x"], out)
        expect(f"interpreter runs: {label}", (code, words), (0, ""))
        expect(f"TypeScript: {label}", kit.run([node, "ts/accord-main.ts", what, path, "x"], out), (0, wanted, ""))
        lines = wanted.splitlines()
        if what == "walk":
            facts = [line for line in lines[1:] if line.startswith(("  ", "definition "))]
            expect(f"facts are the receipt's: {label}", facts, walked(path))
        else:
            expect(f"nodes are the document's: {label}", rebuilt(lines), parsed(path))
        for (layout, dispatch, build), executable in built.items():
            # Observed builds keep all freed memory, too much on the largest.
            if build == "observe" and path.name == "materials.json":
                continue
            for n in ("x", "xxx"):
                got, report = kit.observed(executable, [what, path, n])
                expect(f"{build} {layout} {dispatch}: {label}", got, (0, wanted, ""), True)
                expect(f"holders {layout} {dispatch}: {label}", kit.violations(report), [], True)
        digest = hashlib.sha256(wanted.encode()).hexdigest()
        print(f"      {label}: {len(lines)} lines, sha256 {digest[:16]}")


def counted(name, size):
    """How often the counted runs repeat. The first made 100 repeats at every
    size, which at 256 and 2,048 entries ask only for the keys inserted first.
    Those lie nearest a tree's root. So a workload that goes round the keys
    goes round them all, as the timed runs do."""
    return -(-100 // size) * size if name in ("replace", "hits", "misses", "once") else 100


COUNTED = [(w, s, counted(w, s)) for s in (4, 32, 256, 2048)
           for w in ("small", "replace", "versions", "hits", "misses", "once", "apart", "shared", "keys", "duos")]


def work(accord, inputs, out):
    """Counters. Every way of calling must do the same work."""
    columns = [*model.EVENTS, "alive", "alive_bytes", "peak_bytes"]
    rows = [",".join(["workload", "size", "repeats", "layout", "dispatch", *columns])]
    built = {(p, layout, dispatch): emit(accord, out / f"{p}-{layout}-{dispatch}", p, layout, dispatch, "observe")[1]
             for p in ("workloads", "reader") for layout in LAYOUTS for dispatch in EVERY}
    jobs = [("workloads", (w, s, n), arguments(w, s, n), (0, str(workload(w, s, n)), "")) for w, s, n in COUNTED]
    jobs += [("reader", (what, path.stem, 1), [what, path, "x"], None)
             for what, path, _ in cased(inputs) if path.name != "materials.json"]
    for program, key, args, want in jobs:
        for layout in LAYOUTS:
            seen = []
            for dispatch in EVERY:
                label = f"{key} {layout} {dispatch}"
                ran, report = kit.observed(built[program, layout, dispatch], args)
                expect(f"output: {label}", ran if want else ran[0], want or 0, True)
                marks = [[int(x) for x in line.split(" ")[2:]] for line in report if line.startswith("mark ")]
                # The peak is the process's own, not a difference.
                counts = [b - a for a, b in zip(marks[0][1:-1], marks[1][1:-1])] + [marks[1][-1]]
                seen.append(counts)
                rows.append(",".join(map(str, [*key, layout, dispatch, *counts])))
                events = dict(zip(columns, counts))
                if program == "workloads" and key[0] not in ("apart", "shared", "duos", "small"):
                    of = "misses" if key[0] == "once" else key[0]
                    for law, holds in model.laws(of, layout, key[1], key[2], events).items():
                        expect(f"{law}: {label} {events}", holds, True, True)
            expect(f"same work: {key} {layout}", all(counts == seen[0] for counts in seen), True, True)
    (out / "work.csv").write_text("\n".join(rows) + "\n", newline="\n")
    print(f"      {len(rows) - 1} runs counted")


# Building the timed executables. Each is compiled here from the IR `accord`
# wrote, with `accord`'s own clang flags, so that only the padding, the flag
# for branches and the runtime library differ.

BRANCHLESS = ["-mllvm", "-x86-cmov-converter=false"]


def member(archive):
    """The runtime's own object, beside those of Rust's standard library."""
    found = [m for m in must([tool("llvm-ar"), "t", archive], archive.parent).splitlines() if ".accord_runtime." in m]
    expect(f"{archive.name}: the runtime is one object", len(found), 1, True)
    return found[0]


def runtimes(target, mimalloc, out):
    """The runtime libraries: as Accord builds it, from the same Rust
    compiled by clang's LLVM, and over mimalloc."""
    builds = [p for p in (target / "release/build").glob("accord-*/output") if "RUNTIME_LINK" in p.read_text()]
    newest = max(builds, key=lambda p: p.stat().st_mtime)
    said = dict(line.removeprefix("cargo::rustc-env=").split("=", 1) for line in newest.read_text().splitlines()
                if line.startswith("cargo::rustc-env="))
    link = []
    for library in said["ACCORD_RUNTIME_LINK"].split():
        if library == "/defaultlib:msvcrt":
            link.append("-fms-runtime-lib=dll")
        else:
            link.append(f"-l{library.removesuffix('.lib')}" if library.endswith(".lib") else library)
    system = out / "system.a"
    shutil.copy(said["ACCORD_RUNTIME_LIBRARY"], system)
    # Run there, rustup takes the toolchain the checkout pins.
    source = checkout_of(target)
    rustc = ["rustc", "--edition", "2024", "--crate-type", "staticlib", "--crate-name", "accord_runtime",
             "-C", "panic=abort", "-C", "opt-level=3", "-C", "codegen-units=1", "-C", "debuginfo=0"]
    lib = source / "crates/accord-runtime/src/lib.rs"
    must([*rustc, "--cfg", "probe_mimalloc", "-o", out / "mimalloc.a", lib], source)
    must([*rustc, "-C", "no-prepopulate-passes", f"--emit=llvm-bc={out / 'runtime.bc'}", lib], source)
    clang = os.environ["ACCORD_CLANG"]
    own = member(system)
    must([clang, "-O3", "-Wno-override-module", "-c", "runtime.bc", "-o", own], out)
    shutil.copy(system, out / "clang.a")
    must([tool("llvm-ar"), "r", "clang.a", own], out)
    must([clang, "-O3", "-DNDEBUG", "-DMI_STATIC_LIB", *(["-fms-runtime-lib=dll"] if WINDOWS else ["-fPIC"]),
          "-I", mimalloc / "include", "-c", mimalloc / "src/static.c", "-o", "mimalloc.o"], out)
    for name, wants in (("system", False), ("clang", False), ("mimalloc", True)):
        own = member(out / f"{name}.a")
        must([tool("llvm-ar"), "x", f"{name}.a", own], out)
        symbols = {line.split()[-1] for line in must([tool("llvm-nm"), own], out).splitlines() if " U " in line}
        expect(f"{name}: allocator called", ("mi_malloc" in symbols, "malloc" in symbols), (wants, not wants))
    extra = ["-ladvapi32", "-lbcrypt", "-lpsapi", "-lshell32", "-luser32"] if WINDOWS else []
    return {"system": ["system.a", *link], "clang": ["clang.a", *link], "mimalloc": ["mimalloc.a", "mimalloc.o", *link, *extra]}


# Which executables each suite needs: a program, its allocators and its
# configurations. A configuration is a layout and a way of calling, which can
# end in `-cmov` for the flag above, `23` for the runtime from clang.
REPEATED = {"inline-again": "inline"}
ISOLATED = ("direct", *THIRD, "callback", "callback23", "inline-cmov", "indirect-cmov", "inline-again")
SHORT = ("inline", "indirect", "callback", "inline-again")

SUITES = {
    "isolation": ("workloads", ("system",), ISOLATED, 30, [
        *((w, size, n) for w in ("hits", "misses") for size, n in ((4, 4000000), (256, 1000000), (2048, 800000))),
        # There are fewer than 1,000,003 different keys.
        *(("once", size, 900000) for size in (4, 256, 2048))]),
    "operations": ("workloads", ("system", "mimalloc"), SHORT, 20, [
        ("small", 4, 100000), ("small", 32, 10000), ("small", 256, 1000), ("small", 2048, 160),
        ("replace", 32, 200000), ("replace", 256, 200000), ("replace", 2048, 40000), ("versions", 2048, 8000),
        ("duos", 256, 200), ("duos", 2048, 10), ("apart", 2048, 5000), ("shared", 2048, 50000), ("keys", 2048, 100000)]),
    "reader": ("reader", ("system", "mimalloc"), SHORT, 20, None),
    "rational": ("replay", ("system", "mimalloc"), ("inline", "indirect", "inline-again"), 10, [
        ("bump", "D0", 1), ("bump", "D2", 1), ("bump", "D6", 1),
        *((w, size, 200000) for w in ("hits", "misses") for size in (4, 256, 2048))]),
}


def executable(built, program, layout, dispatch, allocator, pad):
    return built / "bin" / f"{program}-{layout}-{dispatch}-{allocator}-{pad}{EXE}"


def replay(built, allocator, pad):
    return built / "bin" / f"replay-{allocator}-{pad}{EXE}"


def build(accord, target, mimalloc, out):
    libs = out / "libs"
    libs.mkdir()
    (out / "bin").mkdir()
    links = runtimes(target, mimalloc, libs)
    clang = os.environ["ACCORD_CLANG"]
    jobs = []
    for program in ("workloads", "reader"):
        for layout in LAYOUTS:
            for dispatch in EVERY:
                ir, whole = emit(accord, out / "ir" / f"{program}-{layout}-{dispatch}", program, layout, dispatch)
                text = ir.read_text(encoding="utf-8")
                for pad in PADS:
                    padded = ir.with_name(f"pad-{pad}.ll")
                    # Before every function, so that all of them move.
                    skip = f'module asm ".text"\nmodule asm ".skip {pad}, 0xCC"\n' if pad else ""
                    padded.write_text(skip + text, encoding="utf-8", newline="\n")
                    jobs.append((program, layout, dispatch, "system", pad, padded, []))
                    if program == "workloads" and dispatch in ("inline", "indirect"):
                        jobs.append((program, layout, f"{dispatch}-cmov", "system", pad, padded, BRANCHLESS))
                    if program == "workloads" and dispatch == "callback":
                        jobs.append((program, layout, "callback23", "clang", pad, padded, []))
                    if dispatch in SHORT:
                        jobs.append((program, layout, dispatch, "mimalloc", pad, padded, []))

    def compile(job):
        program, layout, dispatch, runtime, pad, ir, flags = job
        allocator = "mimalloc" if runtime == "mimalloc" else "system"
        whole = executable(out, program, layout, dispatch, allocator, pad)
        options = ["-O2", "-Wno-override-module", *flags]
        must([clang, *options, ir, *links[runtime], "-o", whole], libs)
        if pad == 0 and allocator == "system":
            must([clang, *options, "-c", ir, "-o", whole.with_suffix(".o")], libs)
            listing = must([tool("llvm-objdump"), "-dr", "--no-show-raw-insn", whole.with_suffix(".o")], libs)
            whole.with_suffix(".s").write_text(listing, newline="\n")

    with futures.ThreadPoolExecutor(6) as pool:
        list(pool.map(compile, jobs))
    for name in ("system", "clang"):
        own = member(libs / f"{name}.a")
        must([tool("llvm-ar"), "x", f"{name}.a", own], libs)
        (libs / f"{name}.s").write_text(must([tool("llvm-objdump"), "-dr", "--no-show-raw-insn", own], libs), newline="\n")
    if not WINDOWS:
        # Only the name of the IR's file differs, which stripping removes.
        def stripped(path):
            must([tool("llvm-strip"), "-s", path, "-o", libs / "stripped"], libs)
            return (libs / "stripped").read_bytes()

        same = [stripped(executable(out, p, layout, d, "system", 0)) == stripped(out / "ir" / f"{p}-{layout}-{d}/bin" / p)
                for p in ("workloads", "reader") for layout in LAYOUTS for d in EVERY]
        expect("unpadded executables are those `accord build` links, once stripped", all(same), True)
    for allocator in ("system", "mimalloc"):
        flags = f"-C link-arg={(libs / 'mimalloc.o').as_posix()}" if allocator == "mimalloc" else ""
        if WINDOWS and flags:
            flags += " -C link-arg=advapi32.lib -C link-arg=bcrypt.lib -C link-arg=psapi.lib -C link-arg=shell32.lib -C link-arg=user32.lib"
        made = out / f"replay-{allocator}"
        places = []
        for pad in PADS:
            must(["cargo", "build", "--locked", "--release", "--manifest-path", HERE / "replay/Cargo.toml", "--target-dir", made,
                  *(["--features", "mimalloc"] if flags else [])], checkout_of(accord), {"RUSTFLAGS": flags, "REPLAY_PAD": str(pad)})
            own = replay(out, allocator, pad)
            shutil.copy(made / "release" / f"replay{EXE}", own)
            places.append(int(must([own, "place"], out)))
        expect(f"replay, {allocator}: its code moves by each offset", [(at - places[0]) % 4096 for at in places], list(PADS))
    print(f"      {len(jobs)} executables, and {2 * len(PADS)} of the replay")


def functions(listing):
    """Each function of a listing, by name, as its instructions."""
    found, at = {}, None
    for line in listing.splitlines():
        head = re.match(r"[0-9a-f]+ <(.+)>:", line)
        if head:
            at = found.setdefault(head[1], [])
        elif at is not None:
            at.append(line)
    return found


def dispatch(built):
    """How the optimized code reaches the typed functions."""
    pointer = re.compile(r"\b(?:callq?|jmpq?)\s+\*")
    call = re.compile(r"\b(?:callq?|jmp)\s+\S+ <([^+>]+)[+>]")
    moved = re.compile(r"(?:IMAGE_REL|R_X86_64)\S*\s+([^\s+-]+)")
    typed = re.compile(r"accord\.map\.(?:key|value)\.\w+\.at\.")

    def by_pointer(code):
        return sum(bool(pointer.search(line)) for body in code.values() for line in body)

    def by_name(code):
        found = 0
        for name, body in code.items():
            for line, after in zip(body, [*body[1:], ""]):
                target = call.search(line)
                # Where the linker fills in the target, the next line has it.
                target = target and (moved.search(after) or target)
                # A jump within a function isn't a call.
                found += bool(target and target[1] != name and typed.match(target[1]))
        return found

    for program in ("workloads", "reader"):
        for layout in LAYOUTS:
            other = None
            for way in (*EVERY, *(("inline-cmov", "indirect-cmov") if program == "workloads" else ())):
                code = functions((built / "bin" / f"{program}-{layout}-{way}-system-0.s").read_text())
                through, calls = by_pointer(code), by_name(code)
                # The reader releases some values by pointer in every build,
                # as `direct`, the first, shows.
                other = through if other is None else other
                right = {"noinline": through == other and calls > 0, "indirect": calls == 0 and through > other,
                         "indirect-cmov": calls == 0 and through > other,
                         # LLVM may inline here, and in the larger program can
                         # judge that one of the calls isn't worth it.
                         "inline": through == other and calls <= (program == "reader"),
                         }.get(way, through == other and calls == 0)
                expect(f"{program} {layout} {way}: {through} calls by pointer, {calls} by name", right, True)
            expect(f"{program} {layout}: calls by pointer that no map makes", other, 0 if program == "workloads" else 2)
    for name in ("system", "clang"):
        code = functions((built / "libs" / f"{name}.s").read_text())
        for layout in LAYOUTS:
            # The tree's insert is a loop in a function of its own.
            for operation in ("find", "insert" if layout == "split" else "4Kind4grow", "compare"):
                symbol = next(s for s in code if operation in s and (f"accord_{layout}" in s or "4Kind" in operation))
                through = by_pointer({symbol: code[symbol]})
                expect(f"runtime from {name}, {symbol}: {through} calls by pointer", through > 0, True)


GROWTH = 1.6


def growth(times):
    """What the times at half, all and twice the repeats show. The check asks
    that all of them take over 1.6 times as long as half. The third time only
    says why one fails: with a fixed cost, the last repeats, twice as many,
    still add about twice the time, and with a removed loop they don't."""
    half, whole, twice = times
    if whole / half > GROWTH:
        return "grows"
    first, second = whole - half, twice - whole
    return "fixed cost" if first > 0 and second / first > GROWTH else "no growth"


def scaling(built):
    """Whether twice the repeats take twice as long. A loop whose work LLVM
    did once, or not at all, would not. A fixed cost fails too: a ratio of
    such times isn't one of the work. Repeat the workload more often, or
    leave it out."""
    pinned()
    ways = [(suite, allocator, layout, way) for suite in ("isolation", "operations") for allocator in SUITES[suite][1]
            for layout in LAYOUTS for way in SUITES[suite][2] if way not in REPEATED]
    for suite, allocator, layout, way in ways:
        found = {}
        for name, size, n in SUITES[suite][4]:
            # `once` hasn't the keys for twice its repeats.
            counts = (n // 4, n // 2, n) if name == "once" else (n // 2, n, 2 * n)
            # The least of nine, which other work on the machine disturbs least.
            runs = [[sampled(command(built, None, "workloads", allocator, (name, size, k), layout, way, 0),
                             built / "scaling.report", {})[0] for k in counts] for _ in range(9)]
            times = [min(column) for column in zip(*runs)]
            # More than twice is no sign of it: split arrays copy a history of
            # versions whole for each new one.
            found[f"{name} {size}"] = growth(times), *(round(t / 1e6, 2) for t in times)
        failed = {cell: got for cell, got in found.items() if got[0] != "grows"}
        expect(f"{suite} {allocator} {layout} {way}, ms at half, all and twice: {found}", failed, {})


def pinned():
    if WINDOWS:
        kernel = ctypes.windll.kernel32
        kernel.GetCurrentProcess.restype = ctypes.c_void_p
        kernel.SetProcessAffinityMask.argtypes = [ctypes.c_void_p, ctypes.c_size_t]
        if not kernel.SetProcessAffinityMask(kernel.GetCurrentProcess(), 1 << CPU):
            sys.exit("no affinity")
    else:
        os.sched_setaffinity(0, {CPU})


def command(built, inputs, program, allocator, cell, layout, way, pad):
    """The process for one sample, and what it must write."""
    way = REPEATED.get(way, way)
    name, size, n = cell
    if program == "replay":
        ops = inputs / f"{size if name == 'bump' else 'D2'}.ops"
        rest = [ops, inputs / f"{size}.expected"] if name == "bump" else [ops, size, n]
        return [replay(built, allocator, pad), layout, way, name, *rest]
    args = [name, inputs / f"{size}.json", "x" * n] if program == "reader" else arguments(name, size, n)
    return [executable(built, program, layout, way, allocator, pad), *args]


def cells_of(suite, inputs):
    if suite == "reader":
        return [(what, path.stem, n) for what, path, n in cased(inputs)]
    return SUITES[suite][4]


def sampled(args, report, env):
    """The nanoseconds between a program's marks, and its output."""
    report.unlink(missing_ok=True)
    options = {"creationflags": subprocess.HIGH_PRIORITY_CLASS} if WINDOWS else {}
    done = subprocess.run([str(a) for a in args], env={**os.environ, **env, "ACCORD_PROBE_OUT": str(report)},
                          capture_output=True, **options)
    if done.returncode or done.stderr:
        sys.exit(f"{args[0]} {[str(a)[:40] for a in args[1:]]}: {done.returncode} {done.stderr[:300]}")
    if "replay" in Path(args[0]).name:
        # It checks its own results and stops at a wrong one.
        return int(done.stdout), b""
    marks = [int(line.split(" ")[2]) for line in report.read_text().splitlines() if line.startswith("mark ")]
    return marks[1] - marks[0], done.stdout


def wanted_of(built, inputs, suite, program, cell):
    if program == "replay":
        return b""
    if program == "workloads":
        return str(workload(*cell)).encode()
    # `reader` compared this output with Python's reading and the other two
    # executors'. Here every sample must give it again.
    args = command(built, inputs, program, "system", (cell[0], cell[1], 1), "split", "direct", 0)
    return subprocess.run([str(a) for a in args], capture_output=True, check=True).stdout


def time(built, inputs, csv, seed, readings, *suites):
    pinned()
    draw = random.Random(int(seed))
    report = csv.with_suffix(".report")
    quiet = Quiet(Path(readings))
    rows = again = 0
    with open(csv, "x", encoding="utf-8", newline="\n") as file:
        file.write("suite,allocator,workload,size,repeats,block,placement,attempt,busy,place,layout,dispatch,nanoseconds\n")
        for suite in suites or SUITES:
            program, allocators, ways, blocks, _ = SUITES[suite]
            cells = [(allocator, cell) for allocator in allocators for cell in cells_of(suite, inputs)]
            wanted = {cell: wanted_of(built, inputs, suite, program, cell) for _, cell in cells}
            configurations = [(layout, way) for layout in LAYOUTS for way in ways]
            for block in range(blocks):
                pad = PADS[block % len(PADS)]
                for allocator, cell in draw.sample(cells, len(cells)):
                    # A group in which the machine turned busy is run again.
                    # Every attempt is written; the last is the one used.
                    for attempt in range(100):
                        quiet.wait()
                        start, group = quiet.end(), []
                        for place, (layout, way) in enumerate(draw.sample(configurations, len(configurations))):
                            # Moves the stack, which starts below the environment.
                            env = {"ACCORD_PROBE_FILL": "x" * draw.randrange(4096)}
                            taken, said = sampled(command(built, inputs, program, allocator, cell, layout, way, pad), report, env)
                            if said != wanted[cell]:
                                sys.exit(f"wrong output: {suite} {cell} {layout} {way}")
                            group.append((place, layout, way, taken))
                        busy = max(quiet.lines(start, 1))
                        for row in group:
                            file.write(",".join(map(str, [suite, allocator, *cell, block, pad, attempt, busy, *row])) + "\n")
                        rows += len(group)
                        if busy < quiet.BUSY:
                            break
                        again += 1
                    else:
                        sys.exit("the machine never stayed quiet")
            print(f"      {suite} done, {rows} runs so far, {again} groups run again", flush=True)
    report.unlink(missing_ok=True)


def load(path):
    """Writes how busy the whole machine is, as a percentage, four times a
    second until stopped. It runs on Windows, whose count includes WSL."""
    from time import sleep

    def counts():
        times = [ctypes.c_uint64() for _ in range(3)]
        ctypes.windll.kernel32.GetSystemTimes(*map(ctypes.byref, times))
        idle, kernel, user = (t.value for t in times)
        return idle, kernel + user

    # The machine mustn't sleep while this runs.
    ctypes.windll.kernel32.SetThreadExecutionState(0x80000001)
    before = counts()
    with open(path, "w", encoding="ascii", newline="\n") as file:
        while True:
            sleep(0.25)
            now = counts()
            file.write(f"{100 * (1 - (now[0] - before[0]) / max(1, now[1] - before[1])):.0f}\n")
            file.flush()
            before = now


class Quiet:
    """Runs a group of samples only while the rest of the machine is quiet."""

    # The sample itself keeps one of twelve processors, or 8%, busy.
    START, BUSY = 15, 25

    def __init__(self, path):
        self.path = path

    def lines(self, start, least):
        """What the load was from `start`, once `least` readings are in."""
        from time import sleep
        while True:
            with open(self.path, encoding="ascii") as file:
                file.seek(start)
                found = file.read()
            readings = [int(line) for line in found.split("\n")[:-1]]
            if len(readings) >= least:
                return readings
            sleep(0.1)

    def end(self):
        return self.path.stat().st_size

    def wait(self):
        """Until a second and a half has passed below the limit."""
        for _ in range(9600):
            if max(self.lines(self.end(), 6)) < self.START:
                return
        sys.exit("the machine was busy for four hours")


def peak(args):
    """A process's largest resident memory, in bytes."""
    if not WINDOWS:
        # Linux counts what a process held before it became this program. GNU
        # time is small, and Python isn't, so time starts it.
        done = subprocess.run(["/usr/bin/time", "-f", "%M", *map(str, args)], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        if done.returncode:
            sys.exit(f"{args[0]}: {done.returncode}")
        return int(done.stderr) * 1024
    process = subprocess.Popen([str(a) for a in args], stdout=subprocess.DEVNULL)
    process.wait()
    # PROCESS_MEMORY_COUNTERS: two 32-bit counts, then the peak.
    counters = (ctypes.c_size_t * 9)()
    read = ctypes.windll.psapi.GetProcessMemoryInfo
    read.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_uint32]
    if not read(int(process._handle), counters, ctypes.sizeof(counters)):
        sys.exit("no memory counters")
    if process.returncode:
        sys.exit(f"{args[0]}: {process.returncode}")
    return counters[1]


def memory(built, inputs, csv):
    rows = ["suite,allocator,workload,size,repeats,layout,run,peak_bytes"]
    for suite in ("operations", "reader", "rational"):
        program, allocators, _, _, _ = SUITES[suite]
        for allocator in allocators:
            for cell in cells_of(suite, inputs):
                for layout in LAYOUTS:
                    for k in range(5):
                        found = peak(command(built, inputs, program, allocator, cell, layout, "inline", 0))
                        rows.append(",".join(map(str, [suite, allocator, *cell, layout, k, found])))
    with open(csv, "x", encoding="utf-8", newline="\n") as file:
        file.write("\n".join(rows) + "\n")


def main():
    what, *rest = sys.argv[1:]
    # How many of a command's arguments are paths, and whether the last of
    # them is a folder to make.
    paths, makes = {"native": (2, True), "faults": (2, True), "reader": (4, True), "work": (3, True), "build": (4, True),
                    "dispatch": (1, False), "scaling": (1, False), "load": (1, False), "time": (3, False), "memory": (3, False)}[what]
    at = [Path(p).absolute() for p in rest[:paths]]
    if makes:
        at[-1].mkdir(parents=True)
    {"native": native, "faults": faults, "reader": reader, "work": work, "build": build,
     "dispatch": dispatch, "scaling": scaling, "load": load, "time": time, "memory": memory}[what](*at, *rest[paths:])
    print(f"{len(kit.wrong)} unexpected results")
    sys.exit(bool(kit.wrong))


if __name__ == "__main__":
    main()
