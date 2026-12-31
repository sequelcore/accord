# Can remote CPC proofs pay for independent checking?

Registered 2026-12-30 before measurement. Exploratory subset of the
[verified CI trial](../../verified-ci-architecture.md#experiment).

On Windows with cvc5 1.5.0, what fraction of unsatisfiable queries produce
complete CPC proofs, how much does writing them cost, and how much faster
is independent checking than solving again?

**Decision.** Go only if at least 95% of baseline unsat queries check,
median generation overhead is at most 35%, and median checking speedup is
at least 2x in the same configuration. Otherwise, including missing evidence,
No-Go. Keep contract-based reuse and local or ephemeral caches.

**Method.** Capture every paired solver request from cold cross-checks of
wc and e2-scorer at 8e8d13d, retaining duplicates. Replay each script once
per arm in fresh processes with MBQI, 3,000,000 resources per query and a
30 second wall limit. Rotate arm order by query. Compare default solving,
safe solving, CPC dumping and safe CPC dumping. Include startup and output.
On baseline unsat queries report median paired percentage change against
default solving for successful runs. Count output, trust-free candidates
and proofs accepted by Ethos against original assertions with proof of false
required. Measure baseline time divided by check time for accepted proofs
only. Report pooled and per-program results.

**Already known.** The design records one unchecked proof. Pinned help lists
CPC as a format, not a proof mode. Use --dump-proofs (CPC by default)
because safe mode restricts explicit format selection.
