# Experiment B: Proof-consuming optimizer ceiling

**Protocol registered before timing on 2026-12-29 (America/Tijuana).**
This is an exploratory internal measurement at Accord revision `14b35ef`.

The decision is whether to develop a proof-consuming native optimizer (Bet 4).
Kill the bet if the measured ceiling is strictly below 2.0× on `wc` and
strictly below 1.15× on `e2-scorer`. An incomplete ceiling makes the kill test
inconclusive unless a qualifying measured variant already reaches either threshold.

Use the stock native executable as the baseline. Compare scalar check elision
at proved sites, then a fused/vectorized byte scan for `wc` and statically unique
reuse with invariant hoisting for `e2-scorer`. Keep boundary validation and use
wrapping LLVM arithmetic without proof-dependent poison flags. Record which
changes need existing proofs and which need a separate compiler analysis.

Check stdout bytes and exit status before timing. Use a deterministic 64 MiB
mixed UTF-8/ASCII file with `wc -lwcm` and a smaller Unicode/edge case input.
Use the committed synthetic scorer controls, answer key, and allocation.
Time the complete positive control to include all 10,000 draws. Use 3 warmup
rounds and 16 measured rounds per workload, reversing execution order each
round. Report wall-clock median, nearest-rank p95, min, max, and baseline median
divided by variant median. Keep all samples. A failed output comparison
invalidates the variant.

Before timing, the source showed a tail-recursive scan and bootstrap loops.
No runtime samples were available when the protocol was written.

## What ran

The release CLI built both baselines with `accord build --target native`.
The build emitted the executable, LLVM IR, and native receipt. Every variant
started from that IR and linked the same runtime archive with clang 23.1.3
at `-O2` for x86-64 Windows. The machine was an AMD Ryzen 5 5600X with
6 cores and 12 logical processors. The configured solvers were Z3 5.4.1 and
cvc5 1.4.2.

| Workload | Scalar variant | Structural additions |
| --- | --- | --- |
| `wc` | Use wrapping integer operations in `scan`, `step`, `started`, `flushed`, `after_character`, `point` and `widened` and remove the checked load branch for `chunk[k]`. | Fuse 16-byte lanes when the decoder has no pending sequence and all lanes are ASCII without tabs or line terminators. A mask counts word starts with the previous lane's word state as carry. Another mask counts display columns. Each lane counts as one character. All other bytes run through the original transition, including Unicode, invalid sequences, tabs, and newlines. Clang emitted SSE byte compares and mask extraction. |
| `e2-scorer` | Elide fixed-width integer overflow branches in `draw`, `sample`, `bootstrap`, `bump`, `percentile` and the RNG helpers where emitted. Elide the checked lookup branches in `draw`, `sample` and `bump`. Keep overflow tests that select the arbitrary-precision rational path. | Hoist the immutable people-list length to the entry of `draw` and borrow the list from `sample`. Transfer the four tree roots from the bootstrap accumulator through a specialized `record_diff` to `bump`. Repeated keys update their value where the first lookup found it. For new keys, specialize the insertion path to skip the reference-count test and shared copy path. Balancing still uses the stock rotations. |

The `wc` vector block reads only when at least 16 bytes remain. Its state
updates follow the ASCII transitions in the existing body, with the same
column and word carry. The scalar variant uses ordinary wrapping LLVM
instructions without adding poison flags. Both variants retain the generated
depth guards. Tail recursion already compiles as loops, and the emitted
counter on an ordinary call guards aggregate call depth. A termination proof or
a bound on a function's own recursive measure does not establish that full
counter bound at a call site.

The scorer's ownership argument is specific to `bootstrap`. It starts with
four empty roots. Each loop consumes each root once, and no map version escapes
until the loop returns. Each insertion creates a leaf or reuses the owned path.
The stock rotations retain the transferred children and release the old
parents, leaving one owner for each reachable node before the next update.
Rational keys keep their stock ownership rules. The scorer ran an additional
variant with just the length hoist and list borrowing on top of scalar elision,
so their contribution can be compared with the map changes.

