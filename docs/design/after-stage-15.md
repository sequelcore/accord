# What comes after stage 15

**Decision · 2026-12-27 · checked at `78063f2`**

Stages 0 to 15 gave Accord proofs, TypeScript and native output, a connected
application and editor tools. This record says what the next stages are for,
in what order, and what evidence set the order. The
[roadmap](../../ROADMAP.md#stages) owns each stage's target and status.

## Decision

Any part of Accord may be redesigned or replaced, including its syntax,
compiler and backend. A replacement is adopted when a measurement shows that
it is better for people, agents or the evidence a check gives. Work goes in
this order:

1. **Remove known false approvals** (stage 16), then make the comparison of
   two revisions trustworthy for whole packages (stage 17).
2. **Stop repeating work** in `check` and `build` (stage 18), and check
   native output independently of the code that writes it (stage 19). These
   two can proceed side by side.
3. **Settle the language surface** from results with people and agents (stage
   20), then work on native speed (stage 21) and use outside this repository
   (stage 22).

## Evidence

### A comparison can approve a reversed answer

Swapping the written values of `Allow = "allow"` and `Block = "block"` in a
guard makes its TypeScript module return `"allow"` where it returned
`"block"`. At this revision `accord diff` calls the two `equivalent`, exits
0, and both have the same `review_hash`. Proofs read variants by position, so
the proof is right and the comparison is not
([#288](https://github.com/sequelcore/accord/issues/288)).
[#268](https://github.com/sequelcore/accord/issues/268) lists other edits
that `diff` misses. A review tool that approves such an edit is worse than a
slow one, so this comes first.

### Repeated checking costs more than code generation

- The [December baseline](measurements/2026-12-23-stage-14d1-baseline/README.md)
  measured warm checks of 40.2 s for `wc`, 15.3 s for the E2 scorer and
  148.5 s for the E2 materials generator. Native builds took 3.5, 4.3 and
  10.5 s. Each check is one run on one machine, before later solver changes,
  so stage 18 starts by measuring again.
- An [earlier trace](verification-feedback.md#evidence-and-limits) of a small
  program spent 9.00 of 9.06 s of a warm check in mutation. That is one
  program. How the time divides on `wc` is open
  ([#207](https://github.com/sequelcore/accord/issues/207),
  [#220](https://github.com/sequelcore/accord/issues/220)).
- At the decision revision, `accord build` attached no ledger for either
  target. By [the stage 18 measurements](measurements/2026-12-31-stage-18/README.md),
  both build targets used the shared ledger. The measurements separate
  repeated verification from native compilation.
- The same baseline attributed about 60% of the build time of both E2
  programs to `clang -O2`. A spot check at this revision gave less for the
  scorer: 1.6 s to compile its LLVM IR, without linking, in builds of 5.3 and
  6.2 s. Measure the split again before changing it. Lower optimization and
  separate objects are cheaper to try than a new backend.

### Backends can agree on a wrong answer

The solvers, interpreter and native code read some decisions from one place:
the width of an operation, the rational arithmetic, and how `match` and
`fold` are rewritten. Comparing them cannot expose a mistake there. Expected
results written by hand can.

[A translation experiment](measurements/2026-12-13-native-translation/README.md)
compared 12 functions with their LLVM over every admitted input and caught
all eight planted faults. Its own reader had two holes. Stage 19 extends it
([#177](https://github.com/sequelcore/accord/issues/177)) and plants faults
in the reader too.

Testing Dafny with random programs for three months found 31 confirmed bugs,
19 of them in its compilers
([Irfan et al., 2022](https://ahmed-irfan.github.io/papers/issta22.pdf)).
Accord's differential tests vary the inputs of existing programs. Stage 16
adds generated programs.

### Familiar syntax and clear errors come before a shorter syntax

- In 2,000 agent runs, OCaml used 1.28 to 1.69 times Python's output tokens,
  depending on the model. Its solutions were about as long as Java's, and the
  extra tokens went mostly to recovering from errors
  ([Wu et al., 2026](https://arxiv.org/abs/2607.22807)).
- In a language that models had never seen, with familiar C-like syntax,
  Claude Sonnet 4.5 solved 58.0% of problems against 87.5% in Python.
  Examples and one added rule had raised it from 16.5%
  ([Kumar et al., 2026](https://arxiv.org/abs/2605.15607)).
- 86 programmers judged incorrect generated assertions correctly 49% of the
  time and correct ones 74%, with similar confidence
  ([Kaufman et al., 2026](https://arxiv.org/abs/2607.08885)).

None of these studies used Accord. They support measuring total tokens per
honest success, counting failed attempts, and showing a reviewer concrete
inputs and results. They do not show that Accord's review view helps. E2, E3
and E4 have not been run.

## Not planned, and what would reopen it

| Option | Why not now | Reopen when |
| --- | --- | --- |
| Prove the whole compiler correct | It freezes a language that is still changing. Checking each output reaches the same executable in steps. | The semantics are stable and per-build checks leave a gap that matters |
| A second native backend | Checking costs more than code generation in the baseline | Code generation and linking exceed half the time from edit to run, after cheaper LLVM settings |
| A general incremental query engine | Parsing and type checking were a small cost in the one small program traced. An undecided answer also depends on budgets and tool versions. | A trace shows compiler passes, not solvers or mutation, dominate |
| A breaking syntax change | No result shows that syntax, rather than errors or examples, limits people or agents | A registered comparison meets the stage 20 threshold |
| Proof certificates by default | The compiler's translation to the solver stays trusted either way | [#231](https://github.com/sequelcore/accord/issues/231) reports coverage and cost on Accord's own queries |

For #231, start with cvc5's own proof format. Its authors report proofs
without gaps for the standard logics that don't use floating point, and say
that the Alethe format covers only uninterpreted functions, linear arithmetic
and quantifiers
([Reynolds et al., 2026](https://www.schurr.io/pubs/ijcar2026.pdf)). A probe
here with cvc5 1.4.2 wrote a proof for one query over a sequence, a text and
an enum, and Alethe refused it. No independent checker has read that proof.

## How this was checked

The maintainer chose this direction after AI-assisted reviews of Accord and
of other compilers and verifiers. Model agreement is not evidence. The
`diff` defect was reproduced with a release build, the source claims about
Accord were read in its code, and the figures cited from papers were read in
the papers. No other project's tool was run.
