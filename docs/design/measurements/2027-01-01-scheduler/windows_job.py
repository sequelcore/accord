"""Measure one synchronized, CPU-restricted batch on 64-bit Windows."""
import ctypes as c
from ctypes import wintypes as w
from contextlib import ExitStack
import msvcrt
import os
import subprocess
import time

kernel = c.WinDLL("kernel32", use_last_error=True)
MASK = 0b111
U64, SIZE, DWORD, HANDLE = c.c_ulonglong, c.c_size_t, w.DWORD, w.HANDLE


class Limits(c.Structure):
    _fields_ = [
        ("process_time", U64), ("job_time", U64), ("flags", DWORD),
        ("minimum", SIZE), ("maximum", SIZE), ("processes", DWORD),
        ("affinity", SIZE), ("priority", DWORD), ("schedule", DWORD),
        ("io", U64 * 6), ("process_memory", SIZE), ("job_memory", SIZE),
        ("peak_process", SIZE), ("peak_job", SIZE),
    ]


class Accounting(c.Structure):
    _fields_ = [
        ("user", U64), ("kernel", U64), ("period", U64 * 2),
        ("faults", DWORD), ("total", DWORD), ("active", DWORD), ("terminated", DWORD),
    ]


class Startup(c.Structure):
    _fields_ = [
        ("size", DWORD), ("reserved", w.LPWSTR), ("desktop", w.LPWSTR),
        ("title", w.LPWSTR), ("dimensions", DWORD * 7), ("flags", DWORD),
        ("show", w.WORD), ("length", w.WORD), ("extra", c.c_void_p),
        ("stdin", HANDLE), ("stdout", HANDLE), ("stderr", HANDLE),
    ]


class Process(c.Structure):
    _fields_ = [("process", HANDLE), ("thread", HANDLE), ("pid", DWORD), ("tid", DWORD)]


def api(name, result, *args):
    call = getattr(kernel, name)
    call.restype, call.argtypes = result, args
    return call


P = c.c_void_p
create_job = api("CreateJobObjectW", HANDLE, P, w.LPCWSTR)
assign = api("AssignProcessToJobObject", w.BOOL, HANDLE, HANDLE)
configure = api("SetInformationJobObject", w.BOOL, HANDLE, DWORD, P, DWORD)
query = api("QueryInformationJobObject", w.BOOL, HANDLE, DWORD, P, DWORD, P)
affinity = api("GetProcessAffinityMask", w.BOOL, HANDLE, P, P)
create = api("CreateProcessW", w.BOOL, w.LPCWSTR, w.LPWSTR, P, P, w.BOOL, DWORD, P, w.LPCWSTR, P, P)
resume = api("ResumeThread", DWORD, HANDLE)
wait = api("WaitForMultipleObjects", DWORD, DWORD, P, w.BOOL, DWORD)
status = api("GetExitCodeProcess", w.BOOL, HANDLE, P)
close = api("CloseHandle", w.BOOL, HANDLE)
terminate = api("TerminateProcess", w.BOOL, HANDLE, DWORD)


def checked(ok):
    if not ok:
        raise c.WinError(c.get_last_error())
    return ok


def batch(binary, clients):
    if c.sizeof(Limits) != 144 or c.sizeof(Startup) != 104 or not 1 <= len(clients) <= 8:
        raise ValueError("expected 64-bit Windows and one to eight clients")
    with ExitStack() as stack:
        job = checked(create_job(None, None))
        stack.callback(close, job)
        limits = Limits(flags=0x10 | 0x2000, affinity=MASK)  # affinity, kill on close
        checked(configure(job, 9, c.byref(limits), c.sizeof(limits)))
        processes = []
        pending = {}
        for index, (folder, env) in enumerate(clients):
            start = Startup(size=c.sizeof(Startup), flags=0x100)
            handles = []
            for attr, path, mode in [("stdin", os.devnull, "rb"), ("stdout", folder / "receipt.json", "xb"),
                                     ("stderr", folder / "profile.log", "xb")]:
                stream = stack.enter_context(open(path, mode))
                handle = msvcrt.get_osfhandle(stream.fileno())
                handles.append(handle)
                setattr(start, attr, handle)
            command = c.create_unicode_buffer(subprocess.list2cmdline([str(binary), "check", "case.accord", "--json"]))
            block = c.create_unicode_buffer("".join(f"{k}={v}\0" for k, v in sorted(env.items(), key=lambda x: x[0].upper())))
            proc = Process()
            try:
                for h in handles:
                    os.set_handle_inheritable(h, True)
                # Suspended, no window, Unicode environment.
                checked(create(str(binary), command, None, None, True, 0x08000404, block, str(folder),
                               c.byref(start), c.byref(proc)))
            finally:
                for h in handles:
                    os.set_handle_inheritable(h, False)
            stack.callback(close, proc.thread)
            stack.callback(close, proc.process)
            if not assign(job, proc.process):
                err = c.get_last_error()
                terminate(proc.process, 1)
                raise c.WinError(err)
            mask, system = SIZE(), SIZE()
            checked(affinity(proc.process, c.byref(mask), c.byref(system)))
            if mask.value != MASK:
                raise RuntimeError(f"wrong process affinity {mask.value:#x}")
            processes.append(proc)
            pending[proc.process] = index
        elapsed = [None] * len(clients)
        codes = [None] * len(clients)
        begin = time.perf_counter()
        for proc in processes:
            checked(resume(proc.thread) != 0xffffffff)
        while pending:
            handles = (HANDLE * len(pending))(*pending)
            at = wait(len(pending), handles, False, 120000)
            if at >= len(pending):
                raise RuntimeError(f"batch timed out or wait failed ({at})")
            handle = handles[at]
            index = pending.pop(handle)
            elapsed[index] = (time.perf_counter() - begin) * 1000
            code = DWORD()
            checked(status(handle, c.byref(code)))
            codes[index] = code.value
        stats = Accounting()
        for _ in range(101):
            checked(query(job, 1, c.byref(stats), c.sizeof(stats), None))
            if not stats.active:
                break
            time.sleep(0.01)
        if stats.active:
            raise RuntimeError("a solver outlived its client")
        checked(query(job, 9, c.byref(limits), c.sizeof(limits), None))
        if limits.affinity != MASK or stats.total < len(clients):
            raise RuntimeError("job did not cover this batch")
        return dict(cpu_ms=(stats.user + stats.kernel) / 10000, wall_ms=max(elapsed),
                    user_ms=stats.user / 10000, kernel_ms=stats.kernel / 10000, clients_ms=elapsed,
                    peak_job_bytes=limits.peak_job, processes=stats.total, codes=codes, mask=MASK)
