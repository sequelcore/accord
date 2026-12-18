# Stage 14b local trial of native `wc -lc`

**Draft, 17 December 2026.** On one Windows machine, how long do the two
commands take to count newlines and bytes in a cached regular file?
This is a local diagnostic for [stage 14b](../../../../ROADMAP.md).
Publication and independent reproduction remain open.

The [follow-up on indexing](indexing.md) compares two compiler revisions
on Windows and on Ubuntu under WSL using the same fixtures.

## Elapsed time

Each cell gives the median in milliseconds and the full range for 24
fresh processes, 12 in each of two runs. The small file is exactly 4 KiB.
The binary file is 64 MiB plus 8 bytes. The line-oriented file is 256 MiB
plus 3 bytes. Both larger files end with a partial chunk.

| Command | Small file | Mixed bytes | 80-byte lines and a tail |
| --- | ---: | ---: | ---: |
| Native Accord | 8.5 (6.7–12.3) | 76.9 (70.0–111.8) | 303.2 (266.5–670.6) |
| Rust, matched scan | 8.6 (6.8–15.9) | 40.0 (35.0–61.2) | 139.4 (118.2–424.8) |
| Rust, matched scan with overflow checks | 8.8 (7.1–14.6) | 48.5 (42.4–96.5) | 166.9 (147.2–1025.3) |
| Rust, stock release | 9.0 (7.0–20.4) | 20.5 (17.9–36.5) | 59.1 (46.1–96.4) |

For the small file, the spread swamps the difference. On mixed bytes,
matched Rust finished first in all 24 paired rounds. For the large text
file the ranges overlap, including a slow Rust run. The separate medians
were 297.4 and 315.6 ms for Accord, 134.2 and 143.2 ms for matched Rust.
Matched Rust finished first in 23 of 24 rounds. The variation limits any
estimate of a stable speed ratio. The stock release is context only.

## What the comparison holds equal

The command is `wc -lc <file>`, with one regular file, a relative ASCII
name and the C locale. Both programs read up to 65,536 bytes at a time,
add the chunk length to the byte total, compare each byte with 10 and
sum matches. Neither needs to decode UTF-8. A byte-only invocation can use
file metadata in uutils, so it would answer a different question.

