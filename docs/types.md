# Types and values

Built-in and declared types can take type arguments, as in `List<Text>` and
`Maybe<Bool>`. A [type parameter](#type-parameters) names a type that can
vary from one call to another.

| Type | Holds | Written |
| --- | --- | --- |
| `Bool` | `true` or `false` | `true` |
| `i32`, `i64` | a signed integer of that width | `42`, `-7` |
| `u8` | a byte, from 0 to 255 | `255` |
| `Rat` | an exact rational number | `ratio(1, 3)` |
| `Text` | a sequence of characters (code points) | `"read"` |
| `List<T>` | a sequence of values of type `T` | `["read", "grep"]`, `[]` |
| `Bytes` | an immutable sequence of `u8` | `[104, 105]` |
| `Map<K, V>` | a value of type `V` for each key of type `K` | `Map.empty` |
| `Set<T>` | values of type `T`, each once | `Set.empty` |

You declare the rest as [records and enums](#records-enums-and-match).
[Semantics and limits](semantics.md) has the rules a proof relies on: how
large each value can be, what the solvers assume, and where a proof can stay
undecided.

## Type parameters

A function, enum or record declares its parameters between `<` and `>`.
Give each type argument in declaration order when naming a type. At a
function call, Accord infers the arguments from the values and expected
result. A bare variant or an empty collection needs a known type. If a
literal leaves the call ambiguous, a function with concrete parameter
types can supply the context.

```accord
enum Maybe<V> { Absent, Present(value: V) }

fn find<K: Ord, V: Eq>(m: Map<K, V>, k: K) -> Maybe<V>
    ensures (k in m) implies result == Present(value: m[k])
    ensures not (k in m) implies result == Absent
{
    if k in m { Present(value: m[k]) } else { Absent }
}

fn flag(m: Map<i64, Bool>, k: i64) -> Maybe<Bool> {
    find(m: m, k: k)
}

example flag(m: Map.empty, k: 0) == Absent
example flag(m: insert(Map.empty, 0, false), k: 0) == Present(value: false)
```

`K: Ord` gives map keys their built-in order. The clauses compare values of
`Maybe<V>`, so they need `V: Eq`. The body alone needs no bound on `V`.
Returning `Present(value: false)` distinguishes a stored flag from a missing
key. The same distinction holds for a stored empty list.

- `Eq` allows `==`, `!=` and membership in a list. Equality of a composite
  value needs equality of the components it compares.
- `Ord` includes `Eq` and allows ordered comparisons, map keys and set
  elements. Lists, bytes, maps and sets have no order. Record and variant
  fields must themselves have an order for their enclosing type to have one.
- These are the only bounds. The compiler supplies the comparisons. A
  program cannot declare its own instances. Runtime handles cannot serve
  as type arguments.
- A recursive call preserves its type arguments. A call that replaces
  `T` with `List<T>` would require an unbounded family of functions.
  Concrete calls use specialized copies in the interpreter, TypeScript
  and native code. Maps and sets are represented differently in
  [TypeScript](typescript.md#maps-and-sets) and [native code](native.md#how-it-runs).

See [verification results](receipt.md#generic-proofs) for what a single
proof says about all these calls.

## Integers

- Arithmetic that could leave the range of its type is an obligation, so a
  program can't overflow. The obligation holds under the conditions that make
  the operation run: only the branch of an `if` that runs, and only the
  decision table row that decides. Both operands of `and` and `or` must stay
  in range, whatever the other's value.
- `u8` is an integer like `i32` and `i64`, with the same rules, and mixes with
  neither.
- An integer literal takes its type from its context, as a bare variant does
  (`n > 0`). In code that runs, it must fit that type.
- In `requires` and `ensures`, integer arithmetic is mathematical: it never
  overflows, so a specification can state `a + b > a` without caring about
  width, and its literals needn't fit a width.

## Exact rationals

A `Rat` has an arbitrary-precision numerator and a positive denominator.
They have no common factor greater than one. Zero is always `0/1`.
Equality and order are mathematical, so `ratio(1, 2)` and `ratio(2, 4)`
are the same key in a map or set.

- `rat(n)` converts an `i64` exactly. `ratio(num, den)` divides two
  `i64` values exactly, including when the denominator is negative.
- `parse_rat(text)` returns a `List<Rat>` with one value on success and
  an empty list on failure. It accepts an optional minus sign followed by
  ASCII digits, optionally followed by a decimal point or slash and more
  digits. A zero denominator, whitespace, exponents and extra characters
  fail. No conversion uses floating point.
- `format_rat(value, places)` returns fixed-point `Text` with exactly
  `places` decimal places. It rounds to nearest, breaking ties toward the
  even last digit. At two places, `1/8` gives `"0.12"` and `3/8` gives
  `"0.38"`. Rounded zero has no minus sign.

The checker proves that each divisor is nonzero and that `places` is an
`i64` between 0 and 1000 inclusive. Use division, `ratio` and `format_rat`
in bodies and `ensures`, where these obligations can be checked.
Solvers reason about arithmetic over the reals. A witness must replay
with exact rational values. Proofs do not interpret the characters that
`parse_rat` reads or that `format_rat` writes.

For a magnitude at most 10^1000, the checker allows up to `places + 1003`
code points for the number. This covers a carry, the sign and the decimal
point. The bound is a [formatting assumption](design/measurements/2027-01-01-rational-text/README.md).
The checker still has to prove the length of the whole line.

## Text

| Write | Means |
| --- | --- |
| `"read"` | A text. Escapes: `\n` (line feed), `\t` (tab), `\r` (carriage return), `\"`, `\\` and `\u{1F600}` (one to six hex digits). |
| `a == b`, `a != b`, `a < b` | Equality, and the order by code point. |
| `length(t)` | The number of code points, an `i64`: `length("😀")` is 1. |
| `a + b` | The two texts joined. |
| `t[k]` | A text holding the one code point at index `k`, counting from 0. |
| `slice(t, from, to)` | The code points from `from` up to `to`, not included. |
| `starts_with(t, prefix)` | Whether `t` begins with `prefix`. |
| `decimal(n)` | The decimal text of an integer of any width: `decimal(-42)` is `"-42"`. |

- `t[k]` and `slice` are obligations that the positions lie within the text.
- `all`, `any` and `count` don't range over a text. To scan one, write a
  recursive function over `t[k]`.

[Text in Semantics and limits](semantics.md#text).

## Lists

| Write | Means |
| --- | --- |
| `["read", "grep"]`, `[]` | A list. A literal takes its element type from its context where its elements don't give it, as `[]` always does. |
| `a == b`, `a != b` | Equality. |
| `x in list` | Whether `x` is one of the elements. It binds like a comparison, so `not tool in readers` needs no parentheses. |
| `length(list)` | The number of elements, an `i64`. |
| `list[k]` | The element at index `k`, an `i64` from 0. |
| `for x in list: value`, `sum`, `group`, `sort` | A list, total, map or ordering built from the elements ([building values](expressions.md#building-values)). |

- Always supply the element type, as in `List<i64>` or `List<List<Text>>`.
  Use `Bytes` for a sequence of `u8` values. A runtime type can't be a list
  element.
- `list[k]` is an obligation that `k` is in range wherever the index is
  evaluated, in code or in an `ensures`. A `requires` or `open when` can't
  index a list yet.

[Lists in Semantics and limits](semantics.md#lists).

## Bytes

A list literal whose elements are `u8` is `Bytes`, written where its type is
known (`[104, 105]`, `[]`). `List<u8>` isn't a type. `length`, indexing, `==`,
`in`, `all`, `any` and `count` work on it as on a list, by element or by index: `byte in [9, 10, 13,
32]` asks whether `byte` is one of them. `accord build` writes it as a
`Uint8Array` ([TypeScript output](typescript.md)).

## Maps and sets

| Write | Means |
| --- | --- |
| `Map.empty`, `Set.empty` | An empty map or set. Its type comes from where it is written. |
| `insert(map, key, value)`, `insert(set, value)` | A new map or set; the argument is unchanged. A key already in a map takes the new value. |
| `key in map`, `value in set` | Whether it is there. |
| `length(map)`, `length(set)` | The number of keys. |
| `map[key]` | The key's value. That the key is in the map is an obligation, proved when the program is checked, not tested when it runs. |
| `keys(map)`, `keys(set)` | A list of the keys in the built-in order, not the order they were inserted: the keys of a map given 3 and then 1 are `[1, 3]`. |
| `a == b` | Two maps are equal when they hold the same keys and the same value at each key; two sets when they hold the same values, whatever order these were inserted in. |

- `K` and `T` need the [built-in order](#the-built-in-order), so they hold no
  list, and neither holds a runtime value.
- See the limits on maps and sets in
  [TypeScript](typescript.md#unsupported-programs) and [native code](native.md).

[Maps and sets in Semantics and limits](semantics.md#maps-and-sets).

## Records, enums and `match`

Use a record for named fields and an enum for alternatives. A `match`
handles each alternative.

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

| Write | Means |
| --- | --- |
| `Name { field: value, … }` | A record's value. It names every field once, in any order. |
| `value.field` | The value of one field. |
| `Passed`, `ProofOutcome.Passed` | A variant: bare where the type is known, qualified where it isn't. |
| `Below(limit: 5)`, `Bound.Below(limit: 5)` | A variant with fields, built like a call. |
| `match value { \| Pattern => result … }` | One row per variant of the value's enum. |

- **Records.** There is no shorthand and no empty record, so `Name {`
  followed by `field:` is always a record and `if x == On { On }` stays a
  block.
- **Variants.** The canonical form uses the bare variant wherever it can, so
  a qualified variant appears only where it is needed. A variant's labels
  follow call labels: optional for one field, required for more, in any
  order.
- **Outside Accord.** A variant may give its value outside Accord as a
  string, `A = "A_VALUE"`; otherwise it is its name in `snake_case`. No two
  variants of an enum share a value.
- **Values.** Records and variants are immutable values. `==` and `!=`
  compare them field by field.
- **`match`** has the rows of `decide`, and is an expression, in code and in
  specifications. Each row names a variant of the value's enum, every
  variant once. There is no catch-all, and a variant left out or named twice
  is an error that names it.
- **Patterns.** A pattern binds a single field by position, `Below(limit)`,
  and several by label, `Between(low: a, high: b)`. `_` binds nothing, and a
  variant with fields lists each. A name a pattern binds can't hide a name in
  scope, or be the name of a pure function with no parameters in its package:
  `Below(cap)` binds `cap`, and doesn't compare the field with `cap()`.
- **Obligations.** A row's arithmetic, calls and indexing run only when its
  variant is the value's, and their obligations hold only there.
- **Limits.** A type can't contain itself yet, directly or through others,
  and a machine's state and parameters can't hold a record or a variant with
  fields yet. `match` is a reserved word.

[TypeScript output](typescript.md) shows how `accord build` represents these
values.

## The built-in order

`<`, `<=`, `>` and `>=` compare values in the built-in order:

| Type | Order |
| --- | --- |
| Integers | By value. |
| `Bool` | `false` before `true`. |
| `Rat` | By numerical value. |
| `Text` | By code point, one character at a time; a text comes before any longer one it begins. |
| Enums | Variants in the order they are declared; two values of the same variant by their fields, the first that differ deciding. |
| Records | By their fields in the order declared. |

With `enum Arm { Code, Specification, Review }`, `Code < Review`. With
`enum Bound { Open, Below(limit: i64) }`, `Open < Below(limit: -5)` and
`Below(limit: 2) < Below(limit: 3)`. With `record Slot { day: i32, hour: i32 }`,
`Slot { day: 1, hour: 9 } < Slot { day: 2, hour: 1 }`.

Lists have no order yet and runtime types have none, nor does any type that
holds either.
