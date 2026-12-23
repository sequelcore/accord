# Two map layouts behind one set of compiled operations

**Exploratory results, 21 December 2026.** Accord programs that use maps and
sets compiled natively with split sorted arrays and with a persistent tree.
Each layout ran with direct comparisons and with typed callbacks to Rust. All
four configurations gave the expected results. Which layout was faster
changed between the two call paths in two of 40 timed cases. The call paths
also used different compilers, so these times cannot rank
the layouts. **No layout or way of calling is selected here.**

This is the swap that [14c.1](../../native-collections.md#when-to-choose-a-layout)
asks for, at `982de87a`. The compiler changes are in
[experiment.diff](experiment.diff) and ran in a disposable copy. Accord's own
source is unchanged and still refuses maps natively.

An audit on 22 December 2026 made the checks of planted faults strict, added
[wrong owners](#wrong-owners) and corrected two rows of the
[counted work](#work-done). The measurements are as they were taken.

## What was compared

| | Split arrays | Tree |
| --- | --- | --- |
| Map in a variable | Two pointers, one to the keys and one to the values | One pointer to the root |
| Set | One pointer to the keys | One pointer to the root |
| Update | Copies the values, and the keys when the key is new | Copies the path to the key |
| `keys` | Shares the keys' array | Builds a list |

The tree is weight-balanced, with Δ = 3 and Γ = 2. The layout and the way of
calling are chosen when the build starts. Both layouts sit behind the same
typed insert, find, `keys`, size, equality, retain and release. The lowering,
the placement of counts and the ownership check do not know which layout they
serve.

- **Direct** operations are LLVM IR written for each type.
- **Callback** operations are Rust functions in the runtime. They receive the
  sizes of the key and value and pointers to typed functions the compiler wrote.

## Expected results came first

[model.py](model.py) holds the expected output. Its fixed cases were written by
hand from the language reference. Its histories come from Python dictionaries
copied whole at every step. The programs, the model and the table of planted
faults existed before the experimental compiler.

Four things changed after the first native runs:

- `shapes.accord` gained two comparisons and a check of the tree's structure.
  Without them `shared-skip` and `no-balance` passed unnoticed.
- The observer began to keep and overwrite freed memory, and the Rust runtime
  was built with AddressSanitizer. Without these, `missing-retain` escaped in
  the tree with callbacks. A freed value has a count of 0, the same as a
  literal, so a second release does nothing.
- The harness gained a time limit and separates allocations left at an
  intentional stop from leaks on successful returns.
- The first counter laws ignored the workload's own maps and arguments. The
  workloads now keep their maps alive and the laws count the arguments.

## Results

| Check | Result |
| --- | --- |
| Source obligations | A guarded lookup is proved. Removing its guard, or guarding another map, refutes it. |
| Interpreter and generated TypeScript | Match the model on 5 programs and 30 histories of 250 operations, except for the deviations below |
| Native output, 4 configurations | Matches the model on the same programs and 360 histories of 250 operations in plain, observed and sanitized builds. Plain and sanitized builds also check 6 stops and a successful lookup. |
| Who holds each value | No mismatch in 215,136 checks of the heap during the histories |
| Differential test against the interpreter | 343,569 calls agree in each configuration. The unchanged compiler compares 246,271. |
| AddressSanitizer, including the callbacks' Rust code | No reports on successful returns in unfaulted builds. Four intentional stops left allocations as described below. |

With leak detection enabled, the direct split-array build reported one
24-byte allocation at each of four overflow stops in [stops.accord](programs/stops.accord)
(`insert`, `value`, `has` and `get`). These reports changed the exit code
from 4 to 1. The [ownership rules](../../native-ownership-ir.md#the-design)
allow live references when execution stops. The harness prints each report
and repeats that stop with leak detection off to check the exact message
and exit code. The successful lookup keeps leak detection on. This checks
stop behavior without establishing that the process freed every allocation
before exiting.

The histories cover integers, texts with lists that repeat a text, and records
with nested maps. They keep every version and read them all again at the end.
The fixed programs cover generic updates, key order for each kind of key,
equality across shapes, missing and guarded reads, and evaluation order.

The observer scans the live heap for addresses. It compares each value's count
with the references it finds and with the variables that the program states it
holds. It uses no type or layout, so an integer equal to a live address would
count as a reference. It is a diagnostic beside the output and the sanitizer,
and proves nothing alone.

In each configuration three existing Rust tests fail, all because they pin that
maps are refused:

- `every_function_is_lowered_or_refused_as_pinned`
- `functions_that_call_the_runtime_are_lowered_and_others_are_refused`
- `every_case_builds_and_runs_as_the_interpreter_runs_it`, at `refused-maps`.
  With that case set aside, the test passes.

The other 72 tests in those two suites pass, and so do the runtime's 10.

### Planted faults

All 12 faults were rejected by their designated checks across 46 applicable
combinations of fault, layout and call path. A fault counts as rejected only
when that check fails with the message, exit code and output that the fault
should cause. The first version of the harness accepted any failure, a crash
or a time limit included.

| Fault | Rejected by | A check that alone would pass it |
| --- | --- | --- |
| `wrong-operand`: a lookup reads the other map | Contents | Counts |
| `reversed-effects`: the operands run in the other order | Contents | Counts |
| `no-guard`: a missing key is read without a check | Sanitizer | |
| `lost-child`: a child and its count both disappear | Contents | Counts |
| `extra-retain`: a count too many | Counts | Contents |
| `held-until-exit`: a count too many, returned at exit | Counts | Contents, count at exit |
| `missing-retain`: a count too few | Sanitizer | |
| `nested-leak`: a value inside a map is not released | Counts | Contents |
| `borrowed-key`: an insert does not own its key | Sanitizer | |
| `reversed-order`: keys sort backwards | Contents | Counts |
| `shared-skip`: a shared part passes for the whole | Contents | Counts |
| `no-balance`: the tree never rotates | Structure | Contents, counts |

### Wrong owners

A lookup's value lives in the map. These controls declare that it lives in the
key instead. [controls.diff](controls.diff) adds them, and the checks that
Accord's compiler has since gained, to the experimental compiler. `owners`
builds each in the four configurations:

| Key | Value | With the new checks | Without them |
| --- | --- | --- | --- |
| Counted, a `Text` | `Text` | Refused: the key doesn't hold the value | Builds, and reads freed memory |
| Not counted, an `i64` | `Text` | Refused: the key holds no reference | Builds, and reads freed memory |
| Not counted, an `i64` | `i64` | Refused: the key doesn't hold the value | Builds and is right, since the value is copied |

The check of counts alone accepted all three. The new checks and the switch
that leaves them out apply to maps only in this patch.

### Deviations that were there before

The native builds follow the [language reference](../../../native.md#how-it-runs).
At `982de87a` the interpreter and TypeScript do not in these cases. All three
have since been corrected, and `source` expects none unless it is told that
the compiler is the `original`:

1. `k in m` evaluates the map before the key in both. When both operands
   overflow, the interpreter reports the map's. This was
   [known](../2026-12-21-native-boundary/README.md).
2. `keys` of a map or set of `u8` returns a plain array where the generated
   module declares `Uint8Array`. Type checking fails with TS2740. This was
   [known](../2026-12-20-native-collections/README.md).
3. **New.** A function named `read` in a module that indexes a text collides
   with the generated `read$`. Type checking fails with TS2300.

## Work done

[work.csv](work.csv) records 176 runs, in builds that were not timed. Both ways
of calling did identical work in every case. No configuration needed an extra
box, scan, copy or count beyond what its layout defines. These are the counts at
2,048 integer keys, for 100 repeats except in the first row. The two rows with
a star are the average over every key, from a
[later count](../2026-12-21-native-call-paths/README.md#the-layouts-themselves).
The 100 repeats in `work.csv` asked only for keys near the tree's root, and
gave it 594 allocations, 28.5 KB and 1,188 comparisons:

| Workload | Split arrays | Tree |
| --- | --- | --- |
| Build the map | 4,096 allocations, 33.6 MB requested | 21,647 allocations, 1.04 MB requested |
| Replace a value * | 100 allocations, 1.64 MB | 1,056 allocations, 50.7 KB |
| Keep each new version | 1.63 MB more alive | 24.6 KB more alive |
| Find a key, twice each * | 2,001 comparisons, 200 retains | 2,112 comparisons, 100 retains |
| `keys` | No allocation | 100 lists, 1.64 MB |
| Compare with a version that shares storage | 204,800 entries | 1,400 entries |

Reading a size visits nothing in either layout. Passing a map to a function
that will be used again costs two retains with split arrays and one with the
tree. This follows from the two pointers and applies to every such call.

## Exploratory times

Each block ran every configuration once in random order, for 15 blocks. The
two runs, [time-1.csv](time-1.csv) and [time-2.csv](time-2.csv), used different
seeds. Running one executable twice in a block gave median ratios from 0.94 to
1.05. Ratios below are medians, with run 2 after the slash.

| Workload | Keys | Tree/split, direct | Tree/split, callback |
| --- | ---: | ---: | ---: |
| **Missing keys** | **4** | **1.26 / 1.25** | **0.91 / 0.94** |
| **Missing keys** | **2,048** | **1.54 / 1.54** | **0.65 / 0.65** |
| Missing keys | 256 | 2.03 / 1.91 | 1.20 / 1.18 |
| Found keys | 256 | 1.92 / 1.86 | 1.35 / 1.35 |
| Found keys | 2,048 | 0.76 / 0.75 | 0.75 / 0.76 |
| Build | 2,048 | 0.56 / 0.56 | 0.66 / 0.68 |
| Replace | 32 | 3.50 / 3.45 | 3.24 / 3.34 |
| Replace | 2,048 | 0.93 / 0.97 | 1.13 / 1.08 |
| Equal, built apart | 2,048 | 19.46 / 18.56 | 3.06 / 3.01 |
| Equal, sharing storage | 2,048 | 0.16 / 0.16 | 0.04 / 0.04 |

- **Two reversals.** For missing keys at sizes 4 and 2,048, split arrays are
  faster with direct calls and the tree is faster with callbacks. The quartiles
  exclude 1 on both sides in both runs. An earlier run without the control,
  which is not kept, showed the same two.
- **Callbacks do not cost each layout the same.** For missing keys at 2,048 they
  multiply the split arrays' time by about 2.5 and the tree's by 1.06. For
  comparing maps built apart, the factors are about 5.1 and 0.84. The cause was
  not investigated.
- **Neither layout is faster throughout.** The result depends on the operation
  and the size.

The timed `replace` at 2,048 makes 5,000 repeats, not quite two and a half
rounds of the keys, so it asks more often for keys near the tree's root.

`versions` also inserts each version into a history map of up to 20,000 entries.
That map dominates its time, so its size column does not describe the cost.

## Limits

- The workloads are synthetic. They mostly use integer keys, whose comparison is
  cheap. No rational key was compared.
- The scorer and the generator still do not build natively. They need exact
  rationals, `for`, `group` and sorting. There are no application times here.
- Everything ran on one Linux x64 machine under WSL 2, with one allocator and no
  pinned core. Windows and macOS were not tried. Some timed regions last only
  microseconds.
- Clang compiled the direct operations and rustc compiled the callbacks, with
  different LLVM versions. The ratios include that difference, not only the
  indirect call.
- The [ownership check](../../native-ownership-ir.md#what-the-verifier-establishes)
  trusts what each map operation declares about its operands, but for where a
  borrowed value lives. The evidence for the operations
  themselves is the observer, the sanitizer and the planted faults.
- The B+ tree and the AVL control from the original protocol were not built.
- `rustc` needed an unstable flag to build the sanitized runtime.

## What is still needed

1. Settle the way of calling before ranking layouts. Compare both with the same
   compiler and LLVM version, and find why callbacks slow the split arrays'
   searches more.
2. Repeat with rational keys, where a comparison costs more, once 14c.3 lands.
3. Measure the scorer and the generator once their dependencies land.
4. Repeat on Windows x64 and with a second allocator.

## Reproduce

Ubuntu 24.04 under WSL 2 on x64, Rust 1.93.1, clang 23.1.7, Node 24.15.0,
TypeScript 7.0.2, Z3 5.4.1, cvc5 1.5.0 and Python 3.12.3. Set the
[solver, clang and Node variables](../../../../AGENTS.md#checks). Work from two
exported copies of `982de87a` outside the checkout, `base` and `probe`, and
copy this directory beside them as `kit`.

```text
npm ci --prefix base/scripts/typecheck
(cd base && cargo build --locked --release --bin accord)
(cd probe && git init -q && git apply ../kit/experiment.diff)
(cd probe && cargo build --locked --release --bin accord)

python3 kit/run.py source base/target/release/accord base/scripts/typecheck/node_modules/.bin/tsc out/source original
python3 kit/run.py native probe/target/release/accord out/native
python3 kit/run.py faults probe/target/release/accord out/faults
python3 kit/run.py work probe/target/release/accord out/work
python3 kit/run.py time probe/target/release/accord out/time-1 1
python3 kit/run.py time probe/target/release/accord out/time-2 2
python3 kit/summary.py out/time-1/time.csv
```

Each command needs a new output folder and exits 1 on any unexpected result.
All six reported 0. `summary.py` prints all 40 timed cases with their quartiles.
Drop `original` for a compiler with the three deviations corrected.
`python3 kit/test_faults.py` tests the checks of planted faults.

For the wrong owners, make a third copy, `controls`. Apply `experiment.diff`,
the second experiment's [calls.diff](../2026-12-21-native-call-paths/calls.diff)
and then `controls.diff`, build it as above and run:

```text
python3 kit/run.py owners controls/target/release/accord out/owners
```

For the Rust tests, set `ACCORD_PROBE_LAYOUT` to `split` or `tree` and
`ACCORD_PROBE_DISPATCH` to `direct` or `callback`, then run these in `probe`:

```text
cargo test --locked --release -p accord --lib native
cargo test --locked --release -p accord --test native
cargo test --locked --release -p accord-runtime
```
