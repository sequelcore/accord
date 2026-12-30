# Experiment A. Undecided mutant census

Registered on 2026-12-29 before collecting measurements. Base revision
`14b35ef9d9b52dea472ddc59d04dd9cb2960289d`.

## Question and decision rules

What exact failure modes account for undecided mutants and warm mutant solver
wall time on `wc` and `e2-scorer`?

- D2. Cache resource-limit unknown attempts only if they account for at least
  50% of warm mutant solver wall time.
- Bet 2a. Pursue callee-body refinement for failed model replays only if
  failed replays account for at least 20% of undecided mutants or at least
  20% of mutant time.
- Bet 2b. Count the blocking obligation kinds and SMT theory markers in their
  scripts. Equivalence and a concrete difference are alternative outcomes
  of the same `differs` query. This rule is descriptive.

## Method

Build the instrumented Windows release checker. Run sequentially with
Z3 5.4.1 and cvc5 1.4.2 and the normal watchdog and concurrency. Copy the
programs and their path dependencies to scratch. Measure each program with
an empty ledger and again with that ledger warm. Give each independent
scorer edit a copy of its completed warm ledger. Keep the one-line changes
behavior preserving so ordinary verification can reach mutation analysis.

- `rate`. Invert the denominator predicate and exchange the branches.
- `draw`. Check the empty list before checking the draw count.
- `scientific`. Check the upper index bound before the lower bound.
- `guard`. Check the error bound first in the conjunction.

Record function, mutant index, change, verdict and time for every mutant.
Record attempted obligations, script markers, solver attempts and replays,
including ledger hits and fresh cvc5 retries. Identify terminal blockers
and retain other unresolved checks as secondary observations. Distinguish
failed replays of definite models from failed replays of solver guesses.

For D2, sum the elapsed wall time of individual solver exchanges, including
overlapping workers. Use exchanges that returned resource-limit unknown as
the numerator. Report whole-check elapsed time and summed mutant elapsed
time separately. For Bet 2a, report the count of mutants blocked by failed
replays and their summed elapsed time relative to all attempted mutants.
Report cold, unchanged warm and edited runs separately and reconcile
mutant counts with receipts.

The historical comparison is 147 undecided out of 769 tried on `wc`.
The first experiment receipt followed registration.

## Execution and interpretation

The release checker ran on Windows on a Ryzen 5 5600X with 12 logical
processors. Each invocation used `accord check <package> --json`, the
default job limit and the native 120-second watchdog. Budgets were
15,000,000 Z3 resource units and 1,000,000 cvc5 resource units. Another
Accord process was active during at least part of the cold `wc` run, so
its elapsed time includes contention under the shared Windows slot limit.

A mutant can proceed past undecided rejection checks. The terminal blocker
is the `differs` query if Accord reached it, otherwise the contract query.
A rejection check can settle the mutant as rejected, even when a previous
query timed out. Only functions whose ordinary proofs allow mutation
contribute to the census. Exit 3 means the program receipt was incomplete
or unverified. Census reconciliation uses the completed receipt at that
standing.

Mutant elapsed time includes script construction, ledger access, solver
waiting and replay. Solver exchange time starts after the worker acquired a
slot. The sums include overlapping workers and retries. A ledger hit emits
no solver exchange. Script markers are presence tests on the complete
rewritten SMT script, so prelude declarations count and markers can
overlap. Identifying which theory caused a stall requires a targeted
follow-up.

## Watchdog and whole-check outliers

Z3 hit the watchdog on `listed` mutants 27 and 29 in both `wc` runs.
Both stayed undecided after cvc5 returned a satisfiable result with an
unreadable model. The neighboring mutant 28 also hit the watchdog and
was eventually rejected. Its cold run had two timed-out exchanges
and its warm run had one.

The warm `wc` check took 685.567 seconds. Its slowest mutant was
`scan` 3, changing the recursive increment from 1 to 0. It was
rejected after 641.389 seconds, of which 0.310 seconds were logged
inside solver exchanges. The contract replays reported invalid
result values for a callee, and a later rejection query was served
from the ledger. The timer covers the whole mutant between these
events. It leaves the residual time unattributed among replay, slot
waiting, ledger operations and scheduling. The cold mutant also
ended rejected and took 12.771 seconds. One cold/warm pair gives an
outlier observation, with no estimate of how often it recurs.

