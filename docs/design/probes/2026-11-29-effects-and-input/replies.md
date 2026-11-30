# Replies

Twenty-one replies, condensed: nine from Claude models, then twelve from
public chat models. Each keeps the reader's answer to each question,
its values, and the reading it committed to. The readers were Claude Haiku,
Sonnet and Opus, each in a fresh agent told to read only its filled prompt
file and use no other tool; each used one read. Fable wasn't run.

## Version A

**Haiku.** 1: `write_err`, `fail`, `report`, `main`. 2: (a) the checker
should reject it, since `exit_code` has no `uses` and `fail` uses `stderr`
(the rule is inferred); if the check were bypassed, endless recursion. (b)
Doesn't compile. 3: (a) 2 and 8, exit 0. (b) The message to stderr, no
counts, exit 1. 4: twice; the `fold` repeats it; it stops when the runtime
has no more chunks, which the program doesn't prove. 5: 1 and 4 to stdout,
`read error` to stderr, exit 1; that the fold builds `Interrupted` is
inferred from the type. 6: no; there's no `uses`, only arithmetic. 7: only
its type; nothing proved; nothing shows `take`'s overflow `requires` is met.
8: 4. 9: the fold's `Interrupted` path; the calls between `exit_code` and
`fail`.

**Sonnet.** 1: `write_err`, `fail`, `report`, `main`. 2: (a) rejected at
check time; also circular. (b) Rejected. 3: (a) 2 and 8, exit 0. (b) The
message to stderr, no counts, exit 1. 4: twice; the `fold` repeats it;
stops at `Ended` or `Interrupted`. 5: 1 and 4, `read error` to stderr,
exit 1. 6: no; the runtime feeds the chunks to the fold. 7: only its type;
trusted, not proved. 8: 4; the rule in 2(a) is inferred. 9: what a
function with no `uses` may call; how `fold` ends and gives `Ended` or
`Interrupted`.

**Opus.** 1: `write_err`, `fail`, `report`, `main`. 2: (a) rejected before
it runs: an effect error. (b) Rejected. 3: (a) 2 and 8, exit 0 if the write
succeeds. (b) The message to stderr, no counts, exit 1. 4: twice; the
`fold` repeats it; stops at `Ended` or `Interrupted`. 5: `Interrupted` with
1 and 4, `read error` to stderr, exit 1. 6: no; the runtime does the reading
through the fold. 7: only its type; no body and no `ensures`, so trusted;
unclear how `take`'s `requires` is met across the fold. 8: 4. 9: the `fold`
line: nothing says it gives a `Fed<Counter>`, or what happens if `take`'s
`requires` would fail; one row binds by position, the other by label.

## Version B

**Haiku.** 1: `write_err`, `fail`, `report`, `main`. 2: (a) shouldn't
type-check; ignoring the rule, endless recursion. (b) Shouldn't type-check.
Both read from the declarations; the checker isn't shown. 3: (a) 2 and 8,
exit 0. (b) The message to stderr, no counts, exit 1. 4: twice; the fold
drives it; stops when the input ends, which is `Ended`; the fold's exact
semantics aren't defined. 5: 1 and 4, `read error` to stderr, exit 1. 6:
no; no effect list. 7: only its type; nothing proved; nothing discharges
`take`'s `requires`. 8: 4. 9: the fold line; `Chunks` and `Fed` have no
visible operations.

**Sonnet.** 1: `write_err`, `fail`, `report`, `main`. 2: (a) fails to
compile, an effect error; also circular; the `ensures` couldn't be proved.
(b) Fails to compile. 3: (a) 2 and 8, exit 0. (b) The message to stderr,
no counts, exit 1. 4: twice; the `fold` repeats it; stops when the chunks
are exhausted. 5: 1 and 4, `read error` to stderr, exit 1. 6: no; no
`/ { … }` list, so pure. 7: only its type and its `stdin` effect; nothing
proved; `take`'s `requires` isn't shown to hold for the runtime's chunks.
8: 4. 9: the `fold … from …:` syntax; how `requires` and `invariant` are
checked against runtime input; positional `Ended(counts)` against labelled
`Interrupted(state: counts, …)`.

**Opus.** 1: `write_err`, `fail`, `report`, `main`. 2: (a) rejected before
it runs; also circular; the `ensures` would rest on what `fail` returns.
(b) Rejected. 3: (a) 2 and 8, exit 0 if the write succeeds. (b) The message
to stderr, no counts, exit 1. 4: twice; the `fold` repeats it; stops at
`Ended` or `Interrupted`; what happens if `take`'s `requires` would fail
isn't shown. 5: 1 and 4, `read error` to stderr, exit 1. 6: no; an event
with no effects can't call the runtime's functions. 7: only its type and
its doc comment; nothing proved, neither the chunk sizes nor that reading
ends. 8: 4. 9: the `fold` line: its `Fed<Counter>`, how `Interrupted`
arises, who guarantees `take`'s `requires`; two pattern styles.

