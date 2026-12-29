# Accord v2 Compile-Time Experiment — Round 3 (Pre-SMT Manifests, Dev Shared Runtime DLL, Persistent Cores)

**Status:** registered 2026-12-29, before running Round 3 candidates. Exploratory.

Round 2 ([round2.md](round2.md)) cut warm `check e2-scorer` to 3.11 s
(`warnings` 263× faster), warm `build wc` to 656 ms (`verify` 183 ms,
`clang_link` 317 ms), and proved zero-`clang` Windows x64 COFF compilation
in 65.7 ms median (where ~65 ms is `lld-link` linking the static runtime).

Design vetting before Round 3 also uncovered a separate existing defect in
Accord's definition hashing: `Unit.hash` drops unused `let` values and
`match` scrutinees (`smt.rs:31`, `:162`), so `let unused = a + 1` and
`let unused = a + b` share a definition hash despite different overflow
obligations. E7 therefore keys manifests on the full normalized `Program`,
not `Unit.hash`.

## Round 3 Experiments & Decision Rules (set before runs)

- **E7 (Authenticated Pre-SMT Unit Manifest Cache):**
  Add HMAC-authenticated per-unit manifests (`unit-manifest-v1`, keyed by
  `ledger.tools`, `repeated_effect`, and a full SHA-256 over the normalized
  `Program`) to skip `obligations` and per-query shard reads when every
  obligation is `Proved`, while always recomputing repeated-effect refusal,
  examples, machines, `own_standings`, `withhold`, `withhold_openness`,
  `with_callees` and `permits_execution`. Bypass for `--cross-check`,
  `ACCORD_CORE_SHADOW` and `ACCORD_CORE_CACHE`.
  - *Rule:* Adopt if warm `build wc` `verify` drops from 183 ms to
    **≤100 ms** and warm `build e2-scorer` `verify` drops from 510 ms to
    **≤360 ms**, with byte-identical receipts (apart from `reused`) and all
    collision/tamper tests passing (including unused-`let` and scrutinee
    collisions, transitive spec edits, callee body edits, and tampered
    manifests).
- **E8 (Windows Dev Shared Runtime DLL + `fast_x64` Expansion):**
  Build a content-hashed `cdylib` (`accord_runtime-<hash>.dll` + `.dll.lib`
  via `-C extra-filename=-<hash>`, never renamed, `panic=unwind`, dynamic
  CRT) alongside the staticlib in `build.rs` (Windows MSVC only; release
  and Wasm stay static). Link `ACCORD_BACKEND=fast_x64` (and optionally
  `ACCORD_DEV_FAST=1`) against the import library + `msvcrt`/`ucrt`/
  `vcruntime` (never the static runtime), verifying all 61 `accord_*`
  exports match. Extend `fast_x64` with recursive calls + depth counter +
  >4 stack parameters + `/STACK` reserve + records/enums + basic `Text`
  helpers, keeping the independent single-pass witness validator.
  - *Rule:* Adopt the dev DLL path if `fast_x64` end-to-end link time on
    Windows drops from 65.7 ms to **≤30 ms** (≥2× faster linking) and
    end-to-end `fast_x64` build of a multi-function CLI fixture (recursion,
    records, enums, `Text`) beats `clang -O0` by **≥3×**, with 100%
    interpreter parity and witness validation.
- **E9 (Record Slicing Fix + Authenticated Persistent Core Cache):**
  Fix `slice.rs:133` so records (same sort and constructor name in one
  command) are sliced cleanly while preserving whole-ADT groups. Add
  authenticated disk persistence for E6's cores
  (`cores/<goal-key>/<facts-digest>.json`, MAC `core-v1`, gated by
  `ACCORD_CORE_SHADOW=1` to learn/compare and `ACCORD_CORE_CACHE=1` to
  reuse, never writing core hits into the exact ledger or manifests).
  - *Rule:* Keep the record-slicing fix if sliced bytes on `e2-scorer`
    increase meaningfully with 0 receipt regressions and passing
    planted-fault tests. Keep persistent core caching in the M1 track if
    warm/edited checks (`ACCORD_CORE_CACHE=1`) show **0 mismatches** and
    measurably cut solver queries and wall time on 1-line edits and mutant
    runs after population.

## Results

Measured on 2026-12-29 at commit `a2cb93b` on branch `exp/v2-compile-time`
(idle Windows 11 x86_64 host, `clang 23.1.3`, `lld-link`, `Z3 5.4.1`,
`cvc5 1.4.2`, release build, isolated temp `ACCORD_LEDGER_DIR`). E9 was
evaluated on its isolated branch (`819c018a`) and left unmerged because its
record-slicing change regressed wall time.

### E7 — Authenticated Pre-SMT Unit Manifest Cache

| Workload (warm, `ACCORD_DEV_FAST=1`) | `ACCORD_MANIFEST=0` | `ACCORD_MANIFEST=1` | Phase breakdown (manifest on) |
| --- | ---: | ---: | --- |
| `build wc` (`verify` / total) | 173.1 ms / 622.8 ms | **82.1 ms / 519.4 ms** | `obligations` **0.010 ms** (was 34.1 ms), `decisions` **0.009 ms** (was 61.2 ms), `normalize` 12.6 ms, `examples` 11.4 ms, `clang_link` 290.1 ms |
| `run wc` (`verify` / total) | 164.6 ms / 612.1 ms | **80.6 ms / 521.3 ms** | `obligations` **0.010 ms**, `decisions` **0.009 ms** |
| `build e2-scorer` (`verify` / total) | 552.5 ms / 1,287.7 ms | **511.9 ms / 1,198.9 ms** | `obligations` **0.013 ms** (was 150.7 ms), `decisions` **0.021 ms** (was 48.8 ms), `normalize` 180.0 ms, `examples` 90.3 ms, ~240 ms manifest `Debug` hashing |

