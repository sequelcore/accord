# Protocol: what a call costs each map layout

Fixed on 21 December 2026 before the timing runs it describes. Changes made
afterwards are listed at the end.

## Question

The [first experiment](../2026-12-21-native-map-swap/README.md) found two
cases, missing keys in maps of 4 and 2,048 entries, where split arrays were
faster with direct calls and the tree was faster with callbacks. Its two call
paths also differed in compiler and in implementation.

1. With one compiler, one implementation of each layout and one set of flags,
   does the faster layout still change when only the call changes?
2. Does the way of calling change the faster layout in other operations, in
   the receipt reader the materials generator uses, or with rational keys?

The answer can settle how the operations are called. It can't choose a layout.

## What varies

`inline`, `noinline` and `indirect` come from one LLVM IR template for each
layout. Every typed function receives pointers to the values. The three differ
in the call instruction only:

| Name | Call |
| --- | --- |
| `inline` | By name, and LLVM may inline it |
| `noinline` | By name, to a function marked `noinline` |
| `indirect` | By a pointer loaded from a writable external table |

An inlined call also lets LLVM optimize the loop around it. `noinline` against
`inline` measures that loss together with the call. `indirect` against
`noinline` measures the pointer.

Five more configurations connect these to the first experiment:

- `direct` and `callback` are that experiment's own.
- `callback23` is `callback` with the runtime's Rust compiled by clang's LLVM.
- `inline-cmov` and `indirect-cmov` add
  `-mllvm -x86-cmov-converter=false`, which stops LLVM from turning
  conditional moves into branches.

## Before timing

Each must pass on each system, or the README says that it didn't:

- Output equals the first experiment's model, in plain, observed and sanitized
  builds, and every planted fault is rejected.
- Every way of calling does the same counted work in a layout.
- The optimized machine code makes the calls its configuration names.
- Twice the repeats take at least 1.6 times as long, so no loop was removed.

Every timed sample must also give the expected output.

## Samples

| Suite | Program | Allocators | Configurations | Blocks |
| --- | --- | --- | --- | ---: |
| `isolation` | Synthetic lookups, integer keys, 4, 256 and 2,048 entries | System | All eight | 30 |
| `operations` | Synthetic builds, updates, equality and `keys` | System, mimalloc | `inline`, `indirect`, `callback` | 20 |
| `reader` | The generator's receipt reader and the JSON package | System, mimalloc | `inline`, `indirect`, `callback` | 20 |
| `rational` | A Rust stand-in that replays the scorer's histograms | System, mimalloc | `inline`, `indirect` | 10 |

`SUITES` in [run.py](run.py) fixes the workloads and repeats. The new lookup,
`once`, never asks for a key twice. A branch predictor can learn the repeated
keys of `misses`.

- Runs start only once the machine's user confirms that it is idle.
- Each sample is a new process pinned to one logical processor.
- Each block runs every configuration of a workload once, in random order.
  Blocks also run the workloads in random order.
- Each suite runs both layouts' `inline` executable twice in a block. The
  second, `inline-again`, shows the difference between identical programs.
- Blocks take turns at five code offsets: 0, 16, 32, 48 and 1,040 bytes. The
  `rational` suite has one.
- A random amount of environment, below 4 KiB, moves the stack.
- A group of samples starts after 1.5 seconds in which the whole machine stays
  below 15% busy. If a reading reaches 25% during the group, the group runs
  again. The files keep every attempt, and the analysis uses the last. This
  rule reads the load and never a time.
- Two runs with different seeds, 1 and 2, are reported separately.

**Budget.** Two runs on Windows and two on Linux, each at most 90 minutes of
machine time apart from waiting. **Stopping rule.** The block counts are final.
No block is added after seeing a result, and no sample is dropped except by the
load rule. A run that fails or passes its budget is reported as it stands.

## Analysis

[analyze.py](analyze.py) takes the ratio of two configurations within each
block, then the median over blocks. Its 95% interval comes from 1,000 bootstrap
draws, first of code offsets and then of blocks within them. Five offsets are
few, so the intervals are approximate. There is no correction for the number of
comparisons.

- A workload is **unusable** if an interval for identical programs lies wholly
  outside 0.95 to 1.05 in either run.
- A **reversal** needs a usable workload in which the tree-to-split intervals
  of two configurations lie on opposite sides of 1, in both runs.
- The first question is answered yes for a case if `inline` and `indirect`
  reverse there, and no if both intervals lie on the same side of 1 in both
  runs. Anything else is undecided.

## Known before the protocol

Unpaired trial runs came first and shaped it. On Linux at 2,048 missing keys
they suggested that the reversal persists and starts when the call is no longer
inlined. The `noinline`, `cmov` and `once` cases exist because of them. They
also showed that LLVM moved the equality test out of the first experiment's
loop in two of the new configurations. The programs here prevent that. Trial
times are not evidence. They are kept apart, outside this record.

## Changes afterwards

22 December 2026, before the first timing run:

- The `rational` suite has 10 blocks instead of 20. A dry run of one block of
  each suite, whose times were discarded unread, showed that 20 would pass the
  budget.

After the runs, with no effect on them:

- `scaling` had failed on Windows for split arrays in `small` at 2,048 entries
  and in `keys`. Longer runs showed that the work grows, so the suites went
  ahead. The README reports the failure.
- `analyze.py` can read compressed files.

### Corrections after the audit

22 December 2026. No sample was taken, dropped or changed, and the rules for a
reversal and for a usable workload are the same. Nothing here accepts a result
that the protocol rejected.

- **Replay placement.** The analysis drew `rational` samples as five code
  offsets. The replay had been built once, so it was one. Its intervals now
  draw blocks only. No median changed. Later builds place its code at the five
  offsets and check where it landed.
- **Scaling.** The failures on Windows were in `small` at 2,048 entries and
  `keys`, both in split arrays. The analysis now takes the names of workloads
  that failed and reports them apart, outside the count of reversals. Later
  runs repeat them 160 and 100,000 times instead of 20 and 5,000. The check
  still asks for 1.6.
- **Counted work.** `work` goes round every key. `work.csv` stays as it was
  counted, and `work-whole-rounds.csv` holds the new counts.
- **Planted faults.** Each must fail the check that names it, in the words, with
  the exit code and with the output expected of it.
- **Older versions in the replay.** Each kept version was compared with a copy
  of the model made after the insertion that could change it. The copy is now
  made before. A layout that writes into an older version fails the check.
- **The flag.** The results describe what `-x86-cmov-converter=false` changes
  within one way of calling. That comparison wasn't planned.