## Decision rules

- **D2 did not meet the threshold.** The unchanged warm `wc` check spent
  150.105 of 625.422 solver exchange seconds on resource-limit unknowns
  (24.00%). All five warm scorer runs had zero. The pooled warm share was
  21.43%, including the four edits.
- **Bet 2a met the threshold on failed-replay incidence.** Definite model
  replay failures blocked 143 of 147 undecided mutants (97.28%) in each
  `wc` run and all 27 (100%) in every scorer run. They accounted for
  7.27% of summed mutant time in cold `wc` and 46.95% in warm `wc`.
  Their share across the scorer runs ranged from 23.78% to 47.28%.
  The replay threshold measures blockers a refinement might address.
  In warm `wc`, 75 mutants hit unavailable runtime operations and 6 hit a
  precondition failure. The scorer had 15 unavailable-runtime cases, 7
  evaluation-budget cases and 2 opaque-chunk model cases per run. Reasons
  overlap. The concrete results agreed for 63 `wc` mutants and 4 scorer
  mutants, which gives a subset on which to test the callee-body hypothesis.
  A refinement experiment would need to settle these cases using the same
  concrete replay rules to establish how many are recoverable.
- **Bet 2b localized the unresolved queries.** The `differs` query blocked
  141 of 147 `wc` mutants (95.92%) and 25 of 27 scorer mutants (92.59%).
  Contract queries blocked the remaining 6 and 2 respectively. Seven
  `wc` mutants and three scorer mutants also had unresolved rejection
  checks per run. Integers, strings and datatypes dominated the `wc`
  blocker scripts. Integers, strings and sequences were the most frequent
  markers for the scorer. A test of local equivalence or directed witnesses
  should measure how many of these `differs` queries it settles and how
  much time it saves.

The eight receipts and traces agree on all 2,396 mutant attempts, including
456 undecided occurrences. Both effective solver outcomes are available for
every blocking query. Where a solver model came from the in-process cache,
a definite replay establishes its `sat` status without a new exchange.
The raw census preserves exchange history and per-solver replay reasons
separately. The tables summarize it by run.

## Results

### Run outcomes

| Run | Exit | Check s | Tried | Caught | Rejected | Equivalent | Survived | Undecided | Undecided % |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| wc-cold | 3 | 340.324 | 769 | 115 | 147 | 31 | 329 | 147 | 19.12% |
| wc-warm | 3 | 685.567 | 769 | 115 | 147 | 31 | 329 | 147 | 19.12% |
| e2-cold | 0 | 24.419 | 143 | 75 | 40 | 0 | 1 | 27 | 18.88% |
| e2-warm | 0 | 17.389 | 143 | 75 | 40 | 0 | 1 | 27 | 18.88% |
| e2-rate | 0 | 48.574 | 143 | 75 | 40 | 0 | 1 | 27 | 18.88% |
| e2-draw | 0 | 15.334 | 143 | 75 | 40 | 0 | 1 | 27 | 18.88% |
| e2-scientific | 0 | 17.426 | 143 | 75 | 40 | 0 | 1 | 27 | 18.88% |
| e2-guard | 0 | 24.642 | 143 | 75 | 40 | 0 | 1 | 27 | 18.88% |

### Solver time and ledger reuse

| Run | Mutants with exchanges | Ledger hits | Exchanges | Solver s | Resource-limit exchanges | Resource-limit s | Resource-limit share | Mutant s |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| wc-cold | 753 | 1746 | 6238 | 1404.975 | 13 | 146.909 | 10.46% | 1502.140 |
| wc-warm | 199 | 4533 | 598 | 625.422 | 8 | 150.105 | 24.00% | 4026.571 |
| e2-cold | 143 | 33 | 810 | 24.520 | 0 | 0.000 | 0.00% | 105.543 |
| e2-warm | 58 | 332 | 174 | 14.633 | 0 | 0.000 | 0.00% | 70.099 |
| e2-rate | 62 | 327 | 189 | 24.209 | 0 | 0.000 | 0.00% | 167.214 |
| e2-draw | 63 | 302 | 237 | 13.835 | 0 | 0.000 | 0.00% | 70.192 |
| e2-scientific | 58 | 332 | 175 | 9.736 | 0 | 0.000 | 0.00% | 52.871 |
| e2-guard | 72 | 318 | 205 | 12.609 | 0 | 0.000 | 0.00% | 62.882 |

