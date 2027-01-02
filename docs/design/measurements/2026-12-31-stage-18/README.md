# What work remains after a check or a native build?

Registered before measurement on 2026-12-31 at `8e07344`. This is a
diagnostic trace, with one observation per condition. It cannot establish a
speedup.

Run `node scripts/profile-reuse.mjs target/release/accord.exe` from the root
with the pinned solvers, Clang and two Accord workers. Use separate temporary
ledgers for each program and command. Run each once from empty, unchanged,
after editing one helper body, then from empty again on the edited source.
Compare receipt contents except for the boolean `reused` markers. Check that
the clean ledger path does not exist before launch and that the unchanged
run reuses more obligations. Compare emitted LLVM IR for builds. Executable
timestamps are outside the comparison. Stop on failure or a mismatch.
Limit this probe to 24 invocations, each with a ten-minute timeout.

Investigate a phase first if it takes over half the unchanged wall time on
at least two of the three programs for that command. A majority would bound
the benefit of work elsewhere. If no phase qualifies, inspect individual
traces before choosing an optimization. Nested timings overlap.
Before this probe, the CLI already attached a ledger to checks and builds.

The first clean `wc` check stopped the initial probe with exit 3. The
native receipt confirmed incomplete standing, including an open case for
`name_end`. The revised probe compares exit codes as well as receipts and
accepts exit 3 only for incomplete or unverified checks. This measures
preservation of an inconclusive answer, never a successful proof. Append
`build` or `check` to run one command across the three programs.

An initial empty-ledger build of `wc` marked five obligations reused.
Repeated queries can hit entries written during the same invocation.
The revised probe checks the starting directory directly instead of
assuming that a clean run reports zero hits.

## Native builds

Windows x64, release compiler, Node 24.22.1, Clang 23.1.3, Z3 5.4.1,
cvc5 1.5.0 and two solver jobs. Elapsed milliseconds include
process startup and writing the outputs. Each row uses a separate ledger.
The last two columns use identical edited source. Each edit reverses a
comparison in one helper without changing its meaning.

| Program | Empty | Unchanged | Helper edit | Edit from empty |
| --- | ---: | ---: | ---: | ---: |
| wc | 10307 | 4477 | 7587 | 30029 |
| E2 scorer | 16037 | 2965 | 2823 | 6825 |
| E2 materials | 13561 | 3919 | 4041 | 11330 |

All six comparisons matched on exit code, receipt and LLVM IR. The
`wc` receipt said `incomplete`. Both E2 receipts said `no_postcondition`.
All builds exited 0. The unchanged runs executed zero examples and reused
393, 305 and 470 obligations respectively. The edited runs executed 6, 18
and 67 examples, compared with 82, 122 and 200 from empty.

On unchanged builds, Clang compilation and linking took 1978 of 2965 ms
for the scorer and 2495 of 3919 ms for materials. That meets the decision
rule for investigating repeated compilation. For `wc`, lowering and emission
took 2775 of 4477 ms. Verification alone took 76 to 124 ms across all three.
The spread between the two empty-ledger `wc` builds makes a speedup estimate
from these traces unreliable.

## Checks

| Program | Empty | Unchanged | Helper edit | Edit from empty |
| --- | ---: | ---: | ---: | ---: |
| wc | 418616 | 264545 | 267645 | 410804 |
| E2 scorer | 10038 | 2800 | 2759 | 9386 |
| E2 materials | 426156 | 198655 | 234285 | 421005 |

All six check comparisons matched on exit code and receipt, including the
strength and review hashes. The `wc` checks exited 3 with incomplete
standing. Both E2 programs exited 0 with `no_postcondition`. The unchanged
checks executed zero examples, and the edited checks executed 6, 18 and 67.

The unchanged checks spent 264302, 2549 and 198158 ms respectively on
mutation analysis, which tries small changes to a function body to see
whether the contract catches them. All three exceed half the elapsed time.
The next experiment should distinguish the cost of constructing mutants
from the cost of retrying undecided solver queries. The ledger already
stores conclusive mutation evidence. Reusing an undecided query as proof
would violate the [cache rules](../../../receipt.md#cache-and-freshness).
