# Stage 14b measurement: native Accord `wc -lc` against uutils Rust

**25 December 2026.** On a cached regular file, how fast is native Accord's
`wc -lc` compared with [uutils/coreutils](https://github.com/uutils/coreutils)
0.13.0 running the same 64 KiB byte-by-byte newline scan?

This supersedes the [17 December local draft](../2026-12-17-stage-14b-wc/README.md)
and its [indexing follow-up](../2026-12-17-stage-14b-wc/indexing.md) at
Accord `main` (`26777f6`), after ownership-IR indexing (14c.0) and zero-copy
chunk reads (14d.3).

## Claim and readiness verdict

**Claim:** For `wc -lc` on a cached 256 MiB regular file using the same
64 KiB byte-by-byte newline scan (`-O2` on both sides, runtime SIMD dispatch
disabled via `GLIBC_TUNABLES`), native Accord (`26777f6`, Clang 23.1) takes
**118.55 ms** on Windows 11 and **89.87 ms** on Ubuntu 24.04 (WSL 2) —
**1.09×–1.12×** matched Rust without release overflow checks (**108.87 ms** /
**80.48 ms**) and **12.0%–15.4% faster (0.88×–0.85×)** than matched Rust
with `overflow-checks = true` (**134.74 ms** / **106.23 ms**), finishing
ahead of overflow-checked Rust in all 24 of 24 paired rounds on both
platforms. Stock uutils Rust (`-O3` with runtime AVX2/SSE2 SIMD dispatch)
takes **43.99 ms** / **17.27 ms** and is shown for context only.

**Verdict (`benchmark-readiness-review`):** `external-evaluation-ready`.
All seven checklist questions are answered below with measured evidence from
928 passing invocations (0 failures), and the frozen replay package
([measure.py](measure.py), [inventory.json](inventory.json),
[samples.csv](samples.csv)) lets any evaluator rerun the comparison.
**Reproduction status:** repeatable by the team across Windows 11 and
Ubuntu 24.04 under WSL 2 on one AMD Ryzen 5 5600X desktop; independent
third-party replication and a dedicated bare-metal Linux or macOS host run
remain open.

## Elapsed time

Each cell shows the median in milliseconds and full range (`min–max`) over
24 fresh processes (2 series × 12 balanced rounds), including process startup
and exit. The three timed inputs are `small.txt` (4 KiB, 51 lines),
`mixed.bin` (64 MiB + 8 B, 263,425 lines, random bytes + NUL/invalid UTF-8
tail), and `lines.txt` (256 MiB + 3 B, 3,355,443 lines).

### Windows 11 (x86_64, Clang 23.1.3, Rust 1.93.1)

| Command | 4 KiB (`small.txt`) | 64 MiB + 8 B (`mixed.bin`) | 256 MiB + 3 B (`lines.txt`) |
| --- | ---: | ---: | ---: |
| Native Accord (`26777f6`) | **7.56** (7.36–8.82) | 36.25 (34.82–42.95) | 118.55 (115.45–121.99) |
| Rust, matched scan (`-O2`) | 9.03 (8.21–10.61) | 34.70 (33.32–41.38) | 108.87 (105.06–118.25) |
| Rust, matched scan + overflow checks | 9.16 (8.43–11.86) | 41.16 (39.94–48.49) | 134.74 (132.39–147.41) |
| Rust, stock release (`-O3`, AVX2/SSE2, context) | 9.16 (8.37–10.09) | 18.02 (17.07–25.38) | 43.99 (40.87–48.80) |

- Separate series medians on `lines.txt`: Accord 118.77 and 117.56 ms;
  matched Rust 110.23 and 106.54 ms; overflow-checked Rust 135.48 and
  133.50 ms.
- Paired wins on `lines.txt`: Accord finished ahead of overflow-checked Rust
  in **24/24** rounds (zero range overlap), and behind unchecked matched Rust
  in **24/24** rounds. On `small.txt`, Accord finished ahead of both matched
  Rust builds in **24/24** rounds.

### Ubuntu 24.04.3 on WSL 2 (x86_64, Clang 23.1.7, Rust 1.93.1)

| Command | 4 KiB (`small.txt`) | 64 MiB + 8 B (`mixed.bin`) | 256 MiB + 3 B (`lines.txt`) |
| --- | ---: | ---: | ---: |
| Native Accord (`26777f6`) | **0.94** (0.86–1.14) | 23.25 (22.73–23.99) | 89.87 (88.09–91.64) |
| Rust, matched scan (`-O2`) | 1.09 (0.96–1.26) | 20.89 (20.42–21.25) | 80.48 (78.79–84.57) |
| Rust, matched scan + overflow checks | 1.02 (0.96–1.29) | 27.43 (26.73–28.55) | 106.23 (104.99–115.71) |
| Rust, stock release (`-O3`, AVX2/SSE2, context) | 1.02 (0.92–1.36) | 5.08 (4.95–5.56) | 17.27 (16.91–17.95) |

- Separate series medians on `lines.txt`: Accord 89.96 and 89.69 ms;
  matched Rust 80.58 and 80.22 ms; overflow-checked Rust 106.43 and
  106.19 ms.
- Paired wins on both `mixed.bin` and `lines.txt`: Accord finished ahead of
  overflow-checked Rust in **24/24** rounds with zero range overlap, and
  behind unchecked matched Rust in **24/24** rounds with zero range overlap.

## What is held equal

Both programs run `wc -lc <file>` on one regular file with a relative ASCII
name and `LANG=C LC_ALL=C`. Both read up to 65,536 bytes per chunk, add the
chunk length to the byte count, compare each byte against `0x0A`, and sum
matches without UTF-8 decoding.

- **Accord (`26777f6`):** [`conformance/programs/wc`](../../../../conformance/programs/wc/wc.accord)
  through `counts_of` and `Tally`. LLVM IR compiled by Clang 23.1 at `-O2`;
  `accord-runtime` compiled by Rust 1.93.1 at `opt-level = 3`, single CGU,
  with `panic = unwind` (from Stage 14e.4).
- **uutils `wc` (`0.13.0`, commit `2a072db2938ee1b697459886ffd171a0f5fd064c`):**
  Both matched builds use Rust 1.93.1, `opt-level = 2`, fat LTO, single CGU,
  and `GLIBC_TUNABLES=glibc.cpu.hwcaps=-AVX2,-SSE2`, selecting `bytecount`
  0.6.9's `naive_count` byte fold (confirmed by `wc --debug`). Accord
  receives the same environment. Both compilers may still auto-vectorize the
  scalar loop.
- **Stock Rust (context only):** `opt-level = 3` with runtime AVX2/SSE2
  SIMD dispatch enabled. It changes both optimization level and algorithm, so
  it is reported as context rather than a matched comparison.

## Safety checks on each side

| Check or cost | Native Accord (`26777f6`) | Rust matched (`rust-o2`) | Rust matched + overflow (`rust-checked`) | Rust stock (`rust-stock`) |
| --- | --- | --- | --- | --- |
| Integer overflow checks | Every `+`, `-`, `*`, negation | Off in release | On across Cargo build | Off in release |
| Bounds checks | Every byte load in `Tally` | Safe slice iterator | Safe slice iterator | SIMD `bytecount` crate |
| Call-depth & fold `requires` checks | Checked at runtime | Not applicable | Not applicable | Not applicable |
| Heap ownership & leak accounting | Non-atomic RC, thread-local allocation count checked at exit, zero-copy `accord_chunk` read | Single reused aligned stack/heap buffer | Single reused aligned stack/heap buffer | Single reused aligned stack/heap buffer |
| Proof-reliant LLVM flags (`nsw`, `nuw`) | None (retained per 14d.4) | Rust compiler guarantees | Rust compiler guarantees | Rust compiler guarantees |
| Static verification | 395 of 395 obligations proved (`Tally` verified; whole program `incomplete`); native equivalence tested, not proved | Rust type & borrow checker | Rust type & borrow checker | Rust type & borrow checker |

## Readiness checklist (all seven questions)

1. **Limiter:** Single-core CPU in the byte scan. Separate profile runs
   (`n = 10` per variant on `lines.txt`) measured **98.3%** CPU for Accord,
   **93.1%** for `rust-o2`, and **97.1%** for `rust-checked` on Windows
   (102.8% for all three on WSL via `RUSAGE_CHILDREN`). All four Windows
   executables performed **4,099** `read_ops` on `lines.txt` and **1,027**
   on `mixed.bin`. A Python read-only 64 KiB loop took a median of
   **31.1 ms** on Windows and **15.5 ms** on WSL (`lines.txt`), confirming
   I/O is not the bottleneck.
2. **Equal tuning:** Same `-O2` level, same 64 KiB chunk algorithm, same
   `GLIBC_TUNABLES` environment, warm page cache, and balanced 4-slot
   rotation; stock `-O3` + SIMD is separated as context.
3. **Physical limits:** 256 MiB / 89.87 ms = **2.85 GiB/s** on WSL (vs
   **16.5 GiB/s** read-only page-cache control) and **2.16 GiB/s** on
   Windows (vs **8.2 GiB/s** read-only control). No physical limit is broken.
4. **Failures & correctness:** All **928 of 928** recorded invocations
   (Windows + WSL, including untimed checks on `empty.bin`, `edge.bin`,
   `long.bin`, warm-ups, profiles, and timed rounds) exited 0 with empty
   stderr, exact expected stdout, and `read_bytes >= file_size` on Windows.
   On Ubuntu WSL, the upstream Linux `uutils` `wc` suite
   (`scripts/check-wc.sh`) passed **68/68** for uutils, **65/68** for native
   Accord (0.09 s), and **65/68** for Node (3.90 s), failing only the three
   documented exceptions in
   [uutils-failures](../../../../conformance/programs/wc/uutils-failures).
5. **Reproducibility:** 24 paired rounds per input per platform across two
   independent series; series medians agree within 1.2 ms (Windows) and
   0.3 ms (WSL).
6. **End-to-end relevance:** Wall time covers the full CLI process from
   spawn to exit; `small.txt` (4 KiB) measures startup + small-file overhead
   directly.
7. **Work inside timed region:** Exact line and byte counts are verified on
   stdout for every invocation, and Windows process I/O counters verify the
   full file was read.

## Protocol and replay

- **Hardware:** AMD Ryzen 5 5600X (6 cores / 12 logical processors), 32 GiB
  RAM, Windows 11 Pro build 26300 and Ubuntu 24.04.3 LTS on WSL 2 (normal
  desktop scheduling, shared host CPU).
- **Frozen files:** [measure.py](measure.py), [inventory.json](inventory.json),
  [samples.csv](samples.csv).
- **Replay:** Follow the build commands in the
  [17 December protocol](../2026-12-17-stage-14b-wc/README.md#protocol-and-replay)
  at Accord commit `26777f6` and uutils commit
  `2a072db2938ee1b697459886ffd171a0f5fd064c`, then run:

```text
python measure.py <build-folder> <build-folder>/first
python measure.py <build-folder> <build-folder>/second
```

Filter [samples.csv](samples.csv) on `phase=timed` and divide `wall_ns` by
`1_000_000` to reproduce every median and range in the tables above.
