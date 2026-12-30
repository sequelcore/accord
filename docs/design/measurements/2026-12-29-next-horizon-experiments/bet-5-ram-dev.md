# Bet 5. Whole-image RAM execution on Windows

**Decision on 2026-12-30. Reject Bet 5 on latency.** The isolated
repeat missed both timing targets. Keep this path experimental. The
safety checks passed on this host.

## Registered decision and protocol

Reject the latency bet if verified-to-runnable `wc` takes over 10 ms,
if the difference between linked and RAM p95 is below 50 ms, or if any
unwind or generation isolation check fails. Report the median, nearest-rank
p95, minimum and maximum so both typical and tail latency are visible.

Start with one verified `conformance/programs/wc` program. Rotate four
backends one place each round. Discard two warmup rounds and retain the
next 20. Include reachable lowering, ownership checks, applicable translation
checks with warm solver caches, emission and validation. Stop at publication
in RAM or when the linker returns. Exclude program execution, frontend work
and the initial proof. Run every result on a one-line file after timing.

Use `cargo test --locked --release -p accord --lib wc_latency -- --ignored --nocapture`
on Windows x86-64 MSVC with both pinned solvers configured and clang and
lld-link on PATH. The direct link uses the shared runtime. Both clang runs
use the static runtime and lld with proof-based optimizations off.

## Safety and parity

On Windows 11 Pro (10.0.26300), Ryzen 5 5600X, Rust 1.93.1,
clang and lld-link 23.1.3, use Z3 **5.4.1** (145c0c5) and cvc5
**1.5.0** (2a078f0). The source baseline is `1a67544` with the Bet 5
changes. No remote service or external runtime DLL is needed for RAM.

The direct backend decodes all 78 reachable functions. For each in turn,
flipping a bit in the entry instruction made decoding fail. A separate
publication test rejected a refuted program and a damaged image before
allocating pages, then ran the previously published image. It also looked
up the registered entry with `RtlLookupFunctionEntry`.

The concurrent test published 1,000 complete images. Two workers pinned
each generation, then executed it after replacement, except for the final
generation. They checked 1,900 tagged results and caught 100 depth stops.
An independent reader raced the swap for another 902,197 executions.
There were no mixed results or unwind failures. A deliberately refuted
overflow fixture was decoded and loaded below the proof gate in the test
only. It was never published. Both workers also caught that trap on each
iteration, for 2,000 additional unwinds through generated frames.

`VirtualQuery` checked the entire allocation while writable and both
regions after sealing. It found no writable executable pages. After the
workers drained, 8,192 bytes of published mappings remained for one
8,192-byte live image, below the 2× limit. Dropping the runner released
the last image. This measures mapped image bytes, excluding the separate
overflow control, test bookkeeping, solver caches and process working set.

Compare with `cargo test --locked --lib fast_x64 -- --nocapture` and
`cargo test --locked --test fast_x64`. Interpreter, RAM and COFF agreed
on raw stdout, stderr and exit status for `-lwcm` and `-L` on both
`edges.txt` and `boundary.txt`, the line-count path, a NUL-separated
file list and a missing file. RAM also matched the interpreter for scalar
and text fixtures. These tests exercise the runtime and decoder. They
do not prove machine-code equivalence.

With only the Windows system directory on PATH, explicit solver paths
and empty temporary and local data directories, the RAM run of
`fast_x64_multi.accord` printed `score=21` and exited 21. The only new
files there were 12 empty solver slot locks. This observation and the
loader's fixed import list support the narrower claim of no executable,
object, runtime library or receipt writes. Verification still coordinates
with other solver processes.

## First measurement

Other local checks overlapped the first series. Its RAM median of
53.800800 ms and p95 of 74.683200 ms exceed 10 ms. The difference
between COFF and RAM p95 was 110.664900 ms. The repeat below isolates
the timing loop from the other checks and uses the final verification
stamp covering every definition.

| Backend | Median (ms) | p95 (ms) | Min (ms) | Max (ms) |
| --- | ---: | ---: | ---: | ---: |
| RAM | 53.800800 | 74.683200 | 30.870300 | 94.762400 |
| COFF | 107.027650 | 185.348100 | 85.968700 | 377.442600 |
| clang -O0 | 330.509300 | 509.385900 | 309.985300 | 586.064800 |
| clang -O2 | 1294.276900 | 1996.624800 | 1221.475800 | 2078.155700 |

## Repeat without other task checks

The same protocol on the final code gave the following times. Each RAM
sample includes the test harness's page protection queries. The two
direct paths both start from the verified source program, with no
precomputed native flow or machine code.