The 64 MiB file repeats the following byte pattern and truncates it to
67,108,864 bytes. The benchmark locale was `C.UTF-8` with
`POSIXLY_CORRECT` unset. The small edge case includes NUL, ASCII and Unicode
whitespace, tabs, control bytes, multibyte characters, malformed UTF-8, and a
truncated sequence. An additional file places an emoji after 65,535 ASCII
bytes and follows it with an ideographic space and `tail\n`.

```python
block = (
    b"Accord counts words and columns\twith ASCII text. " * 20
    + "café\u00a0δοκιμή\u3000界🙂\r\n".encode("utf-8")
)
size = 64 * 1024 * 1024
payload = (block * (size // len(block) + 1))[:size]
```

Scorer observations came from the three positive and guardrail controls in
[`golden/self-test.json`](../../e2-human-review/golden/self-test.json).
Each used the committed [answer key](../../e2-human-review/answer-key.json)
and [allocation](../../e2-human-review/allocation.csv). The four invalid
cases used the invalid timing and confidence values in that self-test,
applied to an allocated slot as in `scripts/check-e2.mjs`.

## Proof scope

Both baseline native builds passed their execution gate. The `wc` receipt
marks `scan` incomplete because of its contract's open cases and incomplete
callees. Its concrete `k + 1` overflow and `chunk[k]` bounds obligations
are proved. The receipt also proves the arithmetic obligations in the other
edited scan functions. This is evidence for eliding individual checks in
the scratch probe. Accord's current optimizer policy also requires verified
definition standing, which makes these `wc` measurements diagnostic under
that policy. The scorer's baseline receipt reports verified standing for the
edited definitions. The vector fold and the scorer's ownership transfer rely
on manual reasoning over the existing bodies and representations. Parity
tests check those changes on the inputs used here. A production optimizer would
also need to establish the transformation and its ownership invariants.

The native execution gate required every obligation to be proved and every
example to pass. The edited `wc` functions recorded 60 proved obligations in
total. The edited scorer functions recorded 39. The IR replacements removed
46 and 10 overflow intrinsic sites, respectively. The optional fresh
`accord check --cross-check --json` run includes mutation analysis.
It was stopped during `wc` before it wrote a receipt, so this record uses
the baseline native receipts.

## Byte parity

Every variant matched its stock native executable on stdout, stderr, and
exit status. The complete scorer control also matched the committed golden
report after parsing the JSON. Output digests below are SHA-256 of raw
stdout, with no newline conversion.

| Input and options | Exit | Stdout bytes | Stdout SHA-256 |
| --- | ---: | ---: | --- |
| `wc -lwcm 64m.txt` | 0 | 44 | `e1dec678e8e2371e5ec57f07724df376dda268116fec003df6532cfc4111e075` |
| `wc -lwcm edges.txt` | 0 | 22 | `9755f0ffb844e6292b6d8ceaaea7a9ed39c77994b8ce26a557ecacd8863c3071` |
| `wc -lwcm boundary.txt` | 0 | 37 | `f639dea079201135159bcb725a784e4d423540329b757f5e46642aae1bed7fa8` |
| `wc -L edges.txt` | 0 | 13 | `192f76baf7c47f776ca21f5e264b011d8cd2b37bfdbddc033eb3cbcc1c48d15e` |
| `wc -L 64m.txt` | 0 | 13 | `29ddffff5ace12db2d3665ba4b2b57c7d35fcf9cd57e6fe701816492690fd70a` |
| Scorer positive control | 0 | 52,727 | `567f306dbe1324fced79854438d5f4d5b492b2177dd58c40afc76beaf509fc88` |
| Scorer guardrail control 1 | 0 | 52,756 | `3d2192779add28c07407964b2f3c765421e8869c8ee05e179420646262e3afac` |
| Scorer guardrail control 2 | 0 | 52,590 | `fab806195a8b4a614fcf3ad5597193d97f80751be52c5ee38bb3e1b5e44699f3` |
| Scorer invalid inputs, all 4 | 1 | 0 | `e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855` |

