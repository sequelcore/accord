# Replies, condensed

Each reply is condensed to what it committed to, question by question. Fable
wasn't run: its usage limit stopped the first attempt before a reply.

## A: `fold … from r = first: visited(…) until r.stopped`

**Haiku.** 1: `3 a.txt`, `5 b.txt`, `8 total` to stdout, exit 0, assuming no
empty item after the last separator. 2: twice; the fold over `items` drives
it; stops at the end of input, or at `until r.stopped`; a read failure gives
`Interrupted`. 3: as the key. 4: once; `until` ends the fold before `b.txt`;
`write error`; exit 1. 5: yes, `3 a.txt`, subject to buffering. 6: rejected
at compile time, both. 7: never negative, from the contracts; "proved only
if the verifier discharges those obligations". 8: 4 for 1–4, 3 for 5–7. 9:
what the code leaves to the runtime: a trailing empty item, whether `until`
gives `Ended` or `Interrupted`, buffering.

**Sonnet.** 1–6 as the key. 7: `0 <= last.bytes`, by induction from
`visited`'s `requires` and `ensures`, "inferring" the checker does it. 8: 4.
9: `fold … until`: whether `until` is checked after each step, whether the
fold carries the contract as an invariant; how `items` treats empty and
trailing items.

**Opus.** 1–6 as the key, noting the leading and trailing separator
assumption. 4: assumes an early stop ends as `Ended(last)`. 7: `>= 0` by
induction over the fold from `first` and `visited`'s contract; can't tell
whether the checker finds that invariant itself. 8: 4. 9: `fold … until`:
when the condition is checked, whether an early stop gives `Ended`, where
separators make items.

## B: the step gives `Continue` or `Stop`

**Haiku.** 1–6 as the key. 4: assumes `Stop` reaches main as `Ended(last)`,
"since `Fed` has no other case". 7: never negative from the contracts; a
hand check, not a machine-checked proof. 8: 4 for 1–3 and 6b, 3 for 4, 5, 7.
9: how `Stop` maps to `Fed`.

**Sonnet.** 1–6 as the key. 4: reads `Stop` as ending the fold as `Ended`.
7: `0 <= last.bytes`, proved statically from the contracts, assuming the
fold carries `visited`'s contract across steps. 8: 4. 9: the fold syntax:
`Interrupted` against `Ended`, and how `Stop` meets `Fed`.

**Opus.** 1–6 as the key. 4: assumes `Stop` ends the fold as
`Ended(state)`. 7: `0 <= last.bytes` by induction, each result meeting the
next call's `requires`; an inference. 8: 4, and 3 for 5, 7 and the `Stop`
mapping. 9: how `Continue` and `Stop` become `Ended` and `Interrupted`;
`Stop` has no case in `Fed`.

## C: `for … with r = first { visited(…) } until r.stopped`

**Haiku.** 1–6 as the key. 4: assumes an early stop from `until` arrives as
`Ended(last)`. 7: at least 0 from the contracts; "the proof is not
established by reading". 8: 4 for 1–4, 3 for 5, 6a and 7. 9: the `for …
until` construct: how an early stop maps to `Ended` or `Interrupted`.

**Sonnet.** 1–6 as the key. 2: a loop "feeding each result back in as r".
7: at least 0, "meant to be proved from the contracts", assuming the checker
carries it through the loop. 8: 4. 9: the loop: when `until` is checked,
whether a trailing empty item counts.

**Opus.** 1–6 as the key. 4: assumes `until` is checked after each step and
an early stop gives `Ended(last)`. 7: `>= 0` by induction, if the checker
uses `visited`'s contract as the loop invariant. 8: 4. 9: the loop and how
it ends: when `until` is checked, which result an early stop gives; then the
machine `fold` in `size`.

## Public chat models

Run by the maintainer in fresh chats in the browser, one per version.
Grok's usage ran out before version C.

### A

**Gemini.** 1–6 as the key. 7: `0 <= last.bytes`, by induction over the
fold from `first` and `visited`'s contract. 8: 5. 9: how `r = first` is
scoped to both the step and `until`, and telling the machine form of `fold`
from the accumulator form.

**Qwen.** 1, 2, 4–6 as the key. 3: `-: 1: invalid zero-length file name`,
then `0 total`, skipping `a.txt`. 7: `>= 0` from `Counter`'s invariant,
`size` and `plus`, and the record "always built from non-negative values",
not from `visited`'s contract. 8: 5. 9: that `until` ends the fold early.

**DeepSeek.** 1–6 as the key. 7: from `visited`'s postcondition, the first
state and `plus`, "preserved through the fold". 8: 4. 9: streaming of
`items` and `fold … until`, trailing separators, when `Ended` is given.

**ChatGPT.** 1–6 as the key. 7: provable from the contracts: zero at first,
`visited` requires and ensures nonnegative fields. 8: 4. 9: the `fold`,
which combines streaming, state, early stopping and `Ended`/`Interrupted`.

**Grok.** 1–6 as the key. 7: proved from `Counter`'s invariant and the
postconditions of `size`, `plus` and `visited`. 8: 4. 9: `fold … until`
with streaming items and the `stopped` flag.

### B

**Gemini.** 1–6 as the key. 7: proved statically from `first` and
`visited`'s `requires` and `ensures`. 8: 5. 9: the two forms of `fold`, and
`Next` unwrapped inside the fold rather than in explicit control flow.

**DeepSeek.** 1–6 as the key. 7: `0 <= last.bytes` and `0 <= last.names`,
from `first` and `visited`'s postcondition for `Continue` and `Stop`. 8: 5.
9: that `Stop` ends the fold normally and leads to `finish`.

**Qwen.** 1–6 as the key. 7: from `Counter`'s invariant, `size` and `plus`,
not `visited`'s contract. 8: 4. 9: the fold with `Next`, and how `Ended` and
`Interrupted` follow from `Stop`.

**Grok.** 1–3, 5, 6 as the key. 4: "runs twice (stops after the failed
write for a.txt)", a miss. 7: from `visited`'s ensures, kept by the fold's
`Continue` and `Stop` cases and the first `Run`. 8: 4. 9: fold, machine and
effects together.

**ChatGPT.** 1–6 as the key. 7: proved by the contracts: zero at first, and
`visited` keeps both cases nonnegative. 8: 4. 9: `fold`, which combines
`Continue`/`Stop` with `Ended`/`Interrupted`.

### C

**Gemini.** 1–6 as the key. 7: statically proved from `first` and
`visited`'s contract, threaded through the calls. 8: 5. 9: `for … with …
until` with the match on `Ended` and `Interrupted`, "unusually dense".

**ChatGPT.** 1–6 as the key. 7: "statically proved": the loop carries
`visited`'s guarantee forward. 8: 4. 9: the `for … with … until`
expression; telling `failed` from `stopped`.

**DeepSeek.** 1–6 as the key. 7: from `visited`'s postcondition, `plus` and
the first state. 8: 4. 9: trailing separators, and how `for … until`
meets the effects.

**Qwen.** 1, 2, 4–6 as the key. 3: `5 a.txt` and `5 total`, a misread of
the sizes. 7: from `Counter`'s invariant, `size` and `plus`. 8: 4. 9: `for
… with … until`: when the condition is evaluated and how state is threaded.
