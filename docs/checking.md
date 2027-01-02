# How a check works

## What Accord can prove

Use `accord check` to ask whether code meets its contract. Use
[`accord diff`](diff.md) to ask whether an edit preserved the contract.
Two functions can satisfy the same contract and return different results
if the contract allows both.

| Question | Example | What Accord can establish |
| --- | --- | --- |
| Does a guarantee hold for every allowed input? | [Add one](receipt.md#break-a-contract) to any `i32` below 100. | `check` can prove both the result and the absence of overflow. A passing example covers only its input. |
| Does a helper promise enough? | A caller needs exactly `n + 1`, but the helper promises only `result > n`. | [Weak callee](#weak-callee) means the caller needs a stronger guarantee. The helper might already compute the right value. |
| Can a machine ever break a rule? | After [cancellation](machines.md), the call count must stay fixed. | `check` can prove the rule initially and after each event. If it reports [not inductive](#not-inductive), a helper invariant may exclude unreachable states. |
| Can I compare two machines? | An event now allows a fourth retry. | `diff` reports [changes to machines](diff.md#machines-examples-and-intent). A changed guard needs review. Use `check` to verify each revision against its invariants. |
| Does a recursive spec explain a result? | [`find`](contracts.md#what-callers-can-assume) promises the result of `first_true`. | `check` unfolds the spec once per call. A claim that needs further induction can remain undecided. |
| Did a contract get weaker? | An edit replaces `result == n + 1` with `result > n`. | `diff` can show a newly permitted result, such as 6 for input 4. It compares [promises](diff.md#weaker-and-stronger), even when the code stays the same. |
| Do recursive specs agree? | A sum reverses the operands of `+` or takes two steps per call. | `diff` can match one step against two. Proving the base cases and steps agree covers every recursion depth. |
| Does a running total preserve the answer? | A sum starts with 7 instead of adding 7 at the end. | With one recursive spec per side, `diff` can prove the sum or product rule for every value of one extra integer parameter, then check the actual starting value. |
| Can a formula replace recursion? | Sum the first `n` positive even numbers with `n * (n + 1)` for positive `n`. | `diff` can prove a formula for a single recursive spec if it satisfies the entire equation, including the original cases for zero and negative inputs. |
| Does the contract capture the intended rule? | A refund policy requires a full refund, but the contract allows half. | [Mutation](#mutation) can expose a gap. Only a [person](concepts.md#approval) can decide whether the promise is right. |
| Does the executable always match the source? | A [native build](receipt-json.md#native-builds) passed its comparison tests. | Those tests cover the runs compared. The source proof does not establish equivalence of the compiled binary for every input. |

An [undecided](#undecided) result leaves the question open. For example,
rewriting a sum to carry both a running total and a count falls outside
the single-parameter rule. The ordinary contract comparison may still
settle it. See [what a verified result relies on](receipt.md#what-a-verified-result-relies-on)
for assumptions and trusted components.

## Outcomes

Accord checks [obligations](concepts.md#what-the-compiler-checks) with
two solvers and an interpreter.
[Receipt JSON](receipt-json.md) lists the fields for each outcome.

| Outcome | How it is reached |
| --- | --- |
| proved | Both solvers proved it. An existential obligation is proved by a **witness**, an input for which it holds, reported in source terms |
| refuted | A **counterexample**, concrete inputs that meet `requires` and on which the interpreter, running the code, sees it fail, reported in source terms. For an existential obligation, both solvers proved that no input exists. For a machine's invariant or arithmetic, a **trace**, a run from an init that the interpreter replays |
| undecided | No proof and no counterexample, with a [reason](#undecided) |
| unsupported | The obligation uses something outside what the compiler can check yet |
| weak callee | Not proved from the contracts of the functions it calls, though the code may be right ([weak callee](#weak-callee)) |
| not inductive | An obligation of a machine that the solvers refuted from a state that meets every invariant and helper invariant, though no run from an init was found to reach that state ([not inductive](#not-inductive)) |
| blocked | The solvers alone concluded it, but its definition reaches a spec function that isn't proved defined ([blocked](#blocked)) |

### Replay

A witness or a counterexample rests on the interpreter, not on the solvers:
it counts once the interpreter replays it, whichever solver gave it, even
one that answered unknown but printed the values it was trying. Those values
must be ones a program can hold: a model with an integer outside its type,
however deep in a list, map, set, record or variant, isn't an input and settles
nothing.

- Where neither solver answered `unsat` and no model settled it, the
  compiler also tries small inputs of each parameter's type in a fixed
  order, replayed the same way. Finding none proves nothing; the reason says
  how many met `requires`.
- One solver's `sat` against the other's `unsat` stays undecided, a
  disagreement, even if its model replays.

### Undecided

The reason names one of:

- a solver that reached its resource limit, a count of its own work that is
  the same on every run of the same solver on the same platform;
- its time limit, after which a solver that hangs is killed;
- a solver that ran out of memory;
- an unknown answer;
- a solver that crashed or gave no answer;
- the solvers disagreeing, which is also raised as an alarm.

On Windows each solver process may take 2 GiB of memory, and on Linux too
[where a cgroup is delegated](design/architecture.md#who-decides-the-result).
On Linux and macOS each solver's stack is capped at 256 MiB, so a solver
that recurses without bound crashes within seconds rather than exhausting
memory.

### Weak callee

The solvers' counterexample fails only when a call takes a result its
callee's contract allows and its body never gives. The interpreter tells the
two apart by replaying the counterexample twice, once running every call and
once giving each call the solvers' value.

### Not inductive

The machine may be right: a helper invariant can settle it. It is reported
with the state and the step's parameters, never as a failure.

### Blocked

The solvers alone concluded it, proving it or proving that no input exists,
but the definition it belongs to reaches a
[spec function](contracts.md#spec-functions) that isn't proved defined for
every input. Every script of that definition holds the spec function's
definition, and one that is undefined for some input, or doesn't end, can
make a contradiction follow, from which either conclusion would.

- Blocking is a conservative policy, not a finding that the conclusion used
  that definition. Accord withholds every such conclusion of the whole
  definition, whether or not its script needs the spec function, until the
  spec function is proved defined. The definition's `unverified_specs` names
  it.
- A blocked obligation is neither proved nor refuted, and makes standing
  incomplete, not failed.
- What the interpreter replays stands: a counterexample, a witness, a
  machine's trace.
- The search for an open case proves by the same definitions, so finding
  none is blocked too; an open case it finds stands.

## Exploring a machine

The interpreter begins with a breadth-first search of the states a
machine's inits and events reach.

- It looks for states that allow events and for traces that reproduce
  failures the solvers found. It stops once it has those answers.
- With `--cross-check` it also looks for a trace that breaks a claim they
  proved.
- When an init or event has too many argument combinations to enumerate,
  the explorer tries a sample and can ask the solvers for more candidates.
  It replays each reported path from an init. The path may be longer than
  the shortest one. Missing a path in a [bounded search](receipt-json.md#machines)
  cannot establish that the event is unreachable.
- What it covered is recorded on the obligation: the states reached, whether
  every one was, why it stopped, the calls its runs made, and the parameters
  it only sampled.
- It is trusted, never an outcome, and proves nothing.

## Mutation

Small, plausible mistakes are planted in the body (mutants), and each is
judged:

| Result | Meaning |
| --- | --- |
| caught | The contract rules it out |
| rejected | Another of its obligations is refuted, such as a call's `requires` or termination, so the compiler refuses it whatever the contract says |
| equivalent | Proved to give the same result for every admitted input, so not a mistake, and dropped |
| surviving | The contract allows it although it behaves differently, shown with an input on which the two differ |
| undecided | The compiler could not settle it as caught, rejected, equivalent or surviving |

A contract with a surviving mutant is **weak**.

A mutant is judged as its proof would be: each call it makes, a call to
itself included, through the callee's contract. So "caught" means the
contract can't prove the mutant, and the counts aren't comparable one for
one with tools that run a mutant's calls to itself on the mutated body.

Only functions with an `ensures` are mutated. The mistakes planted are:

- a comparison or logical operator swapped (`<` and `<=`, `>` and `>=`, `==`
  and `!=`, `and` and `or`);
- an integer literal moved by one, never below zero;
- a condition negated;
- a membership test negated (`in` becomes `not in`);
- in a decision table, two adjacent rows swapped, a row's `Bool` or enum
  result replaced, or a row removed where `otherwise` keeps the table
  complete.

Nothing else is mutated: not arithmetic operators, texts, lists or
quantifiers themselves, though the conditions inside a quantifier are, so a
contract's strength says nothing about those parts of a body.

- At most 64 mutants are tried per function; the rest are counted as not
  tried.
- Mutants are judged several at a time, on up to half the machine's threads,
  since each query runs both solvers at once; the result doesn't depend on
  the order.
- A mutant may never end, so a run of one, like any run on a solver's
  values, gives up after 100,000 calls. The mutant is then judged by its
  obligations alone, and one that never ends is rejected by termination.
