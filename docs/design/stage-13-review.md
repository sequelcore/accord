# Stage 13 architecture review

13 December 2026 · [baseline ed86abe](https://github.com/sequelcore/accord/tree/ed86abe)

Which choices would be expensive to reverse as Accord grows beyond the
[two E2 programs](stage-13-brief.md)? The immediate risk is that a proof
can describe a different computation from the one that runs. The
[roadmap](../../ROADMAP.md#stage-13-work-sequence) puts that repair first.
The findings below describe the baseline, including the limits of the
experiments. [Stage 13](https://github.com/sequelcore/accord/issues/142)
tracks the delivery checks.

## Evaluation and evidence

On Windows x64 with Z3 5.4.1 and cvc5 1.4.2 (the baseline pin; native Accord
now pins cvc5 1.5.0), run
`accord check wrapper.accord --cross-check` on this input.

```accord
runtime fn read_byte() -> u8 / { stdin }
fn one() -> u8 / { stdin } { read_byte() }
fn same() -> Bool / { stdin } ensures result {
    one() == one()
}
```

Change only the body of `same`. Compare each case in isolation and then
check the two wrapper cases in each order with a shared ledger.

| Body | Reads | Baseline postcondition verdict | Meaning |
| --- | ---: | --- | --- |
| `read_byte() == read_byte()` | 2 | Refuted | Reads can differ |
| `one() == one()` | 2 | Proved | Reads can still differ |
| Bind `let x = one()`, then compare `x == x` | 1 | Proved | Both references name the same result |

The last two cases produced byte-identical solver queries and shared
evidence. The baseline [call numbering](https://github.com/sequelcore/accord/blob/ed86abe/crates/accord/src/identity.rs#L177-L190)
distinguishes direct runtime evaluations but misses ordinary wrappers.
Both solvers accepted the same incorrect translation. Checking the cvc5
proof also succeeded. A certificate can check a formula without checking
that it describes the source program.

A second test opened a six-byte file once and called a byte-counting
function twice on the same stream. It returned 6 and 0. The program
returned 3 when the counts differed, despite a proved `ensures result != 3`.
The interpreter, native executable and Node agreed. The file's overall
standing remained incomplete. [#178](https://github.com/sequelcore/accord/issues/178)
covers evaluation identity and reuse of old evidence.

## Collections and generic code

Check each function separately with the same command and solvers.

```accord
fn nested(s: Set<Set<i64>>) -> i64 ensures result >= 0 { length(s) }

fn mixed(a: Set<u8>, b: Set<i64>) -> Bool ensures result {
    length(a) >= 0 and length(b) >= 0
}
```

The first reached an unreachable ordering branch during proof generation
([#179](https://github.com/sequelcore/accord/issues/179)). The second
produced duplicate declarations that both solvers rejected. Accord
reported undecided ([#180](https://github.com/sequelcore/accord/issues/180)).

Before generalizing collections, compare restricting keys to types with
built-in ordering against explicit constraints for equality and ordering.
The latter could admit new key types but would need a way to establish
the ordering laws. Try a record with reordered fields, an opaque handle
and a function value. Check whether generic instantiation terminates and
whether renaming a type parameter changes reusable proof evidence.

## Streams and resources

Open and fully consume the same small file repeatedly, then wait on
standard input. Measure Windows process handles before exit. Increasing
the count from 1 to 900 reads raised native handles from 52 to 951 and
interpreter handles from 57 to 956. These measurements do not cover Node
or other operating systems ([#181](https://github.com/sequelcore/accord/issues/181)).

The [input rules](../syntax.md) check permission at open time. Passing a
stream can share its position. Test a second traversal, an early stop,
an unused input and a read error before changing when the resource closes.
Compare scoped ownership with explicit consumption. A service that supplies
an operation would still need evidence for any claimed result guarantee.
Measure retained values separately from open files before changing native
[reference counting](native-code-constraints.md).

## Reproducing the scorer

The [scorer](../../conformance/programs/e2-scorer/bootstrap.accord) resamples whole reviewers in the
order their experience groups first appear. Sorted keys change which
reviewers receive the same random draws. Freezing the allocation alone
does not preserve the calculation.

To reproduce the comparison with CPython 3.11.9, take all 90
[allocation rows](e2-human-review/allocation.csv) in file order. Use
zero-based row index `i` and task index `j` (first, second). Set elapsed
seconds to `30 + 3*i + j`, confidence to 50, disposition to
`insufficient_information`, finished to true and first valid time to null.
For a task with a defect, record one valid claim with a valid witness if
`(i+j) % 5` is below 4 for review or 2 otherwise. When no claim was recorded
and `(i+j) % 7 == 0`, add one invalid claim with an empty defect and
invalid witness. Leave all other claim lists empty.

Run `analyze` twice with seed 4607 and 10,000 repetitions. In the second
run only, iterate over `buckets` in sorted key order instead of insertion
order. The rate difference intervals below are rounded to ten decimals.

| Review minus | Original | Sorted groups |
| --- | --- | --- |
| Code | 0.0896028635 to 0.2700348748 | 0.0908579695 to 0.2700208273 |
| Specification | 0.0557927799 to 0.2434027001 | 0.0566677584 to 0.2426814231 |

Both synthetic runs met the same pass mark. These are not participant
results. Compare draws and rounding separately before accepting the port.
At the baseline the [manifest](e2-human-review/material-hashes.json)
also covered both Python tools and both test files. Replacing even the
scorer changes that inventory.

### Stage 13.9 application checks

The [CI check](../../scripts/check-e2.mjs) requires a successful
[`accord check --cross-check`](../receipt.md) for each program before
building it. This catches incomplete receipts even when the program runs.
Examples check particular inputs. A successful check can still report
[mutation warnings](../receipt-json.md#mutation-and-unproved-claims).

The check runs the [scorer](../../conformance/programs/e2-scorer/main.accord)
on 180 synthetic observations. It compares the interpreter's output with
Node's byte for byte and the parsed report with the [CPython control](e2-human-review/golden/README.md).
The two random generators use the same seed and different streams. Matching
intervals on this control establish neither identical draws nor agreement
for other inputs. Two more Node runs add false positives and remove the
last observation. The first must fail the pass mark and the second must
withhold the verdict.

The [materials generator](../../conformance/programs/e2-materials/main.accord)
reads the frozen allocation and checks its balance. Both runtimes rebuild
the cards and packets in memory and compare them with the checked-in bytes.
The inventory includes the two programs and their CSV, JSON and random
number packages, including each package manifest. The protocol README
retains its historical commands. See the [current commands](../../AGENTS.md#checks).

Both programs trust the runtime for file reads and output. Materials
also trusts file writes, temporary directories, process execution, UTF-8
encoding and SHA-256. The receipts list [assumptions for each operation](../receipt-json.md#trusted-operations-and-axioms).
The generator checks the compiler's own output, so a shared compiler error
can affect both sides of that comparison. The frozen files and historical
scoring control provide independent observations. Passing the application
checks does not establish a complete contract for every helper.

## Usability and later targets

Replaying the 29 earlier parser rejections from the
[spelling experiment](probes/2026-12-03-two-spellings/README.md) at this
revision left 21 rejections. Fifteen diagnostics named a fix. All six
remaining cases put `decide` inside braces and received “expected a name.”
Compare a targeted message with the current one on unseen tasks and count
successful repairs and new errors. These model responses cannot establish
human readability.

Use independent programs to challenge assumptions before widening scope.
CSV reader cases can expose parsing differences, and the existing
version comparator distinguishes precedence from structural equality.
A terminating request handler could test service boundaries separately
from a long-running scheduler. Keep concurrency, networking and tooling
decisions tied to their own targets.