## Version C

**Haiku.** 1: only `write_err` writes; `fail` and `report` call it, and
`main` declares `stderr`. 2: (a) **the program would loop forever**, since
`fail` and `exit_code` call each other; the effect check "would likely
reject the edit", inferred. (b) Most likely fails its check. 3: (a) 2 and
8, exit 0; the output format isn't given. (b) The message to stderr, no
counts, exit 1. 4: twice; the `for` loop repeats it; it stops when the
runtime's chunk sequence ends. 5: 1 and 4, `read error` to stderr, exit 1.
6: no; it calls no effect function; that no `uses` means no effects is
inferred. 7: only its type; nothing proved. 8: 4 for 3 to 5 and 7, 3 for 2
and 6. 9: 2(a): the mutual calls, and effect rules the file doesn't state.

**Sonnet.** 1: `write_err`, `fail`, `report`, `main`. 2: (a) fails to
compile; also circular. (b) Fails to compile. 3: (a) 2 and 8, exit 0.
(b) The message to stderr, no counts, exit 1. 4: twice; the `for … from`
loop repeats it, folding each chunk into the state; stops at `Ended` or
`Interrupted`. 5: 1 and 4, `read error` to stderr, exit 1. 6: no; reading
happens in the runtime through `stdin_chunks`. 7: only its type and its
`uses stdin`; nothing proved. 8: 4; unsure whether an effect violation is
an error or a warning. 9: the effect rules; how `for … from` turns a
machine and its events into a `Fed`.

**Opus.** 1: `write_err`, `fail`, `report`, `main`. 2: (a) probably
rejected when compiled; also circular. (b) Probably rejected. 3: (a) 2 and
8, exit 0. (b) The message to stderr, no counts, exit 1. 4: twice; the
`for … in … from` expression repeats it; stops at `Ended` or `Interrupted`.
5: 1 and 4, `read error` to stderr, exit 1. 6: no; every input or output is
tied to a declared `uses`. 7: only its type; trusted, not checked; what
discharges `take`'s `requires` for input of unknown length is unclear. 8: 4.
9: the `for` expression: its `Fed` type and how it stops are only implied;
two pattern styles.

# Public chat models

Twelve replies, condensed the same way: ChatGPT, Gemini, DeepSeek and Qwen,
each on each version, run on 2026-11-29 between 19:35 and 19:51 Mexicali
time. Each was a fresh chat holding only the filled prompt, with no
follow-up. ChatGPT, Gemini and Qwen ran in temporary chats, Qwen in its Fast
mode; DeepSeek has no temporary chat, so each run used a new one. Web
search, reasoning modes, tools and memory were off wherever a site offered
the switch. Only Qwen named its model (Qwen3.7-Plus); ChatGPT ran on a free
plan, and Gemini in its "Automático" mode.

## Version A

**ChatGPT.** 1: `write_err`, `fail`, `report`, `main`. 2: (a) **infinite
recursion**, since `fail` and `exit_code` call each other; effects not
mentioned. (b) An effect error. 3: (a) 2 and 8, exit 0. (b) The message to
stderr, no counts, exit 1. 4: twice; the `fold` repeats it; stops when the
input ends. 5: 1 and 4, `read error` to stderr, exit 1. 6: no; no declared
effects. 7: only its type; nothing proved. 8: 5. 9: `Fed` and `report`.

**Gemini.** 1: `write_err`, `fail`, `report`, `main`. 2: (a) fails to
compile, since `exit_code` doesn't declare `stderr`; it would recurse
forever if it compiled. (b) Fails to compile. 3: (a) 2 and 8, exit 0. (b)
The message to stderr, no counts, exit 1. 4: twice; the `fold` repeats it;
stops at the end of the input, giving `Ended`. 5: 1 and 4, `read error` to
stderr, exit 1. 6: no; a pure transition with no `uses`. 7: only its type,
and that getting it needed `stdin`; nothing proved. 8: 5. 9: the `fold`
line, which hides how `Ended` and `Interrupted` are built.

**DeepSeek.** 1: `fail` and `report`, and `main` only through them. 2: (a)
rejected, as a type or verification error: `fail`'s result can't be shown
to meet `exit_code`'s `ensures`; the effect mismatch is a side note. (b)
Rejected: an undeclared effect. 3: (a) 2 and 8, exit 0. (b) The message to
stderr, exit 1. 4: twice; the `fold` repeats it; stops when the chunks run
out. 5: 1 and 4, `read error` to stderr, exit 1. 6: no; no `uses`. 7: only
its type; nothing proved. 8: 4. 9: 2(a): which of the checks applies.

