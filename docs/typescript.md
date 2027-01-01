# TypeScript output

**Status: unstable until the first release.** `accord build <file or folder>
--out <folder>`, or with `--target typescript`, writes a checked program as
TypeScript modules that a project
imports with no dependency: what a program reads and writes goes through a
runtime written beside its modules.

## When it writes

`build` checks the whole program first, as `accord check` does. It writes only
when every obligation is proved and every `example` passes; otherwise it writes
nothing and exits 1 when something failed, or 3 when something wasn't proved.
An open case doesn't stop it: the module's header names each function with
one. A machine is written only when all its obligations are proved: one that is
`not_inductive` or undecided stops the build, like any other obligation.

| Code | Meaning |
| --- | --- |
| 0 | Every module written; each path is printed on stdout |
| 1 | An obligation refuted or an example failed; nothing written |
| 3 | An obligation neither proved nor refuted: undecided, unsupported, weak callee, not inductive or blocked; nothing written |
| 2 | Usage error |
| 4 | Source rejected, input or output unreadable, or solvers unavailable |

## What a module holds

Each Accord file becomes one module with the same base name: `gate.accord`
becomes `gate.ts`. Root files go directly into the output folder. Each
dependency, including a dependency of another package, gets a folder named
after its package. For example, the root's `gate.ts` and `geo/gate.ts` can
coexist. Import `geo.double` as `double` from the module that declares it.
It checks its arguments and `requires` like any other exported function.

Modules import record and enum types from the files that declare them with
`import type`. A qualified type such as `geo.Point` becomes `geo$Point`.
The modules use only TypeScript that type stripping erases, so
Node runs them directly.

| Accord | TypeScript |
| --- | --- |
| `enum Light { Red, Amber }` | `export type Light = "red" \| "amber";`: each variant's `snake_case`, or the value it gives (`Red = "RED"`) |
| `enum Bound { Open, Below(limit: i64) }` | `export type Bound = "open" \| { readonly $kind: "below"; readonly limit: number };`: a variant with fields is an object whose `$kind` holds its value, beside its fields in `camelCase`; a variant without fields stays its string |
| `record Window { low: i64, high: Bound }` | `export type Window = { readonly low: number; readonly high: Bound };` |
| `pub fn` | An exported function, named in `camelCase`, with its parameters in `camelCase` and in order |
| `fn` without `pub` | Nothing, unless a function the module exports calls it |
| `Bool`, `Text` | `boolean`, `string` |
| `u8`, `i32` | `number` |
| `i64` | `number` for the caller, `bigint` inside |
| `List<T>` | `readonly T[]` |
| `Bytes` | `Uint8Array`, and a list of bytes such as `[13, 10]` is `new Uint8Array([13, 10])` |
| `requires` | A check on entry |
| `pub machine M` | A type, a state check, and an exported function for each init, event and observer, below |
| `machine` without `pub` | Nothing |
| `ensures`, `open when`, `example`, `intent` | Nothing: they don't run |

