# Files and packages

## Files and folders

- A file is a program on its own.
- A folder is one package: every `.accord` file directly in it sees every
  other's declarations, and a name declared in two of them is an error. A
  subfolder is a package of its own.
- `accord check <file>` checks the file alone. A file that uses a
  declaration from its folder is checked through its folder.
- `accord check <folder>` checks the folder's package with every package it
  imports. Use [`--verbose`](receipt.md) to see each definition with its file.
- In a folder that holds an `accord.toml`, a command that takes a file or
  folder uses `.` when none is given.

## `accord.toml`

`accord init` creates the `accord.toml` of a new package.

A package has an `accord.toml` when it imports a package other than `std` or another
package imports it. The file names the package and lists the packages it
imports, each with its folder relative to the folder that holds the
`accord.toml`:

```toml
[package]
name = "main"

[dependencies]
review = { path = "../review" }
```

- A package's name is lowercase letters, digits and `_`, starting with a
  letter. The name `std` is reserved for the standard library.
- A dependency is listed under the name its own `accord.toml` gives it.
- Anything else in an `accord.toml` is an error.
- A dependency's path is relative and reads the same on every system: an
  absolute path or a backslash is an error, and each folder is spelled in its
  exact case, even where the file system ignores case.
- A package that several packages import from one folder is loaded and checked
  once. In a diamond, where `left` and `right` both import `shared`, there is
  one `shared`. Two folders that hold packages of one name are an error,
  however they are reached.
- Dependencies are local folders. Remote and Git dependencies, and a lockfile,
  are deferred until a target needs them.

## `import`

`import std` reaches the standard library bundled with Accord. It needs
no manifest entry. Accord checks its source with the importing program
and writes its TypeScript modules under `std/`.

- `std.Maybe<V>` holds `Absent` or `Present(value: V)`.
  `std.find(m: counts, k: key)` returns a `Maybe` for a map lookup.
- `std.get_or(m: counts, k: key, fallback: 0)` supplies a default for
  a missing key. `std.or_else(maybe: found, fallback: 0)` supplies one
  for an absent value.
- `std.Result<T, E>` holds `Ok(value: T)` or `Err(error: E)`.

This excerpt uses the `review` dependency declared above.

```accord excerpt
import review

fn label(arm: review.Arm) -> Text
{
    review.name(arm)
}
```

- `import name` lines begin a file. They reach a listed package's `pub`
  declarations as `name.declaration`: a function `review.name(arm)`, a type
  `review.Arm`, a variant `review.Arm.Code`, a record `review.Pair { … }`. A
  variant is still written bare where its type is known.
- Only a `pub` declaration is reached from another package. A `pub`
  declaration names only types other packages can name too: a `pub`
  function's parameters and result, a `pub` record's fields and a `pub`
  enum's variants' fields name no type that isn't `pub`. Nor does a `pub`
  capability's operation, a `pub` provider's capability or state, or a `pub`
  bundle's choice name anything that isn't.
- An importer knows a `pub fn` by its contract and a `pub spec fn` by its
  body, as a caller in the same package does. Changing a `pub spec fn`'s
  body can break an importer's proof.
- A dependency's name is written only as `name.declaration`, and only in a
  file that imports it. It names no value, field or declaration in its
  package.
- A package imports only what its own `accord.toml` lists. Packages that
  import each other are an error, and so are two folders that hold packages
  of one name.
- A runtime declaration belongs to the program's root package: an imported
  package declares none. A
  [capability, provider or bundle](effects.md#capabilities-and-providers)
  can be in any package, but only the root package has a `bind`.
- Checking a package checks every package it imports, in one receipt. An
  imported declaration is named after its package, as `review.name`, and
  its file is named after its package, as `review/review.accord`.
