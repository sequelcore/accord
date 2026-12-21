# What the checker and collection runtime need to preserve

**Exploratory results, 21 December 2026.** These tests extend the
[previous experiments](../2026-12-20-native-collections/README.md) at
`c13708bf56372715a2ea9373ff050709908d023e` on the same Windows x64 toolchain.
The compiler changes ran in a disposable copy. The
[selection proposal](../../native-collections.md#review-of-the-selection-method)
remains open. No timings or layout rankings follow from these checks.

## Can the checker supply a type for each concrete expression?

Before running the probe we required a type for each visited expression,
including new bindings and each specialization of a generic function.
A missing type must stop emission.

One probe recorded the address, expression and type after successful
inference. It discarded observations across checker retries and required
both the address and expression to match the final tree. A second pass
walked the final tree after generic expansion, identifying each occurrence
by concrete function and child path. It used checked annotations, signatures,
local bindings and operand context, with address and expression matching
disabled as sources of types.

| Program | Visited occurrences | No matching address and expression | Missing after final walk |
| --- | ---: | ---: | ---: |
| Scorer | 4,649 | 1,503 | 0 |
| Materials generator | 8,133 | 2,700 | 0 |
| Word counter | 8,934 | 1,677 | 0 |

The two methods agreed wherever the first returned a type. Of 437 single
conformance files, 278 reached the observation point and 251 contributed
expressions. The final walk supplied all 3,095 types with no observed
disagreement. The 159 files that stopped earlier supply no evidence.
These checks stopped before solving. The walk covered concrete, non-spec
function expression bodies and decision rows. It did not cover every
kind of body, contract or machine. Coverage alone cannot establish the
correctness of a type for which only one method returned an answer.

A generic membership function produced separate instances for `i32`,
`i64`, `List<Text>` and `u8`. Suppressing the type of its first bound
operand made the strict probe exit 4 before it wrote the TypeScript module.
The intact run emitted the module. The probe audited a separate table.
Production emitters do not consume it.

**Recommendation.** Have the checker carry resolved types through each
rewrite, including synthetic expressions. Validate completeness on the
final concrete body. A backend should never need to recover a lost type
from an address or repeat the probe's inference rules.

## What can agreement between executors miss?

The expected effect order was fixed before running either executor.
For nested membership the inner key prints L, its list element prints M,
and the outer set element prints R. A separate case checks a one-element
list against two candidate lists. The first candidate differs and the
second prints R. An empty collection still has to evaluate the key.

| Case | Expected | Original interpreter | Original TypeScript | Both with probe |
| --- | --- | --- | --- | --- |
| Nested membership | LMR | RLM | RML | LMR |
| Two candidates | LR, found | LR, found | RL, missed | LR, found |
| Empty collection | L, absent | L, absent | L, absent | L, absent |

The variant bound the left operand once under a fresh internal name,
kept its type and compared lists and byte sequences by contents. It
passed the [earlier checks](../2026-12-20-native-collections/observe.py),
including byte-key enumeration and a name collision. A second build in a
new process emitted identical TypeScript for the generic case. This
does not establish stable names across builds in a long-running process.

Both original and experimental TypeScript passed type checking on a
separate set of six hits and six misses. The original missed three hits
involving nested text lists, their equality and a list of byte sequences.
The variant returned all twelve expected answers. Its six Accord examples
passed, with zero proof obligations and an incomplete receipt.

Reversing the outer membership operands in the shared rewrite made **both**
executors print RLM. A TypeScript test double that threw on the first write
reported R on the original and reversed versions and L on the corrected
version. A separate depth-limit case reached the left operand's limit
first in the interpreter and experimental native executable. Node finished
normally, outside the [documented comparison range](../../../typescript.md).

## Does the proof describe the intended lookup?

Check a guarded lookup, remove its guard, then guard only a different
map. The first obligation was proved and the other two refuted. Suppressing
the lookup obligation made all three files unverified with zero obligations.
An expected obligation count detected the omission.

For a stronger control, require the key in **both** maps, then read the
left. Use two singleton maps with key 1 and opposite Boolean values.
Redirecting the read to the right preserved one proved key obligation
and reversed both TypeScript answers. On the first input the left value
was true. Adding an independently written example expecting true changed
the faulty file's result to failed under cross-check, with the obligation
still proved. The clean file passed both checks.

Keep source obligations, expected results and effect order as separate
checks. A proof of key presence says nothing about which value was wanted.

## Can two layouts share the same operations?

A standalone Rust test used the split array and weight-balanced tree.
Retain an outer map with two keys sharing an inner text map. Change one
inner value in a new version. Check both versions, the unchanged sibling,
a missing key and ordered entries. Separately replace 1/2 with a freshly
allocated 2/4, query with 3/6, and check the old value and size. No
rational comparison used pointer identity.

| Layout | Direct comparisons | Indirect calls | Root bytes | Extra tracked bytes for one wrapped root |
| --- | ---: | ---: | ---: | ---: |
| Split array | 31 | 31 | 48 | 64 |
| Weight-balanced tree | 23 | 23 | 8 | 24 |

The callback took two typed references and returned an integer ordering.
Debug LLVM output contained indirect calls for all three key types.
Within each layout both paths matched on comparisons, tracked creations,
requested bytes, retains and releases. Four hundred size reads changed
none of these counters. Dropping all versions cleared the tracked ledger.
Wrapping an already cloned root in an additional reference-counted handle
cost one creation in either layout. The byte totals include the prototype's
two-word header. Other pointer interfaces may have different costs.

Keep root storage private to each layout. The experiment exercised Rust
comparators, not the complete Accord calling convention. The decisive
check remains swapping layouts in compiled programs under the
[ownership migration](../../native-ownership-ir.md#steps-and-their-checks)
with real payloads, observable evaluation order and independent ownership
checks. Reopen the boundary if either layout requires an avoidable copy,
allocation or scan, or if the swap changes proofs or observable behavior.