Inside, a decision table is an `if` chain in row order. Where no row is
`otherwise`, the chain ends in a `throw` that proved coverage makes
unreachable. `and` and `or` are `&&` and `||`; both evaluation orders are
safe, since each operand is proved not to overflow whatever the other's value.
Where an operand has effects, the operands of a connective or a comparison are
all evaluated, once each and from left to right, before they are combined.
`in` is `.includes()`, or a search by order in a map or a set. Its value is
evaluated before its collection where the two have effects. Lists and `Bytes`
compare element by element, and lists of lists by all they hold. `keys` of a
map or a set of `u8`s is a new `Uint8Array`. `all`, `any` and
`count` are `every`, `some` and `filter(…).length`. `for` is `.map()`, or
`.flatMap()` with `where`; `sum` is `.reduce()` from `0n` or `0`; `sort` is
the module's `list$sort`, a stable sort by key in the built-in order. `length(list)` is
`list.length`, and both are `bigint`s, since they are `i64`s. A text's
`length` and its order count and compare code points, as the proofs do, not
UTF-16 units as JavaScript's `.length` and `<` do: the module calls its own
`text$length` and `text$less`, so `length("😀")` is `1n` and `"ｚ"` (U+FF5A)
comes before `"😀"` (U+1F600). An enum or a record is ordered by its own
`less$<Type>`, which ranks variants as declared and then compares fields in
order. `text[k]` and `slice` take code points too,
through `text$slice`; `starts_with` is `.startsWith()`, which agrees, as a
text holds no lone surrogate. The module keeps the code points of the two
texts it read last, so a scan of a text by `k` up to its `length` reads it
once rather than at every step. A text literal is written with Accord's
own escapes, each of which means the same in TypeScript, so a control
character or one that changes the direction text is shown in is an escape
in the module too, never raw. `a + b` on texts is JavaScript's `a + b`,
which joins them as Accord does, and `decimal(n)` is `String(n)`, which
writes an `i32`'s `number` and an `i64`'s `bigint` as the same digits,
after a `-` when `n` is negative. An index a
quantifier ranges over is the callback's `number`, read as a `bigint`
except where it indexes an array. `list[k]` is `list[k]!`: every index is
proved within its list, so a module typechecks under
`noUncheckedIndexedAccess`. CI typechecks every module Accord's tests
generate with TypeScript 7.0.2, under `strict` and the stricter settings in
`scripts/typecheck/tsconfig.json`.

A call runs the callee's body directly, with no boundary check, since each
call's `requires` is proved. Every function a module's exported functions call,
directly or not, is written into that module unexported, even when another
file declares it: no module exports a body without its checks, and modules
never import each other's functions. A function that calls itself in tail
position is written as a loop, `for (;;)`: the call gives the parameters it
changes their new values, all at once, and continues, so it takes no stack.
A call it makes anywhere else is a TypeScript call, and its depth is proved
below 1000 (the `stack_depth` obligation), which Node's stack holds.

An export keeps the name a caller expects, `half_open` as `halfOpen`, and its
body is `fn$halfOpen`. A parameter or a `let` is in `camelCase` too, except
that `x_1` keeps its `_`, which tells it from `x1`, and a name that TypeScript
reserves or that isn't ASCII goes after a `$`, as `$class` does. A function
named with a reserved word is still exported under it. The helpers the module
writes for operations and what it imports from the runtime hold a `$` as well,
as `text$length` and `ratLess$` do. No Accord name holds a `$`, and each kind of
name has its own form, so none meets another.

A `let` is an arrow function called once with its value,
`((width) => width + width)(high - low)`, so the value runs once; in a
function written as a loop, a `let` on the way to a tail position is a
`const`.

TypeScript infers the type of a value it is given no type for, and would read
`"open"` as any `string`. So where a `let`, a `match`, a list or a field holds an
enum written in place, the module says its type, as in `(bound: Bound$in) => …`, or
`(value satisfies T as T)` where nothing is declared: `satisfies` checks the
value and `as` then only widens it. The same form reads a value again
where a test has already told TypeScript which variant or literal it is, as in
`s == Red and s == Blue`, which TypeScript would otherwise reject.

`u8` and `i32` arithmetic in `number` is exact: every operation's result is proved to
fit its width, so it is well inside the integers a `number` holds exactly. `i64`
arithmetic runs in `bigint`.

## Machines

A `pub machine Switch` becomes `export type Switch = { readonly light: Light;
readonly presses: number; }`, its fields in order and in `camelCase`, and
a function `checkSwitch$` that no module exports. Each init, event and
observer is an exported function named in `camelCase`, with its body unexported
beside it, as for a function:

- an init takes its parameters and returns the state it gives;
- an event takes the state, then its parameters, and returns the next state,
  a new object that lists every field; it leaves the state it was given
  unchanged;
