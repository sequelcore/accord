# Stage 14d.1 baseline: where does time go?

**Draft, 23 December 2026.** Baseline timing, CPU share, peak working set
(RSS), and binary size for all three Stage 14 workloads (`wc`, `e2-scorer`,
and `e2-materials`) at pinned commit `e10a602` on Windows, before any
Stage 14d optimization.

**Verdict (`benchmark-readiness-review`):** `internal-decision-ready`. Every
recorded run exited with the expected code, empty stderr, and verified output
(exact bytes for `wc`, golden JSON / verdict checks for `e2-scorer`, and
full validation pass for `e2-materials`). Limits: single shared Windows
desktop host, no Linux/macOS run yet, and `n = 1` for slow (>10 s) check
phases.

## Pinned environment

- **Commit:** `e10a602` (`main`, after Stage 14c + OS runtime hardening)
- **Compiler:** `target/release/accord.exe` built with Rust 1.93.1
- **Backend:** `clang version 23.1.3` (`x86_64-pc-windows-msvc`, `-O2`)
- **Solvers:** Z3 5.4.1, cvc5 1.5.0
- **Host:** Windows 11, Python 3.11.9, normal desktop scheduling
- **Replay:** [measure.py](measure.py) · **Raw data:** [samples.csv](samples.csv)

## Checking and native compilation

| Workload | Phase | n | Median (range), ms | Accord CPU% | Peak RSS, MiB | Output binary |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `wc` | `check` (cold) | 1 | 108,975.1 | 25.2% | 115.85 | — |
| `wc` | `check` (warm ledger) | 1 | 40,183.7 | 49.6% | 86.39 | — |
| `wc` | `compile_native` (warm) | 5 | 3,485.9 (3,447.0–3,496.5) | 18.4% | 50.53 | 0.33 MiB (346,624 B) |
| `e2-scorer` | `check --cross-check` (cold) | 1 | 20,570.4 | 139.6% | 146.66 | — |
| `e2-scorer` | `check --cross-check` (warm) | 1 | 15,338.3 | 113.3% | 146.41 | — |
| `e2-scorer` | `compile_native` (warm) | 5 | 4,311.2 (4,122.1–4,556.8) | 44.2% | 152.23 | 2.86 MiB (2,999,296 B) |
| `e2-materials` | `check --cross-check` (cold) | 1 | 169,125.7 | 4.1% | 313.88 | — |
| `e2-materials` | `check --cross-check` (warm) | 1 | 148,463.5 | 5.5% | 313.61 | — |
| `e2-materials` | `compile_native` (warm) | 5 | 10,497.2 (8,410.6–12,099.6) | 37.5% | 319.93 | 3.09 MiB (3,239,424 B) |

## Startup and native execution

| Workload | Phase | Case | n | Median (range), ms | CPU% | Peak RSS, MiB |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| `wc` | `startup` | `empty.bin` (0 B) | 12 | 11.5 (10.6–12.7) | 68.2% | 4.52 |
| `wc` | `execute` | `small.txt` (4 KiB) | 12 | 12.2 (11.2–13.5) | 0.0% | 4.52 |
| `wc` | `execute` | `mixed.bin` (64 MiB + 8 B) | 12 | 61.2 (50.3–72.1) | 76.6% | 4.52 |
| `wc` | `execute` | `lines.txt` (256 MiB + 3 B) | 12 | 176.6 (143.6–207.4) | 97.3% | 4.52 |
| `e2-scorer` | `startup` | `--self-test` | 12 | 10.4 (9.8–13.9) | 0.0% | 4.37 |
| `e2-scorer` | `execute` | `control-0` (pass `true`, 10k draws) | 7 | 567.2 (527.9–609.0) | 99.2% | 7.14 |
| `e2-scorer` | `execute` | `control-1` (pass `false`, 10k draws) | 7 | 651.6 (522.0–751.1) | 98.3% | 7.21 |
| `e2-scorer` | `execute` | `control-2` (pass `null`, 10k draws) | 7 | 588.6 (495.0–632.9) | 95.6% | 7.25 |
| `e2-materials` | `execute` | `verify-materials` (12 categories) | 5 | 13,922.0 (13,312.1–16,315.2) | 6.8% | 30.74 |

## Limiters and hotspots for 14d.2–14d.4

1. **Warm-ledger checking still re-runs work (`wc` 40 s, `e2-scorer` 15 s, `e2-materials` 148 s).**
   - `e2-materials` spends 94.5% of its 148 s warm `--cross-check` waiting on external solver processes; `e2-scorer` spends 15.3 s at >100% CPU (parallel interpreter/example re-runs or uncached checks); `wc` spends 40.2 s re-running undecided obligations.
   - Because `e2-materials` execution invokes `accord check` 12 times as child processes, 93% of its 13.9 s wall time is child-process checking (only ~0.95 s CPU is in `e2-materials` itself).
2. **`e2-scorer` native execution (567–652 ms, 96–99% single-core CPU, 7.2 MiB RSS).**
   - Pure CPU bound inside the 10,000 bootstrap draws: persistent `Map<Rat, i64>` updates (currently provisional WBBT with per-update path allocation), `Rat` arithmetic, and collection transforms. Prime target for **14d.2** (loop/call codegen) and **14d.3** (runtime allocations & map layout).
