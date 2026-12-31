<img src="site/accord.svg" width="56" height="56" alt="">

# Accord

A programming language where each function states what it guarantees, and the
checker shows any input that breaks it.

```accord
fn successor(n: i32) -> i32
    requires n < 100
    ensures result == n + 1
{
    n + 1
}

example successor(n: 4) == 5
```

The example checks that `4` becomes `5`. Accord proves that for **every**
`i32` below 100, the function adds one without overflowing. You decide
whether that contract captures your intent.

[Try it in your browser](https://accord.sequel.com.mx/playground) ·
[Why Accord?](docs/why.md) · [Write a contract](docs/learn.md) ·
[Syntax reference](docs/syntax.md) ·
[Concepts](docs/concepts.md) · [How a check works](docs/checking.md)

## Get started

Accord has no published release yet. With Rust installed through rustup,
run these commands from the repository root in Bash (Git Bash on Windows).

```sh
cargo build --locked --bin accord
export PATH="$PWD/target/debug:$PATH"
bash scripts/install-solvers.sh "$PWD/target/solvers"
```

Export `ACCORD_Z3` and `ACCORD_CVC5` using the paths the script prints.
Then [break the contract above](docs/receipt.md#break-a-contract) or
[run your first program](docs/run.md#count-seats).

To run the documentation and playground locally, check programs entirely
in the browser, or export the static site, see
[the site README](site/README.md).

## Commands

- [Start a package](docs/packages.md#accordtoml) with `accord init`.
- [Check a program](docs/receipt.md) with `accord check <file or folder>`.
  Read what the compiler proved and what remains unproved.
- [Run a program](docs/run.md) with `accord run <file or folder>`.
  The interpreter runs `main` once every obligation is proved and every example passes.
- [Build TypeScript modules](docs/typescript.md) with
  `accord build <file or folder> --out <folder>`. Add `--target native`
  to [build an executable](docs/native.md) for a program with a `main`, or
  `--target c` to [build a C library](docs/native.md#build-a-c-library) with
  Python and Rust bindings.
- [Compare contracts](docs/diff.md) to see what changed between revisions.
- [Format code](docs/fmt.md) with `accord fmt <file or folder>`. Add `--check`
  to find unformatted files without writing them.
- [Use it in your editor](docs/lsp.md) with `accord lsp`, a language server
  for diagnostics, proofs on save, hover and navigation.

To report a vulnerability, follow the [security policy](SECURITY.md).
See the [roadmap](ROADMAP.md) for progress and planned work. The
[verification architecture](docs/design/architecture.md) shows how the CLI
and browser share one checker.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. Unless you state otherwise, any contribution you submit for
inclusion in this work, as defined in the Apache-2.0 license, is dual
licensed as above, without any additional terms or conditions.
