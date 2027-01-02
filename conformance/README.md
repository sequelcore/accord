# Conformance

Each case in [`cases/`](cases) is an Accord file whose first line states the
outcome of each of its obligations, in source order, written before the
compiler code that produces it:

```accord
// expect: proved, refuted
```

Each folder in [`programs/`](programs) is one program of several files. Every
file in it starts with its own `// expect:` line (empty when it declares
nothing to check), and is checked with the other files' declarations in view.
A program with an `accord.toml` also has the packages it imports in view.

Each folder in [`packages/`](packages) holds packages, each a folder with an
`accord.toml`. Each package is checked as a program's root, with every package
it imports, and each of its files against its own `// expect:` line; when the
program is rejected, every one of its files expects `error`.

A case may add an `// open:` line as its second line: the openness of each
function with an `ensures`, in source order, as `determined`, `open`,
`undecided` or `blocked`. Without it, openness isn't compared.

`proved`, `refuted`, `undecided`, `unsupported` and `blocked` are obligation
outcomes ([concepts](../docs/concepts.md)); `passed` and `failed` are example runs,
listed after every obligation, in source order; `error` means the file must
be rejected before any obligation is generated. A case named `x-fault` or `x-<what>-fault`
plants a fault in the correct case `x`, and must be refuted or fail.

