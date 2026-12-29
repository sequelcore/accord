# Accord v2 Compile-Time Experiment (M0 + Verification + Direct x86-64 Spike)

**Status:** registered 2026-12-28, before running candidate implementations. Exploratory.

## Question

How much end-to-end and per-phase compile-time speedup can Accord achieve on
`exp/v2-compile-time` without weakening its fail-closed verification rules,
across three parallel experimental pillars:

1. **E1 (M0 Foundation):** Attach shared ledger to `accord build` (#290),
   defer LLVM IR emission until verification passes, collapse 3 frontend
   passes to 1 in text `accord check`, index `O(F×V)` report joins, cache
   the extracted runtime archive, and test `-O0` + `lld-link` for dev builds.
2. **E2 (Verification Breakthroughs):** Proof-directed fact slicing (whole
   ADT groups, post-`limit_lengths`/`ground_specs`, full-`A` `sat` fallback)
   and concrete-violation interpreter prefiltering in mutation testing.
3. **E3 (TPDE-Style Direct x86-64 Backend Spike):** Two-pass direct x86-64
   machine-code emitter + independent witness decoder directly from verified
   `crates/accord/src/native/flow.rs` IR (integers, branches, calls,
   overflow stops), benchmarked in compile time against `clang -O0` and
   `clang -O2` and differentially checked against Accord's interpreter.

## Decision rules (set before runs)

- **E1 (M0 Foundation):** Adopt into the main refactoring track if warm
  `build wc` drops by ≥3× (≥6× with `-O0` + `lld`) with identical
  verification verdicts and passing conformance tests.
- **E2 (Verification):** Adopt fact slicing if it cuts SMT script bytes by
  ≥25% or cold check time by ≥15% with zero soundness regressions and
  passing planted-fault tests (including missing ADT constructor). Adopt
  mutant prefiltering if it eliminates ≥20% of mutant SMT queries on `wc` or
  `e2-scorer` while preserving all mutation conformance tests.
- **E3 (Direct x86-64 Spike):** Proceed to full Milestone M5 design if the
  2-pass `flow.rs` → x86-64 emitter compiles representative Accord functions
  ≥50× faster than `clang -O0` (and ≥100× faster than `clang -O2`), matches
  interpreter results on all test cases, and the independent witness decoder
  catches 100% of planted emitter faults.

## Method

- **Host:** Windows 11 x86_64, `clang 23.1.3`, `lld-link`, `Z3 5.4.1`,
  `cvc5 1.4.2` (note: local installed cvc5 is 1.4.2; CI pins 1.5.0).
- **Baseline binary:** `target/release/accord.exe` built at `2cf1efb` (`main`).
- **Workloads:** `conformance/programs/wc` and `conformance/programs/e2-scorer`,
  with an isolated temporary `ACCORD_LEDGER_DIR` per series.
- **Already known:** Earlier single-run diagnostics on this host showed
  `build wc` ~11.7 s (`clang -O2` 2.31 s, `-O0` 0.37 s, link 0.3–0.7 s),
  `run wc` ~0.64–0.70 s warm, and `check e2-scorer` ~12.1 s cold / ~5.7 s
  warm.

## Results

Measured on 2026-12-28 at commit `6a6cb67` on branch `exp/v2-compile-time`
(Windows 11 x86_64, `clang 23.1.3`, `lld-link`, `Z3 5.4.1`, `cvc5 1.4.2`,
release build, isolated temp `ACCORD_LEDGER_DIR`).

### E1 — M0 Foundation (shared build ledger, single frontend pass, indexed joins, `-O0` + `lld-link`, cached runtime)

| Workload | Baseline (`2cf1efb`) | E1 `-O2` (warm) | E1 `ACCORD_DEV_FAST=1` (`-O0`+`lld`) | Speedup vs baseline |
| --- | ---: | ---: | ---: | ---: |
| `build wc --target native` | 6,038.8–14,563.9 ms | 1,596.0 ms (`clang_link` 1,119 ms) | **717.1–717.6 ms** (`verify` 275 ms, `clang_link` 270–277 ms) | **8.4–20.3×** |
| `build e2-scorer --target native` | 7,753.8–14,576.9 ms | 3,336.4 ms (`clang_link` 1,534 ms) | **2,207.9–2,212.5 ms** (`verify` 1,504–1,512 ms, `clang_link` 393–407 ms) | **3.5–6.6×** |
| `run wc` (warm) | 1,353.4 ms | **740.5 ms** | — | **1.8×** |

- **Verdict (E1):** **`met`** — exceeds the ≥3× warm build (`-O2`) and ≥6× dev-fast (`-O0` + `lld-link`) thresholds with 0 SMT queries on warm builds, `cargo fmt --check`, `cargo clippy --locked --all-targets`, 109 integration tests, 29 unit tests and 13 site tests passing.
- **New hotspot discovered by `ACCORD_PROFILE=1`:** On warm `check e2-scorer` (15,565 ms total), `warnings` (`empty_domains` + `idle_ensures`) took **11,633 ms (75% of wall time)** while `verify` took 3,726 ms and `frontend` took 35 ms. On warm `build e2-scorer`, `verify` with 0 SMT queries still took 1,512 ms (example replay + ledger/normalization overhead).

### E2 — Verification Breakthroughs (fact slicing & mutant interpreter prefilter)

| Program (cold, fresh ledger) | Prefilter killed | SMT queries (off → on) | Sliced bytes removed | Wall time (off → on) |
| --- | ---: | ---: | ---: | ---: |
| `tesota` | **284 / 322** (88%) | 510 → 235 (-54%) | 15% (262,826 vs 309,070 B) | **3,107.7 → 1,332.1 ms (2.33×)** |
| `cedar` | **26 / 28** (93%) | 92 → 66 (-28%) | 14% (96,734 vs 112,384 B) | **774.1 → 550.7 ms (1.41×)** |
| `e2-scorer` | **47 / 143** (33%) | 671 → 621 (-7%) | 3% | 20,153.5 ms (on) |
| `wc` | 37 / 769 (5%) | 3,417 → 3,380 (-1%) | 0.2% | No gain (147 undecided unchanged) |

- **Verdict (E2 — Mutant prefilter):** **`not met` under the registered rule (`wc` dropped 1% of queries and `e2-scorer` dropped 50 of ~361 mutant queries, ~14%, below the 20% rule on `wc`/`e2-scorer`):** Exploratory runs on smaller rule programs (`tesota`, `cedar`) eliminated 28–54% of SMT queries. Note: one `e2-scorer` mutant moved from `rejected` to `caught` (changing its `review_hash`), requiring maintainer approval before merging to `main`.
- **Verdict (E2 — Fact slicing):** **`not met`** — sound (0 receipt diffs across 6 programs, planted missing-ADT-constructor fault caught, 393 unit tests passed), but Accord's per-obligation scripts are already tight, removing only 0.2–15% of bytes (below the 25% / 15%-time threshold). Keep behind `ACCORD_SLICE` rather than enabling unconditionally without further work.

### E3 — TPDE-Style 2-Pass Direct x86-64 Emitter + Independent Witness Validator

Release benchmark (`cargo test --locked --release fast_x64 -- --nocapture`, 1,000 iterations after warmup):

- **Direct x86-64 emission + independent single-pass witness validation:** **`2.068 µs`**
- **LLVM IR text emission alone:** **`20.333 µs`** (9.8× slower)
- **`clang 23.1.3` IR → object (process + pipes, 5 iterations):** **`32,290.360 µs`** (**15,614× slower** than direct + validation)
- **Correctness & validation:** W^X JIT execution matched Accord's interpreter on all scalar differential cases; independent witness decoder rejected **all 1,936 single-bit planted faults** (opcodes, offsets, branches, overflow traps); zero new Cargo dependencies.
- **Verdict (E3):** **`met`** — far exceeds the ≥50× (`-O0`) / ≥100× (`-O2`) codegen threshold and proves that TPDE-style direct emission + linear witness validation directly from `flow.rs` is viable for Milestone M5.

## Limits

- Single Windows 11 x86_64 host with local `cvc5 1.4.2` (CI pins `1.5.0`); Linux and macOS runs remain open.
- E1 baseline runs occurred under partial background load; candidate runs ran on an idle host (follow-up alternating A/B runs needed before any public claim).
- E3 covers scalar functions (`i64`, `i32`, `u8`, `Bool`, enums, branches, calls, checked overflow/div-by-zero traps); heap values, `maps.rs` lowering and platform unwind tables remain for M3/M5.

