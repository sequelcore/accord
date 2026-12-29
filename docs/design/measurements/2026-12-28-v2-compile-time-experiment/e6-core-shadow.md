# E6: a proof cache keyed by unsat cores, in shadow mode

**Status:** measured 2026-12-28. Research: it decides nothing. The rule it is
judged by was set in [round 2](round2.md) before the runs.

`e2-scorer` meets the rule: stored cores predicted 91 of its 311 mutant
queries (29%), above the 15% threshold, with no false match in any run. The
hits don't pay for themselves in one cold check, so promotion needs cheaper
cores first.

## What it does

With `ACCORD_CORE_SHADOW=1`, each script the solvers prove `unsat` is split
into named assertions (`crates/accord/src/obligation/cores.rs`, experimental
branch, not merged): each fact, each row or branch of the body, and the
negated claim. A solver gives the core, and `crates/accord/src/solver/shadow.rs`
(experimental branch, not merged) stores it only if:

- both Z3 and cvc5 find that the core alone, with what it reads declared,
  can't hold;
- it holds the negated claim, and neither solver finds it `unsat` without it.
  Solvers' cores aren't minimal, so holding the claim doesn't show that the
  proof needs it.

With each core it keeps the hash of the script it came from and the solver that
named it, which a mismatch prints.

An assertion matches another only if they have the same role, text and logic,
and the same declarations behind them: sorts, whole datatype groups,
`define-fun` bodies through any depth and the axioms written for generated
names.

Every later script is looked up before the solvers are asked, and they are
always asked. A `sat`, or an input that replays, against a prediction prints
an error and fails the check. The cores live in memory for one process, and
are lost when a solver binary changes.

## Results

Cold checks with a fresh ledger, Z3 5.4.1 and cvc5 1.4.2, on Windows 11:

| Program | Queries | Hits | Mutant queries | Of them `unsat` | Mutant hits | Mismatches |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `tesota` | 240 | 3 | 84 | 20 | 0 (0%) | 0 |
| `cedar` | 69 | 11 | 16 | 6 | 0 (0%) | 0 |
| `e2-scorer` | 631 | 143 | 311 | 183 | 91 (29%) | 0 |

Counts move by a few between runs, since a hit needs the core to be stored
before the query that would use it. Without the mutant prefilter, `tesota` has
0 hits in 359 mutant queries and `cedar` 0 in 42. The share that is `unsat`
bounds what a core can answer, and a caught mutant is `sat`.

One line edited, checked again by the same process with the first check's
ledger, so that only changed scripts are queries:

| Edit | Queries | Hits | Of them not mutants |
| --- | ---: | ---: | ---: |
| `tesota` `gate_verdict`, a row's condition rewritten | 19 | 1 | 1 of 12 |
| `tesota` `gate_verdict`, a row's result made wrong | 8 | 4 | 4 of 8 |
| `tesota` `command_verdict`, a condition's sides swapped | 8 | 0 | 0 of 8 |
| `cedar` `some_policy`, a condition's sides swapped | 3 | 2 | 2 of 3 |
| `cedar` `is_authorized`, a branch made wrong | 7 | 5 | 5 of 7 |
| `e2-scorer` `rate`, its branches swapped | 66 | 4 | 2 of 4 |
| `e2-scorer` `draw`, a condition's sides swapped | 96 | 5 | 0 of 6 |
| `e2-scorer` `scientific`, a condition's sides swapped | 63 | 1 | 1 of 3 |
| Together | 270 | 22 (8%) | 15 of 51 (29%) |

All 515 conformance cases, faults included, checked against one shared store:
1,697 queries, 323 hits (197 of them for a script asked before), 1,188 cores
stored, 18 refused for not needing the claim, 1 that only one solver proved,
and 0 mismatches. The receipts of the three programs are identical with and
without the shadow.

The planted faults were unit tests (`crates/accord/src/solver/shadow/tests.rs`,
experimental branch, not merged):

| Fault | Test |
| --- | --- |
| Missing constructor | `a_missing_constructor_matches_no_core` |
| Same text, other sorts, bodies or axioms | `the_same_text_under_other_declarations_matches_no_core`, `an_identity_covers_a_generated_names_axioms` |
| Goal-free core | `a_goal_free_core_is_not_stored` |
| Core that one solver proves | `a_core_only_one_solver_proves_is_not_stored` |

## Limits

- **Cost.** Storing a core takes at least five solver runs: one to name it, two
  to prove it and two to show that it needs the claim. A hit would save two.
  `e2-scorer` ran the solvers for 495 cores to save 143 queries. The gain is
  only in later checks that reuse the cores, which needs an authenticated
  store on disk, not built here. No time is claimed: other work was running
  on the machine.
- **Coverage.** The queries that `find_no_input` settles with Z3 alone aren't
  counted. `wc` wasn't measured.
- **Slicing skips records.** `slice` gives up when a script declares one name
  twice, and a record's sort and constructor share theirs. So
  E2 never sliced a script that declares a record, such as those of
  133 of `e2-scorer`'s 305 obligations. Its result there understates slicing.
  This change leaves `slice` as it was.
