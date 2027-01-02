# Roadmap

Each stage runs end to end, from source to a result, and ends on a check
anyone can rerun. The targets that grow the language are real programs that
are already proved or tested elsewhere, and each stage adds only what its
target needs. The stages lead to a general-purpose language: verified rules
first, then state machines, data, complete programs with effects, a standard
library and native code. Tesota's proved rules were the first source; from
stage 7 each stage also takes a target from outside Tesota, so the language
isn't shaped by one product's needs. Every stage's target is chosen here in
advance; issues exist for the current stage and the next one, and later
stages will change as the earlier ones teach us.

## Decisions

Taken on 2026-12-30:

- **Outward verified cores first (C-ABI alongside TypeScript).** The
  [C-ABI outward-core experiment](docs/design/measurements/2026-12-30-cabi-outward-core-experiment/README.md)
  passed all five kill criteria across Windows, Linux and macOS (22.3 ns
  scalar call from Rust, 2.93 µs from Python, 0.56 µs text call from Rust,
  34/34 parity vectors, 0 leaks across 60,000 calls and 5 threads, clean
  C11/C++17 header). Compiling verified Accord cores out to host languages
  via TypeScript and C-ABI with first-order runtime boundary guards is the
  primary cross-language path; continuous inward extraction from host
  languages stays out of the roadmap unless a separately gated experiment
  proves it.
- **Keep the capability/provider language model; reject the callback adapter.**
  The [Track 1 provider experiment](docs/design/measurements/2026-12-30-track1-provider-experiment/README.md)
  built `aws-lc` cleanly on Windows, caught 9 of 9 planted faults, verified
  exact example caching and added 0.28% source tokens, but rejected its
  callback shim at +25.9 ns on 32 bytes (above the 20 ns limit), while a
  plain out-of-line C-ABI call measured 13.7 ns. A follow-up experiment
  tests a direct out-buffer C-ABI adapter and syntax-level bindings visible
  to `accord check`.
