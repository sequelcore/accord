# Guarded collection equality: matched cost, 2026-12-13

**Status:** one small matched comparison on one machine, of a disposable
prototype. It is evidence for the stage 13.2b decision, not an adoption
check.

## Question

Stage 13.2b proposes deciding `==` and `!=` on `Map` and `Set` by content in
verification: a guarded `same` predicate per collection sort, with two axioms,
while the interpreter, TypeScript and native code keep their equality. On the
same revision and inputs, what does that change in outcomes, solver work,
mutation and openness cost and ledger reuse, and can a ledger entry written
under one equality rule be reused under the other?

## Builds and inputs

- **base**: `accord` built from `0471034` (origin/main). **proto**: the same
  revision with the 33-line prototype patch (`guarded-equality.patch`, sha256
  `ed1ba2be…0a83`, which still applies cleanly to `0471034`). Both builds
  and the patch come from the prototype study; this study did not rebuild
  them. The program hashes the ledger binds are in each results file's
  provenance line (`base_sha256 2f5801aa…`, `proto_sha256 42842c69…`).
- Solvers: Z3 5.4.1 and cvc5 1.4.2 from `scripts/install-solvers.sh`, with
  Accord's own flags and limits (Z3 `-t:30000 rlimit=15000000`, cvc5
  `--tlimit-per=30000 --rlimit-per=1000000`), unchanged.
- [`cases/`](cases): five matched programs, identical bytes for both builds.

| Case | Kind | What it says |
| --- | --- | --- |
| `order` | positive, map | inserts in opposite order give equal maps |
| `set_order` | positive, set | the same for sets |
| `different_value` | positive, `!=` | overwriting a value gives an unequal map |
| `value_fault` | planted fault | claims the overwritten map equals the original |
| `no_equality_fault` | no equality (conformance `map-insert-fault`) | an unbounded `insert`; uses no `==` |

## What runs

- [`measure.py`](measure.py) runs `accord check --cross-check --json` in a
  fresh folder per case and build (fresh ledger), again in the same folder
  (warm), and then the other build in that warm folder (cross-build). A
  logging wrapper copies every query, its arguments, reply and times.
- [`summarize.py`](summarize.py) gives per run: standing, each obligation's
  outcome and reuse, mutants, openness, wall time, ledger entries, the peak
  number of solver processes, and the queries split into obligation queries
  (the query hashes to an obligation's receipt key) and the rest (mutants,
  openness, other checks).
- [`replay.py`](replay.py) sends captured queries again to the solver they
  were captured from, with the same arguments, **at most two solver processes
  at a time**, and kills a query 5 s past the 30 s limit as Accord does.
  [`tabulate_replay.py`](tabulate_replay.py) totals it per run and solver and
  compares every reply with the one captured during the check.

### Concurrency limit, and what it changed

The study was limited to two solver workers. `start /affinity` does not cap
Accord: Rust's `available_parallelism` on Windows counts the machine's 12
logical processors, not the affinity mask, and mutation runs mutants on
`half_the_threads()` workers, each with both solvers. The first run reached
**12 solver processes per lane** during proto's mutation, with two lanes at
once, for about six minutes. It was stopped. Accord has no setting for its
worker count, so a capped `accord check` of a definition that reaches
mutation needs a compiler change, which this study excluded.

What was then measured:

1. `order`, both builds, fresh, warm and cross-build, from the uncapped
   first run ([`results/checks-order.txt`](results/checks-order.txt)). Its
   outcomes and ledger counts are kept; its proto **wall times are inflated or
   deflated by concurrency and are not used as cost**. Base runs there and
   below peaked at 2 processes: base never proves the collection claims, so it
   never reaches mutation.
2. Base `check` of `different_value`, `value_fault` and `no_equality_fault`,
   fresh and warm, one lane, peak 2
   ([`results/checks-base.txt`](results/checks-base.txt)).
3. Solver cost under the cap, by replay: base and proto captures of `order`
   from run 1 ([`results/replay-order.txt`](results/replay-order.txt)),
   proto captures of the other four cases from the prototype study's run of
   the same binary and identical inputs
   ([`results/replay-proto-prior.txt`](results/replay-proto-prior.txt)),
   and base captures of the same four from step 2
   ([`results/replay-base.txt`](results/replay-base.txt)).

Every replayed reply equals the reply captured during the check. The machine
also ran other agents' solver jobs during all runs; load was not controlled.

## Results

### Outcomes

| Case | base | proto |
| --- | --- | --- |
| `order` | claim undecided, standing incomplete | claim proved (both solvers unsat), verified |
| `set_order` | claim undecided, incomplete | proved, verified |
| `different_value` | claim undecided, incomplete | proved, verified |
| `value_fault` | refuted by the interpreter only; solvers unknown | refuted by the interpreter only; solvers unknown |
| `no_equality_fault` | postcondition proved, overflow undecided | the same |

Proto's results agree with the prototype study's. No planted fault was
proved, and no solver refuted one under either build.