3. **`wc` native execution on 256 MiB (`lines.txt`: 176.6 ms, 97.3% CPU, 4.52 MiB RSS).**
   - Already down from 303.2 ms in [14b](../2026-12-17-stage-14b-wc/README.md) after ownership-IR indexing, and now ~1.27× matched Rust (139.4 ms). Still copies each 64 KiB chunk into a fresh owned buffer per read (**14d.3** stream buffer reuse) and keeps bounds/overflow checks in the inner byte loop (**14d.2** / **14d.4**).
4. **Native compile time & binary size (`e2-scorer` 4.3 s / 2.86 MiB, `e2-materials` 10.5 s / 3.09 MiB, 320 MiB compiler RSS).**
   - Both binaries are ~9× larger than `wc` (0.33 MiB), with ~60% of `compile_native` time in `clang -O2` optimizing emitted LLVM IR and ~40% in `accord` itself (including a 1.69 MiB call-depth error message global for the Unicode lookup table in `e2-data/json`).

## Stage 14d.2–14d.5 changes, audit, and generalization

### 14d.2 — Compiler: inline integer fast paths for `Rat`

Commit `8d55735` added inline LLVM fast paths in `crates/accord/src/native/emit.rs`
for `Op::RatFromInt` (`n != i64::MIN`) and `Op::RatArith` (`+`, `-`, `*` when
both denominators equal `1` without signed overflow or `i64::MIN`), falling
back to the runtime helpers on non-integers or overflow.

### 14d.3 — Runtime: zero-copy chunk reads and `rc == 1` in-place map updates

Commit `51bbecd` made two runtime changes:
- **`accord_chunk` (`crates/accord-runtime/src/lib.rs`):** reads file chunks
  directly into the `accord_alloc` payload via `ReadFile` (Windows) / `read`
  (Unix), eliminating the 64 KiB `vec![0]` zero-fill and `memcpy` per chunk.
- **Persistent WBBT `insert` (`crates/accord/src/native/{lower,maps}.rs`):**
  changed `Op::Insert` to consume the map operand so `@accord.map.grow` updates
  uniquely owned (`rc == 1`) spine nodes in place (0 allocations on balanced
  updates and in-place value replacement) while falling back to persistent
  path-copying whenever `rc != 1`.

### 14d.4 — Proved-fact check elision audit

Audited the hot-loop safety checks (`wc`'s `Tally.add` byte-loop overflow and
bounds checks; `e2-scorer`'s `draw` loop `left - 1` and `people[d.value]`)
against all six conditions in
[native-code-constraints.md](../../native-code-constraints.md#use-a-proved-fact-only-under-six-conditions):

- **Condition 1 (Verified standing):** Fails for `wc` (`incomplete`) and `draw`
  (`open when true`).
- **Condition 3 (Exact fact):** Per-site obligation-to-IR provenance is not yet
  threaded into `lower.rs`/`emit.rs`.
- **Condition 6 (Stated trust / formal translation validation):** Blocked —
  [native-code-constraints.md](../../native-code-constraints.md#test-generated-code-now-prove-it-later)
  requires formal translation validation before emitting proof-reliant flags
  (`nsw`, elided bounds checks); native builds currently rely on differential
  testing.

**Decision:** Retain all runtime safety checks (overflow, bounds, division,
call depth, and allocation accounting) until formal translation validation is
in place.

### 14d.5 — Paired A/B results and generalization (`e10a602` vs `51bbecd`)

Paired alternating A/B runs on a quiet desktop (12 timed rounds + 2 warm-ups
for `wc`; 7 timed rounds + 2 warm-ups for `e2-scorer`), with zero range overlap
between baseline and 14d.2+14d.3 on every workload:

| Workload | Case | Baseline (`e10a602`), ms | After 14d.2+14d.3 (`51bbecd`), ms | Speedup |
| --- | --- | ---: | ---: | ---: |
| `wc` | `mixed.bin` (64 MiB + 8 B) | 38.0 (37.2–39.4) | **35.3 (34.6–36.1)** | 1.08× (+7.2%) |
| `wc` | `lines.txt` (256 MiB + 3 B) | 130.7 (129.5–131.8) | **120.9 (118.5–128.5)** | 1.08× (+7.5%) |
| `e2-scorer` | `control-0` (`pass_true`) | 426.3 (418.6–436.5) | **370.6 (365.8–372.4)** | 1.15× (+13.1%) |
| `e2-scorer` | `control-1` (`pass_false`) | 445.8 (438.1–500.7) | **385.9 (381.0–402.9)** | 1.16× (+13.4%) |
| `e2-scorer` | `control-2` (`pass_null`) | 426.6 (418.9–443.1) | **372.0 (367.1–377.7)** | 1.15× (+12.8%) |

Full post-optimization replay across all three workloads ([samples-after.csv](samples-after.csv),
`measure.py --skip-check`):
- `wc`: build `3.33 s`, startup `6.7 ms`, `lines.txt` `121.1 ms (119.6–122.8)`, RSS `4.52 MiB`
- `e2-scorer`: build `4.00 s`, startup `6.7 ms`, controls `381.3 / 409.0 / 383.4 ms`, RSS `7.2–7.4 MiB`
- `e2-materials`: build `7.15 s`, `verify-materials` `12.30 s (12.11–12.44 s, 6.5% CPU in binary)`, RSS `30.93 MiB`, no regressions.

All outputs matched byte-for-byte across interpreter, Node, and native.
Limits: measured on one Windows 11 x86_64 host; Linux and macOS performance
generalization remains open until measured on those platforms.