- an observer takes the state, then its parameters, and returns its result.

An `i64` field is a `number` in the state, and an event that would leave one
that isn't a safe integer throws a `RangeError`, as a function does for its
result.

No Accord name holds a `$`, so `$kind` never collides with a field, and an
enum that gains its first variant with fields leaves its other values as
they were. Inside the module an `i64` field is a `bigint`, as an `i64` is,
so a type that holds one has a second, unexported declaration for the body,
named as `Switch$in` is. Values aren't frozen: `readonly` in their types is the
contract, as for lists.

## Unsupported programs

The compiler refuses a module if the names of exported functions or their
bodies would collide, or if exported types share a name. It refuses two fields
of one value that would share a name, as `x_1` and `x1` do, an exported function
or a field with no ASCII letter or digit, and a type named as one TypeScript
reserves, such as `string`. It also refuses a `requires` that calls a spec
function, and a program that declares a
[capability](effects.md#capabilities-and-providers).

Spec functions are never written to the module.

## Maps and sets

A `Map<K, V>` is a `readonly (readonly [K, V])[]` and a `Set<T>` is a
`readonly T[]`. Pass keys in strictly increasing [Accord order](semantics.md#the-built-in-order).
The boundary copies and checks each entry, including nested values, and
rejects malformed pairs, duplicate keys and keys out of order. Rational
keys compare by exact value.

Lookup uses binary search. Insertion leaves the input unchanged. Equality
compares contents, and `group` keeps the original order within each key.

## Effects and the runtime

A function with effects is an `async` function, and its result is a
`Promise`: `fn report(chunks: Chunks) -> i32 / { stdout }` becomes `export
async function report(chunks: Chunks): Promise<number>` when it is `pub`. Its
callers wait on it with `await`, and by the effect rule each of them has
effects too, so exactly the functions that declare effects are `async`; a
pure function stays a plain function. Accord evaluates both operands of
`and`, `or` and `implies`, so where one of them waits on the world, both are
evaluated, in order, before they are combined: `false and write_stdout(text:
"x")` writes. A call with effects inside `all`, `any` or `count` is refused,
since `every`, `some` and `filter` can't wait.

What Accord declares with `runtime` is `accord-runtime.ts`, which `build`
writes beside the modules when a program declares any or has a `main`. It
provides the declarations [`accord run`](run.md#what-the-runtime-provides)
does, as `accord run` does, and refuses the same ones; nothing in it is
proved:

| Declaration | In Node |
| --- | --- |
| `write_stdout`, `write_stderr` | `process.stdout.write` or `process.stderr.write`, resolved with whether the stream took the text |
| `write_stdout_bytes` | `process.stdout.write` of the bytes as they are: `Written`, or `WriteFailed` with the stream's error |
| `runtime type Chunks` | `{ readonly next: () => Promise<Uint8Array \| undefined> }`: the next chunk, at most 64 KiB, `undefined` at the end, and a rejection when a read fails. A caller may pass any object of that shape, and the boundary checks it has `next` |
| `stdin_chunks` | Standard input, read as a stream |
| `runtime type Items` | `{ readonly next: () => Promise<string \| undefined> }`: the next item, `undefined` at the end, and a rejection when a read fails |
| `items` | Splits the chunks at the separator byte and decodes each item with a `TextDecoder` that refuses what isn't UTF-8; an item that isn't, or holds a character beyond U+2FFFF, throws a `RangeError`. One over the limit rejects, which the `fold` gives as `Interrupted` |
| `open_file` | `fs/promises`' `open`, read in 64 KiB chunks; a file that can't be opened gives `Missing`, and a read that fails its reason, in the words `accord run` gives |
| `file_size` | `fs/promises`' `stat`: `Regular` with the size for a regular file, `Other` for anything else, `Unknown` when `stat` fails |
| `environment` | `process.env`: `Set` with the value, or `Unset` when it holds none, or the name is empty or holds `=` or NUL |
| `write_file`, `make_dir`, `list_dir`, `temp_dir`, `remove_dir` | Whole-value operations from `node:fs/promises`, with regular file names sorted by UTF-8 bytes. A failed `write_file` gives `WriteFailed` with the system's reason |
| `run_process` | `node:child_process` launches the program without a shell and waits for the child to close, including after a timeout |
| `sha256` | A synchronous digest from `node:crypto` |
| `utf8` | A synchronous `TextEncoder` encoding |
| `runtime type Database`, `open_database`, `apply`, `select` | `node:sqlite`, through [`accord-db.ts`](#databases) |

A `fold` is a loop in the module that calls it: it starts the machine,
waits on each chunk, checks the event's `requires` of it and throws a
`RangeError` when one fails, as `accord run` stops, and gives `Ended` at the
end of the input or `Interrupted`, with the reason, when a read fails. What
it gives, `Fed<M>`, is the type `Fed$M`, with the state as a record of the
machine's name. A `fold` that threads a state is a loop the same way: it
waits on each item, checks the step's `requires` of the state and the item,
awaits the step, and checks `until`; what it gives is `Fed$R`, `R` the
step's record.

A program with `fn main(args: List<Text>) -> i32` gets `accord-main.ts` too,
which runs `main` with the command line's arguments and exits with its
result:

```
node accord-main.ts -l notes.txt
```

As under `accord run`, an argument, a chunk or an item `main`'s checks refuse, and a
result that isn't an exit code, say why on standard error and exit 4. The
module that declares `main` exports it, `pub` or not. A file can't be named
`accord-runtime.accord`, `accord-main.accord`, `accord-serve.accord` or
`accord-db.accord`. Value imports name the `.ts`
file, `./accord-runtime.ts`, since Node resolves them as written; a project
that compiles the modules with `tsc` sets `allowImportingTsExtensions`.

### Databases

A program that declares a [database](database.md) gets `accord-db.ts` too,
which runs it on Node's own SQLite, `node:sqlite`. It needs Node 24.16 or
newer, and on an older one throws when it is imported, before anything runs.

An operation on a database is synchronous in Node: while one runs, or waits up
to 5 seconds for another connection's write, the process does nothing else.

A caller outside Accord has no `Database` to pass, so `accord build` refuses a
`pub` function that takes one, directly or inside a record or a variant, except
for a served `handle` whose database `serve.ts` opens and passes in. For any
other export, open the database inside the function instead.

### Serving a request

A program with a `handle` that [`accord serve`](serve.md#write-a-handler)
takes gets two more files. `serve.ts` serves requests with it, and
`accord-serve.ts` is the server that `serve.ts` calls:

```
node serve.ts --port 8080 --max-body 1048576
```

It takes the [flags](serve.md#limits), refuses the requests, gives the
exit codes and [shuts down](serve.md#shutdown) as `accord serve` does, except
that on Windows it heeds Ctrl+C and no other console event. A `handle` that
throws gets its own request a [`500`](serve.md#many-requests-at-once), and the
others go on.

Node runs JavaScript on one thread. Up to `--max-active` requests are under way
at once and take turns while they wait for their bodies, but only one computes
at a time. While a `handle` computes on a chunk, the server does nothing else:
it takes no connection, sends no `503`, and notices no deadline or signal until
that ends. For handlers that compute for long, use `accord serve` or
[native code](native.md#serving-a-request), which give each request a thread,
or run several Node processes, each on its own port.

The server is written on `node:net`, not `node:http`, which admits more than
the [subset](serve.md#what-it-admits) Accord serves and answers some requests
before a program sees them. `handle` is exported, `pub` or not, and a project
with a server of its own can call it with any [`Chunks`](#effects-and-the-runtime).

A program with such a `handle` can't have a file named `serve.accord`. A
`handle` of another shape is an ordinary function, and neither file is written
for it.

## The boundary

A [rational](types.md#exact-rationals) crosses as an object with exactly
two `bigint` fields, `num` and `den`. The boundary rejects malformed objects
with `TypeError` and unreduced fractions or nonpositive denominators with
`RangeError`. The generated `accord-runtime.ts` uses bigint arithmetic for
normalization, comparison, parsing and rounding.


The proofs assume the caller is checked code. A TypeScript caller isn't, so
each exported function checks, in order, before it runs:

| What | Error |
| --- | --- |
| A `Bool` is a `boolean`; a number is a `number`; a text is a `string`; an enum value is one of its variants; a list is an array of such items; a `Bytes` is a `Uint8Array` (including a Node `Buffer`), whose elements are bytes already | `TypeError` |
| A record or a variant with fields is an object with every field its type declares, and no other key: the first key it doesn't declare is an error | `TypeError`, naming where: `contains: window.high.limit must be an i64` |
| A `u8` or an `i32` is an integer in range; an `i64` is a safe integer (`Number.isSafeInteger`) | `RangeError` |
| A text holds only characters up to U+2FFFF, the solvers' alphabet, with no lone surrogates | `RangeError` |
| Each `requires` holds, evaluated with mathematical integers (`bigint`) | `RangeError`, naming the clause |

An integer in a `requires` may lie outside its type, as `3000000000` does in
`[3000000000] in xs` for a `List<List<i32>>`. It then equals nothing the caller
can pass, and it never wraps to a value that would.

An event or observer first checks the state it is given, before its own
parameters. It reads the state once: the check copies the fields into a fresh
object, and the event or observer runs on that checked copy, so a getter that
answers differently each time can't pass the check and then give the body
another value. The generated names in a state check end in `$`, which no Accord
name can, so a field may be called `state` or `where`. The check: it is an object (`TypeError`), each field has its type and range
(`TypeError`, `RangeError`, worded `state.<field> must be …`), and then it
meets every invariant, then every helper invariant, evaluated with
mathematical integers (`RangeError`, `state breaks invariant <name>: …`). An
init has no state to check; its result meets the invariants by proof.

A record or a variant with fields is read the same way: each field once, into
a fresh copy that the body runs on, checked field by field at any depth.
TypeScript's types let an object with extra properties through, so only this
check rules them out.

An `i64` result that isn't a safe integer, alone or as a field of a result,
throws a `RangeError` instead of losing precision. So the generated function accepts fewer inputs than the
proofs cover, and never runs on one they don't.

List checks read each index once and reject missing elements. The preconditions
and body use the checked copy, including for nested lists, so an array getter
cannot supply a different value after validation.

## What it trusts

A module is not proved equivalent to the Accord program it comes from. The
compiler's own tests compare each module with the interpreter: on every
combination of `Bool` and enum values, each integer width's boundaries and a
seeded sample, the program's text literals and characters beyond ASCII,
one of them ordered differently by UTF-16 unit than by code point, each
`example`'s call and every input a solver gave, with a seeded sample past
4,096 combinations per function. For a machine, the same inputs for each
init, event and observer, and for events and observers, states built from its
fields' values and the integers its clauses name, most of them breaking an
invariant or helper invariant, which the module must reject.

On admitted inputs the tests also check the interpreter's results against
the claims the solvers proved. They check each function or observer return
against its `ensures`, including returns from nested calls to private
functions. A tail call to the same function reuses its frame, so only the
return to the caller is checked. After each init or event they check the
new state against every invariant and helper invariant.

The tests count calls they couldn't compare and claims they couldn't
evaluate within the interpreter's limits of 1,000 nested calls and 100,000
steps. A broken claim fails the test and names the call, input and claim.
These checks cover only the samples tried. They don't prove equivalence,
and both sides share the parser and the checker.
