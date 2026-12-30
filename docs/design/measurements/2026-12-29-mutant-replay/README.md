# Can concrete call results settle undecided mutants?

Exploratory measurement on Windows, 2026-12-29. The decision rule supplied
before the run was at least 30% fewer undecided mutants. The earlier census
at `14b35ef` found 147 on `wc` and 27 on `e2-scorer`. Only 63 and four,
respectively, had at least one model where both bodies returned equal
results. The rest included unavailable runtime calls and exhausted budgets.

**Decision.** Keep the recursive replay stack fix. Remove callee-body
refinement (CEGAR) because it missed the 30% threshold. The counts and
timings below compare the base with the experimental build that included
both changes. The retained stack fix alone was not benchmarked end to end.

Undecided mutants fell by 13 of 147
(8.84%) on `wc` and by zero of 27 on the scorer. Across both programs the
reduction was 13 of 174 (7.47%). The contract catch counts did not change.
Both checks of each build gave the same counts.

| Program | Build | Tried | Caught | Rejected | Equivalent | Surviving | Undecided | Cold seconds | Warm seconds |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `wc` | Base | 769 | 115 | 147 | 31 | 329 | 147 | 532.8837148 | 155.8528029 |
| `wc` | With refinement | 769 | 115 | 147 | 31 | 342 | 134 | 730.8648880 | 166.3151680 |
| `e2-scorer` | Base | 143 | 75 | 40 | 0 | 1 | 27 | 64.3725565 | 163.0125201 |
| `e2-scorer` | With refinement | 143 | 75 | 40 | 0 | 1 | 27 | 16.2794676 | 8.1327795 |

## Method

The base runs used `cargo build --locked --release --bin accord` at
`14b35ef`. The experimental refinement build (`bcd7c32`) was run locally
and intentionally discarded after missing the 30% kill rule, so only the
stack-reuse fix is retained on this branch. Runs used Z3 5.4.1 and local
cvc5 1.4.2 (note: `scripts/install-solvers.sh` pins cvc5 1.5.0, so exact
undecided counts may differ under the pinned solver). Keep the default
job count, resource limits and 120-second
watchdog. Give each program and build an empty `ACCORD_LEDGER_DIR` for the
cold run and reuse it for the warm run. Count every tried mutant, including
undecided ones, and compare the survivors by definition and change. Exit 3
on `wc` and exit 0 on the scorer are the census standings.

One cold and one warm check per build are diagnostic. Builds, tests and
other checks overlapped some runs on this machine. Wall times include solver
slot contention and watchdogs. They cannot establish a speedup.

## Why the scan stalled

In a separate release diagnostic, select only `scan` mutant 3 in the
mutation worker. Time each concrete contract replay, count native thread
starts inside the interpreter's `deep` function and time the whole mutant.
The census recorded 641.389 seconds for that mutant but only 0.310 seconds
of solver exchanges. It did not record the original replay time.

The diagnostic reproduced the stall with a one-byte chunk containing
137 and index zero. The mutant adds zero to the index, so its tail loop
keeps calling `step` until the 100,000-call budget expires. Tail calls stay
at depth zero. Every `step` therefore requested a fresh 256 MiB stack on a
new native thread, then waited for that thread to finish. This happened
25,000 times in a single replay.

| Build | Threads in that replay | Replay seconds | Whole mutant seconds | Verdict |
| --- | --- | --- | --- | --- |
| Base | 25,000 | 532.2393953 | 537.550144 | Rejected |
| Shared stack | 1 | 6.6153474 | 8.1565125 | Rejected |

The same arguments reached the same budget stop on both builds. Keeping
one stack for the bounded recursive run removed the repeated thread starts.
The separate rejection obligation still decided the mutant.

## What counts

The [mutation rules](../../../checking.md#mutation) distinguish a contract
catch from a difference the contract admits. The experiment searched for
the latter. When both models gave equal results on replay, the checker
added observed callee results to the search for up to two rounds of
2,000 calls each. Only an independently replayed difference could add a
survivor. An `unsat` answer after refinement left the mutant undecided.

## Which witnesses changed

In a separate diagnostic, select the 63 and four mutants from the census
by definition and zero-based mutation index. For each new survivor, admit
the parameter values again and execute the original and mutant with
checked arithmetic. Require both results to match the witness. All 13
new witnesses passed this check. Eight appeared in the first round and
five in the second.

| Definition in `wc` | First round | Second round |
| --- | --- | --- |
| `step` | | 4 |
| `octal_escapes` | | 1, 3 |
| `quoted` | 20, 21 | 49, 51 |
| `list_name` | 0, 1 | |
| `width` | 5, 7, 8, 9 | |

On `wc`, 62 of the 63 cases added observations. The other case,
`sizes` 2, needed a runtime operation on one model. Of the 62, 49
remained undecided. A ground equality constrains only one argument tuple,
so the solver can choose other arguments where the contract still admits
an impossible result. Two rounds do not close that gap.

On the scorer, neither `sample` mutant yielded an encodable observation.
`rng.residue` 17 added observations twice without finding a difference.
`rng.draw_below` 37 did not reach a refinement round. Even resolving all
four would have removed only 14.8% of the scorer's undecided mutants.
