# Accord

## Rules

- **This is a research project.** Start from first principles and current
  papers and tools, and recommend the most ambitious design the evidence
  supports, even if it replaces existing syntax, architecture or code. State
  its risks and the experiment that would refute it; don't offer an
  incremental option merely because it is safer.
- **Fail closed.** A result claims only what was checked: an obligation is
  proved only when a solver proved it. A timeout, an unknown answer, an
  unsupported construct or a disagreement between solvers is reported as
  such, never as proved.
- **Conformance first.** A construct joins the language with conformance
  cases whose expected outcomes are written before the compiler code, planted
  faults included.
- **Specification semantics are defined, not borrowed.** Where Accord's
  meaning differs from TypeScript's or Rust's (integer width, overflow,
  evaluation order), the reference says so and a case covers it.
- **Keep native code possible.** Before changing integers, evaluation,
  values, `Text`, effects, hashing or generated code, read
  [native code constraints](docs/design/native-code-constraints.md) and
  settle any decision it lists as costly to reverse.
- **Grow by the roadmap's target.** Add only what the current stage's target
  needs. This limits what a stage merges, not what you may propose: when
  evidence favors a redesign, propose the roadmap change. The roadmap plans
  every stage's target in advance; a change to a target is a roadmap change,
  not a decision made inside a stage. From stage 7 each stage takes at least
  one target from outside Tesota.
- **Independent of Tesota.** No Tesota code or vocabulary in Accord's API.
- **Design on merit.** How Tesota or quint-ts solves something is a reference,
  not a template; a Tesota rule is a target to port, not a design to copy.
  Weigh each design choice against comparable tools and where their users
  struggle, with the relevant design skills, and choose the clearest design.
- **No releases yet.** Publishing a package or a release, and announcing
  one, are the maintainers' decisions.

## Documentation

When behavior changes, update the page that owns the rule in the same
change. Link to it from other pages instead of repeating the rule.

| If you change | Start here |
| --- | --- |
| First example or local setup | [README](README.md) and the [site README](site/README.md) |
| Learning path | [Write a contract](docs/learn.md) |
| Accepted syntax or semantics | [Syntax](docs/syntax.md) and the reference pages it lists |
| Terminology or verification outcomes | [Concepts](docs/concepts.md), [verification results](docs/receipt.md) and [receipt JSON](docs/receipt-json.md) |
| Commands | [Check](docs/receipt.md), [run](docs/run.md), [build TypeScript](docs/typescript.md), [build native](docs/native.md) or [diff](docs/diff.md) |
| Shared checker or platform boundaries | [Verification architecture](docs/design/architecture.md) |
| Design rationale or stage targets | [Design records](docs/design/) or [roadmap](ROADMAP.md) |

Label proposals explicitly. Use `accord` fences for standalone programs
and `accord excerpt` for fragments. Cover complete examples and their
expected outcomes in [documentation tests](crates/accord/tests/documentation.rs).

The site renders the same Markdown. Register new reader pages in
[site/docs.js](site/docs.js) for navigation and search. Restart the
local server to see Markdown changes. Keep private plans and work
tracking outside the repository.

## Checks

Use Node.js 24.2 or newer for the [local site](site/README.md#local-documentation-and-playground)
and the full test suite. For documentation changes, build the debug
binary with `cargo build --locked --bin accord` and set the solver variables
below. Run `cargo test --locked --test documentation`, `npm ci --prefix site`
and `npm test --prefix site`.

`scripts/install-solvers.sh <folder>` downloads the pinned solvers,
verifies their checksums and prints
the `ACCORD_Z3` and `ACCORD_CVC5` values to export; CI runs the same script.
The generated TypeScript tests alone need Node 22.6 or later. Set
`ACCORD_NODE` when Node isn't on the `PATH`. Missing tools fail the tests.

Node strips types without checking them, so CI also typechecks the
generated TypeScript with the compiler `scripts/typecheck` pins: `npm ci
--prefix scripts/typecheck`, then `scripts/typecheck/node_modules/.bin/tsc -p
scripts/typecheck` for `conformance/typescript`'s expected modules, and
`ACCORD_TSC` set to that `tsc` for every module the differential test writes.
Without `ACCORD_TSC` the differential test doesn't typecheck.

Build with `cargo build --locked --release --bin accord` for the 10,000
bootstrap draws. Run `node scripts/check-e2.mjs target/release/accord`
from the repository root with the pinned solvers configured. On Windows,
pass `target/release/accord.exe`. It requires both programs to pass
`accord check --cross-check`. CI uses this check for the interpreter,
generated TypeScript and native executables. It scores the [synthetic controls](docs/design/e2-human-review/golden/README.md)
and checks E2's draft materials against that binary. The frozen
protocol README records the original Python commands.

After a receipt change, review [the reader](conformance/programs/e2-materials/wire.accord)
and [its validation rules](conformance/programs/e2-materials/validate.accord).
The generator reads diagnostic codes from [the reference](docs/receipt-json.md).
To refresh the cards, packets and source hashes, run
`target/debug/accord run conformance/programs/e2-materials -- target/debug/accord --write`
and review the diff. Keep the frozen allocation and protocol unchanged.

For the browser playground, `npm run build --prefix site/wasm` builds the
WebAssembly checker (the first cvc5 build runs in Docker and took about 40
minutes locally). `npm test --prefix site/wasm` then compares Chromium's receipts with
native ones, and `npm run export --prefix site/wasm` checks the static export
and that the solver's licence materials match the shipped files. CI runs
them in `browser`, and `linux (lint)` compiles the
WebAssembly target on every push.

`site/deploy` publishes that export to `accord.sequel.com.mx` as a
static-assets Cloudflare Worker with the Wrangler version its lockfile pins.
After `npm ci --prefix site/deploy`, `npm run check --prefix site/deploy`
exports into a fresh directory and validates the upload without publishing;
`npm run deploy --prefix site/deploy` publishes it. A deploy is public, so it
needs the maintainer's approval, and it runs from merged `main`.

Run fmt, clippy, the tests and the review-material checks locally before
every push. Push only a
finished change. [CI](.github/workflows/ci.yml) runs the required Linux
check on pull request updates, merge groups and pushes to `main`.
[Full CI](.github/workflows/full-ci.yml) checks Windows, macOS and the browser
on code pull requests, merge groups, pushes to `main` and manual runs.
For a pull request limited to Markdown in `docs/` or changes to
`README.md`, `ROADMAP.md`, `AGENTS.md` and `site/README.md`, both required
checks run lint, the documentation test and the site tests. A page that
another test reads counts as code; [the scope workflow](.github/workflows/scope.yml)
lists those pages. If GitHub cancels a job for lack of a runner, rerun it.

`main` takes changes only through pull requests, merged as merge commits once
`linux` and `full-ci` pass and every conversation is resolved; it can't be
force-pushed or deleted, and nobody bypasses these rules. The toolchain is
pinned in `rust-toolchain.toml`. If `cargo fmt` reports that rustfmt "is not
applicable" to the toolchain, the component is missing on disk: run
`rustup component remove rustfmt --toolchain 1.93.1` and add it again.
