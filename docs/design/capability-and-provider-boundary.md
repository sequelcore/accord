# Capabilities and providers

**Status: partly implemented.** Capabilities, Accord providers, bundles,
`bind` and examples with bindings are in the compiler, for `accord check` and
`accord run`; [Effects and input](../effects.md#capabilities-and-providers)
owns their rules. The rest is a **proposal** the compiler doesn't accept:
foreign providers and their artifacts, host authorities beyond today's
effects, setup and release, laws, binding receipts, generated code and the
migration of `runtime fn`. The maintainers approved recording the design,
running the [experiment](#the-experiment) and the choices under
[Approved decisions](#approved-decisions) on 2026-12-30.
Research cutoff: 2026-12-30. Accord baseline: `1a67544`.

[`runtime fn`](../effects.md#runtime-declarations) names an operation
that only Accord's own runtime can implement. This design replaces it with
three declarations: a **capability** says what an operation promises, a
**provider** implements it, and one **`bind`** at the root package chooses
the provider for the whole program.

Two rules carry the design:

- A provider written in Accord proves the operation's `ensures`. A provider
  written in another language has it checked on every call. Neither is
  assumed.
- An `example` can bind only providers written in Accord. Every example is
  therefore deterministic and its result can be cached.

## The problem

A program should be able to use an audited cryptography library without
rewriting it, and a test should be able to replace the clock. Accord
supports neither from source:

- **The provider is fixed.** `provided()` in `run.rs` is a Rust array of the
  operations the runtime implements. A program can't choose another
  implementation.
- **Accord maintains its own SHA-256.** `sha256_hex` in
  `accord-runtime/src/os.rs` is written by hand. Growing the runtime this way
  means writing and auditing every library Accord programs need.
- **Results are trusted.** The interpreter uses the value a runtime operation
  returns without checking it. The receipt says so with the
  [`valid_values` assumption](../receipt-json.md#trusted-operations-and-axioms).
- **Effectful code has no examples.** `check.rs` rejects an example of any
  function that has effects.

Proofs aren't the obstacle. A caller's proof already knows only the
operation's result type. The test
`one_caller_holds_its_policy_against_the_real_and_a_scripted_file_size`
runs one checked caller against the real `file_size` and a scripted one, and
finds identical obligations. What is missing is a way to write that
replacement in Accord.

## What six references do

Each was read at the revision shown. No reference was run or benchmarked for
this record.

| Reference | How a provider is chosen | Foreign code | What Accord takes | What Accord leaves |
| --- | --- | --- | --- | --- |
| [Blood](https://github.com/anomalyco/blood/tree/96b3a94cf84f3e6260c42f46ab71500ba87c447f) `96b3a94cf` | `provide` blocks, scoped to a region of code | C symbols from pinned archives | Test cacheability derived from what a test can reach; pinned artifacts | Scoped blocks, which make the provider depend on the call path |
| [Roc](https://github.com/roc-lang/roc/tree/165cc5e1102f1ef3e47721bff4d78ffdb63eb883) `165cc5e110` | One platform per application | C ABI with generated glue | One choice per program; generated adapters | One platform that supplies everything |
| [Koka](https://github.com/koka-lang/koka/tree/90d7cf7f34da82ea38839b238e4009830959609c) `90d7cf7f` | The nearest enclosing handler | `extern` per backend | Operations that return exactly once | Handlers, resumptions and evidence lookup |
| [Effekt](https://github.com/effekt-lang/effekt/tree/1d31013d2d1b5a7c30f0bbbbfd5faf2d5104861c) `1d31013` | A capability passed lexically | `extern` per backend | Capabilities named in signatures | Capabilities as values |
| [Component Model](https://github.com/WebAssembly/component-model/tree/7f5344b11428c84e80c0783012faf44fecdfc3e4) `7f5344b` | Composition of imports and exports | Typed values and handles; memories stay separate | Loans that last one call; isolation as a stated property | WIT as the source language, since it can't state contracts |
| [Effect](https://github.com/Effect-TS/effect/tree/b61893d8a087dc9987f6dc157ce21fa456587e6d) `b61893d` | `Layer` values composed at run time | JavaScript | Dependencies between providers, scoped setup and release, one shared instance | `Layer`, `Context` and `MemoMap` as run-time values |

Effekt is a language and Effect is a TypeScript library. They are unrelated
projects with similar names.

The evidence that shaped the rules:

- **Cacheability can be derived.** Blood gives each test a tier from the
  code it reaches. A test that reaches the host or a foreign service is
  `HostEffectful` and its result is never stored
  ([`test_schema.blood`](https://github.com/anomalyco/blood/blob/96b3a94cf84f3e6260c42f46ab71500ba87c447f/compiler/query/close/test_schema.blood#L15-L43)).
- **An audit covers one artifact.** Blood's AWS-LC package says upstream is
  maintained separately while its own "bindings and `crypto_shim.c` are
  unaudited"
  ([README](https://github.com/anomalyco/blood/blob/96b3a94cf84f3e6260c42f46ab71500ba87c447f/pkg/crypto/awslc/README.md)).
  A single `audited` flag would hide that.
- **Sharing an interface isn't sharing behavior.** The same README says its
  Ed25519 verifier and `crypto.Unaudited` treat some public keys
  differently. Properties an interface can't state need tests.
- **Hand-written layouts fail silently.** Of hand-written glue, Roc says
  "nothing would warn you if it got one wrong"
  ([`platforms.md`](https://github.com/roc-lang/roc/blob/165cc5e1102f1ef3e47721bff4d78ffdb63eb883/docs/langref/platforms.md)).
  Accord generates every adapter.
- **Almost all operations return once.** Koka says that "almost all
  operations in practice turn out to be _tail-resumptive_", and that
  evidence passing gives them a cost close to a virtual call
  ([tour](https://github.com/koka-lang/koka/blob/90d7cf7f34da82ea38839b238e4009830959609c/doc/spec/tour.kk.md#L1104)).
  Accord has no resumptions, so a provider known at compile time needs no
  lookup.
- **Providers depend on other providers.** Effect's `Layer<ROut, E, RIn>`
  records what a layer provides, how its construction fails and what it
  requires
  ([`Layer.ts`](https://github.com/Effect-TS/effect/blob/b61893d8a087dc9987f6dc157ce21fa456587e6d/packages/effect/src/Layer.ts#L54-L60)).
  Its `MemoMap` shares one instance. Accord can settle both at compile time.

## The design

The experiment may change the spelling of the fragments below. It must not
change the rules.

### Settled in the first implementation

- **A provider's authorities follow `/`,** as a foreign provider's do:
  `provider Host for Log / { stdout } { … }`. `needs` lists only
  capabilities.
- **The state of a `pub` provider is `pub`,** since an importer writes its
  first value.
- **`Reply<S, V>` is built in** and known only inside a provider that keeps
  a state.
- **A witness must be proved, not only present.** A provider counts for its
  capability's `ensures` once its proof rests only on promises already shown.
  Two providers that need each other's capability never count.
- **[Receipt version 19](../receipt-json.md)** lists an operation in
  `runtime_dependencies` and has no bindings.

### Capability

A package declares what its operations take, return and guarantee:

```accord excerpt
// package crypto
pub capability Crypto {
    fn sha256(bytes: Bytes) -> Text
        ensures length(result) == 64
}
```

A caller names the capability in its effect list. It never names a provider:

```accord excerpt
fn receipt_id(body: Bytes) -> Text / { Crypto }
    ensures length(result) == 64
{
    sha256(bytes: body)
}
```

The proof of `receipt_id` uses the operation's `ensures` and nothing else.
Each call remains a value of its own, as a runtime call is today. Two calls
with equal arguments aren't assumed equal.

### Provider

A provider written in Accord has bodies, and both solvers must prove each
operation's `ensures` for every argument its `requires` admits:

```accord excerpt
// package crypto
pub provider Zeros for Crypto {
    fn sha256(bytes: Bytes) -> Text {
        "0000000000000000000000000000000000000000000000000000000000000000"
    }
}
```

A foreign provider names an artifact and the host authorities it claims to
need. An empty list claims none:

```accord excerpt
// package crypto_awslc
pub provider AwsLc for crypto.Crypto = foreign "crypto_awslc" / {}
```

The artifact's path, SHA-256 and ABI version for each target belong in
`accord.toml`. A mismatch stops the build.

A provider that keeps state returns its next state with each reply. A test
clock is then an ordinary function over a record:

```accord excerpt
// package clock
pub capability Clock { fn now_ms() -> i64 }

pub record Ticks { now: i64 }

pub provider Ticking(s: Ticks) for Clock {
    fn now_ms() -> Reply<Ticks, i64> {
        let next = if s.now < 1000000000 { s.now + 1000 } else { s.now }
        Reply { state: Ticks { now: next }, value: s.now }
    }
}
```

In the first version a stateful Accord provider binds only in examples.

### Dependencies, setup and release

A provider lists the capabilities it needs. This is Effect's `RIn`, resolved
by the compiler:

```accord excerpt
pub provider Https for HttpClient needs { Tls, Clock } {
    // operations call Tls and Clock through their contracts
}
```

- **The graph is static.** The compiler builds the whole graph at `bind`. A
  missing dependency or a cycle is a compile error that names the path.
- **Proofs stay modular.** A provider's proof uses the `ensures` of what it
  needs, never the provider bound to it.
- **One instance is shared.** A provider bound once is set up once, however
  many providers need it. No run-time table decides this.
- **Setup and release are scoped.** A provider that owns a resource declares
  how to acquire and release it. Setup follows dependency order before
  `main`. Release runs in reverse order at a normal exit. If setup fails,
  `main` doesn't start and providers already set up are released.
- **Authority and determinism propagate.** A provider has the authorities of
  everything it needs, and the least deterministic class among them.

### Bundle and bind

A bundle names a set of bindings so that programs and examples don't repeat
it. The root package makes the only choice for the program:

```accord excerpt
bundle Production {
    Crypto = crypto_awslc.AwsLc,
    Clock = std.host.Clock,
}

bundle Fixed {
    Crypto = crypto.Zeros,
    Clock = clock.Ticking(Ticks { now: 0 }),
}

bind main with Production

example receipt_id(body: [1, 2]) with Fixed
    == "0000000000000000000000000000000000000000000000000000000000000000"
```

- Each capability the program reaches has exactly one provider. A missing or
  repeated binding is an error, including a repeat between two bundles.
- There is no default provider, no override order and no choice at run time.
- Only the root package binds. An imported package can declare capabilities,
  providers and bundles.

## Rules

### Effects have two levels

A function lists **capabilities**. This set is open, since any package can
declare one. A provider lists **host authorities**. This set is closed:
today's [effects](../effects.md#effects) plus clock, randomness and network.

A reader learns what a function asks for from its signature, and what the
program can touch from its bindings. Reading and writing files stay separate
capabilities. `input` stays a language effect because `fold` uses it.

### `ensures` is proved or checked

| Provider | `ensures` | Type, range, variant, length and valid `Text` |
| --- | --- | --- |
| Accord | Proved by both solvers | Guaranteed by the language |
| Foreign | Checked on every call by a generated adapter | Checked on every call by the same adapter |

A failed check stops the run with exit 4 before Accord code sees the value.
A `fold` already treats a chunk that breaks its event's `requires` this way.
The receipt moves `valid_values` from assumed to checked for foreign
providers, so the trusted base shrinks.

Two consequences:

- **A checked `ensures` must be computable.** The adapter evaluates it on the
  arguments and the result. A clause the adapter can't evaluate prevents a
  foreign binding. It is never skipped.
- **No proof removes an adapter check.** The value crosses a
  [boundary](native-code-constraints.md#check-at-the-boundary-prove-inside-the-core),
  so condition 4 for using a proved fact doesn't hold there.

The adapter generator is trusted and tested. It isn't proved.

### No impossible contracts

`ensures false` would make every caller's proof vacuous. A capability with an
`ensures` is therefore rejected until an Accord provider in the same package
proves it. That provider shows that a valid result exists for every admitted
argument. It is also the first test provider.

### Laws are tested

A property across several calls, such as `open(seal(x)) == x`, can't be
checked on one call. A `law` states it:

```accord excerpt
law round_trip for Sealer(x: Bytes) {
    open(seal(x)) == x
}
```

An Accord provider runs a law on examples. A foreign provider runs it against
the exact artifact, and the receipt records that artifact's hash. The
outcome is `tested`. No proof may use a law as a fact.

### Determinism is derived

| Class | When | What it permits |
| --- | --- | --- |
| `closed` | Written in Accord and reaches no host authority | Binding in examples; caching their passes |
| `claimed` | Foreign and declares no authority | Nothing; the receipt shows it |
| `open` | Has or needs a host authority | Nothing |

No source annotation can raise a class. `claimed` permits nothing because
Accord can't verify what foreign code does. The
[CI proposal](verified-ci-architecture.md#tier-1-cache-pure-test-verdicts)
owns the cache key.

## Proposed binding receipts

This proposal changes two parts of the [current receipt](../receipt-json.md).

Each definition gets `capability_dependencies[]` in place of
`runtime_dependencies[]`. It names the capability, the operation and the
contract hash, and never a provider. Changing a provider therefore changes
no definition hash.

Bindings belong to the program:

```json
{
  "programs": [{
    "entry": "main",
    "image_hash": "…",
    "bindings": [{
      "capability": "crypto.Crypto",
      "contract_hash": "…",
      "provider": "crypto_awslc.AwsLc",
      "kind": "foreign",
      "determinism": "claimed",
      "authority": [],
      "needs": [],
      "isolation": "in_process",
      "artifacts": [
        { "role": "library", "version": "…", "sha256": "…" },
        { "role": "shim", "sha256": "…" }
      ],
      "checked": ["valid_values", "ensures"],
      "tested": [{ "law": "nist_vectors", "artifact_sha256": "…" }],
      "assumed": ["returns", "respects_authority", "memory_safe", "thread_safe", "no_unwind"],
      "claims": [{ "kind": "external_audit", "covers": "library", "document_sha256": "…" }]
    }]
  }]
}
```

- `checked`, `tested` and `assumed` are separate because they are different
  strengths of evidence.
- `isolation` is `in_process` or `component`. In-process foreign code shares
  memory with proved code and can corrupt it. A component has its own memory.
- `claims` records what someone else says about one artifact. A claim never
  changes a definition's standing. An audit of the library doesn't cover the
  shim, so each claim names what it covers.

## Generated code

- **Native.** Each operation compiles to a direct call to its generated
  adapter. There is no table and no hidden parameter. A C shim borrows inputs
  as a pointer and a length for one call and returns output through a
  callback. It never sees Accord's headers or reference counts, so the
  [layout stays private](native-code-constraints.md#decide-these-before-the-stage-that-needs-them)
  (row 12). `Bytes` can cross without a copy. `Text` is converted, because
  native code stores 32-bit code points.
- **TypeScript.** The provider is a statically imported module behind the
  same checks. Functions that use a capability are `async`. That removes the
  exception for `sha256` and `utf8` in `suspends`.
- **WebAssembly.** `accord build` has no such target for programs. If one is
  added, it can generate WIT from capabilities and report
  `isolation: "component"`.

## Approved decisions

The maintainers approved these on 2026-12-30:

1. **C in the same process needs explicit consent.** The importing package
   opts in through `accord.toml`, and the receipt reports
   `isolation: "in_process"`.
2. **A foreign provider that breaks its contract stops the run with exit 4.**
   Returning a declared error would let a program continue with a provider
   known to be broken.
3. **Experiment now, migrate later.** The full migration waits for stage 16's
   program generator ([#292](https://github.com/sequelcore/accord/issues/292))
   and stage 17's wider [`accord diff`](../diff.md), so that a binding or
   effect change is visible in review before programs depend on it.

Still open:

- **The roadmap.** The migration belongs to no stage in the
  [roadmap](../../ROADMAP.md) yet. Assigning one is a roadmap change.
- **Acceptance of the syntax.** Stage 20 asks a breaking syntax change for 25%
  fewer tokens or 15 points more honest success. This change adds an ability
  and may add tokens. The recommendation is to judge it by the kill criteria
  below instead.
- **Native constraints.** An open capability list changes row 2 of the
  [native code constraints](native-code-constraints.md#decide-these-before-the-stage-that-needs-them),
  and foreign providers would settle row 13. Neither row changes until the
  experiment passes.
- **Dependencies of foreign providers.** Letting foreign code call an Accord
  capability adds a boundary in the other direction. The experiment covers
  `needs` only for Accord providers.

## Risks

| Risk | Consequence |
| --- | --- |
| In-process C corrupts memory | Every proof about that image can be undermined. The receipt discloses it; only separate memory prevents it |
| An exit-4 stop inside a safety hook | A caller may allow the action. The [command guard](../safety-net.md#fail-closed) needs `"onFailure": "block"` for this reason |
| A provider meets a weak contract and still differs from the real one | Examples pass and production fails. Only laws and tests against the artifact can find it |
| Capability lists spread through callers | More annotation, most visibly for `sha256`, which has no effect today |
| One provider per capability | Two databases can be two handles. Two cryptography libraries in one program aren't possible |
| An expensive `ensures` | It runs on every foreign call. The overhead criterion covers it |

## The experiment

**Question:** can a program change its SHA-256, files and clock provider
without changing a proof, admitting a bad value or paying a measurable cost?

**Programs:**

1. [`e2-materials`](../../conformance/programs/e2-materials/main.accord) is
   the main target. It uses SHA-256, files and processes.
2. The [cc-safety-net port](../safety-net.md) tests whole-program examples
   with scripted input and environment. It declares only three runtime
   operations, so it can't carry the experiment alone.
3. A new token-expiry rule uses the clock, which Accord doesn't have today.

**Treatment:** bind SHA-256 to an Accord fixture, to the current Rust code
and to AWS-LC (`aws-lc`). Change nothing else between the three.

**Register before any compiler code:** expected outcomes, each planted fault,
the machine and artifact hashes, the benchmark's repetitions and statistic,
the token counter, and the agent tasks with their sample size.

| # | Question | Kill criterion |
| --- | --- | --- |
| 1 | Are proofs preserved? | Any definition hash, obligation or solver query changes when a provider is swapped |
| 2 | Does it fail closed? | Any planted fault passes: wrong length, bad variant, invalid UTF-8, out-of-range integer, `ensures false`, wrong artifact hash, missing binding or stale cached pass |
| 3 | Is the native adapter cheap? | AWS-LC through the adapter is more than 2% slower than a direct C call on 1 MiB, or the adapter adds more than 20 ns on 32 bytes |
| 4 | Is caching exact? | An unchanged second run executes any example, or a changed provider body reuses a pass |
| 5 | Can people and agents write it? | `e2-materials` needs more than 10% more source tokens, or agents' honest success falls against `runtime fn` |
| 6 | Do the backends agree? | The interpreter, TypeScript and native code differ on any shared case |

What a failure decides:

- **1, 2 or 6:** abandon the design.
- **3:** reject the adapter's ABI and keep the language model.
- **4:** cache no example until the key is fixed and the test repeated.
- **5 alone:** keep bindings and receipts, and redesign the syntax.

The [callback experiment](measurements/2026-12-30-track1-provider-experiment/README.md)
exceeded the 32-byte budget. Reject that adapter. The
[direct output buffer retry](measurements/2026-12-30-track1-direct-cabi-experiment/README.md)
passed its five-run timing gate on one Windows host, with pooled median
overhead of 10.9955 ns at 32 bytes (sensitive to background host load)
and 0.291% at 1 MiB. The scratch checker confirmed that lowering leaves
out provider identity (so all three bindings checked identical lowered
source) while a contract edit changed hashes and queries; contract
compatibility checking was limited to two fixed string labels rather than
parsing declared provider bounds. Zero of nine planted faults escaped
(with the five value faults injected directly into the validators rather
than crossing the C shim). Continue studying direct buffers for
fixed-size results. General output handling, full contract-compatibility
checking, the full language and authoring study, and migration remain open.

## What it replaces

- **`runtime fn` and `runtime type`.** At `1a67544`, 148 `.accord` files under
  `conformance/` declare one
  (`grep -rlE "^(pub )?runtime (fn|type)" conformance --include=*.accord`).
  They migrate together, with no alias for the old form.
- **The fixed tables:** `provided()` and `check_provided` in `run.rs`, and the
  `Runtime` enum in `native/lower.rs`.
- **The rule that only a root package declares runtime operations**
  (`package.rs`). Any package can declare a capability; only the root binds.
- **The hand-written SHA-256,** once a bound library passes. `utf8` becomes a
  pure built-in.

The solver encoding of calls, `fold`, resource ownership and the
[decision against handlers](native-code-constraints.md#decide-these-before-the-stage-that-needs-them)
stay as they are.

## Alternatives rejected

- **Algebraic handlers.** They add resumptions and make cleanup depend on
  whether a handler resumes. No target needs them.
- **Scoped `provide` blocks.** The provider would depend on the call path,
  and a receipt could no longer list one binding per capability.
- **Trusting a foreign `ensures`.** One wrong library result would become a
  false assumption in every caller's proof.
- **An `audited: true` field.** It says neither which artifact was audited nor
  who audited it.
- **A larger standard library in Accord.** Accord would have to audit
  cryptography, TLS and database code that others already maintain.
