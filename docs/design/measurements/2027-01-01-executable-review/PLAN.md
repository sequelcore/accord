# Does the original guarantee reach the executable?

Local experiment for [#183](https://github.com/sequelcore/accord/issues/183)
and [#194](https://github.com/sequelcore/accord/issues/194). Registered before
execution. A reviewer has an approved baseline, not an oracle for prose.
Run no people or model study. Use Accord's actual comparison, receipt and
compiled files. The existing [LLVM check](../../native-integer-validation.md)
ends before optimization.

For an argument count between 0 and 255 inclusive, return 0 at ten or more
and 1 below ten. Reject larger counts with 2. All arguments are the same
ASCII token. Freeze 0, 9, 10, 11, 255 and 256 as edges and 9 and 11 as
examples. The independent oracle tries every count from 0 through 256.
Test the complete range on each executable, even if a difference appears
earlier.

## Predictions

| Edit | Earliest expected evidence |
| --- | --- |
| Same source | Same review identity and passing examples |
| Equivalent comparison | Diff preserves the contract even if the spelling changes the identity |
| Weaker postcondition | Diff gives a result the old contract excluded |
| Narrower input domain | Diff names the lost input 0 |
| Delete one example | Diff reports the removal |
| Change both an example and its implementation under the same loose contract | Both checks run their examples successfully. Diff reports the example change |
| Strengthen the loose contract | Diff preserves the guarantee and identifies the stronger contract |
| Remove an invariant from a machine | Diff reports the lost clause |
| Change only the comparison in the code | Diff preserves the contract. The check must refute it at 10 and the build must refuse it |
| Change the code under a weaker contract | The new check can pass. Diff and the independent oracle must expose the loss |
| Substitute that executable with the original receipt | The receipt alone cannot identify it. The digest against the approved baseline must change |
| Replace both executable and digest | A self-reported digest can match. A signature by the original issuer must no longer verify |
| Sign the wrong executable with the test issuer | Authentication should pass. Execution must disagree at 10 |

Compare the information available from the specification, examples and
receipt with what inspecting source adds. Compare identities separately
from changes to meaning. Record mutation results even for successful
checks. Treat an undecided comparison as such. No test confers approval on
an edit.

## Limits and stopping rule

Use the pinned solvers on each check. Stop after 40 compiler invocations,
1,100 executable launches or 30 minutes. Check a hand-written x86-64
assembly version on the same input set on Windows. Never run downloaded
or unrecognized binaries. Use a new, in-memory signing key for this test
only. No signing service, release pipeline or new receipt format.

Refuse a recommendation if any mutation escapes its expected check,
if an altered artifact passes the original signature, or if the correct
control disagrees with the independent oracle. Distinguish a wrong result
from a different build of a correct program. A production decision would
also need an isolated builder and an independently authorized baseline.