| Backend | Median (ms) | p95 (ms) | Min (ms) | Max (ms) |
| --- | ---: | ---: | ---: | ---: |
| RAM | 47.090750 | 60.288700 | 28.908200 | 94.537500 |
| COFF | 93.257250 | 108.381100 | 68.957500 | 110.656400 |
| clang -O0 | 313.433350 | 385.183500 | 269.295500 | 552.952100 |
| clang -O2 | 1246.644500 | 1364.901700 | 1135.925600 | 1677.075000 |

Even the minimum RAM time exceeds 10 ms. Subtracting the two p95 values
gives 48.092400 ms saved, below the 50 ms requirement. This second
threshold changed sides between runs. With 20 observations the p95 is
the second slowest observation, so a small number of slow links can
change the decision on that criterion. Both series reject the overall bet.

A separate diagnostic run took 25.0304 ms to lower and
validate reachable code, 1.9023 ms to emit, 2.1023 ms to decode and
0.3409 ms to install. These are individual observations outside the
series. Removing the linker alone leaves the largest cost intact.
A follow-up experiment could reuse validated flows for unchanged
definitions and rerun the same gate after an edit. It would need to
invalidate callers when types, contracts or runtime layouts change.

## Samples in round order

Times in milliseconds, excluding warmups.

### First measurement

| Round | RAM | COFF | clang -O0 | clang -O2 |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 54.714400 | 115.458200 | 311.055100 | 1244.333000 |
| 2 | 53.991000 | 99.240200 | 314.740300 | 1237.526400 |
| 3 | 55.531500 | 98.130000 | 322.278400 | 1257.627200 |
| 4 | 74.683200 | 107.126400 | 412.888000 | 1810.318000 |
| 5 | 70.501400 | 103.172900 | 382.002800 | 1437.233300 |
| 6 | 62.311600 | 108.264500 | 586.064800 | 1259.842500 |
| 7 | 94.762400 | 185.348100 | 509.385900 | 1996.624800 |
| 8 | 53.226700 | 377.442600 | 345.010700 | 1288.911800 |
| 9 | 57.807300 | 116.497500 | 330.126000 | 1476.512500 |
| 10 | 63.289300 | 128.225900 | 321.572500 | 1493.563000 |
| 11 | 53.853300 | 106.775700 | 329.299400 | 1506.819500 |
| 12 | 53.748300 | 106.928900 | 355.486900 | 1287.220900 |
| 13 | 45.285500 | 95.145500 | 337.492300 | 1299.642000 |
| 14 | 52.593700 | 102.504200 | 324.778000 | 1260.209500 |
| 15 | 43.175900 | 96.414000 | 330.892600 | 1393.580200 |
| 16 | 42.437600 | 108.935400 | 374.713800 | 1269.166500 |
| 17 | 30.870300 | 85.968700 | 315.723900 | 1270.128300 |
| 18 | 36.682000 | 109.830300 | 337.535300 | 1420.182000 |
| 19 | 33.115300 | 90.883500 | 309.985300 | 2078.155700 |
| 20 | 37.490200 | 139.490600 | 322.989300 | 1221.475800 |

### Isolated repeat

| Round | RAM | COFF | clang -O0 | clang -O2 |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 49.843300 | 102.149100 | 286.532000 | 1253.653100 |
| 2 | 47.977700 | 89.902900 | 291.385700 | 1257.668300 |
| 3 | 46.443900 | 93.908800 | 326.994500 | 1290.803900 |
| 4 | 46.413500 | 92.605700 | 322.340300 | 1264.070600 |
| 5 | 57.812200 | 105.797200 | 299.818700 | 1169.158300 |
| 6 | 56.654000 | 110.656400 | 385.183500 | 1226.161700 |
| 7 | 60.288700 | 106.496100 | 312.448800 | 1364.901700 |
| 8 | 54.945800 | 108.381100 | 363.223700 | 1316.056900 |
| 9 | 44.551100 | 89.523500 | 299.214800 | 1172.703900 |
| 10 | 45.624200 | 90.980800 | 291.019500 | 1149.715900 |
| 11 | 47.737600 | 91.214000 | 292.283500 | 1163.457400 |
| 12 | 94.537500 | 91.539400 | 352.045600 | 1239.635900 |
| 13 | 57.899500 | 99.511600 | 351.559300 | 1231.673600 |
| 14 | 49.712100 | 97.403600 | 320.294700 | 1318.057700 |
| 15 | 36.545400 | 74.314500 | 314.417900 | 1339.871700 |
| 16 | 40.545600 | 103.131700 | 300.828400 | 1144.860200 |
| 17 | 33.128900 | 71.562500 | 376.140700 | 1135.925600 |
| 18 | 34.480800 | 68.957500 | 269.295500 | 1204.024700 |
| 19 | 39.409900 | 80.569500 | 280.729600 | 1357.175800 |
| 20 | 28.908200 | 99.624800 | 552.952100 | 1677.075000 |
