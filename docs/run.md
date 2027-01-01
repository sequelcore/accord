# Running a program: `accord run`

**Status: unstable until the first release.**

```
accord run <file or folder> [argument...]
```

`accord run` checks a program as `accord build` does, and then runs its
`main` in the interpreter, with each argument after the file or folder as one
`Text`. The program's exit code is `main`'s result.
Windows x86-64 MSVC also has an experimental [in-memory native mode](native.md#experimental-windows-run-in-memory).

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
`write_stdout` requires text. [`decimal`](types.md#text)
formats the integer, and `/ { stdout }` declares the effect.

## When it runs

It runs `main` only when every obligation is proved and every example passes;
otherwise it runs nothing, says so on standard error, and exits 1 when
something failed or 3 when something wasn't proved, as `accord build` does.
An open case doesn't stop it. Proofs are kept in the ledger beside the file,
as `accord check` keeps them, so a program that hasn't changed starts without
deciding them again.

The program must have `fn main(args: List<Text>) -> i32`, with any effects;
without one, or with another signature, the source is rejected. When `main`
lists a [capability](effects.md#capabilities-and-providers), `bind main with`
chooses its providers, and the interpreter runs their bodies.

## What the runtime provides

A program declares each runtime function it calls
([runtime declarations](effects.md#runtime-declarations)), and
`accord run` provides these, each exactly as declared here, parameter name
included:

| Declaration | What it does |
| --- | --- |
| `runtime fn write_stdout(text: Text) -> Bool / { stdout }` | Writes `text` to standard output, as UTF-8, and gives whether it was written |
| `runtime fn write_stderr(text: Text) -> Bool / { stderr }` | The same, to standard error |
| `runtime fn write_stdout_bytes(bytes: Bytes) -> WriteResult / { stdout }` | Writes `bytes` to standard output [as they are](#writing-bytes), and gives `Written`, or `WriteFailed(message)` with the reason |
| `runtime type Chunks` | An input, read one chunk at a time by a `fold`, which feeds each to a [machine](effects.md#feeding-chunks-to-a-machine) or a [step function](effects.md#passing-chunks-to-a-step-function) |
| `runtime fn stdin_chunks() -> Chunks / { stdin }` | Standard input, in chunks of at most 64 KiB; a read that fails ends the `fold` as `Interrupted`, with the operating system's reason |
| `runtime type Items` | An input split into items, read one item at a time by a [`fold` that threads a state](effects.md#passing-items-to-a-step-function) |
| `runtime fn items(chunks: Chunks, separator: u8, limit: i64) -> Items` | The items of `chunks`, split at each `separator` byte, which is dropped; a separator at the end starts no empty item. Each item is a `Text` of at most `limit` bytes; a longer one, or a read that fails, ends the `fold` as `Interrupted` ([limit](effects.md#limiting-an-items-length)) |
| `runtime fn open_file(path: Text) -> Opened / { files_read }` | Opens the file at `path`, relative to the folder `accord run` runs in, and gives `File(chunks)`, read as standard input is; or `Missing(message)` when it can't be opened |
| `runtime fn file_size(path: Text) -> FileSize / { files_read }` | Looks at `path` without reading it: `Regular(bytes)` for a regular file, its size in bytes; `Other` for a folder or a device; `Unknown` when nothing can be looked at there |
| `runtime fn environment(name: Text) -> Variable / { env }` | The environment variable `name`: `Set(value)`, an empty value included, or `Unset`. An empty name, or one holding `=` or NUL, is `Unset`, since no variable can have it. A value that isn't UTF-8 has each invalid sequence replaced by U+FFFD |

A program can also keep values in a [database](database.md), with
`open_database`, `apply` and `select`.

Whole-value operations use these declarations. Include the result enums
for the operations you use.

```accord excerpt
enum WriteResult { Written, WriteFailed(message: Text) }
enum Made { Created, CreateFailed }
enum Removed { Deleted, DeleteFailed }
enum Temporary { Ready(path: Text), TempFailed }
enum Listing { Entries(names: List<Text>), Missing, ListFailed }
enum ProcessResult { Exited(code: i64, output: Text, errors: Text), LaunchFailed, TimedOut, DecodeFailed, CaptureFailed }

runtime fn write_file(path: Text, content: Bytes) -> WriteResult / { files_write }
runtime fn make_dir(path: Text) -> Made / { files_write }
runtime fn remove_dir(path: Text) -> Removed / { files_write }
runtime fn temp_dir(prefix: Text) -> Temporary / { files_write }
runtime fn list_dir(path: Text) -> Listing / { files_read }
runtime fn run_process(program: Text, args: List<Text>, cwd: Text, timeout_ms: i64) -> ProcessResult / { process }
runtime fn sha256(bytes: Bytes) -> Text
runtime fn utf8(text: Text) -> Bytes
```

- `write_file` writes the exact bytes to a sibling temporary file, syncs it,
  and atomically replaces the target path so a failed write does not leave
  partial contents. A failure gives `WriteFailed` with the reason.
  `make_dir` creates missing parents and succeeds for an
  existing directory.
- `temp_dir` creates a fresh directory under the system temporary directory
  with a 128-bit random suffix. The prefix cannot contain a slash, backslash,
  colon, NUL, or `..`. The caller owns cleanup. **`remove_dir` recursively
  deletes the named directory and its contents**, including directories
  created by other means.
- `list_dir` gives immediate regular file names in code point order, skipping
  directories and symbolic links. An absent directory gives `Missing`.
  Other errors, including names outside `Text`, give `ListFailed`.
- `run_process` passes arguments directly, without a shell, with closed
  standard input and the inherited environment. Use an absolute executable
  path to avoid platform differences in lookup. Windows batch files are
  rejected because they require a shell. The timeout must be 1 through
  2147483647 milliseconds. Invalid settings or spawn errors give
  `LaunchFailed`. The child runs in its own process group (Unix) or Job
  Object (Windows); on timeout, capture overflow, or if a descendant keeps
  an output pipe open past the post-exit drain grace period, the runtime
  terminates the process tree, reaps the child, and returns `TimedOut` (or
  `CaptureFailed` on overflow).
  `Exited` preserves nonzero codes and separate standard output and error.
  Invalid UTF-8 or characters beyond U+2FFFF give `DecodeFailed`. Capture
  errors, signal termination or more than 16 MiB per stream give
  `CaptureFailed`.
- `sha256` gives the SHA-256 digest as 64 lowercase hexadecimal characters.
  It has no effects and its implementation is trusted.
- `utf8` gives the UTF-8 encoding of `text`, so `write_file` and `sha256`
  can take text: `utf8(text: "\u{E9}")` is `[195, 169]`. It has no effects
  and its implementation is trusted.

These operations run in `accord run`, generated TypeScript, and native
executables.

`write_file` and `write_stdout_bytes` share `WriteResult`. Declare it, and
the result types of `open_file`, `file_size` and `environment`, exactly as
in these excerpts. `Opened` also needs `runtime type Chunks`.

```accord excerpt
enum Opened { File(chunks: Chunks), Missing(message: Text) }
enum FileSize { Regular(bytes: i64), Other, Unknown }
enum Variable { Set(value: Text), Unset }
```

`Missing`'s message, `WriteFailed`'s, and the message of a read that fails,
is `No such file or directory`, `Permission denied`, `Is a directory`, `Not a
directory`, `Broken pipe` or `No space left on device` for those reasons, the
words C's `strerror` gives them, as `wc` and the other Unix tools print
them, on every system; and the operating system's reason for any other. Reading a file's chunks needs no effect: the
effect was checked when it was opened
([`fold`](effects.md#feeding-chunks-to-a-machine)).

Each write reaches its stream before the call returns, so the two streams
interleave in the order the program writes them. A runtime function or a
`runtime type` it doesn't provide, or one declared with another signature, is
rejected before anything runs. `accord check` accepts any runtime
declaration: only `run` knows what its runtime provides.

### Writing bytes

This excerpt copies standard input to standard output, whatever bytes it
holds.

```accord excerpt
record Copied { failed: Bool }

fn copied(r: Copied, chunk: Bytes) -> Copied / { stdout }
{
    match write_stdout_bytes(bytes: chunk) {
        | Written                 => Copied { failed: false }
        | WriteFailed(message: _) => Copied { failed: true }
    }
}

fn copy() -> Bool / { stdin, stdout }
{
    match fold chunk in stdin_chunks() from r = Copied { failed: false }: copied(r: r, chunk: chunk) until r.failed {
        | Ended(last)                       => not last.failed
        | Interrupted(state: _, message: _) => false
    }
}
```

- To a pipe or a file, `write_stdout_bytes` writes exactly the bytes it is
  given, on every system: NUL, 0x1A and bytes that aren't UTF-8 included,
  with no newline translated. `stdin_chunks` and `open_file` read bytes the
  same way.
- A Windows console shows characters, not bytes, so that guarantee doesn't
  hold there. Bytes that are UTF-8 are shown as that text; how others look is
  up to the console and the executor, and so is a character split between two
  writes. Send binary output to a pipe or a file.
- `Written` means the system took every byte, not that a reader received
  them. `WriteFailed` can follow part of the bytes, so output that ends in a
  failure is incomplete.
- `write_stdout` stays the way to write text. Both write to the same stream,
  in the order the program calls them.

### Standard streams at startup

- A write to a pipe whose reader is gone fails and the program goes on:
  `write_stdout` gives `false`, and `write_stdout_bytes` gives
  `WriteFailed(message: "Broken pipe")`. On Unix the runtime ignores
  `SIGPIPE`, which would otherwise end the process; a program `run_process`
  starts gets the signal's default again.
- On Unix, when the process starts with descriptor 0, 1 or 2 closed, the
  runtime opens `/dev/null` in its place before `main` runs, so no file the
  program opens can take a standard stream's number. That input is empty,
  and writes to that output succeed and go nowhere.

## The boundary

The proofs assume `main` is called by checked code. The command line isn't,
so before `main` runs:

- each argument must be valid Unicode and hold only characters up to
  U+2FFFF, the solvers' alphabet;
- `main`'s `requires` must hold of the arguments.

While `main` runs, each chunk a `fold` reads must meet the event's
`requires` before the event takes it, or the step's before the step does. Each
item must be UTF-8, hold only characters up to U+2FFFF, and meet the step's
`requires` before the step takes it.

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
| 101 | Compiler fault: a bug in Accord, not in the program |

A program's own exit code can be 1, 2, 3, 4 or 101 too: standard error says
which it is, since `accord run` writes there only when it doesn't run `main`
or `main` gives no exit code.

## What it trusts

The interpreter and the runtime's functions are trusted, not proved: the
receipt lists each function that calls the runtime as `runtime_trusted`, and
each that holds a `fold` as `fold_trusted`.
