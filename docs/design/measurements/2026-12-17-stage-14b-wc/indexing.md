# Does borrowing a collection speed up native `wc -lc`?

**Local draft, 17 December 2026.** The [first trial](README.md) found
that the native program counted an extra reference to the input chunk
for each byte. This follow-up measures the compiler change in `1d5eef2`
against its parent `f679775`. Both compile the same Accord source.

## Elapsed time

Borrowing cut the median time on the large text file by 47.8% on Windows
and 55.2% on Ubuntu under WSL. On mixed bytes the reductions were 42.5% and
53.1%. The new executable finished ahead of the original in all 24 paired
rounds for each large input in each environment. The small file gave no
clear advantage. Each cell shows the median in milliseconds and the full
range of 24 observations, including process startup.

| Windows | 4 KiB | 64 MiB + 8 mixed bytes | 256 MiB + 3 text |
| --- | ---: | ---: | ---: |
| Accord before | 8.26 (7.34–11.08) | 79.47 (74.76–102.09) | 286.42 (264.03–321.07) |
| Accord after | 8.27 (7.65–10.00) | 45.70 (41.02–51.01) | 149.38 (131.66–198.19) |
| Rust, matched scan | 8.52 (7.36–11.12) | 39.85 (35.91–56.73) | 125.12 (108.39–142.91) |
| Rust, matched with overflow checks | 8.60 (7.63–12.43) | 47.28 (43.21–55.44) | 159.76 (146.46–172.53) |

| Ubuntu on WSL | 4 KiB | 64 MiB + 8 mixed bytes | 256 MiB + 3 text |
| --- | ---: | ---: | ---: |
| Accord before | 1.02 (0.84–2.00) | 60.01 (55.42–84.80) | 241.33 (222.93–287.54) |
| Accord after | 0.98 (0.84–1.22) | 28.12 (25.63–34.97) | 108.07 (98.76–124.72) |
| Rust, matched scan | 1.21 (1.01–1.83) | 23.32 (21.15–28.09) | 90.49 (83.31–114.44) |
| Rust, matched with overflow checks | 1.20 (1.00–1.53) | 30.87 (28.45–44.68) | 124.82 (114.67–161.67) |

For both large inputs in both environments, the new Accord median fell
between the two matched Rust medians. The Rust overflow setting applies
across the build. The [safety checks](README.md#checks-and-costs) still
differ. This comparison covers one scan of cached files on one machine.

The large text medians for the new executable were 144.21 and 152.35 ms
in the two Windows series, 111.99 and 104.39 ms on WSL. A separate Windows
profiling invocation of the old executable took 1.67 seconds. This desktop
can experience large delays. All profile samples are retained separately
from the timed rounds, as in the first trial.

## What changed

For `chunk[i]`, the local name already keeps the chunk alive until the
load finishes. The [native compiler](../../../../crates/accord/src/native/ir.rs)
now borrows that reference. It still checks the index, keeps the selected
element alive and releases a temporary collection after a load such as
`fresh(name)[0]`.
The runtime, overflow checks, algorithm and [Rust controls](README.md#what-the-comparison-holds-equal)
are unchanged.

The two versions of the LLVM input differ by exactly 14 pairs of calls
to retain and release, two for byte collections and twelve for text lists.
Each revision produced identical LLVM input on Windows and Linux.
Timing includes any further optimization that Clang performed as a result.

## Correctness

The new [regression test](../../../../crates/accord/src/native.rs) failed
on the old compiler. It checks for a guarded byte load without reference
count updates in the loop. The [list case](../../../../conformance/native/lists/main.accord)
uses heap-allocated text after the owning collection goes away. Linux
AddressSanitizer caught the planted read after free and accepted the
native cases.

All 76 local `wc` cases passed through the native executable, interpreter
and generated TypeScript on both platforms.

The Linux [upstream run](../../../../scripts/check-wc.sh) passed its
comparison. uutils passed all 68 tests. Native Accord, the interpreter
and the generated TypeScript each passed 65 and failed only the
[three documented exceptions](../../../../conformance/programs/wc/uutils-failures).
Use a scratch directory outside any CommonJS package for this check.
An initial run inherited a parent package's module setting, preventing
Node from loading the generated imports.

The native build reported 395 proved obligations and 82 passing examples.
`Tally` was verified. The program as a whole remained `incomplete`.
These tests provide evidence of equivalence for the exercised inputs.

## Protocol

Both environments ran on the [same desktop](README.md#protocol-and-replay).
Windows used the original binaries for the baseline and Rust controls,
with Clang 23.1.3 for both Accord builds. Ubuntu 24.04.3 on WSL 2 used
its own Linux filesystem, Clang 20.1.2 and CPython 3.12.3. Both used Rust
1.93.1. WSL shares the host CPU and is not an independent replication.

Each environment ran two series of the [original protocol](README.md#protocol-and-replay).
The four positions for the balanced rotation were the original Accord
build, the new Accord build, matched Rust and matched Rust with overflow
checks. The [samples](indexing.csv) record process times in nanoseconds
(`wall_ns`) and CPU time in milliseconds. Windows also checks the process
read counters. Linux uses the change in child CPU time for each sequential
invocation and leaves the read columns empty. Both systems check the
fixture hashes, exact output, empty standard error, timeout and exit code.
All 928 recorded invocations passed. To reproduce the tables, select
`phase=timed` and pool both series by platform, input and variant.
Divide `wall_ns` by one million. The variants in table order are
`native`, `optimized`, `rust-o2` and `rust-checked`. Pair the two Accord
results by series and round for the same input and platform.

## Replay

Follow the [build recipe](README.md#protocol-and-replay) for the pinned
uutils source, the two matched Rust builds and Accord at `f679775`.
Build Accord again at `1d5eef2`, changing the native output folder from
`native` to `optimized`. Use separate output folders on each system.
Linux uses `accord` and `wc` without the `.exe` suffix. With the
[runner](measure.py) and [inventory](inventory.json) together, run the
following commands from this directory, using CPython 3.11 or newer.
Replace `BUILD` with the folder holding the four executable folders.

```text
python measure.py BUILD BUILD/first --indexing
python measure.py BUILD BUILD/second --indexing
```
