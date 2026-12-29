# Accord v2 compile-time architecture: 10–100× faster verification and builds

**Proposal · 2026-12-28 · checked at `2cf1efb`**

This proposal sets out an ambitious, first-principles refactoring plan for
Accord's compiler, verification engine and native backend. It is a proposal,
not an accepted roadmap change: it respects
[What comes after stage 15](after-stage-15.md) and
[Native code constraints](native-code-constraints.md), separates proven
engineering steps from research mechanisms (marked **research, shadow mode
only**), and lists the maintainer decisions required before changing public
flags, hashes, receipt promises or stage order.

## 1. Outcome and honest bounds

Compile time in Accord spans three distinct workloads with different
ceilings. All post-baseline speedups below are **hypotheses** until
Milestone M0 measures them on pinned solvers.

| Workload | Target hypothesis | Why |
| --- | --- | --- |
| Warm `accord check` (unchanged or single-definition edit) | **50–100×** (151 s → 0.2–1.5 s) | Current warm checks re-run undecided mutants, repeat frontend passes and rebuild full SMT scripts before checking cached conclusions. |
| Warm native dev `accord build` | **50–100×** (11.7 s → 50–150 ms) | Current builds skip the proof ledger, invoke `clang -O2` on one monolithic `.ll` file and re-extract the runtime archive on every build. |
| Cold `accord check` (empty cache) | **3–10×** end-to-end (up to 100× on selected hot paths like exploration and mutant replay) | Fail-closed dual-solver proofs (Z3 and cvc5) are real computational work; cold gains come from smaller proof queries, faster exploration and compiled mutant prefiltering, never from skipping proofs. |

By Amdahl's law, removing any single phase gives at most
`1 / ((1 − f) + f / k)`. Replacing LLVM alone gives under 1.5× on today's
`accord build` while verification dominates wall time. Reaching 50–100×
requires attacking verification reuse, query size, frontend/IR layout,
linking and code generation in order.

## 2. Current measured and audited bottlenecks

The [December 23 baseline](measurements/2026-12-23-stage-14d1-baseline/README.md)
(at `e10a602`, Windows release build) recorded cold/warm checks of
109 s / 40.2 s for `wc`, 20.6 s / 15.3 s for `e2-scorer` and
169 s / 148.5 s for `e2-materials`, with native builds of 3.5 s, 4.3 s and
10.5 s.

Single-run diagnostic timings at `2cf1efb` (Windows 11, release binary, Z3
5.4.1, cvc5 1.4.2; indicative only, not a formal benchmark):

