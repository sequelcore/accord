# Verification results

**Status: version 19, unstable until the first release.** `accord check`
shows failed definitions first, then incomplete and unverified ones,
then those with `no_postcondition`. Refutations and failed examples
come before unresolved obligations, with source locations and counterexamples.
Diagnostics and warnings follow. The last line gives the program's standing,
the number of verified definitions, proof and example totals and ledger reuse.

```text
accord check <file or folder> [--verbose | --json] [--cross-check] [--jobs N]
```

Use `--verbose` to review every definition in source order, including
verified ones. Use [`--json`](receipt-json.md) for a structured receipt
with stable diagnostic codes. Choose at most one format. Add `--cross-check`
to also run each machine against what the solvers proved. The format changes
neither standing nor exit code. No receipt records human approval.

See [what Accord can prove](checking.md#what-accord-can-prove) to tell
which questions a check, a contract comparison or a test can answer.

## Limit concurrent checks

Use `accord check app --jobs 2` to let this check run up to two solver
queries at once. Set `ACCORD_JOBS` to apply a limit across invocations.
Both take a positive integer. The flag takes precedence.

Native processes sharing the same user profile compete for one slot per
available logical CPU. Each active Z3 or cvc5 query takes one slot. With
one slot they take turns. A higher jobs setting cannot raise this ceiling.
Waiting for a slot uses none of the query's time budget. Idle workers can
still hold memory. Separate OS accounts have separate budgets.

Native checks need a writable directory with file locking at
`%LOCALAPPDATA%\accord\slots` on Windows or `~/.cache/accord/slots`
on Linux and macOS. If Accord cannot initialize it, check the profile
path and its permissions. Changing the ledger location does not move it.

## Generic proofs

Accord checks a generic function once. Each type parameter denotes a fresh
nonempty sort, a set of values whose representation the solvers cannot
inspect. For `Ord`, the solvers assume a strict total order agreeing with
equality. This relies on the compiler's built-in comparisons. The order
tests check the primitive comparisons and how records and enums combine
them. Z3 proves the text laws. cvc5 doesn't settle text transitivity or
totality within its limits, so those two laws have no second proof: the
receipt lists them under the definition's `trusted_axioms`, with
`assurance` `z3_only`, and adds the `order_axioms` limit
([receipt JSON](receipt-json.md#trusted-operations-and-axioms)).

A concrete input can disprove a universal claim. Accord tries small inputs
at concrete types, starting with `i64` and `Bool`, and reports the
substitution only when the interpreter reproduces the failure. An
unsuccessful search leaves the claim undecided. A row reachable with two
distinct Boolean values may be unreachable for a one-variant enum. A
witness for one substitution cannot establish generic reachability,
openness or mutant survival.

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

The full review contains the signature, used enum variants, unchecked intent,
and every specification clause as written, including `requires` and declared freedoms.
It then shows every obligation, example run, open-case result, mutation result,
and an explicit list of what was not proved. A missing intent, absent examples,
no postcondition, or an analysis that did not run is explicit. A `trusted`
line names each runtime operation the function reaches, with its declared
type and effects, whether its own code calls it, and what each call is
trusted for, then each order law only one solver proves; JSON gives the same
as `runtime_dependencies` and `trusted_axioms`.

For a dependency with [`process`](effects.md#effects), the trust boundary
ends at launch. A child runs outside Accord's effect restrictions and may
read or write files and launch further programs.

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

An ordinary function with a proved `ensures` and all checks passing is
`verified`. If only safety obligations or examples passed and the function
has no `ensures`, its standing is `no_postcondition`. With neither obligations
nor examples, it remains `unverified`. See [standing](concepts.md#standing)
for how callers and whole programs combine these results.

Both text and JSON warn of each function whose `requires` clauses no
input satisfies together (ACC0019). The text warning includes `The proof covers no calls. Check the requirements.`
Both solvers must find no input of the parameters' types; an unknown answer,
a disagreement or a missing solver gives no warning, and nothing is inferred
from examples. Like a [blocked](checking.md#blocked) outcome, it is withheld for a
function whose `unverified_specs` isn't empty. The checker tries
concrete inputs first and asks the solvers if none of them meets every
`requires`. The warning changes no standing, exit code, build or run.
A machine's members are not covered: an init's `requires` and
each event's admission are obligations of their own. The check covers the
`requires` clauses and the parameters' types, not a callee's contract.

Accord also warns (ACC0020) of an `ensures` with an `implies` whose left side no
admitted input meets, with the clause and its line:
``warning      f: no input satisfies the left side of an `implies` ``. That
part of the clause promises nothing. The question is asked for each
`implies` that stands at the top of the clause, beside an `and` or to the
right of another `implies`, unless its left side reads `result`. Z3 is asked
first, and cvc5 only where Z3 finds no input. Each has a fiftieth of its
usual resource limit, so a hard question gives no warning and no long wait.
A function already warned of for its `requires` isn't named again.
[Contracts that say less than they read](misreadings.md) lists the gaps no
warning covers.

## What a verified result relies on

Version 19 of the [JSON receipt](receipt-json.md) does not give a complete
list of a definition's dependencies. In particular, empty
`unverified_callees` and `unverified_specs` arrays say that none failed the
verification requirement. They do not say that the proof used no other
definitions.

The table uses paths relative to each entry in `definitions`, except for
the top-level `accord` and `native` fields. For a limit, a tool can match
`not_proved[].kind` directly. Its `message` is prose. The proposals in the
last column are possible additions, **not fields in version 19**.

| What the proof or build relies on | What a tool can read today | Gap and proposed treatment |
| --- | --- | --- |
| Contracts assumed at calls | `unverified_callees` names unverified dependencies. A reported callee has its own `specification`. | Verified edges are missing. Record the contracts assumed by each caller, with names and definition hashes, including callees outside the reported file. |
| Spec functions | `unverified_specs` names unresolved dependencies. A reported spec function has its body in `specification` and the `spec_unfolding` limit explains one-step unfolding. | Record the spec definitions available to each proof by name and hash. Their presence alone cannot tell us which facts the solvers used. |
| Runtime operations | `runtime_dependencies` lists each operation a definition calls, directly or not, with its declared result type and effects and what it is trusted for: that it returns, touches only its declared effects and gives a valid value of its type. `runtime_trusted` says so in prose. | Link each operation to the obligations whose scripts hold its calls. |
| Order laws | `trusted_axioms` lists, for each `Ord` parameter, the built-in order laws only Z3 proves, and `order_axioms` says so in prose. | The compiler's tests establish them with the pinned solvers, not each check. Record the solver builds behind them. |
| State passed through a fold | `fold_trusted` describes the assumed machine invariants or step requirements in prose. | Identify the fold kind and link the machine or step and the clauses carried between iterations. |
| Machine invariants | `specification` lists invariants and `support` lists helper invariants with lines and text. `obligations` reports the checks. | These are checked inductive premises. For a per-obligation account, link each step to the clauses assumed before it. An initial state has no prior state to assume. |
| Type and length bounds | `parameters` and `result_type` give types. The limits `list_assumptions`, `text_assumptions` and `decimal_assumptions` describe particular bounds and axioms. | Integer ranges follow from the declared widths. Record the actual bound and axiom identifiers used in each query, since the limits are not an inventory of generated assumptions. |
| Solvers | `trusted_components` mentions solvers collectively. | Record solver names and builds, including those behind ledger hits. An obligation key alone cannot identify them. |
| Compiler and interpreter | `accord` gives the package version. `trusted_components` names the parser, obligation generator and interpreter in prose. | Record the compiler build and a versioned list of trusted components, including type checking, normalization, solver encoding and ledger reuse. |
| Native translation and execution | A native build adds `native.trusted`, `native.clang` and `native.equivalence`. | These describe a tested translation. Keep that evidence separate from source verification. A check alone makes no claim about a binary. |

## Exit code and streams

| Code | Meaning |
| --- | --- |
| 0 | All checks passed (`verified` or `no_postcondition`) |
| 1 | Checked program failed: a refuted obligation or failed example |
| 3 | Checked program is incomplete or unverified |
| 2 | Usage error; usage text on stderr, no result |
| 4 | Source rejected, input unreadable, or solver unavailable; no proof standing |
| 101 | Compiler fault: a bug in Accord, not in the program; no result |

Exit 0 means the checks passed. Requiring a postcondition for every helper
would reject programs that rely only on its type. `build` and `run` still
require every obligation to be proved and every example to pass. A proof
over an empty domain can be valid, so review the warnings even on exit 0.
No warning does not establish that a requirement or condition is reachable.

In JSON mode a parsed check command always emits one result document on stdout,
including pre-check errors. Those errors have null standing and no definitions;
they are not failed proof attempts. In text mode pre-check errors go to stderr
with an ACC code. A crash, interrupted command, empty output, or unreadable JSON
must never be accepted as verified.

## Phase timings

Set `ACCORD_PROFILE=1` to print elapsed milliseconds on standard error.
`check`, `build` and `run` time opening the proof ledger, parsing and type
checking, and break out verification into normalization, obligation
generation, decisions, examples and openness. `check` and `build` also time
mutation, and `run` times the program itself. The `example executions` count
shows how many function examples the interpreter ran. Both output modes time
empty-domain and idle-ensures warnings separately.
Builds time code generation after verification. Native builds also time the
clang compile and link step.

## Cache and freshness

The reuse count groups ledger hits by the outcome shown on this check.
For example, `4 reused from the ledger (3 blocked, 1 refuted)` counts
zero proofs. A blocked line marked `[ledger result withheld]` means
Accord read a conclusion but could not use it as evidence.

The `check`, `run`, `serve` and `build` commands share a cache across
projects and worktrees for the same OS user. Windows uses
`%LOCALAPPDATA%\accord\cache`. Linux and macOS
use `$XDG_CACHE_HOME/accord` or `~/.cache/accord`. To isolate a project,
set `ACCORD_LEDGER_DIR` to an absolute local directory you control. A
relative path or unavailable cache disables disk reuse. Keep this directory
private because cached evidence can include input values. Each cache
namespace (`evidence/`, `manifests/` and `examples/`) targets 1 GiB, for
3 GiB in total. Accord evicts older entries after writes to each of the
256 shards per namespace, targeting 4 MiB per shard. Set `ACCORD_LEDGER=0`
to disable all three caches. Changing the cache directory does not change
the solver budget.

For units whose obligations are all `proved`, Accord also stores an
authenticated manifest under `manifests/`. Its key binds the compiler and
solver builds, the [structural identity](receipt-json.md#definition-identity) of the
unit and the source names, lines and clause text used to restore the
receipt. It also binds which functions and types the contracts of its
callees share, even when two declarations are identical.
Editing an ordinary callee's body preserves the caller's manifest
when the contract and the caller's SMT declarations stay the same. For
example, a new call to a spec function can add its definition to the
caller's script. For a `fold` with `until`, the key also tracks whether
the step or a helper in the stop condition can reach a runtime operation.
Two calls with the same arguments can then give different results.
A manifest containing a replayed witness also binds all
bodies the replay can run. Moving a clause can miss the manifest
even when the per-query ledger still has the proof. A hit skips building
SMT scripts for those obligations. Accord still recomputes standing,
withholding and execution permission. Set `ACCORD_MANIFEST=0` to
bypass manifest reads and writes (`--cross-check` also bypasses them).

Accord stores authenticated passes for pure function examples under
`examples/`. The key binds the compiler binary, interpreter, checked
arguments and expected result, and the complete implementation the example
can run. This includes preconditions, every reachable callee body and
the types they use. A solver upgrade alone leaves these passes current.
Failed examples and machine examples always run. A missing or invalid
entry makes Accord run the example again. Set `ACCORD_EXAMPLE_CACHE=0`
to bypass example reads and writes. `--cross-check` also bypasses them.
The receipt lists examples in source order and counts only reused
obligations in its ledger total.

On Linux and macOS, Accord skips disk reuse if the cache or key directory
is writable by the group or other users. If an older installation created
such a directory, verify that you own it and remove group and other write
access before checking again.

For solver queries, the ledger caches only `proved`, `refuted` and `weak_callee`
outcomes. The key holds the normalized script, whether the claim is
universal or existential, and the compiler and solver builds.

The editor identifies the running compiler at startup. Each new check
compares the solver files by content before reusing workers or answers.
Replacing a solver while preserving its size and modification time still
invalidates reuse. A wrapper that changes its behavior without changing
its own bytes, or a tool replaced during a check, is outside this guarantee.

Accord makes a machine's `trace` and `not_inductive` outcomes again from the
solvers' answer and the exploration. For a `blocked` outcome, the ledger
caches the solvers' conclusion, and each check withholds it again while a
spec function it rests on isn't proved defined.

The same input can show that a row is
reachable in one table and that another table misses a case. A script holds a
callee's contract, never its body; an outcome resting on a replayed model, which
runs the body, is also keyed by every callee's body, and one about the `until`
of a `fold` by that whole `fold`. An unreadable or nonmatching entry
is recomputed; undecided checks run again. Deleting
the ledger costs time only.

Changing intent updates the report without invalidating proof evidence, since
prose has no checked semantics. A saved review needs a separate identity:
review_hash binds current intent, signature, enum inventory, the values that
variants are given outside Accord, clauses, locations,
examples, outcomes, witnesses, strength, and limits. Cache-use markers are
excluded so an unchanged review does not become different merely through reuse.
Compare the current review_hash before relying on an older packet; it records
no approval or acceptance and cannot validate a packet against source by itself.
Solver versions are not embedded in this receipt; the compiler components remain
trusted, and model opinions and assumption approvals are not stored.
