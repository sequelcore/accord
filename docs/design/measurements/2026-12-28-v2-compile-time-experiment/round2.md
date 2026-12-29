# Accord v2 Compile-Time Experiment — Round 2 (Pushing Toward <100 ms & 100×)

**Status:** registered 2026-12-28, before running Round 2 candidates. Exploratory.

Round 1 ([README.md](README.md)) cut warm `build wc` from 6–14.6 s to
717 ms (`-O0` + `lld-link`), cut `tesota` cold check 2.33× via mutant
prefiltering, and proved a 2.07 µs TPDE-style direct x86-64 scalar emitter
+ witness validator. Round 1's `ACCORD_PROFILE=1` instrumentation also
exposed the exact next walls:

1. Warm `check e2-scorer` spends **11,633 ms of 15,565 ms (75%)** in
   `warnings` (`empty_domains` + `idle_ensures`).
2. Warm `build wc` (717 ms) is split 50/50 between `verify` with 0 SMT
   queries (275 ms) and `clang -O0` + `lld-link` (270 ms); warm
   `build e2-scorer` spends 1,512 ms in `verify` with 0 SMT queries.
3. Mutant checking on `wc` still runs 3,380 SMT queries because concrete
   prefiltering only catches 37/769 mutants.

## Round 2 Experiments & Decision Rules (set before runs)

