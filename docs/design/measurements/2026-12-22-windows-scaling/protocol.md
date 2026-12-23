# Protocol: do the times set apart on Windows measure their work?

Fixed on 22 December 2026 before the measurements it describes. Changes made
afterwards are listed at the end.

## Question

The [call-path experiment](../2026-12-21-native-call-paths/README.md#checks) set
two workloads apart on Windows, `small` and `keys` at 2,048 entries, since
twice the repeats of split arrays took less than 1.6 times as long. Its check
also had no upper bound, and its corrected repeats were only tried on Windows
with `inline` and the system allocator.

1. At repeats chosen for it, does the time of those two workloads grow with
   the repeats, under both allocators and every way of calling?
2. Does the time of the other `operations` workloads, at the repeats they were
   timed with, under both allocators and every way of calling?
3. Where the answer to 1 is yes, how do the layouts compare?

This can't choose a layout or a way of calling, and says nothing of Linux. The
first experiments' data, protocols, conclusions and what they set apart stay as
they are.

## The check

Each configuration runs `n/2`, `n` and `2n` repeats, where `n` is what is timed.
It **passes** only if all of these hold:

| Condition | Why |
| --- | --- |
| Every sample gives the model's output for its repeats | Wrong work has no time |
| Every block has every sample, from a group that saw a quiet machine | Nothing is filled in |
| `n/2` repeats take at least 1 ms at the median | The clock ticks every 100 ns |
| From `n/2` to `n`, and from `n` to `2n`, the time grows between 1.9 and 2.1 times | Below |

**Why 1.9 and 2.1.** If a run takes `F + cn`, twice the repeats take
`2 / (1 + F/T)` times as long, where `T` is the time of the longer run. Growth of
1.9 is a fixed cost of 5% of the timed run, and of 2.1 a run that has 5% less
than its share. The call-path experiment lets two identical programs differ by as
much, 0.95 to 1.05. A fixed cost within the limits moves a ratio of two layouts by
no more than that. The first threshold, 1.6, let 25% through.

The growth is the median over blocks of the ratio within a block. Its 95%
interval comes from 1,000 bootstrap draws of code offsets and then of blocks.
The **whole interval** must lie between the limits. If it lies wholly
outside, the configuration **fails**. If it holds a limit, it is **undecided**.
A failure, an undecided growth and a missing sample count the same. A workload
is accepted under an allocator only if all six configurations of it pass: two
layouts, each with `inline`, `indirect` and `callback`.

The check can't see a loop that stays while LLVM moves its work out. For that
there are the call-path experiment's `dispatch` and counted work.

## What runs

| Set | Workloads | Repeats timed | Blocks |
| --- | --- | --- | ---: |
| `apart` | `small`, 2,048 entries | 640 | 15 |
| | `keys`, 2,048 entries | 3,200,000 in split arrays, 20,000 in the tree | 15 |
| `others` | The other ten of the `operations` suite that repeat equal work | As they were timed | 5 |

- `keys` copies 2,048 keys in the tree and none in split arrays, so no one count
  suits both. Its layouts are compared by the time of a repeat. That is fair
  only because the check bounds the fixed cost in each.
- `versions` adds to a history that grows, so its time isn't meant to be
  proportional. It has no verdict here.
- The programs, harness, code offsets and flags are the call-path experiment's,
  built again from its two patches. Each block has one of the five code offsets.
- The order of groups, and of samples in a group, is random. A random amount of
  environment moves the stack. Each sample is a new process, pinned to one
  processor.

If a workload of `apart` is accepted under an allocator, it is timed there with
`inline`, `indirect`, `callback` and `inline` again, in both layouts, in 20 blocks
with each of the seeds 1 and 2. The analysis and the rules for unusable
workloads and reversals are the
[call-path protocol's](../2026-12-21-native-call-paths/protocol.md#analysis).
A workload that isn't accepted is not timed.

## When it stops

- **Before.** No build or test runs. In the two minutes before, at least 90% of
  the load readings are below 15%. Otherwise nothing is measured.
- **During.** A group starts after 1.5 seconds below 15%. It runs again if a
  reading reaches 25%. After 20 attempts at one group, the run stops and is
  reported as incomplete. This rule reads the load and never a time.
- **After.** Each set is checked once, with seed 1. The repeats, limits and
  block counts are final. No failure is run again, and no block is added after
  seeing a result.
- **Budget.** 60 minutes for the checks and 60 for the timings, apart from
  waiting. No other workload is timed.

## Known before the protocol

Trial runs on a busy machine chose the repeats. They are not evidence. In them:

- `small` in split arrays with the system allocator kept bringing page faults:
  about 4,400 at 80 repeats, 30,000 at 160, 46,000 at 320 and 122,000 at 640.
  The counts were nearly the same for every way of calling. With mimalloc the
  count stayed near 1,800 at every number of repeats. So the cost isn't paid
  once, as the call-path README supposed from fewer repeats. It comes in steps, and
  a verdict on the system allocator may be a failure.
- `keys` has a fixed cost near 5 µs. A repeat takes about 1.7 ns in split arrays
  and 6 µs in the tree.

## Changes afterwards

22 December 2026, after the runs, with no effect on them or on any verdict:

- `judge` reads compressed files, and says that a file is incomplete where it
  stopped with a Python error. Both exit 1.
