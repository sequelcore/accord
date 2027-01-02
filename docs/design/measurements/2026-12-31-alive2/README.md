# Can Alive2 check what LLVM does to Accord's functions?

**Protocol frozen on 2026-12-31. Ran on 2027-01-01.** This trial
answers [#291](https://github.com/sequelcore/accord/issues/291).

## Question

For how many of the integer functions Accord emits can Alive2 decide that
LLVM's optimized IR refines the original, how long does each take, and does
it catch planted faults?

Alive2 compares two versions of LLVM IR. It can't tell whether Accord wrote
the right IR, which [#177](https://github.com/sequelcore/accord/issues/177)
covers.

## Tools

| Tool | Version |
| --- | --- |
| Alive2 | Tag `v21.0`, commit `913e1556032ee70a9ebf147b5a0c7e10086b7490`, built for LLVM 21 |
| `clang`, `opt`, `llvm-extract` | LLVM 21 |
| System | Linux x86-64 |

Accord [supports clang for LLVM 20 to 23](../../../native.md#clang), so LLVM 21
is in range. A result for LLVM 21 says nothing about the optimizer in another
version. `results.json` records the exact versions and hashes.

## What is compared

**Each function alone.** `llvm-extract` keeps one function and turns
everything it calls into a declaration. Mutable globals, such as the count of
nested calls, become external. Constants keep their values. `clang-21 -O2`
then optimizes that module, and Alive2 checks that the result refines the
function.

**The whole module, counted only.** A build optimizes the whole program at
once. LLVM can then inline a function into its callers and delete it, or
change it using what it knows about its callers. Alive2's
[documentation](https://github.com/AliveToolkit/alive2/blob/v21.0/README.md)
says that it doesn't support such interprocedural changes and may report
false errors for them. The trial therefore optimizes the whole module only to
count which functions are left.

A validated function shows that LLVM preserved it **when compiled alone**. It
doesn't validate the code in an executable.

clang first gives each module the triple and data layout for Linux x86-64,
without optimizing. Accord's IR names neither.

## Which functions count

A function counts if its parameters and result hold only integers, directly
or inside records. `trial.py` finds them in the input. It lists every other
function with the reason it was excluded.

Reading two existing files gave these numbers. Neither count is a result.

| Input | Functions | Integers | Records of integers | Excluded |
| --- | ---: | ---: | ---: | ---: |
| `wc.ll`, SHA-256 `d4182ee7…` | 99 | 7 | 13 | 79 |
| `safety-net.ll`, `eb6675e9…`, built on 2026-12-25 | 455 | 4 | 0 | 451 |

Every exclusion is due to a pointer or a `void` result. Nearly all of
the command guard works on text and lists, so this trial says little about it.

## Possible results

| Result | Meaning |
| --- | --- |
| `validated` | Alive2 found no input, within its bounds, where the optimized function is wrong |
| `refuted` | Alive2 reports an input where it is wrong. Read the log before calling it an LLVM bug |
| `undecided` | The solver timed out or gave up, Alive2 approximated something that matters, or 120 seconds passed |
| `unsupported` | Alive2 couldn't translate the function. The reason is Alive2's own |
| `tool_failure` | A tool crashed, or its report and its exit code disagree. The trial is then invalid |

`alive-tv` exits 0 for a refuted or undecided function. The result therefore
comes from its report, which must agree with its summary. The results also say
whether the body changed, since validating an unchanged function shows little.

## Bounds

- **Loops.** Each loop is unrolled 4 times on both sides. Longer runs aren't
  checked. The results give the loops before and after optimization, and
  `bounded` marks a function that has any.
- **Memory.** Alive2 models a finite number of memory blocks, sized for each
  comparison. `memory_model` records the sizes. It treats the thread-local
  count of nested calls as an ordinary global.
- **Calls.** A called function is unknown: it can return any value and change
  any memory it can reach.
- **Inputs.** Every value is admitted, including ones that Accord's `requires`
  excludes, and LLVM's undefined and poison values.
- **Solver.** 20 seconds for each query, 2 GiB and seed 0. Nothing is retried.

## Planted edits

[faults.json](faults.json) fixes 12 edits to real functions, with the input
that shows each fault. They were written from the IR, before any run.

- **Ten faults:** two wrong `nsw` flags, three changed comparisons, two
  changed constants, a removed stop, a wrong store and swapped branches.
  Three are in the command guard.
- **Two harmless edits:** a correct `nuw` flag and an equivalent comparison.
  They show whether Alive2 also accepts what is right.

Each edit is compared twice:

| Comparison | Before | After | Expected for a fault |
| --- | --- | --- | --- |
| Direct | The original | The edit | `refuted` |
| Optimized | The edit | LLVM's output for the original | `refuted`, except for `nsw` |

The second comparison puts the difference across real optimized code.

**A blind spot by design.** In the second comparison a wrong `nsw` should be
`validated`. The flag allows LLVM to do anything on overflow, so giving the
right answer is allowed too. If Accord itself wrote a wrong `nsw`, Alive2
would accept what LLVM did with it. Only a check of Accord's own translation
can catch that.

An edit applies only if exactly one function has its name and exactly one line
matches. Otherwise the trial stops before Alive2 runs.

## Decision rule

From the issue, with its terms fixed here:

- **Drop it** if any fault expected to be `refuted` is `validated`, or if
  fewer than half of the integer functions, records included, are `validated`
  or `refuted`.
- **Invalid** if any check is a `tool_failure`, or a harmless edit is
  `refuted` for a reason other than LLVM's own output being refuted.
- **CI is an option** only if all faults expected to be `refuted` are. One
  left `undecided` or `unsupported` isn't a miss, but it isn't caught either.

The rule doesn't choose between CI and use by hand. That also depends on the
time, and on how few functions qualify.

## Run it

Use Accord at `a0b5a4d` and the [pinned solvers](../../../../scripts/install-solvers.sh).
Build each of `conformance/programs/wc` and `conformance/programs/safety-net`
with `accord build <folder> --target native --out <output>`. Copy the
resulting `wc.ll` and `safety-net.ll` into a fresh `inputs` folder.
The hashes in [the run record](results.json) identify the inputs used here.

For the checker image, start from Ubuntu 26.04 x86-64 with CMake, Ninja,
Git, Python 3, a C++ toolchain and the packages below. Use the
[LLVM 21 release of Alive2](https://github.com/AliveToolkit/alive2/releases/tag/v21.0).

```sh
apt-get update
apt-get install -y clang-21 llvm-21-dev llvm-21 libz3-dev z3 re2c libzstd-dev libedit-dev libxml2-dev libffi-dev zlib1g-dev
git clone --branch v21.0 --single-branch https://github.com/AliveToolkit/alive2.git /alive
test "$(git -C /alive rev-parse HEAD)" = 913e1556032ee70a9ebf147b5a0c7e10086b7490
cmake -G Ninja -S /alive -B /build-tv -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_CXX_COMPILER=clang++-21 -DCMAKE_C_COMPILER=clang-21 \
  -DLLVM_DIR=/usr/lib/llvm-21/lib/cmake/llvm -DBUILD_TV=1
cmake --build /build-tv -j2 --target alive-tv
cp /build-tv/alive-tv /usr/local/bin/
```

From the repository, with empty `out` and the two IR files in `inputs`:

```
docker run --rm --network none --cpus=2 --memory=5g \
  -v "$PWD/docs/design/measurements/2026-12-31-alive2:/protocol:ro" \
  -v "$PWD/inputs:/inputs:ro" -v "$PWD/out:/out" <image> \
  python3 /protocol/trial.py /inputs/wc.ll /inputs/safety-net.ll /out/run-1 --jobs 1
```

`python3 trial.py --self-test` checks how the script reads reports, without
any tool. Every run starts with it. Each run needs a new output folder, and
writes:

- `results.json`, with every check, exclusion, version and hash;
- `results.md`, the same as tables;
- `logs/`, what Alive2 said for each check;
- `ir/`, every module that was compared.

## Results

Alive2 validated 14 of 24 isolated functions and refuted none. It caught
16 of the 18 comparisons expected to reveal a fault. No fault it should
have refuted was reported as valid. All four harmless comparisons passed.

| Program and signature | Validated | Undecided | Unsupported |
| --- | ---: | ---: | ---: |
| Command guard, integers | 4 | 0 | 0 |
| `wc`, integers | 6 | 1 | 0 |
| `wc`, records of integers | 4 | 4 | 5 |

All 14 validated bodies changed. None had a loop before or after
optimization, so the four-iteration bound did not limit these results.
The [per-function tables](results.md) give the times and the
[run record](results.json) gives the finite memory model for each comparison.
This single run with LLVM 21.1.8 took 179.1 seconds, including 77.7 seconds
in the function comparisons and 65.5 seconds in the edit comparisons.

- `point`, `added` and `width` timed out. The solver could not decide the
  quantified queries for `finish` and `list_width`.
- Alive2 reported a type error on `start`, `flushed`, `after_character`,
  `started` and `step`. All five operate on integer records. LLVM accepted
  the IR. These remain unsupported.
- Alive2 refuted the wrong `nsw` on `plus`, but could not check the one on
  `flushed`. The direct change to the stop in `point` timed out. Comparing
  that change with the optimized original exposed the error.
- In the two reverse comparisons where `nsw` allows the optimization,
  one query timed out and the other was unsupported. Neither confirmed
  the expected refinement.

After whole-module optimization only 37 of 99 `wc` functions and 173 of
455 command guard functions remained. Of the 14 validated in isolation,
only `locale` remained as a separate function. The trial gives no verdict
on the other code produced by inlining.

## Recommendation

Use Alive2 by hand to investigate a particular optimization. It cleared
the coverage threshold, but two expected refutations are missing, so it
doesn't qualify as a CI gate. Keep the independent check of Accord's own
translation. It can catch a wrongly emitted overflow flag before LLVM
is allowed to rely on it.
