# Contracts that say less than they read

A proof shows that code meets its contract as Accord reads it. A person can
read the same clause as a stronger promise, and accept something nobody
proved. This page lists the clauses where that happens: what each reads as,
what it means and what to write instead.

Use it to review a contract someone else wrote. Every entry comes from an
[audit](design/measurements/2026-12-25-contract-traps/README.md) that ran
each one, and names the conformance case that keeps its meaning fixed, in
`conformance/cases/`.

`accord check` reports some of these itself:

- An **open case** is an input for which the contract allows two results. It
  keeps a function from being verified.
- A **warning** appears in both [text views](receipt.md). It doesn't change
  standing or the exit code, and the [JSON receipt](receipt-json.md) doesn't
  hold it, so read the text view when you review.
- **Nothing** means the check passes with no sign of the gap. Look for these
  yourself.

## Conditions that never apply

An `implies` whose left side can't be true promises nothing.

| This reads as | It means | `accord check --verbose` says |
| --- | --- | --- |
| `requires quantity >= 1` with `ensures quantity == 0 implies result == 0`: a quantity of 0 gives 0 | Nothing. No caller may pass 0 (`misread-premise-excluded`) | A warning, and an open case where no other `ensures` limits the result (`misread-premise-alone`) |
| `ensures reading > 3000000000 implies result == 0`, for an `i32`: large readings give 0 | Nothing. No `i32` is that large (`misread-premise-width`) | A warning |
| `ensures state == Paid and state == Refunded implies result`: an order that is both is flagged | Nothing. `state` holds one value (`misread-premise-contradiction`) | A warning |
| `invariant locked_stays_shut: locked implies not opened`: a locked door stays shut | Nothing, when no event ever sets `locked` (`misread-premise-unreached`) | Nothing |
| `requires n > 0` and `requires n < 0`: two limits on the callers | No call is allowed, so every `ensures` is proved (`misread-requires-contradict`) | A warning |

The warning for an `implies` covers a function's `ensures`, where the left
side doesn't read `result`. For a machine, check that some event makes the
left side true, or write an example that reaches it.

## `implies` read the wrong way

| This reads as | It means | `accord check --verbose` says |
| --- | --- | --- |
| `ensures result implies n > 0`: `result` says whether `n` is positive | `result` may be `false` for a positive `n` too. Write `result == (n > 0)` (`misread-implies-one-way`) | An open case |
| `ensures a implies b implies result`: if `a` implies `b`, then `result` | `a implies (b implies result)`, so nothing is promised when `a` is false (`misread-implies-chain`) | An open case |

## Quantifiers

A quantifier's condition runs to the end of the expression, and `all` over
an empty list is true. Together they turn a check into no check:

```accord
fn unsigned_pass(scores: List<i64>, signed: Bool) -> Bool
    ensures result == all n in scores: n > 50 and signed
{
    all n in scores: n > 50 and signed
}

fn signed_pass(scores: List<i64>, signed: Bool) -> Bool
    ensures result == ((all n in scores: n > 50) and signed)
{
    (all n in scores: n > 50) and signed
}

example unsigned_pass(scores: [], signed: false) == true
example signed_pass(scores: [], signed: false) == false
```

| This reads as | It means | `accord check --verbose` says |
| --- | --- | --- |
| `all n in scores: n > 50 and signed`: every score passes, and it is signed | `signed` is asked once for each score, so never for an empty list. Write `(all n in scores: n > 50) and signed` (`misread-quantifier-and`) | Nothing |
| `any n in codes: n == 0 implies result`: one zero makes `result` true | `codes` isn't empty, and some code is nonzero or `result` is true. Write `(any n in codes: n == 0) implies result` (`misread-quantifier-implies`) | Nothing |
| `result == all r in reviews: r`: the reviewers approved | True with no reviews at all. Add `length(reviews) > 0` (`misread-all-of-nothing`) | Nothing |
| `ensures all r in result: r > limit`: the result holds the values over the limit | `[]` meets it. Say also what must be in the result (`misread-all-of-result`) | An open case |
| Equal lengths, and each list's elements in the other: the same elements in another order | `in` ignores how often an element occurs, so `[a, b, b]` stands for `[a, a, b]`. Compare a `count` for each element (`misread-same-members`) | An open case |

## Integers

