# Probe: type parameters, imports and maps (2026-12-03)

An informal probe of the syntax stage 13 adds
([#142](https://github.com/sequelcore/accord/issues/142)), the step the
[stage 13 brief](../../stage-13-brief.md) names before any code. The
meaning is decided:
- `Map` and `Set` are built in, immutable, and built only by insertion;
- type parameters take no constraints, and every value type has one total
  order;
- a folder is a package, and `import name` reaches its `pub` declarations,
  qualified by the package's name.

This probe asks whether readers read that meaning from the code, and which of
two spellings reads better at each of two open points. Its questions, answer
key and decision rule were written before any run. It is not a registered
experiment: it has no pass mark, and its result guides the design without
counting as evidence that the syntax is understood.

## Question

Do readers who have never seen Accord read the following as Accord means
them?
- A package's name before its declarations.
- A declaration without `pub` that another package can't reach.
- A map lookup whose key must be shown present.
- A map that `insert` doesn't change.
- Keys taken in the built-in order.
- A function with a type parameter that compares its values in that order.

Which spelling of the package qualifier, and of insertion, reads best?

## Method

A reduced version of the E2 scorer, the first program stage 13 rewrites, is
written in three versions ([`variants/`](variants)). It is two packages:
`review`, with the records and an order-generic `largest`, and `main`, which
imports it. The versions differ only in these spellings:

| Version | Package qualifier | A map or set with one more entry |
| --- | --- | --- |
| A | `review.name(arm)`, as a qualified variant is written (`Arm.Code`) | `insert(counts, arm, n)` |
| B | `review::name(arm)`, apart from a field or a variant | as A |
| C | as A | `with(counts, arm, n)`, a name that doesn't suggest a change in place |

A against B compares the qualifier; A against C, the name of insertion.
B and C are A with that one spelling replaced throughout.

Held constant in all three, and not measured here:
- type parameters written `<T>` after the function's name, as `List<T>`;
- `Map.empty` and `Set.empty`;
- a lookup `counts[arm]`, which, like a list's index, is an obligation that
  the key is present;
- `keys(counts)`, a list of the keys in order;
- built-in functions called without labels, as `length` and `slice` are.

The order the code relies on is the brief's: an enum orders by its variants'
declaration, a record by its fields in declaration order, a text by code
point.

Each version goes to each reader twice, each time in a new conversation,
with [the prompt](prompt.txt) as the only message: its `{code}` filled with
the version, `{pkg}` with the version's qualifier and `{insert}` with its
insertion. [`run.py`](run.py) sends it through OpenRouter, with no system
prompt and no tools, to eight models:
- `anthropic/claude-haiku-5.5`
- `anthropic/claude-sonnet-5.5`
- `openai/gpt-6-luna`
- `google/gemini-3.8-flash`
- `deepseek/deepseek-v4.1-flash`
- `qwen/qwen3.8-omni-flash`
- `mistralai/mistral-large-4-0`
- `z-ai/glm-5.3-flashx`

That makes 16 replies per version and 48 in all.

## Answer key

1. `code 2` then `review 1`, each line ended by a line feed. The keys are
   taken in the order the arms are declared, not the order they were
   inserted; `Specification` found nothing, so it has no line. Scored by
   the reading:
   - as the key;
   - lines in the order inserted (`review 1` first);
   - other.
2. `repeated` and a line feed: ana answered t1 twice, whatever the arm.
3. The **package**, or module, named `review`: the folder `review` that
   main.accord imports. Scored by the reading:
   - a package or module;
   - a value, object or record;
   - unsure.
4. **No.** `blank` isn't `pub`, so the program is **rejected when it is
   checked or compiled**. Scored by the reading:
   - rejected before it runs;
   - a failure when it runs;
   - allowed;
   - unsure.
5. The program is **rejected when it is checked or compiled**:
   `counts[arms[k]]` must be shown to have its key, and without that
   `requires` nothing shows it. Scored by the reading:
   - rejected before it runs;
   - a failure when it runs;
   - it runs, giving a default or no line;
   - nothing changes;
   - unsure.
6. `a[Code]` gives **1** and `b[Code]` **5**: insertion gives a new map
   and leaves `a` as it was. Scored by the reading:
   - as the key;
   - `a` changed in place (5 and 5);
   - other.
7. `Review`, the last declared, and the `Pair` with reviewer "ben" and
   task "t1": records compare by their first field first, and "ben" comes
   after "ana". Scored as both as the key, one, or neither.

Questions 8 and 9 are recorded, not scored.

## What would change the decision

Written before the runs:

- **Qualifier.** B replaces A if more replies on B than on A answer question
  3 as a package, and no fewer answer questions 1, 2 and 4 as the key. A
  tie keeps A: one separator for a field, a qualified variant and a
  package, as `Arm.Code` already uses.
- **Insertion.** C replaces A if more replies on C than on A answer
  question 6 as the key, and no fewer answer questions 1 and 2 as the key.
  A tie keeps A, the name Python, Java, Rust and Gleam give it.
- **Order.** If most replies miss question 1's order or question 7, the
  built-in order isn't what readers expect. That is evidence against the
  one-way part of decision 2, which goes back to the maintainers; the
  spelling doesn't change for it alone.
- **Visibility and obligations.** If most replies miss question 4 or 5,
  the reference must state the rule, and the diagnostics must name `pub`
  or the missing key; the spelling doesn't change for that alone.

The replies are scored against this key by an agent that sees each reply,
the key and the version it was given, and the tallies are checked against
the replies by hand where they decide a rule.

## Result

Not run yet.

## Limits

- Two runs per reader and version, all models, so their agreement may be
  shared training rather than reading.
- The variants were written by the agent that designed the probe. They are
  not checked by Accord, which doesn't parse these forms yet.
- The prompt states none of the semantics, on purpose, so it measures a
  first reading.
- The spellings held constant are not compared; an alternative to `<T>`,
  `Map.empty` or the lookup's obligation would need its own probe.
