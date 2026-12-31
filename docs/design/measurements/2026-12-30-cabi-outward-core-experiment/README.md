# Can a verified core be called from Python and Rust through a C ABI?

**Status:** measured. [`Go`, with caveats](#result-2026-12-30). Registered
2026-12-30 at `13687e7`, before any library was built, called or timed.
Exploratory. The maintainers supplied the five criteria and their thresholds.
The readings marked *chosen here* are this record's.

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

- **2026-12-30, after the result.** A review found three defects, now fixed.
  The Python binding accepted subclasses of `int`, `str` and `bytes`, which
  can lie about their number or length. A fault found after a call's code
  returned left its result written and its text held. The Rust host counted
  what was left on its main thread only, although each thread counts its own
  values. The guard and memory rows below are from the fixed source.
  [Latency](#latency) gives both.

## Result, 2026-12-30

**Verdict: `Go`, with caveats.** All five criteria are met as registered. The
guard criterion needs the generated binding for one kind of input: the
library alone can't refuse an integer that the host has already wrapped to
64 bits. `Go` means a C-ABI target is worth designing. Nothing here is a
supported interface.

| Criterion | Verdict | Measured |
| --- | --- | --- |
| 1. Parity | met | 34 of 34 vectors give the same bytes from Python, Rust, `accord run`, the native executable and the generated TypeScript program. TypeScript's exported functions match on 25 and throw on the 9 whose integers aren't safe |
| 2. Guards | met, with the binding | 50 of 50 invalid inputs refused from Python and 35 of 35 from Rust. A correct call followed the refusals, with nothing held. Fourteen of Python's 50 were refused by the binding before the call |
| 3. Memory | met | 0 live after 10,000 calls from Python and after 50,000 from Rust on five threads, each of which read its own count. The control read 1 in both |
| 4. Latency | met | `quote` from Rust 17.1 ns and from Python 2.9 µs, `classify` from Rust 0.56 µs, all medians |
| 5. Layout privacy | met | The DLL exports six names, all in the header, which compiles as C11 and C++17 with no warning and names nothing of Accord's layout |

### Latency

Nanoseconds a call, over 20 rounds after 4 of warmup. The first run is the
registered one. Two repeats followed at once, to see how far it moves.

| Workload | Median | p95 | Range | Repeat medians | Limit |
| --- | --- | --- | --- | --- | --- |
| Rust, `quote` | 17.1 | 29.5 | 15.2 to 31.2 | 16.5, 17.2 | 500 |
| Rust, `classify`, text freed | 555 | 912 | 458 to 975 | 463, 504 | 10,000 |
| Rust, freeing null | 4.0 | 8.0 | 3.6 to 8.2 | 3.8, 4.9 | none |
| Python, `quote` | 2,926 | 3,917 | 1,998 to 4,282 | 2,003, 2,033 | 5,000 |
| Python, `quote`, raw `ctypes` | 1,564 | 2,326 | 1,027 to 2,556 | 1,105, 1,071 | none |
| Python, `classify` | 6,328 | 9,274 | 4,620 to 11,806 | 4,956, 4,820 | none |

The machine wasn't idle: Windows reported 76% processor load just before the
first run. No profile was taken. The Rust figure puts the library's share of
a Python `quote` near 1%, so `ctypes` and the binding take the rest.

The [fixes made after the result](#changes-after-registration) add a copy of
the result to each call. One run of the fixed source, at 57% processor load,
stays within every limit:

| Workload | Median | p95 | Range |
| --- | --- | --- | --- |
| Rust, `quote` | 22.3 | 29.8 | 21.4 to 30.3 |
| Rust, `classify`, text freed | 501 | 983 | 475 to 985 |
| Rust, freeing null | 4.0 | 6.9 | 3.7 to 7.2 |
| Python, `quote` | 1,933 | 1,994 | 1,899 to 2,083 |
| Python, `quote`, raw `ctypes` | 1,031 | 1,051 | 1,009 to 1,052 |
| Python, `classify` | 4,643 | 4,737 | 4,508 to 4,768 |

### Do the checks notice a fault?

Each fault below was planted by itself in the library's IR and relinked. The
unchanged IR, relinked the same way, passed every mode.

| Planted fault | Noticed by |
| --- | --- |
| A fee rate off by one | vectors, guards |
| `requires` not checked | guards, memory |
| A range not checked | guards |
| The result pointer not checked | guards |
| The result's text never released | vectors, guards, memory: the runtime counts the value left and answers `FAULT` |

The last fault is now a test of its own. It requires status 8, a zeroed
result and no text held. Before the fix the result was written and its text
stayed held. A value leaked by the worker threads alone was also planted: the
Rust host passed it before each worker read its own count, and fails it now.

### Limits

- **Wrapped integers.** Raw `ctypes` turned `2**64 + 1` into 1, and the
  library answered status 0 with the refund for 1. The generated binding
  refuses it. Any host that truncates before the call has this hole, and no
  `int64_t` interface can close it.
- **Bad memory.** A dangling, wild or too short non-null pointer is
  undefined behavior, as in any C library. Freeing an old pointer whose
  address the library has since reused frees the new text.
- **Ways left to end the host.** A Rust allocation inside the runtime, such
  as the one that joins two texts, aborts the process when memory runs out.
  Native code allows 1,000 nested calls, and a host thread with a small stack
  could overflow before that. The core doesn't recurse, so neither was tried.
- **Refused though valid.** A `requires` runs in the width of its operands,
  so one that holds mathematically but overflows on the way gives `STOPPED`.
- **Python's own types only.** The binding refuses every subclass, an
  `IntEnum` member included, and answers `ENCODING` for a note that is
  neither `str`, `bytes` nor `None`.
- **Subset.** Parameters and results are integers, `Bool`, enums without
  fields and `Text`, and a result can be one flat record of those. Lists,
  maps, variants with fields, nested records and effects are refused.
- **One machine.** Windows 11 (10.0.26300), Ryzen 5 5600X, clang 23.1.3, Rust
  1.93.1, Python 3.13.12 and Node 24.22.1. The code has Linux and macOS
  paths that have never run.
- **Size.** The DLL is 1.9 MB, because the runtime is linked with its database
  and network code included.
- **Trust.** The guards, header and binding are generated and tested, not
  proved. No receipt covers them.
- **Not independent.** The author of the prototype wrote the core, the hosts
  and the invalid inputs. Nobody has rerun it. The first run of the harness
  passed guards, memory and layout, but its driver program had an obligation
  that wasn't proved, so parity ran only after the driver was rewritten.

### Before this becomes a target

The interface with outside code is an
[open decision](../../native-code-constraints.md) (row 13). A design has to
settle how hosts report a failure, what a receipt says of the generated
guards, a runtime without the parts a pure module never calls, the two ways
left to end the host, and collections. Real use needs a core from outside
this repository.

### Run it again

Set `ACCORD_Z3` and `ACCORD_CVC5` to the pinned solvers, with clang, Node and
Python 3 on the `PATH`.

```
cargo test --locked --test cabi
cargo test --locked --test cabi latency -- --ignored --nocapture
```

The first checks criteria 1, 2, 3 and the header. `ACCORD_CABI_DIR` names a
folder to keep the library in, where
`llvm-readobj --coff-exports refund.dll` lists its exports. The measured
source is `7c0fb11`, except where a figure is said to be of the fixed source,
which is the commit that added this sentence. The other planted faults were
made by scratch scripts that aren't kept.