## Wall-clock results

On 2026-12-29, after the initial run, the experiment's concurrent
`--cross-check` command was stopped and the timing protocol repeated.
Both cohorts are retained. The process snapshots for the first run show
about 61 CPU seconds in Accord and at least 42 in solver processes that
survived both snapshots. The repeat still had desktop and editor activity
and wide timing ranges. The host was running Windows 11 Pro build 26300.

After seeing both wall-clock runs on 2026-12-29, a third scorer run was
added to investigate the inconsistent attribution. It uses the same
warmups, alternating order, controls, and parity checks. It records
wall time and the sum of process user and kernel CPU time using
[`GetProcessTimes`](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getprocesstimes).
The CPU times are diagnostic. The registered kill rule still uses the
wall-clock runs.

### Decision

**Keep Bet 4 open.** The rule kills it only when both ceilings fall
below their thresholds. The `wc` structural variant reached 10.559558929×
initially and 12.019427323× in the repeat, both above 2.0×. The scorer's
structural variant reached 1.191839961× initially and 0.982740921× in the
repeat. Its fastest variant in the repeat reached 1.007970893×, below
1.15×. The scorer's end-to-end gain did not reproduce.

For `wc`, scalar elision saved 917.11785 ms at the repeat median
(2.617085103×), and the fused fold saved another 443.65415 ms
(4.592677291× over scalar). Both increments had the same direction in
the initial run. For the scorer, the repeat showed 8.76395 ms more at
the median after scalar elision, 18.74825 ms less after the hoist and
borrowing, then 32.15795 ms more after the map changes. All three scorer
increments reversed direction between the runs. The wall-clock data
cannot reliably assign a gain to any scorer step.

The `wc` evidence applies to an ASCII-heavy scan with sparse
multibyte text. I/O and process startup are included in both workloads.
The scratch implementations establish attainable speeds for these inputs,
with standing and transformation limits described above. They do not
bound what other optimizations or other inputs could achieve.


Each row has 16 process launches after 3 warmups. Rounds reverse the
variant order. Python 3.11 captured the subprocess output as bytes
and timed launch through exit with `perf_counter_ns`. Each timed
run reproduced the baseline output and status. With 16 samples,
nearest-rank p95 equals max. The speedup column divides the listed
baseline median by each variant median. The file cache was warmed
during parity and warmup. Processes ran at normal priority and
with default CPU affinity.

### Repeat without the experiment proof check

| Workload | Variant | Median (ms) | p95 (ms) | Min (ms) | Max (ms) | Baseline / median |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `wc` | Baseline | 1484.26045 | 3236.13330 | 959.12990 | 3236.13330 | 1.000000000× |
| `wc` | Scalar | 567.14260 | 2272.72040 | 352.74890 | 2272.72040 | 2.617085103× |
| `wc` | Structural | 123.48845 | 883.36900 | 79.70950 | 883.36900 | 12.019427323× |
| `e2-scorer` | Baseline | 1262.57915 | 2408.75140 | 973.95610 | 2408.75140 | 1.000000000× |
| `e2-scorer` | Scalar | 1271.34310 | 2164.02830 | 884.81980 | 2164.02830 | 0.993106542× |
| `e2-scorer` | Hoist | 1252.59485 | 1725.64760 | 844.51040 | 1725.64760 | 1.007970893× |
| `e2-scorer` | Structural | 1284.75280 | 2174.48730 | 814.40420 | 2174.48730 | 0.982740921× |

### Initial run with concurrent proof work

