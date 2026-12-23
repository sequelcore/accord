# Do the times set apart on Windows measure their work?

**Result, 22 December 2026: not shown.** The check of the two workloads that the
[call-path experiment](../2026-12-21-native-call-paths/README.md#checks) set apart,
`small` and `keys` at 2,048 entries, stopped at its load limit. Both stay set
apart, and neither was timed again. None of the ten other `operations` workloads
was accepted either: most growths were too uncertain with five blocks, and
two were outside the limits. **No layout or way of calling is compared here.**

[protocol.md](protocol.md) fixed the check, the limits and the stopping rules
before the runs.

## What happened

| Set | Outcome |
| --- | --- |
| `apart` | **Incomplete.** After 8 minutes, one group of `small` in split arrays had run 20 times, and a load reading had reached 25% in every one. No configuration has its 15 blocks, so none has a verdict |
| `others` | Complete in 13 minutes. 54 of 254 groups ran on a busy machine and ran again |
| Timings | Not run, since nothing in `apart` was accepted |

Before each set the machine passed the idle rule: the median load was 4%, and 94%
and 95% of the readings were below 15%. All samples gave the model's output.

The group that never passed takes about 13 seconds, so it meets some 50 load
readings. One at 25% rejects it. Its own page faults may add to the load, which
wasn't separated from the desktop's applications. Shorter groups would meet
fewer readings, but that would be a new protocol, not a repeat of this one.

## The other workloads

Of 120 configurations, at the repeats they were timed with:

| Allocator | Pass | Undecided | Fail |
| --- | ---: | ---: | ---: |
| System | 18 | 40 | 2 |
| Mimalloc | 25 | 35 | 0 |

[results.md](results.md) has every growth.

- **The failures are both split arrays with the system allocator.** `small` at 256
  entries with `callback` grows 2.62 times (2.31–2.91) from 500 repeats to 1,000.
  `duos` at 2,048 with `inline` grows 1.78 times (1.68–1.89) from 5 to 10. The old
  check passes both, since it had no upper limit and allowed 1.6.
- **Undecided isn't a sign of a fixed cost.** 230 of the 240 medians lie between 1.9
  and 2.1. Five blocks, one at each code offset, are too few to put a whole
  interval there. With mimalloc every median does.
- The other medians outside the limits are all with the system allocator, in `small` at
  256, `replace` at 2,048, `duos` at both sizes and `apart`.
- With 240 intervals and no correction for their number, some would fall
  outside by chance.

The call-path experiment's times and its rules stand as published. But on
Windows its ratios for `small` at 256 entries and `duos` at 2,048, with the system
allocator, rest on times this check doesn't accept. One is its remark that
building a map of 256 entries takes the tree 0.8 times as long there.

## The fixed cost

Trial runs, on a busy machine and before the protocol, counted page faults of
`small` at 2,048 entries. They are not evidence of time, but the counts hardly
varied between ways of calling:

| Repeats | Split, system | Split, mimalloc | Tree, system | Tree, mimalloc |
| ---: | ---: | ---: | ---: | ---: |
| 20 | 2,100–6,100 | 1,800 | 1,800 | 1,600 |
| 80 | 4,400 | 1,800 | 3,500 | 1,600 |
| 160 | 29,900 | 1,800 | 5,800 | 1,600 |
| 640 | 121,600 | 1,800 | 20,400 | 1,600 |

So with the system allocator the cost isn't paid once. Windows' heap keeps
taking new pages, in steps that depend on the number of repeats, and more
repeats don't remove it. The call-path README's account, from fewer repeats, was
that the faults of the second repeat never come again. Why the heap does this
wasn't established. For `keys` there is a fixed cost near 5 µs, which 3,200,000
repeats in split arrays, some 5 ms, make negligible.

## What is still needed

1. A new protocol with shorter groups, one configuration in each, and at least
   15 blocks for every workload. Keep the limits for growth and load.
2. For `small` with the system allocator, decide whether the heap's page faults
   belong to the layout's cost. If they do, proportional growth is the wrong
   question for it.

Until then the Windows ratios of the two workloads support no conclusion.

**Later.** [Shorter, matched groups](../2026-12-22-windows-matched-groups/README.md)
followed the first point, and answered the second: the recurring faults
belong to split arrays with that allocator. That record says which Windows
ratios count. The verdicts here stay as they are.

## Reproduce

Build `out/built` as the
[call-path experiment](../2026-12-21-native-call-paths/README.md#reproduce) says,
with this folder beside the other two in `kit`. The runs used clang 23.1.3,
mimalloc v3.7.2 and Rust 1.93.1, on a Ryzen 5 5600X with Windows 11 under its
balanced power plan. The rebuilt programs passed that experiment's `dispatch`.

```text
python kit/2026-12-22-windows-scaling/test_scaling.py
python kit/2026-12-21-native-call-paths/run.py load load.txt
python kit/2026-12-22-windows-scaling/scaling.py idle load.txt
python kit/2026-12-22-windows-scaling/scaling.py check out/built apart.csv 1 load.txt
python kit/2026-12-22-windows-scaling/scaling.py judge apart.csv
python kit/2026-12-22-windows-scaling/scaling.py check out/built others.csv 1 load.txt others
python kit/2026-12-22-windows-scaling/scaling.py judge others.csv others
```

`load` runs beside the others until stopped. `judge` exits 1 for both files here.
The `.csv.gz` files hold every attempt, those on a busy machine included.
