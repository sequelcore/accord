# Short, matched groups of the Windows workloads

**Result, 22 and 23 December 2026.** Of the 24 pairs of an `operations` workload
and an allocator on Windows, 12 now have times that grow with their repeats and
usable ratios. Four do not, three of them because split arrays keep
bringing page faults with the system allocator. Eight were not decided, because
another program kept the machine busy. **No layout or way of calling is selected
here.**

[protocol.md](protocol.md) fixed the check before any time was taken, and lists
the changes since. The limits are those of the
[first check](../2026-12-22-windows-scaling/README.md). [results.md](results.md)
has every growth, ratio and fault count.

## Which workloads count

| Workload | System allocator | Mimalloc |
| --- | --- | --- |
| `keys`, 2,048 entries | Accepted | Accepted |
| `small`, 2,048 | **Not accepted**: undecided in split arrays, with all three calls | Accepted |
| `small`, 256 | **Not accepted**: split arrays fail with `inline`, undecided with the others | Accepted |
| `duos`, 2,048 | **Not accepted**: split arrays fail with all three calls | Accepted |
| `small`, 4 and 32 | Accepted | Accepted |
| `replace`, 32 | Accepted | Accepted |
| `replace`, 256 | Accepted | **Not accepted**: undecided in the tree with `callback` |
| `replace` at 2,048, `duos` at 256, `apart`, `shared` | Incomplete | Incomplete |

The tree passes everywhere except in that one undecided case.

## The layouts, where the times count

The tree's time over split arrays', as the medians of two runs of 20 blocks. All 36
comparisons came out the same way in both runs, and the same executable
timed twice stayed within 0.97 to 1.04 of itself.

| Workload | Allocator | `inline` | `indirect` | `callback` |
| --- | --- | ---: | ---: | ---: |
| `small`, 4 | System | 0.88–0.89 | 0.87 | 0.91 |
| | Mimalloc | 1.15 | 1.09–1.10 | 1.18–1.20 |
| `small`, 32 | System | 1.95–1.96 | 1.89–1.91 | 2.01 |
| | Mimalloc | 1.80–1.82 | 1.70–1.71 | 1.92–1.94 |
| `small`, 256 | Mimalloc | 1.46–1.47 | 1.37–1.39 | 1.94–1.95 |
| `small`, 2,048 | Mimalloc | 0.19 | 0.20 | 0.27 |
| `duos`, 2,048 | Mimalloc | 0.12 | 0.09 | 0.10 |
| `replace`, 32 | System | 3.97–3.99 | 3.86–3.87 | 3.74–3.78 |
| | Mimalloc | 2.76–2.78 | 2.40–2.42 | 2.78–2.81 |
| `replace`, 256 | System | 7.07–7.14 | 6.56–6.64 | 6.53–6.55 |

- **`keys` has no useful ratio, although it was accepted.** A repeat takes split arrays
  1.4 to 1.8 ns whichever way they are called, and the difference is the code offset. That is a few
  cycles for the loop itself. The tree copies 2,048 keys in 4.4 to 4.7 µs, or
  9.1 to 9.3 µs with `callback`. The finding is that the tree copies and split
  arrays don't. The thousands in results.md divide by an almost empty loop.
- `small` at 4 entries with the system allocator favors the tree a little more than in the
  call-path experiment, which had 0.94 to 0.97 at other repeats.

## Where the page faults come from

| Part | What the counts show |
| --- | --- |
| Start of the process | About 1,200 faults with the system allocator and 1,500 with mimalloc, counted at one repeat of a small workload |
| First use | One repeat of `small` at 2,048 in split arrays brings 3,400 more, and one of `duos` 8,100 |
| Every repeat after it | Below |

| Workload, system allocator | Split arrays, each further repeat | Tree |
| --- | ---: | ---: |
| `small`, 2,048 | 75–316, by the number of repeats | 29–30 |
| `small`, 256 | 1–19, more the more repeats | 0 |
| `duos`, 2,048 | 220–944, fewer the more repeats | 72–76 |

With mimalloc none of the workloads keeps bringing faults, and the same programs
pass. The three ways of calling hardly differ.

- **The recurring faults are a cost of the workload**, not of the harness: they
  come in the loop, with every repeat. They stay in the times. Since their
  number per repeat depends on how many repeats there are, no time of a repeat holds for other counts,
  and the check is right to reject one.
- `small` at 256 grows more than twice since its faults do. Within one number of
  repeats, a process with more faults takes longer (correlation 0.87 to 0.94). A
  fault costs about 1 µs, estimated after the runs.
- `duos` at 2,048 and `small` at 2,048 grow less than twice at first. The first use
  weighs on the shorter runs. More repeats would dilute that and not the recurring faults.
