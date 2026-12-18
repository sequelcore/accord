# Semantics and limits

What a proof relies on: how large a value can be, what the solvers assume,
where an obligation can stay undecided, and how deep calls and expressions
may nest. [Types and values](types.md) shows how to write each value; read
it first.

A rule checked by conformance cases names them, in
`conformance/cases/`.

## Text

- **Literals.** A literal ends at the next unescaped `"` on its line. Any
  backslash other than the escapes in the
  [text table](types.md#text) is an error (`text-escape*.accord`).
- **Characters.** Any other character, accented or not, stands for itself,
  up to U+2FFFF, the last character the solvers reason about. A literal or an
  escape with a later one is rejected, as is an escape that names a
  surrogate.
- **Characters a reader can't see.** A control character, and one that
  changes the direction text is shown in (U+202A to U+202E, U+2066 to
  U+2069), can't stand for itself: it is written as its escape, so a reader
  sees it (`text-raw-*.accord`). Wherever Accord writes a text back, in a
  counterexample or in generated TypeScript, it writes the same literal.
- **Length.** Every text is assumed to hold at most 9,007,199,254,740,991
  (2^53 − 1) code points, as a JavaScript string does, so arithmetic on a
  length can stay within `i64`. A receipt lists the assumption wherever a
  proof can rest on it (`text-length-limit*.accord`).
- **Joins.** `length(a + b)` is `length(a) + length(b)`, in code points
  (`text-concat.accord`). In code, a join must give at most 2^53 − 1 code
  points. Like arithmetic staying within its type, that is an obligation.
  The limit is assumed of each text a join is made of, never of the join
  (`text-concat-limit*.accord`).
- **`decimal(n)`.** The text is digits with no leading zero, after `-` when
  `n` is negative. Proofs assume it holds at most as many characters as the
  width's longest value. That is a fact of the solvers' `str.from_int` that
  is trusted, not proved, and the receipt lists it (`text-decimal*.accord`).

  | Width | Most characters |
  | --- | --- |
  | `i32` | 11 |
  | `i64` | 20 |
  | `u8` | 3 |
- **Indexing.** `text[k]` is an obligation that `0 <= k < length(text)`, and
  `slice(text, from, to)` that `0 <= from <= to <= length(text)`, as a
  list's index is (`text-at*.accord`, `text-slice*.accord`).
- **Undecided order laws.** cvc5 proves no order law on texts, such as that
  of two texts one comes first, so an obligation that rests on one is
  undecided (`text-ordered-law.accord`).
- **No quantifiers over a text.** `all`, `any` and `count` don't range over
  a text's code points because cvc5 doesn't decide such a claim
  (`text-quantified.accord`).
- **Surrogates.** A proof may consider a text holding a surrogate, which no
  program holds. That can leave an obligation undecided, never proved
  falsely, as a counterexample is replayed.

## Lists

- **Elements.** Each element is assumed to be a value of its type wherever a
  proof reads one: an integer within its width, an inner list within its
  length (`list-of-integers*.accord`, `list-nested.accord`).
- **Length.** Every list is assumed to hold at most 4,294,967,295 elements,
  as a TypeScript array does.
- **Built values.** The solvers know `for`, `sum`, `group` and `sort` only
  through trusted axioms of what each builds: the elements it keeps and
  where they come from, a total's running steps, a group's keys and members,
  and a sort's order. Some of them are quantified over the list, so an
  obligation that chains two forms, or a key's group with an index into it,
  can leave a solver short of a proof. That a `sum` stays within its type
  needs induction and stays undecided (`build-*.accord`).

## Bytes

Every byte a proof reads from a `Bytes` value is from 0 to 255, and the
value holds at most 4,294,967,295 bytes, as a list does.

## Maps and sets

- **Equality.** A proof compares maps and sets as `==` defines them,
  nested maps and sets included (`map-equal*.accord`, `set-equal*.accord`).
  A record, list or variant that holds a map or a set compares it the same
  way when it runs, but a proof that two such values are equal may stay
  undecided when their maps or sets were built differently.
- **Size.** Every map and set is assumed to hold at most 4,294,967,295 keys,
  as a list does, and an `insert` is an obligation that what it gives does
  too, as a join is for a text (`map-*.accord`, `set-insert.accord`).
- **Counterexamples.** A counterexample with a map or a set comes only from
  the small inputs tried, since the solvers' values for one can't be read
  back.

## The built-in order

The conformance cases `order-*.accord` check the order
[Types and values](types.md#the-built-in-order) describes.

## Spec functions

A [spec function](contracts.md#spec-functions) never runs, so it meets none
of the limits that only running code has. Its arithmetic carries no range
obligation, its joins of texts no length obligation
(`spec-fn-text.accord`) and its `insert` into a map or set no capacity
obligation (`spec-fn-insert.accord`).

## Stack depth

A call a function makes to itself outside
[tail position](contracts.md#tail-calls) waits for its value, so such calls
nest. A function that makes one has the `stack_depth` obligation: under its
`requires`, its measure is below 1000, so its calls nest at most 1000 deep,
the most any calls may nest (`recursion-tail.accord`,
`recursion-tail-broken-fault.accord`, `recursion-depth.accord`). A spec
function never runs as code and has none.

## Nesting

An expression or a type may nest at most 128 levels deep, counting each
expression inside another, each link of a chain such as `a or b or c`, and
each pair of parentheses as one level. A deeper one is refused when the
file is read (`nesting-*.accord`), since every pass over it recurses and
could overflow the stack.