### Blocking obligation

| Run | Contract | Differs | Rejects | Also had unresolved rejection checks |
| --- | --- | --- | --- | --- |
| wc-cold | 6 | 141 | 0 | 7 |
| wc-warm | 6 | 141 | 0 | 7 |
| e2-cold | 2 | 25 | 0 | 3 |
| e2-warm | 2 | 25 | 0 | 3 |
| e2-rate | 2 | 25 | 0 | 3 |
| e2-draw | 2 | 25 | 0 | 3 |
| e2-scientific | 2 | 25 | 0 | 3 |
| e2-guard | 2 | 25 | 0 | 3 |

### Theory markers on blocking scripts

| Run | Int | Real | Seq | String | ADT | Forall | Exists | Recursive spec | Native recursive SMT definition |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| wc-cold | 145 | 0 | 14 | 141 | 141 | 14 | 0 | 0 | 0 |
| wc-warm | 145 | 0 | 14 | 141 | 141 | 14 | 0 | 0 | 0 |
| e2-cold | 27 | 6 | 15 | 19 | 11 | 2 | 0 | 0 | 0 |
| e2-warm | 27 | 6 | 15 | 19 | 11 | 2 | 0 | 0 | 0 |
| e2-rate | 27 | 6 | 15 | 19 | 11 | 2 | 0 | 0 | 0 |
| e2-draw | 27 | 6 | 15 | 19 | 11 | 2 | 0 | 0 | 0 |
| e2-scientific | 27 | 6 | 15 | 19 | 11 | 2 | 0 | 0 | 0 |
| e2-guard | 27 | 6 | 15 | 19 | 11 | 2 | 0 | 0 | 0 |

### Blocking failure modes

| Run | Failure mode | Count | Undecided share | Mutant s | Share of undecided mutant s |
| --- | --- | --- | --- | --- | --- |
| wc-cold | Z3 resource limit / cvc5 unreadable sat model / cvc5 unreadable sat model | 2 | 1.36% | 27.565 | 7.28% |
| wc-cold | Z3 timeout / cvc5 unreadable sat model / cvc5 unreadable sat model | 2 | 1.36% | 242.085 | 63.90% |
| wc-cold | definite model replay failed | 143 | 97.28% | 109.193 | 28.82% |
| wc-warm | Z3 resource limit / cvc5 unreadable sat model / cvc5 unreadable sat model | 2 | 1.36% | 110.388 | 4.89% |
| wc-warm | Z3 timeout / cvc5 unreadable sat model | 1 | 0.68% | 129.370 | 5.73% |
| wc-warm | Z3 timeout / cvc5 unreadable sat model / cvc5 unreadable sat model | 1 | 0.68% | 125.794 | 5.58% |
| wc-warm | definite model replay failed | 143 | 97.28% | 1890.633 | 83.80% |
| e2-cold | definite model replay failed | 27 | 100.00% | 25.094 | 100.00% |
| e2-warm | definite model replay failed | 27 | 100.00% | 28.365 | 100.00% |
| e2-rate | definite model replay failed | 27 | 100.00% | 47.303 | 100.00% |
| e2-draw | definite model replay failed | 27 | 100.00% | 26.077 | 100.00% |
| e2-scientific | definite model replay failed | 27 | 100.00% | 22.318 | 100.00% |
| e2-guard | definite model replay failed | 27 | 100.00% | 29.731 | 100.00% |

### Replay failures at the blocking query

