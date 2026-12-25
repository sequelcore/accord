# Browser client

**Status: experimental and unstable until the first release.** The client in
[`client/`](../client) is an example, not a command: a page that submits a
file, waits for its counts and shows the results saved so far. Two verified
[machines](machines.md) decide what the page does. A thin script moves their
decisions to and from the browser.

[`accord serve`](serve.md) refuses
[every request a browser marks as a page's](serve.md#what-it-admits), so the
page talks to a host written in Node. There are two: a stub that keeps its
results in memory, and a [gateway](#keep-the-results) to a service that stores
them. [What a whole application proves](application.md) covers the page, the
gateway and the service together.

## Try it

You need Node.js 24.2 or later, a built `accord` and the
[solver variables](../README.md#get-started). From the repository root:

```sh
node client/stub-server.mjs
```

It checks and builds the machines, then prints the address to open. An argument
picks the port; otherwise the system does.

## Keep the results

[`client/server.mjs`](../client/server.mjs) passes each file on to a running
[`file-counter-service`](../conformance/programs/file-counter-service) and reads
the saved results from its database. It needs Node.js 24.16 or later:

```sh
accord serve conformance/programs/file-counter-service --db jobs.db
node client/server.mjs --service-port <port> --db jobs.db
```

`<port>` is the one the first command prints. A job that fails keeps its key, so
submitting it again
[never stores it twice](application.md#one-row-for-each-job).

The gateway opens the database only to read. SQLite can't remove `jobs.db-wal`
and `jobs.db-shm` from such a connection, so loading the page while the service
is stopped can leave both beside the file. The service removes them when it next
stops.

## The machines

[`file-counter-ui`](../conformance/programs/file-counter-ui/main.accord) holds
two machines that share nothing, so a change to one can't disturb the other.

`Submission` is the job the page waits for. Its phase is one of these:

| Phase | Entered by | Submit | Cancel |
| --- | --- | --- | --- |
| `Empty` | The page opening | No | No |
| `Ready` | Choosing a file | Yes | No |
| `Loading` | Submitting | No | Yes |
| `Succeeded` | The job's result | Yes | No |
| `Failed` | The job's failure | Yes | No |
| `Cancelled` | Cancelling | Yes | No |

Each submission takes the next number, from 1 to 1000, and `active` is the one
the page waits for. An answer names its job. When that isn't the active one, the
event is allowed and changes nothing:

```accord excerpt
event finish_success(for_job: i64)
    requires 1 <= for_job and for_job <= 1000
{
    if phase == Loading and active == for_job {
        next { phase: Succeeded, active: 0 }
    } else {
        next { }
    }
}
```

`History` counts the saved results, at most 50, and holds the selected row. Its
invariants say that a row is selected exactly when there is one, and that the
selected row exists.

Three functions decide the rest: `status_summary` gives a phase's message,
`focus_after` where the focus goes, and `submit_label` and `cancel_label` the
buttons' names.

[Planted faults](../conformance/cases/file-counter-ui-stale-fault.accord) check
that the contracts catch a late answer that is accepted, a
[cancel](../conformance/cases/file-counter-ui-cancel-fault.accord) that keeps
its job and a
[selection](../conformance/cases/file-counter-ui-selection-fault.accord) past
the last row.

## What is proved and what is trusted

| Verified in Accord | Trusted in the browser and the host |
| --- | --- |
| Which phase follows which event | Calling the event that matches what happened |
| That a late answer changes nothing | Sending the request, and aborting it on Cancel |
| When Submit and Cancel are allowed | Setting `aria-disabled` and `aria-busy` to match |
| The message of each phase | Writing it to the live region, and a failure's reason |
| Where the focus goes after each phase | Finding where it is, and moving it |
| That the selected row exists | The rows' contents and their order |

`accord build` writes the machines [as TypeScript](typescript.md#machines), and
[`client/build.mjs`](../client/build.mjs) removes the types. The page and the
tests load the same module. That module isn't in the repository: every build
checks the program again, and stops unless every obligation is proved.

Cancel stops the waiting, not the work. The host may already have saved the
result, so the page says so and loads the history again.

## Keyboard, focus and announcements

Everything works with a keyboard alone:

| Key | Where | Does |
| --- | --- | --- |
| Tab, Shift+Tab | Anywhere | Moves between the file, the buttons and the saved results |
| Enter, Space | The file, a button or a result | Activates it |
| Escape | The file or a button, while a job runs | Cancels the job |
| Escape | The details | Returns to the selected result |

- **The focus never falls to the page's body.** Submit and Cancel stay in the
  page and use `aria-disabled`, since a control that is removed or `disabled`
  loses the focus.
- **The page moves the focus only from the form.** A result moves it to the
  details, and a cancel or failure to Submit. When it is anywhere else, as on a
  saved result, it stays.
- **One press is one action.** A held Enter doesn't press a button again, and
  the second click of a double click on Cancel is ignored, so neither can cancel
  the job just submitted.
- **Messages go to two regions that never leave the page.** `role="status"`
  waits for the screen reader to finish, and `role="alert"`, for failures,
  interrupts it. When a result moves the focus, the heading it reaches is what is
  announced, and the status stays empty.
- **`aria-busy` covers the form alone**, while a job runs. The selected result
  has `aria-current="true"`.

## Loopback security

A page from any site can send requests to a server on this machine, and a name
can be made to resolve to it. So the stub and the gateway accept only their own
page:

| Request | Refused with |
| --- | --- |
| A `Host` other than `127.0.0.1:<port>` | 403, or 400 when it is missing or malformed |
| A page or file asked for by another site or origin, by `Sec-Fetch-Site` | 403 |
| `/api/jobs` with a `Sec-Fetch-Site` other than `same-origin`, or none | 403 |
| `/api/jobs` without `X-Accord-Client: 1` | 403 |
| `OPTIONS`, which a browser sends before some cross-origin requests | 403, with no CORS header |
| A job whose `Origin` isn't the page's, `null` included | 403 |
| A job that isn't `application/octet-stream` | 415 |

Every answer carries a Content Security Policy that allows only the host's own
scripts, styles and requests, no inline script and no framing, with
`X-Content-Type-Options: nosniff`. These checks aren't a login: any program on
the machine can still send a request.

## Test it

The tests need the pinned Playwright and an installed Edge or Chrome:

```sh
npm ci --prefix site/wasm
node --test client/client.test.mjs
```

Set `ACCORD_BROWSER` to an executable to choose another Chromium browser. With
none installed, Playwright looks for the one it downloads itself.

[The tests](../client/client.test.mjs) use the page with a pointer and with a
keyboard, and give the same events to the machines in Node. After each step they
compare the two states, the page and the accessibility tree the browser gives
to assistive technology. The host holds each answer until the test releases it,
so no test depends on timing.

[The end-to-end tests](../client/e2e.test.mjs) use the gateway and the service in
place of the stub, with a restart, a lost answer, a failed transaction and a
shutdown.

The first tests also cover late answers, held keys and double clicks, target sizes, a
screen 320 CSS px wide, layout shift, reduced motion and the refusals above.
They don't cover what a particular screen reader says, or browsers not built on
Chromium.
