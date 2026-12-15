# Machines

A machine defines its state, how it starts, the events that change it and
what must hold in every reachable state. This excerpt assumes a
`RetryPhase` enum.

```accord excerpt
/// A failed model call, retried within a budget and a time window.
pub machine ProviderRetry {
    intent "Retry a failed model call at most three times within its window, and never call again after cancellation."

    state {
        phase: RetryPhase,
        retries: i32,
        calls: i32,
        stopped: Bool,
        calls_at_stop: i32,
    }

    init start() {
        next {
            phase: Failed,
            retries: 0,
            calls: 1,
            stopped: false,
            calls_at_stop: 0,
        }
    }

    event schedule()
        requires phase == Failed
    decide {
        | not stopped and retries < 3 => next { phase: Waiting, retries: retries + 1 }
        | otherwise                   => next { phase: Ended }
    }

    event start_call()
        requires phase == Waiting and not stopped
    {
        next { phase: Calling, calls: calls + 1 }
    }

    event cancel()
        requires not stopped
    {
        next { stopped: true, calls_at_stop: calls }
    }

    invariant cancel_stops_calls: stopped implies calls == calls_at_stop

    helper invariant calls_follow_retries: calls <= retries + 1
}
```

| Form | Meaning |
| --- | --- |
| `machine Name { … }` | A `state`, at least one `init`, its events, observers, invariants and helper invariants. `pub` exports it to TypeScript. Its `intent` is about the machine |
| `state { field: Type, … }` | The fields: fixed-width integers, enums and `Bool`s |
| `init name(params) clauses body` | A way to start. Its `next { … }` lists every field |
| `event name(params) clauses body` | A transition. Its `requires` say when it is allowed and which parameters it takes |
| `next { field: value, … }` | The state after the event. A field it doesn't list keeps its value. `next { }` changes nothing |
| `fn name(params) -> Type` inside a machine | An observer: a pure function of the state, with the usual clauses. Events and observers can call it. An invariant can't, as no specification can call an ordinary function |
| `invariant name: condition` | A claim about every reachable state: proved inductive with the helper invariants, or refuted by a trace from an `init` |
| `helper invariant name: condition` | A condition proved with the invariants so they can be proved inductive. The receipt reports it as support, not as a claim, and the boundary checks it like an invariant |

- An `init` or event takes `intent` and `requires` only; it has no
  `result`.
- Its body is a block that ends in `next { … }`, after any `let`s and
  through `if`, which always has an `else`. Or it is a decision table whose
  rows give `next { … }`.
- Every expression in an `init` or event, conditions and observer calls
  included, reads the state before it.
- A parameter can't share a field's name, and `next` is reserved, so no
  field or parameter can use it.
- Each event is proved to be allowed in some reachable state, as each row
  of a decision table is proved reachable.
- To run a machine over input, see
  [`fold`](effects.md#feeding-chunks-to-a-machine).

## Examples

A machine's example names it, its events one per line, and what holds
after:

```accord excerpt
example ProviderRetry
    start()
    schedule()
    start_call()
    gives phase == Calling and calls == 2
```
