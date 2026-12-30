# Bet 4 proof-consuming native optimizer

This internal replication asks whether the checked compiler captures at least
half the [Experiment B](experiment-b-optimizer-ceiling.md) repeat speedup on
the same 64 MiB input. The threshold is 6.01×, half of 12.02×. This is a
test of one workload on one host.

## Protocol

Use the release CLI on the combined Bet 1 and Bet 3 revision `3dfb228` with
this change. Build `conformance/programs/wc` three times with
`accord build conformance/programs/wc --target native --out <directory>`.
Set `ACCORD_OPT_PROOFS` to `0`, then `scalar`, then leave it unset.
Use the same runtime, clang version and optimization level for all three.

Use Experiment B's truncated repeated block, filename `64m.txt`,
`LC_ALL=C.UTF-8` and no `POSIXLY_CORRECT`. Run `wc -lwcm 64m.txt`.
Time launch through exit with Python 3.11 `perf_counter_ns` and capture
both output streams as bytes. Require exit 0, empty stderr and exact
stdout on every launch. Warm the file cache with parity checks and three
warmup rounds. Measure 16 rounds, alternating checked, scalar, fused with
the reverse order. Report median, nearest-rank p95 (the maximum of 16),
and the checked median divided by each median. Retain all samples.

## Proof coverage

The [proof-cone policy](../../native-code-constraints.md) applies to LLVM.
The scalar variant removes the index test and increment check in the
scan. Across the seven functions in Experiment B it removes 28 of 46
overflow checks. The 18 in `point` stay because an arbitrary reply to
`widened` need not lie between 0 and 255. The fused variant adds the
16-byte path only after checking the one-byte ASCII transition. The
direct Windows emitter and the map implementation are unchanged.


## Results

**Keep Bet 4.** The fused scan reached 11.288529193× on 2026-12-29
(America/Tijuana), above 6.01×. This is an end-to-end wall-clock
comparison on a Ryzen 5 5600X running Windows 11 Pro build 26300 with
clang 23.1.3 at `-O2`, Z3 5.4.1 and local cvc5 1.4.2 (note:
`scripts/install-solvers.sh` pins cvc5 1.5.0; the fold was separately
confirmed to prove under cvc5 1.5.0 during review). Two release
interpreter runs were active during timing, and the native differential
suite finished near the end of the run. This shared desktop and warm
file cache limit any claim about absolute time. The input favors ASCII.
In separate 32 MiB cross-vendor review checks, the default fused build
still beat checked code on Cyrillic (1,115 ms → 856 ms) and 10-byte
lines (902 ms → 540 ms), but trailed `scalar` (699 ms and 377 ms)
because each rejected 16-byte test retries after one scalar byte, while
plain ASCII reached 19.7× (924 ms → 47 ms). These results say nothing
about other byte distributions or maps.

| Build | Median (ms) | p95 (ms) | Checked / median |
| --- | ---: | ---: | ---: |
| Checked | 966.15925 | 1384.80370 | 1.000000000× |
| Scalar | 382.50150 | 691.64910 | 2.525896630× |
| Scalar and SIMD | 85.58770 | 147.57740 | 11.288529193× |

## Byte comparisons

The [native test](../../../../crates/accord/tests/native.rs) generates all
inputs. The three executables matched on all five cases. All exited 0
with empty stderr. The small edge file is a new explicit fixture because
Experiment B describes its contents without specifying all the bytes.
It contains the ASCII range, including NUL, tabs and newlines, followed
by malformed sequences, Unicode spaces and a character outside the BMP,
then a truncated sequence. The boundary file splits an emoji at byte
65,535. The 64 MiB input SHA-256 is
`05f7f1270088a2bd08b96a3aad3e90a710903c02c4870cb373811b0b35263aed`.

| Arguments | Stdout SHA-256 |
| --- | --- |
| `-lwcm 64m.txt` | `e1dec678e8e2371e5ec57f07724df376dda268116fec003df6532cfc4111e075` |
| `-L 64m.txt` | `29ddffff5ace12db2d3665ba4b2b57c7d35fcf9cd57e6fe701816492690fd70a` |
| `-lwcm edges.txt` | `e958c7d4da82dd50d530be7c76619c7bdcc86256e893ba9d8e2f1ab54584ef0e` |
| `-L edges.txt` | `b4b394992fb360958ea62b3d525f188594f3154ed0f548080fb3ba2a5ec95bda` |
| `-lwcm boundary.txt` | `f639dea079201135159bcb725a784e4d423540329b757f5e46642aae1bed7fa8` |

The normal suite runs the interpreter on both small files and checks the
large outputs against the Experiment B digests via their exact expected
bytes. Set `ACCORD_WC_ORACLE` to the absolute path of a release CLI for
the full interpreter comparison.

## Samples

Milliseconds within each variant, in chronological order.

```text
Checked  958.79150, 973.52700, 1384.80370, 995.28900, 1071.72180, 1103.01450, 980.18950, 1033.07020, 996.27160, 943.28850, 944.27410, 958.07860, 944.03840, 911.69920, 926.76090, 917.51710
Scalar  381.95580, 383.93370, 379.06480, 419.19310, 472.91160, 691.64910, 382.13320, 382.86980, 386.72070, 374.00150, 371.79230, 366.36630, 367.34270, 394.70380, 371.46430, 395.91310
Fused  83.51470, 80.01120, 94.28050, 87.21520, 102.13110, 147.57740, 84.54730, 90.83960, 79.42330, 81.86760, 90.35170, 79.65680, 83.02970, 91.10790, 79.08940, 86.62810
```
