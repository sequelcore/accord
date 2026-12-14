# What survived one repair attempt?

On 13 December 2026, two models attempted three Spanish programming
tasks using Accord's public repository. All six first submissions were
rejected. After one round of compiler feedback, one submission reached
verification. Its six examples passed, yet the compiler could not prove
the guarantee the task asked for. In other repairs, examples disappeared
or started to require incorrect results.

This is an exploratory baseline for maintainers evaluating contracts,
diagnostics and documentation. There was one answer per task per model.
Model settings, retrieval and prior familiarity were uncontrolled. The
exports identify Qwen3.7-Plus and DeepSeek (version unknown). These
observations cannot rank models or establish what human readers prefer.

## Protocol

The [inventory](inventory.txt), [second-largest](second.txt) and
[collection](collection.txt) prompts matched across models after whitespace
normalization. Each model received its own first compiler diagnostic and
source with the [repair instruction](repair.txt) in the original conversation.
The template allowed three attempts. Only attempt one was collected.
No reference fix was supplied.

The earlier DeepSeek warm-up used “crea un programa en este lenguaje
https://github.com/sequelcore/accord”. Its maximum function closely follows
the [maximum example at the time of the trial](https://github.com/sequelcore/accord/blob/4b24517c529a40993b784e3b12104405888b64d9/docs/design/syntax.md#L56-L67).
The caller omitted the argument
of `List<Text>` and passed an integer to `write_stdout`. Changing the
parameter type and using `decimal(r)` produced the expected output in the
interpreter and generated TypeScript. The warm-up and those manual changes
are outside the six paired trials.

[Inputs](inputs/) preserve the final program blocks, including comments
and errors. The inventory examples submitted separately were joined to
the initial DeepSeek inventory. The comparison excludes optional drivers,
illustrative calls outside the library, preliminary drafts and manual fixes.
Line endings and trailing whitespace were normalized. Chat metadata and
private transcripts are excluded. Treat comments such as `// expect:` as
claims from the submission. The [receipts](receipts/) record compiler results.

## Findings at revision 4b24517

| Task | Model | First diagnostic | After one repair |
| --- | --- | --- | --- |
| Inventory | DeepSeek | Unexpected `&` | Unexpected semicolon. All 11 examples omitted. |
| Inventory | Qwen | Unexpected semicolon | Rejected `observer`. A single slot replaced the inventory. |
| Second largest | DeepSeek | Unexpected semicolon | Expected a name. Seven examples retained. |
| Second largest | Qwen | Expected an opening brace | Checked, incomplete. The recursive helper's contract was too weak. |
| Collections | DeepSeek | Unexpected `&` | Unsupported remainder operator. Ten specialized functions had comment-only bodies. |
| Collections | Qwen | Generic enum rejected | Generic function rejected. Examples accept duplicates and empty groups. |

Three checks separate compiler progress from task progress.

- **Inventory.** Register A, then B, update A and query B. A one-slot
  machine cannot preserve both. Nonnegative quantities alone do not show
  that unrelated entries survived. The repaired Qwen examples check
  arithmetic and signs outside the machine.
- **Second largest.** The [repaired function](inputs/qwen-second-repair.accord)
  specifies both absence and rank in one postcondition. Its helper states
  an index bound and a termination measure but promises no relation between
  its result and the input. The [receipt](receipts/qwen-second-repair.json)
  has 14 proved obligations and one `weak_callee`. The hypothetical helper
  result illustrates what the contract allows, not a failing execution.
  Five of six changes to `update_state` survived mutation checking, and
  one was equivalent. A surviving change warrants review.
- **Collections.** For input `[2, 1, 2]`, keeping first occurrences requires
  `[2, 1]`. Uniqueness and membership alone allow `[1, 2]`. The
  [Qwen repair](inputs/qwen-collection-repair.accord) explicitly labels
  unfinished operations and expects duplicate-preserving results and an
  empty grouping of nonempty input. These files were rejected before the
  examples ran. No verification bypass was demonstrated.

## Replay without contacting a model

Use a compiler built from [4b24517](https://github.com/sequelcore/accord/tree/4b24517c529a40993b784e3b12104405888b64d9)
with Z3 5.4.1 and cvc5 1.4.2. The archived checks ran on Windows with a
debug build and fresh evidence. From this directory, set `ACCORD` to the
absolute executable path. In a POSIX shell run:

```sh
work=$(mktemp -d)
for source in inputs/*.accord; do
  name=$(basename "$source")
  cp "$source" "$work/$name"
  "$ACCORD" check "$work/$name" --cross-check --json > "$work/${name%.accord}.json" || echo "Inspect $name"
done
```

Expect nonzero exits. Compare status, first diagnostic and line for the
12 rejections including the warm-up. For the one checked program compare
standing, obligation outcomes and examples. Paths were reduced to file names
in the archived receipts. Solver witnesses, cache reuse and paths may vary.

For a future repeat, freeze the original requirements and score four things
separately: acceptance, behavior on independent cases, proof scope, and
whether each repair preserved contracts and examples. Track unsupported
features separately from mistakes in supported syntax. Keep human edits
outside the model attempts.

## Decisions these cases inform

The 13.2 letters below identify research questions, without changing the
[stage target](../../../../ROADMAP.md#stage-13-work-sequence).

| Work | Question to test |
| --- | --- |
| 13.2a | Do unsupported comparisons and generated-code boundaries produce diagnostics? Use the separate compiler regressions for this. |
| 13.2b | Can membership require equality alone while maximum requires ordering? |
| 13.2c | Can a reader distinguish a missing type argument from an unsupported generic declaration? |
| 13.2d | Can a caller tell which helper guarantee is missing and which instantiations were proved? |
| 13.2e | Compare guarded lookup and generic optional results, including absent keys and present empty values. |
| 13.2f | Compare explicit projections and built-in constraints for identifier lookup. |
| 13.2g | Replay accepted cases across supported backends and record unsupported paths. |
| 13.4 and 13.6 | Test projection functions and collection operations against first-occurrence order and group membership. |
| Review and stage 15 | Investigate [lost guarantees](https://github.com/sequelcore/accord/issues/183) and [finding supported syntax](https://github.com/sequelcore/accord/issues/184). |