| Measurement | Diagnostic time | Dominant cause |
| --- | ---: | --- |
| `check wc` (cold / warm) | 317 s / 151 s | ~27 s Accord CPU, then ~120 s waiting on three Z3 mutant queries hitting the 120 s watchdog (147 of 769 mutants undecided) |
| `check e2-scorer` (cold / warm) | 12.1 s / 5.7 s | Mutation and repeated per-check work |
| `run wc` (warm, 393/395 proofs reused) | 0.64–0.70 s | Tool identity hashing and version probes (~0.5 s in [#206](https://github.com/sequelcore/accord/issues/206)) plus full report assembly |
| `build wc` (native) | 11.7 s | ~9 s re-deciding every obligation because `build` never attaches the ledger ([#290](https://github.com/sequelcore/accord/issues/290)); `clang -O2` is 2.31 s (`-O0` is 0.37 s); linking is 0.3–0.7 s |
| `build e2-scorer` (native) | 14.2 s | Missing ledger; `clang -O2` is 4.77 s (`-O0` is 0.67 s) |

### Confirmed structural bottlenecks in `2cf1efb`

1. **Three frontend and normalization passes in text `accord check`:**
   [main.rs](../../crates/accord/src/main.rs) runs verification, then
   `empty_domains` and `idle_ensures` ([lib.rs](../../crates/accord/src/lib.rs)),
   each re-parsing, re-typechecking and re-normalizing the whole program.
2. **Quadratic transitive normalization:**
   [identity.rs](../../crates/accord/src/identity.rs) copies reachable callee
   bodies per root and numbers enums/records from each root (`O(N^2)` on call
   chains).
3. **Quadratic report joins:**
   [evidence.rs](../../crates/accord/src/evidence.rs) repeatedly scans
   verdicts, examples and openness per function (`O(F × V)`).
4. **Build commands skip the shared ledger ([#290](https://github.com/sequelcore/accord/issues/290)):**
   Both native and TypeScript `accord build` construct plain solvers with no
   ledger attached.
5. **LLVM IR emitted before verification passes:**
   [native.rs](../../crates/accord/src/native.rs) lowers and formats the
   entire LLVM module before checking whether verification succeeded.
6. **Whole-prelude SMT emission:**
   [obligation.rs](../../crates/accord/src/obligation.rs) and
   [obligation/smt.rs](../../crates/accord/src/obligation/smt.rs) construct a
   shared prelude of callee declarations, list/call facts, datatypes and
   specifications per function rather than slicing facts per obligation.
7. **Serial tree-walking exploration:**
   [explore.rs](../../crates/accord/src/explore.rs) runs serial BFS up to
   2,000,000 interpreter calls (`MAX_CALLS`) and 100,000 states (`MAX_STATES`),
   cloning structured states and rebuilding environments on every step.
8. **Monolithic textual LLVM IR + `-O2` + runtime re-extraction:**
   [native.rs](../../crates/accord/src/native.rs) extracts the embedded
   runtime archive into a fresh directory and runs `clang -O2` on one `.ll`
   file per build; [native/ir.rs](../../crates/accord/src/native/ir.rs) uses
   position-numbered symbols and an internal thread-local `@accord.depth`
   counter that block safe object reuse.

## 3. Research, literature and tool foundations

Repository mechanisms and recent papers below were checked directly against
their sources; the five classical citations listed in Section 7 are marked
for primary-source re-verification before external publication.

### Verification engines, slicing and proof certificates

- **Verus** (Lattuada et al., SOSP 2024; `verus-lang/verus`, `fb527910`):
  trigger-indexed axiom pruning (`vir/src/prune.rs`), `spinoff_prover`
  isolation for heavy functions (`rust_verify/src/buckets.rs`) and bounded
  in-process evaluation (`vir/src/interpreter.rs`), yielding 3–61× faster
  verification in its evaluation.
- **Dafny & Boogie** (`dafny-lang/dafny`, `1191dff2c`), **F\***
  (`fstarlang/FStar`, `a90a3c65b2`, `FStarC.SMTEncoding.Pruning.fst`) and
  **Creusot** (`creusot-rs/creusot`, `050540280`): symbol/trigger-based
  context pruning and assertion isolation before SMT emission.
- **Fine-Grained Caching of Verification Results** (Leino & Wüstholz,
  CAV 2015) and **KLEE counterexample/unsat subset caching** (Cadar et al.,
  OSDI 2008): call/CFG-level caching and monotonic `unsat` reuse under
  stronger assumption sets.
- **Equality saturation & proof-producing checkers:** `egglog` (Willsey et
  al., PLDI 2023) for bounded algebraic simplification; Lean 4's verified
  LRAT checker (`leanprover/lean4`, `10a199ed5b`,
  `Std/Tactic/BVDecide/LRAT/Checker.lean`); **cvc5 CPC** with **Ethos** and
  **Logos** (IJCAR 2026) and **Carcara** (Alethe, never with
  `--allowed-rules`). Note: `cvc5 1.5.0` coverage across Accord's `Int` +
  `String` + `Seq` + ADT combinations must be benchmarked directly; Alethe
  has no blanket guarantee for general sequences and ADTs.
- **Mutation & model checking:** **Mutant schemata** (Untch et al.,
  ISSTA 1993), **AccMut** state-splitting/equivalence clustering (Wang et
  al., ISSTA 2017) and **LTSmin** partitioned parallel state-space
  exploration (Kant et al., TACAS 2015).

### Incremental compiler cores, direct backends and linkers

- **Build Systems à la Carte** (Mokhov, Mitchell & Peyton Jones, ICFP 2018)
  and **Salsa** (`salsa-rs/salsa`): verifying traces and early cutoff when
  observable digests do not change.
- **Blood** (`anomalyco/blood`, `eec87c7c4`): persistent content-addressed
  BLAKE3 store, **facet-level dependencies** (signature, effects, ABI, body,
  object, diagnostics) and recorded **negative lookups** (`Absent`). Dual
  x64/ARM64 dev backends alongside LLVM + `lld-link`/`ld64`/`lld`.
- **Rattle & AnTT** (`anthropics/rattle`, `3237c1496`): strict separation of
  unproved incremental builds from verdict-producing proofs; pre-SMT
  declaration-group verification caching in `antt-elab/src/incr/mod.rs`.
- **Silk** (`silk-lang/silk`, `889fdbe74`): demand-driven module graph,
  fine-grained body/object caches and direct x86-64/AArch64 backends beside
  LLVM (including compact `.eh_frame` generation in `x86_unwind.silk`).
- **FTLC** (`rysana-os/ftlc`, `1786465`): arena allocation, deferred body
  parsing and **largest-first parallel scheduling** (`parallel.h:150`).
  *(SIMD lexing is skipped for Accord: parsing took <1 ms in earlier traces.)*
- **TPDE** (Schwarz, Kamm & Engelke, arXiv:2505.22610, 2025; `tpde2/tpde`,
  `0f48fc6`): two-pass baseline backend (Pass 1: RPO layout, loops,
  liveness; Pass 2: fused instruction selection, register allocation and
  encoding), compiling 8–24× faster than LLVM `-O0` with code ~1.54× slower
  than `-O1`. Accord's [Ownership IR](../../crates/accord/src/native/flow.rs)
  already provides dense IDs, SSA block parameters and explicit RC ops.
- **Witness-checked translation validation:** Necula (PLDI 2000), Rideau &
  Leroy (CC 2010) and **Crocus** (ASPLOS 2024)—emitting a register/slot
  witness per operation so an independent linear-time decoder validates
  `flow → machine bytes`.
- **Cranelift** (`bytecodealliance/wasmtime`), **LLD** (`lld-link`/`lld`)
  and **Wild** (David Lattimore; Linux ELF + Wasm by late 2026, macOS/Windows
  in progress).

## 4. Accord v2 target architecture

```text
Source files
  │
  ▼ (single pass → local-ID flat arena per definition, Wasm-compatible)
Facet-Tracked Store (Contract · SpecBody · ImplBody · Ownership · ABI · Absent)
  │
  ├──► Proof-Directed Slicer (after limit_lengths & ground_specs)
  │       ├── [research, shadow] Core-keyed unsat-subset ledger
  │       ├── [research, shadow] Pre-SMT checked-eval / affine / egglog hints
  │       └── Dual-solver pool (Z3 + cvc5, largest-first) → authenticated ledger
  │
  ├──► Verification Kernels (JIT / bytecode, candidates only → interpreter replay)
  │       ├── Mutant schemata + AccMut counterexample matrix
  │       └── Fused parallel BFS machine explorer
  │
  └──► Native / TypeScript Codegen (only after verification passes)
          ├── flow.rs (~25 core ops + runtime calls, maps.rs lowered into flow)
          ├── dev:     [Phase 1–2] clang -O0 + cached coarse objects + shared runtime + lld/wild
          │            [Phase 3]   TPDE-style direct emitter (or Cranelift) + witness validator
          └── release: LLVM -O2 + lld/wild (validated via Stage 19 #177 + #291)
```

### Pillar A — Flat arena IR and facet-tracked incremental store

- **Local-ID flat arena:** Replace recursive `Box`/`Vec`/`String` ASTs with
  one flat column arena per definition (`tag: u8`, `payload: u32`,
  `first_child: u32`, `span: u32` in postorder) plus interned symbols and
  types. Safe Rust with `u32` indices builds identically for native and Wasm.
  Local IDs never enter content hashes.
- **Linear DAG normalization:** Accord forbids mutual recursion, so its call
  graph is a DAG with self-loops. Number enums/records per definition with
  renaming tables on call edges to cut normalization from `O(N^2)` to
  `O(N)`. Because `review_hash` covers `definition.hash`, run the new hash
  in shadow mode and make **one approved cutover** with no permanent dual
  path.
- **Custom fixed-query facet store:** Rather than pulling in a general
  in-memory Salsa runtime, implement a small persistent facet store modeled
  on Blood (`query.blood`) and Salsa backdating, tracking six facets
  (`Contract`, `SpecBody`, `ImplBody`, `Ownership`, `NativeAbi`,
  `Absent(scope, name)`). Wasm uses the same trait over an in-memory store.
- **Fail-closed rule:** Cache authenticated per-obligation solver
  conclusions only. **Always recompute** dependency standing, withholding
  ([standing.rs](../../crates/accord/src/evidence/standing.rs)), examples
  and execution permission.

### Pillar B — Verification engine breakthroughs

1. **Proof-directed fact slicing (cold & warm SMT speedup):**
   Intern typed terms in a shared DAG and slice per obligation from `¬G`
   over reachable symbols and complete trigger groups.
   *Mandatory soundness rules:*
   - Slice datatypes as **whole mutually recursive groups**; never drop a
     constructor or field (doing so strengthens the theory and can create a
     false `unsat`).
   - Run slicing **after** `limit_lengths` and `ground_specs`, requiring
     every retained assertion to appear verbatim in full `A`.
   - Keep `(set-logic ALL)` and cvc5 `--mbqi`; do not narrow logics without
     independent equivalence evidence.
   - Keep retained `define-fun` bodies byte-identical (or replace with an
     uninterpreted function).
   - On `sat` from a slice, accept only via authoritative interpreter replay;
     otherwise retry on full `A`. If Z3 and cvc5 disagree (`sat` vs `unsat`)
     on the same slice, report the disagreement immediately—a full retry
     must never hide it.

2. **Core-keyed unsat-subset ledger *(research, shadow mode only)*:**
   Emit assumptions and body bindings as separately named assertions; on
   `unsat`, extract the unsat core, re-solve it, and reuse `unsat` when a
   later obligation is a superset of those assertions (which also skips the
   first SMT query for any mutant touching only bindings outside the core).
   *Mandatory soundness rules:*
   - Normalized names (`p0`, `f0`, `E0`) collide across functions: hash each
     assertion together with its symbols' sorts, whole datatypes, transitive
     `define-fun` bodies and generated axioms.
   - **Both** Z3 and cvc5 must prove `unsat` on the same stored core.
   - Reject **goal-free cores** from superset reuse (contradictory
     assumptions from an unproved recursive `spec fn` would falsely match
     unrelated obligations); require `¬G` in the core for superset reuse and
     always recompute `unverified_specs` withholding.
   - Store only the raw fact "both `unsat`", never an outcome; `sat` never
     transfers to a superset.
   - Record core provenance and keep cold runs authoritative in CI so
     `review_hash` cannot drift with cache history.

3. **Proof-producing pre-SMT engine *(research, shadow mode only)*:**
   Bounded checked evaluation, arbitrary-precision affine arithmetic with
   linear-combination certificates, and guarded `egglog` simplification.
   *Mandatory soundness rules:*
   - `AGENTS.md` requires solver proof and `combine.rs` requires dual-solver
     agreement. Run this engine strictly as an untrusted hint/simplification
     generator or in shadow mode; promoting its kernel to a deciding
     authority requires an explicit maintainer decision and a distinct
     receipt outcome.
   - Preserve Accord semantics: mathematical integers in contracts (big
     integers or refuse on overflow, never wrap), no global e-class merges
     across `if`/guards, unspecified out-of-range `seq.nth` / absent `get`,
     `Text` code points up to `U+2FFFF`, and range obligations on both
     operands of `and`/`or`.

4. **Mutant schemata + AccMut matrix + fused parallel BFS explorer:**
   - **Mutants:** Compile a function and its up to 64 mutants once with
     selectors; evaluate a counterexample matrix (examples, stored
     counterexamples, boundary values) propagating changes only through
     affected DAG nodes and clustering identical states. Because mutants are
     judged in `Mode::Math` while native code stops on overflow, use a
     per-mutant status return, fuel and depth counter (never `accord_stop`
     exiting the batch), treat overflow/depth/fuel stops as "no verdict",
     never apply proof-based flags (`nsw`) to unverified mutants, and
     **replay every candidate kill in the interpreter**. Never infer
     `equivalent` or `survived` from concrete execution.
   - **Machine explorer:** Compile each machine into a fused transition
     function (packed finite states, failed-obligation bitset), explore BFS
     levels in parallel across cores, commit in canonical
     `(parent, member, argument index)` order, compare complete states on
     every SIMD hash match, and replay traces independently.

### Pillar C — Unified direct backend (`flow.rs` → dev objects + JIT + validation)

- **Clean `flow.rs` boundary:** Split `native/lower.rs` (~55 ops) into ~25
  machine-level ops plus runtime calls, and move the ~897 lines of raw LLVM
  text in [native/maps.rs](../../crates/accord/src/native/maps.rs) into
  `flow.rs` templates so the ownership verifier covers maps too.
- **No executable image patching (cut):** Request isolation requires
  unwinding through compiled frames into `catch_unwind`
  ([accord-runtime/src/lib.rs](../../crates/accord-runtime/src/lib.rs)).
  Always emit standard object files with fixed-frame unwind tables
  (Windows `.pdata`/`UNWIND_INFO` + stack probe, Linux `.eh_frame`, macOS
  compact unwind + DWARF fallback) and link with a production linker
  (`wild` on Linux, `lld-link` on Windows, system linker on macOS).
- **Dev shared runtime + stable symbols:** For native dev builds, link
  against a content-hash-named shared runtime library loaded by exact path
  (same dynamic CRT as compiled code, `panic=unwind`, Wasm keeps static
  `panic=abort`). Replace position-numbered symbols in `native/ir.rs` with
  stable names. Because Windows cannot import `thread_local` variables
  across DLLs, keep `@accord.depth` in one executable object or behind a
  runtime accessor function.
- **TPDE-style direct emitter (or Cranelift) + witness validation:**
  In Phase 3, emit x86-64 (then ARM64) directly from `flow.rs` in two
  passes—serving both sub-50 ms dev objects and in-process JIT kernels
  (with `W^X` / `MAP_JIT` and interpreter replay)—plus an independent
  single-pass witness decoder checked against offline dual-solver template
  lemmas. Keep LLVM `-O2` for `--release` (validated by Stage 19 `#177` and
  `#291`).

## 5. Phased refactor roadmap and stop rules

Every milestone ships independently using expand-migrate-contract, with the
old path checked in shadow before deletion.

| # | Milestone | Scope | Exit gate |
| --- | --- | --- | --- |
| **M0** | Measurement & zero-risk wins | Per-phase timing harness ([#220](https://github.com/sequelcore/accord/issues/220), [#286](https://github.com/sequelcore/accord/issues/286)); attach ledger to `build` ([#290](https://github.com/sequelcore/accord/issues/290)) and defer LLVM emit; collapse 3 frontend passes to 1; fix `O(F×V)` report joins; lazy `run` report ([#206](https://github.com/sequelcore/accord/issues/206)) with content-verified tool identity; longest-query-first scheduling | Identical receipts/outcomes; 5 alternating runs on pinned `Z3 5.4.1` and `cvc5 1.5.0`; warm `run wc` ledger-open < 0.1 s |
| **M1** | Proof-directed slicing & core-ledger shadow | Fact slicer (whole ADT groups, post-`limit_lengths`/`ground_specs`, full-`A` `sat` fallback); shadow-mode core-keyed ledger; benchmark `cvc5 1.5.0` CPC/Ethos/Logos coverage | Zero shadow mismatches; planted-fault suite passes (missing ADT constructor, colliding `p0`/`f0`, goal-free core, one-solver core) |
| **M2** | Flat arena, facet store & DAG normalization | Per-definition flat arena; custom facet store with `Absent` tracking; `O(N)` per-definition normalization in shadow mode, then one approved hash cutover | Old hashes byte-identical before cutover; Wasm playground receipts match native |
| **M3** | Clean `flow.rs`, dev `-O0` + `lld`/`wild` + shared runtime | Lower `maps.rs` into `flow.rs`; stable symbols + DLL-safe `@accord.depth` accessor; `-O0` + `lld-link`/`wild` + content-hashed dev shared runtime + coarse cached objects | Differential, sanitizer, call-depth and concurrent request-stop tests pass on Windows, Linux and macOS |
| **M4** | Compiled explorer & mutant-schemata kernel | Fused parallel BFS explorer + mutant-schemata/AccMut kernel (starting with bytecode or x86-64 JIT, interpreter replay mandatory) | Identical traces/counts; ≥20× on explorer time; planted mutant regressions pass |
| **M5** | Witness-checked direct emitter (dev) | TPDE-style 2-pass emitter (or Cranelift if chosen) + independent single-pass witness decoder with offline template lemmas | All planted faults caught (emitter and decoder); unwind gate passes at every call site; ≥3× faster than `clang -O0` + LLD |
| **M6** | Release validation & pre-SMT shadow | Stage 19 Accord-to-LLVM validation ([#177](https://github.com/sequelcore/accord/issues/177), [#291](https://github.com/sequelcore/accord/issues/291)); shadow-mode pre-SMT engine evaluation | Stage 19 command-guard target met |

**Stop rules (measure before building the next layer):**
- Skip the M4 JIT if M0 shows exploration and mutant replay are under 10% of
  check time (keep interpreter prefiltering + Rust bytecode).
- Skip the M5 custom emitter if M3 (`-O0` + `lld`/`wild` + shared runtime +
  cached objects) already brings warm edit-to-run under 150 ms, unless
  dev-build translation validation is an explicit goal.

## 6. Open decisions for maintainer approval

| # | Decision | Recommendation | Consequence |
| --- | --- | --- | --- |
| 1 | **Ordering vs. Stage 16 (*No known false approval*):** Run M0 alongside Stage 16, or finish Stage 16 completely first? | Run M0 alongside Stage 16 (no semantic changes), then sequence M1+ after Stage 16 | Immediate 5–15× wins + real M0 data to gate M2–M5 without delaying Stage 16's soundness fixes |
| 2 | **Dev native build profile:** Default `accord build --target native` to `-O0` + `lld`/`wild` + dev shared runtime, with `--release` for static `-O2`? | Yes | Adds public `--release` flag; dev builds drop ~6× in clang/link time, dev binaries run slower than `-O2` |
| 3 | **Normalization hash cutover (M2):** Approve a one-time cutover to per-definition DAG normalization after shadow verification? | Yes, one clean cutover | Cuts normalization from `O(N^2)` to `O(N)`; invalidates prior ledger/review hashes once |
| 4 | **Mutation prefilter & budget:** Allow replayed concrete mutant kills to resolve previously `undecided` mutants, and calibrate a lower mutant-only solver budget? | Allow replayed concrete kills now; calibrate budget after M0 | Receipts can move `undecided` → `caught` (only via replayed violations); never weakens proofs |
| 5 | **Pre-SMT engine & core ledger promotion:** Keep both in shadow mode until measured, or authorize receipt changes up front? | Shadow mode first; decide promotion from M1/M6 data | Preserves `AGENTS.md` dual-solver rule and `review_hash` reproducibility until evidence is in |
| 6 | **M5 backend (if M3 doesn't hit <150 ms):** Benchmark Cranelift first, or commit to a custom TPDE-style emitter for witness-checked dev validation? | Benchmark Cranelift first unless dev translation validation is a hard requirement | Cranelift covers x86-64/ARM64/3 OSes with lower maintenance; custom emitter is easier to validate |

## 7. How this was checked

This proposal was produced with AI-assisted code audits, architecture
design, source inspection of external compilers/verifiers and two rounds of
cross-vendor adversarial review. Model agreement is not evidence.

- **Checked directly in Accord (`2cf1efb`):** `main.rs`, `lib.rs`,
  `identity.rs`, `identity/normalize.rs`, `evidence.rs`,
  `evidence/standing.rs`, `evidence/machine.rs`, `explore.rs`,
  `obligation.rs`, `obligation/smt.rs`, `mutation.rs`, `run.rs`,
  `ledger.rs`, `solver.rs`, `solver/pool.rs`, `native.rs`, `native/flow.rs`,
  `native/ir.rs`, `native/lower.rs`, `native/maps.rs` and
  `accord-runtime/src/lib.rs`.
- **Checked directly in external repositories:** `anomalyco/blood`
  (`eec87c7c4`), `anthropics/rattle` (`3237c1496`), `silk-lang/silk`
  (`889fdbe74`), `rysana-os/ftlc` (`1786465`), `tpde2/tpde` (`0f48fc6`),
  `verus-lang/verus` (`fb527910`), `dafny-lang/dafny` (`1191dff2c`),
  `fstarlang/FStar` (`a90a3c65b2`), `creusot-rs/creusot` (`050540280`),
  `leanprover/lean4` (`10a199ed5b`) and `ufmg-smite/lean-smt` (`6750ec1`).
- **Literature checked:** Mokhov et al. (ICFP 2018), Leino & Wüstholz
  (CAV 2015), Lattuada et al. (SOSP 2024), Willsey et al. (PLDI 2023),
  Schwarz, Kamm & Engelke (arXiv:2505.22610, 2025), Xu & Kjolstad
  (OOPSLA 2021), Wang et al. (ISSTA 2017), Kant et al. (TACAS 2015);
  citations for KLEE (OSDI 2008), Untch et al. (ISSTA 1993), Necula
  (PLDI 2000), Rideau & Leroy (CC 2010) and Crocus (ASPLOS 2024) should be
  re-verified at primary sources before publishing externally.
- **Disputed and resolved via adversarial review:** Executable image
  patching was cut; Windows DLL `thread_local` export of `@accord.depth` was
  replaced with an executable object/accessor; fact slicing was constrained
  to whole ADT groups post-rewriting; core-keyed subset reuse and pre-SMT
  discharge were restricted to shadow mode with explicit planted-fault gates.
  No code or roadmap decision had been changed at `2cf1efb`; PR #307 and the
  pre-SMT manifest PR land the verified M0 and E7 slices.
