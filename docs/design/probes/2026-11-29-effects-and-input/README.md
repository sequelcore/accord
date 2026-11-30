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

Twenty-one replies ([`replies.md`](replies.md)), seven per version: Haiku,
Sonnet and Opus in fresh agents, and ChatGPT, Gemini, DeepSeek and Qwen in
fresh chats in the browser. Fable wasn't run.

| Question | A | B | C |
| --- | --- | --- | --- |
| 1, as the key | 6 of 7 | 6 of 7 | 6 of 7 |
| 2(a), rejected when compiling | 5 of 7 | 7 of 7 | 3 of 7 |
| 2(b), rejected when compiling | 7 of 7 | 7 of 7 | 7 of 7 |
| 3 and 5, as the key | 7 of 7 | 7 of 7 | 6 of 7 |
| 4, twice and stops when the input ends | 7 of 7 | 7 of 7 | 7 of 7 |
| 4, read as a loop written in Accord that needs its own termination argument | 0 | 0 | 0 |
| 6 and 7, as the key | 7 of 7 | 7 of 7 | 7 of 7 |
| 1, 2 and 6 all as the key | 5 of 7 | 6 of 7 | 3 of 7 |

- **Every miss on question 2(a) read the edit as endless recursion** at run
  time (ChatGPT on A and C, Qwen on A and C, Haiku and DeepSeek on C), not as
  an edit that compiles. No reply on B did. B's list sits in the result
  type, `-> i32 / { stderr }`, and Qwen on B read `exit_code`'s type as
  ruling the call out.
- **Question 1's misses were all Qwen's,** which counted only the functions
  that call `write_err` directly, on every version. DeepSeek listed `fail`
  and `report` first and `main` "only through them", on every version.
- **Both traversals were read as feeding one chunk per event until the
  input ends.** Six of C's seven readers called its form a loop, and A's
  called it a fold; none thought it needed a termination argument. One Qwen
  reply on C miscounted the bytes (7 for 8).
- **What was hardest**, across versions: the traversal form, and how it
  produces a `Fed` and when `Interrupted` (16 replies); the effect rule,
  which the code doesn't state (8); what discharges `take`'s overflow
  `requires` for input of unknown length (6, all Claude); a positional
  pattern beside a labelled one, as syntax decision 9 requires (4, all
  Claude); the calls between `exit_code` and `fail` that question 2(a)
  creates (4 as hardest, and named in most answers to 2(a)).
- Public models were the most confident: ChatGPT, Gemini and Qwen gave 5 on
  most versions, including Qwen's replies with misses.

## What the rule gives

**The rule written before the runs gives B for the effects, by one reply,
and keeps A's `fold` for the traversal.**

- **Effects:** 6 replies on B answer questions 1, 2 and 6 as the key,
  against 5 on A, so B's `-> T / { … }` replaces the `uses` clause. The
  whole margin is question 2(a), whose edit also creates mutual recursion
  (see Limits); without it, A, B and C tie at 6 of 7. A and C spell effects
  the same way and differ by 2 replies on that question, more than A and B
  do, so the margin is within what this probe can't tell from noise.
- **Traversal:** questions 4 and 5 tie at 7 of 7 on A and C, and no reader
  read either as a loop in Accord, so the tie keeps `fold`.

## Decision

The maintainers applied the rule as written on 2026-11-29, since setting
aside a rule written before the runs would let the result choose it:
effects after the result type, `/ { … }`, and `fold` for the traversal.
They also accepted `let name = value`, which every version held constant and
no reader named as hard. All three are
[syntax decisions 13 to 15](../../syntax.md#decisions).

What the replies ask of the reference and the diagnostics, whatever is
chosen:
- state the effect rule, and name the missing effect in the error;
- state that the traversal gives `Ended(state)` when the input ends and
  `Interrupted(state, message)` with the last good state when a read fails;
- state what happens when an event's `requires` would fail on a chunk: the
  check at the boundary that #96 decided (`RangeError`). Six readers asked.

## Limits

- One run per reader and version; seven readers per version, all models.
  ChatGPT, Gemini and DeepSeek showed no model name, and DeepSeek has no
  temporary chat, so its runs used new chats in the account.
- The variants were written by the agent that designed the probe.
- Question 2(a)'s edit also makes `fail` and `exit_code` call each other,
  which Accord rejects on its own, though the code doesn't say so. Six
  replies answered it as endless recursion, so it measures the effect rule
  and the recursion together. Question 2(b) has no second reason, and every
  reader read it as a rejection.
- The tallies are the designing agent's scoring of condensed replies; the
  full replies weren't kept in the repository.
- `let`, `runtime` declarations, `Fed<S>` and `Bytes` are held constant: a
  misreading of them shows here, but the probe can't compare their
  spellings.
- The prompt states none of the semantics, on purpose, so it measures a
  first reading, not a reading after the reference. No person is asked.
