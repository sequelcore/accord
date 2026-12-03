# Stage 12's proof cost, undecided rate and solver stability, 2026-12-03

**Status:** one measurement on one machine, before and after stage 12
([#96](https://github.com/sequelcore/accord/issues/96)), the checkpoint its
plan sets before stage 13. It repeats
[stage 11's](../2026-11-28-stage-11-health/README.md) method with the same
scripts, so a cost per obligation includes mutation analysis and the
open-case search.

## Question

Did stage 12 (`u8` and `Bytes`, `let`, text joining and escapes, runtime
operations and effects, `fold` over input, and the `wc` port) change the cost
of what Accord already proved, or how often an obligation is left undecided?
Are the solvers' answers on stage 12's queries stable? Where does the time of
the new targets go?

## What runs

Stage 11's scripts, unchanged, from
[its folder](../2026-11-28-stage-11-health/README.md#what-runs):

- `measure.py` checks every case and program with obligations on both sides,
  with no ledger: one warm-up each, then the sides alternate five times; the
  median is kept. `summarize.py` reads the result.
- `capture.sh` checks each target stage 12 added or changed with Z3 replaced
  by `capture.py`, which saves every query Accord sends: 4,872 distinct
  queries over 49 targets, 3,430 of them from `programs/wc`.
- `stability.py` runs each query on both solvers as captured, with 5 random
  seeds and with its assertions shuffled under 5 seeds: 11 runs per query and
  solver. `combine.py` reads both solvers' answers together, as Accord does.
- `split.ps1` runs one check and reads the processor time Accord itself used.

Two scripts are new here: [`size.py`](size.py) counts lines and module edges,
and [`expects.py`](expects.py) counts `.expect` calls and lint exceptions in
library code.

| Side | Accord | Corpus |
| --- | --- | --- |
| Before | `12e96fd`, the merge before stage 12's first code | Its own `conformance`: 164 targets with obligations |
| After | `8c61b0b`, `main` after stage 12's last slice | Its own `conformance`: 213 targets with obligations |

Raw results: [`result.json`](result.json), summarized in
[`summary.txt`](summary.txt); stability in [`stability.txt`](stability.txt)
and [`combined.txt`](combined.txt). The per-run rows (107,184) aren't kept;
`capture.sh` and `stability.py` write them again.

## Identity

- Both sides built with `cargo build --release --locked` (Rust 1.93.1); Z3
  5.3.3 and cvc5 1.4.2 from `scripts/install-solvers.sh`. CI passed on both
  commits.
- AMD Ryzen 5 5600X (6 cores, 12 threads), Windows 11 Pro, a developer
  machine whose background load wasn't controlled: other processes ran during
  the timing runs (00:49 to 02:57). `stability.py` ran with 6 jobs, alone.

## Result

**What was already proved costs the same.** 163 targets are byte for byte the
same on both sides. Their 1,558 obligations have the same outcomes, and took
519.0 s before and 519.9 s after: 333 and 334 ms per obligation. The median
ratio of a target's time after to before is 1.00 (from 0.80 to 1.26). The
median spread of a target's five runs is 18% of its median, more than stage
11's 13%, which fits the uncontrolled background load.

Stage 11's report timed `programs/semver` at 958 s; it takes 182 s on both
sides here. The change predates stage 12: `1b8b49c` runs both solvers at once,
and `3b3447f` ends each query at a resource limit instead of a time limit.

**Undecided rate.** Before: 4 of 1,560 obligations undecided. After: 6 of
2,227. The two new ones are both in `cases/text-concat-limit-fault.accord`,
whose `// expect:` line states `undecided, undecided`. No obligation of the
`wc` port is undecided.

**The solvers' conclusions on stage 12's queries are stable, with two
exceptions that Accord's rule absorbs.** Of 4,872 queries, 4,870 are settled
the same way in all eleven runs. Two queries of `programs/wc` are settled
`sat` by cvc5 in every run, but with seed 5 Z3 answers `unsat` (in about
4.5 s; in its other ten runs, `unknown`). cvc5 is right: on
`50670f4c0663cf9a.smt2` its model sets `p0 = [""]`, `p1 = 0`, the callee's
variant to the last one, and the result of a call made with `p1 + 2`, past the
callee's `requires`, to a text of 131,073 characters, which breaks the
claimed limit of 131,072. Z3's `unsat` is wrong. It reproduces on every run of
Z3 5.3.3 with seed 5, and not on Z3 5.4.1 (released 2026-11-11), which answers
`unknown` on both queries with each seed from 0 to 10.

Accord counts an obligation as proved only when both solvers answer `unsat`,
and when one answers `sat` and the other `unsat` the outcome is undecided,
"the solvers disagree" (`solver/combine.rs`). So under that seed the check
would have reported these two queries as undecided, never as proved. With
Accord's own options Z3 answers `unknown` and cvc5 `sat`.

Taken one solver at a time, 38 queries vary for Z3 (between `sat` and
`unknown`, all in `programs/wc`) and none for cvc5; 41 queries are unsolvable
for Z3 and 2 for cvc5.

**The new targets' time is mostly the solvers', with more of Accord's own
than before.** Stage 12's 49 new targets hold 667 obligations and take 209.5
s, 314 ms per obligation. `programs/wc` is most of it: 393 obligations, 179 s
(178.8 to 181.5 s).

- Its 3,430 queries took 399 s in Z3 and 341 s in cvc5 as captured. Since the
  solvers run at once and the check judges mutants in parallel, these sums
  exceed the check's wall time.
- 19 times one solver ran to its limit after the other had answered, 194 s in
  all; a query waits for the slower solver.
- A `wc` check took 187.2 s of wall time, and Accord itself used 69.8 s of
  processor time (41.1 s in user mode), summed over its threads. In stage 11,
  Accord used 5.7 s of a 966 s `semver` check. Where Accord's own time goes
  wasn't traced.

## Code health

At the same two commits:

- **Size.** Rust code went from 19,307 to 24,902 lines (74 to 80 files). The
  largest files are `syntax.rs` (900 lines), `typescript.rs` (802) and the new
  `check/fold.rs` (793).
- **Dependencies.** One new top-level module, `run`, which uses `interpret`,
  `syntax`, `report` and `program_of`, and is used by `typescript`. No new
  cycle. The cycle stage 11's report found is still there: `obligation` uses
  `identity`, `identity` uses `interpret`, and `interpret` uses `obligation`.
- **Checks.** `cargo clippy --all-targets -D warnings` is clean. Stage 12
  added the first two lint exceptions: `#[allow(clippy::too_many_arguments)]`
  in `check/fold.rs` (lines 270 and 323). Library code outside tests has 16
  `.expect` calls, against 5 before. Each new one rests on something checked
  earlier: a name `check` resolved (`check/fold.rs`, `run.rs`,
  `typescript/runtime.rs`), or text already validated as hex digits or a
  scalar value (`syntax/text.rs`).
- **Test time.** CI's `linux` job on `main` took 12 min 35 s at `12e96fd` and
  15 min 25 s at `8c61b0b`. Its limit has been 25 minutes since `e7e8887`
  (2026-11-29).

## What it doesn't show

- **Not general.** One machine, one operating system, warm file caches, and
  background load. The ratios between 0.80 and 1.26 on identical targets are
  this setup's noise.
- **Not Accord's solver options.** `stability.py` passes a 10-second time
  limit; since `3b3447f`, Accord also stops each query at a resource limit.
  A query unstable here may not be under Accord's own limits, and the
  reverse.
- **Not every perturbation.** Seeds and shuffled assertions only, two of
  eleven runs per solver.
- **Not why Z3 answers `unsat`** on the two queries, nor which `wc`
  obligation or mutant they come from.
- **Not where Accord's own 69.8 s go** in a `wc` check.

## Rerun

With both builds in release, and `ACCORD_Z3` and `ACCORD_CVC5` set, using
stage 11's scripts:

```sh
python -I measure.py <before accord> <before conformance> <after accord> <after conformance> 5 > result.json
python -I summarize.py result.json
capture.sh <after accord> <after conformance> <captured folder> 12e96fd
python -I stability.py <captured folder> stability.csv --jobs 6
python -I combine.py stability.csv
powershell -File split.ps1 <after accord> <copy of programs/wc>
python -I size.py <before worktree> <after worktree>
python -I expects.py <before worktree> <after worktree>
```

On Windows PowerShell 5.1, `>` writes UTF-16; convert `result.json` to UTF-8
before `summarize.py` reads it.
