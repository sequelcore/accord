# Syntax draft

**Status:** draft for stage 1 ([#2](https://github.com/sequelcore/accord/issues/2)).
It covers what stage 2 compiles: enums, pure functions, `intent`,
`requires`, `ensures`, decision tables and examples, over `Bool` and
fixed-width integers. The decisions taken on it are listed at the end. The
[concepts](../concepts.md) define the terms and the
[influences](influences.md) state the design goals each choice serves.

## A complete example

Tesota's `proof-outcome-rule`, as Accord:

```accord
/// How one proof of a file ended.
pub enum ProofOutcome { Passed, Failed, Vacuous, TimedOut, Cancelled, NotStarted }

pub fn proof_outcome(
    cancelled: Bool,
    timed_out: Bool,
    started: Bool,
    regenerated: Bool,
    check_exit: i32,
    verified: i64,
) -> ProofOutcome
    intent "A proof passes only if nothing stopped it and something was verified."
    requires verified >= 0
decide {
    | cancelled                          => Cancelled
    | timed_out                          => TimedOut
    | not started                        => NotStarted
    | not regenerated or check_exit != 0 => Failed
    | verified > 0                       => Passed
    | otherwise                          => Vacuous
}

example proof_outcome(
    cancelled: false, timed_out: false, started: true,
    regenerated: true, check_exit: 0, verified: 3,
) == Passed

example proof_outcome(
    cancelled: false, timed_out: true, started: true,
    regenerated: true, check_exit: 0, verified: 3,
) == TimedOut
```

The compiler proves that every input reaches a row, that no row is
unreachable, and that both examples hold. The second example states the case
the [probe](probes/2026-11-07-intent-and-decision-tables/README.md) planted
as an error.

The same function with a body and a contract, for rules that aren't
decisions:

```accord
/// The larger of two counts.
pub fn larger(a: i64, b: i64) -> i64
    intent "Returns whichever count is larger."
    ensures result >= a and result >= b
    ensures result == a or result == b
{
    if a >= b { a } else { b }
}

example larger(a: 2, b: 5) == 5
```

## Declarations

| Form | Meaning |
| --- | --- |
| `enum Name { A, B, … }` | A type whose values are exactly the listed variants. A variant may give its value outside Accord as a string, `A = "A_VALUE"`; otherwise it is its name in `snake_case`. No two variants of an enum share a value. A variant may carry fields: `B(field: Type, …)` ([records, variants with fields and `match`](#records-variants-with-fields-and-match)) |
| `record Name { field: Type, … }` | A type whose values have every one of the named fields |
| `fn name(params) -> Type clauses body` | A pure, total function |
| `spec fn name(params) -> Type body` | A [spec function](#spec-functions): a definition that only specifications call, never run as code |
| `example call == value` | A concrete case, checked by running it |
| `pub` before a declaration | Reached from other [packages](#files-folders-and-packages), and a function or machine is exported from its file's [TypeScript module](../typescript.md); within a package every file sees every declaration either way |
| `import name` | At the top of a file: reaches the `pub` declarations of a package its `accord.toml` lists, as `name.declaration` ([packages](#files-folders-and-packages)) |
| `///` before a declaration | Documentation for people; never checked |

A function's **clauses** come between its signature and its body, in this
order: `intent` (at most one), `requires`, `ensures`, `open when`. Its **body** is either
a block `{ … }` or a decision table `decide { … }`.

## Decision tables

```accord
decide {
    | condition => result
    | otherwise => result
}
```

Rows are tried from the top; the first whose condition holds gives the
result. `otherwise` matches anything and, when present, is the last row. The
compiler proves that every input meets some row (so `otherwise` is needed
only when the rows above don't cover every input), and reports any row whose
condition can never be the first to hold.

## Clauses

- `intent "…"` states what the function is for, in plain language. Nothing
  checks it. It belongs to the function it's written in.
- `requires condition` is a condition callers must meet. Every call is an
  obligation to prove it.
- `ensures condition` is a guarantee about `result`, the value the function
  returns. The body is an obligation to meet it.
- `open when condition` declares a **permitted freedom**: for inputs where
  the condition holds, any result the contract allows is acceptable. It
  describes inputs, so it can't mention `result`, and like `requires` it is
  a specification, with mathematical integers. A function may have several;
  an input is covered when any of them holds. The compiler reports an **open
  case**, an input for which the contract allows two different results, only
  where no `open when` covers it, and the receipt lists every freedom
  declared, so an accepted freedom is never silent:

  ```accord
  fn positive(n: i64) -> Bool
      ensures result implies n >= 0
      open when n >= 0
  {
      n > 0
  }
  ```
- `decreases measure` lets a function call itself. The measure is an
  integer, a specification with mathematical integers, so it can't mention
  `result`. A function has at most one, after every `requires`, and only a
  function that calls itself has one. At each call the function makes to
  itself, the measure of the call's arguments must be non-negative and
  smaller than its own, which is an obligation of its own: the recursion
  ends. The call is proved through the function's contract, as any call is.
  Functions that call each other are rejected, measure or not.

  A call the function makes to itself as the last thing it does, in tail
  position, runs in the frame of the call it ends, in the interpreter and
  in the generated TypeScript, so it takes no stack: the body, both
  branches of an `if`, each arm's result of a `match` and each row's result
  of a `decide` are tail positions, and so are those inside them; the
  operands of `and` and `or`, which are both always evaluated, never are. A
  call anywhere else waits for its value, so such calls nest. A function
  that makes one has the `stack_depth` obligation: under its `requires`,
  its measure is below 1000, so its calls nest at most 1000 deep, the most
  any calls may nest (`conformance/cases/recursion-tail.accord`,
  `recursion-tail-broken-fault.accord`, `recursion-depth.accord`). A spec
  function never runs as code and has none.

  ```accord
  fn steps(n: i32) -> i32
      requires n >= 0
      decreases n
      ensures result == n
  {
      if n == 0 { 0 } else { steps(n - 1) + 1 }
  }
  ```

  The interpreter, which runs examples and replays counterexamples, runs at
  most 1000 calls inside one another, not counting calls in tail position;
  an example that needs more fails.

- **Nesting.** An expression or a type may nest at most 128 levels deep,
  counting each expression inside another, each link of a chain such as
  `a or b or c`, and each pair of parentheses as one level. A deeper one is refused when the file is
  read (`conformance/cases/nesting-*.accord`), since every pass over it
  recurses and could overflow the stack.

## Spec functions

`spec fn` declares a function that a specification calls: a `requires`, an
`ensures`, a `decreases` measure or another spec function's body. Code never
calls one, it has no examples, and it is absent from the generated
TypeScript. Its integers are mathematical, as in every specification, so its
arithmetic carries no range obligation.

```accord
spec fn first_true(xs: List<Bool>, k: i64) -> i64
    decreases length(xs) - k
{
    if k < 0 or k >= length(xs) { k } else if xs[k] { k } else { first_true(xs: xs, k: k + 1) }
}

fn find(xs: List<Bool>, k: i64) -> i64
    requires 0 <= k and k <= length(xs)
    decreases length(xs) - k
    ensures result == first_true(xs: xs, k: k)
{
    if k == length(xs) { k } else if xs[k] { k } else { find(xs: xs, k: k + 1) }
}
```

- **It is its own definition:** it has no `requires`, `ensures` or
  `open when`, and its body must be defined for every input. Its obligations,
  that each index is in range and that each call to itself has a smaller,
  non-negative measure, hold for every value of its parameters, with nothing
  assumed of them. `first_true` checks `k < 0` itself for that reason.
- **It calls only spec functions and built-ins.** It may call itself, with
  `decreases`; spec functions that call each other are rejected. A call it
  makes to itself passes each parameter that holds a list unchanged, and it
  returns no list.
- **A proof unfolds a call once.** A caller's proof knows a spec function by
  one step of its definition at each call, as Dafny's fuel does: `find`'s
  `ensures` follows from one unfolding of `first_true` and the contract of
  `find`'s own recursive call. A fact that needs induction over the
  definition isn't proved. A caller's evidence covers every spec function its
  contracts reach, body included, and its standing waits on theirs.
- **A machine's clauses can't call one yet**, nor can `accord build` write a
  `requires` that calls one: the module would have to run it.

## Types and values

- `Bool`: `true`, `false`.
- `Text`: a sequence of characters, written in double quotes (`"read"`). A
  literal ends at the next unescaped `"` on its line. Its escapes are `\n`
  (line feed), `\t` (tab), `\r` (carriage return), `\"`, `\\` and
  `\u{…}`, a code point in one to six hex digits (`"\u{1F600}"`); any other
  backslash is an error (`conformance/cases/text-escape*.accord`). Any other
  character, accented or not, stands for itself, up to U+2FFFF, the last
  character the solvers reason about; a literal or an escape with a later
  one is rejected, as is an escape that names a surrogate. A control
  character, and one that changes the direction text is shown in (U+202A to
  U+202E, U+2066 to U+2069), can't stand for itself: it is written as its
  escape, so a reader sees it (`conformance/cases/text-raw-*.accord`).
  Wherever Accord writes a text back, in a counterexample or in generated
  TypeScript, it writes the same literal. Texts are compared with `==` and `!=`, and ordered
  with `<`, `<=`, `>` and `>=` by code point, one character at a time, a
  text before any longer one it begins. `length(text)` is an `i64`, the
  number of code points: `length("😀")` is 1. Every text is assumed to hold
  at most 9,007,199,254,740,991 (2^53 − 1) code points, as a JavaScript
  string does, so arithmetic on a length can stay within `i64`; a receipt
  lists the assumption wherever a proof can rest on it
  (`conformance/cases/text-length-limit*.accord`). cvc5 proves no order law on
  texts, such as that of two texts one comes first, so an obligation that
  rests on one is undecided (`conformance/cases/text-ordered-law.accord`).
  `a + b` joins two texts, and `length(a + b)` is `length(a) + length(b)`,
  in code points (`conformance/cases/text-concat.accord`). In code, a join
  is an obligation that its text holds at most 2^53 − 1 code points, as
  arithmetic is that it stays within its type: the limit is assumed of each
  text a join is made of, never of the join
  (`conformance/cases/text-concat-limit*.accord`).
  `decimal(n)` is the decimal text of an integer of any width: digits with
  no leading zero, after `-` when `n` is negative (`decimal(-42)` is
  `"-42"`). Proofs assume its text holds at most as many characters as the
  width's longest value, 11 for `i32`, 20 for `i64` and 3 for `u8`: a fact
  of the solvers' `str.from_int` that is trusted, not proved, and that the
  receipt lists (`conformance/cases/text-decimal*.accord`).
  `text[k]` is the k-th code point, as a text of one, and `slice(text, from,
  to)` the code points from `from` up to `to`, not included; each is an
  obligation that it lies within the text, `0 <= k < length(text)` and
  `0 <= from <= to <= length(text)`, as a list's index is
  (`conformance/cases/text-at*.accord`, `text-slice*.accord`).
  `starts_with(text, prefix)` is whether `text` begins with `prefix`. `all`,
  `any` and `count` don't range over a text's code points: cvc5 doesn't decide
  such a claim, so a scan of a text is a recursive function over `text[k]`
  (`conformance/cases/text-quantified.accord`). A proof may consider a text
  holding a surrogate, which no program holds: that can leave an obligation
  undecided, never proved falsely, as a counterexample is replayed.
- `List<T>`: a sequence of values of type `T`, written `["read", "grep"]`
  or `[]`. `T` is any type but `u8`, whose list is `Bytes`, and a runtime
  type: `List<i64>` and `List<List<Text>>` are lists. Each element is assumed
  to be a value of its type wherever a proof reads one: an integer within its
  width, an inner list within its length
  (`conformance/cases/list-of-integers*.accord`, `list-nested.accord`).
  A list literal takes its element type from its
  context where its elements don't give it, as `[]` always does. Lists are
  compared with `==` and `!=`, and `x in list` asks whether `x` is one of the
  elements; it binds like a comparison, so `not tool in readers` needs no
  parentheses. `length(list)` is an `i64`, and `list[k]` is the element at
  index `k`, an `i64` from 0, which must be in range: that is an obligation
  wherever the index is evaluated, in code or in an `ensures`. A `requires`
  or `open when` can't index a list yet. Every list is assumed to hold at
  most 4,294,967,295 elements, as a TypeScript array does.
- `u8`: an unsigned 8-bit integer, a byte, from 0 to 255. It is an integer
  like `i32` and `i64`, with the same rules below, and mixes with neither.
- `Bytes`: an immutable sequence of `u8`, written as a list literal where
  its type is known (`[104, 105]`, `[]`); a list literal whose elements are
  `u8` is `Bytes`, and `List<u8>` isn't a type. `length`, indexing, `==`,
  `in`, `all`, `any` and `count` work on it as on a list, by element or by
  index: `byte in [9, 10, 13, 32]` asks whether `byte` is one of them.
  Every byte a proof reads from it is from 0 to 255, and it holds at most
  4,294,967,295 bytes, as a list does. `accord build` writes it as a
  `Uint8Array` ([TypeScript output](../typescript.md)).
- `Map<K, V>`: a map from keys of type `K` to values of type `V`, each key
  once; `Set<T>`: values of type `T`, each once. `K` and `T` need the
  built-in order (below), so they hold no list, and neither holds a runtime
  value. `Map.empty` and `Set.empty` take their type from where they are
  written. `insert(map, key, value)` and `insert(set, value)` give a new map
  or set and leave their argument unchanged; a key already in a map takes
  the new value. `key in map` and `value in set` ask whether it is there,
  `length` counts the keys, and `map[key]` is the key's value: that the key
  is in the map is an obligation, proved when the program is checked, not
  tested when it runs. `keys(map)` and `keys(set)` are a list of the keys
  in the built-in order, not the order they were inserted: the keys of a
  map given 3 and then 1 are `[1, 3]`. Every
  map and set is assumed to hold at most 4,294,967,295 keys, as a list
  does, and an `insert` is an obligation that what it gives does too, as a
  join is for a text (`conformance/cases/map-*.accord`,
  `set-insert.accord`). A counterexample with a map or a set comes only
  from the small inputs tried, since the solvers' values for one can't be
  read back. `accord build` doesn't write them as TypeScript yet.
- `i32`, `i64`: signed integers of that width. Arithmetic that could leave the
  range is an obligation; the program can't overflow. The obligation holds
  under the conditions that make the operation run: only the branch of an
  `if` that runs, and only the decision table row that decides. Both
  operands of `and` and `or` must stay in range, whatever the other's value.
- An integer literal takes its type from its context, as a bare variant
  does (`n > 0`); in code that runs it must fit that type.
- In `requires` and `ensures`, integer arithmetic is mathematical: it never
  overflows, so a specification can state `a + b > a` without caring about
  width, and its literals needn't fit a width.
- Enum variants are written bare (`Passed`) where the type is known, and
  qualified (`ProofOutcome.Passed`) where it isn't. The canonical form uses
  the bare variant wherever it can, so a qualified variant appears only where
  it is needed.
- The built-in order is what `<`, `<=`, `>` and `>=` compare. Integers are
  ordered by value, `false` comes before `true`, and texts by code point, as
  above. An enum's variants come in the order they are declared, and two
  values of the same variant by their fields, the first that differ
  deciding: with `enum Arm { Code, Specification, Review }`, `Code < Review`,
  and with `enum Bound { Open, Below(limit: i64) }`, `Open < Below(limit: -5)`
  and `Below(limit: 2) < Below(limit: 3)`. Records are ordered by their
  fields in the order declared: with `record Slot { day: i32, hour: i32 }`,
  `Slot { day: 1, hour: 9 } < Slot { day: 2, hour: 1 }`. Lists have no
  order yet and runtime types have none, nor does any type that holds either
  (`conformance/cases/order-*.accord`).

## Expressions

| Kind | Forms |
| --- | --- |
| Logic | `and`, `or`, `not`; in `requires` and `ensures`, also `implies` |
| Comparison | `==`, `!=` on types that neither are nor contain runtime types. Ordering with `<`, `<=`, `>`, `>=` also excludes lists, bytes, maps, sets and types containing them. Use `in` for list elements, map keys and set members. |
| Arithmetic | `+`, `-`, `*`, and `-` before a value; `+` also joins two texts, but never a text and an integer; `/` and `%` truncate toward zero (`-7 / 2 == -3`, `-7 % 2 == -1`), in code and in specifications, with a zero divisor and `MIN / -1` obligations. `/` and `%` aren't compiled yet |
| Choice | `if condition { a } else { b }`, always with `else`; `else if condition { … }` chains another condition, and an `else` block that holds only an `if` is an error |
| Quantifier | `all x in list: condition`, `any x in list: condition` and `count x in list: condition`, by element; `all k in indices(list): condition` and the same for `any` and `count`, by index. `all` and `any` are `Bool`, `count` an `i64`. The condition extends as far as an expression does, so `(all x in xs: x) and ready` needs its parentheses. The name can't be a parameter's, and `count` can't be inside another quantifier yet |
| Length and index | `length(list)`, `length(text)`, `list[k]`, `text[k]` |
| Text | `a + b` joins two texts; `decimal(n)` is an integer's decimal text; `slice(text, from, to)` and `starts_with(text, prefix)` |
| Records and variants | `Name { field: value, … }`, `value.field`, `Variant(field: value, …)`, `match value { \| Pattern => result … }` |
| Call | `name(label: value, …)`; labels are required when the function has more than one parameter. A body or a decision table can call any function of its program; a specification and an example's arguments can't yet. A function calls itself only with a `decreases` measure, and functions that call each other are rejected |

A call is proved through the callee's contract, never its body: the caller
must meet the callee's `requires` wherever the call runs, and knows of the
result only what the callee's `ensures` say. Changing a callee's body alone
leaves its callers' proofs current; changing its contract doesn't.

A chain of conditions, and a call that labels each of its arguments:

```accord
fn grade(score: i64, pass: i64, merit: i64) -> Text
    requires pass <= merit
{
    if score >= merit { "merit" }
    else if score >= pass { "pass" }
    else { "fail" }
}

example grade(score: 72, pass: 50, merit: 70) == "merit"
```

Blocks are expressions: the last expression is the block's value. There is no
`return`: an early exit is a decision table. A block can stand wherever an
expression can, such as a `match` row, and can open with `let`s:

```accord
fn spread(low: i32, high: i32) -> i32
    requires low <= high and high - low <= 1000
{
    let width = high - low
    width + width
}
```

- `let name = value` names `value` for the rest of its block; each `let`
  reads the ones before it. A block ends in its value, after its `let`s.
- The value's type is its own: a `let` gives its value no context, so
  `let n = 5` is an error, as a literal with no type around it is.
- The name can't hide a name in scope (a parameter, `result`, an earlier
  `let`, a quantifier's or a pattern's), and is in scope only in the rest of
  its block. `let` is a reserved word.
- A `let`'s value runs once, whether or not its name is read, and its
  obligations hold where it is written. Proofs read the value wherever the
  name is, so renaming a `let` changes no evidence.
- A line that starts with an operator continues the expression before it,
  so `let a = b` followed by a line `- c` binds `b - c`.
- An `init` or an event opens with `let`s too, before its `next` and in
  either branch of an `if`. A field's name is in scope there, so a `let`
  can't take one.

## Effects

A function that touches anything outside its own values lists what, after
its result type; a function with no list is pure, as every function was
before stage 12 (syntax decision 13):

```accord
fn status(ok: Bool) -> i32 / { stderr }
    ensures result == 0 or result == 1
{
    if ok { 0 } else { 1 }
}
```

- An effect is one of `stdin`, `stdout`, `stderr`, `files`, `env` and
  `exit`, each listed once. Nothing is inferred, and there are no handlers.
- A function calls only functions whose effects are within its own list; a
  pure function is within every list. A call outside that is an error that
  names the missing effect, in a body, a decision table or a clause.
- A spec function, a machine's `init`, event or observer, and an `example`
  touch nothing: a spec function or a machine member can't have a list, and
  an example can't call a function that has one.
- A function with effects has a contract about the values it returns, proved
  as any other's. The operations that reach outside Accord are the
  runtime's ([below](#runtime-declarations)); `accord build` writes a
  function with effects as an `async` TypeScript function
  ([TypeScript output](../typescript.md#effects-and-the-runtime)).
- A function's effects are part of its identity: listing one more changes
  its hash, and a pure function's hash is what it was.
- `/` is a symbol for this list; as division it isn't supported yet.

## Runtime declarations

What Accord can't write, the runtime provides (brief decision 5): reading
input, writing output, opening files. Each operation is declared in Accord
source, with its types and effects and nothing else:

```accord
runtime type Chunks

enum Opened { File(chunks: Chunks), Missing(message: Text) }

runtime fn open_file(path: Text) -> Opened / { files }
```

- `runtime type Name` is a type whose values only the runtime makes. Accord
  passes them along, in parameters, fields and variants, and can't compare
  them or hold them in a list yet. A record or enum that can hold a runtime
  value, even in a nested field or a single variant, cannot be compared as
  a whole. Its other fields can still be compared when their types allow it.
- `runtime fn` has a signature and effects, an `intent` if wanted, and no
  contract and no body. A caller knows only its result's type: each call is
  a value of its own, so two reads of a byte may differ, while the copies a
  `let` makes of one call are that call's value.
- Nothing about the runtime is proved. The receipt lists each function that
  calls it, directly or not, as `runtime_trusted`, and doesn't count a
  runtime function as an unverified callee.
- A spec function, a clause and an `example` can't call the runtime, which
  only [`accord run`](../run.md) provides, with `main` as the one entry
  point: `fn main(args: List<Text>) -> i32`, with any effects, whose result
  is the exit code. `run` provides the declarations
  [its reference](../run.md#what-the-runtime-provides) lists, and rejects
  one it doesn't provide. A counterexample through a
  runtime call replays with the solver's value for it, since the runtime
  may give any value of its type.
- `runtime` is a reserved word, and a runtime declaration can't be `pub`.
  `accord build` provides the same declarations `accord run` does, in a
  module it writes beside the program's, `accord-runtime.ts`.

## Records, variants with fields and `match`

Accepted for stage 11 ([#83](https://github.com/sequelcore/accord/issues/83)),
syntax decisions 8 to 10. `accord check` checks them; `accord build` doesn't
write them as TypeScript yet, and refuses a program that declares a record or
a variant with fields, or uses `match`.

```accord
/// Where a count may fall.
enum Bound { Unbounded, Below(limit: i64), Between(low: i64, high: i64) }

/// A count and the bound it must keep.
record Gauge {
    bound: Bound,
    level: i64,
}

fn within(gauge: Gauge) -> Bool
    ensures gauge.bound == Unbounded implies result
{
    match gauge.bound {
        | Unbounded                => true
        | Below(limit)             => gauge.level < limit
        | Between(low: a, high: b) => a <= gauge.level and gauge.level <= b
    }
}

example within(gauge: Gauge { bound: Below(limit: 5), level: 4 }) == true
```

- **A variant with fields** is built like a call: `Below(limit: 5)`, bare
  where its enum is known and `Bound.Below(limit: 5)` where it isn't. Its
  labels follow call labels: optional for one field, required for more, in
  any order. A variant without fields is written as before.
- **A record's value** names every field once, in any order: there is no
  shorthand and no empty record, so `Name {` followed by `field:` is always a
  record and `if x == On { On }` stays a block. `value.field` reads a field.
- **Records and variants are immutable values.** `==` and `!=` compare them
  field by field.
- **`match`** has the rows of `decide`, and is an expression, in code and in
  specifications. Each row names a variant of the value's enum, every
  variant once: there is no catch-all, and a variant left out or named twice
  is an error that names it. A pattern binds a single field by position,
  `Below(limit)`, and several by label, `Between(low: a, high: b)`; `_`
  binds nothing, and a variant with fields lists each. A name it binds can't
  hide a name in scope. A row's arithmetic, calls and indexing run only when
  its variant is the value's, and their obligations hold only there.
- **A type can't contain itself yet**, directly or through others, and a
  machine's state and parameters can't hold a record or a variant with
  fields yet.
- `match` is a reserved word.

## Machines

Accepted for stage 10 ([#82](https://github.com/sequelcore/accord/issues/82)).
`accord check` checks a machine, and `accord build` writes a `pub` machine
as TypeScript once every obligation is proved. A machine is a state, the ways it starts, the events
that move it, and what must hold in every state it reaches:

```accord
/// A failed model call, retried within a budget and a time window.
pub machine ProviderRetry {
    intent "Retry a failed model call at most three times within its window, and never call again after cancellation."

    state {
        phase: RetryPhase,
        retries: i32,
        calls: i32,
        stopped: Bool,
        calls_at_stop: i32,
    }

    init start() {
        next {
            phase: Failed,
            retries: 0,
            calls: 1,
            stopped: false,
            calls_at_stop: 0,
        }
    }

    event schedule()
        requires phase == Failed
    decide {
        | not stopped and retries < 3 => next { phase: Waiting, retries: retries + 1 }
        | otherwise                   => next { phase: Ended }
    }

    event start_call()
        requires phase == Waiting and not stopped
    {
        next { phase: Calling, calls: calls + 1 }
    }

    event cancel()
        requires not stopped
    {
        next { stopped: true, calls_at_stop: calls }
    }

    invariant cancel_stops_calls: stopped implies calls == calls_at_stop

    helper invariant calls_follow_retries: calls <= retries + 1
}
```

| Form | Meaning |
| --- | --- |
| `machine Name { … }` | A `state`, at least one `init`, its events, observers, invariants and helper invariants. `pub` exports it to TypeScript. Its `intent` is about the machine |
| `state { field: Type, … }` | The fields: fixed-width integers, enums and `Bool`s |
| `init name(params) clauses body` | A way to start. Its `next { … }` lists every field |
| `event name(params) clauses body` | A transition. Its `requires` say when it is allowed and which parameters it takes |
| `next { field: value, … }` | The state after the event. A field it doesn't list keeps its value, and every expression in an `init` or event, conditions and observer calls included, reads the state before it. `next { }` changes nothing |
| `fn name(params) -> Type` inside a machine | An observer: a pure function of the state, with the usual clauses. Events and observers can call it; an invariant can't, as no specification can call a function |
| `invariant name: condition` | A claim about every reachable state: proved inductive with the helper invariants, or refuted by a trace from an `init` |
| `helper invariant name: condition` | A condition proved with the invariants so they can be proved inductive. The receipt reports it as support, not as a claim, and the boundary checks it like an invariant |

- An `init` or event takes `intent` and `requires` only; it has no `result`.
  Its body is a block that ends in `next { … }`, after any `let`s and through
  `if`, which always has an `else`, or a decision table whose rows give
  `next { … }`.
- A parameter can't share a field's name, and `next` is reserved, so no
  field or parameter can use it.
- Each event is proved to be allowed in some reachable state, as each row of a
  decision table is proved reachable.
- A machine's example names it, its events one per line, and what holds after:

  ```accord
  example ProviderRetry
      start()
      schedule()
      start_call()
      gives phase == Calling and calls == 2
  ```

## Feeding input to a machine: `fold`

Accepted for stage 12 ([decision 14](#decisions)). The runtime reads an
input one chunk at a time and gives each chunk to a machine's event:

```accord
runtime type Chunks

runtime fn stdin_chunks() -> Chunks / { stdin }

fn lines() -> i64 / { stdin }
    ensures result >= 0
{
    match fold chunk in stdin_chunks() from Counter.start(): take(chunk: chunk) {
        | Ended(counts)                          => counts.lines
        | Interrupted(state: counts, message: _) => counts.lines
    }
}
```

- `fold chunk in chunks from M.init(…): event(chunk: chunk)` starts the
  machine `M` with the init, its arguments given as a call's, then applies
  the event to each chunk in order until the input ends. `chunks` is a value
  of a runtime type, and each chunk is `Bytes`. The event takes one
  parameter, a `Bytes`, and is given the chunk itself.
- Copies of the `Chunks` from one successful `open_file` share a read
  position. When a read observes the end of the file, the runtime closes
  the file. All copies stay at the end even if more bytes are appended.
  Open the file again to read its current contents from the beginning.
  Stopping early with `until` does not by itself mean a read reached the end.
- It gives a `Fed<M>`: `Ended(state: M)` when the input ended, or
  `Interrupted(state: M, message: Text)`, with the state after the last chunk,
  when a read failed. Inside `Fed<M>`, `M` is a record of the machine's
  fields; a machine's state is a type nowhere else.
- The repetition is the runtime's, not a loop in Accord, so it needs no
  `decreases`. The init's `requires` must hold of its arguments, an obligation
  of the function the `fold` is in, as a call's is.
- A proof knows of the state a `fold` gives only that it meets every
  invariant and helper invariant, whichever way the input ended. That rule is
  trusted, not proved: it rests on the machine's own obligations and on the
  runtime checking each chunk against the event's `requires` before applying
  it; a chunk that breaks it stops the run. The receipt lists each function
  that holds a `fold`, directly or not, as `fold_trusted`.
- A `fold` reads input, so only an ordinary function with effects can hold
  one: not a spec function, a clause, a machine's member or an example.
- Holding the chunks is the permission to read them. The effect is checked
  where they are opened: `stdin_chunks()` needs `stdin`, `open_file` needs
  `files`. A function that is given chunks may read them whatever its
  effects, so a function declaring only `stdout` can count the lines of a
  file another function opened. One `Chunks` type serves every source, so
  one `fold` reads standard input or a file.
- A `match` on a value that may touch the world, a `fold` or a call to a
  function with effects, evaluates it once, as a `let` would.
- `fold` is a reserved word; `from` isn't. `accord build` writes a `fold`
  as a loop that waits on each chunk.

### Threading a state through a step

Accepted for stage 12 ([decision 17](#decisions)). The other form of `fold`
hands each item of an input to a function with effects, the step, and
threads a state, a record, from one call to the next:

```accord
runtime type Items

runtime fn items(chunks: Chunks, separator: u8) -> Items

record Tally {
    names: i64,
    stopped: Bool,
}

fn counted(r: Tally, name: Text) -> Tally / { stdout }
    requires 0 <= r.names and r.names < 1000
    ensures r.names <= result.names and result.names < 1000
{
    let written = if length(name) <= 100 { write_stdout(text: name + "\n") } else { false }
    Tally { names: if r.names < 999 { r.names + 1 } else { r.names }, stopped: not written }
}

fn names() -> i64 / { stdin, stdout }
    ensures 0 <= result and result < 1000
{
    let first = Tally { names: 0, stopped: false }
    match fold name in items(chunks: stdin_chunks(), separator: 0) from r = first: counted(r: r, name: name) until r.stopped {
        | Ended(last)                         => last.names
        | Interrupted(state: last, message: _) => last.names
    }
}
```

- `fold name in items from r = first: step(r: r, name: name, …) until
  condition` names the state `r` and starts it at `first`. It calls the
  step once per item, in order, giving it the state and the item, and gives
  the state the call returns to the next call. The two forms differ in what
  takes each piece: a machine's event, which takes a chunk, or a function
  given the state named after `from`, which takes an item.
- `items(chunks, separator)` splits an input at each `separator` byte, which
  it drops. A separator at the end of the input ends the last item and
  starts no empty one; one at the start gives an empty first item. Each item
  is a `Text`: one that isn't UTF-8, or holds a character beyond U+2FFFF,
  stops the run with exit 4, as such an argument does.
- Each item is handed to the step as its separator arrives, not once the
  input ends, and each write the step makes reaches its stream before the
  call returns.
- `until`, which may be left out, is checked after each step, and a
  traversal it stops gives `Ended` with that state. It reads only the
  state, so it can't touch the world.
- It gives a `Fed<R>`, `R` the record the step returns: `Ended(state: R)`
  when the input ended or `until` held, or `Interrupted(state: R, message:
  Text)` when a read failed.
- The step is an ordinary function that returns a record. It takes the
  state once, by its name, and the item once, as a `Text`. Its other
  arguments are computed once, before the first item, so none may read the
  state or the item. The source must be `Items`.
- The step's `requires` on the state must hold of `first`, an obligation of
  the function the `fold` is in, and its `ensures` must give them again, an
  obligation of the step. That is all a proof knows of the state the `fold`
  gives. The rule is trusted, not proved: it rests on those obligations and
  on the runtime checking each item against the step's `requires` before the
  step takes it; an item that breaks it stops the run. The receipt lists
  each function that holds such a `fold` as `fold_trusted`, as it lists a
  machine's.

## Files, folders and packages

A file is a program on its own. A folder is one package: every `.accord`
file directly in it sees every other's declarations, and a name declared in
two of them is an error. A subfolder is a package of its own. `accord check
<file>` checks the file alone; `accord check <folder>` checks the folder's
package, with every package it imports, and reports each definition with its
file. A file that uses a declaration from its folder is checked through its
folder.

A package that imports another, or is imported, has an `accord.toml` that
names it and lists the packages it imports, each with its folder relative to
the `accord.toml`'s:

```toml
[package]
name = "main"

[dependencies]
review = { path = "../review" }
```

A package's name is lowercase letters, digits and `_`, starting with a
letter. A dependency is listed under the name its own `accord.toml` gives
it. Anything else in an `accord.toml` is an error.

```accord
import review

fn label(arm: review.Arm) -> Text
{
    review.name(arm)
}
```

- `import name` lines begin a file, and reach a listed package's `pub`
  declarations as `name.declaration`: a function `review.name(arm)`, a type
  `review.Arm`, a variant `review.Arm.Code`, a record `review.Pair { … }`. A
  variant is still written bare where its type is known.
- Only a `pub` declaration is reached from another package. A `pub`
  declaration names only types other packages can name too: a `pub`
  function's parameters and result, a `pub` record's fields and a `pub`
  enum's variants' fields name no type that isn't `pub`.
- An importer knows a `pub fn` by its contract and a `pub spec fn` by its
  body, as a caller in the same package does. Changing a `pub spec fn`'s body
  can break an importer's proof.
- A dependency's name is written only as `name.declaration`, and only in a
  file that imports it. It names no value, field or declaration in its
  package.
- A package imports only what its own `accord.toml` lists. Packages that
  import each other are an error, and so are two folders that hold packages
  of one name.
- A runtime declaration belongs to the program's root package: an imported
  package declares none.
- Checking a package checks every package it imports, in one receipt. An
  imported declaration is named after its package, as `review.name`, and its
  file is named after its package, as `review/review.accord`.

## Names and layout

- Functions, parameters and values are `snake_case`; types and variants are
  `PascalCase`.
- One canonical layout, as above: four-space indentation, a parameter per
  line when they don't fit on one, aligned arrows in decision tables,
  trailing commas in multi-line lists.

## Decisions

Accepted on 2026-11-07:

1. **Specifications use `implies` and no equivalence operator.** An
   equivalence is written as two `implies`, or as a decision table. Every
   model in the probe found `<==>` the hardest symbol, and equivalences are
   what decision tables replace.
2. **Labels are required at call sites when a function has more than one
   parameter**, so `proof_outcome(false, true, true, true, 0, 3)` can't be
   written.
3. **`intent` is a clause inside the function**, so it can't drift away from
   the function it describes.
4. **`result` is a fixed name** for the value a function returns. Every model
   in both probes understood it.
5. **Variants are bare where the type is known.** Version 2 of the
   [comprehension check](comprehension-check/v2/README.md) compared bare,
   always-qualified and leading-dot variants; all three passed and read
   equally well, including two enums that share a variant name. The bare form
   is the shortest, and decision tables read most like their rule.

Accepted on 2026-11-08 ([#27](https://github.com/sequelcore/accord/issues/27)):

6. **A permitted freedom is the clause `open when condition`**, after
   `ensures`, so it sits beside the contract it relaxes and can't drift from
   it, for the same reason `intent` is a clause. An open case it doesn't cover makes the function
   incomplete, not failed: whether a freedom is intended is a person's
   decision.

Accepted on 2026-11-12 ([#82](https://github.com/sequelcore/accord/issues/82)):

7. **An event states its next state as `next { field: value }`**, and every
   expression in it reads the state before the event. In a
   [probe](probes/2026-11-12-machine-updates/README.md), every reader read
   that form so, while seven readers of eight read `field = value`, one
   update per line, as updating in order, and one read `field' = value` so.
   A program that reads a field after setting it means, in `next { … }`,
   what its readers expect. `helper invariant` keeps what supports a proof
   apart from what the machine claims, and every reader told the two apart.

Accepted on 2026-11-13 ([#83](https://github.com/sequelcore/accord/issues/83)),
for stage 11, and implemented. In a
[probe](probes/2026-11-13-structured-data/README.md), twelve readers read three
spellings of the SemVer comparator as Accord means them; an independent review
then found what the probe couldn't show, since its variants each had one field.

8. **A variant may carry fields,** declared `Numeric(digits: Text)` and built
   like a call, `Numeric(digits: "2")`, with decision 2's labels: optional for
   one field, required for more.
9. **`match` has the rows of `decide`:** `| Pattern => expr`. A pattern names
   the variant and binds its fields by position when it has one field,
   `| Numeric(d) => …`, and by label when it has more,
   `| Range(lo: a, hi: b) => …`, so fields can't be swapped by order. `_`
   binds nothing. A `match` must cover every variant, with no catch-all and
   no repeated variant; a miss is a compile error that names the variant.
   A binding can't hide a name in scope, as a quantifier's can't.
10. **A record is declared `record Name { field: Type, … }` and built with
    braces,** `Version { major: 1, … }`, like `state` and `next`. A record
    value always names every field: no shorthand and no empty literal, so
    `Name {` followed by `field:` is always a record and `if x == On { On }`
    stays a block. A record is an immutable value; `==` compares it, and a
    variant, field by field.
11. **`spec fn` declares a specification function:** callable only from
    `requires`, `ensures`, `decreases` and other spec functions, and absent
    from the generated TypeScript. Its integers are mathematical, as in
    `requires` and `ensures`, and it has no `requires`: its body must be
    defined for every input. Recursion in `fn` and `spec fn` needs
    `decreases`, a clause after `requires`.
12. **`length` and `<` on `Text` count and compare code points,** as the
    solvers do; the generated TypeScript uses its own helper, since
    JavaScript's `.length` and `<` use UTF-16 code units.

Accepted on 2026-11-29 ([#96](https://github.com/sequelcore/accord/issues/96)),
for stage 12, and implemented. In a
[probe](probes/2026-11-29-effects-and-input/README.md), twenty-one model
readers read three versions of a reduced `wc`. Every version was read as
Accord means it, apart from one question whose edit also created mutual
recursion; the rule written before the runs chose the effect list by one
reply on that question, and the maintainers applied it as written.

13. **A function's effects follow its result type,** `-> i32 / { stdin,
    stdout }`, from the closed list of the
    [native code constraints](native-code-constraints.md) (row 2). A
    function without a list is pure. A function may call only functions
    whose effects are within its own list, and an error names the effect
    that is missing. An event and an observer take no list.
14. **The runtime feeds input to a machine with `fold`:**
    `fold chunk in chunks from Counter.start(): take(chunk: chunk)` starts
    the machine with the `init`, applies the event once per chunk until the
    input ends, and gives `Ended(state)`, or `Interrupted(state, message)`
    with the state after the last chunk when a read fails. The repetition is
    the runtime's, not a loop in Accord, so it needs no `decreases`. When a
    chunk would break the event's `requires`, the check at the boundary
    fails with `RangeError`.
15. **`let name = value` binds a name in a block,** one per line before the
    block's last expression, which is its value. It is how an effectful body
    orders its calls. A name it binds can't hide a name in scope.

Accepted on 2026-11-30, for stage 12, after the
[research](text-escapes.md) it rests on:

16. **A text literal has escapes, and an unknown one is an error:** `\n`,
    `\t`, `\r`, `\"`, `\\` and `\u{…}`, the escape SMT-LIB's strings use.
    A control character or one that changes the direction text is shown
    in is written only as its escape.

Accepted on 2026-12-02, for stage 12, after a
[probe](probes/2026-12-02-effectful-traversal/README.md) in which
twenty-three model readers read three versions of a reduced `wc
--files0-from`. None misled; the rule written before the runs kept the
first by one reply, and the maintainers accepted it:

17. **`fold` also hands items to a function with effects:** `fold name in
    items from r = first: visited(r: r, name: name) until r.stopped` names
    the state `r`, starts it at `first`, and calls the step once per item as
    it arrives, giving the state the call returns to the next. `until`, which
    may be left out, is checked after each step, and a traversal it stops
    gives `Ended` with that state. The step's `requires` must hold of
    `first`, and its `ensures` must give it again; that is all a proof knows
    of the result. The repetition is the runtime's, as in decision 14.

Accepted on 2026-12-03, for stage 13
([#142](https://github.com/sequelcore/accord/issues/142)), after a
[probe](probes/2026-12-03-two-spellings/README.md) in which models wrote the
same tasks in Accord's spelling and in two others, and seven of the
programs rejected in Accord's spelling chained conditions as `else if`:

18. **Conditions chain as `else if`, and only so.** `else { if … }`, an
    `else` block that holds only an `if`, is an error that names
    `else if`, so a chain has one spelling. With no formatter, the parser
    keeps it.

Accepted on 2026-12-03, for stage 13
([#142](https://github.com/sequelcore/accord/issues/142)), after a
[probe](probes/2026-12-03-generics-imports-maps/README.md) in which eight
models read a reduced E2 scorer in three spellings. Every spelling was read
as meant, and the rule written before the runs kept the first. Maps and
sets are implemented, with the four statements below in the reference, and
so are packages, as decision 20 states them; type parameters are not yet:

19. **A package's declarations are reached as `package.name`,** the
    separator a field and a qualified variant already use. **A map or set
    gains an entry through `insert(map, key, value)` and
    `insert(set, value)`,** which give a new value and leave their argument
    unchanged. Type parameters follow the name, as `fn largest<T>(xs:
    List<T>) -> T`. When this is implemented, the reference states four
    things readers had to guess:
    - `keys` and iteration give entries in the built-in order, not the
      order they were inserted;
    - the built-in order, with an enum and a record as examples;
    - `insert` leaves its argument unchanged;
    - a lookup's key, like `requires`, is proved when the program is
      checked, not tested when it runs.

Proposed on 2026-12-04, for stage 13
([#142](https://github.com/sequelcore/accord/issues/142)), from how Silk
(`silk.toml`), Roc (a package header), Lean (Lake's `require`) and Gleam
(`gleam.toml`) find a package: each lists a dependency by name, with its
place relative to the package that lists it, and none finds one by where its
folder sits.

20. **A package's `accord.toml` names it and lists what it imports,** each
    `name = { path = "folder" }`, and a file reaches a listed package with
    `import name`. A dependency's name is reserved in its importer, so
    `review.name` is never a field of a value. Other sources, such as a Git
    revision, are additions to the listing; anything an `accord.toml` doesn't
    define is an error until then.
