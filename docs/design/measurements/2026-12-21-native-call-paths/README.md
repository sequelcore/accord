# What a call costs each map layout

**Results, 22 December 2026.** With one compiler and one implementation of each
layout, changing only the call still changes which layout is faster for some
missing integer keys. On Linux it does so in both cases the
[first experiment](../2026-12-21-native-map-swap/README.md#exploratory-times)
found, at 4 and 2,048 entries. On Windows it doesn't at 4, and 2,048 is
undecided. Nothing reversed in the receipt reader or with rational keys. **No layout or way of calling is selected here.**

[protocol.md](protocol.md) fixed the question, configurations, sample counts and
analysis before the first timing run, and lists the changes since. An audit
later [corrected the analysis and the checks](protocol.md#corrections-after-the-audit).
No answer here changed, but some Windows times are now set apart. The complete tables
are in [results-linux.md](results-linux.md) and
[results-windows.md](results-windows.md). [calls.diff](calls.diff) adds the new
configurations to the first experiment's compiler. Accord's own source is
unchanged.

## Programs

| Program | What it is | What it isn't |
| --- | --- | --- |
| [workloads.accord](programs/workloads.accord) | Synthetic single operations, compiled natively | An application |
| [reader.accord](programs/reader.accord) | The materials generator's `wire.accord` and `text.accord`, and the `json` package, unchanged and compiled natively behind a new `main` | The whole generator |
| [replay](replay/src/main.rs) | A stand-in in Rust. It makes the scorer's 40,000 histogram insertions, with exact rational keys, on Rust versions of both layouts | Accord code, or the whole scorer |

The complete scorer and generator still don't build natively. They need
rationals, `for`, `group` and sorting. **Nothing here is an application time.**

[scorer.py](scorer.py) works out the replay's insertions with Python's
fractions. The unchanged scorer, run as generated TypeScript, reports the same
interval ends on all three inputs, D0, D2 and D6.

## The reversals

Ratios are the tree's time over the split arrays', so below 1 the tree is
faster. Each cell has the median and 95% interval of run 1, then run 2.

| Missing keys | Call | Linux | Windows |
| --- | --- | --- | --- |
| 4 entries | `inline` | 1.29 (1.23–1.34), 1.34 (1.23–1.36) | 0.88 (0.84–0.96), 0.89 (0.84–0.98) |
| | `indirect` | 0.87 (0.81–0.95), 0.88 (0.82–0.98) | 0.84 (0.79–0.93), 0.83 (0.80–0.96) |
| | **Reverses?** | **Yes** | **No** |
| 2,048 entries | `inline` | 2.55 (1.49–2.69), 2.57 (1.44–2.62) | 1.25 (0.77–1.32), 1.27 (0.75–1.33) |
| | `indirect` | 0.67 (0.63–0.75), 0.66 (0.64–0.76) | 0.75 (0.73–0.76), 0.76 (0.74–0.77) |
| | **Reverses?** | **Yes** | **Undecided** |

- **The compiler version isn't the cause.** Rust's runtime compiled by clang's
  LLVM (`callback23`) gives nearly the same ratios as by Rust's own.
- **At 2,048, losing the inlining is enough.** On Linux a plain call to a
  function that isn't inlined already makes the split arrays' search 2.9 times
  slower. A pointer instead makes it 3.1 to 3.2 times slower. The tree's search
  gets 13 to 15% faster in both.
- **Learned keys aren't the cause.** `once` asks for each key a single time and
  reverses at the same two sizes on Linux.
- **Code placement matters as much.** One of the five offsets makes the split
  arrays' inlined search at 2,048 1.7 to 1.9 times slower: 32 bytes on Linux
  and 48 on Windows. On Windows that offset puts the tree ahead, and the other
  four put split arrays ahead.
- **So does the form of the search.** With `-x86-cmov-converter=false` the
  split arrays find present keys in 2,048 entries in 0.36 times the time. The tree
  goes from 0.74 to 2.0 times their time on Linux, and from 0.52 to 1.4 on
  Windows, with no change to the call. With the flag, `inline` and `indirect`
  reverse in five of nine lookups on Linux and one on Windows. The flag also
  changes which layout is faster within one way of calling. At 2,048 entries it
  does so for present keys in both ways, and for `misses` and `once` with
  `indirect`, on both systems. On Linux it does for `hits` at 256 with
  `indirect` too. The tree's own times stay within 2%. The
  [tables](results-linux.md#the-branch-free-flag) only describe this, since the
  protocol names no such comparison.

No identical pair of programs differed by more than the protocol allows. That
makes every workload usable by its rule, except those that failed the
[scaling check](#checks) on Windows. The one other reversal under `callback` is replacing
a value at 2,048. On Linux with the system allocator and on Windows with
mimalloc, the tree goes from 0.8 to 0.9 times the split arrays' time to 1.05 to
1.10 times.

## What a call costs in larger programs

Time of each way of calling over `inline`, as the range of both runs' medians
with both allocators:

| Program | Call | Linux: split | Linux: tree | Windows: split | Windows: tree |
| --- | --- | ---: | ---: | ---: | ---: |
| Walk three receipts | `indirect` | 1.02–1.07 | 1.03–1.06 | 1.01–1.05 | 1.02–1.06 |
| | `callback` | 1.08–1.16 | 1.06–1.12 | 1.02–1.10 | 1.03–1.09 |
| Parse a JSON document | `indirect` | 1.11–1.14 | 1.01–1.03 | 1.06–1.13 | 1.01–1.03 |
| | `callback` | 1.31–1.37 | 1.04–1.05 | 1.20–1.30 | 1.01–1.06 |
| Rational histograms, D2 and D6 (stand-in) | `indirect` | 1.12–1.25 | 0.99–1.02 | 1.18–1.34 | 1.00–1.01 |
| Rational lookups (stand-in) | `indirect` | About 1 | About 1 | About 1 | About 1 |

Comparing two rationals costs far more than calling the comparison.

## The layouts themselves

These cover one component and synthetic runs, so they don't rank the layouts.
Times are the tree's over the split arrays' with `inline`, as the range of
medians over both systems and allocators:

| Workload | Tree/split |
| --- | ---: |
| Parse a 43 KB JSON document | 0.22–0.35 |
| Walk receipts of 22, 115 and 762 KB | 0.92–1.02 |
| Rational histograms with 8,400 to 10,000 distinct keys | 0.44–0.72 |
| Rational histogram with 23 or 24 distinct keys | 0.97–1.00 |
| Rational lookups | 0.98–1.06 |
| Replace a value, 32 entries | 2.7–4.2 |
| Replace a value, 2,048 entries | 0.76–1.33 |
| Equal maps built apart, 2,048 entries | 15.7–19.3 |
| Equal maps that share storage, 2,048 entries | 0.14–0.15 |

- `versions` keeps all 8,000 versions of a 2,048-entry map alive. Peak resident
  memory is 158 to 175 MB for split arrays and 9 to 11 MB for the tree. Only
  this workload measures a retained history. The replay's `check` keeps one
  older version in 997 insertions to read it again, and its timed runs keep
  none.
- A peak is the process's: it includes the runtime, the allocator's reserve
  and, for the replay, its input. The bytes of the collections alive are in
  `work.csv`, from an observed build.
- In the reader, peaks differ by at most 3.5 MB, and neither layout is always
  lower.
- `keys` of split arrays does no work beyond a count, so its times are under
  0.1 ms and its ratio means only that the tree copies. On Windows those times
  are mostly fixed cost and support no ratio.
- Building a map favors different layouts by system and allocator. At 256
  entries the tree takes 1.9 times as long on Linux and 0.8 on Windows, both
  with the system allocator. With mimalloc it takes 1.5 times as long on Windows.
  The 0.8 was [later excluded](../2026-12-22-windows-matched-groups/README.md#what-earlier-windows-ratios-are-worth):
  its time doesn't grow with its repeats. The 1.5 was confirmed.

[work.csv](work.csv) counts the work, which doesn't depend on the machine's
load. It comes from observed builds, which count and check every operation and
are never timed. The timed builds count nothing. Bytes are those requested over the whole run. The peak is the most alive
at once.

| Workload | Layout | Comparisons | Retains | Allocations | MB requested | Peak, KB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Walk a 22 KB receipt | Split | 39,376 | 94,287 | 96,682 | 3.4 | 26 |
| | Tree | 53,433 | 61,853 | 101,649 | 3.4 | 30 |
| Walk a 115 KB receipt | Split | 235,345 | 608,921 | 483,562 | 18.8 | 287 |
| | Tree | 262,162 | 372,480 | 515,588 | 18.5 | 351 |
| Parse a 43 KB JSON document | Split | 46,975 | 4,574,838 | 207,388 | 249.6 | 707 |
| | Tree | 53,701 | 135,609 | 245,791 | 80.1 | 644 |

Parsing builds one large map of nodes. Split arrays copy it at each insertion,
which explains their retains and bytes there.

**The first counts of single operations favored the tree.** `work.csv` has 100
repeats of `replace`, `hits` and `misses` at every size. At 256 and 2,048
entries those ask only for the keys inserted first, which lie nearest the
tree's root. [work-whole-rounds.csv](work-whole-rounds.csv) goes round every
key. The timed runs repeat each at least 19 times round. Per operation at 2,048 entries, where `hits`
searches twice:

| Workload | Layout | 100 repeats | Every key |
| --- | --- | ---: | ---: |
| `hits`, comparisons | Split | 19.9 | 20.0 |
| | Tree | 11.9 | 21.1 |
| `misses`, comparisons | Split | 11.0 | 11.0 |
| | Tree | 11.1 | 11.6 |
| `replace`, comparisons | Split | 10.0 | 10.0 |
| | Tree | 5.9 | 10.6 |
| `replace`, bytes requested | Split | 16,400 | 16,400 |
| | Tree | 285 | 507 |

## Checks

| Check | Linux (WSL 2) | Windows |
| --- | --- | --- |
| Fixed programs and 360 histories, `inline`, `noinline` and `indirect`, in plain, observed and sanitized builds | Pass, with 322,704 heap checks | Pass, with as many, but without leak detection |
| 12 different planted faults, in 69 combinations of fault, layout and call | Each rejected by its own check with the failure expected of it | The same |
| Reader against the interpreter, TypeScript and Python's reading of each input, all ten configurations | Pass | Pass, with the experimental compiler's own interpreter and TypeScript |
| Same counted work for every way of calling, 43 cases in each layout | Pass | Pass |
| Machine code makes the calls each configuration names | Pass | Pass |
| Twice the repeats take at least 1.6 times as long, at the repeats timed | Pass | **Fails** for split arrays in `small` at 2,048 and `keys` with the system allocator. Mimalloc wasn't tried |
| The same with the repeats since corrected | Pass, all suites and allocators | Pass with `inline` and the system allocator, the only ones tried |
| Replay's contents, percentiles, older versions and owners | Pass, also under AddressSanitizer | Pass |
| Output of all timed samples | Pass | Pass |

- **The Windows failures are a fixed cost, not removed loops.** Lookups passed.
  In split arrays `small` at 2,048 entries takes 1.2 ms for one repeat and
  16.3 ms for two, then grows in proportion: 37 ms at 20, 63 at 40, 112 at 80
  and 227 at 160. The second repeat brings about 7,300 page faults that never
  come again, which is memory the allocator touches for the first time. Why
  it waits for the second repeat wasn't established. `keys` has a fixed cost
  near 5 µs, as much as thousands of repeats.
- Those two workloads are [set apart](results-windows.md#set-apart-failed-the-scaling-check)
  on Windows for both allocators, and support no conclusion there. The check
  now measures a third point to tell a fixed cost from a removed loop, and the
  repeats for later runs are higher. The threshold is unchanged.
- The check has no upper bound. `small` at 256 on Windows more than doubles
  from 500 repeats to 1,000, also with new page faults, and passes.
- **Later.** A [check with both limits](../2026-12-22-windows-scaling/README.md)
  tried every way of calling and both allocators on Windows. It didn't clear
  the two workloads set apart, and accepted none of the others. A
  [third, in short groups](../2026-12-22-windows-matched-groups/README.md#what-earlier-windows-ratios-are-worth),
  lists which Windows ratios of `operations` are excluded and which it replaces.
- The first oracle for planted faults accepted any failure. One of its
  rejections was a run of `no-guard` that never ended. The harness now wants
  the named check to fail with the words, exit code and output that the fault
  should cause, and a crash, a time limit or another report counts as wrong.
- The observer reads memory a word at a time and takes any word equal to a
  live address for a reference. An integer with that value would count as
  one, so a report can be false and a matching count isn't a proof. It is
  a diagnostic beside the sanitizer and the output.
- AddressSanitizer has no leak detection on Windows. The observer counts owners
  there instead.
- As in the first experiment, stops at an overflow leave one 24-byte
  allocation in split arrays. The harness reports it on Linux and repeats the
  stop with leak detection off.
- An observed build keeps all freed memory, so the 762 KB receipt ran only in
  plain builds.
- In the reader with the tree, `inline` keeps one call to a release function
  that LLVM chose not to inline. No other `inline` build keeps any.
- The two systems' counts are equal, except that bytes alive in the reader
  differ by 280 because its path argument does.
- LLVM moved the first experiment's equality test out of its loop in the new
  `inline` and `noinline` trees. The programs here prevent that. The first
  experiment's published builds kept the test in the loop.

## The timing runs

All four ran in sequence on 22 December 2026, on a Ryzen 5 5600X with Windows
11 under its balanced power plan. Every run has 1,130 groups and 11,380 samples.
A group that saw the machine 25% busy ran again.

| Run | Minutes | Groups run again |
| --- | ---: | ---: |
| Windows, seed 1 | 77 | 191 |
| Linux, seed 1 | 52 | 25 |
| Windows, seed 2 | 56 | 68 |
| Linux, seed 2 | 49 | 21 |

The `.csv.gz` files hold every attempt. Trial times from a busy machine the day
before are excluded and kept outside the repository.

## Limits

- Linux runs under WSL 2. Its virtual processors aren't pinned to real ones.
  There is no macOS, bare Linux, other processor or hardware counter.
- Clang is 23.1.7 on Linux and 23.1.3 on Windows, and the calling conventions
  differ. Compare configurations within a system only. Why the inlined tree
  finds missing keys faster on Windows wasn't investigated.
- Five code offsets are few, and one can move a ratio across 1. The intervals
  are approximate, and nothing corrects for the number of comparisons.
- The `rational` suite has one code offset and 10 blocks. Its samples carry
  offset labels, but one program served them all. Its intervals show how blocks
  differ and nothing about code placement. Later builds place the code at the
  five offsets. Its layouts are Rust, so its calls resemble Accord's but aren't
  the same code.
- The desktop was idle but not bare: its applications stayed open.

## Recommendation

1. **Rank the layouts with operations compiled for each type, which LLVM can
   inline.** Calls through pointers were slower or equal in the reader and the
   replay. They were clearly faster only for some missing keys in the tree, by
   up to 17%. Ranking under callbacks would charge split arrays for the call.
2. **Fix each search's machine code before ranking.** Write the split arrays'
   search without branches, then confirm the result at several code offsets. A
   lookup ratio at one offset isn't evidence.
3. **Weigh maintenance separately.** One Rust runtime is simpler than IR for
   each type. In the reader it costs 2 to 16% on receipts, and up to 37% when split
   arrays parse. Whether that is acceptable is a product decision.
4. **Keep the layout open until 14c.3.** Updates to small maps and most integer
   lookups favor split arrays. Growing large maps and keeping versions favor the tree.
   Only the scorer and the generator, built natively, can show which matters.

## Reproduce

Prepare `base` and `probe` as the
[first experiment](../2026-12-21-native-map-swap/README.md#reproduce) says, with
both measurement folders copied side by side into `kit`. Then apply the second
diff and build. `K` is `kit/2026-12-21-native-call-paths` and `A` is the
experimental `accord`. Mimalloc is v3.7.2, commit
`d152301e379fd5040408a9a1f60b4b0db9811ab4`, and Rust is 1.93.1.

```text
(cd probe && git apply ../$K/calls.diff && cargo build --locked --release --bin accord)
python3 $K/scorer.py probe base/target/release/accord node scorer
```

`inputs` holds the scorer's `D0`, `D2` and `D6` files ending in `.ops` and
`.expected`, and four JSON files:

- `R12.json`, `json.json` and `materials.json` are what `accord check --json`
  prints for the review's R12 card, the `json` package and the generator.
- `observations.json` is `rows` of the first call of
  `test_complete_positive_control_and_false_positive_guardrail` in the
  review's `golden/self-test.json`.

```text
python3 $K/run.py native $A out/native
python3 $K/run.py faults $A out/faults
python3 $K/run.py reader $A base/target/release/accord inputs out/reader
python3 $K/run.py work $A inputs out/work
python3 $K/run.py build $A probe/target mimalloc out/built
python3 $K/run.py dispatch out/built
python3 $K/run.py scaling out/built
out/built/bin/replay-system-0 tree indirect bump inputs/D2.ops inputs/D2.expected check
```

The analysis, the checks of planted faults and the replay's check of older
versions have tests:

```text
python3 $K/test_analysis.py
python3 kit/2026-12-21-native-map-swap/test_faults.py
cargo test --locked --manifest-path $K/replay/Cargo.toml
```

On Windows, put clang's `lib/clang/23/lib/windows` on `PATH` for the sanitizer.
For timing, keep `load` running on Windows, also while Linux is timed:

```text
python $K/run.py load load.txt
python3 $K/run.py time out/built inputs linux-1.csv 1 load.txt
python3 $K/run.py time out/built inputs linux-2.csv 2 load.txt
python3 $K/run.py memory out/built inputs memory-linux.csv
python3 $K/analyze.py linux-1.csv linux-2.csv
python3 $K/analyze.py windows-1.csv windows-2.csv small/2048 keys/2048
python3 $K/analyze.py bytes memory-linux.csv
```
