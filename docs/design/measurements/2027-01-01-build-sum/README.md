# Does build-sum sometimes prove all three obligations?

In 40 fresh Windows checks, the third obligation stayed undecided every time.
The first two were proved, both examples passed and Accord exited with 3.
The intermittent proof remains unexplained. These runs give no reason to
change the expected outcome or raise the solver budgets.

## Conditions

The release build included local changes. Its SHA-256 was
`dcec85910795f64688b5e2080735848101a278fabc069dfe269343ecbbba4caf`.
The [case](../../../../conformance/cases/build-sum.accord) had SHA-256
`70dd5f9807f891d455edf4879297d291855141476ecec0fe8a721067a315bbf3`.
Each check started a fresh process with the ledger, manifest and example
cache disabled. Z3 5.4.1 and cvc5 1.5.0 checked the same program.

We ran 20 checks with four jobs on four logical processors, then 20 with
eight jobs on eight processors. Checks ran one at a time. Both the affinity
and the worker count changed, and the order was fixed. These observations
cannot separate their effects or establish a speed difference.

## Isolating the query

A separate instrumented build recorded the query with SHA-256
`8fadfec8d853bfca69970461293664b4d0da6053250979d62c755ba5bbc32864`.
Across trials varying process reuse and query history, cvc5 returned
`unknown` in all 11 replays. It reported 1,000,001 units against the
1,000,000-unit limit. Z3 answered `unsat` in all nine replays, each with
2,986,941 units of its own. Work units are solver-specific. This explains
why these checks stopped short of a proof. A run where both solvers answer
`unsat` would warrant comparing its exact query and preceding commands
with this recording.

## Repeat the end-to-end check

Build the release binary and set the [solver paths](../../../../AGENTS.md#checks).
From the repository root, run one check with two jobs first.

```sh
node docs/design/measurements/2027-01-01-build-sum/repeat.mjs target/release/accord 2 1
```

On Windows use `target/release/accord.exe`. To repeat a series, restrict the
parent process to four or eight logical processors before starting Node,
pass the same number as the job count and use 20 as the last argument.
The script sets jobs only. It prints each result as JSON and exits with 1
if any verdict, reason or exit code differs from the observation above.
It does not instrument the solvers or replay their histories.
