# Checking integer functions in emitted LLVM

The [native tests](../../crates/accord/src/native/validate/llvm/mod.rs)
compare a checked Accord function with its unoptimized LLVM text. The
question is whether **any** input allowed by its contract can make one
side return while the other stops, or make both return different values.
Both solvers must rule out such an input. This test adds no claim to a
receipt and removes no runtime check.

## What runs

With [the pinned solvers](../../scripts/install-solvers.sh) and a
[supported clang](../native.md#clang), run the following from the root.

```sh
cargo test --locked -p accord --lib native::validate::llvm
```

The [case list](../../crates/accord/src/native/validate/llvm/cases.txt)
selects 18 functions for symbolic comparison. Twelve exercise arithmetic
and branches in native conformance cases, four come from `wc` and two
come from the command guard. The [reader](../../crates/accord/src/native/validate/llvm/reader.rs)
takes the body the emitter wrote, with proof-based pruning disabled. It
does not consult the emitter's internal graph for the meaning of an
instruction.

1. Build a trace from the checked source using the existing source reader.
   Independently state the input domain for each case. Require both the
   stated domain and the source precondition to admit an input, then ask
   both solvers to rule out any difference between them. Keep the source
   precondition for the final comparison.
2. Read the emitted function signature, named blocks and instructions.
   Follow both successors of a conditional branch, even for constant
   conditions. Read each [phi operand](https://releases.llvm.org/23.1.0/docs/LangRef.html#phi-instruction)
   from its incoming edge, before binding any result in the new block.
   Reject a missing predecessor, cycle, unreachable block or a traversal
   beyond 4,096 block visits.
3. Interpret `i1` as a Boolean, `i8` as an unsigned byte and `i32` and
   `i64` as signed integers. A comparison or an
   [overflow intrinsic](https://releases.llvm.org/23.1.0/docs/LangRef.html#arithmetic-with-overflow-intrinsics)
   chooses signedness independently. Compute the mathematical result, its
   bit pattern modulo the width and, for a checked operation, the overflow
   flag. A call to `accord_stop` must name a complete constant UTF-8 byte
   array of the declared length. Compare whether the program stops, leaving
   the wording of the message outside the claim.
4. Ask Z3 and cvc5 about the disjunction of all differences. Two `unsat`
   answers establish agreement. Two `sat` answers establish a mismatch.
   An unknown answer, a timeout, a malformed response or a disagreement
   fails the test. An unsupported construct fails before agreement can
   be reported.

## Command guard

The test inventories functions whose parameters and result are integers,
Booleans or tags of enums with no payload. Adding another such function
requires a coverage decision.

| Function | Evidence |
| --- | --- |
| `bit`, `hook.exit_code` | Symbolic comparison over every admitted input |
| `low_bits` | Contains a call. Check all 256 inputs against both the interpreter and the low seven bits |
| `verdict.is_blocked` | Takes an enum. Check all 14 variants against both the interpreter and the rule that only `Allow` is unblocked |

The last two rows run compiled code. They exercise finite input spaces
without extending the symbolic reader to calls or enum representation.
Functions over text, lists, records or payload-bearing variants are outside
this inventory.

## How the test can fail

Before running the comparison, the test checks the SHA-256 digest in
[the corpus manifest](../../crates/accord/src/native/validate/llvm/corpus.txt).
The input to the digest is the entire case list, then each listed relative
path, a zero byte, the file contents and another zero byte, in manifest
order. Text uses UTF-8 and LF. The original list covered 27 files. Review
changes to both inputs and expected outcomes before updating the digest.

- Ten incorrect bodies must differ, first on the whole domain and again
  on the particular input recorded in the case list. They change signed
  overflow to unsigned, replace an operand, change the signedness of
  subtraction or comparison, reverse a branch, change negation or
  multiplication, swap phi values, drop a stop or change a denial exit.
  A [separate replay](../../crates/accord/src/native/validate/llvm/replay.rs)
  compiles the original and faulty bodies with clang at `-O0`. The original
  must agree with the interpreter on that input and the corrupted one must
  differ.
- Nine challenges must be refused. They cover partial stores and loads, a
  mismatched message length, poison, an unsupported instruction, a missing
  phi edge, an empty domain, a narrower domain and a source call.
- Reader tests also reject a commented-out definition, malformed identifiers,
  invalid UTF-8, duplicate message definitions and references to phi values
  unavailable in the predecessor.

All 18 symbolic comparisons, 270 finite inputs, ten changed bodies and
nine refusals passed on Windows with clang 23.1.3. During development,
reader tests exposed acceptance of malformed names, a commented definition
and invalid message bytes. Those tests now pass with the stricter reader.

## Trust boundary

The check relies on the source reader, the independent LLVM reader, the
comparison formula, both solvers and the runtime's promise that a stop never
returns. It does not validate arbitrary LLVM, memory accesses, calls to
other functions, runtime code, linking or the output of the optimizer.
The [Alive2 experiment](measurements/2026-12-31-alive2/README.md) asks a
separate question about LLVM optimization.