A [provider](../docs/effects.md#capabilities-and-providers)'s obligations
come after those of the file's functions, in source order.

A machine's obligations come in source order with its functions':

- for each `init`, in order: that some input is allowed, when it has a
  `requires`; that its state meets every invariant and helper invariant;
  then its arithmetic and decision tables, as a function's;
- for each event, in order: that it preserves every invariant and helper
  invariant; that it is allowed in some state an `init` reaches; then its
  arithmetic and decision tables, as a function's, each assuming the
  invariants and helper invariants;
- its observers, as functions.

An invariant is refuted only by a trace from an `init`, which the explorer
finds and the interpreter replays. Where the solvers refute an obligation
from a state no trace reaches, its outcome is `not_inductive`. An event is
allowed in a reachable state when the explorer reaches one where its
`requires` holds. A machine's `example` is listed as `passed` or `failed`
with the other examples.

`cargo test --test conformance` runs every case through both solvers. It
needs Z3 and cvc5: on the `PATH` as `z3` and `cvc5`, or named by the
`ACCORD_Z3` and `ACCORD_CVC5` environment variables. Without them the
harness fails rather than skipping.

To run one case at a time, set `ACCORD_JOBS=2` and pass
`-- --test-threads=1` to `cargo test`. The test harness reserves two solver
slots per case in the conformance, run and differential suites. With
`ACCORD_JOBS` unset the suites use their usual worker counts.

## Running programs

Each folder in [`run/`](run) is a program, `main.accord`, run by
`accord run` with the arguments in `args`, one per line, and `stdin` as its
standard input. Its exit code must
be the one in `exit`, and its standard output and standard error must equal
`stdout` and `stderr` byte for byte; a missing file is empty. A case whose
input or output isn't text holds `stdin.bin` or `stdout.bin` in place of
`stdin` or `stdout`, never both. `.gitattributes` marks every `.bin` file here
`-text`, so Git keeps its bytes as they are, line endings included, on every
system. `binary-io` and `binary-limit` use them. A case's `files`
folder holds the files it reads, copied beside `main.accord` before it runs.
The `wc-*` cases are stage 12's checkpoint, `wc -c -l` on standard input or
on a file. Each program is also built with `accord build` and run in Node
through `accord-main.ts`, which must give the same exit code and output; where
`accord run` says why it stopped, Node must exit 4 and say why in its own
words. A program `accord build` doesn't write must be one `accord run`
rejects or doesn't run. A case with a `native-refused` file uses what native
code doesn't build yet: `accord build --target native` must exit 4, write
nothing and give that file as its standard error.
`cargo test --test run` runs each in a temporary folder
([run reference](../docs/run.md)).

## Native code

Each folder in [`native/`](native) is a program, `main.accord`, built with
`accord build --target native` and run with no arguments. A folder with a
`refused` file must be refused before anything is written: the build exits 4
and its standard error is that file. Any other must build, and the executable
must give the exit code in `exit` and the output in `stdout` and `stderr`, as
`accord run` must. `cargo test --test native` runs them with the clang
`ACCORD_CLANG` names or the one on the `PATH`; without one in range they are
skipped outside CI ([native reference](../docs/native.md)).

## TypeScript output

Each folder in [`typescript/`](typescript) is one program in `src/`, and the
modules `accord build` must write for it in `out/`, byte for byte, written
before the code generator. A folder without `out/` must be refused.
`cargo test --test typescript` compares them. The differential test in
`crates/accord/src/typescript/differential.rs` then runs every program here
that builds in Node and compares each call with the interpreter
([TypeScript reference](../docs/typescript.md)).

The ports in [`programs/tesota/`](programs/tesota) carry Tesota's file names,
so their modules replace Tesota's own; `model-rule.accord` holds only the
type `verdict-rule` reads, so its module replaces nothing.
`scripts/check-tesota.sh <empty folder>` clones Tesota at the commit they
come from and runs its typecheck
and tests twice: with its rules as written, then with the generated modules
in their place. It needs `bun` and network access, so CI doesn't run it.

## axios-retry request predicates

[`programs/axios-retry/`](programs/axios-retry) ports `isRetryableError`,
`isSafeRequestError` and `isIdempotentRequestError` from axios-retry 4.5.0 at
commit `a748627fdc5e22e659055b6cfb44e35ad5801bf4`; the project is archived.
An `AxiosError` arrives as its fields. Each request
predicate calls the retry rule, and its contract restates it, since a
specification can't call a function yet. `axios-retry-status-fault` widens the server-error range to 600 under
the unchanged contract.

[`adapter.patch`](programs/axios-retry/adapter.patch) is written by hand: it
makes axios-retry's own `src/index.ts` read those fields and call the
generated `retry.ts`, and keeps the generated file out of its linter.
`scripts/check-axios-retry.sh <empty folder>` runs axios-retry's lint and
specs as released and with the generated predicates in place. Two of its
specs bound elapsed time from above and fail now and then on a slow machine
in both runs; the check accepts those two only. It needs network access and
Node 20, so CI doesn't run it. The port is licensed under Apache-2.0;
attribution is in [`programs/axios-retry/NOTICE`](programs/axios-retry/NOTICE)
and the source header.

## opossum circuit breaker

[`programs/opossum/`](programs/opossum) ports the state and decisions of
opossum's `CircuitBreaker` from opossum 10.0.0 at commit
`decbedf63d7815049233e544dcb351590ff0c84e` as a machine, with two faults,
`opossum-admits-call-fault` and `opossum-trip-fault`, in [`cases/`](cases). Emitted events, timers, the cache,
the semaphore, the rolling statistics and fallbacks stay in opossum. Where
opossum's behaviour isn't what its states suggest, the port keeps it and
claims no more: any success while half-open closes the breaker, a late one
included. Two divergences are deliberate: the error rate is compared exactly,
so `errorThresholdPercentage` must be a whole number, and a restored state
that says it is both closed and half-open is rejected.

[`adapter.patch`](programs/opossum/adapter.patch) is written by hand: it makes
opossum's own `lib/circuit.js` keep its state in the generated `breaker.ts`,
copied into opossum as `lib/breaker.mts` (in a `"type": "commonjs"` package,
Node loads it only under that extension), and ask it for each decision. It
throws a `TypeError` at construction for a fractional threshold.
`scripts/check-opossum.sh <empty folder>` runs opossum's lint and tests as
released and with the generated module in place. It needs git, Node 22 or
later and network access, so CI doesn't run it. On the machine it was written
on, test 331, a rolling window of 10 ms, and tests 547 to 549, health-check
timers that fire after their test ended, fail in both runs; the check accepts
those only. The port is licensed under Apache-2.0; attribution is in
[`programs/opossum/NOTICE`](programs/opossum/NOTICE).

## node-semver version comparison

[`programs/semver/`](programs/semver) ports version comparison from
node-semver 7.8.6 at commit `b37b033b585ad5e575afeccadb426ea41bc6cea4`: the
`SemVer` class's `compareMain`, `comparePre`, `compareBuild` and `compare`,
and `compareIdentifiers`, which they call. Each comparator states its result
through spec functions, `first_difference` above all: the first index where
two lists of identifiers differ or one ends. Three faults, each trimmed to
the functions it needs, are refuted: `semver-numeric-fault` compares digits
as text, `semver-prefix-fault` ranks a list that ends first higher, and
`semver-skip-fault` stops at a tie on the last identifier of one list.

Parsing stays in node-semver. The port follows SemVer §11, which node-semver
doesn't quite ([#83](https://github.com/sequelcore/accord/issues/83)): a
numeric identifier compares exactly, and a tie goes on to the next. They
differ only past 2^53 and on build identifiers with leading zeros, which no
node-semver test exercises.

[`adapter.patch`](programs/semver/adapter.patch) is written by hand and is
trusted, not proved: it makes node-semver's own `classes/semver.js` compare
through the generated module, after reading each identifier as numeric or
not and stripping a numeric one's leading zeros. `scripts/check-semver.sh
<empty folder>` runs node-semver's tests of comparison (`compare`,
`compare-build`, `compare-loose`, `rcompare`, `cmp`, `eq`, `neq`, `gt`, `gte`,
`lt`, `lte`, `sort`, `rsort` and the `SemVer` class) as released and with the
generated module in place, its types stripped by Node, since tap's require
hooks read a `.mts` file as CommonJS. It needs git, Node 22.13 or later and
network access, so CI doesn't run it. node-semver's license and attribution
are in [`programs/semver/NOTICE`](programs/semver/NOTICE).

## Cedar partial authorization

[`programs/cedar/`](programs/cedar) ports the Boolean decision in Cedar's
`PartialResponse::decision` at commit
`5af7b8cd78e4e0da3ae23f1715023fff8e62941d`. Its 16 examples cover every
combination of satisfied and residual permits and forbids. `Unknown` is a
domain result, not an undecided proof. The three `cedar-partial-decision-*-fault`
cases plant incorrect decisions under the unchanged contract.

The port checks only the decision from supplied collection-nonemptiness flags,
not policy evaluation or construction of those collections. It is licensed
under Apache-2.0; attribution is in [`programs/cedar/NOTICE`](programs/cedar/NOTICE)
and the source headers. The rest of Accord retains its own license.

## wc

[`programs/wc/`](programs/wc) is a whole program: `wc` with `-c`, `-l`, `-m`,
`-w`, `-L`, their long forms, `--total` and `--files0-from`, as uutils
coreutils writes it at
commit `2a072db2938ee1b697459886ffd171a0f5fd064c`. Its proofs cover the
counting (a machine over the bytes of each chunk, whose invariants bound
every count by the bytes read) and the quoting of file names; examples pin
the column width and the quoting to what uutils' `wc` writes. The columns
`-L` counts come from
[`packages/wc-data/widths/widths.accord`](packages/wc-data/widths/widths.accord),
generated from the `unicode-width` version uutils locks by
`cargo run --manifest-path scripts/wc-widths/Cargo.toml`.

Each folder in [`wc/`](wc) is a case, laid out as a case in `run/` is, and
taken from uutils' `wc`. `cargo test --test run` builds the port once per
target and checks the exit code, output and errors of every case under
`accord run`, in Node and natively, with `LC_ALL=C.UTF-8`
unless the case's `env` file sets it. The port reads the locale from
`LC_ALL`, `LC_CTYPE` and `LANG`, and `POSIXLY_CORRECT`, as uutils does, but
writes names as they are in every locale; `--debug`, `--help` and
`--version` are unknown options; and a usage error is worded as GNU's `wc`
words it. A list `--files0-from` reads from standard input is read once, as
its names arrive, so its counts are as wide as their digits: Accord can't
yet collect the names to size them first, as uutils does for a regular file
on standard input. A name in a list that isn't UTF-8 stops the run with exit
4, as such an argument does. Four faults, each trimmed to what it
needs, fail: `wc-words-fault` starts a word at an unfinished sequence inside
one, `wc-overlong-fault` accepts an overlong sequence led by E0,
`wc-quote-fault` writes a plain character inside the `$'…'` part, and
`wc-total-fault` reads `--total=a` as `auto`. uutils' license and attribution
are in [`programs/wc/NOTICE`](programs/wc/NOTICE).

`scripts/check-wc.sh <empty folder>` clones uutils at that commit and runs its
tests of `wc` against uutils' own `wc`, which must pass them all, then against
the port under `accord run`, built for Node and built as a native executable,
each through a stand-in for uutils' binary named by `UUTESTS_BINARY_PATH`. Each run of the port may fail
only the tests listed for it in
[`programs/wc/uutils-failures`](programs/wc/uutils-failures): those of
`--debug`, which reports uutils' own SIMD paths; and a test that allows four
open files, too few for `/bin/sh` to run the stand-in. A listed test that passes
fails the check too. All four runs must account for the same 68 tests, and
the native executable must pass every test the interpreter passes.
The script needs Linux, a Rust toolchain, Node 22.6 or later,
clang and network access, so CI doesn't run it.
