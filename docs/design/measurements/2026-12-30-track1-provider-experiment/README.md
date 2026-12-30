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
