# Native `wc -lc` after the ownership IR replaced the emitter

**Local check, 21 December 2026.** Does building every function through
the [ownership IR](../../native-ownership-ir.md#steps-and-their-checks)
slow down the [14b scan](../2026-12-17-stage-14b-wc/README.md)? Step
14c.0f removes the old emitter only if it doesn't, beyond the scan's
measured spread.

It doesn't. On both large inputs, the paired median ratio of the new
executable's time to the old one's stayed within 0.6% of 1, and within
2% on the small file. The new executable was faster in 11 to 14 of 24
rounds. In the 14b follow-up on this environment, the slowest run took
26% longer than the fastest on the large text file, 36% on mixed bytes.

## Elapsed time

Each cell gives the median in milliseconds and the full range of 24
fresh processes, 12 in each of two series. The inputs are the 14b
fixtures: 4 KiB, 64 MiB plus 8 mixed bytes, and 256 MiB plus 3 bytes of
80-byte lines. Each pairing ran its own two series.

| Against `c13708b` | 4 KiB | Mixed bytes | Text |
| --- | ---: | ---: | ---: |
| Accord before | 0.93 (0.79–1.08) | 24.53 (23.39–55.67) | 97.39 (92.95–132.51) |
| Accord after | 0.93 (0.78–1.23) | 24.93 (23.75–46.09) | 94.92 (93.01–135.74) |
| Rust, matched scan | 1.00 (0.91–1.37) | 20.51 (19.88–27.75) | 79.94 (77.10–156.72) |
| Rust, matched with overflow checks | 1.07 (0.91–1.50) | 27.05 (26.05–64.54) | 107.12 (101.85–273.42) |
| After ÷ before, paired | 1.005 (0.882–1.251) | 1.006 (0.828–1.115) | 0.997 (0.902–1.060) |
| Rounds the new one was faster | 11 of 24 | 11 of 24 | 14 of 24 |

| Against `1d5eef2` | 4 KiB | Mixed bytes | Text |
| --- | ---: | ---: | ---: |
| Accord before | 0.92 (0.78–1.20) | 24.60 (23.59–27.33) | 94.19 (91.76–103.74) |
| Accord after | 0.91 (0.77–1.07) | 24.27 (23.53–27.69) | 95.25 (91.85–102.76) |
| Rust, matched scan | 1.09 (0.93–1.38) | 20.32 (19.68–22.40) | 82.27 (76.22–86.29) |
| Rust, matched with overflow checks | 1.04 (0.95–1.40) | 26.61 (25.67–29.45) | 105.77 (101.45–116.70) |
| After ÷ before, paired | 0.981 (0.809–1.173) | 0.998 (0.940–1.019) | 1.000 (0.972–1.039) |
| Rounds the new one was faster | 14 of 24 | 13 of 24 | 12 of 24 |

`c13708b` is the parent of this change, with steps 14c.0a to 14c.0c,
where the emitter still wrote the functions that hold values on the
heap. `1d5eef2` is the revision the [indexing follow-up](../2026-12-17-stage-14b-wc/indexing.md)
measured after borrowing. Its WSL medians were 28.12 ms for mixed bytes
and 108.07 ms for text, so this host ran faster today. Compare
executables within one table, not across days.

The new medians still fall between the two matched Rust builds on both
large inputs. Most of the highest values in the first table come from
round 6 of its first series, which slowed all four variants.

## What was compared

All three compilers built the same [word counter](../../../../conformance/programs/wc),
whose source and [runtime](../../../../crates/accord-runtime) are the same
at all three revisions. Each was built with `cargo build --locked
--release --bin accord` and Rust 1.93.1, then built the counter with
`--target native` and Ubuntu's clang 20.1.2, the version the indexing
follow-up used on Linux. The new compiler is `c13708b` with steps 14c.0d
to 14c.0f applied.

| Compiler | LLVM IR, SHA-256 | Lines | Definitions |
| --- | --- | ---: | ---: |
| `1d5eef2` | `43388a196184978de065570580be6bc0ea0c0aa39ba4031502de99eef0c32e55` | 15,081 | 107 |
| `c13708b` | `43360d97eccf7746bf00d8f9690e3429d3c32593d101c0f0aeff2b2a68915e1f` | 15,053 | 107 |
| After | `fdd4933bee35f1a3eee27ecaec07104c9aa0ee7adb9a86e72402d5bd0889743d` | 13,808 | 98 |

The `1d5eef2` IR matches the one the indexing follow-up measured byte for
byte. The matched Rust executables are that follow-up's own Linux builds
of uutils 0.13.0, SHA-256 `1b251e6125d0b6e7e46f0cb7360a08c4078b2ef4247216097259aa2ab9102221`
for the matched scan and
`3a72ba966e88a65e67bb8198753040895aaea4d2ed5df1705450ad698a289a2e` with
overflow checks, with the hardware dispatch
[README](../2026-12-17-stage-14b-wc/README.md#what-the-comparison-holds-equal)
describes.

## Protocol

Ubuntu 24.04.3 on WSL 2, on the [14b desktop](../2026-12-17-stage-14b-wc/README.md#protocol-and-replay),
its own Linux filesystem, CPython 3.12.3. Nothing else built or tested
while the series ran, and the load average stayed below 1.6. The
[runner](../2026-12-17-stage-14b-wc/measure.py) ran unchanged with
`--indexing`, twice for each pairing, one series after another. `native`
is the old executable and `optimized` the new one.

The runner checks the fixture hashes, exact output, empty standard
error, the exit code and a 30-second timeout. All 928 recorded
invocations passed, with no retries or dropped outliers. The
[samples](samples.csv) add a `pairing` column, `A` for `c13708b` and `B`
for `1d5eef2`. Select `phase=timed`, pool both series by pairing, input
and variant, and divide `wall_ns` by one million. Pair the two Accord
results by series and round.

This is one host, and WSL shares the Windows scheduler. It answers whether
the change slows the scan down here, not how fast native code is.
