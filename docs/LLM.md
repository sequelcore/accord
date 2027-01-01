# Coding agent reference

Write the contract before the body. Check the whole package after each edit.
Copy the three Accord fragments below into `seats.accord` in order.
Run `accord check seats.accord`. Both definitions should verify and both
examples should pass.

## Contracts

An Accord file contains declarations and examples. Use `//` for a comment,
`///` for documentation, `snake_case` for functions and values, and
`PascalCase` for types and variants. Start a function with its signature.

```accord excerpt
enum Availability { Available, Full }

fn availability(used: i32, capacity: i32) -> Availability
    requires 0 <= used and used <= capacity
    ensures used < capacity implies result == Available
    ensures used == capacity implies result == Full
```

Write [clauses](contracts.md) in this order. Omit any that don't apply.

- `intent "..."` describes the goal in unchecked prose.
- `requires` restricts inputs. Every caller must prove every precondition.
- `decreases n` permits self-recursion. On each recursive call the new
  integer measure must be nonnegative and strictly smaller. Mutual recursion
  is rejected. Non-tail calls also need a stack depth proof.
- `ensures` states a guarantee about `result`. Callers can rely only on
  the contract. A `weak callee` may need a stronger guarantee.
- `open when condition` permits multiple results on those inputs. All
  guarantees still apply. Use only for intended freedom. Outside it, two
  permitted results leave the check incomplete.

A body is a block or a decision table. Append this body to the signature.

```accord excerpt
decide {
    | used == capacity => Full
    | otherwise        => Available
}

example availability(used: 3, capacity: 3) == Full
```

The first matching row wins. Every admitted input must reach a row and every row
must win for some input. Optional `otherwise` goes last. An `example` runs
one pure call. A `spec fn` is for specifications only, must be defined for
every input and has no contract or examples. Ordinary functions can't be
called in specifications.

## Types and expressions

- [Blocks](expressions.md) bind immutable names with `let width = high - low`
  and end in a value. Omit semicolons and `return`. Label arguments to
  multi-parameter functions. A single argument may omit its label.
- Use `Bool`, `true`, `false`, `not`, `and`, `or`, `==` and `!=`. Write
  `0 <= i and i < length(xs)` for a range. In contracts, `p implies q`
  requires `q` only when `p` holds. Executable `and` and `or` evaluate both
  sides. Guard a lookup with `if k in m { m[k] } else { fallback }`.
- [Integers](types.md) are `i32`, `i64` and `u8`. Keep widths separate.
  Literals need type context, so `let n = 5` alone fails. Executable `+`,
  `-` and `*` must stay in range. Contract arithmetic uses mathematical
  integers. Use `Rat` and `ratio(1, 3)` for exact fractions. Integer division
  and remainder are unsupported.
- `Text` uses double quotes. Join with `+`, format integers with `decimal(n)`.
  `length(t)` counts code points. `t[i]` yields one as text. `slice(t, a, b)`
  excludes position `b`.
- Write `List<i64>` as `[1, 2]` and use `Bytes` for a sequence of `u8`.
  Indices are zero-based `i64`. Prove each index in range. List indexing
  is unavailable in `requires` and `open when`.
- Quantify with `all x in xs: x >= 0`, `any x in xs: x == 0` or
  `count i in indices(xs): xs[i] > 0`. In code, build a list with
  `for x in xs where x > 0: x` or total `Rat` values with `sum x in xs: x`.
  An undecided integer [sum bound](semantics.md) blocks `run` and `build`.
- Start a `Map<K, V>` or `Set<T>` with `Map.empty` or `Set.empty`.
  `insert(m, k, v)` and `insert(s, x)` return new values. `keys(m)` gives
  keys in order. Generic bounds are `T: Eq` for equality and `K: Ord`
  for ordering, map keys and set elements. `Ord` includes `Eq`.
- Declare `record Seat { row: i32 }`, build `Seat { row: 2 }` and read
  `seat.row`. For `enum Limit { Unlimited, Max(n: i32) }`, handle each
  variant once in `match cap { | Unlimited => true | Max(n) => used < n }`.

## Effects

Functions are pure unless they list [effects](effects.md) after the result
type, as in `fn main(args: List<Text>) -> i32 / { stdout }`. Include every
effect a callee declares. Examples, spec functions and machine members are pure.

Declare runtime operations without bodies, for example
`runtime fn write_stdout(text: Text) -> Bool / { stdout }`. Handle failure
explicitly. Accord trusts the runtime to return a value of the declared type
and respect its effects. A child launched with `process` runs outside those
restrictions. Use `fold` to consume input through a machine or step function.

## Machines

This [machine](machines.md) uses the earlier `Availability` type.

```accord excerpt
machine Room {
    state { used: i32, status: Availability }

    init start() { next { used: 0, status: Available } }

    event book()
        requires used < 1
    {
        next { used: used + 1, status: Full }
    }

    invariant bounded: 0 <= used and used <= 1
    invariant accurate: (status == Full) == (used == 1)
}

example Room
    start()
    book()
    gives used == 1 and status == Full
```

Each `init` sets every field. Events read the old state and keep omitted
fields. An observer is a pure `fn` inside the machine. Invariants must hold
initially and survive every allowed event. For `not inductive`, check whether
the reported state is reachable. A proved `helper invariant` can exclude it.

## Packages and commands

`accord init app` creates a [package](packages.md). Its direct `.accord` files
share declarations. A file checked alone sees no siblings. In `accord.toml`,
put `name = "app"` under `[package]` and `lib = { path = "../lib" }` under
`[dependencies]`. Start a file with `import lib` to use `pub` declarations
as `lib.name`. Bundled `import std` needs no manifest entry.

- [`accord check app`](receipt.md) needs Z3 and cvc5. Failures appear first.
  Add `--verbose` for the full review or [`--json`](receipt-json.md) for
  structured evidence. `--cross-check` runs machines against solver results.
- For `check`, exit 0 means `verified` or `no_postcondition`, 1 a failed check,
  3 incomplete or unverified, 2 bad usage and 4 rejected input or setup failure. Treat
  timeouts, solver disagreement and missing results as unresolved.
- [`accord run app Ada`](run.md) passes `["Ada"]` to `main` and returns its
  exit code. [`accord build app --out out`](typescript.md) writes TypeScript.
  Add [`--target native` or `--target c`](native.md) for an executable or C
  library. Run and build can succeed with open cases. Check separately.
- [`accord diff old.accord new.accord`](diff.md) compares files or folders.
  Exit 1 flags weakening, incomparable contracts or removal. Exit 3 means
  the comparison was inconclusive. Preserve the intended contract when fixing code.
- [`accord fmt app`](fmt.md) rewrites files recursively. Add `--check` to
  list changes without writing them.
