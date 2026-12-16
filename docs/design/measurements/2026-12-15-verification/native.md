# Native check timing probe, 2026-12-15

**Status:** diagnostic-only. This is an instrumented, one-run-per-condition
probe to locate work for [#220](https://github.com/sequelcore/accord/issues/220).
It is not a speed comparison, a regression threshold, or a representative
baseline for Accord programs.

## Question

For the recursive playground example that calls `first_true`, when does a
native release `accord check` reach verified standing, and which later work
accounts for the remaining elapsed time?

The result can inform the browser-feedback experiment in
[the design](../../verification-feedback.md). It cannot choose a
cache policy or predict a browser or phone result.

## Frozen inputs

| Item | Value |
| --- | --- |
| Source revision | `73f79f309fe6c280acf75640e6c259938682fc71` |
| Compiler | Release `accord` built with Rust 1.93.1, including only disposable timing instrumentation |
| Solvers | Z3 5.4.1 and cvc5 1.4.2 from `scripts/install-solvers.sh` pins |
| Host | Windows 11, AMD Ryzen 5 5600X, 12 logical processors |
| Input | `first_true` and `find` from [Functions and contracts](../../../contracts.md#spec-functions), 433 bytes |
| Command | `accord check find.accord --json` |
| Limits | Default `TIME_LIMIT`, Z3 and cvc5 resource limits, and 64 mutants per function |
| Ledger | Empty `.accord/` for cold; the immediately following run for warm |

The harness timed the command with `Stopwatch`. Instrumentation recorded
monotonic timestamps around parsing, type checking, each solver process,
solver result settlement, the point after open-case work, standing and mutation.
It did not alter queries, budgets, ledger entries, scheduling or output. Both
JSON receipts reported `verified`. Removing timing instrumentation produced
the same receipt after ignoring cache-use markers in the earlier exploratory
run, but this probe itself did not repeat that comparison.

The initial timing session overlapped browser profiling on the
same host. No CPU affinity or idle-host control was used. That makes its wall
times useful for locating phases in this run, but unsuitable for comparison to
the earlier browser trace or later clean runs.

## Observations

| Measure | Cold | Warm |
| --- | ---: | ---: |
| End-to-end wall time | 44.510 s | 16.961 s |
| Parsed source | 0.261 ms | 0.194 ms |
| Type check after parsing | 0.245 ms | 0.187 ms |
| Time through ordinary proof, examples and open-case search | 367.256 ms | 11.927 ms |
| Construct standing after that work | 0.069 ms | 0.044 ms |
| Mutation phase | 43.680 s | 16.811 s |
| Report assembly after mutation | 0.539 ms | 0.414 ms |
| Solver query pairs | 22 | 3 |
| Z3 process elapsed time, summed | 85.390 s | 24.517 s |
| cvc5 process elapsed time, summed | 106.460 s | 20.809 s |
| Z3 process-start time, summed | 0.380 s | 0.071 s |
| cvc5 process-start time, summed | 0.196 s | 0.036 s |
| Settlement and replay time, summed | 4.428 ms | 0.255 ms |

The process totals exceed wall time because each query runs Z3 and cvc5 together,
and mutation judgments run in parallel. They are work totals, not critical-path
durations. Process-start timing ends after `spawn`, so it excludes solver
initialization that occurs after process creation.

The first probe has attribution limits. `unit_obligations` runs with the
proof loop, so construction cannot yet be separated from ordinary proof work.
Likewise, open-case search is measured only as part of the time through its
completion. `settle_and_replay` includes outcome settlement and replay together,
so it is not an interpreter-only number.

On this input, standing was ready before mutation began in both conditions.
The final warm receipt still ran three solver-query pairs. That agrees with the
separate trace that found undecided intermediate mutation queries retried even
when later safety checks classify the mutant. It is evidence against treating a
final mutation classification as a safe cache entry without a separate design.

## Conformance programs

The harness then began a cold check of `conformance/programs/semver` from an
isolated copy. It was interrupted after roughly three minutes to stay within
the five-minute native-run budget for the first probe. It wrote no receipt
and is excluded. The full `wc` program was not timed.

A second release build from the same revision added separate timers for
ordinary function obligation generation, open-case search and the model
replay callback. Check each of the following folders under
`conformance/programs` twice with `accord check <folder> --json`, starting
with an empty ledger per folder. A monotonic clock around the subprocess
measured wall time. Every cold and warm pair gave equal JSON after removing
`reused` fields, including the counterexamples and warnings.

All values are milliseconds. Load includes parsing and package assembly,
excluding type checking. Gen excludes machine and mutation scripts.
Replay times the callback passed to solver settlement. Open and mutation are
wall intervals including any solver work within them. Z3 and cvc5 are summed
process durations, including the combined spawn cost shown separately.
Columns overlap. A zero can mean a sub-microsecond interval.

| Program | Ledger | Standing | Wall | Load | Type | Gen | Open | Replay | Mutation | Z3 | cvc5 | Spawn |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| shared-enum | cold | incomplete | 1213 | 0.263 | 0.334 | 0.264 | 91.3 | 0.538 | 483.365 | 2488.995 | 1734.868 | 1219.435 |
| shared-enum | warm | incomplete | 148 | 0.252 | 0.187 | 0.215 | 18.181 | 0.0 | 23.705 | 0.0 | 0.0 | 0.0 |
| axios-retry | cold | verified | 967 | 0.494 | 0.273 | 0.499 | 151.597 | 0.507 | 426.302 | 2112.126 | 1390.296 | 890.839 |
| axios-retry | warm | verified | 139 | 0.459 | 0.307 | 0.434 | 3.585 | 0.0 | 38.022 | 0.0 | 0.0 | 0.0 |
| axios-retry-status-fault | cold | failed | 745 | 0.453 | 0.257 | 0.417 | 150.043 | 0.217 | 139.503 | 687.492 | 572.842 | 260.455 |
| axios-retry-status-fault | warm | failed | 113 | 0.566 | 0.442 | 0.64 | 6.064 | 0.0 | 3.749 | 0.0 | 0.0 | 0.0 |
| semver-numeric-fault | cold | failed | 39356 | 0.482 | 0.361 | 0.287 | 30040.618 | 0.14 | 0.057 | 961.036 | 38754.251 | 125.928 |
| semver-numeric-fault | warm | failed | 37827 | 0.503 | 0.377 | 0.406 | 30033.121 | 0.0 | 0.038 | 114.818 | 37690.963 | 36.641 |
| wc-total-fault | cold | failed | 60 | 0.366 | 0.217 | 0.12 | 0.022 | 0.0 | 0.037 | 0.0 | 0.0 | 0.0 |
| wc-total-fault | warm | failed | 56 | 0.294 | 0.148 | 0.091 | 0.002 | 0.0 | 0.017 | 0.0 | 0.0 | 0.0 |
| opossum | cold | verified | 764 | 0.451 | 0.312 | 0.0 | 0.0 | 0.168 | 0.009 | 654.74 | 530.424 | 240.384 |
| opossum | warm | verified | 140 | 0.423 | 0.31 | 0.0 | 0.0 | 0.0 | 0.01 | 0.0 | 0.0 | 0.0 |

The recursive example does not predict every delay. The numeric version
fault spent about 30 seconds on open-case search even with a warm ledger.
Its receipt included ACC0010 (undecided open case). Early standing cannot
shorten that wait because openness affects standing. The retry policy
and its planted fault both avoided new solver processes on the second
check. Startup work on those short cold checks warrants a separate
experiment, with the overlap measured before estimating a gain.

## Readiness verdict

**Diagnostic-only.** These runs cover six of 26 program folders. They lack
alternating repetitions, an idle-host control, per-phase solver attribution
and peak resource measurements. See the [browser results](README.md) for
the limits of the cross-platform evidence.
