"""Replay the wc comparisons in a fresh directory. See README.md."""

import ctypes as ct
from ctypes import wintypes
import hashlib
import json
import os
from pathlib import Path
import random
import statistics
import subprocess
import sys
import time

if sys.platform == "linux":
    import resource


VARIANTS = ("native", "rust-o2", "rust-checked", "rust-stock")
INDEXING = ("native", "optimized", "rust-o2", "rust-checked")
MIB = 1024 * 1024
DISABLE = "glibc.cpu.hwcaps=-AVX2,-SSE2"


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def fixtures(folder, inventory):
    line = b"0123456789 abcdefghijklmnopqrstuvwxyz ".ljust(79, b"x") + b"\n"
    data = {
        "small.txt": (line, 51, b"last".ljust(16, b".")),
        "mixed.bin": (random.Random(1402).randbytes(MIB), 64, b"\0\xff\ntrail"),
        "lines.txt": (line * 16384, 204, line * 13107 + b"0123456789abcdefend"),
        "empty.bin": (b"", 1, b""),
        "edge.bin": (b"a" * 65535 + b"\n\n", 1, b"\r\n\0\xff"),
        "long.bin": (b"x" * 65536, 2, b"x"),
    }
    for item in inventory:
        path = folder / item["file"]
        block, repeats, tail = data[path.name]
        with path.open("xb") as f:
            for _ in range(repeats):
                f.write(block)
            f.write(tail)
        if digest(path) != item["sha256"] or path.stat().st_size != item["size"]:
            raise ValueError(f"wrong fixture bytes for {path.name}")


def environment(variant):
    env = os.environ.copy()
    for key in ("POSIXLY_CORRECT", "GLIBC_TUNABLES", "LANGUAGE", "LC_CTYPE"):
        env.pop(key, None)
    env.update(LANG="C", LC_ALL="C")
    if variant != "rust-stock":
        env["GLIBC_TUNABLES"] = DISABLE
    return env


def counters(process, before):
    if sys.platform == "linux":
        # The runner waits for one child at a time. Linux block I/O counts
        # exclude cache hits, so they cannot check the number of bytes read.
        after = resource.getrusage(resource.RUSAGE_CHILDREN)
        return dict(user_ms=(after.ru_utime - before.ru_utime) * 1000,
                    kernel_ms=(after.ru_stime - before.ru_stime) * 1000)
    # CPython on Windows retains its process handle after communicate().
    handle = wintypes.HANDLE(int(process._handle))
    kernel = ct.WinDLL("kernel32", use_last_error=True)
    io = (ct.c_uint64 * 6)()
    times = [ct.c_uint64() for _ in range(4)]
    if not kernel.GetProcessIoCounters(handle, ct.byref(io)):
        raise ct.WinError(ct.get_last_error())
    if not kernel.GetProcessTimes(handle, *(ct.byref(v) for v in times)):
        raise ct.WinError(ct.get_last_error())
    return dict(read_ops=io[0], read_bytes=io[3], kernel_ms=times[2].value / 10000,
                user_ms=times[3].value / 10000)


def run(exe, folder, log, item, phase, index, slot):
    variant = exe.parent.name
    name, size, lines = item["file"], item["size"], item["lines"]
    width = len(str(size))
    expected = f"{lines:{width}} {size:{width}} {name}\n".encode("ascii")
    args = [str(exe), "-lc", name]
    env = environment(variant)
    before = resource.getrusage(resource.RUSAGE_CHILDREN) if sys.platform == "linux" else None
    start = time.perf_counter_ns()
    process = subprocess.Popen(args, cwd=folder, env=env, stdin=subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    timeout = False
    try:
        out, err = process.communicate(timeout=30)
    except subprocess.TimeoutExpired:
        timeout = True
        process.kill()
        out, err = process.communicate()
    elapsed = time.perf_counter_ns() - start
    row = dict(variant=variant, input=name, phase=phase, round=index, slot=slot,
               wall_ns=elapsed, code=process.returncode, timeout=timeout,
               stdout=out.decode("ascii", "backslashreplace"),
               stderr=err.decode("ascii", "backslashreplace"), **counters(process, before))
    print(json.dumps(row), file=log, flush=True)
    short_read = sys.platform == "win32" and row["read_bytes"] < size
    if timeout or process.returncode or err or out != expected or short_read:
        raise RuntimeError(f"invalid run, see {log.name}")
    return elapsed / 1e6


def main(root, folder, variants):
    inventory = json.loads(Path(__file__).with_name("inventory.json").read_text())
    cases = inventory["fixtures"]
    folder.mkdir()
    fixtures(folder, cases)
    program = "wc.exe" if sys.platform == "win32" else "wc"
    binaries = [root / name / program for name in variants]
    for exe in binaries:
        name = exe.parent.name
        print(name, digest(exe))
        if name.startswith("rust-"):
            debug = subprocess.run([exe, "--debug", "-lc", "edge.bin"], cwd=folder,
                                   env=environment(name), capture_output=True, check=True,
                                   timeout=30).stderr.decode().strip()
            if debug != inventory["dispatch"][name]:
                raise RuntimeError(f"hardware dispatch differs from this trial: {debug}")

    def order(i):
        return [binaries[(j + i) % 4] for j in (0, 1, 3, 2)]

    samples = {}
    with (folder / "runs.jsonl").open("x", encoding="utf-8") as log:
        for item in cases[3:] + cases[:3]:
            for exe in binaries:
                run(exe, folder, log, item, "check", 0, 0)
        for item in cases[:3]:
            for i in range(2):
                for slot, exe in enumerate(order(i)):
                    run(exe, folder, log, item, "warm", i, slot)
        for item in reversed(cases[1:3]):
            buf = bytearray(65536)
            reads = []
            for _ in range(5):
                total = 0
                start = time.perf_counter_ns()
                with (folder / item["file"]).open("rb", buffering=0) as f:
                    while n := f.readinto(buf):
                        total += n
                reads.append((time.perf_counter_ns() - start) / 1e6)
                if total != item["size"]:
                    raise RuntimeError("short read")
            print("Read control (ms)", item["file"], reads)
            for i in range(5):
                for slot, exe in enumerate(order(i)):
                    run(exe, folder, log, item, "profile", i, slot)
        for i in range(12):
            for offset in range(3):
                item = cases[(i + offset) % 3]
                for slot, exe in enumerate(order(i)):
                    ms = run(exe, folder, log, item, "timed", i, slot)
                    samples.setdefault((item["file"], exe.parent.name), []).append(ms)
    for item in cases:
        if digest(folder / item["file"]) != item["sha256"]:
            raise ValueError("fixture changed during measurement")
    for key, times in samples.items():
        print(*key, "median / min / max (ms)", statistics.median(times), min(times), max(times))


if __name__ == "__main__":
    if sys.platform not in ("win32", "linux") or sys.implementation.name != "cpython" or sys.version_info < (3, 11):
        sys.exit("Use CPython 3.11 or newer on Windows or Linux.")
    if len(sys.argv) < 3 or sys.argv[3:] not in ([], ["--indexing"]):
        sys.exit("Usage: python measure.py <build-folder> <new-results-folder> [--indexing]")
    main(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve(),
         INDEXING if sys.argv[3:] else VARIANTS)
