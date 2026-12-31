# Stage 14c.0: a native IR with explicit ownership

Design record for the step before [14c.1](../../ROADMAP.md#14c-native-coverage).
The direction and the choices under [Decisions](#decisions) were
approved on 2026-12-18.
Research cutoff: 2026-12-18. Accord baseline: `4cc3937`.

Quotes are from sources opened and read. A claim marked `UNVERIFIED` was
seen only in a summary, an abstract or a search result. This record builds
on the [stage 14a brief](stage-14a-brief.md#1-how-native-code-manages-memory-row-12),
which settled the memory strategy (row 12 of the
[native code constraints](native-code-constraints.md)). It doesn't
reopen that decision. It changes where the decision is carried out.

## The problem

Before 14c.0, the native backend wrote LLVM IR directly from the checked
program. The same walk decided what each expression computed and which
reference counts changed. Reading a name counted one more reference, an
operation let its operands go once it had read them, and a function let
its names go when it returned or jumped back to its start.
The runtime still checks for leaks at normal exit and detects double
frees. The native cases also run under AddressSanitizer on Linux.

14c.1 adds maps and sets, and its check asks for "an older map visible after
an update" and cleanup of nested values. 14c.2 adds collection
transformations, 14c.3 exact rationals on the heap, and 14d.3 asks whether
the runtime "can allocate or copy less". Each of these adds more places
where a reference is counted. When counting is interleaved with writing
LLVM, each new construct has to repeat those rules by hand. A mistake shows
up only on an input that reaches it at run time.

## What comparable compilers do

**Lean 4 inserts reference counts in a pass of their own.** "From λpure, we
obtain λRC by adding explicit instructions for incrementing (inc) and
decrementing (dec) reference counts, and reusing memory" (Ullrich and de
Moura, IFL 2019, [arXiv:1908.05647](https://arxiv.org/abs/1908.05647),
section 1). Its compiler still works this way. The pass "assumes the input
does not yet contain `inc`, `dec` instructions or any lower level
operations related to them" and "performs a liveness analysis, inserting
decrements at the first position where values need not be alive anymore"
([`ExplicitRC`](https://lean-lang.org/doc/api/Lean/Compiler/LCNF/ExplicitRC.html),
read 2026-12-18).

**Koka's Perceus starts from the same kind of core.** "Starting from a
functional core language with explicit control-flow, Perceus emits precise
reference counting instructions such that (cycle-free) programs are garbage
free, where only live references are retained. This enables further
optimizations, like reuse analysis that allows for guaranteed in-place
updates at runtime" (Reinking, Xie, de Moura and Leijen,
[MSR-TR-2020-42 v4](https://www.microsoft.com/en-us/research/uploads/prod/2020/11/perceus-tr-v4.pdf),
abstract). Accord's values can't form cycles (row 5).

**Swift checks ownership in the IR itself.** "We require that each such
value is consumed exactly once along all program paths … The IR verifier
will flag values that are not consumed along a path as a leak and any double
consumes as use-after-frees"
([`docs/SIL/Ownership.md`](https://github.com/swiftlang/swift/blob/main/docs/SIL/Ownership.md),
read 2026-12-18). Lean's paper names Swift as its source: "The
inspiration for explicit RC instructions comes from the Swift compiler, as
does the notion of borrowed references."

**What this costs.** Lean shipped its current code generator in v4.22.0:
"The old compiler has been replaced by the new compiler"
([release notes](https://lean-lang.org/doc/reference/latest/releases/v4.22.0/),
2025-08-14). No source read says how long that took. A rewrite of a code
generator is a long project. The plan below therefore moves one group of
constructs at a time and keeps the existing checks passing after each group.

## The design

The native backend runs three passes before writing LLVM for each function.

1. **Lower** each function to an IR with explicit control flow. Each value
   gets a name, each block ends in a jump, a branch, a return, a stop or a refusal,
   and the IR contains no reference counts. Types are the backend's existing
   `Ty`.
2. **Insert reference counts** as Lean's pass does. Each operation declares
   which of its operands it consumes and which it only reads. A liveness
   analysis then inserts `retain` where a value is used again after an
   operation consumes it, and `release` where a value stops being live.
3. **Verify ownership** before writing LLVM for the function. Each owned
   reference must be consumed exactly once on paths that return. No path
   may use a value after consuming it. A stop or refusal ends execution
   and can leave references live. Only the verifier can construct a
   `VerifiedFlow`, after checking both counts and the origins of borrowed
   values. The LLVM and direct x64 writers require this type. Changing the
   function consumes it, so x64 verifies the body again after renumbering
   calls. A failure returns an error naming the function before the build
   writes anything. This supersedes the crash recommendation in decision 5
   for ownership faults. See [native build outcomes](../native.md#when-it-writes).

### What the verifier establishes

Beside the balance of counts, it checks where each borrowed value comes from:

- A value that holds a reference must borrow from an operand that holds one
  too, and that the operation doesn't consume. An operand that holds none,
  such as an index, keeps nothing alive. The rule needs no exception: a
  literal's count of 0 is still a count, and a record that holds a counted
  value is counted itself.
- A borrowed value must live where the operation says. The types of the
  operands decide this, not the operation's own declaration. A field read
  needs a record or a variant with that type at that place. An element read
  needs a list or `Bytes` of that type. Every other result must be new.
- A borrow through another borrow is valid only while an owned reference on
  its chain is held.

It doesn't establish these:

- That the LLVM written for an operation consumes and borrows its operands as
  the operation declares. The sanitizer, the leak check and the native cases
  test that.
- That an operand is the right one among several of the same type. Comparing
  results with the interpreter tests that.
- That a value is marked as counted when its type is. The mark is made once,
  from the type, and the verifier trusts it.

The same rule covers maps. A lookup borrows its value from the map, never
from the key. An insertion borrows the map, consumes the key and the value,
and gives a new map. In the [experiment](measurements/2026-12-21-native-map-swap/README.md#wrong-owners)
balanced counts alone accept a wrong owner that then reads freed memory.

Writing LLVM then becomes a translation of the IR, with no decisions about
memory. The layout of values, the runtime's entry points and the checks for
overflow, bounds and call depth stay as
[native code](../native.md#how-it-runs) describes them.

**What doesn't change.**

- **No reuse in place.** Row 12's decision stands, and reuse stays the
  separate slice the 14a brief planned, in 14d.3 at the earliest.
- **The interpreter and TypeScript output are untouched.** The interpreter
  stays the oracle for differential tests. If the backends shared its
  lowering, a bug in the lowering would appear in both executors and the
  comparison would no longer catch it. Csmith finds wrong code by comparing
  independent compilers
  ([PLDI 2011](https://www-old.cs.utah.edu/~regehr/papers/pldi11-preprint.pdf)).
- **Program behavior.** Results, stops, messages and exit codes stay as they
  are. Decision 1 allows a value to be freed at its last use instead of at
  the end of its scope. No program can observe sharing (row 5), so only
  memory use can differ.

## Decisions

Each was approved on 2026-12-18 as recommended.

1. **Where counts are let go.** At a value's last use, by liveness, as Lean
   and Perceus do; or at the end of the value's scope, as the emitter does
   now. *Recommendation:* last use. Values are freed earlier and never
   later, and it is the form reuse analysis needs. *Consequence:* the LLVM
   text differs from today's for every program that holds a value on the
   heap, so this step is checked by its results, not by comparing IR text.
2. **Parameters.** Every parameter owned, with borrowing inferred later.
   Lean measured exactly this configuration: "-borrow disables borrow
   inference, assuming that all parameters are owned", and found that "the
   borrowed inference heuristic provides significant speedups in benchmarks
   binarytrees and deriv" (IFL 2019, evaluation). *Recommendation:* owned
   now. Borrow inference is a candidate for 14d.2 and needs its own
   measurement. *Consequence:* until then, functions that only read a
   parameter on the heap still count a reference for it.
3. **When the verifier runs.** On every native build, or only in tests.
   *Recommendation:* every build, in keeping with the rule to fail closed. A
   build that can't show its counts are balanced writes nothing.
   *Consequence:* compile time grows by one linear pass per function,
   measured in 14d.1.
4. **Two emitters for a while.** The new path takes over one group of
   constructs at a time, while the old emitter still builds the rest, and
   the old emitter is deleted before 14c.1 starts. *Recommendation:* yes,
   with that deadline. *Consequence:* for the length of 14c.0, a construct's
   native code may come from either path. The differential tests and the
   AddressSanitizer job cover both.
5. **How a compiler fault is reported.** As a crash, with exit code 101 and
   no ACC code; or as a new ACC code with exit code 4. *Recommendation:* a
   crash. A fault is a bug in Accord, not in the program, and a code that is
   never reassigned would make it part of the public format. rustc kept 101
   for its internal errors so that they differ from rejected programs
   ([rust-lang/rust#52197](https://github.com/rust-lang/rust/pull/52197)).
   GCC's SARIF output marks the run failed rather than reporting a result
   about the code (`add_notification_for_ice` in
   [`sarif-sink.cc`](https://github.com/gcc-mirror/gcc/blob/master/gcc/diagnostics/sarif-sink.cc)).
   The message says it is a bug in Accord and asks for a report, on
   standard error only: rustc's `rustc-ice-*.txt` files, left in the working
   folder, drew complaints
   ([rust-lang/rust#147830](https://github.com/rust-lang/rust/pull/147830)).
   *Consequence:* the runtime's own check for values never freed still
   exits 4. Changing it is a separate decision.

## Steps and their checks

**Completed 21 December 2026.** All six steps passed their checks.
Each step started with its expected results, as the
[rules](../../AGENTS.md#rules) require.

| Step | Delivers | Check before moving on |
| --- | --- | --- |
| 14c.0a | Cases that pin reference counting as it is: nested values in records and variants, values held across a tail call, a stop with values held, every arm of a `match` holding a value, a `fold` whose state holds a value | The new cases pass under the existing emitter, the leak check and AddressSanitizer |
| 14c.0b | The IR, the ownership verifier and its planted faults: a missing release, a double release, a use after a consume, a value consumed on only one branch | Each planted fault is rejected and names its function; well-formed IR passes |
| 14c.0c | Lowering, count insertion and LLVM output for scalars and control flow: `Bool`, integers, enums, `if`, `let`, `match`, decision tables, calls and tail calls | Native conformance, differential tests and AddressSanitizer pass, with these functions built only by the new path |
| 14c.0d | Values on the heap: `Text`, `Bytes`, lists, and records and variants that hold them, with their helpers | Same checks, plus the 14c.0a cases, with these constructs built only by the new path |
| 14c.0e | The runtime's functions, files and both kinds of `fold` | Same checks, plus `scripts/check-wc.sh` with uutils' tests |
| 14c.0f | The old emitter removed | No code path writes LLVM outside the new passes. The [14b scan](measurements/2026-12-17-stage-14b-wc/README.md) shows no slowdown beyond its measured spread |

The old emitter is gone. [Native compilation](../../crates/accord/src/native/ir.rs)
now runs lowering, reference counting and ownership verification for
every supported function, including runtime calls, file handling and
both kinds of `fold`. The [native cases](../../conformance/native)
exercise nested values, tail calls, early exits and interrupted reads.

The [coverage test](../../crates/accord/src/native/ir.rs) compares
build results and local refusals with the [expected diagnostics](../../crates/accord/src/native/refusals.txt).
A function can call another unsupported function before it reaches its
own unsupported operation. The [callee case](../../conformance/native/refused-callee)
checks that the build still reports the first error in evaluation order.

The [14c.0f scan](measurements/2026-12-21-native-ownership-wc/README.md)
found no slowdown beyond the measured variation against either baseline
on one Linux host under WSL. The scan covers `wc -lc`. Performance of
the two stage 13 applications remains a [14d question](../../ROADMAP.md#14d-compiler-and-runtime-performance).

## Not verified for this record

- How long Lean's new compiler took to build.
- Whether an ownership verifier finds bugs that run-time checks miss in a
  compiler of Accord's size. No measurement was found. The verifier's value
  here rests on the argument that it checks every path, where tests check
  only the inputs tried.
