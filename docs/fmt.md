# Formatting: `accord fmt`

**Status:** unstable until Accord's first release. The layout may change.

```text
accord fmt <file or folder>... [--check]
accord fmt - [--check]
```

`accord fmt` rewrites Accord files in one canonical style. With `--check`, it
writes nothing and reports whether any file would change. With `-`, it reads
a program from stdin and writes the formatted program to stdout.

## Style

There is nothing to configure.

- Indentation is four spaces.
- Lines break to stay within 100 columns. This is a soft width: a name or a
  text literal wider than that is not split.
- The `=>` arrows of a `decide` or `match` table are aligned. If aligning
  them would exceed the width, the whole table is left unaligned.
- A list, call or record split over several lines ends with a trailing comma.
- The `{` that opens the body of a `fn` or `spec fn` is on its own line.
- A `capability` and a `provider` put each operation on its own lines. A
  `bundle` stays on one line when it fits.
- Each file keeps its LF or CRLF line endings and ends with one newline.

[Syntax](syntax.md#a-complete-example) has a complete program.

## Files and folders

With no file or folder, `fmt` formats `.` when the current folder holds an
[`accord.toml`](packages.md#accordtoml).

A folder is searched with its subfolders for `.accord` files. Hidden folders,
`target`, `node_modules` and symlinks met during the search are skipped. This
differs from [`accord check`](packages.md), where a folder is one package.

A file that is already formatted is not rewritten. A changed file is replaced
atomically and keeps its permissions. A symlink named on the command line
stays a symlink: the file it points to is rewritten.

A file with a syntax error is reported on stderr and left as it is, and the
other files are still formatted. A file that parses but fails type or proof
checks is formatted: `fmt` runs no solver and reads no `accord.toml`.

## Exit code

| Code | Meaning |
| --- | --- |
| 0 | Every file is formatted |
| 1 | `--check` found a file that isn't formatted |
| 2 | A usage error |
| 3 | No `.accord` file was found |
| 4 | A file couldn't be parsed, read or written; this takes priority over 1 |
| 101 | A compiler fault: the check before writing failed, and nothing was written |

## Proofs and hashes

Formatting changes no definition's `hash`, so proofs in the
[ledger](receipt.md#cache-and-freshness) are still reused. A definition's
[`review_hash`](receipt-json.md) can change, because it records the text and
line numbers of what a reviewer read. Compare a saved review packet again
after formatting.

Before writing, `fmt` checks that its output parses, has the same tokens as
the input apart from the trailing commas the layout adds or removes, and has
the same comments in the same order. If a check fails, it writes nothing.