| Workload | Variant | Median (ms) | p95 (ms) | Min (ms) | Max (ms) | Baseline / median |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `wc` | Baseline | 1073.31000 | 1740.04120 | 928.15940 | 1740.04120 | 1.000000000× |
| `wc` | Scalar | 412.40290 | 881.73340 | 353.30450 | 881.73340 | 2.602576267× |
| `wc` | Structural | 101.64345 | 165.47460 | 79.75110 | 165.47460 | 10.559558929× |
| `e2-scorer` | Baseline | 532.27960 | 1159.11980 | 478.70440 | 1159.11980 | 1.000000000× |
| `e2-scorer` | Scalar | 409.54670 | 1113.19730 | 360.82700 | 1113.19730 | 1.299679866× |
| `e2-scorer` | Hoist | 473.19945 | 996.00150 | 359.49120 | 996.00150 | 1.124852533× |
| `e2-scorer` | Structural | 446.60325 | 932.79460 | 327.67600 | 932.79460 | 1.191839961× |

### Recorded samples

Milliseconds in chronological order within each variant. The first run is the one with concurrent proof work.

```text
Repeat (ms)
wc: 1276.10390, 1151.77380, 1656.52270, 1311.99820, 1090.82330, 1046.56970, 988.71550, 959.12990, 1235.88830, 2015.91250, 2111.52800, 2262.47900, 2270.14750, 2325.60010, 3236.13330, 2789.46600
wc-scalar: 359.83100, 581.19950, 553.08570, 474.34070, 424.01290, 384.22940, 363.07810, 353.65250, 352.74890, 1090.12440, 629.12590, 850.77000, 1302.15290, 2272.72040, 1561.37650, 1380.53020
wc-structural: 86.88100, 126.16260, 120.81430, 104.96990, 117.93840, 82.67410, 79.70950, 81.48310, 79.86320, 381.57590, 278.93950, 435.77940, 869.67200, 883.36900, 615.36610, 515.16000
e2-scorer: 1154.05150, 1159.64140, 1550.50640, 1410.14000, 1618.05760, 1218.86630, 1399.86690, 973.95610, 1161.77070, 1306.29200, 1398.19250, 1213.53230, 1008.33470, 1108.40740, 2121.49940, 2408.75140
e2-scorer-scalar: 1009.76990, 1242.80320, 1287.78550, 1231.99240, 1347.43260, 1674.69740, 1178.87850, 1269.64140, 1273.04480, 2123.53630, 1830.86920, 1139.76220, 1029.78430, 884.81980, 2164.02830, 1699.68050
e2-scorer-hoist: 1143.68680, 1334.24400, 984.17230, 1713.10840, 1313.52010, 948.73390, 1024.08200, 906.94200, 1278.33040, 1725.64760, 1598.50990, 1140.01190, 844.51040, 1226.85930, 1447.65710, 1661.96470
e2-scorer-structural: 1261.90690, 1344.64230, 933.98110, 1243.54990, 814.40420, 1078.73360, 1307.59870, 1107.39250, 1325.97950, 2174.48730, 1790.11760, 977.85810, 931.12850, 1440.08010, 1396.93900, 1650.24440
```

```text
First run (ms)
wc: 1303.31460, 1740.04120, 1008.41590, 975.32330, 928.15940, 930.80200, 984.05740, 992.32090, 1405.72650, 1202.50890, 1338.52980, 1390.46420, 1140.39110, 1064.61350, 1035.57040, 1082.00650
wc-scalar: 420.57850, 881.73340, 404.27870, 368.19950, 353.30450, 364.59350, 366.56900, 440.15770, 539.13050, 788.94240, 597.04200, 525.80470, 420.52710, 357.04420, 370.02210, 399.88950
wc-structural: 119.01940, 101.52690, 104.88070, 87.17700, 86.46560, 88.66150, 79.75110, 101.76000, 98.99590, 131.52280, 165.47460, 116.03250, 123.93430, 86.22700, 84.95730, 102.34660
e2-scorer: 1094.93520, 1159.11980, 849.45420, 745.49650, 507.08280, 509.11320, 487.58050, 496.50490, 499.00880, 555.44600, 597.95850, 589.78150, 478.70440, 502.42380, 502.70950, 620.24420
e2-scorer-scalar: 1005.29700, 919.20150, 1113.19730, 861.09350, 385.26290, 380.26520, 372.26540, 367.17140, 361.61080, 496.51770, 460.55940, 626.30560, 413.68310, 382.95430, 405.41030, 360.82700
e2-scorer-hoist: 996.00150, 877.02260, 945.40730, 613.25700, 387.64020, 409.62160, 377.18340, 372.94670, 359.49120, 539.00550, 504.68160, 637.90680, 601.64750, 393.09490, 369.46250, 441.71730
e2-scorer-structural: 929.04300, 866.95550, 932.79460, 469.48450, 425.77620, 397.72920, 379.86860, 356.18390, 378.11280, 433.87570, 481.35210, 576.26510, 532.20480, 376.26550, 327.67600, 459.33080
```

