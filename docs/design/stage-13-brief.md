# Stage 13: what the E2 tooling needs, and the decisions it forces

Design brief for the maintainers, feeding stage 13's decisions as
[stage 12's brief](stage-12-brief.md) fed stage 12's. Nothing here is decided.
Research cutoff: 2026-12-03. Accord baseline: `8c61b0b`.

Quotes are from sources opened and read. A claim marked `UNVERIFIED` was seen
only in a summary of a page, not in its text.

## The target, read in full

The [roadmap](../../ROADMAP.md) sets stage 13's target: Accord's own E2
tooling, [`materials.py`](e2-human-review/materials.py) (290 lines) and
[`score.py`](e2-human-review/score.py) (184 lines), rewritten in Accord, with
their self-tests and CI's check passing. CI runs them as:

```sh
python3 docs/design/e2-human-review/score.py --self-test
python3 docs/design/e2-human-review/materials.py target/debug/accord
```

The second regenerates 36 cards, two readability packets, `allocation.csv` and
`material-hashes.json`, and fails if any differs from the committed file by a
byte. So the rewrite must write the same bytes.

What each script uses, by what Accord would need:

| Need | `materials.py` | `score.py` | Accord today |
| --- | --- | --- | --- |
| Maps and sets | `dict`, `set`, `sorted(set(...))` | `dict`, `set`, `collections.defaultdict`, `Counter` | `List` only |
| Generic types | Every collection holds records of the script's own | the same | `List<T>` is built in; no user type takes a type parameter |
| Records read from JSON | `answer-key.json`, `accord check --json` (receipt 14), walked by JSON pointer | observations JSON | none |
| JSON written | `json.dumps(..., indent=2, sort_keys=True)` | `json.dumps(..., indent=2, allow_nan=False)` | none |
| CSV | `csv.DictWriter`, `DictReader` | `csv.DictReader` | none |
| Fractional numbers | none | rates, ratios, `math.isfinite`, percentiles of a bootstrap | `i32`, `i64`, `u8` |
| Seeded randomness | `random.Random(4607).shuffle` | `random.Random(4607).choice`, 10,000 repetitions | none |
| SHA-256 | each artifact's digest | none | none |
| Regular expressions | 6 calls: `findall`, `search` twice, `split` with a lookahead, `match`, `escape`; multiline mode | none | none |
| Running a program | `accord check`, with a 120 s timeout, twice per input | none | none |
| Files | read, write, `mkdir`, `glob`, a temporary folder, relative paths | read | `open_file` reads; nothing writes |
| Functions as values | `key=lambda`, `sorted(..., key=...)` | `key=lambda`, comprehensions | none |
| Tests | `unittest`, 4 tests | `unittest`, 8 tests, discovered from files | `example`, proved obligations |
| Errors | `assert`, which `-O` would drop, so the script refuses `-O` | `ValueError` | variants and `match` |

Three of these are not just missing features:

- **The seeded shuffle can't be proved to end.** CPython's `shuffle` draws
  with `_randbelow`, which retries until a draw lands in range:
  `r = getrandbits(k)` then `while r >= n: r = getrandbits(k)`
  (`Lib/random.py`, CPython 3.11.9, lines 235–243). Accord proves every
  function ends by a measure; no measure bounds that loop. Writing the same
  `allocation.csv` also needs the Mersenne Twister, which shifts and
  exclusive-ors 32-bit words, and stage 12 left bitwise operations out until
  a target needs them ([brief, decision 4](stage-12-brief.md#decisions-for-the-maintainers)).
- **SHA-256 needs the same bitwise operations,** and `material-hashes.json`
  checks every file by it.
- **`score.py`'s numbers are binary floating point,** and its self-tests
  compare them for equality (`self.assertEqual(summary["true_per_minute"], 2)`),
  so they rely on the values Python's floats give.

## 1. Scope

| Option | What it takes | Risk |
| --- | --- | --- |
| A. Both scripts, same bytes out | Everything in the table, including bitwise operations, an unbounded loop or a trusted shuffle, floats or rationals, regular expressions, a process effect | The largest stage yet; several one-way choices at once |
| B. `score.py` first (13a), then `materials.py` (13b) | 13a: maps, sets, generics, fractional numbers, JSON in and out, CSV in. 13b adds files written, a process effect, SHA-256, regular expressions or their replacement | Two checkpoints; 13a's choices are tested by a real program before 13b's |
| C. Change the target to a smaller program | — | Leaves the roadmap's goal; stage 13's features would be chosen without the program that needs them |

**Recommendation: B.** `score.py` needs the features every later program
needs (collections, generics, numbers, structured input) and none of the
operating-system surface. `materials.py` then adds what touches the world.
The ambitious route is A: one target, one checkpoint, sooner. Its risk is
that bitwise operations, fractional numbers and calls outside Accord are
decided together, before any of them has run in a real program.

## 2. Collections and generic types

- Dafny: a type parameter `T(==)` "may only be replaced in non-ghost contexts
  with types that are known to support run-time equality comparisons", and
  "arrow types … are examples of types that are not equality supporting"
  ([reference, 5.3.1.1](https://dafny.org/latest/DafnyRef/DafnyRef)).
- Dafny's standard library has `Std.Collections`, `Std.JSON` ("JSON
  serialization and deserialization"), `Std.Strings`, `Std.FileIO` and
  `Std.Statistics`; no regular expressions, hashing or random numbers are
  listed ([README](https://github.com/dafny-lang/dafny/tree/master/Source/DafnyStandardLibraries)).
- Every Accord value already supports equality: there are no functions as
  values, and a list, record or variant compares by contents
  ([constraints, row 5](native-code-constraints.md)).

**Recommendation:**
- `Map<K, V>` and `Set<T>` built in, as `List<T>` is: immutable values, equal
  by contents, iterated in key order so output is deterministic (`sort_keys`
  needs that).
- Type parameters on records, enums and functions, with no constraint
  syntax: every Accord type has equality, and a total order is defined for
  every value type, so a generic sort needs no function argument.
- No functions as values in stage 13. Python's `key=lambda r: (r["reviewer"], r["task"])`
  becomes a record of the key's fields, sorted by that order. A function
  value would make equality partial, as it is in Dafny.

Evidence that would change it: a 13a function that can't be written without
passing a function.

## 3. Fractional numbers

| Option | Proofs | Same bytes as Python | Precedent |
| --- | --- | --- | --- |
| IEEE `f64` | Hard: Z3's floating-point theory, or opaque | Yes | Lean: "Lean exposes a logical model of `Float` that is used in proofs", but "Other operations … are represented as opaque functions"; "Do not use this model as the basis of a more extensive floating-point library" ([Lean reference](https://lean-lang.org/doc/reference/latest/Basic-Types/Floating-Point-Numbers/)) |
| Exact rationals | Linear arithmetic over reals; division by a variable is non-linear | Only where Python's float result is exact, and in printing | Dafny's `real`: "All produce real number values" ([reference, 2.6.3](https://dafny.org/latest/DafnyRef/DafnyRef)); `UNVERIFIED`: whether Dafny has a floating-point type |
| Integers, scaled | Same as today | Only if every output is rescaled | none |

`score.py`'s self-tests compare values Python computes exactly (`2`, `1`, a
count over a count), and its bootstrap interval picks values from a sorted
list, so rationals give the same answers there. Its JSON output prints floats
in Python's shortest round-trip form; a rational printer would need the same
digits, which only matters if a check compares that output (none does today).

**Recommendation:** exact rationals in 13a, with `f64` left for a target that
needs it. The irreversible part is the name and the meaning of `/` on them.

## 4. Imports between packages

Today every `.accord` file directly in a folder sees every other's
declarations, with no import syntax ([syntax](syntax.md)). Stage 13 adds a
standard library and a program that uses it.

- Silk: "Each Silk source file defines one module", and "imports create
  explicit names for declarations in other modules. Imports are compile-time
  only" (`reference/modules-names-and-visibility.md`, Silk `3b8ecb1`).
- Dafny exports a chosen subset: `export AB provides A, B` and `reveals`
  ([reference, 2.5](https://dafny.org/latest/DafnyRef/DafnyRef)); `UNVERIFIED`:
  the exact difference between `provides` and `reveals` (the sections were
  read only in summary).

**Recommendation:** a folder stays one package; `import name` brings another
package's `pub` declarations under its name (`json.parse`), compile-time
only; the standard library is Accord source shipped with Accord, checked like
any program. No export sets: a caller already sees only a callee's contract
([constraints, row 7](native-code-constraints.md)).

## 5. Calls to code outside Accord

Row 13 of the [native-code constraints](native-code-constraints.md) is
undecided: "how a function written in another language is declared and
called, and what its callers may assume". Stage 12 settled one case: each
runtime operation is declared with its types and effects and no `ensures`,
and the receipt lists it as trusted.

| Option | What callers assume | Precedent |
| --- | --- | --- |
| Runtime operations only (stage 12's rule) | Only the result's type | Accord stage 12 |
| A declared external function with `ensures` | Its `ensures`, unproved | Dafny: "any calls of a body-less function are treated as unverified assumptions by the caller" ([reference, 6.4.1](https://dafny.org/latest/DafnyRef/DafnyRef), quoted in [stage 12's brief](stage-12-brief.md#5-code-that-isnt-proved)) |
| Written in Accord | What is proved | — |

What the target would put outside Accord: running `accord check`, temporary
folders, listing a folder, writing a file (all operating-system surface), and
possibly SHA-256 and the shuffle.

**Recommendation:** keep stage 12's rule: operating-system operations are
runtime operations, trusted for their type only. Write JSON, CSV and number
formatting in Accord, where they can be proved. SHA-256 and the shuffle are
decision 6. No assumed `ensures` yet: the first one would make a receipt's
"verified" rest on text nobody proved.

## 6. Bitwise operations, the shuffle and SHA-256

| Option | Cost |
| --- | --- |
| A. Bitwise operations on `u32` and `u64`, and port SHA-256 and the Mersenne Twister | Bitvectors, or bit operations encoded on integers, which stage 12 avoided; and the shuffle's retry loop still has no measure |
| B. SHA-256 and the shuffle as runtime operations | Two more trusted components; the allocation's provenance is trusted, not proved |
| C. Keep `allocation.csv` as checked data | The rewrite reads it and proves its balance (each arm 30 people, 15 experienced, each task 5 times, one task from each domain); it no longer shows the file came from seed 4607 |

**Recommendation:** C for the allocation and B for SHA-256, in 13b. The
balance assertions are what the allocation must satisfy, and those are what
Accord can prove; the seed only records how it was drawn. A is the route that
keeps every byte derived in Accord, at the cost of bitwise operations and an
unprovable loop.

## 7. Regular expressions

The six uses parse Accord's own output and docs: table rows of
`docs/receipt.md` (`^\| (ACC\d{4}) \|`), a function body's start, and splitting
the checker's text at `function     `.

**Recommendation:** no regular expressions in stage 13. Each use becomes a
small text function with `starts_with`, `slice` and a scan, which Accord
proves today.

## 8. Effects

`materials.py` needs to write files, make folders, list a folder, make a
temporary folder and run a program with a timeout. The closed list is
`stdin`, `stdout`, `stderr`, `files`, `env`, `exit`.

**Recommendation:** `files` covers writing and listing too, and one new
effect, `process`, covers running a program. A timeout is the runtime's.

## 9. The executor

`score.py --self-test` runs its bootstrap with 100 repetitions over the 180
synthetic rows, three times; a real analysis runs 10,000. In stage 12, the
run tests, which put the wc port's 76 cases through both executors, took
about 4 minutes.

**Recommendation:** CI runs the rewrite as generated TypeScript, compared
with the interpreter on the self-tests' inputs; measure the interpreter on
13a's bootstrap before deciding whether it needs to be faster.

## Decisions for the maintainers

1. **Scope:** B, `score.py` as 13a, then `materials.py` as 13b. Consequence:
   two checkpoints; the ambitious route A decides everything at once.
2. **Collections and generics:** built-in `Map` and `Set`, type parameters
   without constraints, a total order on every value type, no functions as
   values. Consequence: sorting by a key means building a key record;
   function values later are an addition.
3. **Numbers:** exact rationals, `f64` later. Consequence: one-way once
   programs store them; some Python float results would print differently.
4. **Imports:** a folder is a package, `import name` reaches its `pub`
   declarations, the standard library is Accord source. Consequence: no
   export control beyond `pub`.
5. **Outside code:** stage 12's runtime rule, no assumed `ensures`.
   Consequence: callers of operating-system operations know only types.
6. **Allocation and hashes:** keep `allocation.csv` as checked data, SHA-256
   as a runtime operation. Consequence: the tool no longer proves the
   allocation came from seed 4607; no bitwise operations yet.
7. **Regular expressions:** none; text functions instead.
8. **Effects:** `files` grows, `process` is added.
9. **Executor:** generated TypeScript in CI, the interpreter as reference.

Next step before any code: a probe of the syntax for type parameters, imports
and maps with model readers, as stages 9, 11 and 12 did, once these are
decided.
