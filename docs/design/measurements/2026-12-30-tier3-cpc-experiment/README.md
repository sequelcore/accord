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

## Run on 2026-12-30

Registration commit `3b1dfa6`. A temporary release build of `8e8d13d`
saved the SMT-LIB string on entry to `Pool::answers` for each paired
request. Run `accord check conformance/programs/<program> --cross-check`
with disk reuse disabled (`ACCORD_LEDGER=0`), Z3 5.4.1 and cvc5 1.5.0.
The sample includes mutation and openness queries. In-memory hits and
single-solver requests never enter that function.

The scorer verified 305 obligations and passed 122 examples. The wc check
exited 3 with incomplete standing despite 395 proved obligations and 82
passing examples. For example, its position contract permits two results
for the same input. Both captures had zero ledger hits.

Replay through the first `(check-sat)`, dropping subsequent requests for
model values and reasons for unknown. Use `--mbqi --rlimit-per=3000000`
and rotate the four combinations of `--safe-mode=safe` and `--dump-proofs`
by capture index. Strip the outer proof list. Load the
[cvc5 1.5.0 signatures](https://github.com/cvc5/cvc5/tree/cvc5-1.5.0/proofs/eo/cpc)
(Cpc and CpcExpert) with
[Ethos 0.3.0](https://github.com/cvc5/ethos/releases/tag/ethos-0.3.0).
Pass the replay file as `--reference` and require `--require-proof-of-false`.
Count only exit zero with exactly `correct` and no trust, undefined or
sorry rule. A printed proof alone says nothing about acceptance.

## Results

**No-Go for a remote proof cache.** Neither configuration met any threshold.
Keep contract-based reuse and local or ephemeral caches.

| Program | Queries | Unsat | Sat | Timeout | Safe solve change |
| --- | ---: | ---: | ---: | ---: | ---: |
| wc | 3,402 | 2,610 | 791 | 1 | -2.82% |
| e2-scorer | 667 | 496 | 171 | 0 | -6.32% |
| Combined | 4,069 | 3,106 | 962 | 1 | -3.46% |

| Program | Mode | CPC output | Ethos accepted / unsat | Generation overhead | Solve / check |
| --- | --- | ---: | ---: | ---: | ---: |
| wc | CPC | 2,609 | 0 / 2,610 | +56.35% | No accepted proofs |
| wc | Safe CPC | 2,609 | 0 / 2,610 | +57.67% | No accepted proofs |
| e2-scorer | CPC | 496 | 4 / 496 | +53.96% | 0.20511x |
| e2-scorer | Safe CPC | 496 | 4 / 496 | +54.55% | 0.17442x |
| Combined | CPC | 3,105 | 4 / 3,106 | +55.90% | 0.20511x |
| Combined | Safe CPC | 3,105 | 4 / 3,106 | +57.39% | 0.17442x |

Each mode emitted candidates for 99.97% and checked 0.129%. No candidate
matched the three excluded rule names. One wc query timed out in all arms.
Another was unsat in both solve arms and timed out in both dump arms.
The latter counts against coverage and contributes no generation timing.

Ethos exited abnormally (Windows status 3221226505) on 3,101 candidates
per mode. Diagnostics included a record constructor where a type was
expected and assumptions that Ethos could not match to the reference.
These failures measure integration coverage. They do not establish that
cvc5 produced invalid proofs. Both modes checked the same four scorer
queries. The speed ratios describe only those four.

**Limits.** The host was busy. The scorer ran serially and wc used four
workers, with overlapping runs and builds. One observation per arm includes
process startup, signature loading for checks and scheduling noise. Median
default solve time was 141.92 ms for wc and 56.52 ms for the scorer.
Treat paired ratios as exploratory. Earlier partial debug exports and
checker setup probes on four wc queries were excluded. The measured sample
uses only complete release captures. The checker was the Windows release,
not the source revision in cvc5's build helper. This trial does not test
untrusted input handling, other checkers or the full stage 19 corpus.
