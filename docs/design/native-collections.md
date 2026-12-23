# Stage 14c.1: choosing a native map and set representation

**Proposed experiment, 2026-12-20.** The representation is open. This
protocol records how to choose one for [14c.1](../../ROADMAP.md#14c-native-coverage).
It changes no language rule, supported input size or stage target.

**Status, 23 December 2026.** The [ownership migration](native-ownership-ir.md#steps-and-their-checks)
is complete. The standalone probes preserved older versions and handled
equal rational keys in both layouts.

An experimental compiler then [swapped the two layouts](measurements/2026-12-21-native-map-swap/README.md)
in native programs, each with direct comparisons and with callbacks to Rust.
All four gave the expected results, and every planted fault was rejected.
The faster layout changed between the two call paths in two of 40 synthetic
cases. The paths also used different compilers. Isolate the cost of the
calls before ranking layouts, as step 2 below requires. These
times cover no application and no rational keys. Nothing is selected.

The compiler now [builds maps and sets](../native.md#how-it-runs) as a
weight-balanced tree with operations written for each type, so that both
applications can reach native code and settle the choice. Only
`crates/accord/src/native/maps.rs` knows the layout. That is no selection:
sorted arrays stay the control, and a compact B+ tree and a tree with several
entries in each leaf remain unmeasured.

A [follow-up](measurements/2026-12-21-native-call-paths/README.md) used one
compiler and one implementation of each layout, and changed only the call. On
Linux both reversals persist. On Windows one doesn't, and the other is
undecided. Nothing reversed in the generator's receipt reader, nor in a Rust
stand-in with rational keys. It recommends ranking the
layouts with operations compiled for each type, which LLVM can inline. That
choice, and the layout, are still open.

An audit on 22 December 2026 [corrected the analysis](measurements/2026-12-21-native-call-paths/protocol.md#corrections-after-the-audit)
without new samples. The rational replay had one code offset, not five. Two
split-array workloads on Windows are set apart for a fixed cost. The first
counts of single operations had favored the tree. The interpreter and generated
TypeScript now evaluate `k in m` as written, key first, and `keys` of `u8` is
`Bytes` in TypeScript. The [ownership check](native-ownership-ir.md#what-the-verifier-establishes)
now rejects a value borrowed from the wrong operand.

A [second check on Windows](measurements/2026-12-22-windows-scaling/README.md), with
an upper limit too, cleared neither of them. They stay set apart. A
[third, in short groups](measurements/2026-12-22-windows-matched-groups/README.md),
accepted 12 of the 24 pairs of workload and allocator, among them both of these with
mimalloc and `keys` with the system allocator. Split arrays of 256 and 2,048 entries
keep bringing page faults with the system allocator, so building them there has no
usable ratio. The record lists the earlier Windows ratios to exclude.

On 23 December a [separate check of the eight unfinished pairs](measurements/2026-12-23-windows-incomplete-groups/README.md)
accepted five more. Across both checks, 17 of 24 pairs passed and seven did
not meet the criteria. Even among the five newly accepted pairs, the inlined
comparison of independently built maps with mimalloc was too noisy to use.
The faster layout still depends on the workload and how comparisons are called.

## Review of the selection method

**The standalone timing step (Stage 1B) remains blocked.** The original
protocol below remains available for comparison. Its replay results cannot
select a representation. The [experiment record](measurements/2026-12-20-native-collections/README.md)
separates earlier evidence from tests of this proposal.

Keep the interpreter and source obligations independent
of native lowering. Adding another interpreter or moving proofs to a new
shared intermediate language would still leave a shared translation error
undetected if the tests also derive their expectations from that translation.
The [follow-up experiments](measurements/2026-12-21-native-boundary/README.md)
support keeping each executable expression's type with its concrete
function after generic instantiation. Preserve the source operand order
and make comparison by contents explicit. Check both against independent
examples. Reconsider a shared lowering step if distinct backends still
have to reconstruct the same behavior and the same errors recur.

Three failures motivate a change in how to compare collections.

| Earlier check | What escaped | Proposed replacement |
| --- | --- | --- |
| Replay a legal history and compare its output | A missing read or a read from another version of the same size | Write expected operations and source observations independently. Check the producer of each operand in controlled cases. Allow legal elimination of pure work in optimized programs. |
| Replay size and final reads | A scan for size, an extra clone on the last read and validation lookups | Run compiled operations on real values. Count visits, allocations and retains outside timing. Distinguish a borrowed primitive operand from an owned function parameter. |
| Compare value tags and final counts | A tag survived the loss of every nested owner | Check decoded fields, including repeated and unread children, against an independent model after each step. Separately count incoming references to each physical object, visiting each shared container once. |

Source expectations must cover effect order, the first failing operand and
the obligations a guard creates. Two executors can agree on a mistake made
before either runs. Plant wrong operands, reversed effects, a lost guard,
a missing child with a matching count decrement and a count-only error.
Require a named check to reject each fault. A source version can share
storage with another version. Equal keys need not occupy the same address
or be reclaimed at the same instruction across layouts.

### When to choose a layout

1. In 14c.1 try a split array and a persistent tree behind the same
   collection operations. First pin the expected results for lookups,
   updates, equality and key order. Keep earlier versions live and check
   nested values after each update. Compare the interpreter, generated
   TypeScript and both native layouts against those expectations. Exercise the
   [scorer](../../conformance/programs/e2-scorer/input.accord) and
   [generator](../../conformance/programs/e2-materials/wire.accord) as their
   dependencies land. Repeat on the [histogram](../../conformance/programs/e2-scorer/bootstrap.accord)
   when exact rationals are available.
2. For both layouts compare direct calls with typed callbacks to Rust.
   Reject a boundary that changes proofs, evaluation order or ownership
   rules, or forces one layout to box, scan or copy needlessly. If the
   calling convention reverses the comparison, settle it before ranking
   layouts. If swapping fails, decide the representation during 14c.1.
3. If the swap works, use one provisional tree through 14c.6. Preserve a
   repeatable swap test. Whether to maintain a second implementation in CI
   remains open. Record the 14d.1 baseline. Revisit selection in 14d.3 only
   if measurements justify it, using compiled applications and the
   [roadmap checks](../../ROADMAP.md#stage-14-work-sequence).

Keep the inputs, independent observers, planted faults and safety checks
until replacements cover them. Repeat the applicable checks on integrated
code. Require fresh extraction and regeneration for any evidence archive.
This proposal changes no approved stage target, language rule or public API.

## What would change the decision?

The [scorer](../../conformance/programs/e2-scorer/bootstrap.accord) counts
how often each exact difference occurs. Equal durations in the positive
control make many draws hit an existing key. Varying the durations can
turn replacements into insertions. An array with separate buffers can
share the keys on replacement, but inserting a new key copies both buffers.
Building a map of n distinct keys this way copies n(n−1)/2 earlier entries.
A tree copies a path, at the cost of more nodes and balancing rules.
The [materials generator](../../conformance/programs/e2-materials)
also exercises many small maps. Report both applications separately.

Earlier replays used synthetic payloads, interned keys and inferred last
uses. They motivate the comparison. They cannot establish native speed,
live memory or how often separately allocated equal keys occur.

## Candidates and common rules

| ID | Representation | Question |
| --- | --- | --- |
| P1 | Sorted arrays of keys and values | How much does sharing the key buffer on replacement save? |
| P2 | Persistent weight-balanced binary tree, proposed balance parameters Δ = 3 and Γ = 2 | Does copying a short path offset comparisons and per-node allocations? |
| P3 | Persistent B+ tree with exact-sized nodes and sorted leaf arrays | Can a single leaf cover small maps while larger maps share subtrees? |

Use a persistent AVL tree as a control. Specify the weight convention,
empty cases and rotations before testing P2. For P3 record leaf capacity,
internal fanout, occupancy, separator ownership and split rules. Check
each implementation independently. A proof about a tree algorithm does
not verify the implementation.

Use the [built-in order](../types.md#the-built-in-order), equality by
contents across different shapes, and ascending iteration. Specialize
sets without value storage. Preserve old versions. Follow the
[native ownership decisions](native-ownership-ir.md#decisions) for owned
arguments and last use. No in-place reuse or inferred borrowing.

Use the same comparison, search, allocation and counting helpers wherever
applicable. Model a rational as one counted pointer to a canonical
immutable fraction owning its numerator and denominator. Pin
`num-rational` 0.4.2 and `num-bigint` 0.4.8 for this experiment. Preserve
Accord parsing, errors and ties-to-even formatting. Test pointer identity
first, then numerical order or equality. Use fresh, separately allocated
equal keys by default. Measure genuinely shared handles separately for
snapshot, replacement and equality tests. Record identity hits.

## Freeze the inputs

Before timing, archive the source revision, toolchains, allocator versions,
flags, host, seeds, generator, input hashes, expected digests, candidate
parameters, sampling plan and comparison baseline. Keep calibration and
evaluation inputs disjoint. Record any change as a new run.

Start from a copy of the [synthetic controls](e2-human-review/golden/README.md).
Preserve assignment, outcomes, row order and the scorer's own random
sequence (10,000 draws, seed 4607). Generate durations separately with a
pinned integer generator. Record its version, seed, stream and example
outputs. Use one-based reviewer and task numbers r and t. In the table,
u is the next unsigned draw, mod is remainder and jitter is (u mod 7) − 3.

| ID | Input | Role |
| --- | --- | --- |
| D0 | All durations 60 seconds | Historical control |
| D1 | 60 + r seconds | Sensitivity to distinct keys |
| D2 | 45 + (u mod 31) seconds | Independent variation |
| D3 | 30, 45, 60, 75, 90 or 120 seconds with respective weights 5, 15, 45, 20, 10, 5 | Repeated observations |
| D4 | 40 + (r mod 40) seconds plus jitter | Reviewer correlation |
| D5 | Cycle task baselines 20, 45, 90, 180 by t, multiply by (8 + (r mod 5))/10, then add jitter | Task correlation |
| D6 | (30000 + (u mod 60001))/1000 seconds | High precision sensitivity |
| D7 | Interleave small and large collection traces in a fixed, recorded order | Mixed session |

Preserve null first-hit times. For derived inputs cap each non-null
`first_valid_seconds` at its new duration to satisfy the
[input rule](../../conformance/programs/e2-scorer/input.accord).
Validate every fixture before accepting its trace. Do not reweight the
scorer or edit frozen materials. Record actual distinct keys and
replacement rates. D2–D5 are synthetic hypotheses about use.

## Stage 1A: reject incorrect prototypes before timing

1. Write expected observations first. Compare with a deep-copy reference
   and independently checked fixtures. Exercise at least 50,000 seeded
   operation sequences. After each step check retained snapshots, sizes,
   strict order, tree balance, leaf depth, occupancy and separator bounds.
2. Give each version a unique identity, including maps built by grouping.
   Reject unknown reads, reused identities, missing events, nonmonotonic
   operation numbers and inconsistent lengths. Check ordered results and
   output digests outside the timer. Verify that removing a creation event
   and perturbing a golden input each cause a failure.
3. Plant six faults independently. Omit an overwritten value's release,
   release a shared child early, reverse a comparison, skip a difference
   after a shared subtree, break insertion balance or splitting, and leak
   a nested value. Require a named detecting test for each applicable
   fault. Deletion is outside the target.
4. Run AddressSanitizer on full cases and Miri on small tests covering
   unsafe layouts. Inject allocation failures at successive fallible
   boundaries and check cleanup. Test aborting paths in child processes.
   Report unavailable checks as pending. Fix failures and rerun before
   timing. After five engineering days unresolved, exclude the affected
   candidate from this round and record why.

### Count ownership independently

Track each mortal object's initial owner, increments, releases and
deallocation. A move transfers one owner without changing the count.
Reject access after a move or release. Free exactly once on transition
from one to zero. Count skips on immortal literals separately and preserve
the [native count convention](native-code-constraints.md).

For each window, **creates + increments − releases = closing outstanding
references − opening outstanding references**. Count references to fixture
objects too. After dropping outputs, check surviving fixture identities
and counts against the expected state. Require zero change only when the
original ownership state is restored. At full teardown require zero live
mortal bytes and objects, with one deallocation per creation.

Collect telemetry separately from timing. Split collection allocations
from comparison temporaries. Record requested and allocator-usable bytes
where available, cumulative allocations, peak live bytes, copies, count
traffic, comparisons, division calls, rotations and splits. Distinguish
observed events from estimates. Timing alone cannot identify cache misses.

## Stage 1B: calibrate, freeze, then compare

Use an idle Windows x64 host, one pinned performance core and a monotonic
timer. Run the system allocator and a pinned mimalloc separately. Keep
security settings intact. Randomize paired run order and record environment
padding from 0 to 4 KiB. Audit comparable optimization effort and shared
fast paths before timing. Limit candidate-specific optimization time to
twice the least time spent on any candidate, or give all the same budget.

Calibrate only on separate seeds and sizes 12, 48, 320, 1500 and 7500,
plus 32 branches at 4000. Cover small-map churn, incremental rational
builds, replacements, branching and an 80/20 lookup/iteration mix.
Try packed and split buffers for both P1 and P3. Sweep P3 fanout over
4, 8, 12, 16, 24 and 32. Prefer one fanout within 15% of each key family's
best calibration time. Otherwise record and freeze a bounded size-based
rule before evaluation. Never retune on evaluation results.

Report three bands separately.

- **Applications.** D2–D5, the generator and D7. Record the cost of each
  workload without assuming production frequencies.
- **Sensitivity and operations.** D0, D1 and D6. Sweep 4, 16, 64, 160,
  2189, 9005 and 50000 entries for integer pairs, rational keys with
  integer values, text keys with records, and sets. Include missing keys,
  close fractions, 95% lookups, replacement, full and first-tenth scans,
  equal contents with different shapes, a final differing entry, and
  two- and three-level nesting including 200 by 200 maps.
- **Stress.** Build incrementally from empty to 50,000 separately from
  querying prebuilt maps. Retain 64 branches at 2189, 9005 and 50000,
  separating new keys and replacements. A synthetic 20,000-level drop
  chain is optional runtime research outside language conformance.

Use paired time ratios on identical inputs. Start with 30 independent
process pairs per cell. At 30, 40, …, 100 pairs, resample paired blocks
and seeds hierarchically. Report 95% intervals and use simultaneous
intervals adjusted for the eight planned looks for stopping decisions.
Stop when relative half-width is at most 2% (3% below one millisecond)
or the interval lies wholly on one side of the relevant boundary.
At 100 report unresolved comparisons as inconclusive. Diagnose noise
without discarding slow samples selectively. Equivalence requires the
whole interval inside ±10% for applications or ±15% for kernels.

## Selection and confirmation

These proposed bounds apply to this evaluation only. Define the memory
baseline before each case and count additional live collection storage
above it. Record fixture and payload bytes separately.

| Observation | Action |
| --- | --- |
| Correctness, ownership or safety failure, or more than 256 MiB additional live collection storage inside the envelope | Exclude the failing configuration. |
| More than 3× application time or 5× incremental branching memory relative to the best eligible candidate | Investigate and document the cause before advancing. |
| Prototype time ratio r above one | Report the baseline map-time share 0.10/(r−1) needed to reach 10% application slowdown, holding other costs fixed. Enforce the 10% budget only on integrated applications. |

Eliminate P1 early for performance only if both allocators confirm linear
update cost, more than 2× slowdown on D2, D4 and D5, and more than 10×
branching memory, with a tree within 10% on the generator. Consider an
adaptive array/tree design only if P1 beats every tree by over 15% on the
generator and fails a large-map or branching gate. Promote AVL only if
P2 makes at least 15% more rational comparisons and comparison time is at
least 30% of P2 time.

For finalists, confirm actual LLVM application results against the
interpreter and TypeScript on Windows x64, Linux x64 and macOS arm64.
Compare system allocation and mimalloc. Use five link layouts for close
results within 15%. Measure compilation, generated IR, executable code
size across ten instantiations, verifier complexity and end-to-end time.
Retain the [roadmap checks](../../ROADMAP.md#stage-14-work-sequence).

Stop if one tree stays within 10% of the fastest on D2–D5 and the generator
without platform or allocator rank reversals and passes maintenance review.
For split results prefer avoiding a demonstrated scaling cliff within
the application budget. Between trees compare each candidate's worst
time ratio to the fastest across varied scoring, generation, mixed use,
reads and updates. Report each contributing case. Within 0.10 of the
same worst ratio, or under demonstrated equivalence, prefer the simpler
verified implementation.

Use identical diagnostic and change tasks for fresh agents and a blinded
human review. Record time, incorrect edits, help, defects and success on
first and subsequent attempts. Escalate to a balanced human crossover
only if the choice remains unresolved. Record evidence, limitations,
trade-offs and reversal conditions before naming a winner.
