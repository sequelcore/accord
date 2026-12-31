# Can a direct output buffer meet the SHA-256 budget while bindings preserve proofs?

Registered 2026-12-30 before implementation or measurement at 8e8d13d.
Exploratory retry of [the callback experiment](../2026-12-30-track1-provider-experiment/README.md).
That adapter added 25.899 ns and its checker ignored the binding. Earlier
profiling put a plain out-of-line call at 13.7 ns. No retry samples yet.

Go for further study only if all three gates pass. Reject this ABI on a
timing miss, reject the design on a proof difference or fault escape.
Missing evidence is inconclusive and cannot authorize migration.

1. Check E2 with a scratch compiler that parses a binding manifest,
   resolves fixture, Rust or AWS-LC, hashes the chosen artifact and checks
   its declared contract against the capability. Lower the contract into
   a checked witness and caller. Require zero differences in definition
   hashes, obligations (except reuse) and SMT query keys across three
   successful cross-checks. A changed contract must change hashes and
   queries. Require the checker itself to reject unknown names, wrong
   pins and mismatched contracts. Use the previous record's SHA-256 pins
   for Z3 5.4.1 and cvc5 1.5.0.
2. Require zero escapes in nine cases. Stop before consumption with exit
   4 on length 63, invalid UTF-8, valid UTF-8 violating the character
   count, tag 2 or integer 256 as u8. Reject an impossible witness,
   missing binding, wrong artifact hash and stale example pass after
   editing its body. Test unknown names and contract mismatch separately.
3. Compare direct AWS-LC against an out-of-line C ABI shim with a caller
   buffer and status return. Stage output, validate length, UTF-8 and
   ensures before publication. Avoid callbacks and scalar byte stores
   into the shared buffer. Both arms encode hex and consume 64 code points.
   Check equality before timing. Five fresh processes on Windows x64,
   Ryzen 5 5600X, Rust 1.93.1 release, aws-lc-sys 0.48.0 prebuilt NASM,
   locked Cargo.lock SHA-256
   9f41db514265384d44ecaa0a2061f7529b1b0e3da73bef6263116fa5055a554c.
   Record built hashes afterwards. Per process and size use two warmup
   pairs then 32 alternating AB/BA pairs, 100000 calls per arm at 32 B
   and 32 at 1 MiB, byte 42. No exclusions or reruns. Take medians
   (average middle two) of paired batch means, adapter minus direct in
   ns/call at 32 B and as a percentage of direct at 1 MiB. Require at
   least four of five small medians and the pooled small median at most
   20 ns, and pooled large median at most 2%. Report every run.

One check per functional case. No token counts or authoring tasks.

## Measurements on 2026-12-30

**Go for further study of the fixed-size adapter.** All three scoped
gates passed. This leaves the full migration decision open.

Protocol commit 9cba52f. All five processes finished, with no dropped
pairs or retries. [Raw rows](pairs.csv) are in execution order. The
columns below give batch medians in ns/call and paired overhead medians.
The paired median need not equal the difference of column medians.

| Run | 32 B direct | Adapter | Extra ns | 1 MiB direct | Adapter | Extra % |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 120.382 | 127.6925 | 11.2955 | 589981.25 | 593806.25 | 0.874457 |
| 2 | 117.4025 | 126.941 | 10.8320 | 583842.1875 | 579565.625 | -0.945124 |
| 3 | 114.368 | 123.7165 | 10.4175 | 591534.375 | 597726.5625 | 0.726309 |
| 4 | 134.252 | 143.2295 | 11.1220 | 576334.375 | 579679.6875 | 0.352057 |
| 5 | 114.583 | 124.2295 | 10.7370 | 599512.5 | 595865.625 | -0.002384 |
| Pooled | 117.951 | 127.3175 | 10.9955 | 588434.375 | 589906.25 | 0.290780 |

**Gate 3 met.** Individual pairs ranged from -44.501 to +55.904 ns
and -7.2185% to +8.5512%. These shared-host measurements support only
the registered threshold decision. They don't isolate a bottleneck,
measure end-to-end latency or establish a speedup over the callback.

