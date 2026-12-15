# When the browser knows the result

**Diagnostic measurements for [#220](https://github.com/sequelcore/accord/issues/220),
2026-12-15.** Can the playground give a useful answer before checking the
strength of every contract? See the [design](../../verification-feedback.md)
and [native traces](native.md).

## Browser baseline

Windows, Ryzen 5 5600X, 12 logical processors, Chromium headless shell
158.0.8127.18, Playwright 1.66.0, Node 24.22.1, Z3 5.4.1 and cvc5 1.4.2.
The baseline used existing release WebAssembly assets in a checkout of
`73f79f3`. The compiler asset predates the last documentation edits.
The candidate rebuilt Accord with Rust 1.93.1 and reused the cached cvc5
distribution. Other builds and solver work ran on the same machine.

Serve the [browser build](../../../../site/README.md#experimental-browser-verification)
on loopback. In a single isolated page with browser checking enabled, call
`verify` from [verification.js](../../../../site/verification.js) once per
entry in [programs](../../../../site/docs.js), in index order. Start the
clock before calling it and stop on receipt or failure. The first call
loads assets. Later calls share those assets and start fresh workers.
Count each solver request at `Worker.postMessage` and time it through the
matching message event with `performance.now()`. Durations include worker
communication and initialization. Exclude unfinished requests from solver
time but count their starts. The index identifies the source at this
revision only. All durations below are milliseconds, rounded.

| Index | Result | Total | Z3 starts | cvc5 starts | Z3 | cvc5 |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 0 | verified | 1184 | 5 | 5 | 383 | 514 |
| 1 | verified | 952 | 7 | 7 | 324 | 617 |
| 2 | verified | 1009 | 7 | 7 | 319 | 668 |
| 3 | verified | 948 | 7 | 7 | 313 | 622 |
| 4 | verified | 1669 | 6 | 6 | 1196 | 463 |
| 5 | verified | 1525 | 15 | 15 | 285 | 1228 |
| 6 | signal timed out | 60011 | 11 | 10 | 25232 | 24436 |
| 7 | incomplete | 1811 | 10 | 10 | 430 | 1360 |
| 8 | verified | 8 | 0 | 0 | 0 | 0 |
| 9 | verified | 500 | 2 | 2 | 267 | 224 |
| 10 | incomplete | 1250 | 9 | 9 | 325 | 909 |
| 11 | unverified | 8 | 0 | 0 | 0 | 0 |
| 12 | unverified | 9 | 0 | 0 | 0 | 0 |
| 13 | failed | 1730 | 13 | 13 | 410 | 1302 |
| 14 | verified | 2793 | 27 | 27 | 512 | 2263 |
| 15 | verified | 555 | 4 | 4 | 235 | 306 |
| 16 | verified | 3946 | 24 | 24 | 1643 | 2280 |
| 17 | verified | 518 | 3 | 3 | 239 | 264 |
| 18 | verified | 677 | 5 | 5 | 233 | 434 |
| 19 | verified | 967 | 5 | 5 | 380 | 565 |
| 20 | failed | 503 | 4 | 4 | 196 | 298 |
| 21 | failed | 828 | 8 | 8 | 254 | 565 |
| 22 | failed | 464 | 3 | 3 | 206 | 251 |

Only the recursive `first_true` example timed out. Its last Z3 request was
in flight. The other 22 returned receipts, including four expected failure
standings. In a separate worker trace for that example the first eight
query pairs finished by 1.30 s. Seven covered obligations and one covered
the open-case search. The next seven replies all said unknown before the
deadline interrupted mutation. One must not count those as seven mutants.

## Completing the same check

In a fresh Chromium page at 1280 × 800, navigate to
`/playground?example=6`. Starting immediately before navigation, the
first visible Stop control and verified standing appeared at 2.19 s.
Resize to 390 × 844, choose Continue when offered, then wait for Check to
be enabled again. At 289.68 s the page had the complete receipt. Deep
comparison with the local native checker on the same source and filename
passed, including all seven proofs, one caught and four rejected mutants.
The test used a desktop CPU at both viewport sizes. No phone was measured.

The extension left about ten seconds to spare on this run. It is a bounded
choice for the reader, not a completion guarantee. The early notification
does not reduce solver work. The two runs start their clocks at different
boundaries and cannot establish a speedup.

## What remains uncertain

These single traces do not isolate browser parsing, generation, replay,
worker startup or memory. They do not establish a typical runtime. Measure
those parts, repeat on an unloaded machine and a phone, and test paired
solver execution under the same limits before changing concurrency.
Even ideal overlap of two solver calls saves at most half their combined
time. It cannot by itself bring a 290-second sequential check under a
minute. The first eight pairs already fit, so optimizing module load alone
would miss the expensive part of this example.
