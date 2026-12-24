# Stage 14c.2: native collection transformations

Design record for [14c.2](../../ROADMAP.md#14c-native-coverage): compiling
`for`, `sum`, `group` and `sort` (`Expr::Build`) to native code.

This builds on the [ownership IR](native-ownership-ir.md) from 14c.0 and the
provisional persistent tree from [14c.1](native-collections.md) without
changing any language semantics, proof obligations or `List<T>` heap layout.

## Decisions

1. **Linear builder tokens in the ownership IR (`@linear`).**
   Mutable collection construction is modeled with linear, non-duplicable SSA
   builder types (`ListBuilder<T>`, `VecBuilder<T>`, `PairBuilder<K>`) threaded
   through loop block parameters and terminated by a consuming freeze or finish
   operation that returns a fresh `@owned` immutable `List<T>` or
   `Map<K, List<T>>`. The ownership verifier enforces four local rules on
   linear values: no `retain`, no `release`, no `borrow`, and exact consumption
   count 1 on every returning path. `counts.rs` leaves linear values alone, and
   because `accord_stop` aborts the process, trap paths need no builder drop.

2. **Two list-builder tracks.**
   - *Exact (`ListBuilder<T>`):* for unfiltered `for` and `sort`'s final
     gather, where output length is known upfront. Allocates `{ rc=1, len,
     [len x T] }` once, writes sequentially and freezes via a zero-copy cast
     into a new SSA value.
   - *Growable (`VecBuilder<T>`):* for filtered `for` and `sort`/`group`'s
     Phase 1 key pairs. Uses a scratch buffer in `accord-runtime` and copies
     into an exact `{ rc=1, len, [len x T] }` allocation on freeze, avoiding
     `realloc` shrink hazards and keeping `List<T>`'s 16-byte header unchanged.

3. **Unify `sort` and `group` around a 3-phase thin Schwartzian pipeline.**
   - *Phase 1 (verified ownership IR loop):* evaluates `where` and `key(x)`
     strictly left-to-right into a linear `PairBuilder<K>` holding `(K, u32
     idx)` pairs. Upfront extraction prevents key recomputation and is
     semantically required so traps on singleton or multi-element inputs match
     the interpreter's exact first failing element.
   - *Phase 2 (audited Rust runtime):* a single type-erased stable sort in
     `accord-runtime` backed by Rust's `slice::sort` (driftsort: O(n log n)
     worst case, O(n log m) on low-cardinality keys, zero reference-count
     traffic during bitwise moves) using a 4-word `TypeDesc { size, align,
     retain_fn, drop_fn }` and a `@cmp_K` comparator thunk.
   - *Phase 3:* `sort` gathers `xs[idx]` (or `idx` for `indices(...)`) into an
     exact `ListBuilder<T>` and freezes. `group` scans contiguous equal-key
     runs in `accord-runtime`, allocates each group's exact `List<T>` in one
     allocation, drops duplicate keys, and builds the weight-balanced tree in
     O(m) with zero rotations via recursive midpoint splitting (`|l - r| <= 1`,
     satisfying the `(3, 2)` balance invariant by construction).

4. **Preserve map layout encapsulation.**
   `maps.rs` stays the sole owner of tree node layout and exposes a small
   `make_node(key, value, left, right) -> ptr` callback to `accord-runtime`'s
   midpoint builder.

5. **Shared loop lowering and strict integer `sum`.**
   `quantified()` (`all`, `any`, `count`) and `build()` (`for`, `sum`, `group`,
   `sort`) share one range + optional `where` loop-lowering skeleton in
   `lower.rs`. Integer `sum` lowers directly to a checked-overflow loop in
   `flow.rs` (`Op::Checked`, never `nsw`, never reassociated). Exact `Rat`
   summation arrives in 14c.3.
