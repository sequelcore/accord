# Stage 14a: the evidence behind the native backend's decisions

Design brief for the maintainers, feeding the decisions of
[#139](https://github.com/sequelcore/accord/issues/139) as the
[stage 13 brief](stage-13-brief.md) fed stage 13's. #139 proposes each
decision with few sources; this brief checks each one against the evidence
and says where it holds, where it changes and what would change it. Nothing
here is decided. Research cutoff: 2026-12-04. Accord baseline: `aa4735f`.

Quotes are from sources opened and read. A claim marked `UNVERIFIED` was
seen only in a summary, an abstract or a search result.

Three searches produced leads: one through official documentation, one
through papers and benchmarks, and one through posts on X by people who
built or measured what they describe. Every lead cited here was re-read at
its source, except posts on X, which were read on the post's own page and
are cited by URL. Agreement between searches counts for nothing. Sources
read at these commits: Koka `a73c1c1`, Lean 4 `e8ac1ea2`, Roc `d94aa74d86`,
Gleam `a858541`, PyPy `845ab4e37`, actions/runner-images `237b61eac`.

## 1. How native code manages memory (row 12)

#139 recommends non-atomic reference counting inserted by the compiler,
with no reuse in place in 14a.

**What holds.**

- Non-atomic counts. Perceus measured all-atomic counts in Koka: "a
  slowdown from 5% (rbtree) up to 59% (nqueens) across our benchmarks"
  (Reinking, Xie, de Moura and Leijen, PLDI 2021,
  [paper](https://www.microsoft.com/en-us/research/wp-content/uploads/2021/06/perceus-pldi21.pdf),
  section 4). The stage 14a target is single-threaded. Revisit sharing
  before [stage 14e](../../ROADMAP.md#14e-applications-that-interact-with-other-systems).
- A language shaped for it. Chris Lattner: "ARC only works for Swift because
  the language was designed for it. This includes a strong focus on value
  types instead of reference types, support for in-place updates"
  ([post](https://x.com/clattner_llvm/status/1331684327571263495),
  2020-11-25). Accord's values are immutable and can't form cycles (row 5).
- No regret found. No post or paper from a maintainer of Koka, Lean, Roc,
  Swift or Nim regretted reference counting. Mitchell Hashimoto, on
  Ghostty: "Even under style heavy workloads our ref counting doesn't show
  up on benchmarks at this stage"
  ([post](https://x.com/mitchellh/status/2081841479375585737), 2026-07-27).

**What changes.**

- **Reuse in place has a measured price.** Perceus's "no-opt" build, with
  reuse analysis and drop specialization off, was "more than 2× slower" on
  `rbtree`, "only just slightly slower" on `deriv`, where values are shared,
  and on `cfold` used "11% less memory", since reuse holds on to memory.
  `wc` allocates almost nothing per chunk (its machine state holds
  integers), so 14a's target barely pays it. 14b must state it, and reuse
  should be planned as its own later slice, not left open.
- **The header is the one-way part, so fix it on purpose.** Lean 4's
  object header is a 32-bit count and a 32-bit word of size, other and tag
  (`m_rc`, `m_cs_sz:16`, `m_other:8`, `m_tag:8`, `src/include/lean/lean.h`).
  Koka's is 64 bits: scan count, a private byte, a 16-bit tag and the count
  (`kk_header_t`, `kklib/include/kklib.h`). Layout changes cost: Sebastian
  Ullrich measured a 45-bit count in an 8-byte header to "incur up to 10%
  runtime cost in some benchmarks", which LLVM 8 then "(almost) completely
  neutralizes" ([post](https://x.com/derKha/status/1166395560695357440),
  2019-08-27, and its thread). Row 13's calls to outside code will see this
  header, so 14a-c should settle its width, the tag's width and where the
  count sits, and record them in the native code constraints.
- **Freeing needs no stackless walk.** Koka frees without recursion ("we
  only have a stackless free", `kklib/src/refcount.c`) because its data
  types nest without bound. Accord rejects a type that contains itself, so
  freeing a value recurses at most as deep as its type's declared nesting.
  14a can free recursively; a recursive type, if one is ever added, brings
  this back.

**Strongest argument against.** A tracing collector needs no count traffic
and no header count. Patrick Walton points to "Down for the Count?" (2012),
which measured optimized reference counting against tracing GC in Java,
with deferred counting for the stack
([thread](https://x.com/pcwalton/status/1844805240840687739)); that paper
wasn't read for this brief (`UNVERIFIED`). It doesn't fit 14a: a collector
in the trusted base, pauses, and a runtime to port for row 13's calls.

**Recommendation:** keep #139's decision 1, plus: the header layout is
decided in 14a-c and recorded; reuse in place is a named slice after 14a;
14b states the cost of counts without reuse.

**Evidence that would change it:** a 14a-c measurement where counting
dominates `wc`'s run time, or a stage 13 program whose native run is
dominated by allocation that reuse would remove.

## 2. How `Text` is stored

#139 recommends an array of 32-bit code points, encoded to UTF-8 only when
written. Row 6 fixes the semantics, not the storage: length, `<` and
indexing count code points, up to U+2FFFF.

| Option | Indexing | Memory for ASCII | Writing it out | Precedent |
| --- | --- | --- | --- | --- |
| A. Array of 32-bit code points | Constant | 4 bytes per character | Encode to UTF-8 | Godot ([post](https://x.com/aaronfranke7/status/1484369478792069122)) |
| B. Flexible width: 1, 2 or 4 bytes per character, set by the widest | Constant | 1 byte | Encode unless all ASCII | CPython, [PEP 393](https://peps.python.org/pep-0393/) |
| C. UTF-8 with an index built on first indexing | Constant after the first index | 1 byte, plus the index when built | None | PyPy (`create_utf8_index_storage`, `rpython/rlib/rutf8.py`) |
| D. UTF-8 with breadcrumbs | Amortized | 1 byte | None | Swift 5, for UTF-16 offsets ([blog](https://www.swift.org/blog/utf8-string/)) |

What the sources say:

- PEP 393 measured, on a Django application, Unicode storage of 2,216,807
  bytes against 6,378,540 for 32-bit characters, and "slowdowns of 1% to
  30%" on `iobench`, `stringbench` and `json`.
- Swift moved to UTF-8: "SwiftNIO saw a 20% speed improvement when serving
  up the homepage of swift.org by just upgrading to Swift 5, due to skipping
  this transcoding", and "UTF-8 uses 50% less memory" for ASCII. Its
  breadcrumbs convert UTF-16 offsets, not code-point positions; using them
  for code points is untried.
- PyPy keeps constant indexing over UTF-8: "we create an index structure
  for a string the first time it is indexed into. Most strings are never
  indexed though" ([post](https://x.com/pypyproject/status/1139191986441850880),
  2019-06-13). Its index stores every fourth character's position, in blocks
  of 64 characters.
- The language designers who answered Tim Sweeney's question about Swift's
  strings chose UTF-8 with library functions (Odin:
  [post](https://x.com/TheGingerBill/status/1484501860497174533)).

**Where Accord stands.** `wc` indexes texts by position (`position`,
`written`, `forces_single`), but its texts are arguments and file names;
its hot path is `Bytes`. So 14a and 14b barely exercise `Text` storage. What
makes the choice costly is not speed but exposure: once row 13's calls to
outside code see a `Text`'s layout, it is an interface.

**Recommendation:** A for 14a, as #139 says, with one added rule: a
`Text`'s layout never crosses a boundary. Outside code receives and returns
UTF-8 copies. The storage then stays an implementation choice that a later
stage can change to C, PyPy's design, when a target indexes large texts or
a measurement shows the memory matters. A is the simplest runtime to trust,
and the runtime is trusted.

**Strongest argument against:** every recent language that changed its
strings moved to UTF-8, and A converts on every write. C avoids both at the
cost of a lazily built index in the trusted runtime.

**Evidence that would change it:** a stage 13 or 15 target that holds or
writes large texts, or a measurement where encoding at output shows in a
native run.

## 3. How Accord reaches LLVM, and which LLVM

#139 recommends textual IR written by the compiler and compiled by `clang`,
"LLVM 18 and later", with IR kept to a subset that a range of versions
reads.

**What changes.**

- **Textual IR has no compatibility promise.** LLVM's developer policy:
  "The textual format is not backwards compatible. We don't change it too
  often, but there are no specific promises." Bitcode has one: "The current
  LLVM version supports loading any bitcode since version 3.0"
  ([DeveloperPolicy](https://llvm.org/docs/DeveloperPolicy.html), read
  2026-12-04). The release notes list textual changes in every major from
  18 to 23, among them debug records replacing `llvm.dbg.*` (19), recursive
  types disallowed (20) and `nocapture` replaced by `captures(none)` (21)
  (`UNVERIFIED` beyond the policy page: from the notes' text as quoted by a
  search, not re-read). "LLVM 18 and later" can't be a promise; it can only
  be a tested range.
- **The runners moved.** Accord's CI ran on `ubuntu-26.04` on 2026-12-04
  (run 47429702036). The runner images list: Ubuntu 26.04, "Clang: 20.1.8,
  21.1.8, 22.1.2"; Windows Server 2025, "LLVM 20.1.8"; macOS 26 arm64,
  "Clang/LLVM 21.0.0" and Homebrew's "20.1.8 - available on `$(brew --prefix
  llvm@20)/bin/clang`". #139 cites Ubuntu 24.04 (clang 16 to 18) and
  Windows Server 2022, which are no longer the `-latest` images. The
  version every runner has is 20.

**How others do it.** GHC writes textual IR and states a supported LLVM
range for each release (`UNVERIFIED`: from its user guide as quoted by a
search); a GHC developer noted its textual IR "did not break from 3.9 to 4"
([post](https://x.com/angerman/status/841647099636666371), 2017). Odin
dropped its textual-IR backend for the LLVM C API, and Crystal uses the C
API; Zig plans to write bitcode itself, partly to cut its LLVM surface
([ziglang/zig#13265](https://github.com/ziglang/zig/issues/13265)); all
three `UNVERIFIED` beyond the issue titles quoted.

| Option | Version coupling | Cost |
| --- | --- | --- |
| A. Textual IR, a declared range of LLVM majors, each tested in CI | A break inside the range fails CI | The range is a maintained list; `accord build` refuses a clang outside it |
| B. Bitcode written by Accord | Read by every later LLVM | A bitcode writer in the compiler; the IR can no longer be read and rerun by hand |
| C. The LLVM C API through `llvm-sys` or `inkwell` | One LLVM per build | Every `cargo test` builds against a full LLVM on three platforms (#139, decision 2) |

**Recommendation:** A, with the range starting at LLVM 20, the version all
three runners have, and CI testing the lowest and highest version present
on its runners. On macOS, CI names Homebrew's `llvm@20` clang explicitly.
The `.ll` file is kept beside the executable, as every SMT-LIB obligation is
today. The receipt records the clang version, as #139 says.

**Strongest argument against:** B removes version coupling entirely, which
is Zig's reason; A will need a fix each time LLVM changes a construct
Accord writes.

**Evidence that would change it:** a break inside the declared range that
can't be written around in a day, or the range growing past what CI covers.

## 4. The native runtime (row 11)

#139 recommends a Rust static library built from the same source as
`accord run`'s runtime.

**What the sources add.**

- Linking: `rustc --print native-static-libs` prints the system libraries a
  `staticlib` needs ([rustc book](https://doc.rust-lang.org/rustc/command-line-arguments/print-options.html)).
  On MSVC, two Rust static libraries from one workspace can't be linked into
  one program without `/FORCE:MULTIPLE`
  ([rust-lang/rust#143931](https://github.com/rust-lang/rust/issues/143931),
  `UNVERIFIED`: title read only). One library per executable avoids it.
- Panics: "When compiling code with the abort panic strategy, the optimizer
  may assume that unwinding across Rust frames is impossible, which can
  result in both code-size and runtime speed improvements"
  ([Reference, panic](https://doc.rust-lang.org/reference/panic.html)).
  Projects that need unwinding at the boundary are libraries hosted by
  another language: Polars keeps a Python REPL alive after a panic
  ([post](https://x.com/RitchieVink/status/1774484330825261530)), and R
  bindings clean up by catching it
  ([post](https://x.com/minigamedev/status/1774502867316937161)). A native
  Accord executable is a whole program, so it has no host to keep alive.
- Size: one measurement of a small Rust binary with `panic=abort`, thin LTO
  and stripped debug information gave about 402 KB
  ([post](https://x.com/joseph_h_garvin/status/1892585191543119972)).
  Nobody measured process start-up time with a Rust runtime linked in.

**Recommendation:** keep #139's decision 5, built as one static library with
`panic = "abort"` and `extern "C"` entry points. A panic hook writes the
site to standard error and exits 4, as `accord run` does for a run it can't
finish, so the executable stays fail-closed with the interpreter's exit
codes. 14a-a measures the executable's size and start-up time and records
both, since no source does.

**Evidence that would change it:** start-up time that dominates a short
run, or a row 13 decision that lets outside code call into the runtime and
needs unwinding.

## 5. The command

#139 recommends `accord build <path> --native --out <dir>`. Today `accord
build <path> --out <folder>` writes TypeScript ([reference](../typescript.md)).

Gleam, which also has more than one target, takes `gleam build --target
erlang|javascript` (`compiler-cli/src/lib.rs`, `compiler-core/src/build.rs`).
A boolean `--native` names one target; a third one, such as WebAssembly,
would need another flag that conflicts with it.

**Recommendation:** `accord build <path> --target typescript|native --out
<dir>`, `typescript` by default, so today's command keeps its meaning. It
is a public surface, so the `cli-design` review runs on it in 14a-a, before
the code.

## 6. Validation

#139 recommends differential testing against the interpreter and the
generated TypeScript, and no flag that relies on a proof. Nothing found
changes it, and one point strengthens it. Differential testing of C
compilers mostly finds bugs in the program: Shaohua Li, an author of
CompDiff, puts it at ">99%"
([post](https://x.com/shao_hua_li/status/1640667139139944448)), because C
programs have undefined behavior. Accord's semantics have none, so a
disagreement between executors is a compiler or runtime bug. What
differential testing misses is any input not tried; Cristian Cadar, who
measured the real-world effect of compiler bugs, found it "quite limited
overall" ([post](https://x.com/c_cadar/status/1421565449741996033)).
Translation validation of an LLVM backend has been published since #139
(a paper on LLVM's AArch64 backend, `UNVERIFIED`: title only); it checks
LLVM's step, not Accord's.

**Recommendation:** keep decision 3 as #139 states it.

## 7. Integer overflow, division and bounds

No source changes #139's decision 4: checked operations in the core, the
boundary checks as `accord run` makes them, exit 4 on a failure.

## Decisions for the maintainers

1. **Memory:** non-atomic reference counting inserted by the compiler, no
   reuse in place in 14a (#139), plus: the header layout is decided in
   14a-c and recorded in the native code constraints; reuse in place is its
   own slice after 14a; 14b states the cost. Consequence: 14b's numbers
   carry the price Perceus measured for no reuse on allocation-heavy code.
2. **`Text`:** 32-bit code points in 14a (#139), plus: its layout never
   crosses a boundary; outside code gets UTF-8 copies. Consequence: the
   storage stays changeable; PyPy's lazily indexed UTF-8 is the candidate
   when a target needs it.
3. **LLVM:** textual IR through clang, for a declared range of LLVM majors
   starting at 20, the lowest and highest on the runners tested in CI;
   Homebrew's `llvm@20` named on macOS. Consequence: a new LLVM major is a
   tested addition to the range, not an assumption.
4. **Runtime:** one Rust static library, `panic = "abort"`, a panic hook
   that exits 4, `extern "C"` entry points; 14a-a records size and start-up
   time. Consequence: no unwinding across the boundary until a row 13
   decision needs it.
5. **Command:** `accord build <path> --target typescript|native --out
   <dir>`, reviewed with `cli-design` before 14a-a's code. Consequence:
   one flag for every later target.
6. **Validation and checks:** #139's decisions 3 and 4 unchanged.

## Not verified for this brief

- LLVM release notes 18 to 23, read only as quoted by a search.
- GHC's supported LLVM ranges, Odin's and Crystal's reasons, Zig's plan,
  each beyond the issue or page titles quoted.
- Whether `clang` is on `PATH` on the Windows and macOS runners, and which
  LLVM Apple's clang on macOS 26 is based on.
- Start-up time of an executable linked with a Rust static library.
- "Down for the Count?" (2012) and the 2026 paper on translation validation
  of LLVM's AArch64 backend.
- IBM's study of Swift's reference counting (Arnold and Grove), seen only in
  a search result.
