# Can a verified core be called from Python and Rust through a C ABI?

**Status:** registered 2026-12-30 at `13687e7`, before any library was built,
called or timed. Exploratory. The maintainers supplied the five criteria and
their thresholds. The readings marked *chosen here* are this record's.

- **Decision:** whether to plan a C-ABI target on the
  [roadmap](../../../../ROADMAP.md), or leave verified cores reachable only
  from TypeScript and Accord's own executables.
- **Rule:** `Go` if all five criteria below are met. `No-Go` if any is not
  met. A criterion that can't be measured is `inconclusive` and blocks `Go`.
  `Go` means worth designing. It accepts no public interface or language
  change.
- **Already known:** native code builds the constructs the core uses, and a
  service's stop already unwinds to its worker. No value has crossed to code
  outside Accord. The core below had not been parsed or proved when this was
  committed.

## Target

[`refund.accord`](../../../../crates/accord/tests/fixtures/cabi/refund.accord)
is a pure module written for this experiment. It isn't taken from a user.

| Export | Kind |
| --- | --- |
| `quote` | Fee arithmetic over `i64`, `i32` and `u8`, giving a record |
| `spend` | A rate limiter over all of `i64`, giving a scalar |
| `classify` | A decision over an enum, `Text`, `i64`, `u8` and `Bool`, giving a record that holds an enum and an owned `Text` |
| `plan_for` | A decision table giving an enum |

Pinned Z3 5.4.1 and cvc5 1.5.0 must both prove every obligation in
cross-check mode. If the core has to change to be proved, the change is
dated below.

## Boundary, chosen here

- Every integer, `Bool` and enum parameter crosses as `int64_t`. A narrower C
  type would let the host's own conversion truncate the value before the
  library could see it.
- A `Text` crosses as a pointer and a byte length. The library checks that it
  is UTF-8 without a character beyond U+2FFFF.
- Each function returns a status and writes its result to a flat struct,
  which is zeroed when the status isn't zero.
- Returned text is a separate UTF-8 buffer the host frees through the library.
- Every runtime check stays on. The library uses no proof to remove one.

## Kill criteria

1. **Parity.** On at least 20 valid vectors, Unicode text and the limits of
   each integer included, the Python and the Rust caller print the same
   bytes as `accord run`, the generated TypeScript and the native executable.
   One difference fails it.
2. **Guards.** Every planted invalid input returns a nonzero status, leaves
   the result zeroed and leaves the host process running and able to make a
   correct call: a broken `requires`, a `u8`, `i32` or `i64` out of range, a
   null pointer, invalid UTF-8 and an invalid enum tag.
   - *Chosen here:* a C `int64_t` can't hold a value outside `i64`, so the
     library can't detect one. The generated Python binding must refuse it
     before the call. A raw `ctypes` call with such a value is probed and
     reported as a limit, whatever it does. Rust can't write that call.
   - *Chosen here:* a wild, dangling or too short non-null pointer isn't
     planted. No C library can detect one.
3. **Memory.** After at least 1,000 calls from each language, valid and
   refused, whose results are freed through the library, its count of live
   values and buffers is 0. A control that skips one free must read 1.
4. **Latency.** Median below 500 ns for `quote` from Rust, below 5 µs for
   `quote` from Python, and below 10 µs for `classify` from Rust, its text
   freed. Python counts through the generated binding, the slower path.
5. **Layout privacy.** The header holds only C integers, flat structs,
   pointers with lengths and status codes. It compiles alone as C11 and
   C++17 with warnings as errors. The library exports the names in the header
   and no other.

## Latency method

In each host, run every workload once per round and rotate which goes first.
Discard 4 warmup rounds and keep the next 20. A round times 10,000 calls from
Rust or 2,000 from Python and gives their mean. Report the median and the
nearest-rank p95 of the 20 means. Single calls are too short for this clock,
so the p95 describes rounds, not single calls. `classify` takes a
28-character note and returns text. A call that frees a null pointer shows
the floor. Every call's status and result are checked in the timed loop.

The scratch folder is `%TEMP%\exp-cabi-13687e7`.

## Changes after registration

- **2026-12-30, before any library existed.** Z3 proved all 24 obligations of
  the registered core, but cvc5 reached its resource limit on `quote`'s
  `result.refund >= 0 and result.fee >= 0`, because its fee multiplied two
  variables. `quote` now picks one of three constant rates and loses its
  `fee_bp` parameter. The contracts of `ceiling`, `classify` and `plan_for`
  also became exact. Both solvers now prove 38 of 38 obligations in
  cross-check mode, and no mutant survives. No parity, guard, memory or
  latency result had been seen.
- **2026-12-30, before the first call of the library.** Generated TypeScript
  takes and gives an `i64` as a `number`, and throws a `RangeError` for one
  that isn't a [safe integer](../../../typescript.md). So TypeScript runs the
  vectors twice. As a whole generated program, whose integers are `bigint`s
  inside, it must match on every vector. Through its exported functions it
  must match on at least 20 and throw on the rest. The core's exports became
  `pub` for this.
