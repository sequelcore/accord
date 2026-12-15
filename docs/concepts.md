# Concepts

Use these terms to read a [verification result](receipt.md). For the
reasoning behind Accord's approach to evidence and open cases, see the
[design background](design/background.md).

## Three authorities

Every statement Accord reports comes from exactly one of three authorities,
and they never mix:

| Authority | What it produces | Example |
| --- | --- | --- |
| **Compiler** | Evidence: outcomes of checks it ran | An obligation proved by both solvers |
| **Model** | Opinion: a judgment no check backs | A model says an intent and its contract disagree |
| **Human** | Approval and acceptance: decisions | A person approves an intent, or accepts a change |

Opinion never becomes evidence, and neither becomes approval. The compiler
never records acceptance; that stays with the person.

## What the program says

- **Definition:** a named function, type or state machine. Its identity is
  the hash of its normalized meaning, so a rename doesn't change it.
- **Contract:** a function's `requires` and `ensures`.
- **Invariant:** a property every value of a type, or every reachable state
  of a machine, must have.
- **Specification:** everything that states what must hold: contracts,
  invariants and machine properties. Examples are not part of it.
- **Example:** one concrete call and the result it must give. It states
  intent in concrete terms and is checked by running it.
- **Decision table:** a function body written as ordered rows of a
  condition and a result, where the first row whose condition holds decides.
  It is the body and the specification at once, so a decision isn't written
  twice. The compiler proves that every input reaches a row and reports any
  row that no input can reach.
- **Intent:** a statement, in natural language, of what a definition is for,
  linked to the specifications that formalize it. An intent proves nothing;
  whether its specifications say what it says is a matter of opinion or
  approval, never of evidence. The word is chosen so that readers take it as
  unchecked; "claim" reads as an assertion
  ([probe](design/probes/2026-11-07-intent-and-decision-tables/README.md)).
- **Assumption:** a premise the compiler doesn't prove, such as the behavior
  of an external function. Every assumption is listed in the receipt.
- **Permitted freedom:** a declaration that, for a described set of inputs,
  more than one result is acceptable.

## What the compiler checks

- **Obligation:** one logical statement the compiler derives from the code
  and its specification that must hold: a postcondition on one path, the
  absence of overflow in one addition, a precondition at one call, an index
  in range. An operation inside a quantifier's condition carries its
  obligation for every index the quantifier ranges over. Some come
  from the specification; others are implicit in the language.
- **Polarity** of an obligation: **universal** when it must hold for every
  admitted input, as a postcondition must, or **existential** when it needs
  some admitted input, as a decision table's row needs one that reaches it.
