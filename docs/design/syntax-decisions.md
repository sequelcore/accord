# Syntax decisions

For the rules the compiler supports today, see the [syntax reference](../syntax.md).

Accepted on 2026-11-07:

1. **Specifications use `implies` and no equivalence operator.** An
   equivalence is written as two `implies`, or as a decision table. Every
   model in the probe found `<==>` the hardest symbol, and equivalences are
   what decision tables replace.
2. **Labels are required at call sites when a function has more than one
   parameter**, so `proof_outcome(false, true, true, true, 0, 3)` can't be
   written.
3. **`intent` is a clause inside the function**, so it can't drift away from
   the function it describes.
4. **`result` is a fixed name** for the value a function returns. Every model
   in both probes understood it.
5. **Variants are bare where the type is known.** Version 2 of the
   [comprehension check](comprehension-check/v2/README.md) compared bare,
   always-qualified and leading-dot variants; all three passed and read
   equally well, including two enums that share a variant name. The bare form
   is the shortest, and decision tables read most like their rule.

Accepted on 2026-11-08 ([#27](https://github.com/sequelcore/accord/issues/27)):

6. **A permitted freedom is the clause `open when condition`**, after
   `ensures`, so it sits beside the contract it relaxes and can't drift from
   it, for the same reason `intent` is a clause. An open case it doesn't cover makes the function
   incomplete, not failed: whether a freedom is intended is a person's
   decision.

Accepted on 2026-11-12 ([#82](https://github.com/sequelcore/accord/issues/82)):

7. **An event states its next state as `next { field: value }`**, and every
   expression in it reads the state before the event. In a
   [probe](probes/2026-11-12-machine-updates/README.md), every reader read
   that form so, while seven readers of eight read `field = value`, one
   update per line, as updating in order, and one read `field' = value` so.
   A program that reads a field after setting it means, in `next { … }`,
   what its readers expect. `helper invariant` keeps what supports a proof
   apart from what the machine claims, and every reader told the two apart.

Accepted on 2026-11-13 ([#83](https://github.com/sequelcore/accord/issues/83)),
for stage 11, and implemented. In a
[probe](probes/2026-11-13-structured-data/README.md), twelve readers read three
spellings of the SemVer comparator as Accord means them; an independent review
then found what the probe couldn't show, since its variants each had one field.

8. **A variant may carry fields,** declared `Numeric(digits: Text)` and built
   like a call, `Numeric(digits: "2")`, with decision 2's labels: optional for
   one field, required for more.
9. **`match` has the rows of `decide`:** `| Pattern => expr`. A pattern names
   the variant and binds its fields by position when it has one field,
   `| Numeric(d) => …`, and by label when it has more,
   `| Range(lo: a, hi: b) => …`, so fields can't be swapped by order. `_`
   binds nothing. A `match` must cover every variant, with no catch-all and
   no repeated variant; a miss is a compile error that names the variant.
   A binding can't hide a name in scope, as a quantifier's can't.
10. **A record is declared `record Name { field: Type, … }` and built with
    braces,** `Version { major: 1, … }`, like `state` and `next`. A record
    value always names every field: no shorthand and no empty literal, so
    `Name {` followed by `field:` is always a record and `if x == On { On }`
    stays a block. A record is an immutable value; `==` compares it, and a
    variant, field by field.
11. **`spec fn` declares a specification function:** callable only from
    `requires`, `ensures`, `decreases` and other spec functions, and absent
    from the generated TypeScript. Its integers are mathematical, as in
    `requires` and `ensures`, and it has no `requires`: its body must be
    defined for every input. Recursion in `fn` and `spec fn` needs
    `decreases`, a clause after `requires`.
12. **`length` and `<` on `Text` count and compare code points,** as the
    solvers do; the generated TypeScript uses its own helper, since
    JavaScript's `.length` and `<` use UTF-16 code units.

Accepted on 2026-11-29 ([#96](https://github.com/sequelcore/accord/issues/96)),
for stage 12, and implemented. In a
[probe](probes/2026-11-29-effects-and-input/README.md), twenty-one model
readers read three versions of a reduced `wc`. Every version was read as
Accord means it, apart from one question whose edit also created mutual
recursion; the rule written before the runs chose the effect list by one
reply on that question, and the maintainers applied it as written.

13. **A function's effects follow its result type,** `-> i32 / { stdin,
    stdout }`, from the closed list of the
    [native code constraints](native-code-constraints.md) (row 2). A
    function without a list is pure. A function may call only functions
    whose effects are within its own list, and an error names the effect
    that is missing. An event and an observer take no list.
14. **The runtime feeds input to a machine with `fold`:**
    `fold chunk in chunks from Counter.start(): take(chunk: chunk)` starts
    the machine with the `init`, applies the event once per chunk until the
    input ends, and gives `Ended(state)`, or `Interrupted(state, message)`
    with the state after the last chunk when a read fails. The repetition is
    the runtime's, not a loop in Accord, so it needs no `decreases`. When a
    chunk would break the event's `requires`, the check at the boundary
    fails with `RangeError`.
15. **`let name = value` binds a name in a block,** one per line before the
    block's last expression, which is its value. It is how an effectful body
    orders its calls. A name it binds can't hide a name in scope.

Accepted on 2026-11-30, for stage 12, after the
[research](text-escapes.md) it rests on:

16. **A text literal has escapes, and an unknown one is an error:** `\n`,
    `\t`, `\r`, `\"`, `\\` and `\u{…}`, the escape SMT-LIB's strings use.
    A control character or one that changes the direction text is shown
    in is written only as its escape.

Accepted on 2026-12-02, for stage 12, after a
[probe](probes/2026-12-02-effectful-traversal/README.md) in which
twenty-three model readers read three versions of a reduced `wc
--files0-from`. None misled; the rule written before the runs kept the
first by one reply, and the maintainers accepted it:

17. **`fold` also hands items to a function with effects:** `fold name in
    items from r = first: visited(r: r, name: name) until r.stopped` names
    the state `r`, starts it at `first`, and calls the step once per item as
    it arrives, giving the state the call returns to the next. `until`, which
    may be left out, is checked after each step, and a traversal it stops
    gives `Ended` with that state. The step's `requires` must hold of
    `first`, and its `ensures` must give it again; that is all a proof knows
    of the result. The repetition is the runtime's, as in decision 14.

Accepted on 2026-12-03, for stage 13
([#142](https://github.com/sequelcore/accord/issues/142)), after a
[probe](probes/2026-12-03-two-spellings/README.md) in which models wrote the
same tasks in Accord's spelling and in two others, and seven of the
programs rejected in Accord's spelling chained conditions as `else if`:

18. **Conditions chain as `else if`, and only so.** `else { if … }`, an
    `else` block that holds only an `if`, is an error that names
    `else if`, so a chain has one spelling. With no formatter, the parser
    keeps it.

Accepted on 2026-12-03, for stage 13
([#142](https://github.com/sequelcore/accord/issues/142)), after a
[probe](probes/2026-12-03-generics-imports-maps/README.md) in which eight
models read a reduced E2 scorer in three spellings. Every spelling was read
as meant, and the rule written before the runs kept the first. Maps and
sets are implemented, with the four statements below in the reference, and
so are packages, as decision 20 states them; type parameters are not yet:

19. **A package's declarations are reached as `package.name`,** the
    separator a field and a qualified variant already use. **A map or set
    gains an entry through `insert(map, key, value)` and
    `insert(set, value)`,** which give a new value and leave their argument
    unchanged. The proposed syntax for generic functions is
    `fn largest<T>(xs: List<T>) -> T`. The compiler does not yet accept it.
    The collection reference covers four points readers had to guess:
    - `keys` and iteration give entries in the built-in order, not the
      order they were inserted;
    - the built-in order, with an enum and a record as examples;
    - `insert` leaves its argument unchanged;
    - a lookup's key, like `requires`, is proved when the program is
      checked, not tested when it runs.

Proposed on 2026-12-04, for stage 13
([#142](https://github.com/sequelcore/accord/issues/142)), from how Silk
(`silk.toml`), Roc (a package header), Lean (Lake's `require`) and Gleam
(`gleam.toml`) find a package: each lists a dependency by name, with its
place relative to the package that lists it, and none finds one by where its
folder sits.

20. **A package's `accord.toml` names it and lists what it imports,** each
    `name = { path = "folder" }`, and a file reaches a listed package with
    `import name`. A dependency's name is reserved in its importer, so
    `review.name` is never a field of a value. Other sources, such as a Git
    revision, are additions to the listing; anything an `accord.toml` doesn't
    define is an error until then.

Proposed on 2026-12-17, for stage 13.4, from the
[composition measurement](measurements/2026-12-17-stage-13-4-composition/README.md),
which ports the E2 scorer's grouping three ways:

21. **A value is built from a list by a closed form, not by a closure:**
    `for x in list [where condition]: value`, `sum x in list: value`,
    `group x in list by key` and `sort x in list by key`. Each binds one
    name, as a quantifier does, and its condition and value are pure, so
    nothing captured escapes and no handle can be opened inside. `group`
    keeps the order of the elements under each key and `sort` is stable,
    both by the built-in order. The words stay names wherever they aren't
    followed by a name and `in`. A form can't nest in another or appear in a
    specification until the measurement shows the proofs hold up there.
