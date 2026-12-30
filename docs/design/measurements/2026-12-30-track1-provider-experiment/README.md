# Can a program change its SHA-256, files and clock provider without changing a proof, admitting a bad value or paying a measurable cost?

Registered 2026-12-30 before any runs. Exploratory subset of the
[proposal](../../capability-and-provider-boundary.md#the-experiment) at
13687e79df83182e0e0c503292ac4ffb2d899bda. All six must pass for Go.
Unmeasured parts stay inconclusive. A failed gate takes precedence.

| Gate | Expected result and rejection rule |
| --- | --- |
| 1 | Zero changed definition hashes, obligations or solver queries across Accord fixture, existing Rust and AWS-LC bindings of e2-materials SHA-256. Any difference kills the design. |
| 2 | Zero accepted faults. Reject wrong length (63), bad variant (tag 2 of two), invalid UTF-8 (FF), out-of-range integer (256 as u8) and broken foreign postcondition before use with exit 4. Reject an impossible ensures false witness, wrong artifact hash and missing binding before running. Changing a passing provider body to a failing one must expose the stale cached pass. Any escape kills the design. |
| 3 | Reject the adapter ABI if the paired median exceeds +2% for 1 MiB or +20 ns for 32 bytes against a direct AWS-LC C call. Keep the language model. |
| 4 | One cold clock example, zero executions on unchanged rerun, one on provider edit. Otherwise disable caching pending repair and retest. |
| 5 | At most +10% source tokens across all e2-materials Accord files with proposed declarations, bindings and propagated effects. Count identifiers, numbers, quoted literals, compound operators and single punctuation, excluding comments and whitespace. A larger increase or lower honest agent success than runtime fn requires syntax redesign if alone. |
| 6 | Zero byte differences in stdout and matching success across interpreter, generated TypeScript and native on shared digest and token-expiry cases. Any disagreement kills the design. |

One run per functional case and binding. Use a controlled clock before,
at and after expiry with a backwards jump. No file swap, safety-net port
or independent authoring trials (0 tasks per arm) in this scoped probe.
Gate 5 can settle only the token component. Known beforehand: the proposal
reports unchanged obligations for scripted file size. No baseline sampled.

Time release builds on Windows x64, Ryzen 5 5600X (6 cores, 12 threads),
Rust 1.93.1, Node 24.22.1. Compare identical inputs and consumed results,
two warmup pairs then 32 alternating AB/BA pairs per size, 100000 small
or 32 large calls per arm per pair. Report median (middle two averaged),
nearest-rank p95 and range of batch means and paired deltas. No exclusions.
Use aws-lc-sys 0.48.0 with prebuilt NASM (CMake present, nasm absent from
PATH). A system C substitute if build fails gives only indirect evidence.
Record built artifact hashes after compilation.

| Input | SHA-256 unless marked |
| --- | --- |
| Z3 5.4.1 x64 Windows | 3D51A3AACB54506245E205759EE553AC358F1E4B64ECCBD056125B685B26B780 |
| cvc5 1.5.0 Windows x86_64 static | 33A4BC1AA3A705A08151BDEB5AA78C6DF606EDB35A2FBB1AE2874179326C403C |
| aws-lc-sys crate | 82EC955E13EEC806CD038E664FD67B891ED5DF90D973B525CE6B61464F0E2563 |
| runtime os.rs Git blob | da6c95b34720d7f21f49eb7707ada3580f7f0b06 |

## Result on 2026-12-30

**No-Go for this adapter.** Keep the language model under investigation.
The 32-byte paired median exceeded the registered limit by 5.899 ns.
The experiment did not authorize a migration.

| Gate | Result | Scope |
| --- | --- | --- |
| 1 | Inconclusive for the design: the binding is invisible to the checker (0 differences across 190 hashes, 472 proved obligations and 452 distinct query keys) | `PROBE_BIND` is read only when the interpreter runs `sha256`; `accord check` saw identical source under all three bindings, so this confirms checker determinism rather than proof invariance across syntax-level bindings. |
| 2 | 0 of 9 faults escaped (8 planted faults plus 1 false-predicate control) | Five runtime stops, including a separate false predicate control. The impossible witness was refuted. The binder rejected a missing binding and a zero hash. The edited example failed. |
| 3 | Not met | +25.899 ns at 32 bytes (bootstrap 95% CI ~20.0 to 35.8 ns; 6 of 7 independent reruns exceeded 20 ns, so the miss magnitude is noisy and any replacement adapter must be judged across repeated runs) and −0.224% at 1 MiB. |
| 4 | Met for the lowered clock | 1 cold execution, 0 warm, 1 after replacing the tick with zero. Exit codes 0, 0, 1. |
| 5 | Partial | 22,145 to 22,207 tokens across eight files, +62 (+0.280%). No authoring trials. |
| 6 | Met on two shared cases | 0 differing bytes across three backends. Each returned the four bytes `0110` and the 64-byte lowercase SHA-256 of `abc` in separate runs, exit 0. |

### Native calls

The [raw rows](pairs.csv) give bytes, direct ns/call and adapter ns/call
in measurement order. Each row is one pair. No timed pair was discarded.

| Batch mean or paired difference | Median | p95 | Min to max |
| --- | ---: | ---: | ---: |
| 32 B direct, ns | 117.323 | 189.649 | 103.637 to 207.735 |
| 32 B adapter, ns | 145.953 | 237.543 | 123.605 to 249.431 |
| 32 B difference, ns | 25.899 | 79.125 | −22.650 to 79.653 |
| 1 MiB direct, ns | 613637.500 | 1072465.625 | 565256.250 to 1303571.875 |
| 1 MiB adapter, ns | 614732.813 | 801378.125 | 561531.250 to 985465.625 |
| 1 MiB difference, % | −0.224 | 5.727 | −38.524 to 55.775 |

Both arms call AWS-LC's C SHA256, encode hex and return 64 code points.
The [adapter](probe.rs) additionally crosses a Rust C ABI shim and callback,
checks UTF-8 and enforces the character count. The benchmark compares
the two outputs before timing and consumes every result. The callback
writes a fixed array, so the timing excludes Accord heap allocation,
process launch and interpreter routing. Assembly came from the crate.
No system crypto substitute was used.

These are noisy batch means on one shared machine. No profile isolates
the cost of validation from the callback. The large-input spread precludes
a speedup claim. The small-input result rejects this implementation by
the registered rule. A different adapter needs a new run against both
limits. The experiment gives no end-to-end latency prediction.

### What crossed the boundary

[Preparation](prepare.py) adds a branch to a scratch E2 main that calls
its existing `digest_texts` on one entry. [The harness](cases.py) checks
the selected executable against a local pin before starting Accord.
It uses the existing Rust function in process. For AWS-LC it sends bytes
to the benchmark executable. The compiled Accord fixture ignores input
and returns 64 zeros, with its length contract checked by Accord.
Only AWS-LC and Rust should return the known digest.

This is an external binder with process-local selection. Pins are
snapshots of the built artifacts, not a supply-chain trust root.
The checks do not implement manifest parsing, static linking of providers
or receipt v19. A provider choice never enters the v18 proof generator.
[Comparison](report.py) ignores only the obligation reuse flag and uses
the receipt keys for normalized SMT-LIB identity. Rust reused 20 of 472
obligations. The fixture and AWS-LC each reused 472 of 472. These were
not three independent solver runs. It cannot establish
that a new capability contract would be encoded correctly.

The runtime probes call the validation functions directly. Variant and
integer checks use a two-tag scalar test interface. The broken predicate
is injected independently of the compiler's impossible-contract test.
No adapter generator was exercised. The clock lowers to an ordinary
Accord function with explicit ticks at 3599999, 3600000, 3600001 and 1 ms.
The last step simulates a one-hour rollback. The interpreter ledger logs
each execution. The test covers transitive body invalidation for a pure
example. It leaves effectful example syntax and authority derivation open.
The shared digest case uses the backends' existing implementations.
Only the interpreter ran all three E2 bindings.

[Token counting](tokens.py) projects six capabilities, seven Crypto
effect lists, a fixture, foreign declaration and production bundle.
It treats utf8 as built in, groups items with file reads and assumes
standard host providers. This is a source estimate without manifest
tokens or a parser for the proposed syntax.

### Run log and reproduction

Protocol commit `aed79d8`. On 2026-12-30 the initial scratch copy lacked
the two E2 package paths. Restoring them allowed a preliminary check.
After observing the runtime stops and refutation, the harness corrected
the single-file executable name, added missing clock contracts and explicit
open cases after incomplete checks, and moved the digest call from an
unsupported runtime example into main after the clock comparison passed.
The token projection initially failed on items before producing a count.
Setup retries repeated the earlier controls. No input, threshold or timed
sample changed. The timing run occurred once.

From the repository root on Windows, set ACCORD_Z3 and ACCORD_CVC5 to
the pinned binaries. With Python 3.11, Cargo and Clang available, use a
fresh scratch path. The measurement directory is `$d`.

```powershell
$d = "docs/design/measurements/2026-12-30-track1-provider-experiment"
$t = Join-Path $env:TEMP "exp-track1-13687e7"
python "$d/prepare.py" $t
$env:CARGO_TARGET_DIR = "$t/target"
cargo build --release --manifest-path "$t/bench/Cargo.toml"
$env:CARGO_TARGET_DIR = "$t/instrument"
cargo build --locked --manifest-path "$t/compiler/Cargo.toml" --bin accord
python "$d/cases.py" $t
python "$d/tokens.py"
& "$t/target/release/probe.exe" bench | Set-Content -Encoding ascii "$t/pairs.csv"
python "$d/report.py" $t "$t/pairs.csv"
```

The report reads the committed pairs by default. Rebuilt executable hashes
can vary, including across links on this host.

| Measured artifact | SHA-256 |
| --- | --- |
| AWS-LC crypto.lib | 9aefff7539f4d100d50fd1c3f49e6808b25a8ef6b87842203989f1dfb7114e8f |
| Release probe | 2d013ba9ffc697fa7467bd88e500b3bc1656745ba3e8d68acc8bb316fc845b66 |
| Instrumented Accord with Rust runtime | 1d3924a784fadbbbf74cf6fa9b197b186b0b2f4f91c89175b119317648ac28fe |
| Native fixture | 5da5e8cf60a2c63494520ad5bdf18236ac6c8d864d1f1198e005cae8dd4005f7 |
