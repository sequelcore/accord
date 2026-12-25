# What a whole application proves

**Accord proves the program's decisions. It does not prove the HTTP server,
SQLite, operating system, or browser.**

This page draws that line through one application, the file counter. You
choose a file in a page, a service counts it as `wc` does, and the counts are
still there after a restart. **It is experimental, an example rather than a
product.**

## The parts

| Part | Written in | Does |
| --- | --- | --- |
| [Page](../client/app.js) | JavaScript, around two verified [machines](client.md#the-machines) | Submits a file and shows the results |
| [Gateway](../client/server.mjs) | JavaScript | Serves the page, passes each file on to the service and reads the saved results |
| [Service](../conformance/programs/file-counter-service/main.accord) | Accord | Counts a body and stores the counts under the job's key |
| [Server](serve.md) | Rust, or JavaScript for Node | Reads requests, calls the service's `handle` and shuts down |
| [Database](database.md) | SQLite, in C | Keeps the rows |

To run it, start the service and give the gateway the port it prints. Node.js
24.16 or newer runs the gateway:

```sh
accord serve conformance/programs/file-counter-service --db jobs.db
node client/server.mjs --service-port <port> --db jobs.db
```

## Proved, tested or trusted

**Proved** holds for every input, given what is trusted. **Tested** holds for
the cases a test ran. **Trusted** is relied on and not checked here.

| Claim | Standing | Evidence |
| --- | --- | --- |
| Counting never overflows, and lines, words and characters never exceed the bytes read | Proved | [The service](../conformance/programs/file-counter-service/main.accord)'s `Reading` machine, checked with [its expected outcomes](../crates/accord/tests/conformance.rs) |
| `handle` meets the `requires` of all it calls, its recursion ends, and every error the database can give has an answer | Proved | The same program |
| The page's phases, buttons and selection follow their rules, and a late answer changes nothing | Proved | [The page's machines](../conformance/programs/file-counter-ui/main.accord) and [a planted fault](../conformance/cases/file-counter-ui-stale-fault.accord) |
| The counts are the ones `wc` gives | Tested | Files that are empty, plain, binary and over 64 KiB, in [`integrated.rs`](../crates/accord/tests/integrated.rs) |
| The interpreter, Node and native code behave alike | Tested | Every test in [`integrated.rs`](../crates/accord/tests/integrated.rs) and [`e2e.test.mjs`](../client/e2e.test.mjs) runs on all three |
| Results outlive a restart of the service and a reload of the page | Tested | Both files |
| A client lost during its upload stores nothing | Tested | [`integrated.rs`](../crates/accord/tests/integrated.rs) |
| An answer lost after the commit, then retried, leaves one row | Tested | Both files |
| A key sent again with other counts or another name is refused, and its row is kept | Tested | [`integrated.rs`](../crates/accord/tests/integrated.rs) |
| A failed transaction stores nothing, and the next job succeeds | Tested | Both files |
| A shutdown finishes the job under way, refuses those waiting and closes the database | Tested | Both files |
| Jobs of every kind leave no handle open | Tested | [`integrated.rs`](../crates/accord/tests/integrated.rs), on Windows and Linux |
| The HTTP servers, the gateway and the script around the page's machines | Trusted | Tested in [`network.rs`](../crates/accord/tests/network.rs), [`service.rs`](../crates/accord/tests/service.rs) and [`client.test.mjs`](../client/client.test.mjs) |
| SQLite, its transactions and what the SQL text means | Trusted | Exercised in [`database.rs`](../crates/accord/tests/database.rs) |
| Accord's checker, interpreter and code generators, Z3, cvc5, clang, Node, the browser, the operating system and the disk | Trusted | [Verification architecture](design/architecture.md) |

The tests inject each fault from outside: a closed connection, a proxy that
drops an answer, a trigger that another program adds to the file. The service
has no test mode.

## One row for each job

A client can't tell an answer that was lost from a job that never ran. So the
page gives each job a random key and keeps it when the job fails. Submitting
again sends the same key.

`job_key` is `UNIQUE` in the table. The service inserts the row first, and when
SQLite answers `Duplicate`, it reads the stored row:

- **Same file name and counts:** it answers with that row, and its `id`.
- **Anything else:** it answers `400`, and the row stays as it was.

The service stores counts, not contents. Under one key, two files with the same
name and the same counts are taken for one, even when their bytes differ.

Choosing a file or cancelling ends the key. A job submitted after that is a new
one, though the cancelled job may have been saved.

## What proofs do not guarantee

- **That one key gives one row.** `UNIQUE` is text inside a SQL literal, which
  Accord doesn't interpret. The rule rests on SQLite, and is tested.
- **That the counts equal `wc`'s.** The contracts bound the counts. No contract
  states what `wc` is.
- **That `handle` answers as this page says.** It has no `ensures`. The proofs
  show that it can't go wrong in the ways listed above, not that it stores the
  right row.
- **That committed data survives a power cut.** `synchronous = FULL` asks for
  it. The disk and the operating system must keep their word, and no test cuts
  the power.
- **That an answer arrives, or arrives in time.** Nothing is proved about time,
  memory, load or fairness.
- **That the compiled code does what the source says.** The three executors are
  [compared by tests](native.md), not proved equal.
- **That the application is secure.** The checks of `Host` and `Origin` keep
  other web pages out. Any program on the machine can send a job or change the
  file.
- **That stored rows are true.** Another program can write to the database. The
  service checks a row's types and counts only when its key is sent again.

## Versions

| Component | Version | Where it is set |
| --- | --- | --- |
| Rust | 1.93.1 | [`rust-toolchain.toml`](../rust-toolchain.toml) |
| Z3 and cvc5 | 5.4.1 and 1.5.0 | [`install-solvers.sh`](../scripts/install-solvers.sh) |
| SQLite in `accord serve` and native code | 3.55.0, from `libsqlite3-sys` 0.41.0 | [`Cargo.lock`](../Cargo.lock) |
| Node.js | 24.16 or newer; CI uses the latest 24 | [`ci.yml`](../.github/workflows/ci.yml) |
| SQLite in Node | The one that Node release carries | Not pinned |
| clang | LLVM 20 to 23 | [Native code](native.md#clang) |
| Playwright | 1.66.0 | [`package-lock.json`](../site/wasm/package-lock.json) |
| Browser | An installed Chrome or Edge | Not pinned |

## Test it

Set the [solver variables](../README.md#get-started), then:

```sh
cargo test --locked --test integrated
npm ci --prefix site/wasm
node --test client/e2e.test.mjs
```

The second suite needs `accord` built first, and an installed Edge or Chrome.
Without a supported clang, both leave native code out, except in CI, where that
fails.
