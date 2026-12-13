# Stage 14a's CI time, native test coverage and code health, 2026-12-10

**Status:** one measurement, the health checkpoint stage 14a's plan
([#139](https://github.com/sequelcore/accord/issues/139)) sets before stage
14b. Stage 14a adds no obligations and changes no solver query, so unlike
[stage 12's](../2026-12-03-stage-12-health/README.md) it doesn't measure proof
cost or solver stability.

## Question

What did stage 14a's native backend cost CI's `linux` job, which must stay
under 25 minutes? How much of what Accord builds does native code build and
compare with the interpreter? What did it do to the code's size and
structure?

| Side | Accord |
| --- | --- |
| Before | `ec23fa8`, the merge before stage 14a's first code |
| After | `ab867c3`, `main` after slice 14a-f and the declaration of the runtime's stop as `noreturn` |

## What runs

- **CI time:** the `linux` job's time on every merge to `main` between the
  two sides, and on both sides its time by step and by test binary, read with
  `gh run view` and from the job's log. One run per commit.
- **Native coverage:** [`coverage.py`](coverage.py) copies each of the 434
  conformance targets (`cases`, `programs`, `typescript`, `native` and `run`)
  and runs `accord build` on it twice: for TypeScript and for native code.
  [`summarize.py`](summarize.py) reads [`coverage.json`](coverage.json) into
  [`summary.txt`](summary.txt). The native differential test,
  `native::differential::functions_and_machines_agree_with_the_interpreter`, run
  with `--nocapture`, prints how many programs and calls it compared.
- **The checkpoint after 14a-f:** [`checkpoint.sh`](checkpoint.sh) runs the
  natively built `wc` port with `-c -l`, `-l` and `-c` against GNU `wc` on ten
  files, on their totals and on standard input.
- **Code health:** stage 12's
  [`size.py`](../2026-12-03-stage-12-health/size.py) and
  [`expects.py`](../2026-12-03-stage-12-health/expects.py) on both sides.

## Identity

- Coverage, the differential test and the checkpoint ran at `ab867c3` on an
  AMD Ryzen 5 5600X under Windows 11 Pro, with clang 23.1.3, Z3 5.4.1 and
  cvc5 1.4.2, and GNU `wc` 8.32 from Git for Windows.
- `scripts/check-wc.sh` ran on Ubuntu 24.04 under WSL 2 on the same machine,
  with clang 23.1.7 from LLVM's release archive and Node 24.14.0.
- CI ran on GitHub's `ubuntu-latest` runners, whose load isn't controlled.

## Result

**The `linux` job takes 22 min 5 s of its 25 minutes, from 13 min 32 s.**

| Commit | Merge | `linux` |
| --- | --- | --- |
| `ec23fa8` | Stage 14a's brief (#159) | 13 min 32 s |
| `b8f0637` | 14a-a, the toolchain (#160) | 19 min 58 s |
| `e282c33` | 14a-b, scalars and control (#161) | 23 min 27 s |
| `104f7a4` | 14a-c, records and variants (#162) | 23 min 39 s |
| `fa4db4b` | 14a-d, `Text`, `Bytes`, lists and counts (#163) | 18 min 32 s |
| `e1294ff` | A refactor with no new tests (#164) | 21 min 11 s |
| `a11f8b6` | 14a-e, the runtime and `main` (#165) | 17 min 43 s |
| `be436f0` | 14a-f, machines and `fold` (#166) | 22 min 1 s |
| `ab867c3` | The stop declared `noreturn` (#167) | 22 min 5 s |

`fa4db4b` and `e1294ff` run the same tests 2 min 39 s apart, and 14a-d moved
the full native differential test to one LLVM, so a single run says little
about one slice. Both sides' `cargo test` step:

| Test binary | Before | After |
| --- | --- | --- |
| Library tests, the differential tests among them | 301 s | 439 s |
| `tests/conformance.rs` | 272 s | 372 s |
| `tests/run.rs`, now each case natively too | 123 s | 204 s |
| `tests/native.rs` (new) | | 46 s |
| Every other binary | 33 s | 50 s |
| **The step** | **729 s** | **1,111 s** |

A new step builds every native construct with clang 20, the lowest LLVM in
range: 58 s. `tests/conformance.rs` builds no native code, and its 100 s
more isn't attributed; it may be the runner.

**Every program with a `main` that `accord build` accepts, native code builds
too.** Of the 434 targets, `accord build` writes TypeScript for 168. Native
code builds 41 of them. Of the other 127, 126 have no `main`, which an
executable needs, and `conformance/run/main-signature` has a `main` of the
wrong signature on purpose; both are refused with ACC0001. None is refused for
a construct native code doesn't build (ACC0018). The 41 are the `wc` port and
its copy in `conformance/typescript`, 18 of `conformance/native`'s cases and
21 of `conformance/run`'s.

The 126 without a `main` reach native code only through the differential
test, which builds each proved program's exported functions that are pure and
whose types native code lowers, and calls them with the inputs stage 8's test
uses: 33,987 calls in 34 programs, all agreeing with the interpreter
(355 s). The 34 include programs with a `main`, so at least 92 of the 126
contribute no call; which, and why, wasn't counted.

*Counted on 2026-12-11:* the differential test, which then called only
exported functions, reached 29 of the 127; 88 export no function, 8 hold
only machines, and 2 only functions with effects. It now calls every
function native code builds and every init, event and observer of each
machine, with the record its state is declared for even where no `fold`
feeds it, and each function whose effects are on standard input, output
or error, by a run of its own on one of six inputs, comparing what it
writes: 64,836 calls in 147 programs, all agreeing with the interpreter
(333 s on Linux, 4 cores). That run covered 125 of the 126 targets without
a `main`. Its input folders omitted both `run/no-main` and
`run/main-signature`.

**Coverage rechecked on 2026-12-12.** The two run cases build as modules.
Their executable tests check refusal, so the differential test now calls
their functions directly. With clang 20.1.2 on Linux, 64,896 calls in 149
programs agreed with the interpreter. Of the 402 inputs to the test, 253
were listed as skipped. Subtracting those names from the inputs and
matching the remainder against [the inventory](coverage.json) accounted
for all 127 targets that built as TypeScript but lacked a usable entry
point. This includes the 126 without `main` and the one with the wrong
signature. The 149 also include programs tested as executables.

The two backends now use the same seed for shared inputs. Calls made only
by the native test use a separate sequence. A positive case that fails
verification fails the comparison instead of silently dropping out.

**uutils' tests of `wc` give the native executable what they give the
interpreter and Node:** 65 of 68 pass in each of the three runs
(`scripts/check-wc.sh`). The three that fail are listed in
`conformance/programs/wc/uutils-failures` for all three runs: the two of
`--debug`, and one that allows four open files, where `/bin/sh` stops with
`3: Invalid argument` before the stand-in for uutils' binary runs.

**The checkpoint after 14a-f holds:** in 32 comparisons, the native `wc -c
-l`, `-l` and `-c` give GNU `wc`'s counts on an empty file, a file with no
final newline, CRLF lines, only newlines, UTF-8, invalid UTF-8, 1 MB of random
bytes, newlines on both sides of the runtime's 64 KiB chunk, 3 million lines,
all ten together with their total, and standard input.

## Code health

- **Size.** Rust code went from 27,185 to 31,900 lines (83 to 89 files).
  `native/ir.rs`, which writes the IR, is the largest file at 2,331 lines,
  more than twice the next, `syntax.rs` (951). The runtime crate's
  `accord-runtime/src/lib.rs` is 929 lines.
- **Dependencies.** One new top-level module, `native`, which uses
  `interpret`, `package`, `report`, `run`, `solver`, `syntax` and
  `typescript`, and which no module uses: no new cycle. Stage 11's cycle,
  `obligation` to `identity` to `interpret` to `obligation`, is still there.
- **Checks.** Clippy with `-D warnings` is clean. The two lint exceptions in
  `check/fold.rs` are now `#[expect]` instead of `#[allow]`, so they fail once
  they're no longer needed. Library code outside tests has 24 `.expect` calls,
  against 19 before. The five new ones are in `native/ir.rs`, each on
  something checked earlier: a type lowered before, a member or a field the
  checker resolved, a list's element type, an event placed above.

## What it doesn't show

- **Not CI's noise.** One run per commit, on shared runners; two runs of the
  same tests differ by 2 min 39 s.
- **Not Windows or macOS CI time,** whose `platforms` jobs run once per pull
  request.
- **Not exhaustive input coverage.** The comparison samples large domains
  and omits calls outside preconditions or beyond the interpreter's limits.
- **Not speed.** Stage 14b measures it against uutils' Rust `wc`.

## Rerun

With `accord` built in release, and `ACCORD_Z3`, `ACCORD_CVC5` and
`ACCORD_CLANG` set:

```sh
python -I coverage.py <accord> <conformance> <work folder> 6 > coverage.json
python -I summarize.py coverage.json
cargo test --locked --lib native::differential::functions_and_machines_agree_with_the_interpreter -- --nocapture
accord build <copy of programs/wc> --target native --out <folder>
checkpoint.sh <folder>/<executable> <work folder>
python -I ../2026-12-03-stage-12-health/size.py <before worktree> <after worktree>
python -I ../2026-12-03-stage-12-health/expects.py <before worktree> <after worktree>
gh run view <run id> --json headSha,jobs
```
