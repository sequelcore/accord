# Receipt JSON

**Status: version 19, unstable until the first release.** `accord check
--json` writes one JSON document on stdout. [Verification results](receipt.md)
explains the terminal view and the exit codes.

Object keys have no fixed order; arrays keep source order. There is no
legacy-format switch ([changes from version 18](#changes-from-version-18)).
`accord diff` retains its separately versioned
[comparison format](diff.md).

## Top-level fields

| Field | Meaning |
| --- | --- |
| `receipt` | Schema version, now 19 |
| `accord` | Compiler package version |
| `file` | Input path as passed to check |
| `status` | checked, rejected, or unavailable |
| `standing` | [Program standing](concepts.md#standing) can be `verified`, `no_postcondition`, `failed`, `incomplete` or `unverified`. Null before a check exists |
| `definitions[]` | Each checked function or machine: functions in source order, then machines |
| `diagnostics[]` | Conditions requiring attention, pointing to canonical evidence |
| `native` | Only in the receipt `accord build --target native` writes beside an executable: below |

## Native builds

`native` records what a [native build](native.md) wrote and what it rests on:

| Field | Meaning |
| --- | --- |
| `executable` | The executable's file name |
| `ir` | The LLVM IR's file name, kept beside it |
| `clang` | The version of the clang that compiled and linked it, such as `20.1.8` |
| `equivalence` | `tested`: native code is tested against the interpreter, not proved equivalent to the program |
| `trusted` | `ir_generator` (including the loop for each `fold`), `clang` and `native_runtime`. A definition that uses `fold` also lists `fold_trusted` under `not_proved`. |

## Definitions

Each definition has these fields:

| Field | Meaning |
| --- | --- |
| `name`, `kind` | Name, and `function`, `spec_function` or `machine`; an imported package's is named after its package, as `review.name` |
| `file`, `line` | Source file within a folder, or null for a single file, and an imported package's after its package, as `review/review.accord`; 1-based declaration line |
| `scope` | `{"kind":"concrete"}` or `{"kind":"parametric","parameters":[{"name":"K","bound":"Ord"},{"name":"V","bound":null}]}`. Parameters keep declaration order. Each bound is `"Eq"`, `"Ord"` or null. |
| `signature` | Function name, labeled parameters, and result type, as `spec fn …` for a spec function; no body |
| `parameters[]` | Parameter name and structured type; a machine's are its state's fields |
| `result_type` | Structured result type; null for a machine |
| `types[]` | Used enums, each with name and source variants; for functions, includes enums referenced anywhere in the typed tree (such as unused type arguments) |
| `intent` | Unchecked declared purpose, or null |
| `specification[]` | Each source clause, with text and 1-based line; a machine's are its invariants; a spec function's end with its body as written, the definition its callers rely on |
| `support[]` | A machine's helper invariants, each with text and line: support for proving its invariants, not claims. Both are assumed and proved alike; empty for a function |
| `hash` | SHA-256 of the [normalized checked structure](#definition-identity) |
| `review_hash` | SHA-256 of this definition's review facts, excluding cache-use markers. It also covers each value a variant in `types[]` is [given outside Accord](types.md#records-enums-and-match) that isn't its default; the receipt doesn't list those values |
| `standing` | An ordinary function that passes with evidence but no `ensures` has standing `no_postcondition`. A verified function must have a proved postcondition and all its callees must pass. A spec function claims only that it is defined for every input: it is verified when all its obligations are proved, including when it has none |
| `unverified_callees[]` | Functions it calls, directly or not, that did not pass. A `no_postcondition` callee contributes no result guarantee beyond its type and is absent here |
| `unverified_specs[]` | Spec functions it calls, directly or not, whose own obligations don't prove them defined for every input; its own proofs rest on their definitions. One whose own obligations are proved isn't listed, even when they are proved through one that is: the caller reaches that one too, and it is listed |
| `runtime_dependencies[]` | Each runtime operation it calls, directly or not, and what the call is trusted for ([below](#trusted-operations-and-axioms)) |
| `trusted_axioms[]` | Each law its proofs assume that the solvers haven't both proved ([below](#trusted-operations-and-axioms)) |
| `obligations[]` | Every proof obligation with its outcome |
| `examples[]` | Every declared example with its execution result |
| `openness` | Open-case search result and all declared freedoms; null if no ensures, or for a provider's operation |
| `strength` | Mutation result; null when not run |
| `not_proved[]` | Limits, each with a stable kind and explanatory message |

### Definition identity

Accord hashes the typed tree before translating it to solver terms. It
includes every evaluated expression, even the initializer of an unused
`let` and the value tested by a one-arm `match`. It also records which
binding each use reads, integer widths, effects, contracts, invariants
and the ordered shapes of records and enums. Public field names and
variant values, and explicit overrides of default variant values, count
as part of the representation. Local names, intent and layout do not.

Calls link to the callee's contract. A `spec fn` contributes its body
through every level of calls, and a `fold` over a machine hashes that
machine's member bodies (a step `fold` links only to the step function's
contract). Changing ordinary code alone preserves a caller's hash unless
it changes how the caller must number evaluations that can reach the
runtime. The [manifest](receipt.md#cache-and-freshness) also tracks the
declarations those bodies add to the script and, for witnesses, the
bodies replay can run.

The switch to structural hashing replaces earlier definition hashes.
Recheck both revisions with the same compiler before comparing hashes.
The field is still a hexadecimal SHA-256 digest.

## Trusted operations and axioms

`runtime_dependencies[]` lists each [runtime operation](effects.md#runtime-declarations)
a definition calls: those its own code calls first, then those only a
function it calls reaches, each once. An operation of a
[capability](effects.md#capabilities-and-providers) is listed too, as
`Clock.now_ms`, with its capability in `effects`; no provider is named. A `fold` isn't listed here; its rule is
the `fold_trusted` limit.

| Field | Meaning |
| --- | --- |
| `name` | The operation, as declared |
| `reach` | `direct` when the definition's own code calls it, `transitive` when only a function it calls does |
| `result_type` | Its declared result type, structured as [witness types](#typed-witness-values) are |
| `effects[]` | Its declared effects, as written |
| `assumptions[]` | What each call is trusted for, never proved: `returns`, it gives a value rather than running forever; `respects_effects`, it touches only its declared effects; `valid_values`, it gives a valid value of its result type. Always all three |

A caller's proofs know nothing else of a runtime operation: no `ensures` is
assumed of it, so its proofs hold of every value of its result type, and a
replacement that gives other valid values is held to the same obligations.
Of a capability's operation they know its `ensures`, which each provider
proves in its own entry, named as `Ticking.now_ms`.

`trusted_axioms[]` lists the laws a definition's proofs assume and only one
solver proves. A parametric definition's proofs assume that `<` is a strict
total order on each `Ord` parameter, which every substitution must meet. Z3
proves every law of every built-in order, and the step from fields to a
record's or enum's order; cvc5 proves all but two. Each of those two is one
entry for each `Ord` parameter:

| Field | Meaning |
| --- | --- |
| `kind` | `order_law` |
| `parameter` | The `Ord` parameter whose proofs assume it |
| `law` | `transitive` or `total` |
| `statement` | The law as Accord writes it, as `(x < y and y < z) implies x < z` |
| `type` | The built-in type whose order has it, now `{"kind":"text"}` |
| `assurance` | `z3_only`: Z3 proves it and cvc5 doesn't settle it within its limits |

The compiler's tests establish each entry against the pinned solvers; a
check doesn't decide them again. A definition with an entry also lists the
`order_axioms` limit. A concrete definition, or one with only `Eq` bounds,
has none.

## Obligations

`reused: true` means the solver result came from the [ledger](receipt.md#cache-and-freshness).
Count a reused proof only when `outcome` is also `proved`. A `blocked`
result was withheld even if the ledger supplied it.

An obligation carries `kind`, `polarity`, `clause`, `line`, `key`, `reused`,
and `outcome`. Its key hashes the exact normalized SMT-LIB script.

A [generic refutation](receipt.md#generic-proofs) replayed on concrete
types carries `stand_in`, for example `{"K":"i64","V":"Bool"}`. It maps
every parameter to its concrete type. The counterexample values use these
concrete types. A proof with parametric scope covers every allowed substitution.

| `kind` | What must hold |
| --- | --- |
| `postcondition` | The function's `ensures` |
| `coverage` | A decision table has a row for every input |
| `row_reachability` | A row is reachable |
| `overflow` | An arithmetic operation in code stays within its type, and a join of texts within the most code points a text holds |
| `precondition` | A call meets its callee's `requires` |
| `bounds` | An index is within its list |
| `termination` | A call a function makes to itself makes its `decreases` measure smaller and keeps it non-negative |
| `stack_depth` | A function whose calls to itself nest, because one isn't in tail position, keeps its measure below 1000, so they nest no deeper |
| `invariant` | A machine's init or event leaves a state that meets every invariant and helper invariant |
| `allowed` | See [machines](#machines) |

`polarity` is existential for row reachability and allowed, otherwise
universal.

| `outcome` | Carries |
| --- | --- |
| `proved` | `witness`, for an existential check |
| `refuted` | `counterexample` for a universal check; `no_such_input: true` for an existential one |
| `undecided`, `unsupported` | A human explanation in `reason` |
| `weak_callee` | `counterexample` and `calls[]` (below) |
| `not_inductive` | See [machines](#machines) |
| `blocked` | No other field (below) |

**`weak_callee`.** The obligation wasn't proved from the contracts of the
functions it calls, although the code may be right. Its `counterexample`
fails only when each call in `calls[]` (the call as written, and the `value`
the counterexample gives it) takes a result its callee's contract allows and
its body never gives. Strengthening that contract can settle it; it makes
standing incomplete, not failed. For an obligation in the `until` of a
`fold`, `calls[]` also names the step, with a state its contract allows and
[no run the check tried reaches](effects.md#what-a-proof-knows-in-until).

**`blocked`.** What the solvers alone concluded, a proof or a proof that no
input exists (`no_such_input`), withheld because its definition's
`unverified_specs` isn't empty. It carries no other field, is neither proved
nor refuted, and makes standing incomplete, not failed. It has no finding of
its own: the definition's ACC0014 points at `unverified_specs`.
[How a check works](checking.md#blocked) explains why Accord blocks a
conclusion, and [open cases](#open-cases-and-freedoms) how a blocked search
appears.


## Machines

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

The solvers check claims about machine states first. The explorer looks
for a run that breaks a claim the solvers refuted from a potentially
unreachable state. It also looks for a state that allows each event.
Only events still missing a confirmed run need a solver query about
whether any state allows them. With `--cross-check` the explorer also
looks for a run that breaks each claim the solvers proved. Finding one
makes the claim undecided.

An obligation that consulted the explorer carries `exploration`. It is
trusted, not proved, and never an outcome.

| Field | Meaning |
| --- | --- |
| `states` | The number of states reached |
| `complete` | Whether every state and every way to move from it was visited with every parameter enumerated |
| `stopped` | Why the search ended: `answered`, every open question had a run; `exhausted`, no state was left; `state_limit`; `call_limit` |
| `calls` | The calls its runs made |
| `sampled` | Each parameter tried only on a few values, as `take(chunk)` |

Limits of exploration:

- An init or event is explored only if each parameter has finitely many
  known values: a `Bool`, an enum, or an integer whose `requires` list its
  values or give it literal bounds spanning at most 1024 values.
- A `Bytes` parameter is tried on `[]`, `[10]`, `[0]` and `[255]`, and
  listed in `sampled`.
- Above 2,000,000 combinations for an init or event, `complete` is false.
  For example, three parameters with 201 values each give 8,120,601
  combinations. After exploring smaller sets, the explorer tries up to 27
  combinations of first, last and middle values. It can also try arguments
  from solver answers, including queries restricted to at most 256 reached
  states. Only a replay from an init establishes reachability. If an event
  remains undecided after sampling, `reason` reports the parameters, the
  size of their product and how many combinations were tried.
- The search keeps at most 100,000 states, and its runs make at most
  2,000,000 calls between them.

## Examples

Examples carry `text`, `line`, and `run` (passed or failed), with `reason` when
failed. Passing an example proves no universal property.

## Typed witness values

Inputs in witnesses, counterexamples, open cases, and mutants (a machine's state fields and the parameters of the init or event) have a parameter
`name`, structured `type`, decoded `value`, exact `source` spelling, and `valid`.
A text's `source` is its Accord literal, with the escapes a literal uses:
`"say \"hi\"\n"`.
A counterexample through the runtime also names the value each runtime call
gave, after the parameters, by the call as written and its place among the
function's runtime calls: `read_byte() #2`. A `fold` is one of them, with the
`Fed<M>` it gives as its value. A counterexample in the `until` of a `fold`
ends instead with the item that every step of its run takes, named
`every item of` or `every chunk of` and the `fold` as written.
Result values use the same shape without name. Types are:

- `{"kind":"parameter","name":"K"}` refers to a parameter in `scope`.
  Applied enum and record names include their arguments, as in `Maybe<V>`.
- `{"kind":"bool"}`: value is a JSON Boolean.
- `{"kind":"integer","width":"i32"}`, `u8` or `i64`: value is an exact decimal string,
  avoiding loss in clients with floating-point JSON numbers.
- `{"kind":"rat"}` has a reduced numerator and denominator as decimal strings,
  for example `{"num":"-1","den":"3"}`. See [exact rationals](types.md#exact-rationals).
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
  the runtime makes. In a counterexample, value is the name the solver gave
  one, which only tells it from others; no program can write it.

Consumers can act on decoded data without parsing Accord prose or literals.
`source` supports reproducing a case; it is not the decoded value. If a manually
constructed report cannot be decoded, valid is false and value is null; never
accept that record as usable witness evidence. Normal compiler-produced witnesses
have been replayed by the interpreter before they are reported.

## Open cases and freedoms

`openness` is one of these shapes:

- `{"determined":true,"free":[...]}`: no ambiguity found outside freedoms.
- `{"open":{"inputs":[...],"results":[..., ...],"implementation":...},"free":[...]}`:
  one admitted input and two permitted results, plus the implementation's result.
- `{"undecided":"explanation","free":[...]}`: the search did not settle.
- `{"blocked":true,"free":[...]}`: the search found no ambiguity, but that is
  withheld, as a blocked obligation is, because the definition's
  `unverified_specs` isn't empty. It is never `determined`. It is reported through `unverified_specs`
  and ACC0014, not as `openness_undecided` or ACC0010.

Every free entry is an exact `open when` clause. Open cases, undecided searches
and blocked ones make standing incomplete. No ensures means null, not determined. A
[provider](effects.md#capabilities-and-providers)'s operation is null too, with
the limit `openness_not_searched`: its contract is the capability's, which may
leave a choice to each provider. A domain enum
variant named Unknown is unrelated to an undecided solver outcome.

## Mutation and unproved claims

`strength` contains `tried`, `caught`, `rejected`, `equivalent`, `undecided`,
`not_tried`, and `survivors[]`. Each survivor has `change`, typed `inputs`,
`original`, and `mutant`. At most 64 mutants are tried per function. A mutant
is judged as its proof would be, each call it makes, to itself included,
through the callee's contract; a counterexample is replayed the same way. A
caught mutant breaks the contract. A rejected one breaks another obligation (a
call's `requires`, termination, a value's range, an index), so the compiler
refuses it whatever the contract says. The verbose view shows the count only when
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
a proof takes one), calls to the runtime (`runtime_trusted`), the rule a
`fold` rests on, that the state it gives meets the machine's invariants
(`fold_trusted`), order laws only one solver proves (`order_axioms`), failed examples, open cases, declared
freedoms, unrun or incomplete mutation analysis, and surviving mutants. These
are scope statements, not additional solver proofs or approvals.

A spec function has no examples, `ensures` or mutants: it is a definition, not
a contract. Its `not_proved` lists none of them missing, and its verbose view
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
| ACC0014 | A function calls one that did not pass, or a spec function not proved defined; the evidence is `unverified_callees` or `unverified_specs` | verify_callee |
| ACC0015 | A machine's obligation fails from a state no run from an init was found to reach | add_helper_invariant |
| ACC0016 | A machine's obligation isn't proved, and no run tried its step, because the step has a parameter the explorer can't enumerate | bound_parameter |
| ACC0017 | No clang found, or one outside the LLVM versions native code is tested with | repair_environment |
| ACC0018 | The build target doesn't build a construct the program uses yet | report_unsupported |
| ACC0019 | Both solvers found no input satisfying all `requires`. The line is the function declaration and evidence points to its `specification` array | review_specification |
| ACC0020 | Both solvers found no admitted input satisfying an `implies` premise. The line and evidence point to the enclosing `ensures` entry in `specification` | review_specification |

An agent routes undecided checks as unresolved regardless of their prose;
ACC0003 does not promise that a timeout retry will succeed.

Numbers identify conditions, never source lines, hashes, or particular solvers.
They are never reassigned. Prose may change. ACC0004 supports the public Outcome
state; the current source checker rejects unsupported constructs before producing
such an obligation. Its projection is tested, not advertised as a supported
language construct. ACC0007, ACC0008, ACC0019 and ACC0020 have severity `warning`.
The [vacuity checks](receipt.md#what-each-function-shows) report each affected
clause once and suppress ACC0020 for functions with ACC0019. An unknown,
timeout or disagreement establishes neither warning. Absence of a warning
does not establish reachability. These and
other findings require attention but do not redefine proof standing as failed.

A routing hint is not authority to weaken a specification, accept a freedom,
approve intent, or retry until a proof passes. Agents must require status checked
and standing verified, inspect warnings and limits, and reject unknown schema
versions or unknown codes before automatic acceptance. Empty diagnostics alone
is not proof of anything. Human acceptance remains a separate decision.


## Changes from version 18

Version 19 adds `no_postcondition` to both standing fields and adds
ACC0019 and ACC0020 to `diagnostics` in check receipts and in receipts written
by native and C library builds. Their evidence uses existing specification
entries. No fields were added or removed.
The changed standing affects the definition's `review_hash`. The
[exit codes](receipt.md#exit-code-and-streams) are unchanged.

## Changes from version 17

Version 18 adds each definition's `runtime_dependencies` and
`trusted_axioms`, and the `order_axioms` limit; the `runtime_trusted`
message names what a runtime call is trusted for. The effect `files` is now
`files_read` and `files_write` ([effects](effects.md#effects)), so a
definition's `effects` and its `signature` name them. The review hash
includes the new fields.

## Changes from version 16

Version 17 adds the definition's `scope`, the `parameter` type and a
`stand_in` object on replayed generic counterexamples. The review hash
includes scope. Specialized copies used for execution have no separate
proof in the receipt.

## Changes from version 15

Version 16 replaces receipt version 15. In version 15, a spec function was a
`function` with no evidence and so was unverified. There was no
`unverified_specs`, and no obligation was blocked.
