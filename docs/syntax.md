# Syntax

Start with the complete example below or [run your first program](run.md#count-seats).
The [coding agent reference](LLM.md) covers the language and commands on one
page. For details, use the links below.

| Page | Covers |
| --- | --- |
| [Functions and contracts](contracts.md) | Clauses, decision tables, recursion and spec functions |
| [Types and values](types.md) | Integers, text, lists, bytes, maps, sets, records, enums and `match` |
| [Expressions](expressions.md) | Operators, `if`, quantifiers, building values with `for`, `sum`, `group` and `sort`, calls, blocks and `let` |
| [Effects and input](effects.md) | Effect lists, `input` included, runtime declarations, capabilities and their providers, and reading input with `fold` |
| [Machines](machines.md) | State, events, invariants and machine examples |
| [Files and packages](packages.md) | Folders, `accord.toml` and `import` |
| [Semantics and limits](semantics.md) | What a proof relies on, and the limits on values, recursion and nesting |

[Concepts](concepts.md) defines the terms these pages use.
[Syntax decisions](design/syntax-decisions.md) has the rationale and the
proposals.

## A complete example

This decision table classifies a proof attempt. The first matching row
determines the result.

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

The compiler proves that every input reaches a row and that each row is
reachable. It runs both examples. For a function with a contract and a
block body, see [Count seats](run.md#count-seats).

## Declarations

| Form | Meaning |
| --- | --- |
| `fn name(params) -> Type clauses body` | A pure, total function, with its [clauses](contracts.md#clauses) |
| `fn name<K: Ord, V>(params) -> Type clauses body` | A [generic function](types.md#type-parameters), with the type arguments inferred at each call |
| `record Name<T> { field: T }`, `enum Name<T> { A, B(value: T) }` | A generic type, used as `Name<Bool>` or with another argument |
| `spec fn name(params) -> Type body` | A [spec function](contracts.md#spec-functions): a definition that only specifications call, never run as code |
| `record Name { field: Type, … }` | A type whose values have every one of the named fields |
| `enum Name { A, B, … }` | A type whose values are exactly the listed variants. A variant may carry fields: `B(field: Type, …)` ([records, enums and `match`](types.md#records-enums-and-match)) |
| `example call == value` | A concrete case, checked by running it. `example call with Name == value` chooses its [providers](effects.md#choosing-providers) |
| `machine Name { … }` | A [machine](machines.md): a state, the events that change it and its invariants |
| `runtime type`, `runtime fn` | An operation or a type the [runtime](effects.md#runtime-declarations) provides |
| `capability Name { … }`, `provider Impl for Name { … }` | [Operations](effects.md#capabilities-and-providers) with their contracts, and their implementation in Accord |
| `bundle Name { Cap = Impl, … }`, `bind main with Name` | A set of [chosen providers](effects.md#choosing-providers), and the program's choice |
| `/ { stdin, stdout }` after a function's result type | The [effects](effects.md#effects) it may have: `stdin`, `input`, `stdout`, `stderr`, `files_read`, `files_write`, `database_read`, `database_write`, `process`, `env` and `exit`, and the capabilities it uses. With no list it is pure |
| `pub` before a declaration | Reached from other [packages](packages.md), and a function or machine is exported from its file's [TypeScript module](typescript.md). Within a package every file sees every declaration either way |
| `import name` | At the top of a file: reaches the `pub` declarations of a listed package or the bundled `std`, as `name.declaration` ([packages](packages.md#import)) |
| `///` before a declaration | Documentation for people; never checked |

## Names and layout

- Functions, parameters and values are `snake_case`; types and variants are
  `PascalCase`.
- A function, event or `init` names each parameter once.
- The built-in functions `decimal`, `length`, `slice` and `starts_with`
  reserve their names. For example, use `let size = length(items)`.
- These keywords are also reserved anywhere a name is expected.
  `all`, `and`, `any`, `count`, `decide`, `else`, `ensures`, `enum`,
  `example`, `false`, `fn`, `fold`, `if`, `implies`, `import`, `in`,
  `indices`, `intent`, `let`, `match`, `not`, `open`, `or`, `otherwise`,
  `pub`, `requires`, `result`, `runtime`, `true` and `when`.
- A value's name, whether a parameter's, a machine field's or one a `let`,
  quantifier, pattern or `fold` binds, can't be a type of its package, nor a
  variant of its package or one that a package it lists, or `std` where it
  imports it, makes `pub`. Nor can a function be named as such a variant, or
  a type parameter of a function, enum or record as such a type. A reader
  would take one for the [other](misreadings.md#names).
- One canonical layout, as above: four-space indentation, a parameter per
  line when they don't fit on one, aligned arrows in decision tables,
  trailing commas in multi-line lists. [`accord fmt`](fmt.md) applies it.
