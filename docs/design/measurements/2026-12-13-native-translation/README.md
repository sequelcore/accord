# Checking integer results and stops in native code, 2026-12-13

**Proceed with a bounded validator for compiler maintainers.** In
[#175](https://github.com/sequelcore/accord/issues/175), the question was
whether an independent reader could check one compilation over every input
that its contract admits. For 12 selected functions, Z3 and cvc5 found no
difference between the two models. Both found an allowed input exposing
each of eight deliberate changes. All 16 solver witnesses reproduced the
difference when run. Some witnesses coincide.

Keep runtime checks in place. A separate challenge exposed a bug in the
experimental reader itself. It treated a byte write as a whole integer
write. A changed `grow(256)` returned 1 instead of 257, yet the reader gave
the original and changed code identical formulas. The reader now refuses
partial memory accesses. It also used to accept a stop call claiming 300
bytes for a 23-byte message. [The regressions](challenge.cjs) check that
the reader refuses the partial write and requires the supplied length to
match the declared buffer. It still trusts the message contents.
No defect in Accord's original output was observed.

## What was checked

The [frozen plan](plan.json) and [source hashes](frozen.txt) select 12
functions from six native fixtures at `00094b17efa2431dc722044da0655038378d9b5d`.
The budget was two engineering days including the pilot. The repeated
pilot fault was known for this run. The selected functions are a small,
deliberate sample. No coverage percentage for the compiler follows from it.

| Function | What callers must establish beyond the parameter types |
| --- | --- |
| `grow`, `less`, `flip` | Nothing. These unproved fixtures can stop on overflow. |
| `compare_u8`, `compare_i32`, `compare_i64` | Nothing. Each returns a 32-bit result. |
| `spread` | Both arguments lie between −999 and 999 inclusive. |
| `top_u8`, `top_i64` | The argument is below its type's maximum. |
| `bottom_i32`, `least_i64` | The argument is above its type's minimum. |
| `product` | Both arguments equal 3037000499. This checks a single pair. |

No caller was verified. The [bridge](bridge.rs) reads the checked program
and the function text that Accord generates before proof gating and LLVM
optimization. That lets the experiment inspect the three overflow fixtures
that a normal build would refuse. It changes only an extracted copy.

The [source model](source.cjs) takes typed parameters, results and checked
expressions. It infers widths from these signatures for the selected forms.
It widens arithmetic to twice the operand width and checks mathematical
bounds. The [LLVM reader](target.cjs) follows branch edges, selects the value
from the actual predecessor at a join, and computes the fixed-width result
and overflow flag independently. See the [LLVM language reference](https://llvm.org/docs/LangRef.html#arithmetic-with-overflow-intrinsics)
and [SMT-LIB bit-vector semantics](https://smt-lib.org/theories-FixedSizeBitVectors.shtml).

Each solver first checks that the domain has a member and matches the
frozen range. The source model must agree with the interpreter on the
sampled inputs. Of 46 inputs, seven were excluded and 39 also ran natively.
For the full domain, the question is whether one side stops and the other
returns, or both return different values. A matching stop need not have the
same diagnostic. Only two definite answers ruling out such an input count
as agreement.

## Counterexamples

Each row shows one solver witness replayed against the interpreter and a
compiled copy of the changed function.

| Change | Arguments | Interpreter | Changed function |
| --- | --- | --- | --- |
| Add 2 in `grow` | −3 | −2 | −1 |
| Signed subtraction in `less` | 0 | stop | 255 |
| Reverse the branch in `spread` | 944, 932 | 12 | −12 |
| Ignore overflow in `grow` | 2147483647 | stop | −2147483648 |
| Unsigned comparison in `spread` | 716, −923 | 1639 | −1639 |
| Swap incoming values at a join in `compare_u8` | 0, 0 | 26 | 27 |
| Subtract from 1 in `flip` | −4590222086596591615 | 4590222086596591615 | 4590222086596591616 |
| Multiply by 1 in `product` | 3037000499, 3037000499 | 9223372030926249001 | 3037000499 |

Adding `requires n < 2147483647` to `grow` hid the missing check. Both
solvers detected lost inputs, so the narrower result cannot establish the
original claim. Both rejected `n < 0 and n >= 0` as empty. The fixture's
call at the signed maximum violates the narrower requirement. No caller
can meet the contradictory one.

## Accounting and limits

There were 62 queries per solver. The 12 originals used four each.
Eight mutations used one each. The two changed contracts used five in
total. The final query deliberately exceeded a 1 ms process deadline on
both solvers. The other 61 pairs agreed, with 23 satisfiable and 38
unsatisfiable. The normal timeout was 10 seconds per invocation.
The reader refused a poison return and an unsupported `freeze` instruction
before solving. The memory and stop-buffer challenges are separate
post-plan regressions.
Unknown answers, disagreement and malformed output were injected into the
answer classifier. None occurred in the live queries.

This assumes well-formed LLVM, nonaliasing parameter slots, a nonreturning
stop handler, correct typing and correct models. The reader handles only
these loop-free forms. It does not check arbitrary memory, calls, runtime
behavior, optimization or linking. Concrete replay wraps one function,
uses a replacement stop handler and compiles with clang at `-O0`.
A larger validator would need independent tests of its own semantics
before any decision to rely on it. This experiment changes no receipt.

## Reproduce

From the repository root with the measured commit available, set
`ACCORD_Z3` and `ACCORD_CVC5` to absolute executable paths. Use Windows
x64 with the MSVC linker, Git, tar, cached locked Cargo dependencies and
the following tools on the path where applicable.

- Rust and Cargo 1.93.1, Node 24.22.1 and clang 23.1.3
- Z3 5.4.1 (`145c0c51`) and cvc5 1.4.2 (`282d5e0`)

```sh
node docs/design/measurements/2026-12-13-native-translation/reproduce.cjs
```

The command prints a fresh temporary directory. Inspect `out/results.json`
for concrete results, `out/queries.json` for raw answers and timings,
and `hashes.txt` for SHA-256 digests. The recorded run took 13.299 seconds
for the main experiment, excluding the Rust build and separate regression.
The 1 ms deadline assumes process startup exceeds it. Solver witnesses
and timings can vary.

The SHA-256 of `stable.txt`, the manifest excluding executables, the source
archive and timed result logs, was
`9ed249ad694dfb5a880e5faa40c11f01d8f21d248bc489b8dcb39b7d68100442`.
