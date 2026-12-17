# Show verification standing while contract strength is checked

**Decision · 2026-12-15 · [#220](https://github.com/sequelcore/accord/issues/220)**

How soon can someone editing a program rely on its verification result,
and what remains to be learned about the contract? Separate those questions
in the browser while keeping one check and one complete receipt.

## Evidence and limits

At `73f79f3`, a diagnostic run of [`first_true` and `find`](../contracts.md)
on Windows, Ryzen 5 5600X, Rust 1.93.1 release, Z3 5.4.1 and cvc5 1.4.2
(the baseline pin; native Accord now pins cvc5 1.5.0)
spent 21.28 of 21.74 seconds in mutation with an empty ledger. On the
next check it spent 9.00 of 9.06 seconds there. Both runs verified seven
obligations. The instrumented and uninstrumented receipts agreed after
excluding reuse markers.

The [browser measurements](measurements/2026-12-15-verification/README.md)
distinguish time to the last proof and open-case query, visible standing
and the complete receipt. They establish a failure path on one machine.

A separate native trace of [mutant judgment](../../crates/accord/src/mutation.rs)
explains how a warm check with **zero undecided mutants** still ran six
solver processes. Negating a condition, replacing equality with inequality
and changing the increment to two each gave an undecided contract query.
Each then hit a cached refutation of a safety obligation. All three counted
as rejected. If the contract query later finds a counterexample, caught
takes precedence. Caching the final rejection would suppress that retry.
Keep [the ledger's retry rule](../receipt.md#cache-and-freshness).

## Decision

[The checker](../../crates/accord/src/evidence.rs) already computes file
standing after examples, open cases and dependency checks, before evaluating
mutants. A survivor can expose a weak contract without changing standing.
The [receipt](../receipt-json.md) still needs the strength findings,
limits and review hashes. Use that existing boundary once.

```mermaid
flowchart LR
  Author --> Editor
  subgraph Page
    Editor -->|one source snapshot| Worker[Compiler worker]
    Worker <-->|queries and replies| Solvers[Z3 and cvc5 workers]
    Worker -->|standing when strength work begins| Editor
    Worker -->|complete receipt| Editor
  end
```

* The browser adapter observes the computed standing when eligible mutation
  work starts. Send one private worker notification with the standing alone.
  Use the existing eligibility decision. Skip the notification when there
  is no work. Rejection before checking still follows the existing error path.
* [The worker host](../../site/wasm/verify.js) forwards this notification
  without settling the check. Only the existing receipt message resolves
  it. Serializing an interim report would compute review facts twice and
  misrepresent pending work as unrun. Keep the CLI, local HTTP response,
  public Rust interface, JSON format, exit codes and execution gates unchanged.
* [The editor](../../site/playground.js) owns one active request. Reuse
  its controller identity and check that it is still live for every update,
  including errors and cleanup. Editing, switching examples, resetting or
  checking again invalidates the old request immediately, even for A→B→A.
  Shared source still requires an explicit check. No source leaves the
  browser and no remote retry follows a worker failure.
* Show the actual standing with a separate explanation of pending strength.
  For example, “Verified against the contract. Checking whether the contract
  catches mistakes…” A failed or incomplete file can also have eligible
  functions. Never infer success from counts. Reserve JSON, review details
  and challenge completion for the complete receipt. Surface surviving
  mutants and incomplete coverage even when standing is verified.
  Announce phase changes through the existing status region without moving
  focus or announcing every solver reply, following [WCAG 4.1.3](https://www.w3.org/WAI/WCAG22/Understanding/status-messages.html).

### Bound the work

Start strength automatically so warnings remain discoverable. Preserve
the [browser budget and controls](../../site/README.md#experimental-browser-verification)
and all per-query limits. A timeout or worker failure
before standing leaves the check unavailable. After standing, retain that
result for the current source, say why strength did not finish and expose
no receipt. Stop ends the workers. A new check starts fresh. A contradictory
standing or malformed message invalidates the result and fails the test.

Continue extends the same live request once. Starting a second check
would repeat the proofs and could give a different answer if a solver
hit its time limit. A separate automatic minute for strength could double
the worst wait and still miss the recursive example.

The page retains one active compiler worker, at most two solver workers
and the existing 1 MiB reply buffer plus its length word. One extra
notification per check needs no history or persistent storage. Worker
memory and CPU time on phones remain unmeasured. Reverting the notification
and its consumer together restores the single response path without migration.

## Alternatives and evidence

| Approach | Benefit | Cost or limit |
| --- | --- | --- |
| One run with early standing | Gives the first trustworthy result as soon as it exists | Requires a private message and explicit handling of interrupted strength. Saves no solver work by itself. |
| Strength only on request | Avoids background CPU cost | People can miss contract weaknesses. Prefer this if device tests show automatic checks are too costly. |
| Two independent checks | Reuses today's terminal response twice | Repeats verification and allows a timeout to change the second answer. |
| Concurrent browser solvers | Can shorten both phases | A pair ideally costs the slower time instead of the sum. Even perfect overlap saves at most half the pair's elapsed time. Measure memory, contention and answer stability first. |
| Persistent incremental checker | Could avoid work across edits | Must track dependencies, replay and limits, and recover from cancellation. It cannot help the first check of a shared program. |

### What transfers from other tools

* [Lean's snapshot tasks](https://lean-lang.org/doc/api/Lean/Language/Basic.html)
  support cancellation. A [report of outdated tactic state](https://github.com/leanprover/lean4/issues/14394)
  illustrates the user-visible risk. Test late delivery even after cancellation.
* [Microsoft's Boogie work](https://www.microsoft.com/en-us/research/publication/fine-grained-caching-verification-results/),
  [Meta's Infer](https://engineering.fb.com/2017/09/06/android/finding-inter-procedural-bugs-at-scale-with-infer-static-analyzer/)
  and [2026 work on KernelC](https://arxiv.org/abs/2606.08824) narrow
  recomputation using dependencies or semantic isolation. [Stryker's documented
  blind spots](https://raw.githubusercontent.com/stryker-mutator/stryker-js/master/docs/incremental.md)
  include changes outside watched files. For [#207](https://github.com/sequelcore/accord/issues/207)
  and [#189](https://github.com/sequelcore/accord/issues/189), start with
  exact query reuse. Require fresh-run equivalence before expanding its scope.
* [Google's study](https://research.google/pubs/practical-mutation-testing-at-scale-a-view-from-google/)
  and [engineering account](https://testing.googleblog.com/2021/04/mutation-testing.html)
  address cost and noisy findings through selective mutation in code review.
  Filtering Accord's sample would change reported coverage. [MutDafny](https://arxiv.org/abs/2511.15403)
  found real specification weaknesses. [Kaufman et al.](https://arxiv.org/abs/2607.08885)
  found that readers struggled to recognize incorrect generated assertions.
  Keep strength warnings visible. Neither study tests this interface.
* A [Dafny timeout report](https://github.com/dafny-lang/dafny/issues/6379)
  and [Dafny's resource guidance](https://dafny.org/latest/VerificationOptimization/VerificationOptimization)
  support measuring solver work separately from latency, consistent with
  [Accord's calibration](measurements/2026-11-29-resource-limits/README.md).
  Issue reports illustrate failure modes, not their prevalence.

## How to evaluate further optimizations

1. Complete #220's baseline in a separate measurement record. Freeze the
   release binary, solver builds, browser assets, program contents and
   hardware. Include all conformance programs and playground sources, with
   `find`, `wc`, collection equality and planted faults identified by content.
   Separate empty and warm ledgers, one-function edits, and cold and loaded
   browser assets. Record peak concurrency.
2. Trace parsing and type checking, obligation generation, solver startup,
   each solver, replay, examples, open search and mutation. For mutations,
   distinguish contract, safety and difference queries from the final
   classification. Record overlap instead of adding concurrent durations.
   Compare time to visible standing and to complete receipt, peak memory,
   CPU, cancellation and timeouts. Run at least five alternating baseline
   and candidate trials per condition outside profiling. Report medians,
   ranges and failures. Include a real phone before setting a mobile budget.
3. Require example 6 to show standing before the normal deadline and obtain
   a full matching receipt after Continue. Verify
   every early standing against the final one. Compare complete browser and
   native receipts on identical inputs. Check challenges, shared links,
   stale replies, stop, crashes, both timeout phases, surviving mutants and
   solver disagreement. Require zero false success states or stale updates.
4. Test paired solver execution separately. Consider solver libraries only
   if measured native startup dominates, and WebAssembly build changes only
   if loading or execution profiles justify them. Retain both solvers and
   the same conformance outcomes. No timing fields enter receipts.
