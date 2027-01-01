# Effects and input

## Effects

A function lists its effects after its result type. A function with no
list is pure.

```accord
fn status(ok: Bool) -> i32 / { stderr }
    ensures result == 0 or result == 1
{
    if ok { 0 } else { 1 }
}
```

- An effect is one of `stdin`, `input`, `stdout`, `stderr`, `files_read`,
  `files_write`, `database_read`, `database_write`, `process`, `env` and
  `exit`, each listed once. Nothing is inferred, and there are no handlers.
- `input` covers reading an open input the function was given, a `Chunks` or
  an `Items`. It opens none, so a function that lists only `input` can't
  reach standard input or a file by itself. A [request
  handler](serve.md#write-a-handler) lists only that.
- `files_read` covers opening, reading, listing and inspecting files and
  folders. `files_write` covers writing, making and deleting them. A
  function that does both lists both: one never permits the other.
- `database_read` covers querying an open [database](database.md) the function
  was given, and `database_write` changing it. Neither opens one: that reads
  and writes files, so it needs `files_read` and `files_write`.
- `process` permits launching a child program. The child runs outside
  Accord's effect restrictions with the host user's permissions. It can
  read and write files, inspect its environment and start other programs
  even when the caller declares only `process`. Run only trusted programs
  and arguments. See [runtime operations](run.md#what-the-runtime-provides).
- A function calls only functions whose effects are within its own list. A
  pure function is within every list. A call outside that is an error that
  names the missing effect, in a body, a decision table or a clause. The
  step of a [`fold`](#passing-items-to-a-step-function) is such a call.
- A spec function, a machine's `init`, event or observer, and an `example`
  touch nothing. A spec function or a machine member can't have a list, and
  an example can't call a function that has an effect. It can call one that
  lists only [capabilities](#capabilities-and-providers).
- A function with effects has a contract about the values it returns,
  proved as any other's. The operations that reach outside Accord are the
  [runtime's](#runtime-declarations).
- `accord build` writes a function with effects as an `async` TypeScript
  function ([TypeScript output](typescript.md#effects-and-the-runtime)).
- A function's effects are part of its identity: listing one more changes
  its hash, and a pure function's hash is what it was.

## Runtime declarations

The runtime provides operations such as reading input and opening files.
Declare each operation with its types and effects.

```accord
runtime type Chunks

enum Opened { File(chunks: Chunks), Missing(message: Text) }

runtime fn open_file(path: Text) -> Opened / { files_read }
```

- `runtime type Name` is a type whose values only the runtime makes. Accord
  passes them along, in parameters, fields and variants, and can't compare
  them or hold them in a list yet.
- A record or enum that can hold a runtime value, even in a nested field or
  a single variant, can't be compared as a whole. Its other fields can still
  be compared when their types allow it.
- `runtime fn` has a signature and effects, an `intent` if wanted, and no
  contract and no body. A caller knows only its result's type. Each call is
  a value of its own, so two reads of a byte may differ, while the copies a
  `let` makes of one call are that call's value.
- Nothing about the runtime is proved. Each call is trusted to return, to
  touch only its declared effects and to give a valid value of its result
  type. The receipt lists each function that calls the runtime, directly or
  not, as `runtime_trusted`, names each operation it reaches under
  [`runtime_dependencies`](receipt-json.md#trusted-operations-and-axioms),
  and doesn't count a runtime function as an unverified callee.
- Since a caller's proofs hold of every value of the result type, an
  operation can be replaced by any provider that gives valid values: the
  same proofs cover it. A failure is an ordinary variant the caller handles
  with `match`, as `Unknown` from `file_size`; there is no `try` and no
  assumed `ensures`.
- A spec function, a clause and an `example` can't call the runtime.
- [`accord run`](run.md#what-the-runtime-provides) lists the available
  declarations and rejects any it doesn't provide.
- A counterexample through a runtime call replays with the solver's value
  for it, since the runtime may give any value of its type.
- `runtime` is a reserved word, and a runtime declaration can't be `pub`.
  See the runtime support for
  [TypeScript](typescript.md#effects-and-the-runtime) and
  [native code](native.md).

## Capabilities and providers

A **capability** says what a group of operations takes, returns and
promises. A **provider** implements every one of them in Accord. A function
that uses a capability names it, never its provider, so a program and an
example can each choose their own.

This program reads a clock twice. The example gives it a clock that moves
one second at each reading.

```accord
capability Clock {
    fn now_ms() -> i64
        ensures result >= 0
}

fn elapsed() -> i64 / { Clock }
{
    let start = now_ms()
    let end = now_ms()
    end - start
}

record Ticks { now: i64 }

provider Ticking(s: Ticks) for Clock {
    fn now_ms() -> Reply<Ticks, i64>
    {
        let now = if s.now < 0 { 0 } else { s.now }
        let next = if now < 1000000000 { now + 1000 } else { now }
        Reply { state: Ticks { now: next }, value: now }
    }
}

bundle Fixed { Clock = Ticking(Ticks { now: 0 }) }

example elapsed() with Fixed == 1000
```

| Form | Meaning |
| --- | --- |
| `capability Name { fn op(params) -> Type clauses … }` | Operations with their `intent`, `requires` and `ensures`, and no body |
| `provider Impl for Cap { fn op(params) -> Type body … }` | One body for each operation, with the capability's parameters and result, and no clauses of its own |
| `needs { A, B }` after the capability | The capabilities its bodies call |
| `/ { stdout }` before the provider's `{` | The [effects](#effects) its bodies have. They are the only place a provider names them |
| `provider Impl(s: State) for Cap` | A provider that keeps a state |
| `bundle Name { Cap = Impl, … }` | A named set of choices |
| `bind main with Name` | The program's choice, made once and only in its root package. `bind main with A, B` joins two bundles |
| `example call with Name == value` | An example's choice. `with { Cap = Impl }` writes it in place |

### Calling an operation

- A function lists each capability it calls, directly or not, in its effect
  list, beside its effects. A call to one it doesn't list is an error.
- An operation is called by its name, `now_ms()`, or by its capability's,
  `Clock.now_ms()`. When two capabilities in view have an operation of that
  name, only the second form is accepted. One from another package is
  `clock.Clock`, and its operation `clock.Clock.now_ms()` or `now_ms()`.
- The caller proves the operation's `requires` and then knows its `ensures`,
  and nothing about who answers. Choosing another provider changes none of
  the caller's hash, obligations or solver queries.
- Each call is a value of its own. Two calls with equal arguments aren't
  assumed equal.
- A spec function, a clause and a machine's member can't call one.

### What a provider proves

- Both solvers must prove each operation's `ensures` from its `requires`,
  as for a function. A provider that breaks one is refuted.
- What it needs is known by contract, never by the provider bound to it.
- A capability with an `ensures` is rejected unless a provider in the
  capability's own package implements it: `ensures false` would otherwise
  make every caller's proof empty. Until such a provider proves the clause,
  callers name the operation in
  [`unverified_callees`](receipt-json.md) and stay incomplete. Two
  providers that list each other's capability in `needs` show nothing for
  each other, even when a body doesn't call it or one of the two promises
  nothing, in whichever package each is.
- A capability's operation has no `ensures` to prove when it states none,
  and needs no provider to be declared.

### A provider that keeps a state

- Its bodies read the state by its name and return `Reply<State, Type>`,
  with the next `state` and the `value` the caller gets. The operation's
  `ensures` is about the value.
- `Reply` is known only inside such a provider. In a package with one, a
  record, or an enum with type parameters, can't be named `Reply`.
- A choice gives the first state, `Ticking(Ticks { now: 0 })`. Each example
  starts from it again.
- Only an example can choose one. `bind main` rejects it.
- When the provider is `pub`, so is its state's type.

### Choosing providers

- Every capability a program or an example reaches, through `needs` too, has
  exactly one provider. A missing one, or one chosen twice, even by two
  bundles, is an error. A choice nothing reaches is allowed, and is held to
  every other rule here.
- A cycle of `needs` among all the choices, over several bundles too, is an
  error that shows its path.
- Every provider that needs a capability shares the one chosen for it, its
  state included.
- An example chooses only providers that reach nothing outside Accord: no
  effect, and no runtime function, even one with no effect. It then gives
  the same result each time, and a pass is reused until its function, a
  provider it chooses or needs, or a first state changes.
- `main` that lists a capability needs a `bind` to
  [run](run.md#when-it-runs).

### Limits

- Providers are written in Accord. One in another language is a
  [proposal](design/capability-and-provider-boundary.md).
- `accord run` and `accord check` support capabilities. `accord build`, for
  every target, and `accord serve` refuse a program that declares one.
- A capability has no type parameters, and its operations name no runtime
  type.

## Reading input with `fold`

The runtime reads input one piece at a time and hands each piece to Accord.
The two forms of `fold` differ in what takes each piece: a machine's event,
which takes a chunk, or a function given the state named after `from`, which
takes a chunk or an item.

- A `fold` reads input, so only an ordinary function with effects can hold
  one: not a spec function, a clause, a machine's member or an example.
- A `match` on a value that may touch the world, a `fold` or a call to a
  function with effects, evaluates it once, as a `let` would.
- `fold` is a reserved word; `from` isn't.

### Feeding chunks to a machine

The runtime gives each chunk to a [machine](machines.md)'s event. This
excerpt assumes a `Counter` machine.

```accord excerpt
runtime type Chunks

runtime fn stdin_chunks() -> Chunks / { stdin }

fn lines() -> i64 / { stdin }
    ensures result >= 0
{
    match fold chunk in stdin_chunks() from Counter.start(): take(chunk: chunk) {
        | Ended(counts)                          => counts.lines
        | Interrupted(state: counts, message: _) => counts.lines
    }
}
```

`fold chunk in chunks from M.init(…): event(chunk: chunk)` starts the
machine `M` with the init, its arguments given as a call's. It then applies
the event to each chunk in order until the input ends.

- `chunks` is a value of a runtime type, and each chunk is `Bytes`. The
  event takes one parameter, a `Bytes`, and is given the chunk itself.
- It gives a `Fed<M>`: `Ended(state: M)` when the input ended, or
  `Interrupted(state: M, message: Text)`, with the state after the last
  chunk, when a read failed. Inside `Fed<M>`, `M` is a record of the
  machine's fields; a machine's state is a type nowhere else.
- The repetition is the runtime's, not a loop in Accord, so it needs no
  `decreases`. The init's `requires` must hold of its arguments, an
  obligation of the function the `fold` is in, as a call's is.
- A proof knows of the state a `fold` gives only that it meets every
  invariant and helper invariant, whichever way the input ended.
- That rule is trusted, not proved. It rests on the machine's own
  obligations and on the runtime checking each chunk against the event's
  `requires` before applying it; a chunk that breaks it stops the run. The
  receipt lists each function that holds a `fold`, directly or not, as
  `fold_trusted`.
- `accord build` writes this `fold` as a loop that waits on each chunk.

### Passing items to a step function

The other form of `fold` passes each item to a function with effects and
carries a record from one call to the next. This excerpt uses `Chunks`
and `stdin_chunks` from above and
[`write_stdout`](run.md#what-the-runtime-provides).

```accord excerpt
runtime type Items

runtime fn items(chunks: Chunks, separator: u8, limit: i64) -> Items

record Tally {
    names: i64,
    stopped: Bool,
}

fn counted(r: Tally, name: Text) -> Tally / { stdout }
    requires 0 <= r.names and r.names < 1000
    ensures r.names <= result.names and result.names < 1000
{
    let written = if length(name) <= 100 { write_stdout(text: name + "\n") } else { false }
    Tally { names: if r.names < 999 { r.names + 1 } else { r.names }, stopped: not written }
}

fn names() -> i64 / { stdin, stdout }
    ensures 0 <= result and result < 1000
{
    let first = Tally { names: 0, stopped: false }
    match fold name in items(chunks: stdin_chunks(), separator: 0, limit: 4096) from r = first: counted(r: r, name: name) until r.stopped {
        | Ended(last)                         => last.names
        | Interrupted(state: last, message: _) => last.names
    }
}
```

`fold name in items from r = first: step(r: r, name: name, …) until
condition` names the state `r` and starts it at `first`. It calls the step
once per item, in order, giving it the state and the item, and gives the
state the call returns to the next call.

- `items(chunks, separator, limit)` splits an input at each `separator` byte,
  which it drops. A separator at the end of the input ends the last item
  and starts no empty one; one at the start gives an empty first item.
- Each item is a `Text`. One that isn't UTF-8, or holds a character beyond
  U+2FFFF, stops the run with exit 4, as such an argument does. The error
  numbers items from 1 in the current `fold`, even when it resumes a reader.
- Each item is handed to the step as its separator arrives, not once the
  input ends. Each write the step makes reaches its stream before the call
  returns.
- `until`, which may be left out, is checked after each step, and a
  traversal it stops gives `Ended` with that state. It reads only the
  state, not a parameter or a name around the `fold`, and can't touch the
  world.
- Arithmetic, a division, an index or a call in `until` has the obligations
  it would have anywhere else in the function the `fold` is in
  ([below](#what-a-proof-knows-in-until)).
- It gives a `Fed<R>`, `R` the record the step returns: `Ended(state: R)`
  when the input ended or `until` held, or
  `Interrupted(state: R, message: Text)` when a read failed or an item was
  longer than its [limit](#limiting-an-items-length).
- The step is an ordinary function that returns a record. It takes the
  state once, by its name, and the item once, as a `Text`. Its other
  arguments are computed once, before the first item, so none may read the
  state or the item. The source is `Items`, or
  [`Chunks`](#passing-chunks-to-a-step-function).
- A function can't use itself as a step, even with `decreases`. Neither
  the step nor `until` may call back into the function that holds the
  `fold`, even through another function. Calls in the first state and
  other arguments follow the usual [recursion rules](contracts.md#recursion).
- The step's `requires` on the state must hold of `first`, an obligation of
  the function the `fold` is in. Its `ensures` must give them again, an
  obligation of the step. Outside `until`, that is all a proof knows of the
  state the `fold` gives. When several `fold`s pass the state to one step as
  different parameters, each `fold` has its own obligation, and the step must
  give its `requires` again for each of those parameters.
- The step's contract, its parameters that take the state and the item, and
  `until` are part of the identity of the function that writes the `fold`:
  changing one changes its hash. The step's body isn't.
- The rule is trusted, not proved. It rests on those obligations and on the
  runtime checking each item against the step's `requires` before the step
  takes it; an item that breaks it stops the run. The receipt lists each
  function that holds such a `fold` as `fold_trusted`, as it lists a
  machine's.

### What a proof knows in `until`

`until` is evaluated only after a step, never on `first`, so its proofs know
of the state it reads what the step's `ensures` says, for some state and item
that the step's `requires` admits. They also know that a chunk holds from 1
to 65,536 bytes, the values the `fold` gives the step's other arguments, the
function's `requires`, and the conditions around the `fold`.

For example, when a step ensures `0 <= result.n and result.n <= limit` and
the `fold` gives it `limit: 100`, `until r.n + 1 > 100` is proved not to
overflow. Without that `ensures`, a proof would know nothing of `r.n`,
whatever the step's body does.

- An obligation is refuted only by a run of the `fold` from `first`, over one
  item given again and again, in which `until` fails. A state that the step's
  contract allows and no such run reaches gives a
  [weak callee](checking.md#weak-callee): a stronger `ensures` on the step
  can settle it.
- The item is one the input can give: a chunk of 1 to 65,536 bytes, or a text
  that holds no `separator` and at most `limit` bytes. A parameter's `Items`
  can give any text, since the caller chooses them. When the items come from
  anything but a parameter or a call of `items` in the function itself, their
  separator and limit aren't known, and nothing is refuted.
- When the step reads an input itself, the run gives it one that has ended,
  and stops after that step, since it may be the `fold`'s own. What only the
  runtime can give, such as a database, or a machine that the step feeds,
  leaves the obligation undecided.
- The function isn't verified until its step and every function `until` calls
  are.

### Limiting an item's length

`limit` is the most bytes an item may hold, its separator not counted. It
bounds the memory an input can make the program use, since an item is held
whole until its separator arrives.

- An item of exactly `limit` bytes is given. One byte more ends the `fold`
  as `Interrupted`, with the state after the last item given and the message
  `Item exceeds limit`; the step never sees any of the longer item.
- The runtime stops reading as soon as an item passes the limit, without
  looking for its end. It holds at most `limit` bytes and one chunk.
- Those `Items` give nothing more: a later `fold` over them, or over a copy
  of them, is `Interrupted` at once, with the same message.
- A `limit` below 1 admits nothing: every `fold` over those `Items` is
  `Interrupted`, even when the input is empty.

### Passing chunks to a step function

A `fold` that threads a state reads `Chunks` too, and gives the step each
chunk as `Bytes`, with nothing decoded or split. This step writes an input
and proves that it never takes more than `limit` bytes of it. It uses
`write_stdout_bytes` and its
[`WriteResult`](run.md#what-the-runtime-provides).

```accord excerpt
record Taken {
    taken: i64,
    over: Bool,
    failed: Bool,
}

fn take(r: Taken, chunk: Bytes, limit: i64) -> Taken / { stdout }
    requires 0 <= r.taken and r.taken <= limit
    ensures 0 <= result.taken and result.taken <= limit
{
    if length(chunk) > limit - r.taken {
        Taken { taken: r.taken, over: true, failed: false }
    } else {
        match write_stdout_bytes(bytes: chunk) {
            | Written                 => Taken { taken: r.taken + length(chunk), over: false, failed: false }
            | WriteFailed(message: _) => Taken { taken: r.taken, over: false, failed: true }
        }
    }
}

fn copy(limit: i64) -> Bool / { stdin, stdout }
    requires 0 <= limit
{
    let first = Taken { taken: 0, over: false, failed: false }
    match fold chunk in stdin_chunks() from r = first: take(r: r, chunk: chunk, limit: limit) until r.over or r.failed {
        | Ended(last)                       => not last.over and not last.failed
        | Interrupted(state: _, message: _) => false
    }
}
```

- The rules of a `fold` over items hold, with the chunk in the item's place:
  the step takes it once, as a `Bytes`, `until` is checked after each step,
  and the runtime checks each chunk against the step's `requires` first.
- A chunk holds from 1 to 65,536 bytes. Where one ends depends on the input
  and the system, so a result shouldn't depend on it, and a character or a
  line can span two.
- `until` stops the `fold` after a step, not before one, so the step itself
  must refuse a chunk it can't take, as `take` does.
- When `until` stops the `fold`, the rest of the input stays unread. A later
  `fold` over the same `Chunks` goes on from the next chunk.

### Reading a file

- Holding the chunks is the permission to read them. The effect is checked
  where they are opened: `stdin_chunks()` needs `stdin`, `open_file` needs
  `files_read`.
- A function that is given chunks may read them whatever its effects, so a
  function declaring only `stdout` can count the lines of a file another
  function opened.
- One `Chunks` type serves every source, so one `fold` reads standard input,
  a file or the body of a [request](serve.md).
- A `fold` needs a function with effects. One that only reads what it is
  given lists `input`, and so does each function that calls it:

```accord excerpt
fn size(body: Chunks) -> i64 / { input }
{
    match fold chunk in body from Counter.start(): take(chunk: chunk) {
        | Ended(counts)                     => counts.bytes
        | Interrupted(state: _, message: _) => -1
    }
}
```

- Copies of the `Chunks` from one successful `open_file` share a read
  position. When a read observes the end of the file, the runtime closes
  the file. All copies stay at the end even if more bytes are appended.
- Open the file again to read its current contents from the beginning.
  Stopping early with `until` does not by itself mean a read reached the
  end.

### Who owns an open input

The function that calls `open_file` owns the file it opens. There is no
syntax for it.

- `Chunks` and `Items` can be passed down as arguments, to any depth, but
  no function gives one back: a function whose result type holds `Chunks`
  or `Items`, directly or inside a record, an enum such as `Opened`, a
  list, a map or a set, is an error. Only the runtime's own functions,
  such as `open_file` and `items`, give them. A machine's state can't hold
  them either, since it holds only integers, `Bool`s and enums without
  fields.
- While the owning function runs, every copy of its `Chunks` shares one
  read position, and a read that observes the end closes the file at once,
  as above.
- When the owning function returns, the files it opened that are still
  open are closed: the ones it never read, the ones `until` stopped
  before their end and the ones whose read failed with `Interrupted`. A
  file already closed at its end isn't closed again, and standard input is
  never closed. An open [`Database`](database.md#open-a-database) follows the
  same rules: no function gives one back, and it closes when the function
  that opened it returns. A request's body belongs to the server that gave it to
  `handle`, which closes the connection once it is answered.
- The `Items` the function made are given up at the same moment, with the
  bytes they read ahead and hadn't given yet. Splitting standard input reads
  ahead too, so those bytes are lost to a later `stdin_chunks()`: make the
  `Items` once, in a function that lasts as long as they are needed, and
  pass them down.
- A call the function makes to itself in tail position ends that run of
  its body, so it closes the files that run opened too, and gives up its
  `Items`, unless a parameter of the function can hold `Chunks` or `Items`
  and so carry one on. Then both wait until the function finally returns.
- The file is only read, so closing it can't lose anything: a failure to
  close it is ignored, and an error the function is already giving, such
  as an item that isn't UTF-8, stays the one it gives.
- Every executor closes files this way: `accord run`, the TypeScript that
  `accord build` writes and native code. A program that opens a file many
  times, in a function that returns each time, holds no more of the
  system's handles than one that opens it once, and one that splits it each
  time holds no more memory.

### Resources that write (proposal)

No runtime type holds an unfinished write yet. `write_file` takes a whole
value, and either replaces the file or leaves it as it was, and each
[`apply`](database.md#write-with-apply) to a database is a whole transaction.
A later stage may add an output the program writes piece by piece, such as a
file.
Closing one can lose data, so ignoring the failure, as an input's close
does, would be wrong there. Such a resource will follow this rule:

- **Discarded unless committed.** An output takes effect only when the
  program commits it, with a call that gives a result to handle, as
  `write_file` does.
- One still uncommitted when its owning function returns is discarded,
  whichever way the function ends, and leaves nothing partial behind.
  Returning never commits.
