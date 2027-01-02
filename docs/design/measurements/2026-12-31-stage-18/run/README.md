# Where does a warm `accord run` spend its time?

**Registered 2026-12-31 on a working tree based on `a0b5a4d`, before any run
of [the harness](measure.mjs).** Exploratory, for
[#206](https://github.com/sequelcore/accord/issues/206).

## What changed since the issue

The issue measured `576aee5` with cvc5 1.4.2. Three of its statements no longer
describe the code.

- **`run` builds the whole report.** Since `cbaf930` it returns as soon as
  every obligation is proved and every example passes, before it assembles the
  report. It builds the report only to refuse a program.
- **Opening the ledger hashes Accord and asks each solver's version.** It now
  also hashes both solvers' bytes, and the five steps run in parallel. Four
  release `check` traces of `wc` and E2 materials at `a0b5a4d` opened it in 26
  to 32 ms.
- **The test's first run finds no proofs.** The test builds `wc` twice before
  it, and a build fills the same cache as a run. Unless `ACCORD_LEDGER_DIR` is
  set, that cache is the user's own, so an earlier test run can fill it too.

Nothing here says how long a debug build takes to open the ledger. It hashes
a 54 MB executable and both solvers without optimization.

## Method

The harness copies `wc` and the widths package, and gives each build its own
empty ledger. For each build it:

1. Times one run with no evidence at all.
2. Builds TypeScript and native code, as
   `the_wc_port_gives_what_wc_gives` does.
3. Runs all 76 cases with `accord run`, in Node and natively. Exit code,
   standard output and standard error must match exactly. It removes the
   timings from standard error first.
4. Runs the actual test, without timings, on a fresh ledger, if its binary
   is given.

Builds alternate within each case. Any mismatch stops the harness without a
summary. Medians cover the 75 runs after the first.

`accord run` now also times `frontend` and `execution` when
`ACCORD_PROFILE=1`. A build from before that change reports them as `null`.

## Commands

Set `ACCORD_Z3`, `ACCORD_CVC5` and `ACCORD_CLANG` to the pinned tools and
`ACCORD_JOBS=2`. Run from the repository root on an otherwise idle machine.

```sh
cargo test --locked -p accord --test run --no-run
cargo test --locked --release -p accord --test run --no-run
node docs/design/measurements/2026-12-31-stage-18/run/measure.mjs \
  debug=target/debug/accord.exe=target/debug/deps/run-<hash>.exe \
  release=target/release/accord.exe=target/release/deps/run-<hash>.exe
```

Cargo prints each test binary's path. The harness rejects one that starts
another `accord`.

To compare a change, build its two sides into separate target folders and
give both to one invocation. To measure `576aee5` itself, run this harness
from a worktree of that commit. It has no phase timings, so only `wall`,
`launch` and the test's phases are filled. It may not build with today's
tools.

## Reading the output

| Column | Meaning |
| --- | --- |
| `launch` | Starting `accord` with no command, in a separate process |
| `ledger_open` | Reading and hashing the tools and asking their versions |
| `frontend` | Parsing and type checking |
| `verify` | Everything that decides whether the program may run |
| `verify_rest` | `verify` less its timed parts: reading stored proofs, machines, and combining results |
| `execution` | The program itself, in the interpreter |
| `outside` | `wall` less the timed phases: process start and exit, and reading sources |

There is no report phase on this path. `verify_rest` is an upper bound on
whatever remains of it.

## Rules

- **Ledger.** The issue's target is met for a build if the median
  `ledger_open` is under 100 ms.
- **Next change.** Work on a phase of the release build only if its median is
  at least 25% of the median `wall` and at least 50 ms. Otherwise close the
  question for release builds.
- **Optimized hashing in debug builds.** Run the experiment below only if
  debug misses the ledger target. Adopt it if `ledger_open` then meets the
  target and the median `wall` falls by at least 10%.

The implementer chose the last two thresholds. The
`ledger_open` traces above were known first.

## Experiment: optimize only `sha2` in debug builds

```sh
cargo test --locked -p accord --test run --no-run --target-dir target/sha2 \
  --config 'profile.dev.package.sha2.opt-level=3'
node docs/design/measurements/2026-12-31-stage-18/run/measure.mjs \
  before=target/debug/accord.exe=target/debug/deps/run-<hash>.exe \
  after=target/sha2/debug/accord.exe=target/sha2/debug/deps/run-<hash>.exe
```

Cargo [optimizes one dependency](https://doc.rust-lang.org/cargo/reference/profiles.html#overrides)
this way, except generic code compiled in another crate. The compression
function of `sha2` 0.10.9 isn't generic. The same bytes are hashed, so the
ledger's keys keep their meaning. The root `Cargo.toml` now sets this
override.

## Windows results

The two debug builds based on `179ac5e` differed only in the optimization
of `sha2`. Both passed all 76 cases of the `wc` comparison. The table gives
medians in milliseconds over the 75 warm invocations. Each column is a
separate median, so the phases need not add up to wall time.

| Build | Ledger | Parse and check types | Verify | Execute | Wall |
| --- | ---: | ---: | ---: | ---: | ---: |
| Debug | 1410.96 | 79.25 | 263.53 | 18.23 | 1806.22 |
| Optimized hashing | 47.47 | 81.06 | 238.79 | 17.83 | 410.74 |

The complete test spent the following seconds on each phase.

| Build | Emit TypeScript | Build native | First run | Other runs | Node | Native |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Debug | 8.075 | 5.597 | 1.655 | 136.509 | 10.986 | 0.924 |
| Optimized hashing | 7.141 | 4.076 | 0.414 | 31.407 | 10.937 | 1.219 |

In a separate replacement experiment, both builds accepted stale evidence
in all eight trials. A third build identified the compiler at startup and
read solver contents again on every save. It rejected all eight replacements.
The median ledger time on a save rose from 12.83 to 24.05 ms compared to
optimized hashing alone. Its median ledger time across 20 fresh invocations
was 48.86 ms. These figures precede the additional check of in-memory solver
workers and do not measure the integrated release build.

## Not proposed

**Remembering a tool's identity by path, size and modification time between
runs.** A replaced tool can keep all three. ccache checks a compiler's size
and time by default, and its [manual](https://ccache.dev/manual/4.6.html)
describes upgrades that this misses. There a stale result is a bad object
file. Here it would be a proof nobody made. The
[identity test](../../../../../crates/accord/tests/run_identity.rs) replaces
each solver and the compiler under the same path, size and time.

**Embedding the compiler's identity at build time.** An executable can't
contain its own hash. A hash of the sources would miss the toolchain, flags
and dependencies unless each were listed.
