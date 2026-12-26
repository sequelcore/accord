# Verification architecture

`accord check` and the browser playground run the same Rust checker. The
playground compiles it to WebAssembly (Wasm). A change to how Accord judges
a contract therefore applies to both targets, including programs users
write themselves.

## What calls what

Arrows show calls. Each check uses the solver transport for its target.
Both transports return answers to the same Rust code.

```mermaid
flowchart TD
    CLI["accord check"] --> Input
    Browser["Playground compiler worker"] --> Input
    subgraph Core["Shared Rust checker"]
        Input["Parse and type-check"] --> Evidence["Collect evidence and decide standing"]
        Evidence --> Strength["Test contract strength when enabled"]
        Evidence --> Solver["Decide solver queries"]
        Strength --> Solver
    end
    Solver --> Native["Native processes · Z3 and cvc5"]
    Solver --> Wasm["Browser workers · Z3 and cvc5"]
```

The playground also has a [local server mode](../../site/check.js) that
runs the CLI. In browser mode the [compiler worker](../../site/wasm/checker.js)
calls [`check_file`](../../crates/accord/src/solver/browser.rs) for one source
file. In [the Rust library](../../crates/accord/src/lib.rs), `verify` checks
one source and `verify_program` resolves packages. Both pass a checked program
to [`evidence::report`](../../crates/accord/src/evidence.rs).

## Who decides the result

**The checker owns the meaning of a query.** [Obligations](../../crates/accord/src/obligation.rs)
express what Accord must prove. [Solver code](../../crates/accord/src/solver.rs)
can reuse an eligible [cached result](../receipt.md#cache-and-freshness)
or ask Z3 and cvc5. Each check, including each call to `empty_domains` or
`idle_ensures`, indexes the ledger afresh and shares parsed entries across workers.
Only ledger hits count as reuse in the receipt.

Callers sharing a solver pair can share raw replies when the script,
parameters, solver paths and limits match. Concurrent callers wait for one
query. The cache retains at most 16,384 completed queries and 64 MiB of
cached scripts and replies, evicting the oldest completed entries first
without disturbing in-flight queries, and caches only when both solvers
returned `sat` or `unsat`. Each caller still applies its own polarity and
replays models against its own code.

Native checks also key replies by each executable's size and modification
time. If either stamp has changed since the solver pair was created or
cannot be read, the check starts with a new pool and cache and skips the
ledger. A host that replaces a binary during a check or preserves both
stamps must recreate the solver pair. The disk ledger identifies solver
builds by their reported versions.

Native code submits both queries together. Each solver
takes a slot independently, and waiting for a slot costs no query time.
The [native pool](../../crates/accord/src/solver/pool.rs) resets each
solver between queries and reapplies its limits. Each reply ends with
an echo containing a pool-specific random value and a query number.
A missing end marker invalidates the reply and retires the process.

Accord reuses Z3 processes and uses their reset replies directly only when
`z3 --version` reports `5.4.1`; any other Z3 version falls back to a fresh
process per query. The [solver tests](../../crates/accord/src/solver.rs)
compare fresh and post-reset (`A`, reset, `B`, reset, `A`) models and
`:rlimit-count` for integers, strings, sequences, datatypes, quantifiers,
uninterpreted functions, `unknown`-with-model replies and the resource
cutoff with a small budget. A wall-clock timeout can interrupt the same
work at different counts. It cannot establish a proof.

Accord retires cvc5
after 150 queries to bound memory growth across resets. A reset can
change cvc5's choice of model and the time and resources it spends.
For recursive specification queries with unfolding axioms, Accord
starts a fresh cvc5 process to avoid spending the query budget twice.
Other open-case searches use a separate set of pooled cvc5 processes
so the first search starts without a reset.
Accord asks a fresh cvc5 process once with the same limits before using
a reused process's model, solver-reported `unknown` (including a timeout
or resource limit), or unreadable counterexample. A `sat` model needs
no replay if Z3's input already reproduced the result. The same retry
rules apply to mutants; model-dependent mutant outcomes use a separate
ledger key so they cannot supply an ordinary receipt, while `unsat`
proofs remain shared. Transport failures and `sat`/`unsat` disagreements
do not trigger retries.

The [Wasm adapter](../../crates/accord/src/solver/browser.rs) asks the
workers in sequence. The browser build currently runs cvc5 1.4.2 while
native checks run cvc5 1.5.0 (both run Z3 5.4.1). Both paths use the same
[reply parser](../../crates/accord/src/solver/reply.rs) and
[decision rules](../../crates/accord/src/solver/combine.rs). A transport
failure, timeout or disagreement cannot establish a proof.

**The checker owns result order.** Native workers can finish obligations,
open-case searches, domain checks and [mutants](../../crates/accord/src/mutation.rs)
across functions in any order. [Parallel execution](../../crates/accord/src/parallel.rs)
returns results in input order. Within each batch, obligations that can
share a ledger entry run in order so the receipt shows the same reuse
as a sequential check. Wasm checks one item at a time.

**Standing is final before strength testing starts.** Standing summarizes
the verification evidence for the program. Strength measures whether the
contract catches changes to a proved function. When the first mutant is
ready, the checker can notify the browser of the standing once. If there
are no mutants, the browser gets the result directly. A completed check
produces one [receipt](../receipt-json.md). The [browser protocol](verification-feedback.md#decision)
explains what the playground can still show if strength testing stops.

## Where to make a change

| Change | Start here | Check |
| --- | --- | --- |
| What counts as proof | [Checking rules](../checking.md) and the shared Rust decision code | Write [conformance cases](../../conformance/) first, including a planted fault. |
| How solver work runs | The target's transport or the shared parallel execution code | Check [determinism](../../crates/accord/tests/determinism.rs) and [browser parity](../../site/wasm/browser-check.js) against native receipts. |
| When the playground shows a result | [Verification lifecycle](../../site/verification.js) and [worker messages](../../site/wasm/verify.js) | Exercise cancellation and check that early standing matches the completed receipt in the [browser suite](../../site/README.md#experimental-browser-verification). |