| Run | Blocking model replays | Undecided share | Blocked mutant s | All mutant time share | Additional mutants with failed guesses | Undecided share incl. guesses | All mutant time share incl. guesses |
| --- | --- | --- | --- | --- | --- | --- | --- |
| wc-cold | 143 | 97.28% | 109.193 | 7.27% | 0 | 97.28% | 7.27% |
| wc-warm | 143 | 97.28% | 1890.633 | 46.95% | 0 | 97.28% | 46.95% |
| e2-cold | 27 | 100.00% | 25.094 | 23.78% | 0 | 100.00% | 23.78% |
| e2-warm | 27 | 100.00% | 28.365 | 40.46% | 0 | 100.00% | 40.46% |
| e2-rate | 27 | 100.00% | 47.303 | 28.29% | 0 | 100.00% | 28.29% |
| e2-draw | 27 | 100.00% | 26.077 | 37.15% | 0 | 100.00% | 37.15% |
| e2-scientific | 27 | 100.00% | 22.318 | 42.21% | 0 | 100.00% | 42.21% |
| e2-guard | 27 | 100.00% | 29.731 | 47.28% | 0 | 100.00% | 47.28% |

### Ten slowest undecided mutants per run

| Run | Function | Index | Change | Blocker | Failure mode | Mutant s |
| --- | --- | --- | --- | --- | --- | --- |
| wc-cold | listed | 27 | line 1299: `>` became `>=` | differs | Z3 timeout / cvc5 unreadable sat model / cvc5 unreadable sat model | 121.240 |
| wc-cold | listed | 29 | line 1299: `131072` became `131071` | differs | Z3 timeout / cvc5 unreadable sat model / cvc5 unreadable sat model | 120.845 |
| wc-cold | listed | 37 | line 1292: `4294967294` became `4294967293` | differs | Z3 resource limit / cvc5 unreadable sat model / cvc5 unreadable sat model | 15.245 |
| wc-cold | listed | 39 | line 1291: `1` became `0` | differs | Z3 resource limit / cvc5 unreadable sat model / cvc5 unreadable sat model | 12.320 |
| wc-cold | width | 7 | line 1144: `<=` became `<` | differs | definite model replay failed | 5.765 |
| wc-cold | width | 8 | line 1144: `1` became `2` | differs | definite model replay failed | 5.620 |
| wc-cold | width | 9 | line 1144: `1` became `0` | differs | definite model replay failed | 5.564 |
| wc-cold | width | 5 | line 1144: `1` became `2` | differs | definite model replay failed | 5.381 |
| wc-cold | parsed | 12 | line 270: the condition negated | contract | definite model replay failed | 2.626 |
| wc-cold | parsed | 13 | line 270: `==` became `!=` | contract | definite model replay failed | 2.624 |
| wc-warm | listed | 27 | line 1299: `>` became `>=` | differs | Z3 timeout / cvc5 unreadable sat model | 129.370 |
| wc-warm | listed | 29 | line 1299: `131072` became `131071` | differs | Z3 timeout / cvc5 unreadable sat model / cvc5 unreadable sat model | 125.794 |
| wc-warm | listed | 39 | line 1291: `1` became `0` | differs | Z3 resource limit / cvc5 unreadable sat model / cvc5 unreadable sat model | 63.733 |
| wc-warm | octal_escapes | 3 | line 737: `0` became `1` | differs | definite model replay failed | 48.332 |
| wc-warm | sized | 17 | line 1319: `1` became `0` | differs | definite model replay failed | 48.001 |
| wc-warm | listed | 37 | line 1292: `4294967294` became `4294967293` | differs | Z3 resource limit / cvc5 unreadable sat model / cvc5 unreadable sat model | 46.655 |
| wc-warm | octal_escapes | 6 | line 736: `>=` became `>` | differs | definite model replay failed | 45.705 |
| wc-warm | quoted | 51 | line 836: `0` became `1` | differs | definite model replay failed | 45.209 |
| wc-warm | octal_escapes | 1 | line 735: `>=` became `>` | differs | definite model replay failed | 43.585 |
| wc-warm | quoted | 57 | line 836: `>=` became `>` | differs | definite model replay failed | 42.197 |
| e2-cold | draw | 7 | line 37: `1` became `0` | differs | definite model replay failed | 3.295 |
| e2-cold | draw | 6 | line 37: `1` became `2` | differs | definite model replay failed | 3.220 |
| e2-cold | draw | 2 | line 33: `<=` became `<` | differs | definite model replay failed | 3.213 |
| e2-cold | rng.draw_below | 26 | line 33: `1` became `2` | differs | definite model replay failed | 2.830 |
| e2-cold | rng.draw_below | 9 | line 33: `1` became `2` | differs | definite model replay failed | 2.798 |
| e2-cold | draw | 3 | line 33: `0` became `1` | differs | definite model replay failed | 2.153 |
| e2-cold | sample | 3 | line 50: `0` became `1` | differs | definite model replay failed | 1.391 |
| e2-cold | sample | 2 | line 50: `<` became `<=` | differs | definite model replay failed | 1.214 |
| e2-cold | rng.draw_below | 37 | line 34: `48` became `47` | differs | definite model replay failed | 1.059 |
| e2-cold | usage | 0 | line 67: the condition negated | differs | definite model replay failed | 0.340 |
| e2-warm | draw | 6 | line 37: `1` became `2` | differs | definite model replay failed | 3.761 |
| e2-warm | draw | 7 | line 37: `1` became `0` | differs | definite model replay failed | 3.528 |
| e2-warm | draw | 2 | line 33: `<=` became `<` | differs | definite model replay failed | 3.422 |
| e2-warm | rng.draw_below | 26 | line 33: `1` became `2` | differs | definite model replay failed | 2.614 |
| e2-warm | rng.draw_below | 9 | line 33: `1` became `2` | differs | definite model replay failed | 2.394 |
| e2-warm | draw | 3 | line 33: `0` became `1` | differs | definite model replay failed | 1.981 |
| e2-warm | rng.draw_below | 37 | line 34: `48` became `47` | differs | definite model replay failed | 1.745 |
| e2-warm | sample | 3 | line 50: `0` became `1` | differs | definite model replay failed | 1.068 |
| e2-warm | sample | 2 | line 50: `<` became `<=` | differs | definite model replay failed | 0.879 |
| e2-warm | finish | 11 | line 88: `0` became `1` | differs | definite model replay failed | 0.571 |
| e2-rate | rng.draw_below | 9 | line 33: `1` became `2` | differs | definite model replay failed | 6.518 |
| e2-rate | rng.draw_below | 26 | line 33: `1` became `2` | differs | definite model replay failed | 6.059 |
| e2-rate | draw | 7 | line 37: `1` became `0` | differs | definite model replay failed | 4.739 |
| e2-rate | draw | 2 | line 33: `<=` became `<` | differs | definite model replay failed | 4.678 |
| e2-rate | draw | 6 | line 37: `1` became `2` | differs | definite model replay failed | 3.921 |
| e2-rate | rng.draw_below | 37 | line 34: `48` became `47` | differs | definite model replay failed | 3.886 |
| e2-rate | rng.residue | 17 | line 18: `2` became `1` | differs | definite model replay failed | 2.810 |
| e2-rate | draw | 3 | line 33: `0` became `1` | differs | definite model replay failed | 2.549 |
| e2-rate | sample | 3 | line 50: `0` became `1` | differs | definite model replay failed | 1.265 |
| e2-rate | sample | 2 | line 50: `<` became `<=` | differs | definite model replay failed | 1.136 |
| e2-draw | draw | 6 | line 37: `1` became `2` | differs | definite model replay failed | 4.124 |
| e2-draw | draw | 7 | line 37: `1` became `0` | differs | definite model replay failed | 3.679 |
| e2-draw | draw | 4 | line 33: `<=` became `<` | differs | definite model replay failed | 3.287 |
| e2-draw | rng.draw_below | 37 | line 34: `48` became `47` | differs | definite model replay failed | 2.678 |
| e2-draw | draw | 5 | line 33: `0` became `1` | differs | definite model replay failed | 2.551 |
| e2-draw | rng.draw_below | 26 | line 33: `1` became `2` | differs | definite model replay failed | 2.476 |
| e2-draw | rng.draw_below | 9 | line 33: `1` became `2` | differs | definite model replay failed | 1.393 |
| e2-draw | sample | 3 | line 50: `0` became `1` | differs | definite model replay failed | 0.897 |
| e2-draw | sample | 2 | line 50: `<` became `<=` | differs | definite model replay failed | 0.886 |
| e2-draw | self_test | 3 | line 60: `1` became `0` | differs | definite model replay failed | 0.454 |
| e2-scientific | draw | 7 | line 37: `1` became `0` | differs | definite model replay failed | 3.264 |
| e2-scientific | draw | 2 | line 33: `<=` became `<` | differs | definite model replay failed | 3.104 |
| e2-scientific | draw | 6 | line 37: `1` became `2` | differs | definite model replay failed | 3.065 |
| e2-scientific | rng.draw_below | 26 | line 33: `1` became `2` | differs | definite model replay failed | 2.331 |
| e2-scientific | draw | 3 | line 33: `0` became `1` | differs | definite model replay failed | 2.178 |
| e2-scientific | rng.draw_below | 9 | line 33: `1` became `2` | differs | definite model replay failed | 1.401 |
| e2-scientific | sample | 3 | line 50: `0` became `1` | differs | definite model replay failed | 0.795 |
| e2-scientific | rng.draw_below | 37 | line 34: `48` became `47` | differs | definite model replay failed | 0.660 |
| e2-scientific | sample | 2 | line 50: `<` became `<=` | differs | definite model replay failed | 0.567 |
| e2-scientific | read_file | 0 | line 23: the condition negated | contract | definite model replay failed | 0.457 |
| e2-guard | draw | 7 | line 37: `1` became `0` | differs | definite model replay failed | 4.698 |
| e2-guard | draw | 6 | line 37: `1` became `2` | differs | definite model replay failed | 3.857 |
| e2-guard | draw | 2 | line 33: `<=` became `<` | differs | definite model replay failed | 3.762 |
| e2-guard | draw | 3 | line 33: `0` became `1` | differs | definite model replay failed | 2.715 |
| e2-guard | rng.draw_below | 26 | line 33: `1` became `2` | differs | definite model replay failed | 1.856 |
| e2-guard | rng.draw_below | 9 | line 33: `1` became `2` | differs | definite model replay failed | 1.658 |
| e2-guard | sample | 3 | line 50: `0` became `1` | differs | definite model replay failed | 1.467 |
| e2-guard | sample | 2 | line 50: `<` became `<=` | differs | definite model replay failed | 1.409 |
| e2-guard | rng.draw_below | 37 | line 34: `48` became `47` | differs | definite model replay failed | 0.916 |
| e2-guard | finish | 6 | line 86: `1` became `0` | differs | definite model replay failed | 0.667 |

