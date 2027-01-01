# Comparing contracts: `accord diff`

**Status:** version 3, unstable until Accord's first release, like
[the receipt](receipt-json.md).

```sh
accord diff <old> <new> [--json]
git show main:rule.accord | accord diff - rule.accord
```

`accord diff` compares two programs for promises the new revision no
longer makes. Give a file or a folder on either side. Pass the folder
when a rule uses a type declared in a sibling file. It must contain at
least one `.accord` file directly. If the files are under `src`, pass
`src`. A file stands alone, as does standard input (`-`), which can
supply one side.

Accord loads imported packages with the program. The bundled standard
library is available to both revisions, so dropping `import std` doesn't
count as removing its functions.

`diff` checks names and types before comparing declarations. Use
`accord check` separately to verify the implementation and run examples.

## Weaker and stronger

Let R be a function's `requires` and E its `ensures`. To preserve those
promises, the new contract must accept every input the old one did
(`R_old ⇒ R_new`). On those inputs it must guarantee everything the old
one did (`R_old ∧ E_new ⇒ E_old`). The solvers check both directions.
Both must agree, and the interpreter replays each counterexample.

The new function must also keep every previously closed input closed.
An admitted input is open if any `open when` condition holds. Widening
that freedom is a loosening even when the `ensures` stay the same. The
solvers compare the closed inputs in both directions and report an input
that became open. An unreachable `open when` adds no freedom.

Effects are permissions. Adding `files_write` or `process` weakens a
signature, even if the body never uses the permission. Removing a
permission strengthens it. Order doesn't matter. This check includes
`runtime fn` declarations. An added permission still counts as a loss
when a changed signature or an unproved spec blocks the logical comparison.

| Change | Meaning |
| --- | --- |
| `equivalent` | The same contract, in meaning, however it is written |
| `stronger` | It accepts more inputs or promises more, and nothing less |
| `weaker` | It accepts fewer inputs or promises less, with what it newly allows |
| `incomparable` | Each is stronger somewhere; reported with where the new one loosened |
| `undecided` | A proof or structural comparison couldn't settle it, with the reason |
| `added` | Only in the new revision |
| `removed` | Only in the old revision: its guarantees are gone |
| `renamed` | The same definition under a new name |
| `signature_changed` | Its parameter or result types, [outside names](#names-outside-accord) or runtime status changed, or it lost `pub` |
| `no_contract` | Neither revision has `requires`, `ensures` or `open when`, and no signature or table change was flagged |

A function's change reports one loosening when several apply. It can
show a rejected input, a newly allowed result for an input, a newly
open input or added effects. Functions match by name across the program.
Parameters match by position, so renaming one changes nothing. A known
loss is `weaker` even if the reverse comparison is undecided. Only a
loss in each direction establishes `incomparable`.

If either revision has a `decide` table without an `ensures`, `diff`
also compares the checked rows in order and the definitions they use.
Changing a guard, result, dependency or the form of the body can yield
`undecided` even when both versions compute the same result. This is a
structural check. A weakening found in the clauses takes precedence.
For ordinary bodies and tables with postconditions in both revisions,
`diff` compares the contracts.

To recognize a rename, `diff` requires the same
[definition hash](receipt-json.md#definition-identity). Changing an unused
`let` initializer or the value tested by a `match` while renaming a
function produces `removed` and `added`, even if the result stays the same.
Renaming a function while making it private also counts as a removal
and an addition.

## Capabilities and bindings

A capability in a function's effect list and a provider's `needs` are
permissions. Adding one weakens the signature. Changing one permission
to another loses a guarantee in both directions.

`diff` compares the provider and initial state chosen for each capability
in a bundle or an entry point. It compares resolved choices, so writing
the same bindings in another order changes nothing. A different choice,
a change to the capability or state type of a provider, or loss of `pub`
is `undecided`. Removing a capability, provider or bundle loses a
declaration. Adding or removing an entry point's binding is `undecided`.
Adding, renaming or strengthening an operation on a public capability
is also `undecided` because other packages may implement it.
As with other functions, matching operation contracts do not establish
that two implementations behave identically.

## Machines, examples and intent

Machines match by name. Removing a machine, an init, an event or an
observer loses a declaration. A new machine is reported as `added`.
For a machine present in both programs, `diff` compares the following
parts structurally.

- Invariants and helper invariants match by checked expression and role.
  Order and labels don't matter. Adding only claims strengthens the
  specification. Removing claims weakens it. Replacing a claim with a
  different one is `undecided`.
- A change to visibility, state fields, initial states, event guards,
  transitions or observers is `undecided`, as is adding a member.
  The report identifies the affected parts. A removal takes precedence
  over an unresolved edit. An unchanged machine means its declarations
  match. This comparison does not prove reachability or induction.

Function examples and machine runs match by target, checked arguments or
steps, resolved providers, initial states and expected result or final
condition. Examples follow recognized function and private provider
renames. Steps keep their init or event name. Arguments, variants
and record fields match by position, as they do in contracts. Reordering
variants can therefore change an example even when its text stays the same.
Declaration order and formatting don't matter. Each copy counts. Editing
an example removes the old one and adds the new one. A removal makes the
verdict `weakened` even if the function's contract is equivalent.

An `intent changed` notice shows the previous and new prose on a matched
function, machine or member. Intent is unchecked. The notice alone
doesn't change the exit code.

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
nothing here. A `pub` type that no function takes or gives falls outside
this signature check.

## Spec functions

Each contract uses its own revision's spec definitions, including calls
through other spec functions. If either revision cannot establish that a
needed definition is defined for every input, the logical comparison of
that contract is `undecided`. An added effect takes precedence.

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
code. An empty caller list says nothing about callers outside the
compared programs.

## Exit code

| Code | Meaning |
| --- | --- |
| 0 | No weakening or unresolved comparison. New functions, machines and examples and intent edits alone pass |
| 1 | A weakening, incomparable contract or removal, even if another comparison is undecided |
| 2 | A usage error, such as giving `-` on both sides |
| 3 | No known weakening, but at least one comparison was undecided or a signature couldn't be compared |
| 4 | A program couldn't be loaded or checked, or the solvers couldn't be found |

## JSON, version 3

```json
{
  "comparison": 3,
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
  ],
  "machines": [],
  "bindings": [],
  "examples": [],
  "intents": []
}
```

`verdict` is `kept`, `weakened` or `undecided`. Each entry in `functions`
or `machines` has `name` and `change`. Entries follow the new program's
order, then removals in the old program's order. An `undecided` entry has
`reason`. A `renamed` function has `was`, the old name.

A `weaker` or `incomparable` entry has a `loosening` object with one key.

| Key | Value |
| --- | --- |
| `rejects` | Inputs the new function rejects |
| `allows` | An object with `inputs` and `result` |
| `opens` | Inputs the new function leaves open |
| `effects` | An array of added permission names |
| `removed` | An array of removed machine members or invariant texts |

`bindings` lists changed declarations by `kind` (`capability`, `provider`,
`bundle` or `bind`), `name` and `change`. A `bind` names its entry point.
An `undecided` entry includes a `reason`. New or removed declarations
are `added` or `removed`. Unchanged declarations are omitted.

`examples` lists additions and removals, each with the target `name`,
`change` and declaration `text`. `intents` lists each edited definition's
`name`, `old` and `new`. Missing prose is `null`. Member names include the
machine name, as in `Counter.press`.

An edited spec function has `spec_body_changed: true` and
`contract_callers`, an array of names. Look up each name in `functions`
by `name` or, for an old name, `was` to read its `change` and any witness.
Both fields are absent for an unchanged body.
