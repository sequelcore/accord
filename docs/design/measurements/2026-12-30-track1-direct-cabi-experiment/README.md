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
