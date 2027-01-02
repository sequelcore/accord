# Native code

**Status: experimental and unstable until the first release.** The
[stage 14a target](https://github.com/sequelcore/accord/issues/139) is
the `wc` port.

The [stage 14c plan](../ROADMAP.md#14c-native-coverage) tracks the work
needed to compile the two E2 applications. The supported subset below
describes what builds today.

```
accord build <file or folder> --target native --out <folder> [--entry main|handle]
accord build <file or folder> --target c --out <folder>
```

`--target native` writes an executable, described first. `--target c` writes
[a library other languages call](#build-a-c-library).

### What the translation checks cover

Both native backends compare supported definitions in the checked source
with their lowered control flow. Z3 and cvc5 must both rule out a difference
for every input of the declared widths. A malformed graph or a mismatch
confirmed by both solvers stops the build as a compiler fault. If the
solvers disagree, time out or answer unknown, the build stops and reports
both answers.

The check covers Boolean and integer expressions, branches, local calls
with scalar arguments and results, and self calls in tail position. It
compares results, overflow stops and messages, and the order, targets and
arguments of calls. Each matched call can return any value of its type.
The check compares the next arguments at a tail jump. It also handles
flat scalar machine states and the byte-counting loop in `wc`'s `Tally`,
checking the initial counters, one arbitrary iteration and the exit.

The validator can also compare flat records field by field and model
reads from one immutable byte input. Equal indices read equal bytes.
It checks each index and its stop before using the value.

Other source constructs, including text operations, general collection
loops and functions that own file handles through `files_read`, are
outside this check. They still use the ordinary checked
instructions. The receipt covers source verification only. These checks
do not prove the whole executable equivalent.

### Using proofs in native code

By default the LLVM backend can remove an overflow check or a `Bytes`
index check inside a pure function. It needs a
[proof cone](design/native-code-constraints.md#use-a-proved-fact-only-under-six-conditions)
for that occurrence and a successful translation check. An open case
elsewhere in the function need not block it. The backend keeps the
checks at external entries, including `main`'s `requires`, and the
limit on nested calls.

For a recognized tail loop over `Bytes`, the backend also checks that
one step implements the ASCII counting rule for every admitted lane and
state. It can then process 16 bytes together. A pending UTF-8 sequence,
fewer than 16 remaining bytes, any high bit, a byte from 9 through 13,
or insufficient counter or call-depth headroom takes the scalar path.
The emitter uses a word mask with the previous word flag as carry and
counts printable bytes separately for display columns.

Set `ACCORD_OPT_PROOFS=0` **when building** to keep the checked LLVM
instructions, `ACCORD_OPT_PROOFS=scalar` to allow only scalar check
removal, or leave it unset for scalar removal plus the 16-byte ASCII
fold. Any other value is rejected with an error. On predominantly
non-ASCII or very short-line (<16-byte) inputs, retrying the 16-byte
vector test after a rejected block adds overhead relative to `scalar`
(while still remaining faster than checked code); use
`ACCORD_OPT_PROOFS=scalar` if you optimize specifically for those
inputs. These settings have no effect on an existing executable or
the direct Windows emitter.

### Experimental direct Windows build

On Windows x86-64 MSVC, set `ACCORD_BACKEND=fast_x64` to try the direct
emitter for `main`. It needs `lld-link` on the path and the MSVC and Windows
SDK libraries. After verification and ownership checks, a decoder checks
the emitted instructions against the lowered functions. It independently
computes stack slots, space for parallel copies and outgoing arguments,
and the aligned frame size. Tests use both solvers to check the arithmetic,
overflow, comparison and branch templates against a bit-vector model of
the instructions. The build writes a COFF `.obj`, an `.exe` and the
verification receipt.

The direct emitter covers the [wc program](../conformance/programs/wc/wc.accord).
It accepts scalar arithmetic and comparisons, branches, local calls,
tail jumps, nested records and variants, and calls returning those values.
It checks the 1,000-call depth limit separately on each thread. A frame
may use up to 32 KiB. Larger frames and unsupported operations stop
compilation.

The supported operations include text literals, ordering, slicing,
concatenation, `decimal`, `starts_with`, length and indexing of `Bytes`
and `List<Text>`, and both machine and threaded folds. Runtime calls
include standard input, text output to either stream, item splitting,
file reads, file sizes and environment lookup. Declare the result variants
and fields in the order used by `wc`. General list construction, maps,
databases and service handlers remain outside this backend.

The linked build writes a sidecar `accord_runtime-<hash>.dll` beside the
executable by default. Keep them together, or set `ACCORD_DEV_DLL=0` to
link statically. Unset `ACCORD_BACKEND` to use the default clang backend.

### Experimental Windows run in memory

Set `ACCORD_BACKEND=fast_x64_ram` for [accord run](run.md) on Windows
x86-64 MSVC. It uses the same direct emitter and the runtime compiled
into Accord. The CLI skips the shared evidence ledger in this mode.
The solvers still use their usual empty lock files to limit concurrent
queries. The runner writes no object, executable, DLL or receipt.
It needs neither clang nor lld-link. Unset the variable to return to
the interpreter.

The runner publishes a whole program only after the source check permits
execution and the decoder accepts every reachable function. It resolves
calls inside the image or to a fixed list of runtime symbols, seals code
pages read-execute and data pages read-only, then registers Windows
unwind information. Each execution holds its image until it returns or
unwinds. An unsuccessful replacement leaves the current image in place.
One CLI invocation runs once. The [Bet 5 measurement](design/measurements/2026-12-29-next-horizon-experiments/bet-5-ram-dev.md)
exercises repeated publication inside one process; it missed both
adoption thresholds (47.1 ms median against the 10 ms limit and
48.1 ms p95 saved against the 50 ms target), so this mode remains opt-in.

### Default backend

`accord build --target native` checks a program as `accord build` does, and
writes it as an executable that runs its `main`, as `accord run` does. So
far it builds what `main` reaches of `Bool`, `u8`, `i32`, `i64`, `Rat`, enums,
records, `Text`, `Bytes`, lists, maps, sets, `if`, `let`, `match`, decision tables,
calls between functions, machines fed by a `fold` over the runtime's
`Chunks`, with their inits, events and observers, and a `fold` that threads
a state through an input's `Items` or `Chunks`. Of `Text` it builds `==`,
`<`, `+`, `length`, indexing, `slice`, `starts_with` and `decimal`; of
`Bytes` and lists, `length`, indexing, `==`, `in`, `all`, `any`,
`count`, `for`, `sum`, `group` and `sort`; of maps and sets, `Map.empty`, `Set.empty`, `insert`, `in`,
`keys`, `length`, `==` and a map's lookup. Of the runtime's functions ([`accord run`](run.md)) it builds
`write_stdout`, `write_stdout_bytes`, `write_stderr`, `environment`, `stdin_chunks`, `items`,
`open_file`, `file_size`, `write_file`, `make_dir`, `remove_dir`,
`temp_dir`, `list_dir`, `utf8`, `sha256`, `run_process`, and the
[database](database.md) functions `open_database`, `apply` and `select`:

```accord
enum Light { Red, Amber, Green }

fn wait(light: Light) -> i32
{
    if light == Light.Red { 30 } else { 4 }
}

fn main(args: List<Text>) -> i32
{
    wait(light: Light.Amber)
}
```

After verification succeeds, the build refuses anything `main` reaches
beyond the list above and names the unsupported construct (ACC0018).
Functions `main` doesn't reach aren't written, so they may use anything.

`--target` takes `typescript`, the default ([TypeScript output](typescript.md)),
`native` or `c`. `--target`, `--out` and `--entry` come once each, in any order.
`--entry` needs `--target native`: it takes `main`, the default, or
[`handle`](#serving-a-request).

## What it writes

In `--out`, named after the Accord file (`main.accord` gives `main`) or the
folder, it writes and lists on standard output, one path per line:

| File | What it is |
| --- | --- |
| `main` (`main.exe` on Windows) | The executable |
| `main.ll` | The LLVM IR it was compiled from, kept so it can be read and compiled by hand |
| `main.receipt.json` | The check's [receipt](receipt-json.md), with a [`native` record](receipt-json.md#native-builds): clang's version, and that the executable is tested, not proved |

The executable takes its arguments as `accord run` does: each must be
valid Unicode and hold no character beyond U+2FFFF, and together they must
meet `main`'s `requires`; otherwise it says why on standard error, after
the program's name, in `accord run`'s words, and exits 4 before `main`
runs. It exits with `main`'s result. A result outside 0 to 255 isn't an
exit code: it says so the same way, and exits 4.

## Serving a request

With `--entry handle`, the executable [serves requests](serve.md) with the
program's `handle` instead of running its `main`, as `accord serve` does. Its
arguments are the server's [flags](serve.md#limits):

```
accord build size.accord --target native --out build --entry handle
build/size --port 8080 --max-active 8
```

What native code builds and refuses is then read from `handle`, so the
program needs no `main`. `accord serve` and the executable run the same
server, from the library both link. Anything but the server's flags is a
usage error, exit 2.

It serves until it is [told to stop](serve.md#shutdown), or for one connection
with `--once`. Each of the `--max-active` requests at once runs on a thread of
its own, so they can compute at the same time. No value is shared between
threads: a request's are allocated, counted and freed on its own thread
([native code constraints](design/native-code-constraints.md), row 12).

A `handle` that stops ends its own request, not the process: its values and
the inputs it opened are let go, the client gets a
[`500`](serve.md#many-requests-at-once), and standard error says why. With
`--once` it ends the process with exit code 4, as a `main` that stops does.

## Build a C library

```
accord build <file or folder> --target c --out <folder>
```

This writes a program's `pub fn`s as a shared library that Python, Rust, C,
C++ and any language that calls C can load. The program needs no `main`:

```accord
/// How a parcel travels.
pub enum Service { Pickup, Courier(zone: i32, note: Text) }

/// The price of a parcel, in cents.
pub fn price(service: Service, grams: List<i32>) -> i64
    requires all g in grams: g > 0
    ensures service == Pickup implies result == 0
    ensures service != Pickup implies result == 500
{
    if service == Pickup { 0 } else { 500 }
}
```

Saved as `parcel.accord` and built into `build`, it is called from Python
like this:

```python
import sys
sys.path.insert(0, "build")
import parcel

library = parcel.Library("build/parcel.dll")  # libparcel.so, libparcel.dylib
courier = (parcel.SERVICE_COURIER, 3, "ring twice")
print(library.price(courier, [250, 100]))  # (0, 500)
print(library.price(courier, [250, 0]))    # (6, None): STATUS_REQUIRES
```

A proof says nothing about a caller outside Accord, so the library checks
every argument before the proved code runs: each pointer, number, tag, text
and list, in the order of the parameters, then every `requires`. It keeps
every runtime check, whatever `ACCORD_OPT_PROOFS` says.

### What it writes for C

In `--out`, named after the file or the folder, listed on standard output:

| File | What it is |
| --- | --- |
| `parcel.dll`, `libparcel.so` or `libparcel.dylib` | The library, for Windows, Linux or macOS. On Windows, `parcel.lib` beside it is what a linker reads |
| `parcel.h` | The header, for C11 and C++17 |
| `parcel.py` | The Python binding, a module that needs only `ctypes` |
| `parcel.rs` | The Rust binding, a module for Rust 1.82 or later. Declare it with `mod parcel;` and pass the library's folder to the linker (`-L`) |
| `parcel.ll` | The LLVM IR the library was compiled from |
| `parcel.receipt.json` | The check's [receipt](receipt-json.md). It covers the source alone: neither the library nor a binding is proved |

Every name in the library starts with the file's or folder's name, which must
be lower-case letters, digits and `_`.

### What crosses

| Accord | Given by the host | Given by the library | Python | Rust |
| --- | --- | --- | --- | --- |
| `Bool`, `u8`, `i32`, `i64` | `int64_t` | `uint8_t`, `int32_t` or `int64_t` | `bool`, `int` | The same type |
| An enum without fields | `int64_t`, a variant's constant | `int32_t` | The constant | An `enum` |
| `Text` | A pointer and a length in bytes, UTF-8 | The same, in a struct | `str` | `&str`, `String` |
| `List<T>` | A pointer and a length in elements | The same, in a struct | `list` | `&[T]`, `Vec<T>` |
| A record | A pointer to a struct | A struct | A `tuple` of its fields | A `struct` |
| An enum with fields | A pointer to a struct: `tag`, then a member for each variant that has fields | The same, as a struct | A `tuple`: the constant, then the variant's fields | An `enum` |

Lists, records and enums can hold one another. A host's numbers are all
`int64_t`, so that C can't cut one to a narrower type before the library
sees it. The structs a host fills have names ending in `_in_t`. In an enum
with fields the library reads only the member that `tag` names, and gives
the others as zero.

The build exports every `pub fn` or nothing. It refuses (ACC0018), naming the
function and the type, a `pub fn` that has effects, is generic, or takes or
gives `Rat`, `Bytes`, a map, a set or a runtime type. It also refuses a
name that C, Python or Rust keeps, such as `class`, and one
that is also the name of a type the library declares, such as `parcel_text_t`. A
`pub spec fn` isn't code, so none is exported. An imported package's functions
aren't either.

### Machine states in C

The C library accepts machine state fields that are integers, `Bool`s
or enums without fields. An init gives the caller a handle to a state in the
library. Each successful event gives a new handle. The old state stays
unchanged, so two calls on it can follow different branches. An observer
reads a state. The machine's `fields` function copies its fields out, but
the library never accepts a copy of those fields as a state.

Use a separate output variable for each new state. Passing the same
handle address as input and output returns `POINTER` and leaves the input
alone. A failed guard returns `REQUIRES` without creating a state.

The handle contains a 64-bit identifier. Copying it gives another way to
refer to the same state. Call the machine's `release` exactly once for
each state an init or event gave you. This invalidates all its copies
and leaves other states usable. Releasing a zero handle does nothing.
Handles belong to the library instance that made them. Don't save them
to disk or pass them to a different instance.

Rust releases a state when its owner goes out of scope. Python releases
it when the handle object is collected. For a long sequence of events
you can use the machine's `release` method in Python to release a state
sooner. A later event on that handle returns `STALE`.

### Status codes

Calls that produce a result return a status and write the result through their last
parameter, `out`. When the status isn't 0, the result is all zeros, unless
`out` itself is the bad pointer or overlaps a machine handle. Ordinary
functions read every argument before writing `out`, so it can point into
one. No call ends the host's process
([with two exceptions](#limits-of-a-c-library)).

| Status | Name | Meaning |
| --- | --- | --- |
| 0 | `OK` | The result is written |
| 1 | `POINTER` | A pointer is null or unaligned, that of an empty text or list included |
| 2 | `RANGE` | A number is outside its type, or a `Bool` isn't 0 or 1 |
| 3 | `VARIANT` | An enum's number or a `tag` names no variant |
| 4 | `ENCODING` | A text isn't UTF-8 |
| 5 | `CHARACTER` | A text holds a character beyond U+2FFFF, or its length is impossible |
| 6 | `REQUIRES` | The arguments break a `requires` |
| 7 | `STOPPED` | An operation can't be computed, such as one in a `requires` that overflows |
| 8 | `FAULT` | The library is at fault, or memory ran out |
| 9 | `FOREIGN` | `parcel_free` was given a buffer the host doesn't hold |
| 10 | `LENGTH` | A list has more than 4,294,967,295 elements, the most a [proof assumes](semantics.md#lists), or its length is impossible |
| 11 | `TYPE` | Only from the Python binding: a value isn't a `list` or a `tuple` of the right length |
| 12 | `STALE` | The library has no live state with that identifier |
| 13 | `MACHINE` | The handle names a state of a different machine |

The Python methods return the status and the result. They accept only
Python's own `int`, `bool`, `str`, `bytes`, `list` and `tuple`, and refuse a
value of a subclass, which can lie about its number or length. They also
refuse an integer beyond 64 bits, which `ctypes` would cut silently. The Rust
functions return `Result<T, i32>`.

### Who frees what

The library copies what it is given and keeps none of it after the call.
What it gives back in a text or a list is the host's to free: pass each
`data` to `parcel_free`, once, on any thread. A list's `data` frees everything
inside the list, so a text or list inside it can't be freed by itself
(`FOREIGN`). A null pointer is free already, so the members of the variants a
result isn't can be passed too. `parcel_live` counts unreleased machine
states and buffers, counting a list as one. Both bindings copy returned
buffers and free them themselves.

### Limits of a C library

- **Bad memory.** A dangling pointer, or a length longer than what it points
  to, is undefined behavior, as in any C library.
- **Numbers cut by the host.** The library can't tell a number that was cut
  to 64 bits before the call. The bindings refuse or prevent it.
- **Two ways left to end the host.** Memory running out inside some of the
  runtime's own allocations aborts the process, and deeply nested calls can
  overflow a thread whose stack is small.
- **Tested, not proved.** The checks, the header and the bindings are
  generated code that the tests call from Python and Rust and compare with
  `accord run`.
- **64-bit hosts only**, and the interface can change until the first release.

## How it runs

The executable evaluates as `accord run` does, and stops where it stops,
with the same words on standard error and exit code 4:

- Every operand is evaluated, left to right, both of `and` and `or`
  included.
- An overflow in `+`, `-`, `*` or negation stops the run (`` `n + 1` overflows `i32` ``).
- A run holds at most 1000 calls inside one another; the call that would
  make one more stops it. A call a function makes to itself in tail
  position runs in the frame of the call it ends, as a jump, and doesn't
  count.
- A decision table no row of which holds stops the run.
- An index or a `slice` outside its list or text stops the run
  (`` `xs[k]` is out of range ``).
- A lookup of a key its map doesn't hold stops the run
  (`` `m[k]` looks up a key the map doesn't hold ``), and so does an
  `insert` that would give more than 4,294,967,295 keys.
- A `fold` reads its input a chunk of at most 64 KiB at a time, and checks
  each against the event's `requires` before the event takes it: a chunk
  it breaks stops the run, naming the `fold` and the chunk's number
  (`` chunk 1 breaks `requires …` of `take` ``). A stop inside the init or
  an event names the `fold` too. The init and the events run as `accord
  run` runs them, with none of the calls around the `fold` counted toward
  the 1000.
- A `fold` that threads a state checks each item or chunk before the step takes
  it: an item that isn't UTF-8, holds a character beyond U+2FFFF, or
  breaks the step's `requires` stops the run, naming the `fold` and the
  item's number.

A `fold` holds one chunk at a time and lets it go once the event has taken
it, so its memory stays the same however long its input: `wc -c` built
natively counts 2 GiB of standard input in about 4 MiB.

A record or a variant with fields is a plain value, copied where it is
passed or returned, with no allocation: no type contains itself, so each
has a size the compiler knows.

A `Text`, `Bytes` or a list lives on the heap: a count of the references
to it, its length, then its elements, a `Text`'s as code points of 32 bits.
A map or a set is a balanced tree of such values, one for each key.
`insert` copies the path to its key and shares the rest with the map it was
given, which doesn't change. This tree may be replaced: the
[layout is still being chosen](design/native-collections.md).
The compiled code counts each reference as it is made and let go, and the
last to go frees the value; a literal is a constant, never counted or
freed. The runtime counts the values allocated and not yet freed: a run
that ends with any, or frees one more often than it was allocated, stops
with exit code 4 (`values never freed: 2`), since that is a fault in the
compiler, not in the program. This layout is native code's own: what a
[C library](#what-crosses) takes and gives is copied.

Apart from `main`'s (`handle` has none), and those of the events and steps a `fold` applies,
`requires` and `ensures` aren't checked inside the program: its proof
covers every call `main` makes. Those are evaluated as the program's code
is, so an operation in one that overflows stops the run, where `accord run`
evaluates a contract on unbounded integers.

## When it writes

It writes only when every obligation is proved and every example passes,
and only a program native code can build; otherwise it writes nothing.
If the ownership verifier rejects a function, the build reports a compiler
fault naming the function and exits with code 4.

| Code | Meaning |
| --- | --- |
| 0 | The executable or library and the files beside it written; each path printed on stdout |
| 1 | An obligation refuted or an example failed; nothing written |
| 3 | An obligation undecided or unsupported; nothing written |
| 2 | Usage error, an unknown `--target` included |
| 4 | Source rejected, input or output unreadable, translation validation undecided (ACC0003), solvers unavailable (ACC0009), clang unavailable or outside the supported LLVM versions (ACC0017), a construct native code doesn't build or a C library doesn't export yet (ACC0018), or clang failing on the IR, which is kept |
| 101 | A compiler panic, including a confirmed lowering mismatch |

## clang

Clang uses `-O2` by default. Set `ACCORD_DEV_FAST=1` to build with `-O0`
and use LLD when clang can find it. Accord reuses its embedded runtime
archive from the per-user cache when available.

Native code is compiled and linked by clang, named by `ACCORD_CLANG` or
found on the `PATH` as `clang`, for LLVM 20 to 23: the versions Accord is
tested with. LLVM's textual IR has no compatibility promise between
versions, so a clang outside them is refused, as is Apple's clang, whose
version doesn't name an LLVM release; on macOS, use Homebrew's
(`$(brew --prefix llvm@20)/bin/clang`). On Windows clang links with the
Visual Studio linker and C runtime.

## What it trusts

The LLVM backend emits plain wrapping arithmetic for a proved site.
It adds no `nsw`, `nuw`, range metadata or unreachable default on the
strength of a proof. A mistaken arithmetic proof can give a wrong value.
An unchecked byte load depends on the soundness of the bounds proof,
the validator and the representation of `Bytes` for memory safety. The IR
declares the runtime's stop `noreturn`, a fact about the runtime rather
than a proof: the runtime's Rust type for it never returns, and a runtime
that broke this would be a fault in the runtime, as any other is. It is not
proved equivalent to the program.

## Performance

The [Stage 14b measurement](design/measurements/2026-12-25-stage-14b-wc/README.md)
compares native Accord's `wc -lc` against uutils' Rust `wc` using the same
64 KiB byte-by-byte newline scan at `-O2`, with every safety check on each
side stated. On a cached 256 MiB file, native Accord runs in 118.6 ms on
Windows 11 and 89.9 ms on Ubuntu (WSL 2): 1.09×–1.12× matched Rust without
release overflow checks (108.9 ms / 80.5 ms), and 12%–15% faster than
matched Rust with `overflow-checks = true` (134.7 ms / 106.2 ms), while
retaining overflow, bounds, call-depth and allocation checks. Stock uutils
Rust (`-O3` with runtime AVX2/SSE2 SIMD dispatch) runs in 44.0 ms / 17.3 ms.

The tests compare the native executable with `accord run` and Node on
the [`wc` cases](../conformance/README.md#wc). They also compare function
results and machine states with the interpreter. Public functions and
machines sampled in Node share the same generated inputs with native code.
The native test skips inputs outside preconditions or invariants and runs
that exceed the interpreter's limits. It checks private functions too.
Calls with effects on standard streams run separately with identical input
and must agree on output and errors. File and environment effects are
exercised through whole programs. On Linux, AddressSanitizer checks the
executable cases in `conformance/native` for memory errors.

The executable rests on Accord's IR generator, clang, and the native runtime,
a Rust library built with `panic = "abort"` that `accord` carries inside
it and links into each executable. `accord run` gives the interpreter the
same library's functions, so both decode arguments, write, read the
environment, open files, use databases and read input in chunks with one implementation;
a `fold`'s loop is compiled code that asks the runtime for each chunk. `conformance/run`'s programs run
through both and must give the same exit code, output and errors. When the runtime stops, it writes why to
standard error and exits 4.