### Solver work under the two-process cap (replay)

Solver seconds summed over all of a run's queries; `q` is queries.

| Case | base Z3 | base cvc5 | proto Z3 | proto cvc5 |
| --- | --- | --- | --- | --- |
| `order` | 6 q, 19.2 s | 6 q, 30.4 s | 27 q, 221.2 s | 27 q, 260.3 s |
| `set_order` | 6 q, 18.0 s | 6 q, 17.5 s | 24 q, 173.4 s | 24 q, 237.2 s |
| `different_value` | 4 q, 22.4 s | 4 q, 14.4 s | 25 q, 70.9 s | 25 q, 73.8 s |
| `value_fault` | 4 q, 26.8 s | 4 q, 30.9 s | 5 q, 62.9 s | 5 q, 62.0 s |
| `no_equality_fault` | 3 q, 38.5 s | 3 q, 39.3 s | 3 q, 33.0 s | 3 q, 38.7 s |

- The claim itself gets cheaper: in `order`, base spends one query per
  solver running to the limit (unknown) on the claim; proto proves all five
  obligations in about 1.2 s per solver.
- Proto costs more in total because a verified definition goes on to
  mutation. In `order` that is 22 further queries per solver, 9 of them
  undecided mutants that each run to the limit: 312 s of Z3 time and 311 s
  of cvc5 time in the uncapped check, 221 s and 260 s replayed one or two at a
  time. `set_order` has 10 such unknowns, `different_value` 2.
- All 9 of `order`'s mutants were undecided in every proto run, none
  caught (`ACC0008`), so for this case the extra time buys no mutation
  evidence.
- Base's unknown claims often end on the resource limit before 30 s. The
  planted fault costs proto one query more per solver than base, for the
  same verdict.
- Openness was determined in every equality run with a receipt here (all
  base runs and proto `order`); the openness query is among the "other"
  queries, one per solver, under 2 s.
- `no_equality_fault` uses no equality, yet proto adds the `same` axioms to
  every query of a program with a collection sort. Its replies are the same
  in both builds; its time differences are within the noise of
  limit-bound unknowns and are not a measured overhead.

### Ledger reuse

| Run | `order` base lane | `order` proto lane |
| --- | --- | --- |
| fresh | 0 of 5 reused; 5 entries | 0 of 5; 18 entries |
| warm, same build | 4 of 5 (the undecided claim is decided again); 23.5 s | 5 of 5; mutation still reran 9 undecided mutants per solver, 68 s |
| other build in the warm folder | proto: **0 of 5 reused**, 5 → 23 entries | not reached before the stop |

- The ledger keys every entry to the running program's sha256 as well as the
  query (`crates/accord/src/ledger.rs`), so a build with the other equality
  rule cannot read the first build's entries. The cross-build run confirms it:
  proto ignored base's five entries and decided everything again. An entry
  can't carry across a rule change in this direction; the reverse direction
  rests on the same key but was not run.
- Warm runs save little where it matters: undecided obligations and
  undecided mutants aren't stored, so proto's warm `order` still spends
  about 300 s of solver time per solver on the same 9 mutants.
- Base `value_fault` warm reused all four outcomes, its interpreter
  refutation included, in 6.5 s.

## Prototype versus production

- The prototype adds the `same` declaration and axioms to every query of a
  program with a collection sort, not only to queries that compare
  collections. A production change should emit them only where used, or show
  that the extra axioms change no outcome across the conformance corpus.
- The equality case inside records, lists and enums is untouched: a record
  holding a map still compares with SMT `=`.
- Nested `Map<K, Set<V>>` was not in this subset.
- These builds were not rebuilt here; their identity rests on the prototype
  study's record and the hashes above.

## Not measured

- Resource units (Z3 `:rlimit-count`, cvc5 `resourceUnitsUsed`): they need
  statistics flags beyond Accord's own, so all cost here is time.
- Capped `accord check` wall time for proto: blocked by Accord's mutation
  pool size, see above.
- The base-in-proto-ledger cross-build run, and cross-build for the other
  cases.
- Repeat runs and variance; every number is one run.

## Rerun

With a final build, from this folder, on a machine with at least 12 logical
processors, accepting Accord's own mutation parallelism (about 12 solver
processes per check while mutating):

```
py -3 -I measure.py --base BASE.exe --proto FINAL.exe --solvers SOLVERS --out OUT --lanes proto
py -3 -I summarize.py OUT
```

One lane runs fresh, warm and cross-build for all five cases, roughly 10 to
15 minutes on this machine. Then replay any run's captures under the cap, for
example:

```
py -3 -I replay.py OUT --solvers SOLVERS lane-proto-first/order/1-fresh-proto lane-proto-first/order/3-cross-base
py -3 -I tabulate_replay.py OUT
```

Under a strict two-process cap only `--lanes base --no-cross` stays within
it, and only while base proves none of the collection claims. The final
build's captures can't be produced under the cap without a worker setting in
Accord.
