# Comparing contracts: `accord diff`

**Status:** version 2, unstable until Accord's first release, like
[the receipt](receipt-json.md).

```sh
accord diff <old> <new> [--json]
git show main:rule.accord | accord diff - rule.accord
```

`accord diff` compares the contracts of two revisions of a file and says,
for each function, whether the new contract is weaker, stronger or the same.
It's for a reviewer, and for a check that an agent didn't make a failing
proof pass by loosening what was promised. Either file may be `-` for stdin;
not both.

## Weaker and stronger

A function's contract is its `requires` R and its `ensures` E. The new
contract is **at least as strong** as the old when it accepts every input the
old one did (`R_old ⇒ R_new`) and, on those inputs, promises everything the
old one did (`R_old ∧ E_new ⇒ E_old`). The solvers decide that and the
reverse, under the same rules as any obligation: both must agree, and every
counterexample is replayed by the interpreter.

| Change | Meaning |
| --- | --- |
| `equivalent` | The same contract, in meaning, however it is written |
| `stronger` | It accepts more inputs or promises more, and nothing less |
| `weaker` | It accepts fewer inputs or promises less, with what it newly allows |
| `incomparable` | Each is stronger somewhere; reported with where the new one loosened |
| `undecided` | The solvers didn't settle it, with the reason |
| `added` | Only in the new revision |
| `removed` | Only in the old revision: its guarantees are gone |
| `renamed` | The same definition under a new name |
| `signature_changed` | Its parameter or result types changed, or the [names their values have outside Accord](#names-outside-accord), so the contracts can't be compared |
| `no_contract` | Neither revision has a `requires` or an `ensures` |

A loosening is reported as the input the new contract no longer accepts, or
as an input and a result the new contract allows and the old one ruled out.
Functions are matched by name; parameters are compared by position, so
renaming one changes nothing.

`diff` compares two files, each on its own: a file that uses declarations
from its folder can't be compared yet. Only contracts and the names below
are compared: a decision table's behaviour is the body, and a change to it
changes the function's [identity](concepts.md), not its contract.

To recognize a rename, `diff` requires the same
[definition hash](receipt-json.md#definition-identity). Changing an unused
`let` initializer or the value tested by a `match` while renaming a
function produces `removed` and `added`, even if the result stays the same.

## Names outside Accord

A proof reads variants and fields by position, so two contracts can agree
while code outside Accord gets a different answer. Here each variant takes
the other's [value](types.md#records-enums-and-match):

```diff
-pub enum Verdict { Allow = "allow", Block = "block" }
+pub enum Verdict { Allow = "block", Block = "allow" }
```

A function that promises `result == Block` still does, but its
[TypeScript module](typescript.md#what-a-module-holds) now returns `"allow"`.
`diff` therefore compares the names of each `pub` type that a function's
parameters or result use, directly or inside another type: a variant's value,
written or by default, and the fields of a variant or a record. If one
changed, the function is `signature_changed`, unless its contract also got
weaker, which is reported instead. A function renamed at the same time is
`removed` and `added`, not `renamed`.

Renaming a type that isn't `pub`, a type itself or a parameter changes
nothing here. A `pub` type that no function in the file takes or gives isn't
compared.

## Spec functions

Each contract uses its own revision's spec definitions, including calls
through other spec functions. If either revision cannot establish that a
needed definition is defined for every input, the comparison of that
contract is `undecided`.

For [recursive rewrites](checking.md#what-accord-can-prove), `diff` pairs
functions by name, then by call order for unmatched names. If the
[induction argument](design/recursive-contract-diff.md) does not succeed,
`diff` compares the contracts with separate definitions. A helper can
have `signature_changed` while its caller is `equivalent`. Keeping the
original signature in a wrapper lets callers keep the same interface.

A `spec body changed` notice identifies edits to the body as written,
including equivalent rewrites. It lists local contracts that call the
definition in either revision and their comparison results. A caller may
also have changed independently. The notice alone does not change the exit
code. An empty caller list says nothing about importers in other files.

## Exit code

| Code | Meaning |
| --- | --- |
| 0 | No contract got weaker |
| 1 | A contract got weaker or incomparable, or a function was removed |
| 3 | Nothing was proved weaker, but something couldn't be compared |
| 2 | A usage error, such as both files given as `-`, or a folder given instead of a file |
| 4 | A file couldn't be read or was rejected (named with its line), or the solvers couldn't be found |

## JSON, version 2

```json
{
  "comparison": 2,
  "accord": "0.0.0",
  "old": "old.accord",
  "new": "new.accord",
  "verdict": "weakened",
  "functions": [
    {
      "name": "add",
      "change": "weaker",
      "loosening": {
        "allows": {
          "inputs": [{ "name": "x", "value": "1" }, { "name": "y", "value": "0" }],
          "result": "2"
        }
      }
    }
  ]
}
```

`verdict` is `kept`, `weakened` or `undecided`. A `weaker` or `incomparable`
function has `loosening`, with either `rejects` (an input array) or `allows`
(`inputs` and `result`); `undecided` has `reason`; `renamed` has `was`, the
old name. Object keys come in no fixed order; arrays keep source order.

An edited spec function has `spec_body_changed: true` and
`contract_callers`, an array of names. Look up each name in `functions`
by `name` or, for an old name, `was` to read its `change` and any witness.
Both fields are absent for an unchanged body.
