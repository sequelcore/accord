# Syntax and adoption: what the evidence says for Accord

Searched 2026-12-03. Question: what syntax helps newcomers, experienced
programmers and coding agents adopt Accord? Sources: Gemini, ChatGPT and Grok
research answers; the cloned repositories of Silk, Gleam and Roc; Accord's own
design records; an Accord parser probe. A claim marked **checked** was read
in its source during this pass; the rest is what one research answer
reported.

## Answer

The evidence doesn't support a sweeping move from Rust-style to
TypeScript-style keywords, and it doesn't support keeping things as they are
on faith either. Nobody has measured `fn` against `function` or `match`
against `switch`, for people or for agents. What is measured or repeatedly
documented points elsewhere:

1. **One way to write each thing.** Two equivalent syntaxes split Scala's
   community for years (checked: "The question whether to use indentation or
   braces currently divides the Scala community", Odersky, Regnell and Kerr,
   2026-02-12). Gleam, Mojo and Silk all removed duplicate forms.
2. **Words for logic.** Accord's `and`, `or`, `not`, `implies` already
   follow the one syntax result that favors words over symbols (Lappi,
   Tirronen and Itkonen 2023, 158 students; not checked, the publisher's page
   required login).
3. **Familiar to experienced programmers is not easy for beginners.** Java
   and Perl novices were no more accurate than with a language of random
   keywords; Quorum, Python and Ruby novices were (Stefik and Siebert 2013,
   checked in the paper's abstract).
4. **Errors that recognize other languages' spellings.** Gleam and Silk both
   do it; Accord doesn't (see the probe below).
5. **Contracts and diagnostics are where verified languages lose people and
   agents.** Liquid Haskell: 12 newcomers and 7 experienced users, nine
   barriers, led by confusing errors (checked). Dafny: syntax errors dominate
   only until the compiler's feedback fixes them; then proofs fail
   (2604.22601, summary-sourced).
6. **Migration tools make later changes affordable.** Roc, Gleam and MoonBit
   ship a command that rewrites old syntax.

## The probe: Accord's errors for borrowed spellings

`target/debug/accord.exe check` on one-line files (commit 888ced7):

| Written | Accord says | The Accord form |
| --- | --- | --- |
| `a && b` | unexpected character `&` | `a and b` |
| `!a` | unexpected character `!` | `not a` |
| `a ? 1 : 2` | unexpected character `?` | `if a { 1 } else { 2 }` |
| `function f` | expected `fn` | `fn f` |
| `fn f(a: i32): i32` | expected `->` | `-> i32` |
| `return a` | expected `}` | the last expression is the result |
| `b += 1` | expected a name | `let` a new name |
| `number` | unknown type `number` | `i32`, `i64` |

Gleam (changelog v1.19): "a specific error message for when trying to use
procedural operators that do not exist in Gleam, such as `+=` and `++`";
v1.4: "especially helpful for users coming from other languages, like Rust
or Go". Silk (`reference/expressions-and-operators.md`): `+=`, `x++`,
`for ... in`, `var`, `c ? a : b` each get one diagnostic "with its Silk
spelling".

## What languages changed, and why

| Language | Change | Stated reason | Status |
| --- | --- | --- | --- |
| Gleam | C-family enums, `case`, blocks (v0.5, 2019) | "closer to that found in the C family" | checked, repo |
| Roc | `f(a, b)` calls, snake_case, `\|x\|` lambdas (2024–25) | "a friendly language for new programmers, functional programming wizards, and everyone in between. To that end, we've made Roc look more like mainstream languages"; `roc format --migrate` | checked, release notes |
| Mojo | `fn` removed in favor of `def` (1.1.0, 2026-09-17) | "`def` is the more familiar naming for those coming from Python" (Brad Larson, 2026-02-27) | checked |
| Scala 3 | optional braces | two styles still divide the community in 2026 | checked |
| Go | refused error-handling syntax | "For the foreseeable future, the Go team will stop pursuing syntactic language changes for error handling" (Griesemer, 2025-06-03) | checked |
| Rust | `dyn Trait` (RFC 2113, 2017) | old form "often ambiguous and confusing, even to veterans" | not checked |
| Silk | Rust-like with `!` failures and `?` needs | "Being explicit costs little when agents do the typing" | checked, repo README |

Roc's creator personally preferred the old style; the familiarity argument
came from contributors ("more familiar to a much wider audience", Brendan
Hansknecht, 2024-11-10). ChatGPT couldn't find Silk's sentence on its website;
it is in the repository README.

## Community opinion (Grok, X; not checked: X refused the fetch)

- Steve Klabnik (2026-11-16): Rust "tried really hard not to do anything
  particularly unusual" with its syntax; people see a tradition unfamiliar to
  them and assume it's new; syntax is easy to bikeshed.
- Users split between "ugly as sin… I can only read C-syntax style languages"
  and "extremely Normal". The complaints name lifetimes, macros, `::` and
  punctuation density, not `fn` or `->`.
- On agents: "agents don't need a new language. They need one they've
  already read a billion lines of" (@YepbroDev, 2026-11-28).

ChatGPT found the same split among Rust learners: one "understood all the
concepts" but not the syntax ("brackets, double colons, under scores, and
weird symbols"); another named memory management and references.

## Agents

- New languages start near zero. Gleam and MoonBit: 0–1% pass@1 on the hard
  benchmark against 27–84% for low-resource languages (checked). For GPT-4o
  on Gleam, five examples in the prompt raised HumanEval from 7.60% to
  15.45%, documentation retrieval to 14.22%, and about two-thirds of
  zero-shot failures were syntax errors (summary-sourced).
- Across 18 domain-specific languages and 7 models, 31.37% of programs
  parsed and 11.64% were correct (DSL-Bench, 2026-11-03, checked).
- Nobody has measured symbols against words (`==>` against `implies`, `!`
  against `fails`) for agents, or the token cost of verbose syntax. Silk,
  blood, MoonBit and Bend make claims about syntax for agents; none
  published a measurement.
- Accord's own evidence: 92% of 70 model answers read Accord correctly; the
  misreadings were variant qualification and labels, not keywords. Models
  named contracts and quantifiers as the least familiar part. People were
  never tested.

## What would change this

- A controlled test, people and agents, of the same snippets in two
  spellings (`fn`/`function`, `match`/`switch`, `==>`/`implies`), measuring
  accuracy and time. Nobody has run it; it is cheap for agents.
- The people arm of Accord's comprehension check, which never ran.

## Not used

Gemini's unverified secondary citations (Hanenberg and Mehlhorn on lambda
annotations, a UNLV dissertation, an R classroom trial) and survey
"admired" figures: they don't bear on syntax choice, or couldn't be traced
to a primary source.