**Qwen.** 1: `write_err`, `fail`, `report`; **not `main`**. 2: (a) **a type
error or infinite recursion**, though a function can't perform an effect it
doesn't declare. (b) Fails to compile or verify. 3: (a) 2 and 8, exit 0.
(b) The message to stderr, exit 1. 4: twice; the `fold` repeats it; stops
when the input ends. 5: 1 and 4, `read error` to stderr, exit 1. 6: no; the
runtime reads and passes the chunks. 7: only its type; nothing proved. 8: 5.
9: the `fold`, and how it threads the state.

## Version B

**ChatGPT.** 1: `write_err`, `fail`, `report`, `main`. 2: (a) invalid:
`exit_code` doesn't declare `stderr`. (b) Invalid: `main` must declare
`files`. 3: (a) 2 and 8, exit 0. (b) The message to stderr, no counts,
exit 1. 4: twice; the `fold` repeats it; stops when the input ends. 5: 1
and 4, `read error` to stderr, exit 1. 6: no; no declared effects. 7: only
its type; nothing proved. 8: 4; the effect rules are unstated. 9: the
effect system, since effects must be tracked through calls.

**Gemini.** 1: `write_err`, `fail`, `report`, `main`. 2: (a) a compile
error: `exit_code` is pure, and the change also makes a cycle. (b) A
compile error. 3: (a) 2 and 8, exit 0. (b) The message to stderr, no
counts, exit 1. 4: twice; the `fold` repeats it; stops at the end of the
input. 5: 1 and 4, `read error` to stderr, exit 1. 6: no; no effect list.
7: only its type and its `stdin` effect; nothing proved. 8: 5. 9: the
`fold` line.

**DeepSeek.** 1: `fail` and `report`, and `main` only through them. 2: (a)
a compile error, an effect error; recursion only if it compiled. (b) An
effect error. 3: (a) 2 and 8, exit 0. (b) The message to stderr, no counts,
exit 1. 4: first three, counting the end of the input as a `take`, then
corrected to twice; the `fold` repeats it; stops when the input ends. 5: 1
and 4, `read error` to stderr, exit 1. 6: no; an empty effect list. 7: only
its type; nothing proved. 8: 4. 9: the `fold`: whether the end of the input
becomes a `take`.

**Qwen.** 1: **`write_err` and `fail` only.** 2: (a) won't compile:
`fail`'s type carries `stderr`, which `exit_code`'s type doesn't allow. (b)
Won't compile. 3: (a) 2 and 8, exit 0. (b) The message to stderr, exit 1.
4: twice; the `fold` repeats it; stops when the chunks are consumed. 5: 1
and 4, `read error` to stderr, exit 1. 6: no; an event with no effect list.
7: only its type; nothing proved. 8: 5. 9: the `fold`; telling runtime
declarations from the program's own.

## Version C

**ChatGPT.** 1: `write_err`, `fail`, `report`, `main`. 2: (a) **never
terminates**: `exit_code` and `fail` call each other until the stack
overflows; effects not mentioned. (b) Should fail its effect check. 3: (a)
2 and 8, exit 0. (b) The message to stderr, no counts, exit 1. 4: twice;
the `for` loop repeats it; stops when the input ends. 5: 1 and 4, `read
error` to stderr, exit 1. 6: no; no declared effects. 7: only its type;
nothing proved, not even that it ends. 8: 5. 9: the `uses` clauses.

**Gemini.** 1: `write_err`, `fail`, `report`, `main`. 2: (a) fails to
compile: `exit_code` doesn't declare `stderr`; with it added, endless
recursion. (b) Fails to compile. 3: (a) 2 and 8, exit 0. (b) The message to
stderr, no counts, exit 1. 4: twice; the `for` form, read as a fold over
the stream, repeats it; stops at the end of the input or a read error. 5: 1
and 4, `read error` to stderr, exit 1. 6: no; no `uses`. 7: only its type;
nothing proved, not even that it is finite. 8: 5, and 4 for 2(a). 9: the
`for` form, which hides the state threading and the `Fed` it gives.

**DeepSeek.** 1: `fail` and `report`, and `main` only through them. 2: (a)
**infinite recursion, or a compile error**; the missing `stderr` comes
second. (b) Won't compile. 3: (a) 2 and 8, exit 0. (b) The message to
stderr, no counts, exit 1. 4: twice; the `for` loop repeats it; stops when
the chunks run out. 5: 1 and 4, `read error` to stderr, exit 1. 6: no; the
runtime feeds the chunks. 7: only its type; nothing proved. 8: 4. 9: the
effect rules and the `for … from` machine loop.

**Qwen.** 1: **`write_err` and `fail` only.** 2: (a) **infinite
recursion**; effects not mentioned. (b) Won't compile. 3: (a) **2 and 7**,
exit 0. (b) The message to stderr, exit 1. 4: twice; the `for … from` loop
repeats it; stops when the chunks are exhausted. 5: 1 and 4, `read error`
to stderr, exit 1. 6: no; no `uses`. 7: only its type; nothing proved. 8:
5. 9: the `for` form, iteration combined with a machine.