Arithmetic in a contract is [mathematical](types.md#integers): it never
wraps, whatever its operands' width. A test for wraparound is therefore
never true:

```accord
fn wraps(a: u8, b: u8) -> Bool
    ensures result == (a + b < a)
{
    false
}

fn past_a_byte(a: u8, b: u8) -> Bool
    ensures result == (a + b > 255)
{
    a > 255 - b
}

example wraps(a: 255, b: 1) == false
example past_a_byte(a: 255, b: 1) == true
```

| This reads as | It means | `accord check --verbose` says |
| --- | --- | --- |
| `result == (a + b < a)`: `result` says whether the sum wraps | Always `false`. Compare the sum with the width's limit (`misread-wraparound`) | Nothing |

## Decision tables

A row applies only where no row above it does. Alone, `blocked => Deny`
reads as a rule for every blocked payment:

```accord
enum Decision { Allow, Review, Deny }

fn payment(amount: i64, blocked: Bool) -> Decision
decide {
    | amount > 100 => Review
    | blocked      => Deny
    | otherwise    => Allow
}

example payment(amount: 200, blocked: true) == Review
```

| This reads as | It means | `accord check --verbose` says |
| --- | --- | --- |
| A row `blocked => Deny`: every blocked payment is denied | Only those no row above takes. Write `ensures blocked implies result == Deny`, and the check refutes this table (`misread-row-order`, `misread-row-order-fault`) | Nothing, unless no input at all reaches the row |
| Rows `amount != 5 => Allow`, then `amount >= 0 => Deny`: amounts from 0 are denied | Only 5 is. A row that one input reaches isn't reported (`misread-row-for-one-input`) | Nothing |

## Names

| This reads as | It means | `accord check --verbose` says |
| --- | --- | --- |
| `ensures is_sorted(…)`: the result is sorted | Whatever `is_sorted`'s body says. The receipt shows that body: read it (`misread-spec-fn-name`) | Nothing |
| `ensures result == at(xs: xs, k: k)`: the element at `k` | Outside the list, whatever `at` gives there, since a spec function has a value for every input (`misread-spec-fn-default`) | Nothing |
| `Between(low: high, high: low) => low <= high`: the fields in order | The field `high` is at most the field `low`: a label names the field, and the name after it is new (`misread-pattern-labels`) | Nothing |
| Two names that look alike, such as `a` and the Cyrillic `а`: one name | Two (`misread-look-alike-names`) | Nothing |

Accord rejects the names a reader would surely take for something else:

- a parameter written twice (`parameter-twice`, `machine-parameter-twice`);
- a parameter, a machine's field or a bound name that is also a variant or a
  type (`parameter-named-as-variant`, `parameter-named-as-type`);
- a type parameter that is also a declared type
  (`type-parameter-named-as-type`, `enum-parameter-named-as-type`,
  `record-parameter-named-as-type`);
- a function named as a variant (`function-named-as-variant`);
- a pattern's name that is also a pure function with no parameters:
  `Below(cap)` would match any limit, not the one `cap()` gives
  (`match-binder-named-as-function`).

## Text and characters

| This reads as | It means | `accord check --verbose` says |
| --- | --- | --- |
| `role != "admin"`: `admin` is refused | Nothing of the kind, when the literal ends in a character with no width, such as U+200B (`misread-unseen-character`) | Nothing |
| Two texts that look the same are equal | An `é` written as one code point differs from an `e` and an accent (`misread-composed-accent`) | Nothing |
| `a < b`: dictionary order | Order by code point, where `"Zebra"` comes before `"apple"` (`misread-text-order`) | Nothing |
| A clause on its own line after a comment | Part of the comment, when only a carriage return separates them (`misread-comment-return`) | Nothing. The receipt lists no such clause |
| Code shown after a comment | Part of the comment, when it holds a character that changes direction (`misread-comment-direction`) | Nothing. The receipt lists no such clause |

Compare the clauses in the receipt with those in your editor. An editor that
shows invisible characters finds the rest.

## What verified leaves out

| This reads as | It means | `accord check --verbose` says |
| --- | --- | --- |
| `double` is verified: it doubles | With no `ensures`, only that it stays in range (`misread-no-ensures`) | `no_postcondition`, among what isn't proved |
| The intent is what was proved | Nothing checks an [intent](contracts.md#clauses) (`misread-intent`) | `intent_alignment`, for every function |
| `example pick(0) == 5`: `pick(0)` is 5 for its callers | It is what this body gives. A caller knows only the `ensures` (`misread-example`) | A caller that relies on it is a [weak callee](checking.md#weak-callee) case |
| `ensures result implies n > 0` with `open when n >= 0`: free at 0 only | Free for every `n` from 0, so `false` is always right. A freedom hides each open case it covers (`misread-freedom`) | The freedom, listed |
| A verified machine keeps its rules | With no `invariant`, it states none (`misread-machine-no-rules`) | Nothing |
| `event cancel()`: the job stops | Whatever its `next` says. An invariant limits the states, not what an event does. Write an example that runs the event and says what holds after (`misread-event-name`) | Nothing |
| `save` has the effect `files_write` and gives `true`: the text was written | It may write files. An effect list says what can happen, and no clause can say what did (`misread-effect`) | Nothing |