- **E4 (Warnings & Warm-Verify Wall):** Diagnose and eliminate the 11.6 s
  `warnings` wall in `empty_domains`/`idle_ensures` and cut warm
  zero-query `verify` + `Ledger::open` overhead (#206).
  - *Rule:* Adopt if warm `check e2-scorer` drops ≥3× (15.56 s → ≤5 s)
    **and** warm `build wc` `verify` drops ≥2× (275 ms → ≤135 ms) with
    identical verdicts and passing tests.
- **E5 (Direct x86-64 COFF `.obj` + `.pdata`/`.xdata` Unwind Emitter — No `clang`):**
  Extend `crates/accord/src/native/fast_x64.rs` from scalar JIT to emit
  real Windows x64 COFF `.obj` files with fixed-frame unwind metadata,
  runtime calls (`accord_start`, `accord_write_stdout`, `accord_stop`), and
  `Text`/scalar support, linked directly via `lld-link` under
  `ACCORD_BACKEND=fast_x64` without invoking `clang`, while running the
  independent single-pass witness validator on every emitted function.
  - *Rule:* Proceed to full M5 backend investment if end-to-end native
    `build` (emit + validate + `lld-link`) of a real Accord `main`
    executable runs ≥3× faster than `clang -O0` + `lld-link` (and ≥10×
    faster than `clang -O2`), matches interpreter output, passes the
    witness validator + planted faults, and exits cleanly on runtime stops.
- **E6 (Shadow-Mode Core-Keyed Unsat-Subset Proof Ledger — M1 Research):**
  Implement named-assertion unsat-core extraction and superset matching in
  shadow mode obeying all red-team soundness rules (full symbol sort +
  whole ADT + transitive `define-fun` hashing; both Z3 and cvc5 must prove
  `unsat` on the stored core; require `¬G` in the core to reject goal-free
  cores; 4 planted-fault tests).
  - *Rule:* Promote out of research only if shadow mode shows zero false
    matches against clean runs, passes all 4 planted-fault tests, and
    eliminates ≥15% of mutant or edited-function SMT queries on `tesota`,
    `e2-scorer`, or `wc`.

## Results

Measured on 2026-12-29 at commit `d91bbae` on branch `exp/v2-compile-time`
(idle Windows 11 x86_64 host, `clang 23.1.3`, `lld-link`, `Z3 5.4.1`,
`cvc5 1.4.2`, release build, isolated temp `ACCORD_LEDGER_DIR`).

### E4 — Warnings & Warm-Verify Wall

*Caveat:* The `2cf1efb` baseline column below was measured under background
CPU load; an earlier diagnostic at `2cf1efb` recorded `12.1 s` / `5.7 s`
for `check e2-scorer` and `640–700 ms` for `run wc`. Treat the Round 1 →
Round 2 comparison as primary until alternating idle A/B runs are recorded.

| Workload | Baseline (`2cf1efb`, under load) | Round 1 (`6a6cb67`) | Round 2 (`d91bbae`, idle) | Key phase win |
| --- | ---: | ---: | ---: | --- |
| `check e2-scorer` (cold) | 42,030.5 ms | 20,153.5 ms | **6,979.3 ms** | `warnings`: 11,993 → **37.9 ms** (317×) |
| `check e2-scorer` (warm) | 27,510.9 ms | 15,564.7 ms | **3,108.0 ms** (**5.0× vs R1**) | `warnings`: 11,633 → **44.3 ms** (263×) |
| `build e2-scorer` (warm, dev-fast) | 7,753.8–14,576.9 ms | 2,207.9 ms | **1,200.8 ms** (**1.8× vs R1**) | `verify` (0 SMT): 1,512 → **510.2 ms**; `ledger_open`: **25.3 ms** |
| `build wc` (warm, dev-fast) | 6,038.8–14,563.9 ms | 717.1 ms | **655.7 ms** | `verify` (0 SMT): 274.5 → **183.3 ms**; `ledger_open`: **28.1 ms** |
| `run wc` (warm) | 1,353.4 ms | 740.5 ms | **627.5 ms** | `verify`: **170.7 ms** |

- **Verdict (E4):** **`partially met` (strong win on warnings & `e2-scorer`, narrow miss on `wc` verify threshold):**
  Warm `check e2-scorer` beat the ≥3× rule (15.56 s → **3.11 s**, 5.0×) with
  byte-identical output; warm `build wc` `verify` fell from 274.5 ms →
  183.3 ms (1.5× vs the 2× / ≤135 ms target, because `normalize` 14 ms +
  `obligations` 41 ms + `decisions` 62 ms + `ledger_open` 28 ms now dominate
  and need M2's pre-SMT manifest cache to drop below 50 ms).

### E5 — Direct x86-64 COFF `.obj` + `.pdata`/`.xdata` Unwind Emitter (Zero `clang`)

Idle-machine rotating-order release benchmark (`cargo test --locked --release fast_x64 -- --nocapture`, 5 iterations after warmup):

| Pipeline (`lower + emit + validate + link`) | Median | Sorted 5 runs (ms) |
| --- | ---: | --- |
| **`fast_x64` COFF + witness validation + `lld-link`** | **65.735 ms** | `[64.474, 64.521, 65.735, 67.310, 69.135]` |
| `clang -O0` + `lld-link` | 148.443 ms | `[141.427, 148.114, 148.443, 152.629, 197.351]` |
| `clang -O2` + `lld-link` | 153.046 ms | `[149.970, 151.859, 153.046, 155.957, 158.169]` |

- **Direct emit + witness validation alone:** `2.720 µs` vs `26.577 µs` LLVM IR text vs `95,977 µs` `clang` IR→obj (**35,286× faster** than `clang` object compilation).
- **Correctness:** `fast_x64_cli` built a standalone Windows `.exe` from Accord source with **zero `clang`**, matching the interpreter's Unicode stdout, exit code 21 and all 4 overflow traps (exit code 4); independent witness decoder rejected **all 2,632 single-bit planted faults**; zero new Cargo dependencies.
- **Verdict (E5):** **`partially met` (end-to-end 2.26× faster than `-O0` on small fixture vs ≥3× rule, because ~65 ms is `lld-link` linking the static `accord_runtime.lib`):** Proves end-to-end zero-`clang` compilation works cleanly and confirms that a **dev shared runtime DLL (M3)** is the next lever to cut link time below 20 ms, while larger programs (`wc`, `e2-scorer`) will see much larger gains where `clang` currently spends 300–1,500+ ms.

### E6 — Shadow-Mode Core-Keyed Unsat-Subset Proof Ledger (M1 Research)

Full details in [e6-core-shadow.md](e6-core-shadow.md). Cold checks with Z3 5.4.1 and cvc5 1.4.2:

| Program / Suite | Queries | Shadow hits | Mutant hits | Mismatches |
| --- | ---: | ---: | ---: | ---: |
| `tesota` | 240 | 3 | 0 / 84 | **0** |
| `cedar` | 69 | 11 | 0 / 16 | **0** |
| `e2-scorer` | 630 | 145 | **92 / 310 (30%)** | **0** |
| 8 one-line edits (re-asked queries) | 270 | 22 (8%; 15/51 = **29%** non-mutant) | — | **0** |
| All 515 conformance cases (shared store) | 1,697 | 323 (19%) | — | **0** |

- **Planted faults:** All 4 red-team tests passed (missing ADT constructor, colliding normalized names, goal-free core, one-solver core), with an even stricter goal-free rule refusing any core either solver proves without `¬G`.
- **Verdict (E6):** **`met` on `e2-scorer` (30% mutant hits, 0 mismatches), keep in research:** Storing a core currently requires ≥5 solver runs while a hit saves 2, so it only pays off once cores **persist on disk across checks** rather than living in memory for one cold process.
- **Bonus bug found:** E2's `slice.rs` skipped any script declaring a record (133 of `e2-scorer`'s 305 obligations) because the record sort and constructor share a name.

## Limits

- Single Windows 11 x86_64 host with local `cvc5 1.4.2` (CI pins `1.5.0`); Linux/macOS and E5 `accord_serve` unwind-through-frame tests remain open.
- One pre-existing `cli.rs` test (`text_check_profiles_each_phase_on_stderr`) expects exact `ACCORD_PROFILE` lines and needs updating for E2's extra profile lines before merging to `main`.

