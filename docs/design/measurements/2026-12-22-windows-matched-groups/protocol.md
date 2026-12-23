# Protocol: do short, matched groups measure the Windows workloads?

Fixed on 22 December 2026 before any time below was taken. Changes made
afterwards are listed at the end.

## Question

The [first check](../2026-12-22-windows-scaling/README.md) accepted no
`operations` workload on Windows. Groups of 13 seconds met too many load
readings, and five blocks gave intervals too wide to decide.

1. In groups under a second and with 20 blocks, does the time of each workload
   grow with its repeats, under both allocators and every way of calling?
2. How many page faults belong to the start of a process, to the first repeat
   and to every repeat after it?
3. Where the answer to 1 is yes, how do the layouts compare?

This can't choose a layout or a way of calling, and says nothing of Linux. Data,
protocols, verdicts and labels of the earlier experiments stay as they are.

## The check

The limits are the first check's, and its code applies them: twice the repeats
take between 1.9 and 2.1 times as long, from `n/2` to `n` and from `n` to `2n`,
with the whole 95% interval inside. `n/2` takes at least 1 ms at the median.
All outputs are right. A workload is accepted under an allocator only if both
layouts pass with `inline`, `indirect` and `callback`. A missing block is never
filled in. An undecided growth isn't a pass.

What differs:

| | First check | This one |
| --- | --- | --- |
| A group holds | One layout with three ways of calling, up to 13 s | One layout with one way of calling, at `n/2`, `n` and `2n`, under a second |
| Blocks | 15 and 5 | 20, four at each of the five code offsets |
| Load is read | Until the last sample ends | Until the first reading that ends after the last sample, so the group's tail counts |
| Expected outputs are worked out | Inside the group | Before any group |
| After 20 busy attempts | The whole run stops | That configuration is incomplete, and the others go on |
| Recorded | Time | Time, page faults, processor time and the group's length |

The interval comes from the first check's bootstrap over code offsets and then
blocks. Twenty blocks keep its five offsets equally filled. No interval is
corrected for the number of configurations. That makes a workload harder to
accept, since twelve intervals must all lie inside.

## Repeats

`REPEATS` in [matched.py](matched.py) gives `n` by workload, allocator and
layout, chosen from the earlier published times to take tens of milliseconds,
or some 8 ms for `keys` in split arrays. They are final. The two layouts have
different `n`, so they are compared by the time of a repeat, which the check
bounds to 5% for a fixed cost.

## Page faults

`faults` counts the page faults of whole processes at one repeat and at five
or fewer larger counts, three times each. Counts don't depend on the load, so
this may run on a busy machine.

- **Start**: the count at one repeat of `keys` or `small` at 256, near 1,200 with
  the system allocator. It lies almost wholly outside the marks that time the
  loop.
- **First use**: what one repeat of a larger workload adds to that.
- **Recurring**: what each repeat after the first adds. A repeat that keeps
  bringing faults pays for them each time, so they are a cost of that layout with that
  allocator and are never subtracted.

A configuration whose recurring faults change with the number of repeats may
fail the check for that reason. It still fails. The faults explain the verdict and
don't replace it. The same program with mimalloc is the control: the layout and the
code are equal, and only the allocator differs.

## Controls

| Control | What it rules out |
| --- | --- |
| Every sample's output equals the model's | Wrong or missing work |
| `run.py dispatch` on the same built programs | Calls that LLVM removed or moved out of the loop |
| Growth limits on both sides | A loop that was removed, and a fixed cost |
| `load`, with nothing running and then in groups | Load that the harness makes itself |
| The same executable twice in each timed group | Noise and order taken for a difference of layouts |

## Timing

Each workload accepted under an allocator is timed there, for each way of
calling, in groups of four samples: split arrays, the tree, and each again. Two
runs, with seeds 1 and 2, have 20 blocks each. For each block the ratio is the tree's time of
a repeat over split arrays'. Its interval is the check's bootstrap.

- **Unusable** if the interval of the same executable over itself, in either layout
  and run, isn't wholly inside 0.95 to 1.05.
- **Incomplete** if either run lacks a block.
- **Split faster** or **tree faster** if both runs' intervals lie wholly on one side
  of 1. Otherwise **undecided**.

Nothing that wasn't accepted is timed.

## When it runs and stops

- **Before each set.** No build or test of ours runs. In the two minutes before, at
  least 90% of the load readings are below 15%. Otherwise it waits, and if that
  doesn't come within an hour and a half in all, nothing is measured.
- **During.** A group starts after 1.5 seconds below 15%, and runs again if a
  reading reaches 25%, at most 20 times. These rules read the load and never a
  time.
- **Order.** `targets` first: `small` at 2,048 and 256, `keys` and `duos` at 2,048.
  Then `rest`, then the timings.
- **Budget.** An hour for each set and each timing run, waiting included. What
  isn't reached is incomplete.
- **After.** Each set runs once, with seed 1. Nothing is run again or added after
  seeing a time.

## Known before the protocol

- Fault counts, taken with builds running: with the system allocator, `small` at
  2,048 in split arrays brings 75 to 315 faults for each further repeat,
  depending on how many there are. In the tree it brings 29 or 30 at any count.
  `duos` at 2,048 brings 220 to 940 in split arrays and 72 to 76 in the tree.
  `small` at 256 brings 1 to 19 in split arrays and none in the tree. With
  mimalloc no workload keeps bringing them. The ways of calling hardly differ.
  So split arrays with the system allocator are expected to fail in those three.
- The durations of groups and the load they add, from trial groups on a busy
  machine whose times were not kept: 0.11 to 0.50 seconds a group. The samples
  keep 5% to 8% of the machine busy and the harness at most 1.3%.
- Microsoft's documentation of
  [heap parameters](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/ns-ntifs-rtl_heap_parameters)
  gives a default of one page for the smallest free block that a heap gives back to
  the system, and of 65,536 bytes for the free memory it keeps before doing so. An array
  of 2,048 entries is larger than a page. Giving pages back and touching them again
  would bring faults that recur in split arrays and depend on what else is free.
  That fits the counts, but no experiment here changes those settings, so it is
  an inference.

## Changes afterwards

22 December 2026, after `targets` and before any time of the other workloads:

- `rest` is split into `short` (`small` at 4 and 32, `replace` at 32 and 256) and
  `long` (`replace` at 2,048, `duos` at 256, `apart`, `shared`), each with its own hour.
  `targets` ran 960 groups in 34 minutes, so the 1,920 of `rest` would have run
  out of time in every configuration. Repeats, limits, blocks and seed are as
  fixed above.
- The first start of `short` stopped in its first group, before a time was written:
  `replace` gave another output than the model at 2,000,000 repeats. It stores the
  number of each repeat, and the program's sum gives 0 for a stored value above
  1,000,002, where the model's has no such limit. The repeats of `replace` at 32 and 256
  entries are now at most 500,000, so that `2n` stays below. `long` never went
  above and ran as fixed.
- `long` met another program that kept the machine above the limit, and could no
  longer finish in its hour. Before its times were judged, the order became:
  timings of what `targets` accepted, then `short`, so that a short quiet spell
  serves the four workloads asked about first. `long` is not run again.
- `load` ended while `long` still waited, which left the run waiting for a reading
  for ever. The run was stopped by hand, near the end of its hour, with every
  finished group written. A run now stops when no reading comes for ten seconds.