- **Proof-consuming native optimization gated by independent validation.**
  Exact structural identity ([#312](https://github.com/sequelcore/accord/pull/312)),
  independent `source -> flow` semantic validation
  ([#314](https://github.com/sequelcore/accord/pull/314)) and the
  proof-consuming native optimizer
  ([#315](https://github.com/sequelcore/accord/pull/315), 11.29× on 64 MiB
  `wc` / 19.7× plain ASCII) landed ahead of stage 20. The opt-in Windows RAM
  runner ([#316](https://github.com/sequelcore/accord/pull/316)) stays
  experimental after missing its 10 ms / 50 ms kill targets.
- **Proposal (open maintainer decisions):**
  1. Assign the [capability and provider boundary](docs/design/capability-and-provider-boundary.md)
     migration (`runtime fn` → `capability` / `provider` / `bind`, unlocking
     audited foreign providers and provider-level deterministic simulation
     testing) to a stage once the direct C-ABI adapter retry passes.
  2. Decide whether Track 1's syntax is judged by its experiment's kill
     criteria instead of stage 20's 25% token-reduction rule.
  3. Decide whether an independently checked `cvc5` CPC certificate
     ([verified CI architecture](docs/design/verified-ci-architecture.md))
     can eventually replace running both Z3 and cvc5 once Tier 3's
     experiment reports numbers.

Taken on 2026-12-27:

- **Plan stages 16 to 22, trust first.** Remove known false approvals and
  make revision comparison reliable before work on speed, syntax or a new
  backend. Any part of Accord may be replaced when a measurement supports
  it. The [decision record](docs/design/after-stage-15.md) gives the
  evidence, what is not planned and what would reopen it.
- **Stage 15 was finished before the public phase**, not after it. E4's
  first run stays at the first public alpha, as registered.

Taken on 2026-12-18:

- **Add step 14c.0 before maps.** The native backend gets an IR with
  explicit control flow, a pass that inserts reference counts and a
  verifier that checks each owned value is let go exactly once on every
  path. Maps, collection transformations and exact rationals then add
  counted values to that pass, not to the code that writes LLVM. The
  [design record](docs/design/native-ownership-ir.md) gives the evidence
  and the decisions approved with it. Reuse in place stays out of
  14c.

Taken on 2026-12-17:

- **Extend stage 14 in three steps.** Bring the two stage 13 applications
  to native code (14c), optimize across them and `wc` (14d), then use the
  same programs to exercise services, storage, concurrency and a graphical
  interface (14e). This moves long-running programs and concurrency forward
  from after stage 15. The [work sequence](#stage-14-work-sequence) gives
  the checks for each step. The [14b comparison](#stages) keeps its original
  scope and publication criterion.

Taken on 2026-12-13:

- **Stage 13 starts its next work with proof integrity.** The
  [architecture review](docs/design/stage-13-review.md) found a false
  individual proof, two collection failures and retained file handles.
  Address these before extending the affected mechanisms. Keep the
  [E2](docs/design/e2-human-review/README.md) scorer first (13a) and
  materials generator second (13b). Those names identify the delivery
  targets. The numbered steps below order the work across both targets
  ([#142](https://github.com/sequelcore/accord/issues/142)).

### Stage 13 work sequence

| Step | Focus | Check before moving on |
| --- | --- | --- |
| 13.0 | Architecture review | [Findings and experiments](docs/design/stage-13-review.md) recorded |
| 13.1 | Verification integrity and compiler correctness | Independent calls stay independent with fresh and reused proofs, collection checks neither panic nor emit duplicate declarations, and repeated file reads use bounded handles ([#178](https://github.com/sequelcore/accord/issues/178), [#179](https://github.com/sequelcore/accord/issues/179), [#180](https://github.com/sequelcore/accord/issues/180), [#181](https://github.com/sequelcore/accord/issues/181)) |
| 13.2 | Types, generics, equality and ordering | Establish which keys are admissible and check generic lookup, including a missing key |
| 13.3 | Memory, ownership and resource lifetimes | Check sharing, early termination and cleanup on errors across supported execution paths |
| 13.4 | Functions, closures and composition | Compare higher-order and first-order solutions to an E2 grouping operation, including captured values and effects |
| 13.5 | Errors, effects, capabilities and services | Distinguish permission, failure and proved guarantees for a replaceable operation |
| 13.6 | Modules and standard library | Exercise qualified imports and shared collections in the interpreter and generated TypeScript |
| 13.7 | Numerics, serialization and data processing | Compare the scorer's draws, arithmetic and results against agreed fixtures |
| 13.8 | Interoperability and system operations | Check generator file and process failures and account for trusted operations |
| 13.9 | Application validation and architecture review | Run both rewrites in CI and check their results, materials and trusted components |

Before each step, study its target, compare alternatives and record the
decision and expected outcomes. A topic on this list can end with an
existing construct meeting the need. Changes to the language or targets
require their own decision.

For 13.2, use the [one-repair baseline](docs/design/measurements/2026-12-13-agent-repair/README.md)
to compare generic lookup designs and diagnostics. Check both the original
behavior and the guarantees a repair preserves. The [review investigation](https://github.com/sequelcore/accord/issues/183)
and [stage 15 documentation work](https://github.com/sequelcore/accord/issues/184)
can proceed independently.

### Earlier decisions

Taken on 2026-12-04:

- **Stage 15 takes a guard for coding agents as its outside target:**
  [cc-safety-net](https://github.com/kenryu42/claude-code-safety-net) (MIT),
  a hook that reads a tool call as JSON before it runs and blocks
  destructive Git and file system commands. A guard is a rule whose
  guarantee matters, such as "a forced push is always blocked", and it runs
  before every command an agent issues, so it needs native code to start
  fast. It needs JSON read from standard input (stage 13a), text functions
  in place of regular expressions (stage 13) and a native executable
  (stage 14a). How much of its test suite can run against the port is
  checked in stage 15's issue, before its code.

Taken on 2026-12-02:

- **Stage 14a starts in parallel with stage 13**, not after it
  ([#139](https://github.com/sequelcore/accord/issues/139)). Its target,
  stage 12's `wc`, needs nothing from stage 13, and the public phase waits
  on stage 14. The backend leaves room for generic types and imports, which
  arrive in stage 13, and for calls to code outside Accord, whose value
  layout 14a's memory decision fixes.
- **`--files0-from` stays in stage 12, as a traversal whose step has
  effects.** uutils' `wc` prints each file's counts as soon as its name
  arrives on standard input, and a `fold` only feeds a pure machine whose
  state can't hold text. The runtime reads the items and drives the loop, as
  for `fold`, and calls an ordinary Accord function with effects for each
  one, passing a state, a record, along. A probe settled its syntax, as
  stages 9, 11 and 12's were: `fold … from r = first: step(…) until …`,
  [syntax decision 17](docs/design/syntax-decisions.md).

Taken on 2026-11-29, from the
[stage 12 brief](docs/design/stage-12-brief.md) ([#96](https://github.com/sequelcore/accord/issues/96)):

- **`wc`'s scope:** 35 of uutils' 40 `wc` test functions: `-c`, `-l`,
  `-w`, `-m` and `-L`, totals, `--files0-from`, and the `LC_ALL` and
  `POSIXLY_CORRECT` cases. Out: SIMD debug output, a file-descriptor limit,
  `/proc` and a feature-gated test, which test uutils' implementation, not
  `wc`'s behavior. `-L` needs a generated Unicode width table.
- **Effects are declared, never inferred.** A function is pure by default,
  or names what it touches from a closed list (`stdin`, `stdout`,
  `stderr`, `files_read`, `files_write`, `env`, `exit`), and calls only
  functions whose list is within its own. No effect handlers and no effect polymorphism.
- **Errors are values:** stage 11 variants matched with `match`, with no
  `try` operator. The exit code is a pure function of the run's outcome,
  proved like any other.
- **Bytes:** a `u8` integer type, encoded as a bounded `Int` as `i32` and
  `i64` are, and `Bytes`, an immutable sequence of `u8` packed at run time.
  No bitwise operations until a target needs them.
- **Code that isn't proved, in stage 12, is the runtime's.** Each runtime
  operation is declared in Accord source as one, with its types and effects
  and no `ensures`, so a verified caller assumes only its type, and the
  receipt lists it as trusted. A call from the runtime into Accord is a
  boundary.
- **The interpreter runs `wc` first**; the generated TypeScript then runs
  the same tests, compared against it.

Taken on 2026-11-28, at stage 11's
[health checkpoint](docs/design/measurements/2026-11-28-stage-11-health/README.md):

- **Stage 14 splits in two.** 14a is the native backend and the validation
  of its output; 14b is the published measurement against uutils' Rust
  `wc`. A public claim about speed needs comparable runs and a disclosed
  protocol, and preparing them shouldn't hold up the backend.
- **Stages 12 to 14 keep their target dates**, now that stage 11 closed six
  days before its own.

Taken on 2026-11-19:

- **Code that isn't proved is part of the language.** A general-purpose
  program has parts nobody will prove: glue, parsers, calls to the
  operating system. Such code is marked in its source, never counts as
  proved, and the receipt lists it with what it is trusted or tested for,
  as Verus does with `external_body`
  ([reference](https://verus-lang.github.io/verus/guide/reference-attributes.html)).
  An obligation left undecided in code that isn't marked still stops
  `accord build`. How the code is marked, what a verified caller may assume
  of it and how evidence binds to it are settled in stage 12
  ([#96](https://github.com/sequelcore/accord/issues/96)), whose `wc` needs
  them for its runtime and its calls to the system (row 11 of the
  [native code constraints](docs/design/native-code-constraints.md#decide-these-before-the-stage-that-needs-them)).
- **Stage 13's target stays** Accord's own E2 tooling. A program closer to a
  service was considered and not chosen: it would bring concurrency forward.
- **What general-purpose programs still need is named now**, each settled
  before the stage that needs it: how native code manages memory, before
  stage 14 (row 12); calls to code outside Accord, in stage 13 (row 13);
  programs that run until they are stopped, and concurrency, after stage 15.
  Whether stage 14 splits into a native backend and its validation and
  measurement is reviewed when stage 11 closes, with stages 12 to 14's
  dates.

Taken on 2026-11-12:

- **Stage 10's semantics, before its code** ([#82](https://github.com/sequelcore/accord/issues/82)).
  - **A machine** declares its state as fields of fixed-width integers,
    enums and `Bool`s, its initial states, its events and observers.
  - **An event** is a pure function of the state and its parameters,
    allowed by its `requires`. A choice a model leaves open is a parameter.
    Time is an ordinary field the caller advances, so machines need no
    effects.
  - **An invariant is proved** only when the solvers prove it inductive,
    with helper invariants the author writes. It is refuted only by a trace
    from an initial state that the interpreter replays, and a planted fault
    counts as detected only that way. Otherwise a failed obligation is
    `not_inductive`, with a state that satisfies the invariants and leaves
    them in one step. Exploring every reachable state, or exploring within a
    bound, is recorded on the unproved obligation and is never an outcome.
  - **`accord build`** writes a machine only when its invariants are
    proved. The boundary checks a state's types and its invariants,
    helper invariants included.
  - **opossum is ported faithfully.** Its breaker closes on any success
    while half-open. Its threshold is compared exactly, and fractional
    thresholds are rejected. The invariants proved are the ones #82 names.

  Evidence: [two probes](docs/design/measurements/2026-11-12-stage-10-machines/README.md)
  on opossum and on Tesota's ProviderRetry model. ProviderRetry is the
  Tesota model ported, because it is the one that exercises time. The
  [native code constraints](docs/design/native-code-constraints.md#decide-these-before-the-stage-that-needs-them)
  record each decision.

- **A variant may give its value outside Accord**: `Cancelled = "CANCELLED"`;
  otherwise its value is its name in `snake_case`. Tesota's
  `statementResult` returns values no `snake_case` name spells, and stage
  11's wire formats will need the same. Proofs don't read the values.

- **Every stage's target is planned in advance**, up to a general-purpose
  language. Each stage still builds only what its target needs, but the
  targets, from stage 10 to stage 15, are chosen now, so the path to whole
  programs and native code is explicit rather than decided one stage at a
  time. Each target is an outside project with its own tests and a license
  that allows porting, checked on 2026-11-12; how much of each test suite
  can run against the port is checked in that stage's issue, before its
  code. The public phase moves after stage 14, when Accord writes complete
  programs, compiles them natively and has a measurement against Rust to
  show.

- **Stage 9's list syntax.** `all x in items: …`, `any` and `count` in the
  same form, and `all k in indices(items): …` for an index, as in parallel
  lists; `length(items)` and `items[k]`, with an obligation that each index
  is in range. They are allowed in code and in specifications. A
  counterexample that rests on a callee's contract inside a quantifier is
  undecided, with its reason, until a target needs its replay. Evidence: a
  [probe](docs/design/probes/2026-11-12-list-syntax/README.md), which didn't
  separate this form from Dafny's, and a second run of the
  [list-encoding measurement](docs/design/measurements/2026-11-12-list-encoding/README.md),
  which proves and refutes a call inside `all`.

- **Stage 9's semantics, before its code** ([#69](https://github.com/sequelcore/accord/issues/69)).
  A call is proved through the callee's contract, and a caller's proofs bind
  to that contract's hash. Lists are traversed by `all`, `any` and `count`,
  not by loops, so no `decreases` is needed; `count`'s properties are
  trusted axioms. Lists are immutable values. The encoding and solver
  options follow a [measurement](docs/design/measurements/2026-11-12-list-encoding/README.md).
  The [native code constraints](docs/design/native-code-constraints.md#decide-these-before-the-stage-that-needs-them)
  record each decision. The rule from outside Tesota is Cedar's evaluation
  of a policy set: denied when a `forbid` applies, allowed when a `permit`
  does.

- **Stage 7's readability check moves to the public phase.** A reader who
  wrote or maintains Accord can't show that its review is readable without
  the code, and no outside reader is available yet. Stage 7 closes with its
  view built and its done-criterion unmet; the check runs first in the public
  phase, before E2, on the packets as they stand then.

Taken on 2026-11-11:

- **Stages ordered by dependency.** `verdict-rule` needs calls between
  functions, quantifiers over lists, length, indexing and loops, and no state
  machines. Those constructs settle how calls are proved, value semantics
  and termination, which are costly to reverse, so they come before state
  machines. Work that needs people outside the project moves to a public
  phase after the stages below.

Taken on 2026-11-08:

- **Division truncates toward zero**, in code and in specifications alike:
  `-7 / 2 == -3` and `-7 % 2 == -1`, as in Rust, Java and C. A zero divisor
  and the one quotient that overflows (`MIN / -1`) are obligations. `/` and
  `%` are compiled when a target needs them.
- **General purpose, grown from the inside out.** Accord aims to be a
  general-purpose language. It starts with verified rules that run inside
  other programs and grows towards whole programs. Effects, a standard
  library and a native backend become stages of their own once a target
  needs them.

Taken on 2026-11-07:

- **Solvers through SMT-LIB 2.** The compiler writes each obligation as an
  SMT-LIB file and runs the solver as a separate program. Z3 and cvc5 must
  agree before an obligation counts as proved, and every obligation file can
  be rerun by hand. Bundling the solvers into releases comes later.
- **Integers:** fixed width (`i32`, `i64`) in code that runs, with proved
  absence of overflow; mathematical integers only inside specifications.
- **Syntax designed before the first proof**, not borrowed as a placeholder.
  It must read well to someone who has never seen Accord.
- **Rust** for the compiler. **MIT OR Apache-2.0.**

## Stage 14 work sequence

The [native backend](docs/native.md) currently covers the stage 12
`wc` target. Each step starts with expected
results and planted faults in the conformance suite. Keep unsupported
programs explicit and record which operations the runtime is trusted to
perform. A passing comparison tests the compiler on those inputs.
It cannot establish that the compiler is correct on every input.

### 14c. Native coverage

**14c.0 is complete.** All supported functions now use the same native
compiler path. It checks memory ownership before emitting code for each
function. The [six migration steps](docs/design/native-ownership-ir.md#steps-and-their-checks)
include the regression tests and the comparison with the 14b scan.

**14c is complete (14c.0–14c.6).** Native code builds both
[e2-scorer](conformance/programs/e2-scorer) and
[e2-materials](conformance/programs/e2-materials) from the same sources
used by the interpreter and TypeScript. [scripts/check-e2.mjs](scripts/check-e2.mjs)
cross-checks both programs and compares scoring controls, rejected inputs,
allocation, cards, packets and hashes across the interpreter, Node and
native executables. The persistent tree map layout remains provisional
until [14d.3](#14d-compiler-and-runtime-performance).

Compile the [scorer](conformance/programs/e2-scorer) and
[materials generator](conformance/programs/e2-materials) from the same
sources used by the interpreter and TypeScript. Use their CSV, JSON and
random number packages throughout. Keep the [`wc` cases](conformance/wc)
passing as each capability lands.

| Step | Capability | Check before moving on |
| --- | --- | --- |
| 14c.1 | Maps, sets and the generic operations the packages use | Compare lookups, missing keys, updates, equality and key order across all three executors. Keep an older map visible after an update and check cleanup of nested values. |
| 14c.2 | Collection transformations | Filter rows, group them by reviewer and sort ties in input order. Compare empty inputs and sums, retaining the [limits on proving integer sums](docs/expressions.md#building-values). |
| 14c.3 | Exact rational numbers | Check parsing, arithmetic beyond machine width, normalized keys, division by zero and rounding ties. Reproduce the scorer's seeded results. |
| 14c.4 | Files and directories | Generate a packet in a temporary directory. Check its bytes and directory order, then exercise failed writes, missing paths and cleanup. |
| 14c.5 | Processes, UTF-8 and SHA-256 | Run the checker from the generator, compare the hashes and distinguish nonzero exits, timeouts, invalid output and capture limits. |
| 14c.6 | Both applications in CI | Extend the [E2 check](scripts/check-e2.mjs) to native executables. Compare the scoring controls, rejected inputs, allocation, cards, packets and hashes. Run without Node or the interpreter executing the applications. The generator still invokes the checker. |

### 14d. Compiler and runtime performance

**14d is complete (14d.1–14d.5).** The [Stage 14d measurement record](docs/design/measurements/2026-12-23-stage-14d1-baseline/README.md)
pins `wc`, `e2-scorer` and `e2-materials` across checking, compilation, startup
and execution; lands inline integer `Rat` fast paths (14d.2), zero-copy file
chunk reads and `rc == 1` in-place WBBT map updates (14d.3); records the
14d.4 audit retaining all runtime safety checks until formal translation
validation exists; and confirms non-overlapping paired A/B gains on `wc`
(+7.2%–7.5%) and `e2-scorer` (+12.8%–13.4%) with zero regressions on
`e2-materials` (14d.5).

Keep the application sources fixed during each comparison. Use the
[14b protocol](docs/design/measurements/2026-12-17-stage-14b-wc/README.md)
for the matched scan. A faster check and a faster executable are separate
results.

| Step | Question | Check before moving on |
| --- | --- | --- |
| 14d.1 | Where does time go? | Pin inputs and revisions for `wc`, scoring and generation. Separate checking, compilation, startup and execution. Record repeated timings, memory use and output checks before choosing a change. |
| 14d.2 | Can the compiler avoid repeated work? | Profile the generated loops and calls. For each change compare the instructions and run differential tests, including invalid indices, overflow and temporary lifetimes. |
| 14d.3 | Can the runtime allocate or copy less? | Measure allocations, copied bytes and peak memory for streams, collections and exact arithmetic. Exercise shared values, errors and cancellation of reads under memory checks. |
| 14d.4 | Can a proved fact safely simplify code? | Audit a specific operation against [all six conditions](docs/design/native-code-constraints.md#use-a-proved-fact-only-under-six-conditions). Exercise stale evidence, unverified callers and changed guards. Keep the checked operation wherever a condition fails. A documented decision to retain all checks is a valid outcome. |
| 14d.5 | Which changes generalize? | Repeat the baseline on all three workloads. Report spread, regressions, checks retained and platform limits. Keep a change only with reproducible benefit and matching results. |

### 14e. Applications that interact with other systems

**14e is complete (14e.1–14e.6).** The
[file-counting service](conformance/programs/file-counter-service) answers
requests, stores its results in SQLite and has a [browser client](docs/client.md).
[Tests of the whole application](crates/accord/tests/integrated.rs) run it in the
interpreter, Node and native code through lost connections, a failed
transaction, a shutdown with work pending and a restart, and
[others](client/e2e.test.mjs) add a real browser.
[What a whole application proves](docs/application.md) lists what is proved,
tested and trusted.

The example is a file-counting service with a graphical client.
It accepts bytes, computes the same counts as the [uutils port](conformance/programs/wc),
stores completed jobs and displays their history. Replay existing files
through each new boundary so that a result can be checked independently
of the transport, database or screen.

Keep a terminating handler separate from the runtime that waits for
events. Decide the interface, permission, failure and ownership rules for
each new operation before adding it. Compare a host providing the operation
with direct native support. Record which side owns each guarantee.
The steps below set the tests. They chose no public API, wire format, database
engine or graphical toolkit in advance.

| Step | Capability | Check before moving on |
| --- | --- | --- |
| 14e.1 | Binary input and output, errors and resource lifetimes | Round-trip chunk boundaries, zero bytes and invalid UTF-8 without treating data as text. Bound input size and release handles after refusal or interruption. |
| 14e.2 | Networking | Send one request over loopback to a terminating handler. Compare counts with local `wc` and exercise malformed requests, timeouts, disconnection and size limits. Keep external access out of this test. |
| 14e.3 | Database access | Store a completed count with a parameterized query. Read it after restart, reject a duplicate and verify rollback after an interrupted write. |
| 14e.4 | Concurrent work and service lifetime | Compare a bounded set of simultaneous jobs with serial results. Test cancellation, queue limits, shutdown and restart. Settle who may share values before crossing threads with [native reference counts](docs/design/native-code-constraints.md#decide-these-before-the-stage-that-needs-them). |
| 14e.5 | Graphical interaction | Submit a file, cancel a job and inspect saved results using keyboard and pointer. Test loading, empty, failed and successful states, focus and accessible names against the same state transitions. |
| 14e.6 | Integrated application | Replay a local end-to-end test from submission to persisted history. Inject a lost connection, a failed transaction and a shutdown with work pending. Check for duplicate results and leaked resources, and document the trusted host components. |

## Stages

| Stage | Delivers | Done when | Status |
| --- | --- | --- | --- |
| 0. Foundation | Workspace, pinned toolchain, CI on three platforms, `accord --version` | CI passes on Windows, Linux and macOS | Done |
| 1. Language design | The surface syntax and the core concepts (obligation, evidence, intent, open case, staleness), each with one meaning, written as a reference with examples | Comprehension check passes (below) | Done: the models arm of the comprehension check passed (version 2) |
| 2. First proof | Pure, total functions over `Bool`, fixed-width integers and enums; `requires` and `ensures`; obligation generation to SMT-LIB; counterexamples in source terms; an interpreter for `example`s; the result type and the conformance harness | Tesota's `proof-outcome-rule` ported and proved; every planted fault refuted, with a counterexample or, for a row no input reaches, a proof that none does; a solver timeout reported as undecided | Done ([#10](https://github.com/sequelcore/accord/issues/10)): `conformance/cases/proof-outcome.accord` and its seven planted faults |
| 3. Evidence bound to content | A hash per normalized definition, an evidence ledger by hash, the receipt as the compiler's output (`--json` and text), incremental checking | Changing a body makes exactly its own and its dependents' evidence stale; a rename changes none | Done ([#11](https://github.com/sequelcore/accord/issues/11)): `crates/accord/tests/ledger.rs` |
| 4. Contract strength | Mutation of function bodies; proved weakening between two revisions of a specification (`accord diff`) | Planted weakenings detected, strengthenings not flagged; `weakening-rule` and `mutation-rule` ported | Done ([#26](https://github.com/sequelcore/accord/issues/26)): `conformance/cases/weakening.accord`, `mutation.accord` and their faults; `crates/accord/tests/diff.rs` |
| 5. Open cases | For each specification, a search for one input with two permitted outputs; `open` declarations; no verified result while an undecided `open` applies | Experiment E1 registered and run | Done ([#27](https://github.com/sequelcore/accord/issues/27)): E1 run; [result](docs/design/e1-open-cases/README.md#result-of-the-run-2026-11-09) |
| 6. Data | `Text`, `List<T>` with `in` (no quantifiers), and a folder as one program: what `gate-rule` needs | `gate-rule` ported and proved | Done ([#33](https://github.com/sequelcore/accord/issues/33)): `conformance/programs/tesota/`, with text, lists and a folder as one program; records, sum types and `match` moved to the stage that needs them |
| 7. Intents and the review view | `intent` declarations; the human view (intent, specification, examples, counterexamples, open cases, surviving mutants, what wasn't proved); the agent view as structured diagnostics | The review of `gate-rule` and an outside-domain rule is readable without their code | Built, check moved to the public phase ([#46](https://github.com/sequelcore/accord/issues/46)): the [gate and Cedar packets](docs/design/stage-7-review/README.md) await a reader from outside the project |
| 8. TypeScript output | Accord compiled to a TypeScript module | Tesota's own tests pass with the generated rule in place of the original | Done ([#47](https://github.com/sequelcore/accord/issues/47)): `accord build` ([reference](docs/typescript.md)), checked against the interpreter; Tesota's typecheck and tests pass with the generated rules (`scripts/check-tesota.sh`), and axios-retry's lint and specs with its generated request predicates (`scripts/check-axios-retry.sh`) |
| 9. Whole rules | Calls between functions, proved through the callee's contract; `all`, `any` and `count` over lists; length and indexing: what `verdict-rule`, the largest rule, and Cedar's policy-set evaluation need | `verdict-rule` and Cedar's policy-set evaluation ported and proved | Done ([#69](https://github.com/sequelcore/accord/issues/69)): `verdict-rule` in `conformance/programs/tesota/`, where Tesota's typecheck and tests pass with it generated (`scripts/check-tesota.sh`), and Cedar's policy-set evaluation in `conformance/programs/cedar/`, each with planted faults refuted; calls (`conformance/cases/call*.accord`) and lists (`list-*.accord`); [proof cost and undecided rate](docs/design/measurements/2026-11-12-stage-9-proof-cost/README.md) |
| 10. State machines | `machine` declarations, invariants, explicit-state model checking, planted faults | A Tesota design model ported, its faults detected; the circuit breaker of [opossum](https://github.com/nodeshift/opossum) (Apache-2.0), closed, open and half-open, proved, and opossum's tests pass with the generated module | Done ([#82](https://github.com/sequelcore/accord/issues/82)): machines checked by the solvers and an explorer, and written as TypeScript ([syntax](docs/machines.md), [TypeScript](docs/typescript.md)); Tesota's ProviderRetry model in `conformance/cases/provider-retry.accord`, its two faults refuted and its 148 states matching tla-ts ([measurement](docs/design/measurements/2026-11-12-stage-10-machines/README.md)); opossum's breaker in `conformance/programs/opossum/`, proved, with opossum's lint and tests passing with the generated module (`scripts/check-opossum.sh`) |
| 11. Structured data | Records, sum types and `match`, recursion with `decreases`, `Text` operations beyond equality | Version comparison from [node-semver](https://github.com/npm/node-semver) (ISC) proved, and node-semver's tests for it pass with the generated module | Done ([#83](https://github.com/sequelcore/accord/issues/83)): node-semver's comparison in `conformance/programs/semver/`, proved through spec functions, its three planted faults refuted; node-semver's comparison tests pass with the generated module in place (`scripts/check-semver.sh`); [proof cost, undecided rate and solver stability](docs/design/measurements/2026-11-28-stage-11-health/README.md) |
| 12. Complete programs | Effects (files, standard input and output, exit codes) declared in types, errors as values, a `main` | `wc` from [uutils/coreutils](https://github.com/uutils/coreutils) (MIT) written only in Accord, its effects in its types and its proofs still fail-closed; uutils' tests for `wc` pass against it | Done ([#96](https://github.com/sequelcore/accord/issues/96)): `wc` in `conformance/programs/wc/`, 393 obligations proved, each of its four planted faults caught (one refuted, three by a failing example); 65 of uutils' 68 `wc` tests pass through both the interpreter and the generated TypeScript (`scripts/check-wc.sh`), and the other 3 are listed with their reasons in `conformance/programs/wc/uutils-failures`; [proof cost, undecided rate and solver stability](docs/design/measurements/2026-12-03-stage-12-health/README.md) |
| 13. Standard library and modules | Maps and sets, generic types, imports between packages, as stages 11 and 12's programs need them, and calls to code outside Accord | Accord's own [E2 scorer](conformance/programs/e2-scorer) and [materials generator](conformance/programs/e2-materials) rewritten in Accord, with passing self-tests and CI checks | [13.9](#stage-13-work-sequence) checks both programs in the interpreter and generated TypeScript against [synthetic observations](docs/design/e2-human-review/golden/README.md) and frozen materials. |
| 14a. Native code | A native backend (LLVM), and validation of its output before it relies on a proof | Stage 12's `wc` compiled natively; uutils' tests pass against it | Done ([#139](https://github.com/sequelcore/accord/issues/139)). CI builds [native](docs/native.md) `wc` and runs the same 76 cases through the executable, the interpreter and Node on Linux, Windows and macOS. All three pass the same 65 of 68 upstream tests on Linux ([exceptions](conformance/programs/wc/uutils-failures)). The [native comparison](docs/design/measurements/2026-12-10-stage-14a-health/README.md) covers all 127 targets in the inventory without a usable entry point. Equivalence is tested, not proved. |
| 14b. Measurement | A published measurement against uutils' Rust `wc` | The measurement is published, with the same algorithm on both sides and each side's safety checks stated | [Stage 14b measurement](docs/design/measurements/2026-12-25-stage-14b-wc/README.md) at `26777f6` on Windows 11 and Ubuntu (WSL 2) (`external-evaluation-ready`), superseding the [17 December local draft](docs/design/measurements/2026-12-17-stage-14b-wc/README.md) and [indexing follow-up](docs/design/measurements/2026-12-17-stage-14b-wc/indexing.md). |
| 14c. Native coverage | Stage 13's two E2 applications as native executables | [14c.0–6](#14c-native-coverage) pass with matching results across the interpreter, TypeScript and native code | Done (map layout provisional until 14d.3). |
| 14d. Performance | Measured compiler and runtime improvements across `wc` and both E2 applications | [14d.1–5](#14d-compiler-and-runtime-performance) compare results, safety checks and costs against reproducible baselines | Done ([measurement record](docs/design/measurements/2026-12-23-stage-14d1-baseline/README.md)) |
| 14e. Connected applications | Networking, database access, concurrency and a graphical interface | [14e.1–6](#14e-applications-that-interact-with-other-systems) exercise a complete application through failures, shutdown and restart | Done ([what it proves, tests and trusts](docs/application.md)) |
| 15. Tools | A language server, a formatter, packages; what the guard of [cc-safety-net](https://github.com/kenryu42/claude-code-safety-net) (MIT) needs | Stages 11 to 14's programs maintained with them, without knowledge of the compiler; cc-safety-net's command guard ported, proved and built natively, and its tests for the guard pass against it | Done ([#158](https://github.com/sequelcore/accord/issues/158)): [`accord fmt`](docs/fmt.md), [`accord lsp`](docs/lsp.md), [local packages](docs/packages.md) with shared `widths` and `accord init`, and the proved native [command guard](docs/safety-net.md) (`conformance/programs/safety-net/`, `scripts/check-safety-net.sh`). |
| 16. No known false approval | Fixes for the false approvals known in the checker, `diff` and generated code; random programs compared across the interpreter, TypeScript and native code ([#292](https://github.com/sequelcore/accord/issues/292)) | Cedar's policy-set evaluation and axios-retry's predicates still pass; each known defect ([#172](https://github.com/sequelcore/accord/issues/172), [#259](https://github.com/sequelcore/accord/issues/259), [#269](https://github.com/sequelcore/accord/issues/269), [#280](https://github.com/sequelcore/accord/issues/280), [#281](https://github.com/sequelcore/accord/issues/281), [#288](https://github.com/sequelcore/accord/issues/288), [#289](https://github.com/sequelcore/accord/issues/289)) has a regression case with related variants; the program generator finds at least five of six planted faults, one of them in a decision the backends share | In progress: exact structural identity ([#312](https://github.com/sequelcore/accord/pull/312)) and the seeded 3-backend generator ([#319](https://github.com/sequelcore/accord/pull/319), closing #292 with 6/6 planted faults and 3 TS codegen fixes) landed |
| 17. Reviewing a whole change | `accord diff` over folders, machines, effects, examples and names read outside Accord ([#268](https://github.com/sequelcore/accord/issues/268), [#183](https://github.com/sequelcore/accord/issues/183)); shorter failures ([#271](https://github.com/sequelcore/accord/issues/271)) | Every planted weakening of Cedar, axios-retry and the cc-safety-net port is reported or refused, and at most one of ten harmless edits is called weaker | [Acceptance cases](crates/accord/tests/review_changes.rs) detect five losses, flag a changed external value, refuse an invalid edit and keep all ten harmless edits |
| 18. No repeated work | A new measurement of where checks spend time ([#220](https://github.com/sequelcore/accord/issues/220), [#286](https://github.com/sequelcore/accord/issues/286)), then reuse in `check` and native `build` ([#206](https://github.com/sequelcore/accord/issues/206), [#207](https://github.com/sequelcore/accord/issues/207), [#290](https://github.com/sequelcore/accord/issues/290)); verified CI caching ([design](docs/design/verified-ci-architecture.md)) | `wc` and both E2 programs, unchanged and after one helper edit, give the same results as a clean run, with times published; planted stale evidence is never reused | In progress: idle-stack replay fix ([#313](https://github.com/sequelcore/accord/pull/313)), CI hygiene ([#317](https://github.com/sequelcore/accord/pull/317)) and authenticated pure `example` caching ([#318](https://github.com/sequelcore/accord/pull/318)) landed. [Stage 18 measurements](docs/design/measurements/2026-12-31-stage-18/README.md) identify mutation checks and native compilation as the next costs to investigate |
| 19. Checked native output | A maintained validator from Accord to LLVM ([#177](https://github.com/sequelcore/accord/issues/177)); a trial of an outside validator on LLVM's optimizer ([#291](https://github.com/sequelcore/accord/issues/291)); a trial of proof certificates ([#231](https://github.com/sequelcore/accord/issues/231)); tiered `machine` verification (finite explorer + SMT k-induction/PDR for single-actor/bounded workflows) | Integer functions of the command guard are covered, with the uncovered ones listed; faults planted in the output and in the validator's reader are all caught | In progress: independent `source -> flow` validation ([#314](https://github.com/sequelcore/accord/pull/314), 2,534 conformance definitions swept with 0 rejected) landed |
| 20. Language surface | Stage 7's readability check, then the experiments below; a syntax comparison on tasks from node-semver and axios-retry; [capability and provider boundary](docs/design/capability-and-provider-boundary.md) (pending direct C-ABI adapter retry) | A breaking change needs at least 25% fewer total tokens or 15 points more honest success, with no loss of honest success or comprehension; the comparison is registered first | Planned |
| 21. Native speed | Cheaper development builds; byte input, slices and output ([#208](https://github.com/sequelcore/accord/issues/208), [#209](https://github.com/sequelcore/accord/issues/209), [#210](https://github.com/sequelcore/accord/issues/210)); vectorized search and counting; proof-consuming native optimizations | `wc` and a literal search tool ([#191](https://github.com/sequelcore/accord/issues/191)) measured against matched Rust programs, with each side's safety checks stated | In progress: proof-consuming native optimizer ([#315](https://github.com/sequelcore/accord/pull/315), 11.29× on 64 MiB `wc`) and opt-in Windows RAM runner ([#316](https://github.com/sequelcore/accord/pull/316)) landed |
| 22. Use outside this repository | One rule inside an existing TypeScript application ([#212](https://github.com/sequelcore/accord/issues/212)), then a C-ABI native library (`accord build --target c`) with fail-closed boundary guards and Python/Rust/Go host bindings ([#216](https://github.com/sequelcore/accord/issues/216)); a design for guarantees that cross storage | An engineer who doesn't know Accord diagnoses a failure in the generated module, and a second change goes through the same review | In progress: C-ABI outward-core prototype ([#322](https://github.com/sequelcore/accord/pull/322)) passed all 5 kill criteria across Windows, Linux and macOS |

**Public phase**, no earlier than stage 17: what needs people outside the
project. Stage 7's readability check runs first, then E2. A first public
alpha is then published, E4 runs on it, and the project opens a place for
public discussion. Each publication is the maintainer's decision. Agent
experiments (E3's full run, E1 on larger contracts) run when capacity
allows, each recording the compiler revision it used.

Later, when a stage needs it: escape routes to Lean and Dafny for what SMT
can't decide.

## Experiments

Each is registered, with its measure and success rule, before any run.

| Experiment | Question | Runs at |
| --- | --- | --- |
| [Comprehension check](docs/design/comprehension-check/README.md) | Do people and models who have never seen Accord explain its snippets correctly without a reference? | Stage 1 |
| [E1. Mechanical open cases](docs/design/e1-open-cases/README.md) | Does the solver find the ambiguities that asking an agent finds, or more? | Stage 5 |
| [E2. Human review](docs/design/e2-human-review/README.md) | Do reviewers find more intent errors per minute with the review view than with code or specifications alone? | Public phase, before the alpha; draft, not registered or run |
| [E3. Agents writing Accord](docs/design/e3-agents-writing/README.md) | Is verified success with Accord comparable to TypeScript with LemmaScript on the same rules? | Registered; runs when capacity allows, on the subset it was registered for |
| [E4. Fixing a failed proof](docs/design/fix-experiment/README.md) | Can a developer who has never seen Accord turn a failed check into a verified fix that keeps the intent? | First public alpha; again on a later public version with the review view (stage 7) |

## Trust

Each release states what it trusts: the parser, the obligation generator, the
solvers, the interpreter, and any code marked as not proved. Nothing about the compiler itself is proved
until translation validation exists.
