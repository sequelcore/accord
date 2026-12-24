# Serve a request

**Status: experimental and unstable until the first release.** One program
answers one HTTP request from this machine, then ends. There is no way yet to
serve several, or to be reached from another machine.

```
accord serve <file or folder> --once [--max-body <bytes>] [--deadline <ms>]
```

`accord serve` checks a program as [`accord run`](run.md) does. Once every
obligation is proved and every example passes, it listens on `127.0.0.1`,
on a port the system picks, and hands the body of one request to the
program's `handle`.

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
$ accord serve size.accord --once
listening on 127.0.0.1:53187
```

In another terminal, send it a file at the address it printed:

```
$ curl --data-binary @notes.txt -H "Content-Type: application/octet-stream" http://127.0.0.1:53187/
1204
```

For a file of 1 MiB or more, add `-H "Expect:"`: curl would otherwise ask to
continue before it sends the body, which [no request here may](#what-it-admits).

The program is `fn handle(body: Chunks) -> Reply / { input }`, `pub` or not:

- `body` is the request's body, read by a [`fold`](effects.md#reading-input-with-fold)
  as any `Chunks` is, at most 64 KiB at a time.
- `Reply` is declared as above. `Answered` is a `200 OK` with `text` as its
  body, and `Refused` a `400 Bad Request` with `reason`.
- Its one effect is [`input`](effects.md#effects): it reads the body and
  touches nothing else. Any other effect is refused.
- It has no `requires`, since a client can send anything.
- A body that stops short makes the `fold` give `Interrupted`, with
  `Connection closed early` when the client closed before sending every
  byte, or `Timed out` when the deadline passed.

[`conformance/programs/serve-wc`](../conformance/programs/serve-wc) is a
larger handler: it counts a body as `wc` counts a file.

## Limits

| Flag | Meaning |
| --- | --- |
| `--once` | Take one connection, then end. Required: no other way to serve exists yet |
| `--max-body <bytes>` | The longest body admitted, 16777216 (16 MiB) unless given |
| `--deadline <ms>` | How long the whole request may take, from its connection to the last byte of its answer: 30000 (30 seconds) unless given, and at least 1 |

Each flag comes at most once, in any order, with its number in decimal
digits. The deadline covers the time `handle` takes. Bytes that keep
arriving don't extend it, and a connection that passes it is closed with no
answer. The deadline doesn't stop a `handle` that is computing, only its next
read and its answer.

## What it admits

A request is `POST / HTTP/1.1` with these headers, in any order, and nothing
else is served:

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

The same program gives the same answers from each:

| Executor | Command |
| --- | --- |
| Interpreter | `accord serve <path> --once` |
| [Node](typescript.md#serving-a-request) | `accord build <path> --out <folder>`, then `node <folder>/serve.ts --once` |
| [Native code](native.md#serving-a-request) | `accord build <path> --target native --out <folder> --entry handle`, then the executable with `--once` |

Each takes the flags above, prints the address on standard output as soon as
it listens, and exits with one of these codes:

| Code | Meaning |
| --- | --- |
| 0 | One connection taken and closed, whatever the answer |
| 1 | `accord serve` only: an obligation refuted or an example failed; nothing served |
| 3 | `accord serve` only: an obligation neither proved nor refuted; nothing served |
| 2 | Usage error |
| 4 | Source rejected, no `handle` to serve, unable to listen, or `handle` stopped, as when a chunk breaks its event's `requires`. The connection is closed with no answer |

## What it trusts

The proofs cover `handle` for every body, and every way reading one can end.
They say nothing of the server around it: how it listens, reads the head,
enforces the limits and writes the answer is trusted, as the rest of the
[runtime](effects.md#runtime-declarations) is. `accord serve` and native code
share one server, written in Rust, and Node has its own.
[`tests/network.rs`](../crates/accord/tests/network.rs) sends the same raw
requests to all three and compares their answers.
