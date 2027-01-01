# Editor support: `accord lsp`

**Status:** unstable until Accord's first release. Behavior may change.

```text
accord lsp
```

`accord lsp` is a language server. An editor starts it and talks to it over
standard input and output, using JSON-RPC 2.0 and version 3.17 of the
Language Server Protocol. It takes no flags.

| End of session | Exit code |
| --- | --- |
| `shutdown`, then `exit` | 0 |
| Standard input closes | 0 |
| `exit` without `shutdown` | 1 |
| Any extra argument | 2 |

## Diagnostics

Syntax, names, types and effects are checked on every edit. These checks need
no solver.

Saving a file runs the proofs, with counterexamples. They share the
[user's proof cache](receipt.md#cache-and-freshness) with
[`accord check`](receipt.md), so a proof made by one is reused by the other.
[Mutation testing](checking.md) is left to `accord check`.

The editor claims only what was checked:

| Result | Shown as |
| --- | --- |
| A refuted obligation or a failed example | An error, with the counterexample inline |
| An undecided, unsupported or open case | A warning |
| A failure found before the latest edit | The same message, prefixed `Outdated:` |

After an edit, hover does not say `verified` until the code is checked again.

## Editing and navigation

- **Formatting** follows [`accord fmt`](fmt.md). A file with a syntax error
  gets no edits.
- **Document symbols** list a file's declarations, including the members of
  each [`machine`](machines.md).
- **Hover** shows a declaration's signature, effects, `intent`, contracts and
  proof standing.
- **Go to definition** and **find references** work across files and
  [packages](packages.md). The standard library `std` has hover only, since
  its source is not a file on disk.
- **Completion** offers names and keywords.
- [Capabilities, providers and bundles](effects.md#capabilities-and-providers)
  have diagnostics and formatting. They have no symbols, hover or definition
  yet.

## Files and folders

An open buffer is read instead of its file on disk, saved or not. This
includes `accord.toml` and new files that have never been saved.

When an `accord.toml` or a dependency's file changes outside the editor, the
editor reports it with `workspace/didChangeWatchedFiles`, and the server
refreshes the open files that import it.

A folder with an [`accord.toml`](packages.md#accordtoml) is loaded as a
package with its dependencies. A folder without one is loaded as one package,
unless two of its files declare the same top-level name. The server then
checks the open file on its own and shows a notice.

## Solvers

Proofs need Z3 and cvc5. The server finds them as `accord check` does: from
`ACCORD_Z3` and `ACCORD_CVC5`, or as `z3` and `cvc5` on the `PATH`. Set them
in the environment the editor starts in; [the README](../README.md) covers
installing them.

Without the solvers, diagnostics on edit and navigation still work. The
server warns once and claims no proofs.

## Editor setup

Each example expects `accord` on the `PATH`.

### Neovim

Neovim 0.11 or later, in `init.lua`:

```lua
vim.filetype.add({ extension = { accord = "accord" } })
vim.lsp.config("accord", {
  cmd = { "accord", "lsp" },
  filetypes = { "accord" },
  root_markers = { "accord.toml", ".git" },
})
vim.lsp.enable("accord")
```

### Helix

In `languages.toml`:

```toml
[language-server.accord]
command = "accord"
args = ["lsp"]

[[language]]
name = "accord"
scope = "source.accord"
file-types = ["accord"]
roots = ["accord.toml"]
language-servers = ["accord"]
```

### VS Code

VS Code has no setting that starts a language server, and Accord publishes no
extension. A small local extension with the `vscode-languageclient` package
does it. In its `package.json`:

```json
{
  "name": "accord-local",
  "version": "0.0.1",
  "engines": { "vscode": "^1.100.0" },
  "main": "./extension.js",
  "contributes": {
    "languages": [{ "id": "accord", "extensions": [".accord"] }]
  },
  "dependencies": { "vscode-languageclient": "^9.0.1" }
}
```

And in `extension.js`:

```js
const { LanguageClient } = require('vscode-languageclient/node')

let client

exports.activate = () => {
  client = new LanguageClient('accord', 'Accord',
    { command: 'accord', args: ['lsp'] },
    { documentSelector: [{ scheme: 'file', language: 'accord' }] })
  return client.start()
}

exports.deactivate = () => client?.stop()
```
