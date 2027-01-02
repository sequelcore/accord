# Expressions

| Kind | Forms |
| --- | --- |
| Logic | `and`, `or`, `not`; in `requires` and `ensures`, also `implies` |
| Comparison | `==` and `!=` on types that neither are nor contain runtime types. `<`, `<=`, `>` and `>=` also exclude lists, bytes, maps, sets and types containing them ([the built-in order](types.md#the-built-in-order)). Use `in` for list elements, map keys and set members |
| Arithmetic | `+`, `-`, `*`, and `-` before a value. `/` divides two [rational numbers](types.md#exact-rationals) exactly. Integer division and remainder are unsupported |
| Choice | `if condition { a } else { b }` ([conditions](#conditions)) |
| Quantifier | `all`, `any` and `count` over a list ([quantifiers](#quantifiers)) |
| Building | `for`, `sum`, `group` and `sort` over a list ([building values](#building-values)) |
| Length and index | `length(list)`, `length(text)`, `list[k]`, `text[k]` |
| Text | `a + b` joins two texts. Use `decimal(n)` to format an integer before joining it. `slice(text, from, to)` and `starts_with(text, prefix)` ([text](types.md#text)) |
| Records and variants | `Name { field: value, … }`, `value.field`, `Variant(field: value, …)`, `match value { \| Pattern => result … }` ([records, enums and `match`](types.md#records-enums-and-match)) |
| Call | `name(label: value, …)` ([calls](#calls)) |

## How operators group

Operators group from the loosest to the tightest: `implies`, `or`, `and`,
`not`, a comparison or `in`, `+` and `-`, `*` and `/`, then `-` before a value.

- `not ready or retries > 3 and stopped` reads as
  `(not ready) or ((retries > 3) and stopped)`.
- `implies` groups to the right: `a implies b implies c` is
  `a implies (b implies c)`.
- In contracts the left side guards the right. For `and` and `implies`
  the right side is needed only when the left is true, and for `or` only
  when it is false. This lets `k in m implies m[k] == v` guard a lookup.
  Executable `and` and `or` evaluate both sides.
- A comparison takes one operator, so `a < b < c` is an error. Write
  `a < b and b < c`.

## Conditions

`if` always has an `else`. `else if condition { … }` chains another
condition, and an `else` block that holds only an `if` is an error.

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

## Quantifiers

| Write | Means |
| --- | --- |
| `all x in list: condition` | Whether every element meets the condition, a `Bool`. |
| `any x in list: condition` | Whether some element does, a `Bool`. |
| `count x in list: condition` | How many elements do, an `i64`. |
| `all k in indices(list): condition` | The same by index, and so for `any` and `count`. |

- The condition extends as far as an expression does, so
  `(all x in xs: x) and ready` needs its parentheses.
- The name can't be a parameter's.
- `count` can't be inside another quantifier yet.

## Building values

| Write | Means |
| --- | --- |
| `for x in list: value` | A list holding `value` for each element, in order. |
| `for x in list where condition: value` | The same, for only the elements that meet the condition. |
| `sum x in list: value` | The total of an integer or `Rat` value over the elements, of the value's type. |
| `group x in list by key` | A `Map<K, List<T>>` from each key to the elements that give it, in their order. |
| `sort x in list by key` | The elements ordered by their keys, keeping elements with equal keys in their order. |

- Every form takes `where condition` before its `:` or `by`, and ranges over
  `indices(list)` as the quantifiers do. A range may also be `Bytes`, but
  `for` can't build `Bytes` yet.
- The key of `group` and `sort` has the
  [built-in order](types.md#the-built-in-order). A type parameter is a key
  only with an `Ord` bound.
- The condition and the value can't have effects, so they can't open a
  handle either.
- A call in the condition, the value or the key runs once per element. If it
  is to a [runtime function](run.md), or reaches one, every obligation of the
  function that holds the form is
  [unsupported](checking.md#outcomes), even when the runtime function has no effects, as
  `utf8` hasn't: Accord can't yet name a separate result for each element. A
  call in the list the form ranges over runs once and is allowed. So is a name
  bound with `let` before the form.
- A rational `sum` starts at `rat(0)` and has no width limit.
- An integer `sum` carries an obligation that every running total stays within its type. It
  needs induction, which the solvers don't do, so it stays undecided
  ([Lists in Semantics and limits](semantics.md#lists)).
- A form can't be inside a quantifier or another form, or in a
  specification, yet. Bind it with `let` and use the name.
- `for`, `where`, `sum`, `group`, `sort` and `by` stay usable as names: a
  form starts only where its word is followed by a name and `in`.
- A form over the result of another, through `let`, can leave its
  obligations undecided: the solvers have to chain the facts of both.

```accord
record Row { reviewer: Text, minutes: i64 }

fn long_tasks(rows: List<Row>, at_least: i64) -> List<Row>
    ensures all r in result: r.minutes >= at_least
    ensures all r in rows: r.minutes >= at_least implies r in result
{
    for r in rows where r.minutes >= at_least: r
}

fn by_reviewer(rows: List<Row>) -> List<Row>
    ensures length(result) == length(rows)
    ensures all r in rows: r in result
{
    sort r in rows by r.reviewer
}

example long_tasks(
    rows: [Row { reviewer: "a", minutes: 3 }, Row { reviewer: "b", minutes: 5 }],
    at_least: 4,
) == [Row { reviewer: "b", minutes: 5 }]
example by_reviewer(
    rows: [Row { reviewer: "b", minutes: 5 }, Row { reviewer: "a", minutes: 3 }],
) == [Row { reviewer: "a", minutes: 3 }, Row { reviewer: "b", minutes: 5 }]
```

## Calls

- Labels are required when the function has more than one parameter, as in
  `grade(score: 72, pass: 50, merit: 70)`.
- A body or a decision table can call any function of its program. A
  specification and an example's arguments can't call an ordinary function
  yet; a specification calls [spec functions](contracts.md#spec-functions).
- A function calls itself only with a
  [`decreases` measure](contracts.md#recursion), and functions that call each
  other are rejected.
- A call is proved through the callee's contract, never its body. The
  caller must meet the callee's `requires` wherever the call runs, and knows
  of the result only what the callee's `ensures` say.
- Changing a callee's body alone leaves its callers' proofs current.
  Changing its contract doesn't.

## Blocks and `let`

Blocks are expressions: the last expression is the block's value. There is
no `return`: an early exit is a decision table. A block can stand wherever
an expression can, such as a `match` row, and can open with `let`s:

```accord
fn spread(low: i32, high: i32) -> i32
    requires low <= high and high - low <= 1000
{
    let width = high - low
    width + width
}
```

- `let name = value` names `value` for the rest of its block. Each `let`
  reads the ones before it. A block ends in its value, after its `let`s.
- The value's type is its own: a `let` gives its value no context, so
  `let n = 5` is an error, as a literal with no type around it is.
- The name can't hide a name in scope: a parameter, `result`, an earlier
  `let`, a quantifier's or a pattern's. It is in scope only in the rest of
  its block. `let` is a reserved word.
- A `let`'s value runs once, whether or not its name is read. Its
  obligations hold where it is written, once, however often the name is
  read. The same operation written again after the `let` carries its own
  obligations.
- Proofs read the value wherever the name is, so renaming a `let` changes no
  evidence.
- A line that starts with an operator continues the expression before it,
  so `let a = b` followed by a line `- c` binds `b - c`.
- An `init` or an event opens with `let`s too, before its `next` and in
  either branch of an `if`. A field's name is in scope there, so a `let`
  can't take one.

An expression or a type may nest at most 128 levels deep
([nesting](semantics.md#nesting)).
