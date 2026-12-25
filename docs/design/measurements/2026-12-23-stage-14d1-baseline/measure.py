"""Stage 14d.1 baseline profiler for wc, e2-scorer, and e2-materials.

Separates checking (cold and warm ledger), native compilation, startup, and
execution across all three Stage 14 workloads, recording wall time, CPU time,
peak working set (RSS), I/O counters, and output verification for every run.
"""

import csv
import ctypes as ct
from ctypes import wintypes
import hashlib
import json
import os
from pathlib import Path
import random
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

MIB = 1024 * 1024


class ProcessMemoryCounters(ct.Structure):
    _fields_ = [
        ("cb", wintypes.DWORD),
        ("PageFaultCount", wintypes.DWORD),
        ("PeakWorkingSetSize", ct.c_size_t),
        ("WorkingSetSize", ct.c_size_t),
        ("QuotaPeakPagedPoolUsage", ct.c_size_t),
        ("QuotaPagedPoolUsage", ct.c_size_t),
        ("QuotaPeakNonPagedPoolUsage", ct.c_size_t),
        ("QuotaNonPagedPoolUsage", ct.c_size_t),
        ("PagefileUsage", ct.c_size_t),
        ("PeakPagefileUsage", ct.c_size_t),
    ]


def win32_counters(process):
    handle = wintypes.HANDLE(int(process._handle))
    kernel = ct.WinDLL("kernel32", use_last_error=True)
    psapi = ct.WinDLL("psapi", use_last_error=True)
    io = (ct.c_uint64 * 6)()
    times = [ct.c_uint64() for _ in range(4)]
    mem = ProcessMemoryCounters()
    mem.cb = ct.sizeof(ProcessMemoryCounters)
    if not kernel.GetProcessIoCounters(handle, ct.byref(io)):
        raise ct.WinError(ct.get_last_error())
    if not kernel.GetProcessTimes(handle, *(ct.byref(v) for v in times)):
        raise ct.WinError(ct.get_last_error())
    if not psapi.GetProcessMemoryInfo(handle, ct.byref(mem), mem.cb):
        raise ct.WinError(ct.get_last_error())
    return dict(
        user_ms=round(times[3].value / 10000.0, 3),
        kernel_ms=round(times[2].value / 10000.0, 3),
        peak_rss_bytes=int(mem.PeakWorkingSetSize),
        read_ops=int(io[0]),
        write_ops=int(io[1]),
        read_bytes=int(io[3]),
        write_bytes=int(io[4]),
    )


