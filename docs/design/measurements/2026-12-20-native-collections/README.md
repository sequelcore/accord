# Native collection experiments, 20–21 December 2026

**Exploratory.** These checks test the [proposed selection method](../../native-collections.md#review-of-the-selection-method)
at `c13708bf56372715a2ea9373ff050709908d023e`. They cannot select a
representation or establish a performance ranking.

## Earlier evidence

An independent observer matched all 2,239,980 operations in eight ordinary
captures. Removing a size read or enumeration, substituting size for
enumeration or redirecting size to an equal-length version still passed
validation in both the historical scorer and the generator. The replay
scanned 5,208,757 entries for size reads in the historical scorer per
candidate. Keeping the tags but dropping 1,695 nested references in the
scorer and 139 in the generator escaped all four candidates' checks.
The evidence archive also lacked the required `fixtures.txt` name.
These observations concern the earlier prototypes only.

## Expectations fixed before the new runs

- Check integer and nested list membership against independently written
  positive and negative examples. Demand a byte array for byte keys from
  both maps and sets. Check generated TypeScript at compile time and at run
  time. Examples alone say nothing about proof obligations.
- Expect two effectful operands to print `LR` once, including when a checker
  rewrite supplies the operands to a helper in a different order. Check
  against the [evaluation rule](../../../native.md#how-it-runs) even if
  both executors agree. Compare guarded and unguarded lookup obligations.
- Remove a repeated child while leaving another owner alive. The model
  must catch the lost field even when counts balance. A separate count
  fault must fail the physical check. Retain older versions throughout.
- Exercise a split array and a tree with direct and indirect comparison.
  Require the same ordered contents, constant-time size without visits
  and preserved snapshots. Record work separately for each layout.
  A standalone result leaves the compiled application check open.

## Source observations

Windows x64, Rust 1.93.1, clang 23.1.3, Node 24.22.1, TypeScript 7.0.2,
Z3 5.4.1 and cvc5 1.5.0. The [probe](observe.py) writes inputs and logs
to a new directory outside the checkout. From the repository root, set
the [solver variables](../../../../AGENTS.md#checks), then run the following
with a fresh output path.

```text
cargo build --locked --bin accord
npm ci --prefix scripts/typecheck
python docs/design/measurements/2026-12-20-native-collections/observe.py target/debug/accord.exe <new-scratch-directory>
```

The probe exits nonzero on a mismatch. The original compiler produced
11 failed checks, including one aggregate TypeScript check and a repeated
integer case with a different parameter name. These are **not** 11
distinct defects.

| Observation | Expected | Original interpreter | Original TypeScript |
| --- | --- | --- | --- |
| Find 1 in an `i64` list containing 1 | true | true | false |
| Find a separately constructed list with the same text | true | true | false |
| Both corresponding misses | false | false | false |
| Enumerate byte keys of a map and a set | `Uint8Array` at the TypeScript boundary | Boundary specific to TypeScript | Plain arrays with the right entries |
| Left and right operands print their own letters, list membership | LR | LR | RL |
| Same check, map and set membership | LR | RL | RL |

The original native executable printed `LR` for the list case. The
[checker](../../../../crates/accord/src/check/expr.rs) puts the collection
first when rewriting map and set membership. Both executors then agree
on the wrong order. The [TypeScript emitter](../../../../crates/accord/src/typescript/expr.rs)
also evaluates a list receiver before its argument, compares nested
arrays by identity and emits a number where the elements are bigints.
The type checker for the generated modules reported TS2345 for the
integer and TS2740 for both byte results.

### Isolated compiler experiment

The [experimental diff](membership.diff) applies to a disposable copy of
the revision above. Leave the measurement script in the original checkout.
In the copy, apply the diff with `git apply`, build the debug binary, then
run the same probe from the original checkout with the new binary and a
different output directory. No change to the production compiler is implied.

1. Binding the left operand once with its checked type before evaluating
   the right restored integer membership and all three effect orders.
   Nested membership and both byte results still failed.
2. Using recursive equality for nested membership and converting byte
   results to `Uint8Array` fixed those cases. This variant passed the ten
   tests in the conformance test binary. An added case then exposed a
   collision between the temporary `probeKey` and the generated spelling of
   the user's `probe_key`. TypeScript reported TS2339 and Node threw a
   `TypeError`.
3. Using the internal spelling `probe!0` instead passed all focused checks,
   including strict TypeScript checking and the collision case. All ten
   tests in `cargo test --locked --test conformance` passed again. A production
   change would need fresh bindings for nested expressions and preservation
   of source locations. The experiment only carries type information for
   membership. It does not establish completeness across generic instances.

The examples passed in the interpreter. The two byte functions have no
contracts or examples, so the file correctly remained incomplete. In a
separate pair of programs the guarded map lookup was proved and removing
the guard was refuted with an empty map and key zero. These two results
survived the experiment. They give no general proof of translation.

## Checks on the earlier prototypes

The trace runs require the original external audit materials. The source
probe above runs independently of them. The corrected archive's SHA-256
was `80946bf01cc655f07b8be4bdcf4b019e7d0b30bb07fb70bc09353c56261724cc`.
It contained one `fixtures-new.txt` matching the external `fixtures.txt`
byte for byte and zero files under the required name. **Clean extraction
still fails for the full validation workflow.** The following runs used
isolated copies of the audit inputs. Repeating just the two Rust tests
from a fresh extraction of the archived sources and vendored dependencies
reproduced the same fault detections and operation counts.

The independent observer compared each operation from the generated
application with the corresponding trace entry. Both unchanged outputs
matched. For each row below it rejected all four mutations at the first
changed event, including deletions renumbered from that point onward.

| Workload | Remove enumeration or substitute size | Remove size or redirect to another live version |
| --- | --- | --- |
| D0 scorer | 15,214 | 25, version 12 redirected to 11 |
| Materials generator | 55 | 109, version 31 redirected to 30 |

This tests the observer against known capture errors. It does not repair
the original validator or establish completeness for arbitrary programs.

### Two independent ownership checks

Keep two children with values 7 and 9 alive as fixtures. Retain a map
whose first record holds 7 twice and whose second holds 9. Replace the
second record in a new version with two references to 7. Preserve the
record tag. Compare both versions with the expected sequences. Separately,
count distinct physical child slots plus the fixture reference for each
child, then compare with the Rust strong count and the tracked count.

| Planted fault | Contents check | Count check |
| --- | --- | --- |
| Remove one repeated child, remove both, or substitute 9 for the second 7 | Rejected | Passed |
| Hold an extra owner until teardown or inflate only the tracked count | Passed | Rejected |

The clean case passed and the combined checks detected all five faults on
each of P1, P2, P3 and AVL. Dropping both versions restored the fixture
counts. This covers the tested child slots at one update boundary. Full
node accounting, unread children across longer sequences and equal-valued
but distinct objects under a declared retention policy remain open.

### Layout and dispatch

Insert 160 integer keys in order `73i mod 160`, keep the original map,
replace keys 0 through 63, read both sizes 100 times and look up 0 through
160 on both versions. Check ordered results separately. The split array
reads its key length and the weight-balanced tree reads its root size.
Neither size path traverses entries. The 200 size reads changed none of
the following counters.

| Rust prototype | Comparisons | Counted creations | Cumulative requested bytes | Retains | Releases before final checks |
| --- | ---: | ---: | ---: | ---: | ---: |
| Split array | 4,650 | 386 | 300,352 | 2 | 384 |
| Weight-balanced tree | 3,478 | 1,532 | 85,792 | 1,186 | 2,489 |

Within each row, direct comparison and a Rust function pointer passed
through `black_box` gave identical counts. The in-memory root values
occupied 48 and 8 bytes respectively in these prototypes. A uniform
pointer-sized interface still needs a test for extra wrapping or copying.
These are tracked requests, not allocator measurements. No timing or
generated callback comparison ran. The compiled application swap, real
payloads, safety checks on integrated candidates and performance selection
remain pending.
