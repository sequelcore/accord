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
`idle_ensures`, looks up evidence on demand and shares parsed entries across workers.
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
builds by their reported versions and executable hashes. Length-prefixed
fields bind the tools, polarity and normalized query to the evidence.
Each check authenticates disk hits with a local key outside the project.
The first byte of the digest selects one of 256 shards. A writer publishes
a complete file without replacing a winner. To repair a malformed entry it
locks and rechecks before removing the bad file. Each changed shard has a
4 MiB target and a nonblocking collection lock. Each file counts for at
least 4 KiB to bound the number of small entries. Busy shards defer
cleanup until a later write.

On a shared cache miss, a checker tries to take the shard's pending
lock before asking the solvers. It checks for authenticated evidence
again under the lock and holds it through publication. If the lock is
unavailable or still busy after 128 ms, the checker proceeds independently.
Unrelated queries in the same shard can incur this delay too.

If the second lookup finds authenticated evidence, the check limits
its subsequent mutation batch to two workers. This reduces competing
solver launches when several checks start with the same cold cache.
A hit on the first lookup leaves the batch width unchanged. The hint
expires with the check and never changes the active query limit.

When another process holds a solver slot that a native check tries to
take, that check limits new solver batches to two workers for 128 ms
after the last conflict. If a scan encounters such a conflict and finds
no free slot, the check uses one worker for the next 128 ms. A mutation
batch following a concurrent cache hit can still use two workers to
look up evidence in parallel. Each worker can submit both solvers.
Skipping a slot held by the same process does not extend either window.
Running batches keep their workers. Checks sharing a pool keep separate
records of contention.

Native code submits both queries together. Each solver
takes a slot independently, and waiting for a slot costs no query time.
At startup each process opens and tests each slot once. A busy slot
passes this check. A file or locking error prevents solver setup.
The process retains one handle per slot. A worker has
exclusive use of the handle while it holds the file lock for a query.
It releases the lock before returning the handle for reuse. The kernel
releases locks on process exit. The slot files stay in the user profile
independently of the [cache location](../receipt.md#cache-and-freshness).
One waiter per pool scans the slot files. The first Z3 and cvc5
processes can start immediately. Before starting another process, a
query waits up to 32 ms per active worker of the same solver. A matching
idle worker can take the query immediately when a slot is available.
This keeps short bursts from repeatedly starting and retiring processes.
Each pool retains at most four idle workers so a burst of queries cannot
leave one process per solver and CPU resident in every worktree.
The [native pool](../../crates/accord/src/solver/pool.rs) resets each
solver between queries and reapplies its resource limit. Each reply ends
with an echo containing a pool-specific random value and a query number.
A missing end marker invalidates the reply and retires the process.

**A resource limit ends a query, and a watchdog ends a hang.** The only
limit Accord gives a native solver is a count of the solver's own work
(`rlimit` for Z3, `--rlimit-per` for cvc5), which is the same on every run
of one build on one platform. Z3 also runs with one thread and fixed seeds.
The solvers get no time limit, because on a busy machine it would turn a
proof into an undecided obligation. Instead, a watchdog in Accord kills a
process that hasn't answered after 120 seconds, or after the time set with
`Solvers::with_timeout`. The reasons differ: a solver "reached its resource
limit" or "ran out of time". A killed process gives no input to replay.
A few queries that never settle spend their units so slowly that
the watchdog ends them first.

**Only a process that finished cleanly is used again.** A process returns to
the pool after `sat` or `unsat` with no error, and takes at most 150
queries. The errors that both solvers print when a script asks an `unsat`
for its model don't count, because every proof prints them. Any other ending
retires the process: `unknown` for any reason, an error, the watchdog, a
cancellation or a closed pipe. Accord kills it and starts another for the
next query. Interrupted solvers have
[answered a later query wrongly](https://github.com/Z3Prover/z3/issues/12188)
or [crashed on it](https://github.com/cvc5/cvc5/issues/13345), and nothing
shows that a reset always prevents that. The bound of 150 limits what
builds up across resets, such as the memory cvc5 retains.

**The system contains each process.** [Containment](../../crates/accord/src/solver/contain.rs)
bounds a solver whose own limits fail:

| System | Memory | What ends the solver and anything it started |
| --- | --- | --- |
| Windows | 2 GiB per process | A job object, when Accord ends the solver or dies itself |
| Linux | 2 GiB per solver and no swap, where a cgroup is delegated. Otherwise no limit | Its process group, and its cgroup if it has one |
| macOS | No limit | Its process group |

On Windows a solver starts suspended and runs only once it is in its job, and
no child inherits the job's handle. On Linux and macOS one helper process per
pool kills the remaining process groups, and removes their cgroups, if Accord
dies, however it dies. `accord run` and `accord serve` end the idle solvers
before the program starts, so it holds none of their processes or handles.

On Linux, Accord creates cgroups beside its own when the cgroup around them
lets it limit their memory and is neither a systemd slice nor the root. A
systemd service with `Delegate=yes` and `DelegateSubgroup=` provides that.
Accord never moves itself to another cgroup. It sets no address-space limit
instead, because that would count memory a solver reserves without using.
When a solver is refused memory, the reason is that it "ran out of memory".

Accord reuses Z3 processes and uses their reset replies directly only when
`z3 --version` reports `5.4.1`; any other Z3 version falls back to a fresh
process per query. The [solver tests](../../crates/accord/src/solver.rs)
compare fresh and post-reset (`A`, reset, `B`, reset, `A`) models and
`:rlimit-count` for integers, strings, sequences, datatypes, quantifiers,
uninterpreted functions, `unknown`-with-model replies and the resource
cutoff with a small budget.

A reset can
change cvc5's choice of model and the time and resources it spends.
For recursive specification queries with unfolding axioms, Accord
starts a fresh cvc5 process to avoid spending the query budget twice.
Other open-case searches use a separate set of pooled cvc5 processes
so the first search starts without a reset.
Accord asks a fresh cvc5 process once with the same limits before using
a reused process's model, `unknown` (including a reached resource or
memory limit), or unreadable counterexample. It doesn't ask again after
the watchdog ends a reused process, since the query already took all the
time it may. A `sat` model needs
no replay if Z3's input already reproduced the result. The same retry
rules apply to mutants; model-dependent mutant outcomes use a separate
ledger key so they cannot supply an ordinary receipt, while `unsat`
proofs remain shared. Crashes and `sat`/`unsat` disagreements
do not trigger retries.

The [Wasm adapter](../../crates/accord/src/solver/browser.rs) asks the
workers in sequence. The browser build currently runs cvc5 1.4.2 while
native checks run cvc5 1.5.0 (both run Z3 5.4.1). The browser's solvers
keep a 30-second time limit themselves. Both paths use the same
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
