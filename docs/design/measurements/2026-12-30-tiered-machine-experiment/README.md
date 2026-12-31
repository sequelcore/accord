# Can two tiers settle a single-actor or bounded machine in milliseconds, without helper invariants?

**Status:** registered 2026-12-30, before any run, against `main` at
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
