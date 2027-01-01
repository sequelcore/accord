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
  the hash of its [normalized structure](receipt-json.md#definition-identity).
  Renaming a local binding leaves that hash unchanged.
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

  | Outcome | Meaning |
  | --- | --- |
  | **proved** | Both solvers proved it; an existential obligation by a **witness**, an input for which it holds |
  | **refuted** | A **counterexample** that the interpreter replays; for an existential obligation, both solvers proved that no input exists; for a machine's invariant or arithmetic, a **trace** the interpreter replays |
  | **undecided** | No proof and no counterexample, with a reason |
  | **unsupported** | It uses something outside what the compiler can check yet |
  | **weak callee** | Not proved from the contracts of the functions it calls, though the code may be right |
  | **not inductive** | A machine's obligation refuted from a state that meets every invariant and helper invariant, though no run from an init was found to reach it |
  | **blocked** | Concluded by the solvers alone, but withheld while its definition reaches a spec function not proved defined |

  [How a check works](checking.md#outcomes) says how each is reached.
- **Exploration** of a machine: a breadth-first search of the states its
  inits and events reach, run by the interpreter after the solvers. It is
  trusted, never an outcome, and proves nothing
  ([exploring a machine](checking.md#exploring-a-machine)).
- **Example run:** passed or failed.
- **Strength** of a contract: small, plausible mistakes are planted in the
  body (mutants), and each is caught, rejected, equivalent, surviving or
  undecided. A contract with a surviving mutant is **weak**
  ([mutation](checking.md#mutation)).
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
| **no_postcondition** | An ordinary function has no `ensures`, has checked evidence and passed all checks. A program has this standing when all definitions passed and at least one has this standing |
| **verified** | An ordinary function has a stated postcondition. Every obligation is proved, every example passed, all evidence is current, no open case remains and every assumption is approved |
| **incomplete** | Nothing failed, but something keeps it from verified: an undecided, unsupported, weak-callee, not-inductive or blocked obligation, stale evidence, an open case, an unapproved assumption, or a function it calls that did not pass |
| **unverified** | No current evidence |

A call is proved through its callee's contract, never its body, so a
caller's proofs hold only if its callees keep their contracts. Every direct
and indirect callee must pass. A helper with `no_postcondition` passes,
but a caller can assume only the type of its result. A helper with no
obligations and no examples remains `unverified`.

A [spec function](contracts.md#spec-functions) is the exception: it has no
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
