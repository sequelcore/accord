# Collection equality in verification (stage 13.2b)

The verifier compares maps and sets by their contents. This note explains
the model behind that rule, its soundness conditions and the controls
that try to break it. Executable semantics do not change.

## The problem

Accord 0471034 encodes each map or set type as an uninterpreted SMT sort
whose operations are axiomatized in
[`obligation/keyed.rs`](../../crates/accord/src/obligation/keyed.rs), and
encodes `==` as SMT `=`. The axioms describe `has`, `get` and `keys` of an
`insert`, but nothing says that two maps with the same contents are the
same value. Laws that are true when a program runs, such as
`insert(insert(m, 1, a), 2, b) == insert(insert(m, 2, b), 1, a)`, are
therefore never proved, not even that two empty maps are equal
([controls](probes/collection-equality/results.tsv): `now.order`,
`now.empty` unknown on both solvers). This is a missing axiom, not a
budget: the axioms have models in which those two terms differ.

## What the program means

The interpreter and [generated TypeScript](../typescript.md#maps-and-sets)
use the same canonical order. [Native code](../native.md#how-it-runs) keeps
a tree, whose shape depends on the insertions, and compares its entries in
that order.

- A map value is `Value::Map(Vec<(key, value)>)`, each key once, sorted by
  the built-in order; a set is `Value::Set(Vec<key>)` likewise
  ([`interpret/value.rs`](../../crates/accord/src/interpret/value.rs)).
- `==` on any value is the derived structural equality of `Value`. Because
  the vector is canonical, this is **content equality**: same keys, and the
  same value at each key, values compared by the same rule recursively.
- Canonical form is kept by `insert` (`value.rs`, `insert`), which finds the
  key's place by `order` and overwrites an existing key. The enumerator
  builds its maps with the same `insert`.
- `map[key]` on an absent key is an error in the interpreter and an
  `InBounds` obligation in proofs, so the payload at an absent key is never
  observable.

## The finite-map model

Let `K` be a key type and `V` a value type. The intended interpretation of
the sort `Map<K, V>` is the set of **finite partial functions** `K ⇀ V`,
with:

| Symbol | Interpretation |
|---|---|
| `empty` | the function with empty domain |
| `has(m, x)` | `x ∈ dom m` |
| `get(m, x)` | `m(x)` if `x ∈ dom m`, otherwise a fixed `d_V` |
| `insert(m, k, v)` | `m` with `k ↦ v` |
| `keys(m)` | `dom m` as a list, strictly increasing by `less` |
| `same(a, b)` | `dom a = dom b` and `a(x) ≈ b(x)` for every `x ∈ dom a` |

A set is the same with no payload. `≈` is `same` of `V` when `V` is itself a
map or set, and `=` otherwise. Types of the model:

- **Key domains.** Every integer width lowers to SMT `Int`, `Text` to
  `String`, records and enums to datatypes. The SMT universe holds more keys
  than the program can (for example `u8` keys above 255); that only makes
  the model larger. Range facts come from `fits` on parameters, not from the
  sort.
- **Ordering.** `keys` is well defined only if `less` on `K` is a strict
  total order whose equivalence is SMT `=` (`smt.rs`, `less`: `<` on
  integers, `str.<` on texts, rank then fields on enums, fields in order on
  records). Keys can hold no list, map or set: the checker refuses them
  (`conformance/cases/map-key-*.accord`, `set-key-*.accord`), so this holds
  for every key type Accord accepts today.
- **Absent payloads.** `d_V` is any fixed value of `V`: the inner empty map
  when `V` is a map or set, any value otherwise. Every sort is nonempty.
- **Size.** The model is unbounded. The bound of 4,294,967,295 keys is an
  assumption on parameters (`keyed.rs`, `fits`) and an obligation on each
  `insert`, never an axiom over the whole sort.
- **Nesting.** Inner sorts are declared before outer ones (`keyed.rs`,
  `collected`), so `≈` refers to a sort whose `same` is already defined.
  Equality is well founded because a map is never its own value.

## The rule

For each directly compared map or set sort, declare `same` and add two axioms, each with the
pattern `(same a b)`:

1. `same(a, b) ⇔ ∀x. has(a, x) = has(b, x) ∧ (has(a, x) ⇒ get(a, x) ≈ get(b, x))`
2. `same(a, b) ⇒ a = b`

and encode `a == b` on a map or set as `same(a, b)` and `a != b` as its
negation. The verifier follows map values recursively when they too are
maps or sets. It scans the whole program for comparisons. Contract
comparisons in `accord diff` include the clauses from both revisions.

## Why the rule is sound

A claim is proved when its negation is unsat together with the axioms. If a
program input broke the claim, the model above, with that input as the
parameters, would satisfy the axioms and the negation, which contradicts
unsat. It therefore suffices to show that the model satisfies the
collection axioms, assuming the rest of the encoding is sound.

- Each `keyed.rs` axiom holds in it (`get` after `insert` reads `v` at `k`
  and otherwise `get(m, x)`, which is `d_V` at absent keys on both sides;
  `has`, `keys`, length and sortedness are the definitions).
- Axiom 1 is the definition of `same`. Axiom 2 holds because two finite
  functions with equal domains and equal values at each key are the same
  function. Its converse, `a = b ⇒ same(a, b)`, also holds, so in every
  model of these two axioms `=` on the sort coincides with content equality.
  When a comparison only involves records or lists holding maps, the
  verifier can omit both axioms. The intended model still satisfies the
  weaker theory, but the solvers may lack enough facts to prove equality.
- [`model.py`](probes/collection-equality/model.py) checks each of these
  axioms by enumeration over the 27 maps with keys {0, 1, 2} and Boolean
  values: no failures. That is a sanity check of the argument, not a proof
  for infinite key types.
- The ledger key hashes the whole script, axioms included (`ledger.rs`).
  A changed script cannot reuse the old proof through that key.

## Preconditions

The argument above breaks if any of these stops holding. Each is a check for
every future collection operation and every encoding change.

1. **Absent payloads must be consistent for equal maps.** The `has` guard in
   axiom 1 is not enough on its own. A `remove` whose axiom keeps the old
   payload at the removed key, `get(remove(m, k), x) = get(m, x)`, makes the
   rule **inconsistent**: `remove(insert(empty, 1, true), 1)` and
   `remove(insert(empty, 1, false), 1)` both equal `empty` by axioms 1 and 2, yet
   read `true` and `false` at key 1. Both solvers derive `false` from it
   (`G.remove_junk.false`: unsat, unsat). With the payload left free at the
   removed key (`x ≠ k ⇒ …`), no solver found a contradiction and the
   model satisfies it. The same junk axiom is unsound even without this rule:
   under the 0471034 encoding cvc5 proves those two removals unequal
   (`now.remove_junk.unequal`), which is false when the program runs.
2. **`less` on every key type is a strict total order agreeing with `=`.** A
   new key type, or an order that ties distinct values, makes `keys`
   unsatisfiable for maps holding both values.
3. **No global bound on the sort.** A bound on every map conflicts with
   `insert` into a full map. Bounds stay on parameters and obligations.
4. **The interpreter's maps stay canonical.** Its `==` is content equality
   only while every `Value::Map` and `Value::Set` is sorted with each key
   once. `value::read` builds maps by appending entries in the order given;
   by reading the code, it is safe because it only reads what
   `Value::source` wrote, and a solver's value for a map sort does not parse. If maps are ever read from another
   source, that reader must canonicalize or reject.
5. **Payload equality is the program's equality.** `≈` must be the same
   relation the interpreter uses for `V`. Using `same` for nested maps and
   sets and `=` elsewhere satisfies this today.

## Replay and refutation

The rule changes what is proved, not how a refutation is found. A model for
a map sort is not readable, so a counterexample involving a map comes only
from the interpreter's enumeration of small inputs, as today. No planted
fault in these controls or the prototype runs was refuted by a solver: every
false claim was unknown on both, and the interpreter refuted the ones that
enumeration reaches. A wrong claim that needs a map larger than the
enumerator tries stays undecided, never proved.

## Controls

[`gen.py`](probes/collection-equality/gen.py) writes 42 queries over
`Map<i64, Bool>` and `Map<i64, Set<i64>>` with the axioms Accord 0471034
emits, under four rules: baseline `=` (`now`), guarded equality (`G`), payloads
compared at every key without the guard (`U`), and keys only (`K`, a planted
fault). [`run.py`](probes/collection-equality/run.py) runs them with
Accord's flags and budgets at the time of the probe: Z3 5.4.1 `-t:30000 rlimit=15000000`, cvc5 1.4.2
`--mbqi --tlimit-per=30000 --rlimit-per=1000000` (native Accord now pins cvc5 1.5.0), at most two solver
processes. Results are in
[`results.tsv`](probes/collection-equality/results.tsv). Z3 answer, then
cvc5:

| Claim | now | G | U | K |
|---|---|---|---|---|
| `order` (true) | unknown, unknown | **proved** | proved | proved |
| `empty`: two empty parameters are equal (true) | unknown, unknown | **proved** | unknown, unknown | proved |
| `value_witness`: same key, different value, equal (false) | unknown, unknown | unknown, unknown | unknown, unknown | **falsely proved** |
| `keys_only_witness`: equal keys imply equal (false) | unknown, unknown | unknown, unknown | unknown, unknown | **falsely proved** |
| `equal_then_unequal` (false) | unknown, unknown | unknown, unknown | unknown, unknown | unknown, unknown |
| `absent_payload`: two empty parameters read the same at an absent key | unknown, unknown | proved | unknown, unknown | proved |
| removals of key 1 unequal, free payload (false) | unknown, unknown | unknown, unknown | unknown, unknown | unknown, unknown |
| removals of key 1 unequal, junk payload (false) | unknown, **falsely proved** | unknown, unknown | **falsely proved**, unknown | unknown, unknown |
| axioms + removals, free payload, prove `false` | — | unknown, unknown | unknown, unknown | unknown, unknown |
| axioms + removals, junk payload, prove `false` | — | **unsat, unsat** | unsat, unknown | unsat, unknown |

Nested and record cases, rule G only:

| Claim | Result |
|---|---|
| `Map<i64, Set<i64>>`, inner sets built in either order (true) | proved, proved |
| the same with a different inner element (false) | unknown, unknown |
| record holding a map, built in either order (true) | unknown, unknown |
| record holding maps with different values (false) | unknown, unknown |

Readings:

- Guarded equality proves the direct equality laws the baseline cannot, and
  proves none of the false claims, including the keys-only and the
  matching-key, different-value witnesses.
- The keys-only fault is caught by those witnesses on both solvers, so they
  belong in the conformance cases as planted faults.
- `absent_payload` is proved under G because equal maps are one value. It
  states a fact about a payload no program can read, so it is harmless, but
  it shows that G fixes absent payloads to agree for equal maps. That is
  what makes precondition 1 necessary.
- The junk `remove` rows are the decisive control: a single axiom that
  preserves a deleted payload makes G inconsistent and the baseline
  unsound. Solver consistency checks catch this one only because the
  ground facts were supplied; they are not a substitute for checking
  precondition 1 by hand.
- Equality on records and lists that hold maps stays SMT `=`. It is sound
  but not proved within budget. Proving it needs structural equality for
  compound types, which is outside this change.

## Limits

- The controls are hand-written SMT, generated from the axioms in
  `keyed.rs`, not from the obligation generator. The prototype's emitted
  queries agree with them on the shared cases.
- The results record solver replies and elapsed time. They do not distinguish
  every reason for an unknown reply. Larger budgets were not tried.
- The soundness argument is by hand. `model.py` checks it on a finite
  universe only.
- The [cost study](measurements/2026-12-13-guarded-equality-cost/README.md)
  measures the prototype. A comparison adds quantifiers to
  other queries in the same program even when they do not use equality.
