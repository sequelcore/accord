# Stage 12: wc's scope, effects, errors, bytes and code that isn't proved

Design brief for the maintainers, feeding the decisions
[#96](https://github.com/sequelcore/accord/issues/96) lists as costly to
reverse. The maintainers accepted every recommendation on 2026-11-29; the
[roadmap](../../ROADMAP.md#decisions) records them. Research cutoff: 2026-11-29. Accord baseline: `e2e9c28`.

Quotes are from sources opened and read, including local checkouts at the
commits named. An AI model's answer is a lead, never a source: each claim
used here was checked against the source it names, and agreement between
models is not evidence.

## Sources and what each could reach

| Source | Reached | How used |
| --- | --- | --- |
| uutils/coreutils `2a072db` (cloned) | Yes | wc's source and its 40 tests, read in full |
| Silk `3b8ecb1` (cloned) | Yes | Language reference and examples |
| Koka `627273a` (cloned) | Yes | Effect types section of the tour |
| Dafny `d5c6527` (GitHub API) | Yes | `Std.FileIO` source |
| Official docs: Verus, Flix, Effekt, Lean, Swift SE-0413, Zig | Yes, partly | Quoted passages below |
| Hacker News, 2025-2026, more than 40 points | Yes | Community positions |
| ChatGPT, signed out | Yes | Second opinion; its claims checked below |
| Gemini, signed out | Yes | Papers; all 7 arXiv ids checked to exist |
| Grok and X search | **No** | Both need a sign-in; not done |
| Reddit's API | **No** | Refused the request |

## 1. Scope: which options, which tests

uutils' 40 wc test functions, in four groups:

| Group | Tests | Needs |
| --- | --- | --- |
| A. Counts, standard input, files, totals, column widths, errors | 22, including two Unix-only standard-input offset tests and file-name quoting (plus `test_wc_stdin`, whose two cases fall in A and C) | `-c -l -w -m -L`, `-`, `--total=auto/always/never/only`; file size from metadata for column width; "No such file or directory" and "Is a directory" messages |
| B. Environment | 3 (`LC_ALL=C` makes `-m` count bytes; `POSIXLY_CORRECT` limits whitespace to ASCII) | Reading environment variables |
| C. `--files0-from` | 9 (plus `test_wc_stdin`'s other case) | A NUL-separated list of names from a file or stdin, with a total that streams |
| D. Platform and implementation details | 5: `--debug`/SIMD (2), a file-descriptor limit with `splice` (1), `/proc` (1), a feature-gated non-UTF-8 name test (1) | Not wc's behavior; can't run against another implementation |

The tests run any binary through `UUTESTS_BINARY_PATH`, which names a
multicall `coreutils` binary (`tests/uutests/src/lib/util.rs:71`). A
small shim that runs Accord's `wc` is enough, as
[`scripts/check-semver.sh`](../../scripts/check-semver.sh) runs
node-semver's tests against the generated module.

Effects the in-scope tests need: arguments, environment variables
(group B), file open, read by chunk, metadata (size, is-a-file), standard
input by chunk, standard output, standard error, exit code. Error text
comes from the operating system and differs on Windows
("Permission denied" where Unix says "Is a directory"); the tests already
branch on it.

Two costs inside group A:
- **`-L` uses display width** (`ch.width()`, the `unicode-width` tables,
  `wc.rs:670`), tabs rounded to 8. Porting it means a generated table of
  Unicode ranges. `test_wc_fixture` and `test_wc_args` use `-L` on UTF-8
  input.
- **`-w` uses Unicode `White_Space`** (`char::is_whitespace`, `wc.rs:648`):
  about 25 code points, a small decision table.

**Recommendation:** A, B and C (35 of 40 functions); D excluded, each
with its reason in #96. `-L` stays in, as a generated width table, since
16 test cases use it. Cutting `-L` instead would drop those cases.

## 2. Effects in types

| Option | Precedent | What a call site shows | Cost for Accord |
| --- | --- | --- | --- |
| Effect rows, inferred | Koka | Nothing; inferred, shown on hover | Rejects goal 5 (nothing hidden) as written |
| Effect sets, declared | Flix (`\ IO`, `\ { FsRead, FsWrite }`) | The signature | Polymorphism and unification in the type checker |
| Requirements and failures in the signature | Silk (`! E ? &Service`), Effekt (`/ { exc }`) | Signature, and Silk's `run` at each effect | Services, providers; Silk's needs ownership |
| One `IO` marker | Lean `IO`, `EIO ε`; Haskell | The signature | Coarse: can't say "reads stdin, never writes files" |
| Purity by name | Roc (`!` suffix, `=>` arrow) | The name | Inferred; one bit |
| Verified core, trusted shell | Verus `external_body`, Dafny `{:extern}`, CakeML's FFI | Nothing in the core; the shell is unverified | Smallest change to the proofs |

What the sources say:
- Koka: "automatically infers all the _side effects_ … The absence of any
  effect is denoted as `:total` … The 'worst' effect is `:io`"
  ([tour](https://github.com/koka-lang/koka/blob/627273a6b493ad246839bc4df950baeef8a769c0/doc/spec/tour.kk.md)).
- Flix: "a pure function cannot have any side-effects"; "If a function has
  a primitive effect, all its callers will also have that primitive
  effect"; "primitive effects cannot be handled"
  ([effect system](https://doc.flix.dev/effect-system.html),
  [primitive effects](https://doc.flix.dev/primitive-effects.html)).
- Effekt: "the notion of effects in the Effekt language is that of a
  **requirement**" ([effect safety](https://effekt-lang.org/docs/concepts/effect-safety)).
- Silk: `Effect<A ! E ? R>`; "Omitting `! E` gives the failure channel type
  `never` … Neither omission means unknown or inferred"; `main`'s "Integer
  results become exit status; unit and Effect success become zero. An
  unhandled typed failure … returns one"
  (`reference/effect-contracts.md`, EFF-007;
  `reference/runtime-and-standard-library.md`, RUNTIME-005, at `3b8ecb1`).
  Silk shows no proved specifications.
- Roc: effectful functions end in `!` and use `=>`; purity is inferred
  ([functions](https://roc-lang.org/docs/main/langref/functions/); prose
  read through a summary, `UNVERIFIED` word for word).

Community, 2025-2026 (Hacker News):
- For coloring: "Total functions can't call non-total functions …
  Non-IO functions can't call IO functions" — the color is the point
  ([mrkeen](https://news.ycombinator.com/item?id=48333643)).
- Against handlers: effect systems' ROI "simply isn't there", and Scala
  moved to capabilities instead
  ([threeseed](https://news.ycombinator.com/item?id=44079214)).
- On agents: multi-shot handlers are "incredibly difficult to reason about
  for humans" and have little training data
  ([lolinder, on Jacquard](https://news.ycombinator.com/item?id=48901408)).
  Jacquard (2026-07) is another language for agent-written code, with
  effects and runtime grants
  ([thread](https://news.ycombinator.com/item?id=48894630)).
- Both AI models recommended the same shape: a pure core, a narrow trusted
  runtime with stated contracts, no effect handlers yet. That is agreement
  between models, not evidence.

**Recommendation:** declared, closed effects in the signature, never
inferred, with no handlers: a function either is pure (the default, as
today) or names what it touches, from a fixed list wc needs (`stdin`,
`stdout`, `stderr`, `files`, `env`, `exit`), and may call only functions
whose list is within its own. `main` is the only entry point, and the
runtime supplies chunks to a machine as decided in #96. This keeps every
proof over pure code unchanged: effectful functions get no `ensures` about
the world in stage 12, only types. It reads like Flix's or Effekt's
signature without their polymorphism, which wc doesn't need.

Evidence that would change it: a probe like stage 9's showing newcomers
misread the list, or a need for a higher-order function over effectful
code (then effect polymorphism, as Flix has).

## 3. Errors as values

| Option | Precedent | Fits |
| --- | --- | --- |
| A sum type (`Ok`/`Err`) matched with `match` | Rust, Dafny `Result`, Roc `Try` | Stage 11's variants and `match` already exist; no new semantics |
| Error unions with `try` | Zig: "`try a` … Equivalent to: a catch \|err\| return err" | Adds hidden control flow |
| Typed throws | Swift SE-0413: "untyped `throws` remains the better default" | Exceptions; against goal 5 |
| An exception effect | Koka `exn` | Needs handlers |

Dafny's own file API returns a value:
`method ReadBytesFromFile(path: string) returns (res: Result<seq<bv8>, string>)`,
implemented by `{:extern}` methods
([source at `d5c6527`](https://github.com/dafny-lang/dafny/blob/d5c6527c2b0f6ea5be0b37b926412ca369180959/Source/DafnyStandardLibraries/src/Std/TargetSpecific/FileIO5-notarget-java-cs-js-go-py.dfy)).

wc needs three outcomes per input, not two: uutils' `CountResult` is
`Success`, `Interrupted(counts, error)` ("Managed to open but failed to
read") and `Failure` (`wc.rs`), and a read error still prints the partial
count (`test_read_error_order_with_stderr_to_stdout`).

**Recommendation:** errors are ordinary stage 11 variants, matched with
`match`; no `try` operator in stage 12. The exit code is a pure function of
the run's outcome, written in Accord and proved (wc: 0 if every input
succeeded, otherwise 1; `test_invalid_arg` expects 1).

## 4. A byte type

- Accord encodes `i32` and `i64` as SMT `Int` with range bounds
  (`crates/accord/src/obligation.rs`), not bitvectors.
- Lean: "`ByteArray` is like `Array UInt8`, but with an efficient run-time
  representation as a packed byte buffer"
  ([byte arrays](https://lean-lang.org/doc/reference/latest/Basic-Types/Byte-Arrays/)).
- Dafny uses `seq<bv8>` (above); Verus uses Rust's `u8` and `Vec<u8>`.
- What wc does with bytes: compares them with constants (`\n`, ranges for
  UTF-8 lead and continuation bytes) and decodes UTF-8, which needs only
  subtraction and multiplication by 64, no bitwise operations.

**Recommendation:** a `u8` integer type, encoded like `i32` and `i64` (an
`Int` from 0 to 255, so no new SMT theory), and a `Bytes` type that is an
immutable sequence of `u8` with `length`, indexing and `count`, packed at
run time (`Uint8Array` in TypeScript). A chunk is `Bytes`, not
`List<i32>`. Bitvectors are rejected: wc needs no bitwise operation, and
mixing `Int` and bitvector theories costs the solvers more. Changing to
bitvectors later changes every byte proof, so this is the irreversible
part.

## 5. Code that isn't proved

- Verus: `external_body` "tells Verus to process the specification of a
  function, without verifying or processing its body"; the caller
  assumes it "without proof"; `--no-cheating` rejects assumptions unless
  marked `#[verus::trusted]`, and `#[verus::trusted(spec)]` trusts only
  the interface ([calling unverified code](https://verus-lang.github.io/verus/guide/calling-unverified-from-verified.html),
  [trusted base](https://verus-lang.github.io/verus/guide/tcb.html)).
  Not found: whether verified code called from unverified code checks its
  `requires`.
- Dafny: "any calls of a body-less function are treated as unverified
  assumptions by the caller"
  ([reference, 6.4.1](https://dafny.org/latest/DafnyRef/DafnyRef)).
- Lean: `@[extern "sym"]` "causes compiled code to use the C declaration
  `sym` as the implementation"; the interface "should be considered
  unstable"
  ([FFI](https://lean-lang.org/doc/reference/latest/Run-Time-Code/Foreign-Function-Interface/)).
- A 2026 paper finds a "specification weakness can arise when verification
  relies on unproven or invalidated assumptions" and builds an agent skill
  to keep them few ([arXiv 2609.34886](https://arxiv.org/abs/2609.34886)).

**Recommendation:** in stage 12 unproved code lives only in the runtime
(Rust for the interpreter, TypeScript for generated code), not in Accord
source: Accord declares each runtime operation with a signature and its
effect, and no `ensures`, so a verified caller assumes nothing about the
world beyond the value's type. Each declaration is listed in the receipt as
trusted. Calls from the runtime into Accord are boundaries, checked as
stage 8's exports are. An Accord-level marker (Verus's `external_body`)
waits until a target needs one, at the latest stage 13's calls to code
outside Accord (row 13).

## 6. The executor

- The interpreter already defines Accord's meaning, and stage 14's native
  runtime will need the same runtime operations in Rust.
- Generated TypeScript is what stages 8 to 11 ship, and runs on Node.

**Recommendation:** both, as stage 8 does: the interpreter runs wc for the
tests first; the generated TypeScript runs the same tests, compared against
it. If time is short, the interpreter alone, since its runtime is the one
stage 14 grows from.

## Papers, checked to exist on arXiv

- Vericoding benchmark: "success rates of 27% in Lean, 44% in Verus/Rust
  and 82% in Dafny using off-the-shelf LLMs" over 12,504 specifications
  ([2509.22908](https://arxiv.org/abs/2509.22908), 2025-09-26).
- LeetProof on Velvet: specifications are "often either too weak to be
  meaningful or too strong to be implementable"; validates them by
  property-based testing before synthesis
  ([2604.16584](https://arxiv.org/abs/2604.16584), 2026-04-17).
- EverParse validators on fixed-size byte buffers, proved with Z3, behind
  seL4 ([2609.12488](https://arxiv.org/abs/2609.12488), 2026-09-11).
- Also cited by Gemini, existence checked only: 2610.34205 (PastaLean),
  2611.01743 (VeriBase), 2605.03822 (KVerus), 2607.26306.

`UNVERIFIED`: Gemini's "7.6% on the mvcgen Hoare-triple subset"; CakeML's
FFI oracle passages (the paper's PDF couldn't be read); Dafny's `audit`
command's report.

## Decisions for the maintainers

1. **Scope:** groups A, B and C, with `-L` and its width table. Consequence:
   35 of 40 test functions; a Unicode width table to generate and check.
2. **Effects:** a declared, closed list per function, no inference, no
   handlers. Consequence: no change to any existing proof; effect
   polymorphism later is an addition, not a reversal.
3. **Errors:** stage 11 variants and `match`, exit code as a proved pure
   function. Consequence: verbose propagation; no `try` until a program
   shows the cost.
4. **Bytes:** `u8` as a bounded `Int`, `Bytes` as an immutable packed
   sequence. Consequence: irreversible once programs use it; no bitwise
   operations until a target needs them.
5. **Unproved code:** only in the runtime, declared in Accord with types and
   effects, no `ensures`, listed in the receipt. Consequence: wc's
   correctness claims stop at the values the runtime hands over.
6. **Executor:** interpreter and TypeScript, interpreter first.

Next step before any code: a probe of the effect notation's syntax with
newcomers and models, as stages 9 and 11 did.