## Scorer CPU-time diagnostic

The process CPU times include user and kernel time across the process
threads. Documentation checks were also active during this diagnostic.
The table keeps wall medians so the CPU comparisons can be read in
the context of host activity.

| Variant | Wall median (ms) | CPU median (ms) | CPU p95 (ms) | CPU min (ms) | CPU max (ms) | Baseline CPU / median CPU |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Baseline | 1788.45335 | 734.37500 | 843.75000 | 593.75000 | 843.75000 | 1.000000000× |
| Scalar | 1573.14965 | 625.00000 | 718.75000 | 546.87500 | 718.75000 | 1.175000000× |
| Hoist | 1677.74675 | 601.56250 | 687.50000 | 531.25000 | 687.50000 | 1.220779221× |
| Structural | 1787.27020 | 578.12500 | 687.50000 | 531.25000 | 687.50000 | 1.270270270× |

Scalar elision saved 109.375 ms of median CPU time. Hoisting and borrowing
saved another 23.4375 ms. The map changes saved a further 23.4375 ms.
CPU ranges overlap, so the two smaller steps are approximate.
The structural variant used 21.3% less CPU time at the median, while its
wall median moved by 1.18315 ms. The diagnostic suggests less computation
in the scorer and leaves its wall-clock benefit unresolved.

Wall / CPU pairs in milliseconds, in run order.

```text
e2-scorer: 2896.28300/796.87500, 2447.77000/734.37500, 4536.02970/765.62500, 5113.43170/843.75000, 1881.88880/812.50000, 1769.61040/765.62500, 1436.15380/718.75000, 1568.00170/703.12500, 2204.00690/593.75000, 1332.76660/656.25000, 1092.86070/703.12500, 1500.25380/703.12500, 2075.58080/734.37500, 1807.29630/687.50000, 1512.20270/796.87500, 1673.48070/765.62500
e2-scorer-scalar: 2591.98020/625.00000, 1727.96890/578.12500, 3730.66090/656.25000, 3283.15430/671.87500, 1874.11890/718.75000, 1011.37490/687.50000, 1530.37890/609.37500, 1069.11490/640.62500, 1269.94810/625.00000, 1258.56550/640.62500, 1197.19630/593.75000, 1573.68940/546.87500, 1572.60990/609.37500, 1706.19780/578.12500, 2035.09490/640.62500, 956.06600/546.87500
e2-scorer-hoist: 2307.85780/656.25000, 2425.22020/625.00000, 2941.02700/640.62500, 2177.55050/609.37500, 1719.71860/640.62500, 1493.03890/625.00000, 1439.65580/546.87500, 1470.26170/531.25000, 1477.63690/593.75000, 1480.64320/562.50000, 1737.74450/531.25000, 1298.49340/531.25000, 1762.66810/546.87500, 1714.60370/546.87500, 1439.71500/625.00000, 1640.88980/687.50000
e2-scorer-structural: 2342.85800/546.87500, 2969.99250/578.12500, 3239.81580/671.87500, 1981.44330/546.87500, 1125.19440/578.12500, 1434.83420/609.37500, 1801.20590/609.37500, 1576.33050/640.62500, 1805.41130/531.25000, 1773.33450/546.87500, 1389.41130/578.12500, 1059.58740/531.25000, 1284.07550/578.12500, 3235.40460/687.50000, 3005.95480/625.00000, 1197.99830/562.50000
```