### Watchdog or solver timeouts

| Run | Function | Index | Change | Verdict | Query | Solver | Exchange s | Mutant s |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| wc-cold | listed | 29 | line 1299: `131072` became `131071` | Undecided | differs | Z3 | 120.009 | 120.845 |
| wc-cold | listed | 27 | line 1299: `>` became `>=` | Undecided | differs | Z3 | 120.014 | 121.240 |
| wc-cold | listed | 28 | line 1299: `131072` became `131073` | Rejected | contract | Z3 | 120.029 | 240.932 |
| wc-cold | listed | 28 | line 1299: `131072` became `131073` | Rejected | rejects | Z3 | 120.020 | 240.932 |
| wc-warm | listed | 29 | line 1299: `131072` became `131071` | Undecided | differs | Z3 | 120.087 | 125.794 |
| wc-warm | listed | 27 | line 1299: `>` became `>=` | Undecided | differs | Z3 | 120.066 | 129.370 |
| wc-warm | listed | 28 | line 1299: `131072` became `131073` | Rejected | contract | Z3 | 120.094 | 152.169 |

### Solver exchanges by outcome

| Run | Solver | Result | Count | Solver s |
| --- | --- | --- | --- | --- |
| wc-cold | Z3 | resource limit | 13 | 146.909 |
| wc-cold | Z3 | sat | 729 | 102.686 |
| wc-cold | Z3 | timeout | 4 | 480.072 |
| wc-cold | Z3 | unsat | 2222 | 128.193 |
| wc-cold | cvc5 | sat | 1040 | 206.402 |
| wc-cold | cvc5 | unreadable sat model | 8 | 1.372 |
| wc-cold | cvc5 | unsat | 2222 | 339.340 |
| wc-warm | Z3 | resource limit | 8 | 150.105 |
| wc-warm | Z3 | sat | 185 | 19.912 |
| wc-warm | Z3 | timeout | 3 | 360.247 |
| wc-warm | cvc5 | sat | 395 | 90.657 |
| wc-warm | cvc5 | unreadable sat model | 7 | 4.501 |
| e2-cold | Z3 | sat | 171 | 3.014 |
| e2-cold | Z3 | unsat | 184 | 2.985 |
| e2-cold | cvc5 | sat | 271 | 15.238 |
| e2-cold | cvc5 | unsat | 184 | 3.283 |
| e2-warm | Z3 | sat | 58 | 2.310 |
| e2-warm | cvc5 | sat | 116 | 12.323 |
| e2-rate | Z3 | sat | 62 | 1.189 |
| e2-rate | Z3 | unsat | 2 | 0.022 |
| e2-rate | cvc5 | sat | 123 | 22.987 |
| e2-rate | cvc5 | unsat | 2 | 0.012 |
| e2-draw | Z3 | sat | 67 | 1.177 |
| e2-draw | Z3 | unsat | 21 | 0.890 |
| e2-draw | cvc5 | sat | 128 | 10.848 |
| e2-draw | cvc5 | unsat | 21 | 0.919 |
| e2-scientific | Z3 | sat | 58 | 0.964 |
| e2-scientific | cvc5 | sat | 117 | 8.773 |
| e2-guard | Z3 | sat | 72 | 1.139 |
| e2-guard | cvc5 | sat | 133 | 11.471 |

