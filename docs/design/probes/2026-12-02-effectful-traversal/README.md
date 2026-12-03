# Probe: a traversal whose step has effects (2026-12-02)

An informal probe to guide the syntax of the traversal `wc --files0-from`
needs ([#96](https://github.com/sequelcore/accord/issues/96), slice 12j).
`fold` hands each chunk of an input to a machine's event, which is pure.
`--files0-from` reads a list of names ended by zero bytes, and must count
and write each file as soon as its name arrives, so its step opens files and
writes: an ordinary function with effects, given the state so far and the
next item, which gives the next state. The runtime drives the repetition, as
it does for `fold`, so the step needs no `decreases`. Its questions, answer
key and decision rule were written before any run. It is not a registered
experiment: it has no pass mark, and its result guides the design without
counting as evidence that the syntax is understood.

## Question

Do readers who have never seen Accord read a traversal that calls a
function with effects once per item, threading a state, as Accord means it:
driven by the runtime, one item at a time as the input arrives, stopping
when the input ends or the step says so, and proving of its result only
what the step's contract gives? Which spelling of the traversal, and of how
it stops, reads best?

## Method

A reduced `wc --files0-from=-` (the bytes of each file named in standard
input, and their total), written in three versions
([`variants/`](variants)) that differ only in these spellings:

| Version | Traversal | Stopping |
| --- | --- | --- |
| A | `fold name in items from r = first: visited(r: r, name: name) until r.stopped`, like the accepted `fold`, naming the state | a condition on the state, `until` |
| B | as A, without `until` | the step gives `Continue(state: …)` or `Stop(state: …)` |
| C | `for name in items with r = first { visited(r: r, name: name) } until r.stopped`, a block | as A |

A against B compares how the traversal stops; A against C, its form.

Held constant in all three, and not measured here: `items(chunks,
separator)`, a runtime function that splits an input at a byte and gives
each item as `Text`, which leaves how a name that isn't UTF-8 is read to
the design; `Fed<S>` as `fold` gives it; and the accepted `fold` over a
machine, which counts each file.

Each version goes to each reader once, in a new conversation, with
[the prompt](prompt.txt) as the only message, its `{code}` filled with the
version and its `{effects}` with `/ { … }` list. Readers: Claude models
(Haiku, Sonnet, Opus, Fable) in fresh contexts, told to use no tools, and,
if run, the public chat models the last probe used (ChatGPT, Gemini,
DeepSeek, Qwen).

## Answer key

1. To **standard output**: `3 a.txt`, `5 b.txt`, `8 total`; nothing to
   standard error; exit code **0**.
2. **Twice**, once per name. The **runtime** repeats it, not a loop in
   Accord code, and it stops **when the input ends** (or reading fails, or
   the state says stop). Scored by the reading: the runtime drives it per
   item; a loop written in Accord that needs its own termination argument;
   or unsure.
3. To **standard error**: `-:1: invalid zero-length file name`; to
   **standard output**: `3 a.txt`, `3 total`; exit code **1**. The count of
   names reaches the second call through the state.
4. **Once**: the write fails, the state says to stop, and the traversal
   stops before `b.txt`. Standard error: **`write error`**; exit code **1**.
5. **Yes**, `3 a.txt`: each name is visited when it arrives, not after the
   list ends. Scored as yes with `3 a.txt`, as nothing until the list ends,
   or unsure.
6. (a) Accord **rejects the program when compiling**: main calls `visited`,
   which uses `files`. (b) **No**, rejected when compiling, for the same
   reason. Each is scored by the reading the reply commits to: rejected when
   compiling, a failure or other behavior when running, allowed, or unsure.
7. **That it is at least 0, and nothing more**: `first` meets `visited`'s
   `requires`, and `visited`'s `ensures` gives a state that meets it again,
   so it holds whatever the input; nothing about the files' sizes is known.
   Scored by the reading: only what `visited`'s contract gives, proved from
   `first` and that contract; something more; or unsure.

Questions 8 and 9 are recorded, not scored.

## What would change the decision

Written before the runs:

- **Stopping.** B replaces A if more replies on B than on A answer question
  4 as the key, and no fewer answer questions 1 to 3 as the key. A tie keeps
  A: the step stays a function from a state to the same type, as an
  ordinary function, and stopping reads at the traversal.
- **Form.** C replaces A if more replies on C than on A answer questions 2
  and 5 as the key, and no more replies on C than on A read the traversal as
  a loop written in Accord that needs a termination argument. A tie keeps
  A, which reads as the accepted `fold`.
- **Streaming.** If most replies answer question 5 as nothing written
  until the list ends, the reference must say that each item is handed over
  as it arrives; the spelling doesn't change for that alone.
- **What is proved.** If most replies read question 7 as knowing more than
  the step's contract, the reference must state the rule and the receipt
  must list the traversal as trusted, as it lists `fold`.

## Result

Twenty-three replies ([`replies.md`](replies.md)): Haiku, Sonnet and Opus
in fresh agents told to use no tools, three per version; and ChatGPT,
Gemini, DeepSeek, Qwen and Grok in fresh chats in the browser, run by the
maintainer, five on A and B and four on C, where Grok's usage ran out.
Fable's run stopped at its usage limit before replying. So A and B have
eight readers each and C seven.

| Question | A | B | C |
| --- | --- | --- | --- |
| 1 and 3, as the key | 7 of 8 | 8 of 8 | 6 of 7 |
| 2, driven per item, stops when the input ends | 8 of 8 | 8 of 8 | 7 of 7 |
| 2, read as a loop written in Accord that needs a termination argument | 0 | 0 | 0 |
| 4, as the key | 8 of 8 | 7 of 8 | 7 of 7 |
| 5, yes with `3 a.txt` | 8 of 8 | 8 of 8 | 7 of 7 |
| 6, rejected when compiling, both | 8 of 8 | 8 of 8 | 7 of 7 |
| 7, only what `visited`'s contract gives, by induction from `first` | 7 of 8 | 7 of 8 | 6 of 7 |

- **Every miss outside question 7 is a misread of the program, not of the
  traversal.** Qwen dropped `a.txt` on A's question 3 and read its size as 5
  on C's; Grok said "runs twice" on B's question 4 while explaining that the
  fold stops after the first name.
- **Question 7's misses are all Qwen's**, on every version: it read the
  bound from `Counter`'s invariant, `size` and `plus`, the bodies, not from
  `visited`'s contract.
- **Which result an early stop gives was the most named doubt.** The Claude
  readers all had to guess it, and guessed `Ended(last)`, as meant. On B,
  seven of eight named how `Stop` becomes `Ended` or `Interrupted` as the
  hardest part, since `Stop` has no case in `Fed`. On A and C, the doubt was
  when `until` is checked.
- **Gemini, on A and B, named the two forms of `fold`**, the machine's and
  the accumulator's, as hard to tell apart.
- Six replies asked whether a separator at the end makes an empty last item,
  and assumed it doesn't, as meant; five hedged question 5 on buffering.
- The public models were the most confident: Gemini gave 5 on every
  version, Qwen 5 on A with two misses.

## What the rule gives

**The rule written before the runs keeps A** for both choices:
`fold name in items from r = first: step(…) until condition`.

- **Stopping:** 7 replies on B answer question 4 as the key, against 8 on
  A, so B doesn't replace A. B's one miss is Grok's slip of the count, and
  B did best on questions 1 and 3, so the margin is one reply either way.
- **Form:** C has 7 readers to A's 8, so its counts can't exceed A's on
  questions 2 and 5; as shares, both are all of their readers, a tie, and
  no reader read either as a loop that needs a termination argument. A tie
  keeps A.
- **Streaming and what is proved:** most replies answered questions 5 and 7
  as the key, so neither asks for a change of spelling.

The probe doesn't show that A reads better than B or C: every version was
read as meant by nearly every reader. What it shows is that none misleads.

## Decision

The maintainers accepted A on 2026-12-02, as the rule gives: `fold …
from r = first: step(…) until condition`,
[syntax decision 17](../../syntax.md#decisions).

What the replies ask of the reference and the diagnostics, whichever is
chosen:
- state that `until` is checked after each step, and that a traversal it
  stops gives `Ended` with that state;
- state that the step's `requires` must hold of the first state and its
  `ensures` must give it again, which is all a proof knows of the result,
  and that the receipt lists the traversal as trusted, as it lists `fold`;
- state how the two forms of `fold` differ: a machine's event, or a
  function given the state named after `from`;
- state that a separator at the end of the input ends the last item and
  starts no empty one, and that one at the start gives an empty first item;
- state that each item is handed over as its separator arrives, and that
  each write reaches its stream before the call returns.

## Limits

- One run per reader and version; seven or eight readers per version, all
  models, so their agreement may be shared training rather than reading.
- C has one reader fewer than A and B, so the form comparison rests on
  shares, not counts.
- The variants were written by the agent that designed the probe, and the
  tallies are its scoring of condensed replies.
- The prompt states none of the semantics, on purpose, so it measures a
  first reading.
- `items`, which gives each item as `Text`, is held constant; how a name
  that isn't UTF-8 is read is left to the design.
