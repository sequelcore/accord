# Composing the E2 grouping: helpers, closed forms or closures, 2026-12-17

**Status:** evidence for stage 13.4. Version (b) is implemented on the
stage 13.4 branch, and [syntax decision 21](../../syntax-decisions.md) proposes
it. Version (c) is discussed, not built.

## Question

E2's scorer, [`score.py`](../../e2-human-review/score.py) lines 105–130 in
`analyze`, groups the rows three ways before it resamples them:

1. it sorts the rows by reviewer and task, then groups them by arm;
2. it buckets each arm's rows by stratum, then by reviewer;
3. it keeps the strata and reviewers in the order it first sees them
   (`defaultdict` insertion order).

Which way of writing this in Accord is shortest, and leaves the most
obligations proved: (a) first-order recursive helpers, (b) closed
value-building forms, or (c) non-escaping pure closures?

## Setup

- Accord at `41f11b9` plus the stage 13.4 working tree, a debug build.
- Z3 5.4.1 and cvc5 1.4.2, with Accord's limits.
  A proof needs both solvers to agree.
- Each version is checked on its own with `accord check <file>` and no
  ledger, on Windows 11.
- Lines count everything above the examples except blank lines and comments,
  `///` included.
- (b)'s examples were computed by running `score.py`'s grouping on the
  same rows. (a)'s first example holds the same groups as (b)'s first, in
  (a)'s map shape.

## Results

| Version | File | Lines | Obligations | Proved | Undecided | Examples | Wall time |
| --- | --- | --- | --- | --- | --- | --- | --- |
| (a) first-order helpers | [`first-order.accord`](first-order.accord) | 83 | 42 | 35 | 7 | 2 of 2 passed | 62 s |
| (b) closed forms | [`e2-analyze-grouping.accord`](../../../../conformance/cases/e2-analyze-grouping.accord) | 29 | 14 | 6 | 8 | 3 of 3 passed | 61 s |
| (c) closures | not built | — | — | — | — | — | — |

Neither version is fully proved, so `accord build` writes neither. Both also
build maps, which TypeScript doesn't support until stage 13.6.

### (a) First-order recursive helpers

Before this stage no list can grow: Accord has no append, so a recursive
helper can't return a list it builds. The version therefore accumulates
maps:

- a `Map<Key, Row>` holds an arm's rows in reviewer and task order, since a
  map's keys come in the built-in order;
- `Map<Text, i64>` and `Map<Seen, i64>` record the position each stratum
  and reviewer is first seen at;
- the result is `Map<i64, Map<i64, Map<Key, Row>>>`, keyed by those
  positions, not the nested lists `analyze` resamples.

It needs four helpers, each with `requires` and `decreases`. Every one
repeats the same walk with a different key, because no helper can take the
key as an argument. The undecided obligations:

| Obligations | Why |
| --- | --- |
| 6 × `insert(…)` holds at most 4,294,967,295 keys | The bound needs the map's size to track the recursion, which takes induction |
| 1 × `m[keys(m)[j]]` is a key of its map, in `first_reviewers` | The same lookup proves in `first_strata`; here a solver doesn't settle it |

`bucket` also needs a branch that is never taken. Its `requires` can't say
that every stratum is in `strata`, because a `requires` can't index a list
yet. So the lookups are guarded, and the `else` drops the row.

### (b) Closed value-building forms

`sort` orders the rows, and `group` groups them by arm. First-seen order is
`group k in indices(rows) by …`, then `sort name in keys(seen) by
seen[name][0]`: a key's first index orders the keys as `defaultdict` does.
`for` maps each key back to its rows. The result has the type `analyze`
uses, `List<List<List<Row>>>`.

All eight undecided obligations are lookups that the `group` axioms imply:

- that a key `sort` returns from `keys(seen)` is in `seen`;
- that `seen[name]` has an element 0;
- that the indices in `seen[name]` lie within `rows`.

cvc5 proves each one. Z3 times out, and a proof needs both solvers. When the
`keys`-length fact is removed, Z3 proves the index obligations, but that
fact is needed elsewhere ([Semantics and limits](../../../semantics.md#lists)).

The same pattern also loses proofs when two forms are chained through a
`let`. A `for … where` followed by a `sort` of its result left both of a
small example's `ensures` undecided, though each form alone proves them.

### (c) Non-escaping pure closures

A closure such as `group_by(rows, (r) => r.stratum)` would read like the
Python and give one generic helper per operation, but:

- **Proof.** An obligation about `group_by`'s result has to quantify over
  the closure's behavior. Either the callee's contract mentions an
  uninterpreted function and every caller instantiates it, or each call is
  inlined, which is what (b) does without a function value. Inlining
  removes the generic proof that makes closures worth having.
- **Effects and handles.** A closure that captures a handle or performs an
  effect must be refused or tracked through every higher-order parameter.
  That would add effect polymorphism to the type system. The closed forms
  check the body in place, with the purity check `all` already uses.
- **Targets.** TypeScript has closures; the native target would need
  environments and their reference counting (stage 13.3's ownership rules
  for captured values).
- **Spelling.** For a reader the forms and closure calls are about equally
  long. The forms bind one name, so there is no parameter list to misread.

Closures remain the more general design. They become worth their cost if
later stages need user-defined combinators. The closed forms don't rule them
out: each form would then be a library function with the same contract.

## Findings

1. Version (b) is 29 lines against 83 and gives `analyze`'s own type.
   Version (a) can't build a list at all, so it has to change the result's
   shape.
2. Version (a) proves a larger share of its obligations (35 of 42, against
   6 of 14), but most of them are recursion plumbing that (b) doesn't have.
   Both leave their key lookups to the solvers. (a) also leaves map size,
   and (b) leaves lookups that only cvc5 proves.
3. First-seen order is not a primitive in either version. In (b) it is
   `group` over indices followed by `sort` by first index.
4. To make (b) fully proved, the next steps are a stronger Z3 encoding of
   `keys` (or a `group` fact stating that each key's first index is in
   range), and either `sum` induction or a trusted bound on `sum`.

## To rerun

```sh
accord check docs/design/measurements/2026-12-17-stage-13-4-composition/first-order.accord
accord check conformance/cases/e2-analyze-grouping.accord
```
