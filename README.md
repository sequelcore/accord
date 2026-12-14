<img src="site/accord.svg" width="56" height="56" alt="">

# Accord

A programming language whose compiler proves what the code promises.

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

[Write a contract](docs/learn.md) · [Syntax reference](docs/syntax.md) ·
[How verification works](docs/concepts.md)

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

### Local documentation and playground

With the debug build and solver settings above, run these commands from
the repository root using Node.js 24.2 or later and npm.

```sh
npm ci --prefix site
npm start --prefix site
```

Open the [docs](http://127.0.0.1:4173/docs) or the
[playground](http://127.0.0.1:4173/playground).

Keep the server local and use code you trust. The playground runs
`accord check` as you edit one file (up to 16 KiB, 60 seconds per check).
It runs examples and leaves `main` untouched. **Copy link** includes the
source in the URL. Recipients need a local site and must select **Check**
to verify shared code.

## Commands

- [Check a program](docs/receipt.md) with `accord check <file or folder>`.
  Read what the compiler proved and what remains unproved.
- [Run a program](docs/run.md) with `accord run <file or folder>`.
  The interpreter runs `main` once every obligation is proved and every example passes.
- [Build TypeScript modules](docs/typescript.md) with
  `accord build <file or folder> --out <folder>`. Add `--target native`
  to [build an executable](docs/native.md) for a program with a `main`.
- [Compare contracts](docs/diff.md) to see what changed between revisions.

See the [roadmap](ROADMAP.md) for progress and planned work.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. Unless you state otherwise, any contribution you submit for
inclusion in this work, as defined in the Apache-2.0 license, is dual
licensed as above, without any additional terms or conditions.
