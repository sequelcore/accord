# Serve requests

**Status: experimental and unstable until the first release.** One program
answers HTTP requests from this machine until it is told to stop. There is no
way yet to be reached from another machine.

```
accord serve <file or folder> [--port <port>] [--db <path>] [--max-active <n>] [--max-queue <n>]
    [--shutdown-grace <ms>] [--max-body <bytes>] [--deadline <ms>] [--shutdown-on-stdin-eof]
accord serve <file or folder> --once [--port <port>] [--db <path>] [--max-body <bytes>] [--deadline <ms>]
```

`accord serve` checks a program as [`accord run`](run.md) does. Once every
obligation is proved and every example passes, it listens on `127.0.0.1`,
and hands the body of each request to the program's `handle`. With `--once`
it takes one connection, then ends.

## Write a handler

```accord
runtime type Chunks

/// The answer to a request.
enum Reply { Answered(text: Text), Refused(reason: Text) }

machine Size {
    state {
        bytes: i64,
    }

    init empty() {
        next { bytes: 0 }
    }

    event take(chunk: Bytes)
        requires bytes + length(chunk) <= 9007199254740991
    {
        next { bytes: bytes + length(chunk) }
    }

    invariant counted: 0 <= bytes
}

/// How many bytes the request's body holds.
fn handle(body: Chunks) -> Reply / { input }
{
    match fold chunk in body from Size.empty(): take(chunk: chunk) {
        | Ended(s)                               => Answered(text: decimal(s.bytes) + "\n")
        | Interrupted(state: _, message: reason) => Refused(reason: reason)
    }
}
```

Save it as `size.accord` and serve it:

```
$ accord serve size.accord
listening on 127.0.0.1:53187
```

In another terminal, send it a file at the address it printed:

```
$ curl --data-binary @notes.txt -H "Content-Type: application/octet-stream" http://127.0.0.1:53187/
1204
```

