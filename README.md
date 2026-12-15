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

[Try it in your browser](https://accord.sequel.com.mx/playground) ·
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

The playground opens an HTTP retry policy. Nine examples pass, but Accord
finds a response with status 600 that breaks the contract. Select **Show in code**
to find the upper bound, then edit it or select **Apply fix** to change it to 599.

For any program, the playground summarizes the checker’s receipt and shows
the first failure or unresolved check with the available inputs or steps.
**Proof details** lists the individual checks and the full JSON receipt.
When a Boolean function’s single-line body mirrors a failed implication
except for one integer bound on an input, the playground can suggest the
contract’s bound if the counterexample distinguishes the two comparisons.
It offers nothing when another `ensures` clause states something different
about that input. Applying
the suggestion edits only the number and triggers a fresh check. Review
the contract itself before relying on the result.

Choose a guided example or **New program** for a blank editor. Switching
programs keeps each edit in memory until you reload or leave the page.
**Reset** restores the selected program. **Check** verifies contracts and
runs examples. To execute `main`, use [accord run](docs/run.md).

Keep the server local and use code you trust. The playground runs
`accord check` as you edit one file (up to 16 KiB, 60 seconds per check).
It runs examples and leaves `main` untouched. **Copy link** includes the
source in the URL. Recipients need a local site and must select **Check**
to verify shared code.

Hover over a keyword such as `ensures` or a built-in type to see a short
explanation and a link to the syntax reference. On a touch screen, tap the
word. With a keyboard, put the cursor on it and press **F1**. **Escape**
dismisses the explanation.

### Experimental browser verification

To check a file entirely in the browser, run these commands from the repository
root with rustup, Node.js 24.2 or later and Docker running Linux containers.
The first build compiles cvc5 from source and can take a long time. Keep
Docker's build cache to reuse it when rebuilding Accord.

```sh
rustup target add wasm32-unknown-unknown
npm ci --prefix site
npm ci --prefix site/wasm
npm run build --prefix site/wasm
npm start --prefix site -- --wasm
```

Open the [browser playground](http://127.0.0.1:4174/playground) in Chromium.
The local site serves the checker and two compressed solvers (about 16 MB
together). The editor sends no program to the server. The checker still runs
examples and requires both solvers for a proof. If browser verification is
unavailable, the check stops. Rebuild after changing the compiler.

In browser mode, try the same gestures on a function name in a declaration,
call or example. The editor shows its declared signature, the author's
`intent` if present and a link to the definition. This lookup parses the
current file locally without running the solvers. It skips ambiguous names
and files that do not parse. If the current check refutes a postcondition
with a counterexample, the function's help also shows the failing inputs.
The author's description is never proof.

This builds Accord's checker for [Rust's WebAssembly target](https://github.com/rust-lang/rust/blob/1.93.1/src/doc/rustc/src/platform-support/wasm32-unknown-unknown.md).
It does not compile Accord programs to WebAssembly.
[Z3 5.4.1](https://github.com/Z3Prover/z3/blob/z3-5.4.1/src/api/js/README.md)
uses shared memory, so the server supplies the
[cross-origin isolation headers](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/SharedArrayBuffer#security_requirements).
The [cvc5 1.4.2 build script](https://github.com/cvc5/cvc5/blob/cvc5-1.4.2/configure.sh)
targets the page for its standard browser build. Accord builds the same
source for a dedicated worker using [Emscripten modules](https://emscripten.org/docs/compiling/Modularized-Output.html).
The checker and both solvers run in separate workers so edits can cancel a
slow check. Each check has a 60-second deadline including initial downloads.
Keep this experimental server local and use trusted inputs.

To compare browser results with native receipts, first build the debug binary
and set the solver variables as described above. Set `ACCORD_BROWSER` to
the path of a Chromium executable and run `npm test --prefix site/wasm`.

### Static preview

After the browser build, run `npm run export --prefix site/wasm` with
`ACCORD_BROWSER` set as above. The command prints a fresh directory under
`target/` containing the pages, browser assets and a Cloudflare
[`_headers` file](https://developers.cloudflare.com/workers/static-assets/headers/).
It uses Chromium to hash the editor stylesheet and checks that showing
diagnostics leaves it unchanged. Regenerate the entire directory after edits.

Serve only that directory at the site root with a local preview that applies
`_headers`, resolves extensionless HTML paths and serves the two `.gz` files
as raw gzip data. The browser decompresses them itself. Opening the HTML
directly skips the isolation headers that verification requires.

The static export links to **Licenses and solver source** at `/licenses`.
It includes notices for Accord, the examples, editor, fonts, Rust libraries
and solvers. Install the pinned toolchain's standard library notices with
`rustup component add rust-docs` if using a minimal toolchain.
The [cvc5 build](site/wasm/cvc5.Dockerfile) packages source and link inputs
for the worker, including GMP, MPFR and LibPoly. Export checks the files
against the worker build. If the distribution files are missing or stale,
rerun the browser build without `--cached-cvc5`. Keep the license page and
all its downloads together with the exported site. They are separate from
the files loaded when checking a program.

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