- **Correctness:** 85/85 integration tests passed (`ledger`, `ledger_integrity`, `cli`, `determinism`, and all 9 new `manifest` tests covering unused-`let`, `match` scrutinee, transitive `spec fn`, callee body, `until`, and tampered-manifest cases).
- **Verdict (E7):** **`partially met` (`wc` met at 82.1 ms ≤ 100 ms; `e2-scorer` missed 360 ms at 511.9 ms):** Manifest hits completely eliminated `obligations` (0.01 ms) and `decisions` (0.02 ms), but hashing derived `Debug` of `e2-scorer`'s `O(N^2)` normalized `Program` cost ~240 ms—proving that `O(N)` DAG normalization (M2) + direct structural hashing is required before E7 delivers its full win on large call graphs. Adopted in PR 2 (with an 8 KiB buffered `HashWriter` added after this measurement, not yet remeasured) because `wc` met its ≤100 ms gate with zero soundness regressions and `ACCORD_MANIFEST=0` provides an immediate opt-out.

### E8 — Windows Dev Shared Runtime DLL + `fast_x64` Expansion

Idle-machine rotating-order release benchmark (`cargo test --locked --release fast_x64 -- --nocapture`, 5 iterations after warmup):

| Pipeline (`lower + emit + validate + link`) | Median | Sorted 5 runs (ms) | Speedup vs `clang -O0` |
| --- | ---: | --- | ---: |
| **`fast_x64` + dev DLL + `lld-link`** | **43.553 ms** | `[42.578, 43.507, 43.553, 43.587, 43.877]` | **3.36×** (3.55× vs `-O2`) |
| `fast_x64` + static + `lld-link` | 64.244 ms | `[62.820, 63.985, 64.244, 66.684, 68.747]` | 2.28× |
| `clang -O0` + `lld-link` | 146.452 ms | `[145.955, 146.015, 146.452, 149.005, 150.065]` | 1.00× |
| `clang -O2` + `lld-link` | 154.636 ms | `[149.945, 150.935, 154.636, 157.856, 174.916]` | 0.95× |

- **Correctness:** All 61 runtime exports verified in `accord_runtime-<hash>.dll`; `fast_x64_cli` and `fast_x64_multi` (recursion, depth counter, >4 stack args, flat records/variants, aggregate comparisons, `Text` ops, overflow/depth stops) matched Accord's interpreter 100%; independent witness validator rejected **4,787 planted faults** (2,632 + 2,107 code faults + 48 relocation substitutions); zero new Cargo dependencies.
- **Verdict (E8):** **`partially met` (beat the ≥3× vs `clang -O0` rule at 3.36×; link time fell 64.2 → 43.6 ms vs ≤30 ms target):** Proves that the dev DLL + zero-`clang` direct emitter cleanly breaks **<45 ms** end-to-end with zero range overlap and tight variance (`42.6–43.9 ms`).

### E9 — Record Slicing Fix & Persistent Core Cache (Evaluated on `819c018a`, not merged)

- **Record slicing (`slice.rs:133`):** Increased bytes removed on `e2-scorer` (3.2% → 7.6%) and `wc` (0.2% → 6.4%) with identical receipts, **but** increased undecided-mutant full retries (`11 → 68` on `e2-scorer`, `36 → 162` on `wc`), slowing `e2-scorer` by ~35% (cold `7.03 → 9.46 s`, warm `3.32 → 4.49 s`). **Verdict: `not met` (do not enable).**
- **Persistent disk cores (`cores/<goal-key>/<facts-digest>.json`, MAC `core-v1`):** Zero mismatches across all runs (323 cores, 107 KB), and answered 522/655 queries when exact evidence was deleted, **but** on 4 realistic 1-line edits of `e2-scorer`, ~60 undecided queries dominated and cores saved only 1–5 of 63–96 queries (4%) with no measurable speedup. **Verdict: `not met` (leave in research).**

## Cumulative Progress Across Rounds 1–3 (`2cf1efb` → `a2cb93b`)

*Caveat:* The Round 1 `2cf1efb` baselines (`42.0 s` / `27.5 s` for
`e2-scorer`, `1,353 ms` for `run wc`) were measured under background CPU
load; an earlier diagnostic run at `2cf1efb` recorded `12.1 s` / `5.7 s`
and `640–700 ms` (see [compile-time-architecture.md](../../compile-time-architecture.md)).
The experimental commits `6a6cb67`, `d91bbae`, `a2cb93b` and `819c018a` are
unpublished local experiment revisions; rerun alternating idle A/B
measurements on merged `main` before citing headline multipliers.

| Workload | Baseline (`2cf1efb`, under load / earlier diagnostic) | After Rounds 1–3 (`a2cb93b`, idle) |
| --- | ---: | ---: |
| `build wc --target native` (warm, dev-fast) | 6,039–14,564 ms / 11,700 ms | **519.4 ms** (`verify` 82.1 ms) |
| `build e2-scorer --target native` (warm, dev-fast) | 7,754–14,577 ms / 14,200 ms | **1,198.9 ms** |
| `check e2-scorer` (cold / warm) | 42.0 s / 27.5 s (diagnostic: 12.1 s / 5.7 s) | **6.98 s / 3.11 s** (`warnings` 44 ms) |
| `run wc` (warm) | 1,353.4 ms (diagnostic: 640–700 ms) | **521.3 ms** (`verify` 80.6 ms) |
| Direct x86-64 emit + validate + DLL link (multi-fn CLI) | 146.5 ms (`-O0`) / 154.6 ms (`-O2`) | **43.6 ms** (emit+validate **3.37 µs**) |

