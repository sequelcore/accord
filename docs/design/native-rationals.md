# Stage 14c.3: native exact rational numbers (`Rat`)

Design record for [14c.3](../../ROADMAP.md#14c-native-coverage): compiling
`Rat` (`rat`, `ratio`, `parse_rat`, `format_rat`, `+`, `-`, `*`, `/`, unary
`-`, `==`, `<`, `sum` and `Map<Rat, V>`/`Set<Rat>` keys) to native code.

## Decisions

1. **Tagged 16-byte inline `Rat` (`{ i64 a, u64 b }`).**
   - `b != 0` represents an inline canonical rational `a / b` with symmetric
     numerator `-(2^63 - 1) <= a <= +(2^63 - 1)` and `1 <= b <= u64::MAX`
     (`gcd(|a|, b) == 1`, zero uniquely `{ 0, 1 }`).
   - `b == 0` tags `a` as an RC heap pointer to a single contiguous
     `Header`-prefixed `BigRat` (or `0` / `null` for `zeroinitializer` unset
     variant fields).
   - Strict demotion: whenever an operation cancels back into inline bounds,
     it demotes immediately to `b != 0`.
   - Excluding `i64::MIN` from inline makes inline unary negation a single
     branchless `sub i64 0, a` with zero overflow traps; `rat(i64::MIN)`
     promotes to `BigRat`.
   - `ownership.rs` and `counts.rs` need no rule changes: `Ty::Rat` is a
     counted type whose `retain`/`release` helpers guard on `b == 0`.

2. **Win64-safe FFI boundary.**
   LLVM passes `{ i64, i64 }` in two registers on System V / AArch64 but via
   hidden `sret` on `x86_64-pc-windows-msvc`. Every `extern "C"` helper in
   `accord-runtime` therefore takes unpacked `i64`/`u64` scalars and an
   explicit `*mut RawRat` out-pointer. Trivial inline fast paths (`retain`,
   `release`, `==`, inline `<` via `i128` cross-multiply, `neg`) run directly
   in LLVM IR without crossing FFI.

3. **Single zero-dependency base-2^64 core in `accord-runtime/src/rat.rs`.**
   Both the interpreter (`crates/accord/src/rat.rs`) and native executables
   share one pure-Rust `Nat` + `Rat` implementation:
   - Base-2^64 `[u64]` limbs with Rust `carrying_add`/`borrowing_sub`/`carrying_mul`.
   - Shift-normalized Knuth Algorithm D with Möller–Granlund 2-by-1 reciprocal
     division (zero `__udivti3` calls inside limb loops).
   - Branchless `ctz(diff)` Binary GCD for `u64` + multi-limb Binary GCD +
     Henrici cross-cancellation for `+`/`-` and multi-limb `*`.
   - Exact `parse_rat` (19-digit `u64` chunks, `2^k * 5^k` decimal factor
     stripping without general GCD) and exact round-half-to-even `format_rat`
     (`u128` zero-alloc fast path for `places <= 19`, multi-limb fallback up
     to `places = 1000`, strict `-0.00` suppression).
   - 6-tier zero-allocation `cmp` short-circuit cascade for big rationals.

4. **`sum` over `Rat` via linear `RatSumAcc` + coalesced online binary splitting.**
   Uses a `@linear` `RatSum` token in `flow.rs` backed by a run-length
   equal-denominator coalescer (`dirty: bool`) ahead of a 64-slot
   Henrici-reduced binary-splitting stack in `accord-runtime`.
