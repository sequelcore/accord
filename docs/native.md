# Native code

**Status: unstable until the first release, and partial: stage 14a
([#139](https://github.com/sequelcore/accord/issues/139)) builds it up.**

```
accord build <file or folder> --target native --out <folder>
```

`accord build --target native` checks a program as `accord build` does, and
writes it as an executable that runs its `main`, as `accord run` does. So
far it builds a `main` that returns a constant:

```accord
fn main(args: List<Text>) -> i32
{
    0
}
```

`--target` takes `typescript`, the default ([TypeScript output](typescript.md)),
or `native`. `--target` and `--out` come once each, in either order.

## What it writes

In `--out`, named after the Accord file (`main.accord` gives `main`) or the
folder, it writes and lists on standard output, one path per line:

| File | What it is |
| --- | --- |
| `main` (`main.exe` on Windows) | The executable |
| `main.ll` | The LLVM IR it was compiled from, kept so it can be read and compiled by hand |
| `main.receipt.json` | The check's [receipt](receipt.md), with a `native` record: clang's version, and that the executable is tested, not proved |

The executable exits with `main`'s result. A result outside 0 to 255 isn't
an exit code: it says so on standard error, after the program's name, in
`accord run`'s words, and exits 4.

## When it writes

It writes only when every obligation is proved and every example passes,
and only a program native code can build; otherwise it writes nothing.

| Code | Meaning |
| --- | --- |
| 0 | The executable, its IR and its receipt written; each path printed on stdout |
| 1 | An obligation refuted or an example failed; nothing written |
| 3 | An obligation undecided or unsupported; nothing written |
| 2 | Usage error, an unknown `--target` included |
| 4 | Source rejected, input or output unreadable, solvers unavailable (ACC0009), clang unavailable or outside the supported LLVM versions (ACC0017), a construct native code doesn't build yet (ACC0018), or clang failing on the IR, which is kept |

## clang

Native code is compiled and linked by clang, named by `ACCORD_CLANG` or
found on the `PATH` as `clang`, for LLVM 20 to 22: the versions Accord is
tested with. LLVM's textual IR has no compatibility promise between
versions, so a clang outside them is refused, as is Apple's clang, whose
version doesn't name an LLVM release; on macOS, use Homebrew's
(`$(brew --prefix llvm@20)/bin/clang`). On Windows clang links with the
Visual Studio linker and C runtime.

## What it trusts

The IR relies on no proof: it holds no flag or metadata that assumes one
(`nsw`, `nuw`, `!range`, an unreachable default), so a wrong proof can't
become undefined behavior ([native code
constraints](design/native-code-constraints.md), condition 6). It is not
proved equivalent to the program: Accord's tests build each program in
`conformance/native` and compare the executable with `accord run`. The
executable rests on Accord's IR generator, clang, and the native runtime,
a Rust library built with `panic = "abort"` that `accord` carries inside
it and links into each executable. When the runtime stops, it writes why to
standard error and exits 4.
