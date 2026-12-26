# Functions and contracts

A function's clauses come between its signature and its body, in this order:
`intent` (at most one), `requires`, `ensures`, `open when`. Its body is
either a block `{ … }` or a [decision table](#decision-tables)
`decide { … }`. A function that calls itself also has one `decreases`
measure, after every `requires`.

## Clauses

| Clause | Meaning |
| --- | --- |
| `intent "…"` | What the function is for, in plain language. Nothing checks it. It belongs to the function it's written in. |
| `requires condition` | A condition callers must meet. Every call is an obligation to prove it. |
| `decreases measure` | Lets a function [call itself](#recursion). |
| `ensures condition` | A guarantee about `result`, the value the function returns. The body is an obligation to meet it. |
| `open when condition` | A [permitted freedom](#permitted-freedoms-open-when). |

Some clauses read as a stronger promise than they make.
[Contracts that say less than they read](misreadings.md) lists them.

### Permitted freedoms: `open when`

For inputs where an `open when` condition holds, any result the contract
allows is acceptable.

```accord
fn positive(n: i64) -> Bool
    ensures result implies n >= 0
    open when n >= 0
{
    n > 0
}
```

- It describes inputs, so it can't mention `result`. Like `requires`, it is a
  specification, with mathematical integers.
- A function may have several. An input is covered when any of them holds.
- The compiler reports an **open case**, an input for which the contract
  allows two different results, only where no `open when` covers it. The
  receipt lists every freedom declared, so an accepted freedom is never
  silent.

## Decision tables

```text
decide {
    | condition => result
    | otherwise => result
}
```

- Rows are tried from the top. The first whose condition holds gives the
  result.
- `otherwise` matches anything and, when present, is the last row.
- The compiler proves that every input meets some row, so `otherwise` is
  needed only when the rows above don't cover every input.
- The compiler reports any row whose condition can never be the first to
  hold.

## Recursion

```accord
fn steps(n: i32) -> i32
    requires 0 <= n and n < 1000
    decreases n
    ensures result == n
{
    if n == 0 { 0 } else { steps(n - 1) + 1 }
}
```

- `decreases measure` lets a function call itself. The measure is an
  integer, a specification with mathematical integers, so it can't mention
  `result`.
- A function has at most one, after every `requires`, and only a function
  that calls itself has one.
- At each call the function makes to itself, the measure of the call's
  arguments must be non-negative and smaller than its own. That is an
  obligation of its own: the recursion ends. The call is proved through the
  function's contract, as any call is.
- Functions that call each other are rejected, measure or not.

### Tail calls

A call a function makes to itself is in tail position when it is the last
thing the function does. It runs in the frame of the call it ends, in the
interpreter and in the generated TypeScript, so it takes no stack.

- The body, both branches of an `if`, each arm's result of a `match` and
  each row's result of a `decide` are tail positions, and so are those
  inside them.
- Both operands of `and` and `or` are always evaluated, so neither is a tail
  position.
- A call anywhere else waits for its value, so such calls nest, and the
  function has the [`stack_depth` obligation](semantics.md#stack-depth).

In `steps` the addition happens after the recursive call, so the call is
outside tail position. Remove `n < 1000` and the compiler refutes the stack
depth obligation with `n = 1000`.

## Spec functions

`spec fn` declares a function that a specification calls: a `requires`, an
`ensures`, a `decreases` measure or another spec function's body. Code never
calls one, it has no examples, and it is absent from the generated
TypeScript. Its values are mathematical, as in every specification: it never
runs, so it meets none of the limits that only running code has
([spec functions in Semantics and limits](semantics.md#spec-functions)).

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

### What it can call

A spec function calls only spec functions and built-ins. It may call itself,
with `decreases`, but spec functions that call each other are rejected. A
call it makes to itself passes each parameter that holds a list unchanged,
and it returns no list.

A machine's clauses can't call a spec function yet, nor can `accord build`
write a `requires` that calls one: the module would have to run it.

### What the compiler proves

A spec function has no `requires`, `ensures` or `open when`. Its body must
be defined for every input, so its obligations hold for every value of its
parameters, with nothing assumed of them:

- each index, slice and lookup is in range;
- each call to itself has a smaller, non-negative measure;
- a decision table has a row for every input and no row out of reach.

`first_true` checks `k < 0` itself for that reason. Being defined for every
input is all a spec function claims, so it is verified once these
obligations are proved, and when it has none
([standing](concepts.md#standing)).

### What callers can assume

In `accord check`, `find`'s `ensures` follows from one unfolding of
`first_true` and the contract of `find`'s own recursive call. See
[what Accord can prove](checking.md#what-accord-can-prove) for how
`accord diff` compares recursive definitions across revisions.

A caller's evidence covers every spec function its contracts reach, body
included, and its standing waits on theirs. While one isn't proved defined,
what the solvers alone conclude of the caller is
[blocked](checking.md#blocked), neither proved nor refuted.
