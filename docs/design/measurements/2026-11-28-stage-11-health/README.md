# Stage 11's proof cost, undecided rate and solver stability, 2026-11-28

**Status:** one measurement on one machine, before and after stage 11
([#83](https://github.com/sequelcore/accord/issues/83)), the checkpoint its
slice plan sets before stage 12. It times whole checks, as
[stage 9's](../2026-11-12-stage-9-proof-cost/README.md) did, so a cost per
obligation includes mutation analysis and the open-case search.

## Question

Did stage 11 (records, variants and `match`, recursion with `decreases`,
`Text` length and order, spec functions, refutation by a replayed input, the
solver stack cap, and the node-semver port) change the cost of what Accord
already proved, or how often an obligation is left undecided? Are the solvers'
answers on stage 11's queries stable? Where does the time of the new targets
go?

## What runs

- [`measure.py`](measure.py) copies each side's `conformance` folder and runs
  `accord check <target> --json` on every case and program, with no ledger.
  For each target, each side runs once as a warm-up, then the two sides
  alternate, before then after, five times each; the median is kept. Cases
  the compiler rejects, and the `duplicate-name` program, have no obligation
  and are skipped.
- [`capture.sh`](capture.sh) checks each target stage 11 added or changed
  with Z3 replaced by [`capture.py`](capture.py), which saves every query
  Accord sends: 530 queries over 37 targets.
- [`stability.py`](stability.py) runs each query on both solvers, with
  Accord's options, as captured, with 5 random seeds and with its assertions
  shuffled with 5 seeds: 11 runs per query and solver (the method of
  [Mariposa](https://github.com/secure-foundations/mariposa), without its
  renaming). [`combine.py`](combine.py) reads both solvers' answers together,
  as Accord does: a query is settled when either solver answers `sat` or
  `unsat`.
- [`split.ps1`](split.ps1) runs one check and reads the processor time
  Accord itself used, apart from the solvers it starts.

| Side | Accord | Corpus |
| --- | --- | --- |
| Before | `357249e`, the merge before stage 11's first code | Its own `conformance`: 124 targets with obligations |
| After | `ca37223`, the merge that closed stage 11 | Its own `conformance`: 161 targets with obligations |

Raw results: [`result.json`](result.json), summarized in
[`summary.txt`](summary.txt) by [`summarize.py`](summarize.py); stability in
[`stability.txt`](stability.txt) and [`combined.txt`](combined.txt). The
per-run rows (11,660) aren't kept; `capture.sh` and `stability.py` write them
again.

## Identity

- Both sides built with `cargo build --release --locked` (Rust 1.93.1); Z3
  5.3.3 and cvc5 1.4.2 from `scripts/install-solvers.sh`, 10 seconds per
  query. CI passed on both commits.
- AMD Ryzen 5 5600X (6 cores, 12 threads), Windows 11 Pro, a developer
  machine whose background load wasn't controlled. The timing runs ran alone;
  `split.ps1`'s run overlapped the first 19 minutes of the stability run.

## Result

**What was already proved costs about the same.** Every one of the 124
targets with obligations before stage 11 is byte for byte the same after it.
Their 1,321 obligations have the same outcomes, and took 151.7 s before and
159.2 s after: 115 and 120 ms per obligation. The median ratio of a target's
time after to before is 1.00 (from 0.89 to 1.32), and the median spread of a
target's five runs is 13% of its median. One group stands out of that noise:
Cedar's four programs are about 10% slower, with no overlap between the
sides' runs (`programs/cedar` 3.21 to 3.42 s before, 3.50 to 3.78 s after).
Why wasn't traced. Tesota's programs, the largest, overlap (`programs/tesota`
24.5 to 30.7 s before, 24.0 to 29.7 s after).

**Undecided rate.** Before: 1 of 1,321 obligations undecided. After: 4 of
1,542, and each is the outcome its case states in its `// expect:` line:
`list-weak-callee`, `text-length-limit-fault`, `text-ordered-law` and
`semver-numeric-fault` (one obligation each). No obligation of the
node-semver port is undecided.

**The solvers' conclusions on stage 11's queries are stable.** Of 530
queries, 480 are settled as captured, and each stays settled the same way in
all ten perturbed runs; 50 are settled in no run; none is settled one way in
one run and the other way in another. Taken one solver at a time, five
queries vary for Z3 (between `sat` and `unknown`, on `text-length-limit` and
on one query of each semver program) and none for cvc5; in each, the other
solver settles it.

**The new targets' time is spent waiting on the solvers, and most of it at
their limit.** Stage 11's 37 new targets hold 221 obligations and take
1,457 s, 6.6 s per obligation:

| Target | Obligations | Time (median of 5) | Range |
| --- | --- | --- | --- |
| `programs/semver` | 47 | 958 s | 952 to 960 s |
| `cases/spec-fn-recursive.accord` | 7 | 141 s | 141.2 to 141.4 s |
| `programs/semver-prefix-fault` | 25 | 136 s | 134 to 139 s |
| `programs/semver-skip-fault` | 26 | 118 s | 116 to 118 s |
| `cases/text-length-limit.accord` | 17 | 33 s | 32.8 to 32.9 s |
| the other 32 targets | 99 | 71 s | |

- Accord itself used 5.7 s of processor time in a 966 s check of
  `programs/semver`, and 0.8 s in 142 s of `spec-fn-recursive`. The rest is
  the solvers.
- Accord runs Z3, then cvc5, one query at a time, so a query costs the sum of
  both. `programs/semver`'s 170 queries took 415 s in Z3 and 529 s in cvc5 as
  captured, 944 s together, which accounts for the check's 958 s.
- 40 of those queries run both solvers to the 10-second limit, about 800 s of
  the 958. They hold the call results `c!0`, `c!1` of the scripts mutation
  analysis writes. Yet the report counts no mutant as undecided and every
  obligation as proved, so Accord settles them some other way, most likely by
  replaying cvc5's values after its `unknown`; that wasn't traced.
- Across stage 11's queries, 35 times one solver ran to its limit after the
  other had already answered, 350 s in all.

So the cost of checking stage 11's programs with `accord check` comes from
queries the solvers can't settle in 10 s, most of them from mutation
analysis, not from how fast they solve the rest; running the two solvers one
after the other doubles each such wait.

## Code health

At the same two commits:

- **Size.** Rust code went from 13,743 to 18,423 lines (68 to 73 files). The
  largest file is `typescript.rs` with 571 lines.
- **Dependencies.** The graph of top-level modules is the same on both sides.
  One cycle predates stage 11: `obligation` uses `identity::hash`
  (`obligation/lists.rs`), `identity` uses `interpret::Value`
  (`identity/source.rs`), and `interpret` uses `obligation` (replay and
  enumeration).
- **Checks.** `cargo clippy -D warnings` is clean with no `allow` or
  `expect` attributes. Library code outside tests has 4 `.expect` calls in
  `typescript/expr.rs` (2 before) and 1 in `typescript/boundary.rs`, each on
  an invariant `check` establishes.
- **Test time.** CI's `linux` job on `main` took 3 min 43 s at `357249e` and
  11 min 49 s at `ca37223`, against its 15-minute limit; locally the
  workspace's tests went from about 4.5 to 9.5 minutes: the library's tests
  from about 150 to 315 s, its differential test now building the semver
  port, and the conformance suite from about 100 to 228 s. The conformance
  suite checks without mutation analysis (`Solvers` don't mutate unless asked,
  and `accord check` asks), so the mutation queries above aren't in it; which
  queries make its 128 s weren't measured.

## What it doesn't show

- **Not general.** One machine, one operating system, warm file caches. The
  ratios between 0.89 and 1.32 on identical targets are this setup's noise.
- **Not every perturbation.** Seeds and shuffled assertions only; renaming,
  which Mariposa also uses, wasn't run. Two of eleven runs per solver can't
  show a rare instability.
- **Not why the 40 queries time out,** nor how each is settled in the end.
- **Not CI's machines.** The timings are this machine's; CI's are from its
  run history.

## Rerun

With both builds in release, and `ACCORD_Z3` and `ACCORD_CVC5` set:

```sh
python -I measure.py <before accord> <before conformance> <after accord> <after conformance> 5 > result.json
python -I summarize.py result.json
capture.sh <after accord> <after conformance> <captured folder> 357249e
python -I stability.py <captured folder> stability.csv --jobs 4
python -I combine.py stability.csv
powershell -File split.ps1 <after accord> <target>
```