### Reasons for failed replays on blocking queries

Counts are per mutant and reason. A mutant can contribute to more than one reason.

| Run | Model | Reason | Mutants |
| --- | --- | --- | --- |
| wc-cold | definite | concrete results agree | 63 |
| wc-cold | definite | requires fails | 6 |
| wc-cold | definite | runtime unavailable in checker | 75 |
| wc-warm | definite | concrete results agree | 63 |
| wc-warm | definite | requires fails | 6 |
| wc-warm | definite | runtime unavailable in checker | 75 |
| e2-cold | definite | concrete results agree | 4 |
| e2-cold | definite | evaluation budget | 7 |
| e2-cold | definite | opaque chunk handle rejected by interpreter | 2 |
| e2-cold | definite | runtime unavailable in checker | 15 |
| e2-warm | definite | concrete results agree | 4 |
| e2-warm | definite | evaluation budget | 7 |
| e2-warm | definite | opaque chunk handle rejected by interpreter | 2 |
| e2-warm | definite | runtime unavailable in checker | 15 |
| e2-rate | definite | concrete results agree | 4 |
| e2-rate | definite | evaluation budget | 7 |
| e2-rate | definite | opaque chunk handle rejected by interpreter | 2 |
| e2-rate | definite | runtime unavailable in checker | 15 |
| e2-draw | definite | concrete results agree | 4 |
| e2-draw | definite | evaluation budget | 7 |
| e2-draw | definite | opaque chunk handle rejected by interpreter | 2 |
| e2-draw | definite | runtime unavailable in checker | 15 |
| e2-scientific | definite | concrete results agree | 4 |
| e2-scientific | definite | evaluation budget | 7 |
| e2-scientific | definite | opaque chunk handle rejected by interpreter | 2 |
| e2-scientific | definite | runtime unavailable in checker | 15 |
| e2-guard | definite | concrete results agree | 4 |
| e2-guard | definite | evaluation budget | 7 |
| e2-guard | definite | opaque chunk handle rejected by interpreter | 2 |
| e2-guard | definite | runtime unavailable in checker | 15 |
