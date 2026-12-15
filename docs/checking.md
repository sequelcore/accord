# How a check works

Accord checks obligations with two solvers and an interpreter.
[Concepts](concepts.md#what-the-compiler-checks) defines the outcomes, and
[Receipt JSON](receipt-json.md) lists their fields.

## Outcomes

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
one that answered unknown but printed the values it was trying.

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
- its time limit, a backstop for a solver that stalls;
- an unknown answer;
- a solver that crashed or gave no answer;
- the solvers disagreeing, which is also raised as an alarm.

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

Exploration is a breadth-first search of the states a machine's inits and
events reach, run by the interpreter after the solvers.

- It looks only for what they leave open, the traces that refute an
  obligation they refuted from a state and the states that show an event is
  allowed, and stops once it has them.
- With `--cross-check` it also looks for a trace that breaks a claim they
  proved.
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
