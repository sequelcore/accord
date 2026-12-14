# Generic map lookup: one proof for every key and value type, 2026-12-14

**Status:** exploratory evidence for stage 13.2c (#142). Nothing here is
Accord syntax or compiler output for generics, which Accord doesn't have yet.

## Questions

1. Can a lookup over `Map<K, V>` be proved once for every key type with an
   order and every value type, on the map axioms Accord emits today?
2. Which conditions let such a proof carry over to a concrete `K` and `V`?
3. Where the solvers can't refute a wrong generic function, do concrete
   stand-in types give a counterexample?

## Setup

- Solvers: Z3 5.4.1 and cvc5 1.4.2 from `scripts/install-solvers.sh`, with
  Accord's flags and limits (Z3 `-t:30000 rlimit=15000000`, cvc5 `--mbqi
  --tlimit-per=30000 --rlimit-per=1000000`).
- [`smt.py`](smt.py) writes the SMT queries. Maps use the axioms of
  `crates/accord/src/obligation/keyed.rs` (`operations`, `same`), unchanged
  from `bdae54c` to `576aee5`. `K` is an uninterpreted sort whose `K.<` has
  three axioms: irreflexive, transitive and total, with SMT `=` as its
  equivalence. `V` is an uninterpreted sort. `find` reads the map only when
  the key is present and returns a `Maybe<V>` datatype.
- [`witness/gen.py`](witness/gen.py) writes the same lookup and four faulty
  variants as Accord programs, [`witness/programs/`](witness/programs), for
  five concrete pairs, checked with `accord check` at `576aee5`.

To rerun:

```sh
py -3 -I smt.py out
py -3 -I ../../probes/collection-equality/run.py out "$ACCORD_Z3" "$ACCORD_CVC5"
py -3 -I witness/gen.py witness/programs
accord check witness/programs/i64_bool.accord
```

Each query's file name ends in its expected answer: `unsat` means proved,
`sat` means a counterexample. Every answer is in
[`smt-results.tsv`](smt-results.tsv).

## Results: generic proofs

| Claim | Queries | Z3 | cvc5 |
| --- | --- | --- | --- |
| The axioms together are satisfiable; a planted contradiction is caught | g00, g01 | sat, unsat | sat, unsat |
| `find` gives the value of a present key and `None` for a missing one | g02–g04 | proved | proved |
| Present key; present key holding the absent-key payload; missing key; empty map | c01–c04 | proved | proved |
| Equal maps give equal lookups, also with a map as the value | g05, c05 | proved | proved |
| On the inner map, `=` and content equality coincide, both ways | t01, t02 | proved | proved |
| `"\u{e9}"` and `"e\u{301}"` are different keys | c07 | proved | proved |
| A missing-key branch that returns a value; a caller assuming presence | c11, c12 | counterexample | counterexample |
| A read of the first key instead of the given one | c10 | unknown | unknown |
| With a fallback, getting the fallback back doesn't mean the key was missing | f02 | unknown | unknown |
| A two-key map's first key | o02 | unknown | proved |
| The built-in order of `Bool` and integers is a strict total order | l_bool, l_int | proved | proved |
| The same for `Text`, a record and an enum | l_text, l_record, l_enum | proved | unknown for transitivity and totality |
| A non-strict order; a record order that ignores a field | l_fault_* | caught | caught |
| `Map<i64, i64>`: zero stored at a key looks missing (fallback design) | k02c | unknown | unknown |
| `Map<i64, i64>`: first key / wrong first key | k_o02, k_o03 | proved / unknown | unknown / unknown |

Each generic proof took about 0.1 s.

## Results: concrete stand-in types

At `576aee5`, for each of `i64`/`Bool`, `i64`/`i64`, `Bool`/`Bool`,
`Text`/`i64` and `u8`/`u8`:

| Function | Outcome |
| --- | --- |
| `find` | both clauses proved |
| `wrong_key_read` | refuted, e.g. `m = insert(insert(Map.empty, 0, false), 1, true), k = 1` |
| `wrong_missing_branch` | refuted, e.g. `m = Map.empty, k = 0` |
| `find_or` | refuted, e.g. `m = insert(Map.empty, 0, false), k = 0, fallback = false` |
| `caller_assumes_present` | refuted, `m = Map.empty` |

Before #195, `wrong_key_read` was undecided for every pair: each sample map
held one value at all of its keys, so reading the wrong key gave an equal
value.

## Findings

1. **One proof covers every `K` and `V`.** The lookup contract is proved on
   the current map axioms by both solvers, and the order axioms don't stop
   that. The lookup itself needs no order axiom; order matters only to
   `keys`.
2. **Carrying a proof over to a concrete type takes two conditions.** The
   key type's built-in order must be a strict total order with SMT `=` as
   its equivalence. The value type's `==` must coincide with SMT `=`; for
   maps and sets, the second `same` axiom gives that (t01, t02). Z3 proves
   the order laws for every built-in kind of key; cvc5 doesn't for texts,
   records and enums. These laws follow from how the order is built, so
   they can be proved once in the compiler's tests rather than per program.
3. **Abstract types give no counterexamples; concrete stand-ins do.**
   Refuting a wrong lookup needs a map model, and the solvers return unknown
   for generic and concrete maps alike. Abstract `K` and `V` have no values
   to try. A stand-in pair with at least two keys and two values refuted
   every planted fault. A failed search must stay undecided, never proved.
4. **The fallback design loses presence.** A caller can't tell a missing key
   from a present key holding the fallback. With concrete types the small
   inputs show it (`find_or`); returning `Maybe<V>` keeps the distinction.
5. **Claims about key order were fragile before generics.** For the first
   key of a two-key map, the solvers swap roles between the generic and the
   concrete encoding (o02, k_o02).

## Limits

- One machine, one run per query, Windows. Timings are indicative only.
- The generic encoding is hand-written to mirror `keyed.rs`; no compiler
  emits it yet. `Maybe<V>` is a plain datatype here, not a language
  decision.
- Two of the twelve planned controls aren't solver cases: mixing integer
  widths and using a runtime handle as a key are type-checker refusals. The
  conformance cases refuse list, map and set keys; none covers a
  runtime-handle key yet.
