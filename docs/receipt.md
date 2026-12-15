# The receipt and review view

**Status: version 16, unstable until the first release.** `accord check <file or
folder>` produces a per-function terminal review view. Add `--json` for the
same facts as a structured record with stable diagnostic codes, and
`--cross-check` to also run each machine against what the solvers proved. Both report
only checks actually performed; neither records human approval.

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
from examples. Like a [blocked](#json-version-16) outcome, it is withheld for a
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

## JSON version 16

Object keys have no fixed order; arrays keep source order. This replaces receipt
version 15, in which a spec function was a `function` with no evidence, and so
unverified, there was no `unverified_specs`, and no obligation was blocked;
there is no legacy-format switch. `accord diff` retains its separately
versioned [comparison format](diff.md).

| Field | Meaning |
| --- | --- |
| `receipt` | Schema version, now 16 |
| `accord` | Compiler package version |
| `file` | Input path as passed to check |
| `status` | checked, rejected, or unavailable |
| `standing` | verified, failed, incomplete, unverified; null before a check exists |
| `definitions[]` | Each checked function or machine: functions in source order, then machines |
| `diagnostics[]` | Conditions requiring attention, pointing to canonical evidence |
| `native` | Only in the receipt `accord build --target native` writes beside an executable: below |

`native` records what a [native build](native.md) wrote and what it rests on:

| Field | Meaning |
| --- | --- |
| `executable` | The executable's file name |
| `ir` | The LLVM IR's file name, kept beside it |
| `clang` | The version of the clang that compiled and linked it, such as `20.1.8` |
| `equivalence` | `tested`: native code is tested against the interpreter, not proved equivalent to the program |
| `trusted` | `ir_generator` (including the loop for each `fold`), `clang` and `native_runtime`. A definition that uses `fold` also lists `fold_trusted` under `not_proved`. |

Each definition has these fields:

| Field | Meaning |
| --- | --- |
| `name`, `kind` | Name, and `function`, `spec_function` or `machine`; an imported package's is named after its package, as `review.name` |
| `file`, `line` | Source file within a folder, or null for a single file, and an imported package's after its package, as `review/review.accord`; 1-based declaration line |
| `signature` | Function name, labeled parameters, and result type, as `spec fn …` for a spec function; no body |
| `parameters[]` | Parameter name and structured type; a machine's are its state's fields |
| `result_type` | Structured result type; null for a machine |
| `types[]` | Used enums, each with name and source variants |
| `intent` | Unchecked declared purpose, or null |
| `specification[]` | Each source clause, with text and 1-based line; a machine's are its invariants; a spec function's end with its body as written, the definition its callers rely on |
| `support[]` | A machine's helper invariants, each with text and line: support for proving its invariants, not claims. Both are assumed and proved alike; empty for a function |
| `hash` | SHA-256 of normalized checked semantics; names and intent do not affect it |
| `review_hash` | SHA-256 of this definition's review facts, excluding cache-use markers |
| `standing` | The function's standing: verified only when every function it calls, directly or not, is verified too. A spec function claims only that it is defined for every input: it is verified when all its obligations are proved, including when it has none |
| `unverified_callees[]` | Functions it calls, directly or not, that aren't verified; its own proofs assume their contracts |
| `unverified_specs[]` | Spec functions it calls, directly or not, whose own obligations don't prove them defined for every input; its own proofs rest on their definitions. One whose own obligations are proved isn't listed, even when they are proved through one that is: the caller reaches that one too, and it is listed |
| `obligations[]` | Every proof obligation with its outcome |
| `examples[]` | Every declared example with its execution result |
| `openness` | Open-case search result and all declared freedoms; null if no ensures |
| `strength` | Mutation result; null when not run |
| `not_proved[]` | Limits, each with a stable kind and explanatory message |

An obligation carries `kind` (postcondition, coverage, row_reachability,
overflow: an arithmetic operation in code stays within its type, and a join
of texts within the most code points a text holds, precondition: a call meets its callee's `requires`, bounds: an
index is within its list, termination: a call a function makes to itself
makes its `decreases` measure smaller and keeps it non-negative,
stack_depth: a function whose calls to itself nest, because one isn't in tail
position, keeps its measure below 1000, so they nest no deeper, invariant: a machine's init or event leaves a state
that meets every invariant and helper invariant, or allowed), `polarity`
(existential for row reachability and allowed, otherwise universal), `clause`,
`line`, `key`, `reused`, and `outcome`. Its key hashes the exact normalized
SMT-LIB script. Outcomes are proved, refuted, undecided, unsupported,
weak_callee, not_inductive, or blocked.
Proved existential checks carry `witness`; refuted universal checks carry
`counterexample`; refuted existential checks carry `no_such_input: true`.
Undecided and unsupported outcomes carry a human explanation in `reason`.
A weak_callee outcome wasn't proved from the contracts of the functions it
calls, although the code may be right: its `counterexample` fails only when
each call in `calls[]` (the call as written, and the `value` the counterexample
gives it) takes a result its callee's contract allows and its body never gives.
Strengthening that contract can settle it; it makes standing incomplete, not
failed.
A blocked outcome is what the solvers alone concluded, a proof or a proof that
no input exists (`no_such_input`), withheld because its definition's
`unverified_specs` isn't empty: every script of a definition holds the
definition of each spec function it reaches, and one that isn't defined for
some input, or doesn't end, can make a contradiction follow. The policy is
conservative: every such conclusion of the definition is withheld, whether or
not its script needs the spec function, until each is proved defined. It
carries no other field, is neither proved nor refuted, has no finding of its
own (the definition's ACC0014 points at `unverified_specs`), and makes
standing incomplete, not failed. What the interpreter replays stands: a
counterexample, a witness, a machine's trace. The open-case search proves by
the same definitions, so for such a definition its finding none is `blocked`
too, never `determined`.

### Machines

A machine is one definition. Its obligations come in this order: for each init,
that some input is allowed (when it has a `requires`) and that the state it
gives meets every invariant and helper invariant, then its arithmetic and
decision tables; for each event, that it preserves every invariant and helper
invariant and that it is allowed in some state an init reaches, then its
arithmetic and decision tables, each assuming the invariants; then the
observers, as functions. They are checked as functions of the state, so the
solvers prove them inductively, and their counterexamples start in any state
that meets the invariants.

- An invariant or an arithmetic obligation is refuted only by a **trace**: a
  `trace[]` of steps, each with the `call` (`start()`, `set(to: 3)`), and the
  `state` it leaves as typed fields, or null for a step that doesn't end in a
  state, as one that overflows. The explorer finds the trace, shortest first,
  and the interpreter runs it again from its init before it is reported. An
  init that breaks an invariant is a trace of one step.
- Where the solvers refute such an obligation from a state and no trace
  reaches it, the outcome is `not_inductive`, with the `counterexample`: that
  state and the step's parameters, and `unenumerated`: the step's parameters
  whose values the explorer couldn't enumerate, in declaration order. It makes
  standing incomplete, not failed. With every parameter enumerated,
  `unenumerated` is empty and the diagnostic is ACC0015: a helper invariant can
  settle it. Otherwise no run tried the step, and the diagnostic is ACC0016: a
  `requires` that bounds each named parameter lets the explorer try it.
- An event is allowed in a reachable state when the explorer reaches one where
  its `requires` hold. The outcome is then proved, with the `exploration`'s
  `trace` ending in the event. It is refuted when both solvers prove that no
  state that meets the invariants allows it. Otherwise it is undecided.

The solvers decide every obligation first. The explorer then runs only to
answer what they leave open: a state that allows each event, and a run that
breaks each claim about a state they refuted from one no run may reach. It
stops as soon as each has its answer. With `--cross-check` it also looks for a
run that breaks each claim the solvers proved; one that does makes the claim
undecided.

An obligation that consulted the explorer carries `exploration`: `states`, the
number reached; `complete`, whether every state and every way to move from it
was visited with every parameter enumerated; `stopped`, why the search ended
(`answered`, every open question had a run; `exhausted`, no state was left;
`state_limit`; `call_limit`); `calls`, the calls its runs made; and `sampled`,
each parameter tried only on a few values, as `take(chunk)`. It is trusted, not
proved, and never an outcome. An init or event is explored only if each
parameter has finitely many known values: a `Bool`, an enum, or an integer whose
`requires` list its values or give it literal bounds spanning at most 1024
values. A `Bytes` parameter is tried on `[]`, `[10]`, `[0]` and `[255]`, and listed
in `sampled`. The search keeps at most 100,000 states, and its runs make at
most 2,000,000 calls between them.
An agent routes undecided checks as unresolved regardless of that prose;
ACC0003 does not promise that a timeout retry will succeed.

Examples carry `text`, `line`, and `run` (passed or failed), with `reason` when
failed. Passing an example proves no universal property.

### Typed witness values

Inputs in witnesses, counterexamples, open cases, and mutants (a machine's state fields and the parameters of the init or event) have a parameter
`name`, structured `type`, decoded `value`, exact `source` spelling, and `valid`.
A text's `source` is its Accord literal, with the escapes a literal uses:
`"say \"hi\"\n"`.
A counterexample through the runtime also names the value each runtime call
gave, after the parameters, by the call as written and its place among the
function's runtime calls: `read_byte() #2`. A `fold` is one of them, with the
`Fed<M>` it gives as its value.
Result values use the same shape without name. Types are:

- `{"kind":"bool"}`: value is a JSON Boolean.
- `{"kind":"integer","width":"i32"}`, `u8` or `i64`: value is an exact decimal string,
  avoiding loss in clients with floating-point JSON numbers.
- `{"kind":"text"}`: value is a JSON string without Accord quotes.
- `{"kind":"enum","name":"Light"}`: value is a variant name; declared variants
  are in the definition's types inventory. A variant with fields is an object
  instead, `{"variant":"Below","fields":{"limit":"5"}}`, each field decoded.
- `{"kind":"record","name":"Gauge"}`: value is an object of the record's
  fields by name, each decoded.
- `{"kind":"list","element":{"kind":"text"}}`: value is a JSON array of
  decoded element values, including an empty array.
- `{"kind":"bytes"}`: value is a JSON array of the bytes as exact decimal
  strings, including an empty array.
- `{"kind":"map","key":{"kind":"text"},"value":{"kind":"integer","width":"i64"}}`:
  value is a JSON array of `[key, value]` pairs, each decoded, in the
  built-in order of the keys.
- `{"kind":"set","element":{"kind":"text"}}`: value is a JSON array of
  decoded values in the built-in order.
- `{"kind":"runtime","name":"Chunks"}`: a `runtime type`, whose values only
  the runtime makes; no witness holds one.

Consumers can act on decoded data without parsing Accord prose or literals.
`source` supports reproducing a case; it is not the decoded value. If a manually
constructed report cannot be decoded, valid is false and value is null; never
accept that record as usable witness evidence. Normal compiler-produced witnesses
have been replayed by the interpreter before they are reported.

### Open cases and freedoms

`openness` is one of these shapes:

- `{"determined":true,"free":[...]}`: no ambiguity found outside freedoms.
- `{"open":{"inputs":[...],"results":[..., ...],"implementation":...},"free":[...]}`:
  one admitted input and two permitted results, plus the implementation's result.
- `{"undecided":"explanation","free":[...]}`: the search did not settle.
- `{"blocked":true,"free":[...]}`: the search found no ambiguity, but that is
  withheld, as a blocked obligation is, because the definition's
  `unverified_specs` isn't empty. It is reported through `unverified_specs`
  and ACC0014, not as `openness_undecided` or ACC0010.

Every free entry is an exact `open when` clause. Open cases, undecided searches
and blocked ones make standing incomplete. No ensures means null, not determined. A domain enum
variant named Unknown is unrelated to an undecided solver outcome.

### Mutation and unproved claims

`strength` contains `tried`, `caught`, `rejected`, `equivalent`, `undecided`,
`not_tried`, and `survivors[]`. Each survivor has `change`, typed `inputs`,
`original`, and `mutant`. At most 64 mutants are tried per function. A mutant
is judged as its proof would be, each call it makes, to itself included,
through the callee's contract; a counterexample is replayed the same way. A
caught mutant breaks the contract. A rejected one breaks another obligation (a
call's `requires`, termination, a value's range, an index), so the compiler
refuses it whatever the contract says; the text view shows the count only when
it isn't zero. Equivalent mutants are proved to behave the same on admitted
inputs. A survivor changes behavior while meeting the contract; it warns about
contract strength but does not change standing.

Mutation requires ensures, enabled mutation analysis, and proved original
obligations. An invalid or unresolved baseline is not a basis for a contract-
strength claim. Null means not run, not a perfect score. Even no survivors means
only the finite reported mutation sample was checked.

`not_proved` always identifies intent alignment, surrounding-system integration,
and trusted compiler components as outside this proof. It also lists applicable
limits such as excluded inputs, absent examples, missing postconditions,
refuted/undecided/unsupported obligations, obligations blocked by a weak callee
contract, unverified callees, spec functions not proved defined
(`unverified_spec`), the assumptions about lists (their greatest
length and `count`'s axioms) and about texts (their greatest length, where
a proof takes one), calls to the runtime (`runtime_trusted`) and the rule a
`fold` rests on, that the state it gives meets the machine's invariants
(`fold_trusted`), failed examples, open cases, declared
freedoms, unrun or incomplete mutation analysis, and surviving mutants. These
are scope statements, not additional solver proofs or approvals.

A spec function has no examples, `ensures` or mutants: it is a definition, not
a contract. Its `not_proved` lists none of them missing, and its text view
shows instead whether it is `defined` for every input, with how many of its
obligations were proved, saying so when it has none. In their place it lists
`spec_unfolding`: a caller's proof knows it by one step of its definition at
each call, so a fact about it that needs induction isn't proved.

## Stable diagnostics

Every diagnostic has `code`, `action`, `authority: compiler`, severity, source
location, and an `evidence` JSON pointer. Checked findings also name the function
and definition hash. Follow the pointer into the same result for the exact
clause, typed witness, counts, or reason; there is no second evidence ledger.
Pre-check errors instead have a message and null evidence; line is null when
there is no source location. Lines are 1-based; columns are not invented.

| Code | Condition | Action |
| --- | --- | --- |
| ACC0001 | Source rejected before obligations | repair_source |
| ACC0002 | Obligation refuted | inspect_counterexample |
| ACC0003 | Obligation undecided, including disagreement or rejected replay | inspect_solver |
| ACC0004 | Obligation unsupported | report_unsupported |
| ACC0005 | Example failed | inspect_example |
| ACC0006 | Undeclared open case | review_specification |
| ACC0007 | Non-equivalent mutant survives | review_specification |
| ACC0008 | Mutants undecided or untried | inspect_strength_limits |
| ACC0009 | Required solver unavailable | repair_environment |
| ACC0010 | Open-case search undecided | inspect_solver |
| ACC0011 | Input cannot be read | repair_environment |
| ACC0012 | No checked evidence for a function or program | add_checks |
| ACC0013 | Obligation not proved because a callee's contract allows results its body never gives | strengthen_callee_contract |
| ACC0014 | A function calls one that isn't verified, or a spec function not proved defined; the evidence is `unverified_callees` or `unverified_specs` | verify_callee |
| ACC0015 | A machine's obligation fails from a state no run from an init was found to reach | add_helper_invariant |
| ACC0016 | A machine's obligation isn't proved, and no run tried its step, because the step has a parameter the explorer can't enumerate | bound_parameter |
| ACC0017 | No clang found, or one outside the LLVM versions native code is tested with | repair_environment |
| ACC0018 | The build target doesn't build a construct the program uses yet | report_unsupported |

Numbers identify conditions, never source lines, hashes, or particular solvers.
They are never reassigned. Prose may change. ACC0004 supports the public Outcome
state; the current source checker rejects unsupported constructs before producing
such an obligation. Its projection is tested, not advertised as a supported
language construct. Surviving-mutant and incomplete-mutation findings are warnings;
other findings require attention but do not redefine proof standing as failed.

A routing hint is not authority to weaken a specification, accept a freedom,
approve intent, or retry until a proof passes. Agents must require status checked
and standing verified, inspect warnings and limits, and reject unknown schema
versions or unknown codes before automatic acceptance. Empty diagnostics alone
is not proof of anything. Human acceptance remains a separate decision.

## Cache and freshness

The ledger in `.accord/` caches only proved, refuted and weak_callee outcomes
(a machine's trace and not_inductive outcomes are made again from the solvers'
answer and the exploration, and a blocked one is the solvers' conclusion it
caches, withheld again by each check while a spec function it rests on isn't
proved defined),
keyed by the normalized script, whether the claim is universal or existential,
and the compiler and solver builds. The same input can show that a row is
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