- Accord [`eb230dc`](https://github.com/sequelcore/accord/tree/eb230dca5e2837f4fb3898c0a0baf196a6e63484)
  takes the [`Tally` path](../../../../conformance/programs/wc/wc.accord)
  through `counts_of`. Clang 23.1.3 compiled its LLVM IR at `-O2`. The
  [native runtime](../../../../crates/accord/build.rs) uses Rust 1.93.1
  at level 3 with one code generation unit and abort on panic.
- uutils 0.13.0 at the [same pin as the port](../../../../conformance/programs/wc/NOTICE)
  [selects the byte and line loop](https://github.com/uutils/coreutils/blob/2a072db2938ee1b697459886ffd171a0f5fd064c/src/uu/wc/src/wc.rs#L532).
  Its [reader](https://github.com/uutils/coreutils/blob/2a072db2938ee1b697459886ffd171a0f5fd064c/src/uu/wc/src/count_fast.rs#L172)
  reuses one aligned buffer. The two matched builds use Rust 1.93.1
  (LLVM 21.1.8), optimization level 2, fat LTO, one code generation
  unit and abort on panic. `GLIBC_TUNABLES=glibc.cpu.hwcaps=-AVX2,-SSE2`
  selects bytecount 0.6.9's `naive_count` byte fold. Accord received the
  same environment. Each compiler can still vectorize the loop itself.
- Stock Rust uses level 3 and enables runtime hardware dispatch.
  The [inventory](inventory.json) records the actual `--debug` output.
  This comparison changes two settings, so it cannot isolate the cost
  of dispatch.

## Checks and costs

Accord checks integer overflow, indexing, call depth and the fold's
admission condition. It keeps non-atomic reference counts, checks for
outstanding allocations at exit, and has no in-place buffer reuse.
Its [chunk reader](../../../../crates/accord-runtime/src/lib.rs) allocates
a read buffer and copies the bytes into an owned value. The cost of that
copy is included. This workload barely exercises the 32-bit `Text` layout.

The [native build](../../../native.md) reported 395 proved obligations
and 82 passing examples. The counter itself was verified. The whole
program's standing was `incomplete`, including six functions without
checks, open contracts and undecided searches. Native equivalence is tested.
The 76 local `wc` cases passed at this revision. The separate Linux
[upstream suite](../../../../scripts/check-wc.sh) was outside this Windows trial.

Rust uses a checked read result, a slice bounded by the returned length,
and a safe iterator on the matched path. Ordinary unsigned additions
have [release overflow checks](https://doc.rust-lang.org/cargo/reference/profiles.html#overflow-checks)
off except in the explicitly checked build. That switch applies across
the Cargo build. It does not reproduce Accord's other checks.

## Diagnosis

Separate CPU and I/O samples for the largest file put Accord at 95% of
one logical CPU and matched Rust at 93%, using summed process CPU time
divided by summed elapsed time. Both reported 4,099 read operations.
These [process counters](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-io_counters)
include startup I/O. A separate Python loop reading the warm file into
a reusable 64 KiB buffer took a median of 49.2 ms over ten trials.
This points to CPU work in the scan. Cache throughput says little about
physical disk speed.

The optimized Accord loop still updates the chunk's reference count for
each byte. Two separate diagnostic runs recompiled the original IR and a
temporary copy. Only in `Tally.add`, the copy omitted the inner retain and
release around the byte load. An outer retain keeps the same immutable
chunk alive for the loop. The bounds test, overflow tests, runtime and
outer ownership remain. The original control's executable code section
matched the measured binary byte for byte. Clang emitted vector comparisons
in the modified loop, so this experiment also includes the optimization
that the simpler loop enabled.

| Large text file, 12 trials per side | Original IR, ms | Temporary IR, ms |
| --- | ---: | ---: |
| First run | 284.7 (260.1–610.9) | 150.7 (140.3–188.7) |
| Second run | 457.5 (411.1–629.8) | 243.4 (158.9–470.8) |

The large shift between runs is a reason to repeat on an isolated host.
These measurements suggest investigating ownership during read-only
indexing. The temporary executable has only the fixture checks described
below. The compiler and the native program measured above are unchanged.

## Protocol and replay

Windows 11 Pro build 26300, AMD Ryzen 5 5600X, 6 cores and 12 logical
processors, 32 GiB RAM, CPython 3.11.9. Normal scheduling on a shared
desktop. No affinity pinning, cold-cache claim or background-load exclusion.

[Samples](samples.csv) list the two main series (`run-1`, `run-2`) and
the two diagnostic series (`probe-1`, `probe-2`). Filter on `phase=timed`
and divide `wall_ns` by one million. Pool the main series by input and
variant. Keep diagnostic series separate. All 716 recorded invocations
passed, including untimed checks, warm-ups and profiling. There were no
timeouts, retries or dropped outliers.

The [replay script](measure.py) generates the fixtures from a fixed recipe
and checks the inventory hashes. Each executable must also handle an empty
file, newlines across a chunk boundary with invalid UTF-8, and a long file
without a newline. Every recorded run must exit zero within 30 seconds with empty
standard error, exact expected output and at least the input size in
process read bytes. The timer starts before process creation and stops
after both output streams have been collected. Builds, fixture generation,
validation and counter collection are outside it.

Each main series starts with the six checks per executable, two warm-ups
per timed input and five separate profiles per large input. The 12 timed
rounds rotate the three inputs. For the variants in table order, start
with positions 0, 1, 3, 2 and add the round number modulo four. Every
variant occupies each position three times. Diagnostic runs alternate
which of the two executables goes first.

To replay, use a fresh scratch folder outside either checkout. Use
the pinned Accord revision with the [build prerequisites](../../../../AGENTS.md#checks)
and a local uutils repository containing the commit below. Save the
replay script and inventory together. From the Accord root, with
`$work` set to a new absolute folder, `$uutils` to the uutils repository
and `$replay` to the full path of the saved `measure.py`,
run in a fresh PowerShell session with no Cargo profile overrides.

```powershell
$pin = '2a072db2938ee1b697459886ffd171a0f5fd064c'
New-Item -ItemType Directory "$work/upstream", "$work/rust-o2", "$work/rust-stock", "$work/rust-checked"
git -C $uutils archive -o "$work/source.tar" $pin
if ($LASTEXITCODE) { throw "Cannot read the pinned source" }
tar.exe -xf "$work/source.tar" -C "$work/upstream"
if ($LASTEXITCODE) { throw "Cannot extract the pinned source" }
cargo build --locked --release --bin accord
if ($LASTEXITCODE) { throw "Accord build failed" }
target/release/accord.exe build conformance/programs/wc --target native --out "$work/native"
if ($LASTEXITCODE) { throw "Native build failed" }
Push-Location "$work/upstream"
try {
    foreach ($name in 'rust-o2', 'rust-stock', 'rust-checked') {
        $env:CARGO_PROFILE_RELEASE_OPT_LEVEL = if ($name -ne 'rust-stock') { '2' }
        $env:CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS = if ($name -eq 'rust-checked') { 'true' }
        cargo +1.93.1 build --locked --release --package uu_wc --bin wc
        if ($LASTEXITCODE) { throw "Build failed for $name" }
        Copy-Item target/release/wc.exe "$work/$name/wc.exe"
    }
} finally {
    Pop-Location
    $env:CARGO_PROFILE_RELEASE_OPT_LEVEL = $null
    $env:CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS = $null
}
python $replay $work "$work/first"
if ($LASTEXITCODE) { throw "First run failed" }
python $replay $work "$work/second"
```

The script checks
the recorded hardware dispatch and stops on a mismatch. Rebuilt executable
hashes can differ due to link timestamps. The script replays the main
comparison only. Independent replication, a quieter host and a separate
Linux run would help establish how far the result generalizes.
