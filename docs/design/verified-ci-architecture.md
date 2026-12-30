# Fast CI that never accepts stale evidence

**Status: Proposal.** This page describes how `accord` could make CI fast for
projects written in Accord. Except where it says "today", nothing here is
implemented. The maintainers approved starting tier 1 on 2026-12-30. Tiers 3
and 4 need their experiments first.
Research cutoff: 2026-12-30. Accord baseline: `1a67544`.

CI repeats work because it can't tell what a change affects, or can't trust a
result computed elsewhere. Accord knows a definition's exact dependencies,
and a proof can carry evidence that another program checks. The design uses
both, in four tiers:

| Tier | What CI avoids | Why that is sound | State |
| --- | --- | --- | --- |
| 1 | Running a pure test again | Nothing the test can reach has changed | Approved to start |
| 2 | Proving callers again after a body changes | A caller's proof uses the callee's contract, not its body | Works today |
| 3 | Solving a query another machine solved | A local checker validates the proof | Needs an experiment |
| 4 | Running a caller's pure test after a body changes | The contract admits only one result | Shadow mode only |

**One rule governs all four:** a missing, damaged, unknown or unsupported
entry costs time. It never produces a pass.

## Evidence and its limits

The design rests on nine repositories read at fixed revisions, and on a review
of papers and engineering reports from 2020 to 2026. No system was
benchmarked for this record.

A claim marked `REVIEW` comes from that review and wasn't checked at its
source. It motivates a design choice and decides none.

