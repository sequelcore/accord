# The Windows pairs a busy machine left incomplete

**Result, 23 December 2026.** Of the eight pairs of a workload and an allocator
that the [matched groups](../2026-12-22-windows-matched-groups/README.md) left
incomplete, five are accepted here and three are not. Fourteen of the 15
comparisons of the accepted pairs are usable. **No layout or way of calling is
selected here.**

[protocol.md](protocol.md) fixed the check before any time was taken. The code,
limits, repeats and executables are the matched groups', with new seeds. Their
unfinished run isn't pooled. [results.md](results.md) has every growth, ratio
and fault count.

## Which pairs count

| Workload | System allocator | Mimalloc |
| --- | --- | --- |
| `shared`, 2,048 entries | Accepted | Accepted |
| `apart`, 2,048 | **Not accepted**: undecided in the tree with `inline` | Accepted |
| `duos`, 256 | **Not accepted**: split arrays fail with `callback`, undecided with the others | Accepted |
| `replace`, 2,048 | **Not accepted**: undecided in split arrays with all three calls | Accepted |

Each of the 24 pairs of the `operations` workloads that can be checked now has a
complete check in one of the two experiments. Seventeen are accepted, 12 there
and five here, and seven are not, four there and three here. `versions` stays
unchecked, since its work grows with its history.

## The layouts, where the times count

The tree's time over split arrays', as the medians of two runs of 20 blocks.
Below 1 the tree is faster. Every usable comparison came out the same way in
both runs.

| Workload | Allocator | `inline` | `indirect` | `callback` |
| --- | --- | ---: | ---: | ---: |
| `shared`, 2,048 | System | 0.15 | 0.04 | 0.05 |
| | Mimalloc | 0.15 | 0.04 | 0.05 |
| `apart`, 2,048 | Mimalloc | Unusable | 3.88–3.89 | 2.97–2.99 |
| `duos`, 256 | Mimalloc | 0.57–0.58 | 0.46 | 0.50 |
| `replace`, 2,048 | Mimalloc | 0.83 | 0.86 | 1.06–1.07 |

- **`apart` with `inline` has no ratio.** In the second run the same split-array
  executable timed twice gave an interval up to 1.08, beyond the 1.05 allowed.
- **`replace` at 2,048 reverses with mimalloc.** The tree is faster with
  `inline` and `indirect`, and split arrays with `callback`, in both runs.
- **`shared` with `inline` depends on where the code lies.** Split arrays take
  about 490 ns a repeat at four code offsets and 930 ns at the fifth, with both
  allocators and in both runs. The interval of the ratio is 0.08 to 0.15. The
  tree is faster at all five.

## The pairs that were not accepted

- `duos` at 256, system allocator: split arrays bring about 2,900, 7,500 and
  15,500 page faults at half, all and twice the repeats, and the time grows more
  than twice. The tree stays at 1,200 faults and passes. Mimalloc stays near
  1,600 in split arrays and passes too. That is the pattern of `small` and
  `duos` in the matched groups. No run here isolates the cause.
- `replace` at 2,048, system allocator: in split arrays the intervals reach from
  1.44 to 2.26. Their page faults are higher at the fewest repeats. The noise
  isn't explained.
- `apart` at 2,048, system allocator: five of six configurations pass. The tree
  with `inline` has intervals of 1.990 to 2.137 and 1.847 to 2.047, just
  outside the limits, so the pair isn't accepted.

Undecided means that 20 blocks didn't settle it, not that the time is
disproportionate. The protocol allows no second run.

## What changes for earlier Windows ratios

| Earlier Windows ratio | Status |
| --- | --- |
| `shared`, both allocators | Use the ratios above |
| `duos` at 256 and `replace` at 2,048, mimalloc | Use the ratios above |
| `apart`, mimalloc | Use the ratios above for `indirect` and `callback`. `inline` stays **excluded** |
| `apart`, `duos` at 256 and `replace` at 2,048, system allocator | Stay **excluded** |

The rest of the matched groups' [list](../2026-12-22-windows-matched-groups/README.md#what-earlier-windows-ratios-are-worth)
stands.

## What ran

| Run | Outcome |
| --- | --- |
| Check, seed 11 | Began after 15 minutes of waiting for another project's work to end. Complete in 38 minutes, 21 of 960 groups run again |
| Timing, seed 12 | Complete in 17 minutes, 31 of 300 groups run again |
| Timing, seed 13 | Complete in 15 minutes, 12 of 300 run again |

The waits took 18.5 of the 90 minutes allowed. No configuration reached 20
attempts, and the most a group needed was three. The longest group took 0.46 seconds.
All samples gave the model's output. The hashes in
[inputs.sha256](inputs.sha256) were the same before and after.

## Limits

- One desktop, one processor and one build, as in the matched groups.
- That the executables are the ones timed there rests on their folder, their
  dates and that session's record. The matched groups published no hashes.
- The machine was in light use, and one status check ran as the check began. The
  load rules covered them like any other program.
- Nothing corrects for the number of intervals, which makes a pair harder to
  accept.

## Reproduce

Build `out/built` and start `load` as the
[matched groups](../2026-12-22-windows-matched-groups/README.md#reproduce) say.
Before each of the three runs, wait until `scaling.py idle` succeeds.

```text
cd ../2026-12-22-windows-matched-groups
python matched.py check out/built check.csv 11 load.txt long
python matched.py judge check.csv
python matched.py time out/built run-1.csv 12 load.txt check.csv
python matched.py time out/built run-2.csv 13 load.txt check.csv
python matched.py report run-1.csv run-2.csv
```

The `.csv.gz` files hold every attempt, those on a busy machine included.
