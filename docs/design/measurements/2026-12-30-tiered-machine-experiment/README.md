# Can two tiers settle a single-actor or bounded machine in milliseconds, without helper invariants?

**Status:** measured. [No-Go as registered](#result-2026-12-30), on Tier 2's
time alone. Registered 2026-12-30, before any run, against `main` at
`8e8d13d`. Exploratory. The rules below don't change after the first run; a
forced change is added as a dated line that says what had been seen.

- **Decision:** propose that `accord check` runs a fast search before the
  solvers and k-induction after 1-induction, or keep today's pipeline.
- **Go** needs all three gates met. Any false `Proved` is a No-Go whatever
  the other numbers say. Any other missed gate is a No-Go for the part it
  measures.
- **Scope of a Go:** single-actor and bounded machines of the kind in the
  suite. It can't show that TLA+ or Quint is replaced in general.

## What exists already

`accord check` already runs 1-induction with both solvers, then a
breadth-first search that looks for a run behind each failed step
([Machines](../../../machines.md)). It refutes with a replayed trace, and
says `not inductive` when a helper invariant is missing. The prototype adds:

- **Tier 1, first:** a breadth-first search that stops at the first broken
  invariant or failing step, before any solver starts. A parameter with at most
  64 known values is enumerated. Any other integer is sampled: 0, 1, 2, −1,
  its type's bounds, and each literal in the machine with its neighbours. It
  stops at 20,000 attempted calls. A trace counts once the interpreter
  replays it. Tier 1 never proves.
- **Tier 2:** for k = 1 to 6, a bounded check that no run of k − 1 events
  breaks an invariant or has a failing step, and an inductive step over k
  good states. Both solvers must answer `unsat` to both. States on a step's
  path are pairwise distinct. A model of the bounded check refutes only once
  replayed. A machine is `Proved` only if some init is allowed.

"Good" covers more than invariants: a reachable event whose arithmetic
leaves its type, or whose decision table has no row, breaks the machine. The
prototype refuses what it doesn't model: calls, and parameters
other than integers, `Bool`s and enums without fields.

## Suite

[`suite/`](suite) holds the machines. [`plant.py`](suite/plant.py) derives each
fault from a valid machine by an exact edit. The author of the prototype
wrote the suite, so it is a sample of workflows, not a neutral one.

| Valid machine | Stands for | Expected k |
| --- | --- | --- |
| `escrow` | Billing conservation, amounts up to 1,000,000 | 1 |
| `token-bucket` | Rate limiter | 1 |
| `session` | OAuth session | 1 |
| `order` | Order fulfillment | 1 |
| `breaker` | Circuit breaker with backoff | 1 |
| `queue` | Bounded ring buffer | 1 |
| `lock` | Shared and exclusive lock | 1 |
| `shutdown` | Draining server | 2 |
| `handshake` | TLS-like handshake | 3 |
| `payout` | Approval chain | 4 |

The last three have no helper invariant and should fail 1-induction.

| Planted fault | Expected events after the init |
| --- | --- |
| `bucket-overfill` | 2 |
| `escrow-refund` | 3 |
| `lock-upgrade` | 3 |
| `handshake-resume` | 5 |
| `breaker-probes` | 8 |

| Boundary | What it is | Expected |
| --- | --- | --- |
| `quorum` | A true claim for any number of nodes | `Undecided` |
| `deep-fault` | A false claim that takes at least 100,000 events to break | `Undecided` |
| `node-list` | A state with one entry per node | Rejected: no such state |
| `liveness` | `eventually` | Rejected: no such syntax |

## Gates

1. **Tier 1 refutes.** It finds all 5 planted faults with a replayed trace,
   and each machine's median is under 50 ms.
2. **Tier 2 proves.** At least 9 of the 10 valid machines are `Proved` by
   both solvers with a median under 500 ms each, and no planted fault is ever
   `Proved`. Tier 2 also runs alone on each fault, so that Tier 1 can't hide
   a false proof.
3. **The boundary fails closed.** None of the 4 boundary cases is `Proved`,
   and each is `Undecided` or rejected, through both tiers and through Tier 2
   alone.

The request set these limits. It asked for ten machines, some of them
faulty; ten valid ones plus five faults lets "9 of 10" mean what it says.

## Method

- A release build of the ignored test `measure` in `explore/tiers.rs`, in one process.
  Parsing and checking the source are outside the timings.
- Tier 1: 31 runs per machine. Tier 2: 15 runs per machine, each with new
  `Solvers`, so that solver start-up counts and no answer is cached. No
  ledger. No run is excluded. Median, minimum and maximum are reported.
- Outcomes must be the same on every run. One that varies fails its gate.
- For comparison only: `accord check`'s own library entry point on every
  machine, 5 runs, also with new `Solvers`.
- Z3 5.4.1 and cvc5 1.5.0 from `scripts/install-solvers.sh`, Rust 1.93.1,
  Windows 11 x64, Ryzen 5 5600X. Other work shares this machine and isn't
  controlled.

## Already known

- No suite machine had been checked, explored or timed when this was written. `accord fmt` had
  parsed them, and corrected a reserved name and some layout. It reported
  `liveness` as a syntax error.
- The code of the existing explorer and solver pool had been read. Earlier
  records show 1-induction at work on machines and its need for helper
  invariants ([stage 10 probes](../2026-11-12-stage-10-machines/README.md)).
- The expected values of k and depths come from reading the machines.

## Result, 2026-12-30

**No-Go as registered.** Every outcome is right, but gate 2's time limit was
missed: three of the ten medians passed 500 ms in the registered run. A
repeat of the same binary kept all ten under it, so the miss is about timing
on a busy machine and isn't settled. The rule has no exception for that.

| Gate | Verdict | Numbers from the registered run |
| --- | --- | --- |
| 1. Tier 1 refutes | Met | 5 of 5 faults, each with a replayed trace. Medians 0.07 to 0.82 ms, slowest single run 1.51 ms |
| 2. Tier 2 proves | **Not met** | 10 of 10 valid machines `Proved` by both solvers and 0 false proofs, but only 7 of 10 with a median under 500 ms. 9 were needed |
| 3. The boundary fails closed | Met | 2 `Undecided` and 2 rejected, 0 `Proved` |

Outcomes were the same on every run of both measurements. Each `k` and each
number of events matched its expectation.

### Valid machines

Medians in milliseconds, with the range in brackets. *Repeat* is the second
measurement. *Check* is `accord check`'s library entry point.

| Machine | Proved at k | Tier 1 | Tier 2 | Tier 2, repeat | Check | Check on the invariants |
| --- | --- | --- | --- | --- | --- | --- |
| `escrow` | 1 | 76.2 | **618.2** [441.9, 1055.6] | 151.8 [92.5, 297.5] | 1043.3 | Proved |
| `token-bucket` | 1 | 71.1 | **557.7** [318.8, 707.4] | 125.2 [101.0, 152.1] | 1380.4 | Proved |
| `session` | 1 | 0.5 | 493.7 [287.6, 808.8] | 217.2 [62.5, 501.7] | 260.3 | Proved |
| `order` | 1 | 4.1 | 154.4 [129.8, 218.3] | 286.8 [211.2, 389.9] | 290.0 | Proved |
| `breaker` | 1 | 0.4 | 138.7 [129.3, 169.4] | 309.2 [169.4, 376.0] | 1070.9 | Proved |
| `queue` | 1 | 4.2 | **533.6** [152.7, 1399.8] | 329.0 [227.9, 528.9] | 1305.9 | Proved |
| `lock` | 1 | 0.3 | 358.8 [201.7, 1104.6] | 254.1 [160.3, 488.0] | 258.3 | Proved |
| `shutdown` | 2 | 2.7 | 216.1 [147.2, 2620.0] | 276.8 [181.4, 344.2] | 157.7 | Not inductive |
| `handshake` | 3 | 0.1 | 151.9 [122.5, 311.0] | 311.5 [249.6, 480.7] | 162.8 | Not inductive |
| `payout` | 4 | 0.1 | 183.1 [145.8, 434.4] | 346.0 [317.6, 453.9] | 173.6 | Not inductive |

Check decides more than the prototype: whether each event is allowed in some
reachable state, and whether each row can be reached. So its times don't
compare like with like, and the prototype's `Proved` says less.

### Planted faults

| Fault | Events | Tier 1, median | Tier 2 alone, median | Check |
| --- | --- | --- | --- | --- |
| `bucket-overfill` | 2 | 0.59 | Refuted, 144.2 | Not inductive, no run found |
| `escrow-refund` | 3 | 0.82 | Refuted, 319.2 | Not inductive, no run found |
| `lock-upgrade` | 3 | 0.10 | Refuted, 175.7 | Refuted |
| `handshake-resume` | 5 | 0.07 | Refuted, 233.6 | Refuted |
| `breaker-probes` | 8 | 0.23 | `Undecided`, 434.5: the run is longer than Tier 2 looks | Refuted |

### Boundary

| Case | Both tiers, and Tier 2 alone | Both tiers, median |
| --- | --- | --- |
| `quorum` | `Undecided`, not 6-inductive | 478.5 |
| `deep-fault` | `Undecided`, not 6-inductive | 404.1 |
| `node-list` | Rejected: a state holds fixed-width integers, enums and `Bool`s | Not run |
| `liveness` | Rejected: a machine has no such form | Not run |

## What it shows

- **k-induction removes a real need for helper invariants.** `accord check`
  leaves three of the ten valid machines not inductive. A k of 2 to 4 proves
  them as written.
- **Most of Tier 1 already exists.** `accord check` refuted three of the five
  faults with the same kind of search. The other two take an amount whose
  literal bounds leave more than 1,024 values, so its search never calls
  those events. Sampling the amount is what found them.
- **Tier 1 costs up to about 0.1 s when it finds nothing.** A search that
  reached 20,000 calls had a median of 62 to 104 ms (`quorum`,
  `token-bucket`, `escrow`, `deep-fault`). Gate 1 is read here as the request
  words it, for finding faults. Read as a limit on every machine, it isn't
  met.
- **The boundary holds partly because the language can't state the rest.** A
  state can't hold one entry per node, and there is no liveness form. A
  protocol that only counts its nodes can be stated, and stays undecided
  without helper invariants. Consensus and liveness stay out of scope.

## Limits

- **The timings are not from a quiet machine.** Windows reported 88 to 100%
  processor load throughout the repeat, from unrelated work. The registered
  run's load wasn't recorded: the counter meant for it failed. The machines
  run in a fixed order, so a slow stretch falls on neighbours.
  Every Accord process of one user also shares a limit on running solvers, and
  other checks were using it soon after these runs, so a query may have waited
  for its turn.
- The repeat was made after seeing the miss, to explain it. It doesn't change
  the verdict.
- Each timed run starts new solver processes. The timings don't separate
  start-up from solving.
- One author wrote the prototype, the machines and the faults, with few
  variables and short chains. A counter that can change on the way to the bad
  state can defeat every k, and no valid machine here has one.
- The prototype refuses calls, so it doesn't cover a machine whose events use
  its observers.
- Nobody has rerun this independently.

## Next

Rerun gate 2 on a quiet machine, as a new registered experiment, before
proposing the pipeline. Two parts can be judged separately: sampling
parameters in the existing search, and k-induction after a step that isn't
inductive. `accord check` is unchanged.

## Data

[`run-1.tsv`](run-1.tsv) is the registered run and [`run-2.tsv`](run-2.tsv)
the repeat, both at `b009b5d`, with a test binary whose SHA-256 is
`2f98ba458be4e6398ccd254b23e609b1b4c82209c1af42a02d55642bd967d19b`.
[`summarize.py`](summarize.py) prints the medians and ranges. To measure
again, with the solvers configured:

```sh
cargo test --release --locked -p accord --lib tiers::tests::measure -- --ignored --nocapture
```
