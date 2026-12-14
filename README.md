# Accord

A programming language whose compiler proves what the code promises.

Write what a function must do alongside its implementation. Accord checks
the implementation against that specification. You decide whether the
specification captures your intent.

```accord
fn successor(n: i32) -> i32
    requires n < 100
    ensures result == n + 1
{
    n + 1
}

example successor(n: 4) == 5
```

The example checks one input. The contract promises that for every
`i32` below 100, the result is exactly one greater than the input.
See [how an example can pass while a proof remains incomplete](docs/receipt.md#when-an-example-passes-but-the-proof-is-incomplete).

## Get started

Accord is under development. No version has been released. From a checkout
with Rust installed through rustup, run these commands in Bash (Git Bash
on Windows).

```sh
cargo build --locked --bin accord
export PATH="$PWD/target/debug:$PATH"
bash scripts/install-solvers.sh "$PWD/target/solvers"
```

Export `ACCORD_Z3` and `ACCORD_CVC5` using the paths the script prints.
Then [run your first program](docs/run.md#count-seats).

## Check, run and build

- [Check a program](docs/receipt.md) with `accord check <file or folder>`.
  Read what the compiler proved and what remains unproved.
- [Run a program](docs/run.md) with `accord run <file or folder>`.
  The interpreter runs `main` once every obligation is proved and every example passes.
- [Build TypeScript modules](docs/typescript.md) with
  `accord build <file or folder> --out <folder>`. Add `--target native`
  to [build an executable](docs/native.md) for a program with a `main`.

## Reference

The [syntax reference](docs/design/syntax.md) covers the language rules.
[Concepts](docs/concepts.md) explains intent, specifications and evidence.
[Compare contracts](docs/diff.md) to see what changed between revisions.

See the [roadmap](ROADMAP.md) for progress and planned work.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. Unless you state otherwise, any contribution you submit for
inclusion in this work, as defined in the Apache-2.0 license, is dual
licensed as above, without any additional terms or conditions.
