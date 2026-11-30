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

Not run yet.

## Limits

- Claude models only, unless the public chat models are run; one run per
  reader and version.
- The variants were written by the agent that designed the probe.
- `let`, `runtime` declarations, `Fed<S>` and `Bytes` are held constant: a
  misreading of them shows here, but the probe can't compare their
  spellings.
- The prompt states none of the semantics, on purpose, so it measures a
  first reading, not a reading after the reference. No person is asked.
