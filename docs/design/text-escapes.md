# Text escapes

Research behind [syntax decision 16](syntax.md#decisions), accepted by the
maintainers on 2026-11-30 for stage 12
([#96](https://github.com/sequelcore/accord/issues/96)). Searched on
2026-11-30.

`wc` writes lines, and an Accord literal had no escapes, so no program could
write a line break. The question: how a literal should hold a newline and the
other characters that can't be typed or seen.

## Options, on the same criteria

| | Escapes, unknown ones an error | Raw literals; the runtime ends lines | A `newline` constant | Raw literals with `#` delimiters (Swift) |
| --- | --- | --- | --- | --- |
| Newlines in wc's output | Yes | Only at the end of a write | Yes | Yes |
| Any control character in a text | Yes | No | One constant each | Yes, through `\#` |
| Fit with the solvers | Direct: SMT-LIB's own `\u{…}` | Unchanged | Unchanged | As escapes |
| Reversible or extendable | Yes, since an unknown escape is an error | Yes | Yes | Fixes more syntax |
| Familiar to readers and models | The most common form | Unusual | Unusual | Rarer |
| Invisible characters | Written visibly as escapes | No help | No help | As escapes |

**Chosen:** escapes `\n`, `\t`, `\r`, `\"`, `\\` and `\u{…}`, any other
backslash an error, and control and text-direction characters written only as
escapes. Raw strings, multi-line literals and named constants can be added
later without changing any literal's meaning.

## What the sources say

- **Unknown escapes left alone are costly to remove.** Python deprecated them
  in 3.6 and in 3.12 still only warns: "A backslash-character pair that is not
  a valid escape sequence now generates a SyntaxWarning … In a future Python
  version, SyntaxError will eventually be raised"
  ([What's New in 3.12](https://docs.python.org/3/whatsnew/3.12.html)). Go
  rejects them from the start: "An unrecognized character following a
  backslash in a rune literal is illegal"
  ([Go spec](https://go.dev/ref/spec#String_literals)).
- **Open-ended escapes are ambiguous.** C's `\x` takes every hex digit that
  follows, so `"\x41BC"` is one escape
  ([Wikipedia](https://en.wikipedia.org/wiki/Escape_sequences_in_C),
  [GCC bug 33167](https://gcc.gnu.org/bugzilla/show_bug.cgi?id=33167)). Rust's
  `\u{…}` takes "up to six hex digits surrounded by braces"
  ([Rust reference](https://doc.rust-lang.org/reference/tokens.html)).
- **Escapes read before tokens are a trap.** Java translates `\u000a` before
  lexing, so one in a comment ends it
  ([SitePoint](https://www.sitepoint.com/java-unicode-mysterious-compile-error),
  [JDK-4163964](https://bugs.openjdk.org/browse/JDK-4163964)). Accord reads
  escapes only inside a literal.
- **Purely raw strings fall short.** Go's raw strings can't hold a backtick,
  by design ([go#23228](https://golang.org/issue/23228)). Swift: "time and
  again the team regretted the loss of string interpolation", and it chose
  delimiters with `#` so "Swift's #-annotated strings were no longer “raw”"
  ([Behind SE-0200](https://www.swift.org/blog/behind-SE-0200)).
- **The solvers:** SMT-LIB's `\u{…}` forms "are the **only escape sequences**
  in this theory", `\n` is not one, and characters run "from 0x00000 to
  0x2FFFF" ([SMT-LIB strings](https://smt-lib.org/theories-UnicodeStrings.shtml)).
- **Invisible characters.** Trojan Source shows direction-control characters
  in literals and comments making code read differently from how it compiles,
  and proposes "definitive compiler-level defenses"
  ([arXiv 2111.00169](https://arxiv.org/abs/2111.00169)). Rust denies them by
  default in literals (`text_direction_codepoint_in_literal`,
  [lint list](https://doc.rust-lang.org/rustc/lints/listing/deny-by-default.html))
  and suggests the escape; that suggestion, and the paper's own defenses, were
  read only through a summary of pages too long to read whole: `UNVERIFIED`
  word for word.
- **Agents and escaping.** Models write worse code when it must be escaped
  into JSON: "the model got confused about escaping and quoting"
  ([Aider, 2024](https://aider.chat/2024/08/14/code-in-json.html)).
  QuoteBench finds an extra unescaped parsing layer "lowers success by 55.4
  to 73.2 percentage points" ([arXiv 2608.13547](https://arxiv.org/abs/2608.13547),
  abstract only). Every escape design adds that layer; an unknown escape
  failing closed catches part of it, but `\\n`, a backslash and an `n`, stays
  valid.

## What would change it

A probe, as stage 9's, showing readers or models misread escapes in Accord, or
a wc port that needs multi-line text: then `#` delimiters, as Swift's, on top.

Not reached: the C# raw-string proposal (404), the Light Blue Touchpaper post
(expired certificate), a readable copy of the Trojan Source PDF, the reports of
Claude Code writing a literal `\n` (their host didn't resolve), and Roc's
escapes. No empirical study of how often people get escapes wrong was found.
