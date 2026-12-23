# Protocol: the eight pairs a busy machine left incomplete

Fixed on 23 December 2026 before any time below was taken. Changes made
afterwards are listed at the end.

## Question

The [matched groups](../2026-12-22-windows-matched-groups/README.md) left eight
pairs of a workload and an allocator incomplete, because another program kept
the machine busy. Do these pass the same check in a quiet hour, and where they
do, how do the layouts compare?

| Workload | Allocators |
| --- | --- |
| `replace`, 2,048 entries | System, mimalloc |
| `duos`, 256 | System, mimalloc |
| `apart`, 2,048 | System, mimalloc |
| `shared`, 2,048 | System, mimalloc |

This is a new experiment and not a continuation. That protocol says its `long`
set isn't run again, and its record stays as it is: incomplete there. Its 417
finished groups are not pooled or used to fill a block here. No pair that it
accepted or rejected is timed again.

## The check

It is that protocol's, unchanged, and so is the code: `matched.py` of that
folder, with its `long` set. In short:

- 48 configurations: two allocators, four workloads, two layouts, three ways of
  calling. 20 blocks, four at each of five code offsets. The repeats are its
  `REPEATS`.
- Twice the repeats take 1.9 to 2.1 times as long, from `n/2` to `n` and from
  `n` to `2n`, with the whole 95% interval inside. `n/2` takes at least 1 ms at
  the median. Every output is right.
- A pair is accepted only if both layouts pass with all three ways of calling.
  A configuration that lacks a block is incomplete. Undecided isn't a pass.

What differs is the seed: **11** for the check, and **12** and **13** for the
two timing runs. The matched groups used 1, and then 1 and 2. All outputs are
new files.

## Timing

Only pairs accepted by this check are timed, by that protocol's rules: two runs
of 20 blocks in groups of four samples, the band of 0.95 to 1.05 for the same
executable, and the verdicts `split faster`, `tree faster`, `undecided`,
`unusable` and `incomplete`. If no pair is accepted, nothing is timed.

## When it runs and stops

- **Before the check and before each timing run.** No build or test of ours
  runs. In the last two minutes at least 90% of the load readings are below
  15%. The waits before all three add up to at most 90 minutes. When they are
  used up, what hasn't started isn't measured.
- **During.** A group starts after 1.5 seconds below 15%, and runs again if a
  reading reaches 25%, at most 20 times. Then that configuration is incomplete.
- **Budget.** An hour for the check and an hour for each timing run, waiting
  between groups included. What isn't reached is incomplete.
- **Once.** Each of the three runs once. After a time is written, nothing is
  run again, extended or added, whatever the load or the times were. A start
  that stops before it writes any time may be corrected, and is reported.
- **Other programs** are left alone. Every attempt is written, those on a busy
  machine included.

## Inputs

The executables are those the matched groups timed, not a new build.
[inputs.sha256](inputs.sha256) names the 60 that this check can start and the
scripts it runs. Before the first wait:

- `run.py dispatch` finds the calls that each program names;
- each of the 60 gives the model's output for each workload at one repeat, and
  no time of those runs is kept;
- the tests of `matched.py` and `scaling.py` pass.

The hashes are taken again after the last run and must be the same.

## Known before the protocol

- The machine isn't idle now. Another project's Unreal build kept it at 50% to
  100% for part of the 20 seconds sampled at 01:56. It may do so again, and the
  rules above then leave pairs incomplete.
- The matched groups' `long` run made 417 good groups in an hour, mostly
  waiting. Their set `targets`, with 960 groups, took 34 minutes.
- No growth or ratio was worked out here from the unfinished `long.csv.gz`. Its
  first two rows were seen while its format was read. The
  [call-path experiment](../2026-12-21-native-call-paths/README.md) has earlier
  Windows ratios for these pairs, which the matched groups excluded.

## Changes afterwards

None to the rules. The first start stopped at once, before a group or a time:
the script that waits for a quiet machine read the load file before `load` had
made it. It then waited two minutes before its first reading, and counted them
as waiting.