def run_cmd(args, cwd, env, timeout=300):
    start = time.perf_counter_ns()
    proc = subprocess.Popen(
        args,
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    out, err = proc.communicate(timeout=timeout)
    wall_ms = (time.perf_counter_ns() - start) / 1e6
    stats = win32_counters(proc) if sys.platform == "win32" else {}
    return proc.returncode, out, err, round(wall_ms, 3), stats


def clean_env():
    env = os.environ.copy()
    for key in ("POSIXLY_CORRECT", "GLIBC_TUNABLES", "LANGUAGE", "LC_CTYPE"):
        env.pop(key, None)
    env.update(LANG="C", LC_ALL="C")
    return env


def make_wc_fixtures(folder):
    """Exact 14b fixture recipe (small 4 KiB, mixed 64 MiB+8, lines 256 MiB+3, empty 0 B)."""
    line = b"0123456789 abcdefghijklmnopqrstuvwxyz ".ljust(79, b"x") + b"\n"
    specs = {
        "empty.bin": (b"", 1, b"", 0),
        "small.txt": (line, 51, b"last".ljust(16, b"."), 51),
        "mixed.bin": (random.Random(1402).randbytes(MIB), 64, b"\0\xff\ntrail", None),
        "lines.txt": (line * 16384, 204, line * 13107 + b"0123456789abcdefend", 204 * 16384 + 13107),
    }
    meta = {}
    for name, (block, repeats, tail, lines) in specs.items():
        path = folder / name
        with path.open("wb") as f:
            for _ in range(repeats):
                f.write(block)
            f.write(tail)
        size = path.stat().st_size
        if lines is None:
            lines = block.count(b"\n") * repeats + tail.count(b"\n")
        width = len(str(size))
        expected = f"{lines:{width}} {size:{width}} {name}\n".encode("ascii")
        meta[name] = dict(path=path, size=size, lines=lines, expected=expected)
    return meta


def copy_program_without_ledger(src, dst):
    if dst.exists():
        shutil.rmtree(dst)
    shutil.copytree(src, dst, ignore=shutil.ignore_patterns(".accord"))


def main():
    args_cli = [a for a in sys.argv[1:] if not a.startswith("--")]
    skip_check = "--skip-check" in sys.argv[1:]
    repo = Path(args_cli[0]).resolve()
    accord = Path(args_cli[1]).resolve()
    out_csv = Path(args_cli[2]).resolve()
    env = clean_env()
    exe_suffix = ".exe" if sys.platform == "win32" else ""

    work = Path(tempfile.mkdtemp(prefix="accord-14d1-"))
    rows = []

    def record(workload, phase, case, run_idx, timed, wall_ms, code, out, stats):
        rows.append(
            dict(
                workload=workload,
                phase=phase,
                case=case,
                run=run_idx,
                timed=int(timed),
                wall_ms=wall_ms,
                user_ms=stats.get("user_ms", 0.0),
                kernel_ms=stats.get("kernel_ms", 0.0),
                peak_rss_bytes=stats.get("peak_rss_bytes", 0),
                read_ops=stats.get("read_ops", 0),
                read_bytes=stats.get("read_bytes", 0),
                write_ops=stats.get("write_ops", 0),
                write_bytes=stats.get("write_bytes", 0),
                code=code,
                stdout_sha256=hashlib.sha256(out).hexdigest()[:16],
            )
        )

    try:
        programs = [
            ("wc", repo / "conformance/programs/wc", (0, 3), []),
            ("e2-scorer", repo / "conformance/programs/e2-scorer", (0,), ["--cross-check"]),
            ("e2-materials", repo / "conformance/programs/e2-materials", (0,), ["--cross-check"]),
        ]
        binaries = {}
        binary_sizes = {}

        # Copy shared conformance/packages so relative package paths resolve
        # inside the isolated scratch directory without touching repo ledgers.
        copy_program_without_ledger(
            repo / "conformance/packages", work / "conformance/packages"
        )

        # 1. Checking (cold + warm) and native compilation (warm ledger)
        for name, src, check_ok, check_flags in programs:
            if skip_check:
                prog_copy = src
            else:
                print(f"[14d.1] {name}: cold check...", flush=True)
                prog_copy = work / "conformance/programs" / name
                copy_program_without_ledger(src, prog_copy)

                # Cold check (no .accord ledger)
                code, out, err, wall_ms, stats = run_cmd(
                    [str(accord), "check", str(prog_copy), *check_flags], repo, env, timeout=600
                )
                if code not in check_ok:
                    raise RuntimeError(
                        f"cold check failed for {name} (code={code}): {err.decode('utf-8', 'replace')}"
                    )
                record(name, "check_cold", "check", 0, True, wall_ms, code, out, stats)
                print(f"  check_cold: {wall_ms:.1f} ms (code={code})", flush=True)

                # Warm check (populated .accord ledger): 1 warm-up + 5 timed
                # Note: wc has undecided obligations that re-run on check; cap at 2 warm runs if >10s.
                warm_runs = 6
                for i in range(warm_runs):
                    code, out, err, wall_ms, stats = run_cmd(
                        [str(accord), "check", str(prog_copy), *check_flags], repo, env, timeout=300
                    )
                    if code not in check_ok:
                        raise RuntimeError(
                            f"warm check failed for {name} (code={code}): {err.decode('utf-8', 'replace')}"
                        )
                    record(name, "check_warm", "check", i, i >= 1, wall_ms, code, out, stats)
                    if i == 1 and wall_ms > 10_000:
                        print(f"  check_warm: {wall_ms:.1f} ms (uncached undecided obligations; stopping warm loop early)", flush=True)
                        break
                else:
                    print(f"  check_warm (5 runs): last={wall_ms:.1f} ms", flush=True)

            # Native compilation (warm ledger): 1 warm-up + 5 timed
            print(f"[14d.1] {name}: compile_native...", flush=True)
            for i in range(6):
                out_dir = work / "bin" / f"{name}-{i}"
                code, out, err, wall_ms, stats = run_cmd(
                    [str(accord), "build", str(prog_copy), "--target", "native", "--out", str(out_dir)],
                    repo,
                    env,
                    timeout=300,
                )
                if code != 0:
                    raise RuntimeError(f"native build failed for {name}: {err.decode('utf-8', 'replace')}")
                record(name, "compile_native", "build", i, i >= 1, wall_ms, code, out, stats)
                if i == 5:
                    exe = out_dir / f"{name}{exe_suffix}"
                    binaries[name] = exe
                    binary_sizes[name] = exe.stat().st_size
                if i == 1 and wall_ms > 20_000:
                    exe = out_dir / f"{name}{exe_suffix}"
                    binaries[name] = exe
                    binary_sizes[name] = exe.stat().st_size
                    print(f"  compile_native: {wall_ms:.1f} ms (slow build; stopping loop early)", flush=True)
                    break
            else:
                print(f"  compile_native (5 runs): last={wall_ms:.1f} ms", flush=True)

        # 2. wc startup & execution (14b fixtures)
        wc_dir = work / "wc-fixtures"
        wc_dir.mkdir()
        wc_meta = make_wc_fixtures(wc_dir)
        wc_exe = binaries["wc"]
        for phase, case_name, n_warm, n_timed in [
            ("startup", "empty.bin", 2, 12),
            ("execute", "small.txt", 2, 12),
            ("execute", "mixed.bin", 2, 12),
            ("execute", "lines.txt", 2, 12),
        ]:
            info = wc_meta[case_name]
            for i in range(n_warm + n_timed):
                code, out, err, wall_ms, stats = run_cmd(
                    [str(wc_exe), "-lc", case_name], wc_dir, env, timeout=30
                )
                if code != 0 or err or out != info["expected"]:
                    raise RuntimeError(f"wc {case_name} mismatch: code={code} out={out!r} err={err!r}")
                if sys.platform == "win32" and stats["read_bytes"] < info["size"]:
                    raise RuntimeError(f"wc {case_name} short read: {stats['read_bytes']} < {info['size']}")
                record("wc", phase, case_name, i, i >= n_warm, wall_ms, code, out, stats)

        # 3. e2-scorer startup (--self-test) & execution (3 golden controls, 10k bootstrap draws)
        review = repo / "docs/design/e2-human-review"
        golden_self = json.loads((review / "golden/self-test.json").read_text(encoding="utf-8"))
        golden_control = json.loads((review / "golden/control.json").read_text(encoding="utf-8"))
        controls = golden_self["test_complete_positive_control_and_false_positive_guardrail"]
        scorer_exe = binaries["e2-scorer"]

        for i in range(2 + 12):
            code, out, err, wall_ms, stats = run_cmd(
                [str(scorer_exe), "--self-test"], repo, env, timeout=30
            )
            if code != 0 or err:
                raise RuntimeError(f"e2-scorer --self-test failed: code={code} err={err!r}")
            record("e2-scorer", "startup", "self-test", i, i >= 2, wall_ms, code, out, stats)

        for idx, ctrl in enumerate(controls):
            obs_file = work / f"obs-{idx}.json"
            obs_file.write_text(json.dumps(ctrl["rows"]), encoding="utf-8")
            case_name = f"control-{idx}-pass-{str(ctrl['expected']['pass_mark_met']).lower()}"
            args = [
                str(scorer_exe),
                str(obs_file),
                str(review / "answer-key.json"),
                str(review / "allocation.csv"),
            ]
            for i in range(2 + 7):
                code, out, err, wall_ms, stats = run_cmd(args, repo, env, timeout=60)
                if code != 0 or err:
                    raise RuntimeError(f"e2-scorer {case_name} failed: code={code} err={err!r}")
                parsed = json.loads(out.decode("utf-8"))
                if (
                    parsed["complete"] != ctrl["expected"]["complete"]
                    or parsed["pass_mark_met"] != ctrl["expected"]["pass_mark_met"]
                ):
                    raise RuntimeError(f"e2-scorer {case_name} wrong verdict: {parsed}")
                if idx == 0 and parsed != golden_control:
                    raise RuntimeError(f"e2-scorer control-0 drifted from golden/control.json")
                record("e2-scorer", "execute", case_name, i, i >= 2, wall_ms, code, out, stats)

        # 4. e2-materials execution (full 12 categories, 36 cards, 2 packets, hashes)
        mat_exe = binaries["e2-materials"]
        expected_tail = "PASS: 12 task categories, 36 cards, two readability packets, allocation and hashes (current)."
        for i in range(1 + 5):
            code, out, err, wall_ms, stats = run_cmd([str(mat_exe), str(accord)], repo, env, timeout=120)
            text = out.decode("utf-8", "replace")
            if code != 0 or err or expected_tail not in text:
                raise RuntimeError(f"e2-materials failed: code={code} err={err!r} out={text!r}")
            record("e2-materials", "execute", "verify-materials", i, i >= 1, wall_ms, code, out, stats)

        # Write raw CSV
        out_csv.parent.mkdir(parents=True, exist_ok=True)
        with out_csv.open("w", newline="", encoding="utf-8") as f:
            writer = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
            writer.writeheader()
            writer.writerows(rows)

        # Print summary
        print("\n=== BINARY SIZES ===")
        for name, sz in binary_sizes.items():
            print(f"  {name:14s}: {sz:>10,d} bytes ({sz / MIB:.2f} MiB)")

        print("\n=== TIMED SUMMARY (median [min..max] ms | CPU% | peak RSS MiB) ===")
        groups = {}
        for r in rows:
            if not r["timed"]:
                continue
            key = (r["workload"], r["phase"], r["case"])
            groups.setdefault(key, []).append(r)
        for (wl, phase, case), grp in groups.items():
            walls = [r["wall_ms"] for r in grp]
            cpus = [r["user_ms"] + r["kernel_ms"] for r in grp]
            rss = max(r["peak_rss_bytes"] for r in grp) / MIB
            med_w = statistics.median(walls)
            med_c = statistics.median(cpus)
            cpu_pct = (med_c / med_w * 100.0) if med_w > 0 else 0.0
            print(
                f"  {wl:12s} | {phase:14s} | {case:22s} | n={len(grp):2d} | "
                f"{med_w:8.1f} ms ({min(walls):.1f}..{max(walls):.1f}) | "
                f"cpu={cpu_pct:5.1f}% | rss={rss:6.2f} MiB"
            )
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
