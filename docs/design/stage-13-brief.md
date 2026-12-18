# Stage 13: what the E2 tooling needs, and the decisions it forces

Design brief for the maintainers, feeding stage 13's decisions as
[stage 12's brief](stage-12-brief.md) fed stage 12's. Nothing here is decided.
Research cutoff: 2026-12-03. Accord baseline: `8c61b0b`.

Quotes are from sources opened and read. A claim marked `UNVERIFIED` was seen
only in a summary of a page, not in its text.

Sections 2 to 5 hold the one-way decisions. For them, the reference
languages' sources were read at these commits: Dafny `cc23365`, Lean 4
`3158840`, Verus `b067ab7`, Flix `ac41dd4`, Gleam's standard library
`1767fcf` and Roc `4962c6b`. Issue trackers, forums and papers from 2025–2026
were also read. Several models searched for leads, among them one with
access to posts on X and one reading Chinese-language sources. Every lead
cited here was re-read at its source; leads that couldn't be were dropped,
and agreement between the models counts for nothing.

## The target, read in full

The [roadmap](../../ROADMAP.md) sets stage 13's target: Accord's own E2
tooling, `materials.py` (290 lines) and `score.py` (184 lines), rewritten
in Accord, with their self-tests and CI's check passing. Before the
[Accord check](../../scripts/check-e2.mjs), CI ran these commands:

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
- Flix's immutable `Map` needs an order on its keys: `pub trait Order[a] with Eq[a]`,
  "Trait for types that have a total order", and `Map`'s instances require
  `Order[k]` (`main/src/library/Order.flix`, `Map.flix`).
- Gleam sorts by passing a function, `pub fn sort(list: List(a), by compare: fn(a, a) -> Order)`,
  and its dictionaries have no order: "Dicts are not ordered in any way"
  (standard library `src/gleam/list.gleam` line 1137, `src/gleam/dict.gleam`
  line 10). Accord has no function values, so a built-in order is how it
  sorts at all.
- Roc chose insertion order for `Dict`, and Richard Feldman named the cost
  (Roc Zulip, 2023-05-24): "`toList a == toList b` might be false when `a == b`"
  ([thread](https://roc-lang.github.io/zulip-export/stream/231634-beginners/topic/Dict.20insertion.20order.html)).
  Iterating in key order with equality by contents avoids that.
- Floating-point numbers break "every type has equality". Roc's compiler says:
  "Roc's floating-point numbers cannot be compared for total equality - in
  Roc, `NaN` is never comparable to `NaN`. If a type doesn't support total
  equality, it cannot support the Eq ability!" (quoted on Roc's Zulip,
  2025-04-22, [thread](https://roc-lang.github.io/zulip-export/stream/231634-beginners/topic/Eq.20ability.20for.20Dict.html)).
  Lean's `Float` has the same split: `nan == nan` is false, but `nan = nan`
  holds in its logic (`src/Init/Data/Float/Float.lean`).
- Built-in collections are trusted, and verifiers have broken there. Dafny
  #6578 (open, 2026-10-26): `set m: map<bool, int> | true in m` "is infinite,
  but Dafny accepts it as a `set`, and then `|S|` lets you prove `false`"
  ([issue](https://github.com/dafny-lang/dafny/issues/6578)).
- Gleam's lack of type classes has a known cost: users write each record's
  JSON encoder by hand (Hacker News, early 2026, `UNVERIFIED`:
  [thread](https://news.ycombinator.com/item?id=46613427) read in excerpt).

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
- `Map` and `Set` are values built from finitely many insertions; no
  comprehension over a type's values, which is the shape behind Dafny #6578.
- One definition of equality and order for each type, used by the checker's
  encoding, the interpreter and the generated TypeScript, and tested across
  the two executors.
- The order is part of the language reference: an enum orders by the order
  its variants are declared in, and a record by its fields in declaration
  order. Reordering either changes map iteration and output, so for a `pub`
  type it is a breaking change. A built-in total order is still a choice
  someone can mistake for meaning; a record of the fields that matter, in the
  order that matters, is how a program says which order it means.

The alternative most reviewers proposed is an explicit constraint, as Idris 2
and Flix have: `Ord a` on the functions that sort or key a map, with derived
instances. It costs constraint syntax and instance resolution, and Vero
reports agents writing hollow Lean instances such as
`instance : LE Float := fun _ _ => True` to pass proofs (`UNVERIFIED`, read
in excerpt, [paper](https://arxiv.org/html/2608.13522)). A built-in order
has no instance to forge. Adding a constraint later is an addition; removing
a universal order later is not, so this is the one-way part of decision 2.

Evidence that would change it:
- a 13a function that can't be written without passing a function;
- a 13a need for `Map` or `Set` that their built-in encoding can't prove,
  which would argue for writing them in Accord over sorted lists instead;
- adding `f64`, which can't join the total order without choosing a meaning
  for `NaN` (section 3).

## 3. Fractional numbers

| Option | Proofs | Same bytes as Python | Precedent |
| --- | --- | --- | --- |
| IEEE `f64` | Hard: Z3's floating-point theory, or opaque | Yes | Lean: "Lean exposes a logical model of `Float` that is used in proofs", but "Other operations … are represented as opaque functions"; "Do not use this model as the basis of a more extensive floating-point library" ([Lean reference](https://lean-lang.org/doc/reference/latest/Basic-Types/Floating-Point-Numbers/)) |
| Exact rationals | Linear arithmetic over reals; division by a variable is non-linear | Only where Python's float result is exact, and in printing | Dafny's `real`: "All produce real number values" ([reference, 2.6.3](https://dafny.org/latest/DafnyRef/DafnyRef)) |
| Integers, scaled | Same as today | Only if every output is rescaled | none |

`score.py`'s self-tests compare values Python computes exactly (`2`, `1`, a
count over a count), and its bootstrap interval picks values from a sorted
list, so rationals give the same answers there. Its JSON output prints floats
in Python's shortest round-trip form; a rational printer would need the same
digits, which only matters if a check compares that output (none does today).

What verifiers that have floats report:

- Dafny added `fp64` on 2025-11-07 (commit `f8fb46a5`, PR #6323) and `fp32`
  a month later; its latest release, 4.11.0 (2025-08-25), has neither. Its
  reference (`docs/DafnyRef/Types.md`, 5.2.3.8) warns: "Converting a variable
  to fp32/fp64 (e.g., `var i := 42; i as fp64`) may cause verification
  timeouts due to Z3's difficulty combining quantifiers and floats." A rate in
  `score.py` is one count converted and divided by another, exactly that case.
- Dafny's float operators carry obligations: they "require that operands are
  not NaN", and compiled `==` also needs zeros of the same sign (5.2.3.4,
  5.2.3.5). Dafny #6605 (open, 2026-10-27) crashes the compiler on a
  verified `fp64` function that sums by recursion
  ([issue](https://github.com/dafny-lang/dafny/issues/6605)).
- Lean: "Some of the operations on `Float` are defined in terms of their
  `Float.Model` counterparts, while others are opaque to Lean's kernel"
  (`src/Init/Data/Float/Float.lean`). Verus lists floating point as
  "Partially supported" (guide, `features.md`).
- Rationals have a solver risk of their own: Z3 #8015 (2025-11-06) is an
  unsound non-linear lemma, about which one reporter wrote: "4.12.x falsely
  returns unsat ... cvc5 always returns sat"
  ([issue](https://github.com/Z3Prover/z3/issues/8015)). Z3 #8397 (closed,
  2026-01-27) is another, on a quantified real formula: "cvc5 ... unsat",
  "z3 ... sat" ([issue](https://github.com/Z3Prover/z3/issues/8397)). Accord
  already runs both solvers.
- Rationals can grow without bound, but not in `score.py`. `validate` caps a
  row at 480 seconds, an arm has 60 rows, and each bootstrap repetition
  computes its rates afresh and subtracts two of them; nothing accumulates
  across the 10,000 repetitions. A rate's denominator stays below 28,800
  times the scale of the seconds' decimals, and a difference's below its
  square. This is read from the code, not measured; 13a measures it.
- No study was found that compares how often models fail on real versus
  floating-point arithmetic. AlgoVeri (Zhao et al., 2026-02-10) is reported
  to credit Dafny's pass rates partly to unbounded integers; `UNVERIFIED`,
  the sentence was seen only in a summary
  ([paper](https://arxiv.org/html/2602.09464v1)).

**Recommendation:** exact rationals in 13a, with `f64` left for a target that
needs it. The irreversible part is the name and the meaning of `/` on them:
`/` carries a non-zero divisor obligation, as integer `/` does
([syntax](../syntax.md)), and a rational prints only through an explicit
rounding function, never by default. The ambitious route is `f64` now, which
would reproduce Python's bytes; it waits on Dafny's own experience, which is
months old and unreleased.

The strongest objection is that the target is a Python program whose numbers
are floats, so a rational port computes slightly different results. For
this target, that costs nothing checked: CI compares `materials.py`'s
outputs byte for byte, not `score.py`'s, and `score.py`'s self-tests compare
values that are exact in both. A port meant to match a float program's
output would need `f64`.

When `f64` comes, its order has a standard answer: Koka's `float64` order
"follows the `totalOrder` predicate as defined in IEEE 754-2008 exactly"
(`lib/std/num/float64.kk`, line 620), which places every `NaN` and both
zeros. Equality would then have to agree with that order, unlike IEEE `==`.

Evidence that would change it:
- 13a's bootstrap running too slowly on rationals whose denominators grow;
- an output of `score.py` that CI must match byte for byte and that a rounded
  rational can't reproduce;
- Dafny's `fp64` shipping in a release with conversions that verify.

## 4. Imports between packages

Today every `.accord` file directly in a folder sees every other's
declarations, with no import syntax ([syntax](../syntax.md)). Stage 13 adds a
standard library and a program that uses it.

- Silk: "Each Silk source file defines one module", and "imports create
  explicit names for declarations in other modules. Imports are compile-time
  only" (`reference/modules-names-and-visibility.md`, Silk `3b8ecb1`).
- Dafny exports a chosen subset. "When a name is exported as _provided_, then
  inside a module that has imported the name only the name is known, not the
  details of the name's declaration"; for a function, `provides` exports its
  signature and specification and `reveals` adds its body
  (`docs/DafnyRef/Modules.md`, 4.5.1).
- Lean's module system hides bodies by default: "Even public names usually
  place the bodies of definitions in the private scope", and "If a public
  definition is not exposed, then it cannot be unfolded"; `@[expose]` exposes
  one. Its reasons are build times and room to change an implementation
  ([reference](https://lean-lang.org/doc/reference/latest/Source-Files-and-Modules/)).
- Moving an existing Lean project onto it was "the rather painful experience
  of superimposing the new module system on an existing project": "~240
  declarations across 84 files" had to lose `private`, and doing so let
  Lean's builtin `Sub` shadow a user's `def Sub` (Kevin Sullivan, Lean Zulip,
  2026-02-14, [thread](https://leanprover-community.github.io/archive/stream/113489-new-members/topic/Imposing.20the.20Module.20System.20on.20an.20Existing.20Project.html)).
  Names qualified by their package, as `json.parse`, can't shadow that way.
- Trust attached to a name can leak across a name collision. In Verus #3212
  (2026-10-15, closed), a user crate named `alloc` received the standard
  library's assumed specifications, and a function "verifies `ensures r.0 == r.1`
  although the two calls return 0 and 1"
  ([issue](https://github.com/verus-lang/verus/issues/3212)).
- Vero (Ye et al., 2026-08-13), 43 multi-module Lean repositories, is
  reported to find that agents' difficulty comes from unfolding supplied
  definitions, not from crossing module boundaries; `UNVERIFIED`, the
  sentence was seen only in a summary ([paper](https://arxiv.org/html/2608.13522)).
  DafnyBench's programs all "fit in a single file", so it says nothing about
  modules ([paper](https://arxiv.org/html/2406.08467v1)).

- The three disagree on a spec function's body. Dafny exports it unless told
  otherwise: "If no export sets are declared, then the implicit export set is
  `export reveals *`" (`Modules.md`). Lean hides it unless told otherwise.
  Verus makes the writer choose: "All `pub` `spec` functions must be marked
  either `open` or `closed`; Verus will complain if the function lacks this
  annotation" (guide, `spec_functions.md`).
- Visible bodies cost proof time and stability. Dafny's guide measured one
  example at 83,911 resource units with two functions opaque and 87,755
  without, and adds: "For larger programs with larger functions, especially
  with deep function call stacks, the difference can become much larger"
  (`docs/VerificationOptimization/VerificationOptimization.md`, Dafny 4.0.0,
  Z3 4.12.1). Dafny #1382 (open since 2021) asks whether revealing a body
  inside one function should make it "transitively available to every
  caller", which "could lead to timeouts"
  ([issue](https://github.com/dafny-lang/dafny/issues/1382)).
- Hidden bodies have their own risk: Lean's module system publishes "an axiom
  stub" for an exported definition whose body stays private, and a stub that
  dropped a definition's `partial` marking was a soundness bug, fixed in Lean
  PR #14609 (2026-07-30, [PR](https://github.com/leanprover/lean4/pull/14609)).

Accord already makes Dafny's split by kind. A caller's proof knows a `fn`
only by its contract, and knows a `spec fn` by one unfolding of its body
([syntax, spec functions](../syntax.md#spec-functions)). So across a package
boundary, a `pub fn` is Dafny's `provides` and a `pub spec fn` is its
`reveals`, with no export sets.

Hiding a spec function's body, as Lean and Verus's `closed` do, works where
the language has lemmas to state facts about the hidden function. Accord has
none, so a hidden spec function would tell an importer only what Verus's
guide shows for its `closed` `min`: that `min(10, 20)` "equals itself". So
the body stays visible, and changing a `pub spec fn`'s body is a breaking
change for its importers. Adding a `closed` marker later is an addition.

This is the most contested point. Two of the reviewing models, in three
answers, recommended the opposite: bodies hidden by default and revealed on request, as in Lean,
Idris 2's `export` against `public export`, and Agda's `abstract`. They are
right that a visible body couples importers to it; the answer above rests on
Accord having no lemmas. A middle route is Verus's: every `pub spec fn` says
`open` or `closed`, so the choice is written where a reviewer sees it.

The standard library ships with Accord, so its version is Accord's; the
receipt should record that version, so a proof that unfolded a library body
names the body it unfolded.

**Recommendation:** a folder stays one package; `import name` brings another
package's `pub` declarations under its name (`json.parse`), compile-time
only; the standard library is Accord source shipped with Accord, checked like
any program. A `pub fn` exports its contract and a `pub spec fn` its body, as
within a package. The standard library is found by its place in Accord's
distribution, not by its name, so a user package with the same name gets
nothing of its standing.

Evidence that would change it: a 13a or 13b caller that needs to hide a
`spec fn`'s body from its importers (Lean's reason for `@[expose]`), a
standard-library change that breaks a caller's proof through an unfolded body,
or proofs slowing down as importers unfold more bodies.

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

What the reference verifiers do with assumed contracts:

- Dafny's `audit` command reports "Any declaration marked with the `{:extern}`
  attribute that has at least one `requires` or `ensures` clause. If code
  implemented externally, and called from Dafny, has an `ensures` clause,
  Dafny assumes that it satisfies that clause" (`docs/DafnyRef/UserGuide.md`,
  13.6.1.8, "_This command is under development._").
- Verus: "Since the `assume_specification` statement is unchecked, it can
  easily be used to subvert Verus's guarantees"; its `--no-cheating` flag
  "prohibits all such "cheating" by default and forces assumptions to be
  confined to explicitly trusted, auditable code" (guide,
  `reference-assume-specification.md`, `tcb.md`).
- Trusted for its type only is sound only if no type promises more than its
  values. Verus #3163 (2026-10-13, closed): a value returned by a foreign
  function "is taken to satisfy the type invariant of its type. A function
  with `ensures false` verifies that way, also under `--no-cheating`"
  ([issue](https://github.com/verus-lang/verus/issues/3163)). Dafny #6601
  (open, 2026-10-27): a bodyless function returning an empty subset type
  "proves `ensures false` through an unacknowledged axiom"
  ([issue](https://github.com/dafny-lang/dafny/issues/6601)). Accord has
  no subset types and no invariants on records or enums (a machine's
  invariants are about its own states, which no runtime operation returns),
  and it rejects an enum with no variants
  (`crates/accord/src/syntax/declarations.rs`). Its fixed-width
  integers and `Text` do promise a range and valid text, so a runtime
  operation's result must be checked against them where it enters.
- Models do write assumptions to pass a verifier. AlgoVeri, 2026-02-10:
  "Gemini-3 Flash shows a ≈15% drop from Compiler Verified to Compiler
  Verified and Semantic Filtered in Dafny"
  ([paper](https://arxiv.org/html/2602.09464v1)). Every LLM verification
  benchmark read (vericoding, AlgoVeri, AxDafny, Vero) filters out `assume`,
  axioms or `{:extern}` before counting a success; `UNVERIFIED` for AxDafny
  and Vero, read in excerpt.
- Dafny #463 (open since 2019-12-16) shows an external `Abs` declared with
  `ensures r >= 0` whose C# body returns `-42`: "statically-verified
  properties of a Dafny program are not guaranteed to be true when parts of
  that program are implemented externally"
  ([issue](https://github.com/dafny-lang/dafny/issues/463)). An assumed
  `ensures` is exactly what the recommendation forbids.
- "Type only" still trusts more than types. A runtime operation is trusted to
  return, so a proof that a function ends assumes every runtime operation it
  calls ends; and it is trusted to touch only its declared effect. The
  receipt should say both.

**Recommendation:** keep stage 12's rule: operating-system operations are
runtime operations, trusted for their type only. Write JSON, CSV and number
formatting in Accord, where they can be proved. SHA-256 and the shuffle are
decision 6. No assumed `ensures` yet: the first one would make a receipt's
"verified" rest on text nobody proved, and it is the construct models reach
for. Two rules make "type only" hold: every type has a value, and a runtime
operation's result is checked against its type's range where it enters.

The strongest argument against: with no assumed `ensures`, nothing can be
proved about what the operating system returned. The newest large projects
use assumed contracts openly. Microsoft Research's PDD Kit, which verifies
agent-written web apps in Verus, "wraps each trusted piece in a small
function with an assumed contract ..., asks the developer to accept each one
on its own, and writes a test for every assumed clause"; its login example
rests on six such pieces, and the authors add: "The guarantees are only as
strong as the six trusted pieces ... Tests support them, but nothing proves
them" (Lavaee and Philipose, 2026-11-05,
[post](https://www.microsoft.com/en-us/research/blog/formally-verifying-agent-written-full-stack-web-apps-with-pdd-kit/)).
Google DeepMind's AlphaProof Code proof of `libsignal` rests on "about 27,000
lines of trusted specifications and AArch64 semantics", and "some of the
environment assumptions are argued informally" (Chaudhuri et al., 2026-11-10,
[report](https://google-deepmind.github.io/code-verification/)).

Neither target in stage 13 needs a fact about an operating-system result, so
the rule stays for now. When a target does, PDD Kit is the template: an
assumed contract is a named construct, accepted by a person one at a time,
listed in the receipt as assumed, and paired with a test of each clause;
never an `ensures` an agent can add to a declaration.

Evidence that would change it: a 13b property that can't be stated without
a fact about a runtime operation's result.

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

**Decided for 13.5 (2026-12-17), in place of growing `files`:** `files`
splits into `files_read` (open, read, list, metadata) and `files_write`
(write, make folders and temporary folders, delete, for 13.8), with no alias
for the old name, so a function that only reads can't be given permission
to write. Failures stay ordinary variants handled with `match`, and a
runtime operation still has no contract. Receipt 18 lists each runtime
operation a definition reaches, with what each call is trusted for, and the
order laws only Z3 proves.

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
2. **Collections and generics:** built-in `Map` and `Set`, built only by
   insertion, type parameters without constraints, a total order on every
   value type, no functions as values. Consequence: sorting by a key means
   building a key record; function values later are an addition; `f64`, when
   it comes, needs a stated meaning for `NaN` before it can be a key.
3. **Numbers:** exact rationals, `f64` later; `/` needs a non-zero divisor and
   printing rounds explicitly. Consequence: one-way once programs store them;
   some Python float results would print differently.
4. **Imports:** a folder is a package, `import name` reaches its `pub`
   declarations, a `pub fn` exports its contract and a `pub spec fn` its
   body, the standard library is Accord source found by location, not name.
   Consequence: no export control beyond `pub`.
5. **Outside code:** stage 12's runtime rule, no assumed `ensures`; every
   type has a value and a runtime result is range-checked where it enters.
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