For a file of 1 MiB or more, add `-H "Expect:"`: curl would otherwise ask to
continue before it sends the body, which [no request here may](#what-it-admits).
Press Ctrl+C to [stop the server](#shutdown).

The program is `fn handle(body: Chunks) -> Reply / { input }`, `pub` or not:

- `body` is the request's body, read by a [`fold`](effects.md#reading-input-with-fold)
  as any `Chunks` is, at most 64 KiB at a time.
- `Reply` is declared as above. `Answered` is a `200 OK` with `text` as its
  body, and `Refused` a `400 Bad Request` with `reason`.
- Its one effect is [`input`](effects.md#effects): it reads the body and
  touches nothing else. Any other effect is refused, except in a handler that
  [stores its results](#store-results).
- It has no `requires`, since a client can send anything.
- A body that stops short makes the `fold` give `Interrupted`, with
  `Connection closed early` when the client closed before sending every
  byte, or `Timed out` when the deadline passed.

[`conformance/programs/serve-wc`](../conformance/programs/serve-wc) is a
larger handler: it counts a body as `wc` counts a file.
[`conformance/programs/serve-items`](../conformance/programs/serve-items)
counts a body's lines, and stops on one that isn't UTF-8.

## Store results

A handler can also take a [`Database`](database.md), after the body, and the
values of request headers, before it:

```accord excerpt
pub fn handle(job_key: Text, filename: Text, body: Chunks, db: Database) -> Reply / { input, database_read, database_write }
```

Name the database's file with `--db`:

```
$ accord serve conformance/programs/file-counter-service --db jobs.db --port 8080
listening on 127.0.0.1:8080
$ curl --data-binary @notes.txt -H "Content-Type: application/octet-stream" \
    -H "X-Accord-Job-Key: 7f3a" -H "X-Accord-Filename: notes.txt" http://127.0.0.1:8080/
1	42	230	1204	1204	78	notes.txt
```

- **The database.** The server opens the file before it listens, makes it when
  there is none, and closes it when it stops. `handle` calls
  [`apply`](database.md#write-with-apply) and
  [`select`](database.md#read-with-select) on it, and opens none itself.
  `--db` is required when `handle` takes a `Database`, and a usage error when
  it doesn't.
- **The headers.** Each `Text` parameter is read from the header `X-Accord-`
  and its name, with `-` for each `_`: `job_key` from `X-Accord-Job-Key`. Its
  name is in `snake_case`, with ASCII letters and digits. Only a handler that
  takes a `Database` can have them.
- **Their values.** Each is UTF-8 with percent-encoding, as
  `encodeURIComponent` in JavaScript writes it: `caf%C3%A9.txt` is `café.txt`.
  Any other character stands for itself, `+` included. A header that is
  missing, repeated or malformed gives a `400`, and `handle` doesn't run. An
  empty value is a value, so refuse it in `handle` if you must.
- **Lost answers.** A client whose connection breaks can't tell whether its job
  was stored. Take a key the client chooses, make it `UNIQUE`, and answer a
  repeat with the stored row.

[`conformance/programs/file-counter-service`](../conformance/programs/file-counter-service)
does all of this. It answers with the row's id, lines, words, bytes,
characters, longest line and file name, with a tab between them.
[What a whole application proves](application.md) follows it from a browser to
the disk.

## Limits

| Flag | Default | Meaning |
| --- | --- | --- |
| `--port <port>` | 0 | The port to listen on, at most 65535. With 0 the system picks one |
| `--db <path>` | none | The file of the database `handle` takes. [Required](#store-results) when it takes one, refused when it doesn't |
| `--max-active <n>` | 4 | How many requests are handled at once, at least 1 |
| `--max-queue <n>` | 16 | How many more connections wait for their turn. With 0 none does |
| `--shutdown-grace <ms>` | 5000 | How long the requests under way may take to end once the server is told to stop, at least 1 |
| `--max-body <bytes>` | 16777216 (16 MiB) | The longest body admitted |
| `--deadline <ms>` | 30000 (30 seconds) | How long the whole request may take, from its connection to the last byte of its answer, at least 1 |
| `--shutdown-on-stdin-eof` | off | Stop when standard input ends, as well as on a signal |
| `--once` | off | Take one connection, then end. It can't be combined with `--max-active`, `--max-queue`, `--shutdown-grace` or `--shutdown-on-stdin-eof` |

Each flag comes at most once, in any order, with any number in decimal
digits. The deadline covers the time a request waits for its turn and the time
`handle` takes. Bytes that keep arriving don't extend it, and a connection
that passes it is closed with no answer. The deadline doesn't stop a `handle`
that is computing, only its next read and its answer.

## Many requests at once

Requests are taken in the order their connections are made, and share nothing:
each gets the answer it would get alone. A connection holds its place among
the active ones from its turn until it closes, even while its client is slow
to send, until its deadline.

**When there is no room.** With `--max-active` requests under way and
`--max-queue` waiting, any other connection is answered at once, whatever it
sends:

```
HTTP/1.1 503 Service Unavailable
Connection: close
Content-Type: text/plain; charset=utf-8
Content-Length: 19

Service Unavailable
```

`handle` never ran, so the client can safely send the request again later. In
a flood, connections beyond those the server can answer are closed with no
answer.

**When `handle` stops.** A run stops where [`accord run`](run.md) would, as
when a line `items` gives isn't UTF-8 or a chunk breaks its event's
`requires`. That request alone is answered `500 Internal Server Error`, with
`Internal Server Error` as its body. Standard error says why, and the client is
never told. The other requests, and later ones, are served as before.

A stop is a fault to fix, not a way to refuse input: give `Refused` for a body
`handle` won't take.

## Shutdown

These tell the server to stop:

- `SIGINT`, which Ctrl+C sends, or `SIGTERM`, on Linux and macOS;
- Ctrl+C on Windows. `accord serve` and native code also stop on Ctrl+Break,
  and when the console closes or the system shuts down;
- the end of standard input, with `--shutdown-on-stdin-eof`. A program that
  starts the server can close its side of a pipe, which works alike on every
  system, and happens by itself when that program ends.

The server then:

1. takes no more requests;
2. answers the connections still waiting for their turn with a `503`;
3. lets the requests under way end, for at most `--shutdown-grace`;
4. closes any connection still open after that, with no answer;
5. exits 0.

A new server can then listen on the same port at once. A second signal ends
the server without waiting. When Windows closes the console, it allows a
process about 5 seconds, so the grace is at most 4 seconds there.

No system can safely stop a `handle` that is computing. One still running half
a second after its connection is closed ends the server with exit code 4.

## What it admits

A request is `POST / HTTP/1.1` with these headers, in any order, and nothing
else is served. A handler that [stores results](#store-results) can need
`X-Accord-*` headers too:

| Header | Value |
| --- | --- |
| `Host` | `127.0.0.1:<port>`, the address printed |
| `Content-Type` | `application/octet-stream` |
| `Content-Length` | The body's bytes, in digits with no leading zero |

It reads a strict subset of HTTP/1.1, so that no two readers can disagree on
where a request ends. The first of these that holds gives the answer, whose
body is the status's reason, and `handle` never runs:

| Request | Status |
| --- | --- |
| A line that ends in anything but CRLF, or a space, tab or empty line before the request line | 400 |
| A head over 8192 bytes, or more than 32 headers | 431 |
| A request line that isn't three words with one space between them | 400 |
| A version other than `HTTP/1.1` | 505, or 400 when it isn't an HTTP version |
| A method other than `POST` | 405, with `Allow: POST` |
| A path other than `/` | 404 |
| A header with no name, a space before its colon, a folded line, a control character or a byte beyond ASCII | 400 |
| `Transfer-Encoding` | 501, or 400 beside a `Content-Length` |
| `Expect` | 417 |
| No `Content-Length` | 411 |
| More than one `Content-Length`, or one that isn't a plain number | 400 |
| A body longer than `--max-body` | 413 |
| No `Host`, more than one, or one that is malformed | 400 |
| A `Host` other than the address printed, or any `Origin` or `Sec-Fetch-*` header | 403 |
| A `Content-Type` other than `application/octet-stream`, or more than one | 415 |
| An `X-Accord-*` header `handle` takes that is missing, repeated or malformed | 400 |

The address is reachable from this machine alone, but a web page open in its
browser can still send requests to it. The checks of `Host`, `Origin`,
`Sec-Fetch-*` and `Content-Type` refuse those. They aren't a login: any
program on the machine can send a request.

Bytes after the body are ignored, a second request included. A client may
close its own side once it has sent the request, and still reads the answer.
Every answer says `Connection: close`. After it, the server reads and drops up
to 256 KiB of what the client still sends, and waits at most half a second
for the client to close, so a client whose upload is refused can read why.

## Three ways to serve

The same program gives the same answers from each, but Node
[computes one at a time](typescript.md#serving-a-request):

| Executor | Command |
| --- | --- |
| Interpreter | `accord serve <path>` |
| [Node](typescript.md#serving-a-request) | `accord build <path> --out <folder>`, then `node <folder>/serve.ts` |
| [Native code](native.md#serving-a-request) | `accord build <path> --target native --out <folder> --entry handle`, then the executable |

Each takes the flags above, prints the address on standard output as soon as
it listens, and exits with one of these codes:

| Code | Meaning |
| --- | --- |
| 0 | Told to stop, and every request ended. With `--once`, one connection taken and closed, whatever the answer |
| 1 | `accord serve` only: an obligation refuted or an example failed; nothing served |
| 3 | `accord serve` only: an obligation neither proved nor refuted; nothing served |
| 2 | Usage error, `--db` missing or not wanted included |
| 4 | Source rejected, no `handle` to serve, unable to open the database or to listen, or a `handle` still running after the shutdown's grace. With `--once`, also a `handle` that stopped, whose connection is closed with no answer |

## What it trusts

The proofs cover `handle` for every body, and every way reading one can end.
They say nothing of the server around it: how it listens, reads the head,
runs requests side by side, enforces the limits, shuts down and writes the
answer is trusted, as the rest of the
[runtime](effects.md#runtime-declarations) is. `accord serve` and native code
share one server, written in Rust, and Node has its own.
[`tests/network.rs`](../crates/accord/tests/network.rs) sends the same raw
requests to all three and compares their answers, and
[`tests/service.rs`](../crates/accord/tests/service.rs) does so with many
clients at once. [`tests/integrated.rs`](../crates/accord/tests/integrated.rs)
adds a database, lost connections, failed transactions and restarts.
[What a whole application proves](application.md) sums up what is proved, tested
and trusted.