Before timing, assembly inspection showed the compiler could infer
success. The final [probe](probe.rs) obscures the status with black_box,
inlines validation and checks ASCII once. With exactly 64 bytes, valid
UTF-8 with 64 scalar values is equivalent to all bytes being ASCII.
Release assembly shows four 16-byte stores into the destination, an
out-of-line shim call, status and size branches and the ASCII check.
This does not measure hardware stalls. The fixed buffer covers hex,
excluding allocation, general Unicode output and arbitrary-length Text.

### Checker and fault controls

**Gate 1 met.** Each binding verified with Z3 5.4.1 and cvc5 1.5.0.
Zero differences across 192 definition hashes, 472 proved obligations
(ignoring only reuse) and 452 distinct SMT query keys. Each receipt
reported 20 reused obligations. Weakening equality to a lower bound of
63 on the same AWS-LC artifact changed the hashes of `sha256`,
`digest_bound`, `digest_files` and `digest_texts`. Thirteen distinct
keys disappeared and thirteen new ones appeared. The control verified.

The scratch [checker hook](prepare.py) runs during directory checks.
Its [catalogue](binding.rs) maps three names to fixed executable paths
relative to the package and hashes the actual bytes. Contract-compatibility
checking in `binding.rs` was limited to two fixed string labels
(`exact64` and `atLeast63`) rather than parsing and comparing declared
provider bounds against the capability, so general contract-compatibility
checking remains untested. These local pins identify a build; they supply
no independent evidence about its provenance.

The hook replaces E2's SHA declaration in memory with an Accord witness
returning 64 zeros and a caller requiring at least 63 characters. Because
`resolve` emits only the contract clause and never provider identity into
the lowered source, all three bindings check identical source by
construction; the zero difference confirms lowering omits provider
identity, while only the contract edit tests hash and query sensitivity.
Provider execution, linking, runtime call freshness and receipt v19 remain
open.

**Gate 2 met.** Zero of nine faults escaped. The [cases](cases.py)
observed exit 4 and empty stdout for length 63, invalid UTF-8, 32
two-byte characters in 64 bytes, tag 2 and integer 256. These inject
values directly into the validators, including a separate scalar probe.
The impossible postcondition was refuted. Editing a passing example's
callee from 1 to 0 failed the check. Missing provider and wrong pin
each exited 2, as did the additional unknown name and incompatible
length 63 controls. The valid probe matched SHA-256 of abc.

The first fixture check returned incomplete. A diagnostic repeat and a
two-function reproduction identified undeclared freedom in the witness
and caller. Both length obligations proved, but many strings satisfy
them. On 2026-12-30, after timing and the fault checks, both functions
gained explicit `open when true`. The harness repeated the controls,
saved receipts before asserting success and ran the four checks in
parallel with separate source copies and fresh ledgers. No timing reran.

### Reproduction

Set ACCORD_Z3 and ACCORD_CVC5 as in the previous record. Both executable
hashes matched. From the repository root on Windows with Clang, CMake,
Python and the pinned toolchain, use a fresh scratch folder. Running
timing.py without arguments scores the archived CSV.

```powershell
$d = "docs/design/measurements/2026-12-30-track1-direct-cabi-experiment"
$t = Join-Path $env:TEMP "exp-track1-retry-8e8d13d"
python "$d/prepare.py" $t
cargo build --locked --manifest-path "$t/compiler/Cargo.toml" --bin accord
cargo rustc --release --locked --manifest-path "$t/bench/Cargo.toml" -- --emit=asm,link
python "$d/timing.py" $t
python "$d/cases.py" $t
```

| Artifact | Measured SHA-256 |
| --- | --- |
| AWS-LC library | f03bff63739a6684a31793a73a77ba32405afc33967b2fce1737dac615dfa764 |
| Release probe | 5818162af39ac87e338d54d36430f38f0740a4966d6297ed606f79496bd61904 |
| Initial scratch checker | 812a75ca109bcc11153c1f3e47044080ba47da29f987435926dbe8f25d6baccd |
| Corrected checker with Rust runtime | 4a8e60cded4610e83a21beec1a6d6bb11f1cc3a0d318c864640321d58e426f6a |
| Native fixture | 667ca250a9fa110f222dbf41bedf1efe4750db1535addee71e65332f04d2d845 |
