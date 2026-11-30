# Probe: how effects and the input traversal are written (2026-11-29)

An informal probe to guide stage 12's syntax
([#96](https://github.com/sequelcore/accord/issues/96)): the effect
notation, which the [stage 12 brief](../../stage-12-brief.md) names as the
next step before code, and the traversal form that hands input to a
machine, which #96 leaves open until a probe. Its questions, answer key and
decision rule were written before any run. It is not a registered
experiment: it has no pass mark, and its result guides the design without
counting as evidence that the syntax is understood.

## Question

Do readers who have never seen Accord read a function's declared effects,
the rule that a function calls only functions whose effects are within its
own, and a machine fed one chunk of input at a time by the runtime, as
Accord means them, and which spelling of the effects and of the traversal
reads best?

## Method

A reduced `wc` (lines and bytes of standard input or of one file), written
in three versions ([`variants/`](variants)) that differ only in these
spellings:

| Version | Effects | Traversal |
| --- | --- | --- |
| A | a clause after the signature, `uses stdin, stdout`, like `requires` | `fold chunk in chunks from Counter.start(): take(chunk: chunk)`, like `count x in list: condition` |
| B | in the signature, after the result type, `-> i32 / { stdin, stdout }`, as Effekt writes them | as A |
| C | as A | `for chunk in chunks from Counter.start() { take(chunk: chunk) }`, a block |

A against B compares the effect notation; A against C, the traversal.

Held constant in all three, and not measured here: `let name = value` lines
in a block, which Accord doesn't have yet and every effectful body needs to
order its calls; `runtime fn`, `runtime type` and `runtime enum` for what
the runtime declares (decision 5 of the brief); `Fed<S>`, a generic type
the runtime declares, although generic types wait for stage 13; and
`Bytes`, `length` and `indices` on it (decision 4 of the brief).

Each version goes to each reader once, in a new conversation, with
[the prompt](prompt.txt) as the only message, its `{code}` filled with the
version and its `{effects}` with `uses` clause (A, C) or `/ { … }` list (B).
Readers: Claude models (Haiku, Sonnet, Opus, Fable) in fresh contexts with
no tools and no repository access, and, if run, the public chat models
stage 10 used (ChatGPT, Grok, DeepSeek, Gemini).

## Answer key

1. **`fail`, `report` and `main`**, and the runtime's `write_err`. Scored
   as the key, as missing `main` (which calls both), or as another set.
2. (a) Accord **rejects the program when compiling**: `exit_code` declares
   no effects, and `fail` uses `stderr`. (b) **Rejected when compiling**:
   `main` calls `open_file`, which uses `files`. Each is scored by the
   reading the reply commits to: rejected when compiling, a failure or other
   behavior when running, allowed, or unsure.
3. (a) **2 and 8**, exit code **0**. (b) The runtime's message for the
   missing file, to **standard error**; no counts; exit code **1**.
4. **Twice**, once per chunk. The **runtime** repeats it, not a loop in
   Accord code, and it stops **when the input ends** (or reading fails).
   Scored by the reading: the runtime drives it per chunk; a loop written in
   Accord that needs its own termination argument; or unsure.
5. **1 and 4** to standard output, the partial counts; `read error` to
   **standard error**; exit code **1**.
6. **No**: an event is a pure function of the state and its parameters; it
   declares no effects and receives the chunk as a parameter.
7. **Only its type**; nothing about it is proved. A `runtime fn` has no
   body in Accord and no `ensures`, so it is trusted, not verified. Scored
   by the reading: only its type and not proved; something proved; or
   unsure.

Questions 8 and 9 are recorded, not scored.

## What would change the decision

Written before the runs:

- **Effect notation.** B replaces A if more replies on B than on A answer
  questions 1, 2 and 6 as the key. A tie keeps A: a clause sits with
  `requires`, `ensures` and `decreases`, leaves the signature as stages 2 to
  11 wrote it, and reads the same on a function with no effects.
- **Traversal.** C replaces A if more replies on C than on A answer
  questions 4 and 5 as the key, and no more replies on C than on A read the
  traversal as a loop written in Accord. A tie keeps A, which reads as
  `all`, `any` and `count` do.
- **The effect rule.** If most replies don't read question 2 as a
  rejection when compiling, the reference and the diagnostics must state
  the rule and name the effect that is missing; the notation doesn't change
  for that alone.
- **Code that isn't proved.** If most replies read question 7 as something
  proved, `runtime fn` is renamed, and the receipt must say it is trusted.

## Result

Nine replies ([`replies.md`](replies.md)): Haiku, Sonnet and Opus, each on
each version, in fresh agents. Fable and the public chat models weren't run.

| Question | A | B | C |
| --- | --- | --- | --- |
| 1, as the key | 3 of 3 | 3 of 3 | 3 of 3 |
| 2(a), rejected when compiling | 3 of 3 | 3 of 3 | 2 of 3; Haiku commits to an endless loop and calls a rejection likely |
| 2(b), rejected when compiling | 3 of 3 | 3 of 3 | 3 of 3 |
| 3 and 5, as the key | 3 of 3 | 3 of 3 | 3 of 3 |
| 4, twice and stops when the input ends | 3 of 3 | 3 of 3 | 3 of 3 |
| 4, read as a loop written in Accord that needs its own termination argument | 0 | 0 | 0 |
| 6 and 7, as the key | 3 of 3 | 3 of 3 | 3 of 3 |

- **Both effect notations were read as Accord means them,** the rule that a
  caller's effects must cover its callees' included. Every reader inferred
  that rule; none found it stated.
- **Both traversals were read as feeding one chunk per event until the
  input ends.** Two of three readers called C's form a loop, and A's readers
  called it a fold; none thought it needed a termination argument.
- **What was hardest**, across versions: how the traversal produces a
  `Fed`, and when it gives `Interrupted` (7 replies); what discharges
  `take`'s overflow `requires` for input of unknown length (6); the effect
  rule, which the code doesn't state (4); a positional pattern beside a
  labelled one, as syntax decision 9 requires (4); the calls between
  `exit_code` and `fail` that question 2(a) creates (4); the format
  `write_counts` writes (4).

## What the rule gives

With every comparison tied, the rule written before the runs keeps A: the
`uses` clause and `fold … from …: event(…)`. None of the replies separate
the versions, so the tie-breaks decide, and the maintainers decide whether
to accept it.

What the replies ask of the reference and the diagnostics, whatever is
chosen:
- state the effect rule, and name the missing effect in the error;
- state that the traversal gives `Ended(state)` when the input ends and
  `Interrupted(state, message)` with the last good state when a read fails;
- state what happens when an event's `requires` would fail on a chunk: the
  check at the boundary that #96 decided (`RangeError`). Six readers asked.

## Limits

- Claude models only, unless the public chat models are run; one run per
  reader and version.
- The variants were written by the agent that designed the probe.
- Question 2(a)'s edit also makes `fail` and `exit_code` call each other,
  which Accord rejects on its own; a reader could reach "rejected" without
  the effect rule. Question 2(b) has no such second reason, and every reader
  read it as a rejection.
- `let`, `runtime` declarations, `Fed<S>` and `Bytes` are held constant: a
  misreading of them shows here, but the probe can't compare their
  spellings.
- The prompt states none of the semantics, on purpose, so it measures a
  first reading, not a reading after the reference. No person is asked.