## Sources

| Source | Date | Status |
| --- | --- | --- |
| https://contributors.scala-lang.org/t/towards-a-common-scala-style-recommendation/7383 | 2026-02-12 | checked |
| https://www.vidarholen.net/~vidar/An_Empirical_Investigation_into_Programming_Language_Syntax.pdf | 2013 | abstract checked; per-language figures from Gemini |
| https://link.springer.com/article/10.1007/s11219-023-09631-7 | 2023-05-25 | not checked (login) |
| https://github.com/roc-lang/roc/releases | alpha2 notes | checked |
| https://roc-lang.github.io/zulip-export/stream/304641-ideas/topic/.E2.9C.94.20static.20dispatch.20-.20spaces.20vs.20parens.html | 2024-11 to 2025-02 | checked |
| https://forum.modular.com/t/proposal-removing-fn-from-mojo-def-no-longer-implies-raises/2778 | 2026-02-27 | checked |
| https://mojolang.org/releases/v1.1.0/ | 2026-09-17 | checked |
| https://go.dev/blog/error-syntax | 2025-06-03 | checked |
| https://catarinagamboa.com/papers/pldi25/ | PLDI 2025 | checked |
| https://arxiv.org/abs/2606.16827 | 2026-06-15 | abstract checked; table figures summary-sourced |
| https://arxiv.org/html/2604.22601v1 | 2026-04-24 | summary-sourced |
| https://arxiv.org/abs/2611.05168 | 2026-11-03 | checked |
| https://rust-lang.github.io/rfcs/2113-dyn-trait-syntax.html | 2017-08-17 | not checked |
| https://x.com/steveklabnik/status/2122377606649823397 | 2026-11-16 | not checked (X refused) |
| github.com/silk-lang/silk at 3b8ecb1 (local clone) | 2026-11-29 | checked |
| github.com/gleam-lang/gleam at a858541 (local clone) | 2026-12-03 | checked |
| github.com/roc-lang/roc at 4962c6b (local clone) | 2026-12-01 | checked |
