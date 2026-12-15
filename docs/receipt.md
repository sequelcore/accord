# Verification results

**Status: version 16, unstable until the first release.** `accord check <file or
folder>` produces a per-function terminal review view. Add `--json` for the
same facts as a structured record with stable diagnostic codes
([Receipt JSON](receipt-json.md)), and `--cross-check` to also run each
machine against what the solvers proved. Both report only checks actually
performed; neither records human approval.

## Break a contract

Save the [README example](../README.md#accord) as `successor.accord`.
Run `accord check successor.accord`. Accord proves the result and checks
that the addition stays within `i32`.

Replace only the line inside the braces with this expression.

```accord excerpt
    if n == 0 { 2 } else { n + 1 }
```

Check again. The example still passes for `4`. Look for `refuted` and
`n = 0` in the output. The function returns `2` where it promised `1`.

Restore `n + 1`, then remove `requires n < 100` and check again.
This time the result satisfies the equation, but the addition overflows
when `n = 2147483647`. Restore the precondition to prove both obligations.

## When an example passes but the proof is incomplete

From the repository root, check [a function with a weak helper
contract](../conformance/cases/call-weak-contract.accord).

```sh
accord check conformance/cases/call-weak-contract.accord
```

The example passes because `plus_one(4)` returns `5`. The proof uses
the contract of `successor`, which promises only `result > n`. For input
`4`, that promise also permits `6`. The caller needs exactly `5`.

Accord reports `weak callee` for `plus_one` and exits with code 3.
The counterexample shows a gap in the contract. In a copy of the file,
change `successor`'s guarantee to `ensures result == n + 1` and check
again. All four obligations now pass and the example still returns `5`.

## What each function shows

The view contains its signature, used enum variants, unchecked intent, and every
specification clause as written, including requires and declared freedoms.
It then shows every obligation, example run, open-case result, mutation result,
and an explicit list of what was not proved. A missing intent, absent examples,
no postcondition, or an analysis that did not run is explicit.

The signature and clauses describe the admitted domain and guarantees without
requiring the implementation body. Text describes row reachability as an
existential check, with a concrete input when proved, rather than printing the
row's implementation. JSON retains the source clause for precise diagnostics.
An overflow finding or surviving mutant can still contain the relevant operation
or change: those are evidence, not a complete body listing.

Intent is neither evidence nor approval. A contradictory intent does not refute
a contract; a function with only intent and no checked obligations or examples
is unverified. A declared freedom is not silently described as accepted by a
person. Determined means one permitted result outside declared freedoms; it does
not establish that the result is intended.

Above the view, text mode warns of each function whose `requires` clauses no
input satisfies together: `warning      f: no input satisfies all its
`requires` clauses`, then `The proof covers no calls. Check the requirements.`
Both solvers must find no input of the parameters' types; an unknown answer,
a disagreement or a missing solver gives no warning, and nothing is inferred
from examples. Like a [blocked](checking.md#blocked) outcome, it is withheld for a
function whose `unverified_specs` isn't empty. The warning asks the solvers
once more for each function with a `requires`, in text mode only. It changes
no standing, exit code, JSON receipt, build or run. A machine's members are not covered: an init's `requires` and
each event's admission are obligations of their own. The check covers the
`requires` clauses and the parameters' types, not a callee's contract.

## Exit code and streams

| Code | Meaning |
| --- | --- |
| 0 | Checked program is verified |
| 1 | Checked program failed: a refuted obligation or failed example |
| 3 | Checked program is incomplete or unverified |
| 2 | Usage error; usage text on stderr, no result |
| 4 | Source rejected, input unreadable, or solver unavailable; no proof standing |

In JSON mode a parsed check command always emits one result document on stdout,
including pre-check errors. Those errors have null standing and no definitions;
they are not failed proof attempts. In text mode pre-check errors go to stderr
with an ACC code. A crash, interrupted command, empty output, or unreadable JSON
must never be accepted as verified.

## Cache and freshness

The ledger in `.accord/` caches only `proved`, `refuted` and `weak_callee`
outcomes. The key holds the normalized script, whether the claim is
universal or existential, and the compiler and solver builds.

Accord makes a machine's `trace` and `not_inductive` outcomes again from the
solvers' answer and the exploration. For a `blocked` outcome, the ledger
caches the solvers' conclusion, and each check withholds it again while a
spec function it rests on isn't proved defined.

The same input can show that a row is
reachable in one table and that another table misses a case. A script holds a
callee's contract, never its body; an outcome resting on a replayed model, which
runs the body, is also keyed by every callee's body. An unreadable or nonmatching entry
is recomputed; undecided checks run again. Examples always execute. Deleting
the ledger costs time only.

Changing intent updates the report without invalidating proof evidence, since
prose has no checked semantics. A saved review needs a separate identity:
review_hash binds current intent, signature, enum inventory, clauses, locations,
examples, outcomes, witnesses, strength, and limits. Cache-use markers are
excluded so an unchanged review does not become different merely through reuse.
Compare the current review_hash before relying on an older packet; it records
no approval or acceptance and cannot validate a packet against source by itself.
Solver versions are not embedded in this receipt; the compiler components remain
trusted, and model opinions and assumption approvals are not stored.
