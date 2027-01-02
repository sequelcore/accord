# What can a reviewer tell about a compiled threshold?

The two examples missed a wrong answer at ten. The original postcondition
caught it. When the edit also weakened the postcondition, comparing against
the approved contract exposed the loss. Replacing the executable while
keeping the receipt required a separate check against the approved files.

This is a local [experiment](PLAN.md) on Windows x64. It measures one
predicate on a small input domain. It does not measure human review quality.

## What each check caught

The [program](threshold.accord) accepts counts from 0 through 255. A count
of ten or more succeeds. The examples cover nine and eleven.

- Changing `>=` to `>` in the body preserved the written contract, so
  `accord diff` reported it as kept. Checking the implementation refuted it
  at ten and the native build refused it.
- Weakening the guarantee let the shifted program build with an incomplete
  receipt. It disagreed with the independent oracle only at ten. Narrowing
  the accepted domain and dropping a machine invariant also weakened the
  respective contracts.
- Removing an example or revising it together with the implementation
  changed the example evidence even when the contract stayed equivalent.
  Rewriting an equivalent expression changed the review identity. The
  unchanged control kept it. Strengthening the loose specification
  preserved the old guarantee.

The [measurement](measure.mjs) hashes the source, build receipt, emitted
LLVM and executable. Substitution preserved the original receipt bytes.
A replacement digest matched the replacement file, but the original
signature rejected the edited record. Signing the wrong file with the test
key authenticated it successfully. The independent oracle still caught it.
The key is ephemeral. This tests a local comparison, without establishing
who authorized a build or how the compiler produced it.

## Failed controls and rerun

An initial assertion assumed identical review digests for checking and
building. Checking included mutation results omitted from the build.
The script records both reviews and compares their shared proof evidence.
The first complete run found a bug in the handwritten assembly control.
It accepted 256 arguments because it miscounted the executable name.
After correcting that boundary, all 257 inputs agreed for both the baseline
and assembly. The shifted executable still differed at ten.

Each complete run made 24 Accord invocations and 771 executable launches.
Debugging and repeating the run exceeded the [plan](PLAN.md)'s aggregate
limits. Treat the corrected run as exploratory. The assembly shares Clang's
linker and process startup. The separate LLVM test checks the threshold
body before optimization. Neither test proves the final executable for
arbitrary inputs, toolchains or machines.

## Reproduce

Use Windows x64, Node 24, Clang and the pinned solvers. From the repository
root, with a new output directory, run these commands in order.

```sh
cargo build --locked --release --bin accord
cargo test --locked -p accord --lib the_review_fixture_keeps_the_boundary_at_ten -- --nocapture
node docs/design/measurements/2027-01-01-executable-review/measure.mjs target/release/accord.exe OUTPUT
```

Inspect `comparisons.json`, `authentication.json` and `execution.json` in
the output directory. Compare the LLVM test’s printed module hash with
`good.ir` in `authentication.json` before attributing the test to that exact
module. Both builds embed the program name `main.accord` in the module.
The corrected run used Node 24.22.1 and Accord binary
SHA-256 `dcec85910795f64688b5e2080735848101a278fabc069dfe269343ecbbba4caf`.