| Repository | What it does | What Accord takes |
| --- | --- | --- |
| [Blood](https://github.com/anomalyco/blood/tree/96b3a94cf84f3e6260c42f46ab71500ba87c447f) `96b3a94cf` | Stores each passing test under a key of everything it reaches. Tests that reach the host always run | The key's shape; failures are never stored |
| [Carnage](https://github.com/stefanpenner/carnage/tree/b69174546c024f01318d12953f780e6599b43a0c) `b691745` | Selects Rust tests from a diff | Counting what ran ([#90](https://github.com/stefanpenner/carnage/issues/90)) |
| [Silk](https://github.com/silk-lang/silk/tree/7507ed476017bbaabf827ca9482e24988452f765) `7507ed476` | Records the files and environment a test read | A trap: it hashes inputs after the test, so a file changed during the run gets the wrong hash |
| [Lean 4](https://github.com/leanprover/lean4/tree/20aefb16f180be7ba07a243ad45dcabc1a5e901b) `20aefb16f1` | Uploads build artifacts with `If-None-Match: *` | Objects that can't be overwritten |
| [SPARK](https://github.com/AdaCore/spark2014/tree/8c2983873a5d84865fcc7c95dd3f909e16f97be2) `8c2983873a` and [Why3](https://github.com/AdaCore/why3/tree/33f48883c6f7a01a8fa585601e1ba76aa21a9c18) `33f48883c` | Shares prover verdicts through a memcached server or a folder | Keys made from the query; a scheduled cold run |
| [F*](https://github.com/FStarLang/FStar/tree/35b4caef7f0f66b245b955a1baa2de1f22212a62) `35b4caef7` | Reuses `.checked` modules. It removed unsat-core hints | Hints must pay for themselves |
| [Verus](https://github.com/verus-lang/verus/tree/7ade77e070e831c5eeea3ce601da23b229a44777) `7ade77e0` and [Dafny](https://github.com/dafny-lang/dafny/tree/2dbd9b25482c0012d2c2c3d2a60a340f9463d60f) `2dbd9b254` | The study found no shared cache of individual proofs in their CI | A gap to fill, not a design to copy |

What the primary sources say:

- **A signature doesn't make a key complete.** A replay of 714 public
  pipelines found that reuse by declared dependencies avoided 83.4% of stage
  runs and reused a stale stage in 3.3% of commits. Adding each stage's static
  imports cut that to 0.4% while avoiding 81.6%. "A dependency the policy
  never declared passes every gate"
  ([arXiv:2610.27672](https://arxiv.org/abs/2610.27672), abstract).
- **An environment variable can change a proof artifact.** Mathlib's shared
  cache differed from a source build in 19 of 36,124 files because one tactic
  read `CI`. Rebuilding with `CI=true` reproduced the cached files
  ([mathlib4#47606](https://github.com/leanprover-community/mathlib4/issues/47606)).
- **A shared wrong pass reaches everyone.** Buck2 doesn't cache test results.
  A contributor explains that with a shared action cache "an incorrect signal
  has cost beyond the individual"
  ([buck2#183](https://github.com/facebook/buck2/issues/183)).
- **A test filter can match nothing and succeed.** Carnage #90 fixed an
  `--exact` filter that ran no tests and exited 0.
- **Proof caching works in practice.** One SPARK project went from about 23
  minutes cold to under a minute when no query was new. Pull requests can read
  its cache and not write it, and "a nightly job purges all caches, reproves
  from scratch"
  ([AdaCore, August 2026](https://www.adacore.com/blog/memcp-token-efficient-multi-project-multi-surface-external-memory-for-ai-agents-written-in-spark-silver)).
- **Proofs can be unstable.** Mariposa found 2.6% of queries unstable under
  changes that don't affect their meaning, and up to 5.0% in one project
  ([FMCAD 2023](https://www.andrew.cmu.edu/user/bparno/papers/mariposa.pdf)).
- **Statistical selection misses failures.** Meta's method reports over 95% of
  individual test failures and over 99.9% of faulty changes
  ([arXiv:1810.05286](https://arxiv.org/abs/1810.05286)). The remainder is why
  no tier here uses prediction.

## Tier 1: cache pure test verdicts

An [`example`](../syntax.md) can't call a function with effects or a runtime
operation, so its result depends only on code. Today
[every check runs every example](../receipt.md#cache-and-freshness). Tier 1
stores a pass and reuses it while its key matches.

### The key

The key is a SHA-256 over a domain tag, such as `accord.example-verdict.v1`,
followed by these fields. Each field is written as its tag, its length and
its bytes. Without lengths, two different lists of fields can produce the
same bytes.

| Field | Why it is needed |
| --- | --- |
| The example: call, arguments and expected value | It is the claim |
| The replay hash of the called function | It covers every reachable **body** |
| Runtime types and the providers bound, with their bodies | Another [provider](capability-and-provider-boundary.md) can give another result |
| The compiler's hash | It contains the parser, checker and interpreter |
| The engine and its version | A pass in one engine says nothing about another |
| The target, for an engine that depends on it | The same reason |
| Every `ACCORD_*` setting that can change a result | A setting that isn't classified turns caching off for the run |

Three details decide soundness:

- **The definition hash isn't enough.** It links callees by contract, so a
  changed callee body leaves it unchanged. The key uses the `Replay` view in
  `identity/structural.rs`.
- **An empty effect list doesn't prove determinism.** `items`, `sha256` and
  `utf8` are runtime operations with no declared effect. `may_vary` in
  `identity.rs` finds them through any number of calls.
- **Solver hashes stay out.** An example runs in the interpreter, so a solver
  upgrade doesn't affect it.

The test process starts with an empty environment plus an explicit list.
Hashing the variables someone remembered would repeat Mathlib's mistake.

### What is stored

Only a pass is stored. Failures, timeouts and stops always run again. Entries
go in the authenticated local store that
[check manifests](../receipt.md#cache-and-freshness) use.

A test with an effect, a foreign call, a clock, randomness, a process or a
live database always runs. Caching these would need an operating-system
sandbox that observes every input. That is outside this proposal.

**Verdicts stay on the machine that produced them.** A verdict has no
certificate, so a remote one would be trusted because of who wrote it. A fresh
CI runner therefore gains nothing from tier 1 between runs. It gains within a
run, and developers and agents gain on every edit. Sharing verdicts signed by
`main` is a separate decision.

### Every selected test is accounted for

```text
selected == executed + cached + skipped
```

The receipt and the summary report all four numbers. The command fails when
they don't add up, when a filter matches nothing, or when an engine reports a
different number of tests than it was given. `skipped` is always 0 before
tier 4. A cached or skipped test is never counted as executed.

### Check

Plant one fault for each field of the key, plus a truncated entry, a
forged entry and an entry copied from another machine. Each must cause the
test to run. **One false pass rejects the key.** An unchanged second run must
execute no pure example.

## Tier 2: keep callers' proofs when a body changes

This works today. A caller's proof assumes the callee's contract and never
reads its body ([row 7](native-code-constraints.md#decide-these-before-the-stage-that-needs-them)).
Structural identity, merged in
[#312](https://github.com/sequelcore/accord/pull/312), links callees by
contract hash. After a body changes:

- that function's obligations are proved again;
- its callers' proofs stay current while the contract hash is unchanged;
- a counterexample that was replayed through the old body isn't reused, since
  its key also holds the callees' bodies.

**Contract preservation doesn't preserve test results.** Under
`ensures result >= 0`, a new body can return 7 where the old one returned 42.
Every caller's proof still holds, and a test that expects 42 now fails. Tier 1
therefore keys on bodies and tier 2 on contracts. Tier 4 handles the one case
where the two coincide.

## Tier 3: share proofs without trusting the cache

Today the [ledger](../receipt.md#cache-and-freshness) authenticates entries
with a secret kept on one machine. Copying that secret into CI would let a
pull request forge proofs. Signing entries with a public key says who wrote an
entry. It doesn't say the entry is right.

Tier 3 stores a **proof certificate**, and every reader checks it. A hostile
cache can then cause a miss, and nothing worse.

### Who produces and checks a certificate

| Tool | Role | Trusted for |
| --- | --- | --- |
| cvc5 in safe mode | Solves the query and writes a proof in the Cooperating Proof Calculus (CPC) | Nothing |
| [Ethos](https://github.com/cvc5/ethos) | Checks certificates on pull requests | Its C++ code and the CPC rules |
| [Logos](https://github.com/cvc5/logos) | Checks certificates for releases | Lean's kernel and compiler, its unverified parser and its model of SMT-LIB |
| Z3 | Finds counterexamples and suggests a smaller query | Nothing |

Safe mode turns off features that lack "full proof and model support". Over 59
SMT-LIB logics, all without floating point, cvc5 in this mode wrote "fully
fine-grained proofs" for every problem it solved with proofs enabled. Ethos
accepted 98.9% within the time limit; most of the rest were cvc5 timeouts
([CAV 2026, section 5](https://hanielbarbosa.com/papers/2026cav.pdf)).

Logos is written in Lean with a proof that what it accepts is unsatisfiable.
Its README also says it "is not meant for checking proofs at scale" and
recommends faster checkers, [Kairos](https://github.com/cvc5/kairos) and
[Pathos](https://github.com/daniel-larraz/pathos). The experiment measures
Logos on a full release corpus. If it is too slow, choosing one of those is a
new decision.

An unsat core from Z3 is a hint. Proving a subset of the assertions
unsatisfiable proves the whole set unsatisfiable. The certificate must
therefore assume only assertions of the original query, and Z3's answer adds
no trust. Hints must also save time: F* removed its hints and unsat cores
([`CHANGES.md`](https://github.com/FStarLang/FStar/blob/35b4caef7f0f66b245b955a1baa2de1f22212a62/CHANGES.md#L783)).

### This changes what "proved" rests on

Today an obligation is proved only when
[Z3 and cvc5 agree](../checking.md#outcomes). A certificate replaces that
agreement with one solver and an independent checker. That is a change to a
[roadmap decision](../../ROADMAP.md#decisions), so it needs its own approval
after the experiment. Until then a certificate is extra evidence and both
solvers still decide.

If it is approved:

- The receipt reports `certified` separately from `agreed`, with the checker
  and its hash.
- A Z3 model that contradicts a checked certificate leaves the obligation
  undecided and raises an alarm. Disagreement never becomes a proof.
- A certificate covers one query. Parsing Accord and generating the query stay
  trusted, and [withheld outcomes](../checking.md#blocked) are still computed
  on every check.

Only an `unsat` answer has a certificate. A cached counterexample is
an input that the interpreter replays, as it does today.

### Checking a hit

1. Generate the query locally from source. Never download it.
2. Compute the key: a domain tag, the exact query, the encoding version, and
   the hashes of cvc5, its options, the checker and the CPC rules, each with
   its length.
3. Download with limits on the compressed and expanded sizes. Decompress with
   zstd.
4. Reject any command outside a short list: declarations, definitions,
   assumptions and proof steps.
5. Run the checker with the **local** query as its reference and the pinned
   CPC rules, and require a proof of `false`.
6. Accept only the answer `correct` with a successful exit. Treat
   `incomplete`, a timeout, a crash or anything else as a miss, and solve the
   query.

Step 4 matters. The
[Ethos manual](https://github.com/cvc5/ethos/blob/ea487f3da6424b92acd068e5611fc6e10c732962/user_manual.md)
says rules can be declared only in signature files, "which proof files may
include via `include`". They can also set options, and `(reset)` "disables the
checks enabled by a previous `reference` command". An unscreened certificate
could load a rule that proves anything or detach the proof from the query.

Step 5 uses `--reference`, which makes Ethos check that every assumption is an
assertion of the given file, and `--require-proof-of-false`. By default Ethos
"does not impose any requirements on _what_ was proven". The
[Logos README](https://github.com/cvc5/logos) says it doesn't compare a proof
with an original input, so Accord must compare the assumptions itself.

### The store

- **Pull requests can only read.** The job has no write credential, including
  for branches of the same repository.
- **Only `main` writes,** after the merge and with short-lived credentials.
- **Objects are write-once.** Uploads send `If-None-Match: *`, as
  [Lake does](https://github.com/leanprover/lean4/blob/20aefb16f180be7ba07a243ad45dcabc1a5e901b/src/lake/Lake/Config/Cache.lean#L641).
- **A nightly job starts empty.** It solves every query with both solvers,
  writes a new generation and compares it with the old one. Any difference in
  outcome is an alarm.
- **The nightly job also perturbs queries.** It renames symbols, reorders
  assertions and changes seeds, as Mariposa did. It reports unstable proofs
  that a warm cache would hide.
- **Certificates contain the query.** A private project needs a private store.

Proofs don't depend on the platform that will run the program, so one Linux
job can check them. Windows and macOS jobs still test generated code and the
runtime.

### Costs to measure first

Times relative to solving without a proof, from Table 1 of the CAV 2026
paper:

| Queries | Solve and write proof | Solve, write and check | Average steps |
| --- | --- | --- | --- |
| Without quantifiers: functions, arrays, datatypes (QF+UF) | 4.12x | **15.85x** | 22.7k |
| Without quantifiers: arithmetic | 2.58x | 4.04x | 19.0k |
| Without quantifiers: strings | 1.75x | 2.77x | 0.5k |
| With quantifiers and functions, datatypes or arrays | 2.44x | 3.12x | 2.2k |
| All | 5.11x | 7.11x | 6.1k |

- **A hit can be slower than solving.** Subtracting the paper's cumulative
  times gives a rough cost of checking alone. For quantified queries it is
  about half the solving time (19.2k s against 40.8k s). For QF+UF it is about
  nine times the solving time (61.1k s against 6.8k s). The sets of solved
  problems differ slightly, so these are estimates.
- **Safe mode is slower.** The paper reports 17.1% on average and 9.9% when
  quantifier-free bit-vector queries are left out. It solved 153,188 problems
  against 156,407 with default settings. Accord's own queries may differ.
- **Certificate sizes are unknown.** The paper reports steps, not bytes. The
  review found 3.2 to 44.4 MB per family for an older format (`REVIEW`).
- **Checkers have bugs.** One audit reports soundness defects in three proof
  checkers and five solvers, Z3 among them
  ([arXiv:2611.28704](https://arxiv.org/abs/2611.28704), abstract).

A small trial for this record used Accord's pinned cvc5 1.5.0 on Windows. One
query with quantified sequences, a datatype and integers was solved with
`--safe-mode=safe --mbqi --rlimit-per=3000000 --dump-proofs`. It gave a
5,015-byte certificate with no trust step. Setting `--proof-format-mode=cpc`
was rejected in safe mode, where CPC is already the default. The certificate
wasn't checked with Ethos or Logos. One query shows that the pinned build has
these options. It says nothing about coverage or cost.

### Experiment

This extends the trial in
[#231](https://github.com/sequelcore/accord/issues/231), which stage 19 plans.
Take every query from `wc`, both E2 programs and the command guard. Measure
default and safe-mode solving, proof writing, checking with each checker, and
size before and after zstd. Group results by theory.

| Question | Reject tier 3 if |
| --- | --- |
| Is it sound? | Any planted fault is accepted: a corrupted certificate, one for another query, an extra assumption, an `include`, a trust step, a truncated or oversized object, or a missing checker |
| Is it complete enough? | Safe mode loses an obligation that is proved today and the loss can't be reported as a plain miss |
| Is it worth it? | Checking all certificates takes longer than solving all queries with both solvers |

If only one group of queries is slower to check, that group is always solved.
The choice depends on the query's theories, never on the cache's answer.

## Tier 4: skip a test when the contract fixes the result

Suppose a function's old and new bodies are both proved against one contract,
and that contract admits a single result for each input. Then callers get the
same values from either body, and a pure caller's test can't change its
outcome.

Accord already searches for a second permitted result.
`Openness::Determined` means that both solvers found none. The clearest case
is a contract that names the answer:

```accord excerpt
fn total(xs: List<i64>) -> i64
    requires sum_fits(xs)
    ensures result == sum_spec(xs)
{
    fast_total(xs)
}
```

A test may be skipped only when **all** of these hold:

1. The function, every changed definition it reaches and the test's other
   callees are pure, and `may_vary` is false for each.
2. The contract hash is the same before and after, and so is every spec
   function it uses.
3. Both bodies are **verified**, with current evidence and nothing withheld.
4. The result is `Determined`, and the contract declares no `open when`. The
   search leaves out inputs that an `open when` covers, so `Determined` alone
   doesn't cover them.
5. The compiler, runtime, engine and target are unchanged.
6. The test passed with the old body under a valid tier 1 key.
7. The test observes only the returned value. It has no assertion about time,
   memory or stack depth.

Never skip:

- a test of a contract that permits more than one result, such as
  `ensures result >= 0`;
- a test that crosses a foreign, effectful or process boundary;
- any test after a compiler, runtime or solver upgrade;
- a function's own examples, which show that its contract means what its
  author intended;
- end-to-end tests.

**The cost is independence.** A test that runs in the interpreter can expose a
wrong proof. Skipping it trusts the solvers and the query generator with the
answer. The nightly run executes every test for this reason.

### Shadow mode first

The first version skips nothing. It records which tests it would skip, runs
them anyway and compares. It replays past changes to Accord's own programs and
adds planted changes: an underspecified contract, an `open when`, an unproved
new body, a changed spec function, and a hidden runtime call.

**One mismatch refutes the tier.** Without a mismatch, it is still rejected if
the skipped tests cost less than deciding which to skip. Pure examples are
fast, so that is a likely result. The review found no industrial CI system
that skips tests this way (`REVIEW`). Turning it on needs a separate approval
and an explicit setting.

## What CI runs

| When | Runs | Cache access |
| --- | --- | --- |
| Local edit | Changed proofs; pure tests whose key changed; every effectful test selected | Reads and writes the local store |
| Pull request | The same, with certificates checked by Ethos | Reads the shared store |
| Merge to `main` | The same | Reads, then writes certificates |
| Nightly | Everything, from an empty cache, with both solvers and perturbed queries | Writes a new generation |
| Release | Everything, with new certificates checked by Logos | Reads none |

Tiers 1 and 3 won't speed up most changes to Accord's own compiler. The
compiler's hash is part of the test key, so changing the compiler misses.

## Order of work

1. **Tier 1.** It needs no new syntax and tests the key design. It overlaps
   stage 18 of the [roadmap](../../ROADMAP.md), which owns repeated work.
2. **The tier 3 experiment,** with stage 19's certificate trial.
3. **The decision on what "proved" rests on,** using that result.
4. **The shared store,** only if the decision accepts certificates.
5. **Tier 4 in shadow mode,** after tier 1 has recorded enough changes.

## Alternatives rejected

- **A signed cache of verdicts for proofs.** A trusted writer with an
  incomplete key signs a wrong result correctly.
- **Sharing the ledger's secret with CI.** Any job that can read it can forge
  an entry.
- **Choosing tests by prediction.** It accepts a known rate of missed
  failures.
- **Sampling cache hits as the main defense.** A rare stale hit can survive
  many samples. Sampling is useful beside a complete key and a nightly run.
- **Caching effectful tests.** Accord can't see what a process, a server or
  foreign code read.
- **Certificates from Z3.** The review found no external checker that covers
  Accord's combination of theories (`REVIEW`).
