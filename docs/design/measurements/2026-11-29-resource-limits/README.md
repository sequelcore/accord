# Resource limits per query, 2026-11-29

**Status:** one calibration on one machine. It sets `Z3_UNITS`, `CVC5_UNITS`
and, until 2026-12-26, `TIME_LIMIT` in `crates/accord/src/solver.rs`. Native
checks have since replaced the backstop described here, which each solver
kept itself, with [a longer watchdog](../../architecture.md#who-decides-the-result).

## Question

Each query used to end at a time limit of 10 s per solver. Time depends on
the machine and how busy it is, so an obligation near the limit could be
proved on one run and undecided on another: on 2026-11-29 the Windows CI job
of #114 found one of node-semver's obligations undecided, and its rerun
proved it. What resource limits, a count of each solver's own work, keep
every outcome the suite has today, and how long does a query then run?

## Why resource limits

- cvc5: "The intention of a resource limit is to be a deterministic measure
  that grows (linearly, if possible) with actual running time", and
  `rlimit-per` applies "to every check individually"; it "may not precisely
  honor per-call time limits"
  ([Resource limits](https://cvc5.github.io/docs/latest/resource-limits.html)).
- Dafny, on Z3's count: "When running the same build of Z3 on the same
  platform multiple times, the resource count is deterministic, unlike
  time", which "can depend on CPU frequency scaling, other processes, etc."
  ([Verification optimization](https://dafny.org/latest/VerificationOptimization/VerificationOptimization)).
  Dafny sets a resource limit in a build to fail it on proofs that are too
  costly
  ([Avoiding verification brittleness](https://dafny.org/blog/2023/12/01/avoiding-verification-brittleness/)).
- Counts aren't comparable between solver versions ("The resource counts
  between different Z3 versions aren't directly comparable", same post), so
  the limits are calibrated again whenever `scripts/install-solvers.sh`
  changes a solver.

Both pinned solvers take one: Z3 5.3.3 `rlimit=N` ("resource limit (0 means
no limit)", `z3 -pd`), answering `unknown` with reason `canceled`; cvc5 1.4.2
`--rlimit-per=N`, answering `unknown` with reason `resourceout`. A time limit
stays as a backstop, for a solver that stalls without spending resources.

## What runs

- [`capture-all.sh`](capture-all.sh) checks every conformance case and
  program with `accord check` (mutation analysis included) and Z3 replaced by
  the stage 11 capture wrapper
  ([`capture.cmd`](../2026-11-28-stage-11-health/capture.cmd)), which saves
  each query: 3,435 queries over 165 targets, with `main` at `1ec8361`.
- [`units.py`](units.py) runs each query on each solver with Accord's options,
  a 20 s time limit and statistics on, 6 at a time, and records the answer,
  the seconds, and the units used (Z3 `:rlimit-count`, cvc5
  `resource::resourceUnitsUsed`).
- [`analyze.py`](analyze.py) summarizes them in [`summary.txt`](summary.txt);
  [`project.py`](project.py) estimates candidate limits in
  [`projection.txt`](projection.txt). The 6,870 per-run rows aren't kept;
  `units.py` writes them again.

Identity: Z3 5.3.3 and cvc5 1.4.2 from `scripts/install-solvers.sh`; AMD
Ryzen 5 5600X (6 cores, 12 threads), Windows 11 Pro, background load not
controlled.

## Result

| | Z3 | cvc5 |
| --- | --- | --- |
| Queries settled (sat or unsat) within 20 s | 3,202 | 3,190 |
| Of those, settled only after 10 s | 0 | 0 |
| Most units a settled query used | 4,733,474 | 275,673 |
| Units per second, median (runs of 2 s or more) | 2.0 M | 0.34 M |
| Limit chosen | 15,000,000 | 1,000,000 |
| Margin over the most a settled query used | 3.2× | 3.6× |

- The query behind the flaky obligation is `programs/semver`'s
  `553292338464c05c`: cvc5 proves it (`unsat`) with 275,673 units every time,
  in 5.6 to 8.7 s on this machine, close to the old 10 s limit. Under a
  resource limit its outcome no longer depends on the machine.
- With these limits every query settled today still settles, on every
  backstop tried (`projection.txt`).
- A few queries never settle in one solver and spend its units so slowly
  that they reach the time backstop, not the resource limit: Z3 on
  `text-length-limit-fault`'s `7aa5909ce25cb930` (about 110,000 units/s), and
  cvc5 on `0fcab022952865ca` and `7a02836a8838f8cb` (15,000 to 18,000 units/s),
  each of which the other solver settles. Their outcome is the same as with
  the old limit, but they now run to the backstop instead of 10 s, and the
  conformance suite runs `7a02836a8838f8cb` once per semver program.
- **The backstop is 30 s, and tests take longer.** The projection, which
  weighs each query once, estimated less solver time than before; the suite,
  which repeats those slow queries, takes more. Measured on this machine
  with `cargo test --workspace --locked`:

  | | Library tests | Conformance suite |
  | --- | --- | --- |
  | 10 s time limit, no resource limit (`main`) | 255 to 263 s | 183 to 195 s |
  | Resource limits, 60 s backstop | 569 s | 431 s |
  | Resource limits, 30 s backstop | 429 s | 322 s |

  A timed run of the suite with a 60 s backstop showed 8 calls at the
  backstop, 480 s of solver time, against 2,600 calls per solver. 30 s keeps
  about three times the slowest settled query's time on this machine (8.7 s
  for `553292338464c05c`, 9.9 s in that loaded run) for a slower runner.

## What it doesn't show

- **Other platforms.** Counts are deterministic on one platform; Linux and
  macOS builds of the same versions may count slightly differently. The
  margins above are meant to cover that; CI's three platforms check it.
- **A loaded machine's backstop.** A query that spends units slowly still
  depends on the 30 s backstop, as every query did on the old 10 s limit. A
  runner more than about three times slower than this machine on
  `553292338464c05c` could still leave it undecided.
- **CI's time.** The `linux` job took 8 min 24 s on `main` at `1ec8361`,
  against its 15-minute limit; this change adds what the table shows, scaled
  to CI's machine.
- **Projected times are estimates** from runs capped at 20 s, assuming each
  query keeps spending units at the rate it had.

## Rerun

With `ACCORD_Z3` and `ACCORD_CVC5` set and a built `accord`:

```sh
capture-all.sh <accord> <repository> <captured folder>
python -I units.py <captured folder> units.csv --seconds 20 --jobs 6
python -I analyze.py units.csv
python -I project.py units.csv <z3 units> <cvc5 units> <backstop seconds>
```