- **Outcome** of an obligation, one of:
  - **proved:** both solvers proved it. An existential obligation is proved
    by a **witness**, an input for which it holds, reported in source terms;
  - **refuted:** a **counterexample**, concrete inputs that meet `requires`
    and on which the interpreter, running the code, sees it fail, reported in
    source terms; or, for an existential obligation, both solvers proved that
    no input exists; or, for a machine's invariant or arithmetic, a
    **trace**, a run from an init that the interpreter replays;
  - **undecided:** no proof and no counterexample, with a reason: a solver
    that reached its resource limit, a count of its own work that is the
    same on every run of the same solver on the same platform, or its time
    limit, a backstop for a solver that stalls; an unknown answer, a solver
    that crashed or gave no answer, or the
    solvers disagreeing (which is also raised as an alarm). On Linux and
    macOS each solver's stack is capped at 256 MiB, so a solver that recurses
    without bound crashes within seconds rather than exhausting memory;

  A witness or a counterexample rests on the interpreter, not on the
  solvers: it counts once the interpreter replays it, whichever solver gave
  it, even one that answered unknown but printed the values it was trying.
  Where neither solver answered `unsat` and no model settled it, the
  compiler also tries small inputs of each parameter's type in a fixed
  order, replayed the same way. Finding none proves nothing; the reason
  says how many met `requires`. One solver's `sat` against the other's
  `unsat` stays undecided, a disagreement, even if its model replays;
  - **unsupported:** the obligation uses something outside what the compiler
    can check yet;
  - **weak callee:** not proved from the contracts of the functions it calls,
    though the code may be right: the solvers' counterexample fails only when
    a call takes a result its callee's contract allows and its body never
    gives. The interpreter tells the two apart by replaying the
    counterexample twice, once running every call and once giving each call
    the solvers' value;
  - **not inductive:** an obligation of a machine that the solvers refuted
    from a state that meets every invariant and helper invariant, though no
    run from an init was found to reach that state. The machine may be right:
    a helper invariant can settle it. It is reported with the state and the
    step's parameters, never as a failure;
  - **blocked:** the solvers alone concluded it, proving it or proving that
    no input exists, but the definition it belongs to reaches a
    [spec function](design/syntax.md#spec-functions) that isn't proved defined
    for every input. Every script of that definition holds the spec
    function's definition, and one that is undefined for some input, or
    doesn't end, can make a contradiction follow, from which either
    conclusion would. Blocking is a conservative policy, not a finding that
    the conclusion used that definition: Accord withholds every such
    conclusion of the whole definition, whether or not its script needs the
    spec function, until the spec function is proved defined. The
    definition's `unverified_specs` names it. A blocked obligation is neither
    proved nor refuted, and makes standing incomplete, not failed. What the
    interpreter replays stands: a counterexample, a witness, a machine's
    trace. The search for an open case proves by the same definitions, so
    finding none is blocked too; an open case it finds stands.
- **Exploration** of a machine: a breadth-first search of the states its
  inits and events reach, run by the interpreter after the solvers. It looks
  only for what they leave open, the traces that refute an obligation they
  refuted from a state and the states that show an event is allowed, and
  stops once it has them. With `--cross-check` it also looks for a trace
  that breaks a claim they proved. What it covered is recorded on the
  obligation: the states reached, whether every one was, why it stopped, the
  calls its runs made, and the parameters it only sampled. It is trusted,
  never an outcome, and proves nothing.
- **Example run:** passed or failed.
- **Strength** of a contract: small, plausible mistakes are planted in the
  body (mutants), and each is **caught** (the contract rules it out),
  **rejected** (another of its obligations is refuted, such as a call's
  `requires` or termination, so the compiler refuses it whatever the
  contract says), **equivalent** (proved to give the same result for every
  admitted input, so not a mistake, and dropped), **surviving** (the
  contract allows it although it behaves differently, shown with an input on
  which the two differ) or **undecided**. A contract with a surviving mutant
  is **weak**. A mutant is judged as its proof would be: each call it makes,
  a call to itself included, through the callee's contract. So "caught"
  means the contract can't prove the mutant, and the counts aren't
  comparable one for one with tools that run a mutant's calls to itself on
  the mutated body.
  Only functions with an `ensures` are mutated. The mistakes planted are: a
  comparison or logical operator swapped (`<` and `<=`, `>` and `>=`, `==`
  and `!=`, `and` and `or`); an integer literal moved by one, never below
  zero; a condition negated; a membership test negated (`in` becomes `not
  in`); and, in a decision table, two adjacent rows swapped, a row's `Bool`
  or enum result replaced, or a row removed where `otherwise` keeps the
  table complete. Nothing else is mutated: not arithmetic operators, texts,
  lists or quantifiers themselves, though the conditions inside a quantifier
  are, so a contract's strength says nothing about those parts of a body. At most 64 mutants are tried per
  function; the rest are counted as not tried. Mutants are judged several
  at a time, on up to half the machine's threads, since each query runs
  both solvers at once; the result doesn't depend on the order. A mutant
  may never end, so a run of one, like any run on a solver's values, gives
  up after 100,000 calls; the mutant is then judged by its obligations
  alone, and one that never ends is rejected by termination.
- **Weakening:** two revisions of one contract compared: weaker, stronger,
  equivalent, incomparable or undecided, decided by the solvers. A weaker
  contract accepts fewer inputs or promises less, and is reported with what
  it newly allows ([`accord diff`](diff.md)).
- **Open case:** an input for which the specification permits more than one
  result and no permitted freedom covers it. It is found by the solvers, with
  its witness: the input and two permitted results.

## Evidence

**Evidence** is the record of one check: its kind, its outcome, and the
hashes of exactly what it checked (the definition, its specification, its
dependencies, the assumptions and the solver versions).

**Freshness** is independent of the outcome: evidence is **current** while
every hash still matches, and **stale** once one changes. Stale evidence
counts for nothing, whatever its outcome was.

## Approval

**Approval** is a person's decision that an intent, a specification, an
assumption or a permitted freedom is the intended one. It is bound to the
hash of what was approved. A change to an approved item makes its approval
stale, so an agent can propose a change to a specification but can't make a
weaker one count without a person.

## Standing

**Standing** summarizes a definition, and a program, from its evidence:

| Standing | Meaning |
| --- | --- |
| **failed** | An obligation is refuted or an example failed |
| **verified** | Every obligation is proved, every example passed, all evidence is current, no open case remains and every assumption is approved |
| **incomplete** | Nothing failed, but something keeps it from verified: an undecided, unsupported, weak-callee, not-inductive or blocked obligation, stale evidence, an open case, an unapproved assumption, or a function it calls that isn't verified |
| **unverified** | No current evidence |

A call is proved through its callee's contract, never its body, so a
caller's proofs hold only if its callees keep their contracts: a definition is
verified only when every function it calls, directly or not, is verified too.

A [spec function](design/syntax.md#spec-functions) is the exception: it has no
contract, and a caller's proof reads its body. All it claims is that the body
is defined for every input, which its own obligations settle: each index,
slice and lookup in range, each call to itself with a smaller measure and, in
a decision table, a row for every input and no row out of reach; a width, a
text's length or a map's capacity limits only running code, so none applies.
It is verified when they are all proved, including when it has none, and never
unverified. A caller rests on the definition of each spec function it reaches,
and is verified only when each of them is proved defined.

An obligation is *proved*; a definition is *verified*. A weak contract is
reported but doesn't change standing, since mutation tries only a sample of
changes. Verified never means the specification captures what the person
meant: that is the intent's question, answered by approval.

## The receipt

The **receipt** is the compiler's report of one check: every piece of
evidence, every opinion it was given, kept apart, the standing, and what was
not checked. It is the same record as text for people and as JSON for agents.
[The receipt](receipt.md) documents what the compiler writes today.