- Windows documents that a heap gives free blocks of a page or more back once
  it holds 64 KB of free memory, [by default](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/ns-ntifs-rtl_heap_parameters).
  That would explain why large arrays fault again and the tree's small nodes
  do so less. It is an inference: no run changed the heap's settings.

## The load the harness makes

With nothing running, the median load was 4%. In groups that follow each other
without a pause it was 13% to 35%. The samples explain 6 to 8 points and the
harness's own Python at most 1.2. The rest comes from starting processes, which
shows in the shortest groups most, and wasn't divided further. The check pauses
between groups, and 34 of its 1,920 groups in the two complete sets reached 25%
and ran again. The first check's group of 13 seconds failed 20 times in a row.
The longest in those two sets took 0.47 seconds.

## What ran and what didn't

| Run | Outcome |
| --- | --- |
| `targets` | Complete in 34 minutes, 16 of 960 groups run again |
| `short` | Complete in 36 minutes, 18 of 960 run again. A first start stopped before any time, on a wrong output |
| `long` | **Incomplete.** From its fifth block the load stayed near 13%, or 100% for some minutes, from file searches of another program and the virus scanner reading along. It had 417 good groups when its hour ended, 71 attempts were rejected, and it is not run again |
| Timings of `targets` | Two runs of 11 minutes, 8 and 15 of 300 groups run again |
| Timings of `short` | Two runs of 16 minutes, 15 and 7 of 420 run again |

No configuration reached 20 attempts. All kept samples gave the model's output.
`run.py dispatch` found the calls each program names, before the runs.

The wrong output was the harness's: `replace` stores the number of each repeat,
and at 2,000,000 repeats the program's sum and the model's treat values above
1,000,002 differently. A test now keeps the repeats below that.

## What earlier Windows ratios are worth

The published files keep their numbers and labels. For decisions:

| Earlier Windows ratio | Status |
| --- | --- |
| `small` at 2,048 and `keys`, set apart, mimalloc | Still set apart there. Use the ratios above |
| `keys`, set apart, system allocator | Still set apart there. Use the note on `keys` above |
| `small` at 2,048, set apart, system allocator | **Excluded** |
| `small` at 256, system allocator | **Excluded**, with the remark that the tree takes 0.8 times as long to build 256 entries |
| `duos` at 2,048, system allocator | **Excluded** |
| `replace` at 256, mimalloc | **Excluded** |
| `replace` at 2,048, both allocators | **Excluded**, with the reversal between `inline` and `callback` under mimalloc |
| `duos` at 256, `apart`, `shared`, both allocators | **Excluded** |
| `small` at 4 and 32, `replace` at 32, both allocators; `small` at 256 and `duos` at 2,048 with mimalloc; `replace` at 256 with the system allocator | Use the ratios above, which point the same way |
| `versions` | Never checked, since its work grows with its history |

"Excluded" covers the ratios between layouts and between ways of calling. It
means that the time isn't shown to measure the work, not that the ratio is
wrong. The ranges over both systems in the
[call-path README](../2026-12-21-native-call-paths/README.md#the-layouts-themselves)
include Windows, so for `replace` at 2,048, `apart` and `shared` only their Linux
part stands. The other suites weren't checked here.

## Limits

- One desktop, one processor and one build. Nothing here says how another
  Windows heap or version behaves.
- 20 blocks at five code offsets. Nothing corrects for the number of intervals,
  which makes a workload harder to accept.
- What `small` and `duos` cost with the system allocator in split arrays is still
  open. It needs a count of repeats taken from real use, or a measure that adds
  up faults and time. Proportional growth can't show it.
- `long` needs a quiet hour.

## Reproduce

Build `out/built` as the
[call-path experiment](../2026-12-21-native-call-paths/README.md#reproduce) says.
Keep this folder beside the other three. The runs used clang 23.1.3, mimalloc
v3.7.2 and Rust 1.93.1, on a Ryzen 5 5600X with Windows 11 under its balanced
power plan.

```text
python test_matched.py
python matched.py faults out/built faults.csv
python ../2026-12-21-native-call-paths/run.py dispatch out/built
python ../2026-12-21-native-call-paths/run.py load load.txt
python ../2026-12-22-windows-scaling/scaling.py idle load.txt
python matched.py load out/built load.txt
python matched.py check out/built targets.csv 1 load.txt targets
python matched.py judge targets.csv
python matched.py time out/built targets-run-1.csv 1 load.txt targets.csv
python matched.py time out/built targets-run-2.csv 2 load.txt targets.csv
python matched.py report targets-run-1.csv targets-run-2.csv
```

The call-path `load` runs beside the others until stopped. Repeat the last five
for `short`, and `check` for `long`. The `.csv.gz` files hold every attempt, those
on a busy machine included.
