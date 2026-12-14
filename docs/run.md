# Running a program: `accord run`

**Status: unstable until the first release.**

```
accord run <file or folder> [argument...]
```

`accord run` checks a program as `accord build` does, and then runs its
`main` in the interpreter, with each argument after the file or folder as one
`Text`. The program's exit code is `main`'s result.

## Count seats

Save this program as `seats.accord`. Each guest needs a seat, and the
smallest table seats two. The program prints how many seats to reserve.

```accord
runtime fn write_stdout(text: Text) -> Bool / { stdout }

fn larger(a: i64, b: i64) -> i64
    ensures result >= a and result >= b
    ensures result == a or result == b
{
    if a >= b { a } else { b }
}

example larger(a: 1, b: 2) == 2

fn main(args: List<Text>) -> i32 / { stdout }
{
    let seats = larger(a: length(args), b: 2)
    if write_stdout(text: decimal(seats) + "\n") { 0 } else { 1 }
}
```

```sh
accord check seats.accord
accord run seats.accord Ada Ben Cam
```

The first command proves both clauses of `larger` and checks that the
output fits in a `Text`. It runs the example with one guest. The runtime
is trusted, so the proof cannot guarantee that the write succeeds.

The second command prints `3` and exits with code 0 on a successful
write. Each argument is a `Text`, so `main` takes `List<Text>`.
`write_stdout` requires text. [`decimal`](design/syntax.md#types-and-values)
formats the integer, and `/ { stdout }` declares the effect.

## When it runs

It runs `main` only when every obligation is proved and every example passes;
otherwise it runs nothing, says so on standard error, and exits 1 when
something failed or 3 when something wasn't proved, as `accord build` does.
An open case doesn't stop it. Proofs are kept in the ledger beside the file,
as `accord check` keeps them, so a program that hasn't changed starts without
deciding them again.

The program must have `fn main(args: List<Text>) -> i32`, with any effects;
without one, or with another signature, the source is rejected.

## What the runtime provides

A program declares each runtime function it calls
([runtime declarations](design/syntax.md#runtime-declarations)), and
`accord run` provides these, each exactly as declared here, parameter name
included:

| Declaration | What it does |
| --- | --- |
| `runtime fn write_stdout(text: Text) -> Bool / { stdout }` | Writes `text` to standard output, as UTF-8, and gives whether it was written |
| `runtime fn write_stderr(text: Text) -> Bool / { stderr }` | The same, to standard error |
| `runtime type Chunks` | An input, read one chunk at a time by a [`fold`](design/syntax.md#feeding-input-to-a-machine-fold) |
| `runtime fn stdin_chunks() -> Chunks / { stdin }` | Standard input, in chunks of at most 64 KiB; a read that fails ends the `fold` as `Interrupted`, with the operating system's reason |
| `runtime type Items` | An input split into items, read one item at a time by a [`fold` that threads a state](design/syntax.md#threading-a-state-through-a-step) |
| `runtime fn items(chunks: Chunks, separator: u8) -> Items` | The items of `chunks`, split at each `separator` byte, which is dropped; a separator at the end starts no empty item. Each item is a `Text`; a read that fails ends the `fold` as `Interrupted`, as for chunks |
| `runtime fn open_file(path: Text) -> Opened / { files }` | Opens the file at `path`, relative to the folder `accord run` runs in, and gives `File(chunks)`, read as standard input is; or `Missing(message)` when it can't be opened |
| `runtime fn file_size(path: Text) -> FileSize / { files }` | Looks at `path` without reading it: `Regular(bytes)` for a regular file, its size in bytes; `Other` for a folder or a device; `Unknown` when nothing can be looked at there |
| `runtime fn environment(name: Text) -> Variable / { env }` | The environment variable `name`: `Set(value)`, an empty value included, or `Unset`. An empty name, or one holding `=` or NUL, is `Unset`, since no variable can have it. A value that isn't UTF-8 has each invalid sequence replaced by U+FFFD |

Declare the result types of `open_file`, `file_size` and `environment`
exactly as in this excerpt. `Opened` also needs `runtime type Chunks`.

```accord excerpt
enum Opened { File(chunks: Chunks), Missing(message: Text) }
enum FileSize { Regular(bytes: i64), Other, Unknown }
enum Variable { Set(value: Text), Unset }
```

`Missing`'s message, and the message of a read that fails, is `No such file
or directory`, `Permission denied` or `Is a directory` for those reasons,
the words C's `strerror` gives them, as `wc` and the other Unix tools print
them, on every system; and the operating system's reason for any other. Reading a file's chunks needs no effect: the
effect was checked when it was opened
([`fold`](design/syntax.md#feeding-input-to-a-machine-fold)).

Each write reaches its stream before the call returns, so the two streams
interleave in the order the program writes them. A runtime function or a
`runtime type` it doesn't provide, or one declared with another signature, is
rejected before anything runs. `accord check` accepts any runtime
declaration: only `run` knows what its runtime provides.

## The boundary

The proofs assume `main` is called by checked code. The command line isn't,
so before `main` runs:

- each argument must be valid Unicode and hold only characters up to
  U+2FFFF, the solvers' alphabet;
- `main`'s `requires` must hold of the arguments.

While `main` runs, each chunk a `fold` reads must meet the event's
`requires` before the event takes it, and each item must be UTF-8, hold only
characters up to U+2FFFF, and meet the step's `requires` before the step
takes it.

`main`'s result must be an exit code, from 0 to 255; one outside that range
gives no exit code. Each of these failures, a chunk or an item refused, and
a run the interpreter can't finish, says why on standard error and exits 4.

| Code | Meaning |
| --- | --- |
| `main`'s result | `main` ran and gave it |
| 1 | Not run: an obligation refuted or an example failed |
| 3 | Not run: an obligation undecided or unsupported |
| 2 | Usage error |
| 4 | Source rejected, input unreadable, solvers unavailable, an argument, `main`'s `requires`, a chunk or an item rejected, or `main` gave no exit code |

A program's own exit code can be 1, 2, 3 or 4 too: standard error says
which it is, since `accord run` writes there only when it doesn't run `main`
or `main` gives no exit code.

## What it trusts

The interpreter and the runtime's functions are trusted, not proved: the
receipt lists each function that calls the runtime as `runtime_trusted`, and
each that holds a `fold` as `fold_trusted`.
