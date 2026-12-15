# Comparing recursive specifications

The question for [contract comparison](../diff.md#spec-functions) is
whether two revisions can use one interpretation of a recursive function.
A source edit alone cannot answer it. In a sum, swapping the arguments of
addition preserves the result. Swapping the arguments of subtraction can
change it.

## Proof rule

First check definedness, including termination, independently in each
revision. Assume neither revision's equations during the induction step.
Give each pair of recursive functions a distinct, arbitrary function with
the same parameter and result sorts. Equal arguments to that function give
equal results. Different arguments need not. Ordinary helpers keep their
own definitions in each revision.

Ask both solvers whether any input and any choice of these functions can
make the two bodies differ. Include all branches, even those outside the
caller's requirements. Spec arithmetic is mathematical, so this query
adds no machine integer bounds. Only two answers of `unsat` establish the
identity. A model here can assign impossible results to recursive calls,
so it cannot serve as a counterexample to a contract.

Why this suffices follows from uniqueness. Substitute the old functions
for the arbitrary ones. Each old equation holds by definition. If every
pair passed, the old functions also satisfy every new equation. The new
equations have a unique solution by induction on their well-founded calls.
Accord rejects mutual recursion, so dependencies can be considered before
their callers.

The same argument works when one equation expands its self calls once.
The original solution satisfies the expanded equation, and the remaining
calls descend further in the same order. This covers a loop written with
two steps per call. The expansion limit bounds proof search, without
bounding the inputs covered by a successful proof.

## Replacing recursion with a formula

When only one recursive function occurs across both revisions, try each
reachable spec function in the other revision with matching parameter
and result types until one succeeds. Substitute its body for the recursive calls, then ask
both solvers whether one step of the original equation differs from the
formula anywhere. This checks the base case as well as the step, even
outside the caller's domain. A formula shifted by one can satisfy the
step while failing at zero. If both solvers rule out a difference, the
formula is a solution, and termination guarantees uniqueness.

## Carrying a running sum or product

Consider a direct sum `F(n)` and a tail-recursive sum `G(n, a)` that adds
`n` to a running total `a` before making the next call. Proving equality
only at `a = 0` gives no hypothesis for the next call, where `a` has changed.
Instead, try `G(n, a) = a + F(n)` for every `n` and `a`. For products,
try multiplication. These are candidates that both solvers must check.

Write `R(H)` for the candidate using an arbitrary function `H` in place
of `F`. Compare one step of `G`, interpreting its recursive calls as
`R(H)`, with `R` applied to one step of `F` whose recursive calls use
`H`. Both sides include the base case. If the two expressions agree for
every `H`, substitute the actual `F`. One step of `F` now equals `F`,
so `R(F)` solves the equation for `G`. The independently checked
termination of `G` makes that solution unique.

The rule tries each position where dropping one integer parameter of
the result type leaves the other parameters in order with matching types.
It requires one recursive definition per side. Ordinary helpers retain
their definitions. Only the joint solver query uses the proved relation.
Counterexamples still run against the original revisions.

[Aguirre et al., Appendix D](https://arxiv.org/pdf/1703.05042#page=44)
give a relational proof of factorial with an arbitrary accumulator.
[Mutual Summaries](https://www.microsoft.com/en-us/research/wp-content/uploads/2016/02/paper-58.pdf#page=8)
explains how ignoring an extra parameter can make a shared function
unsound. The regression tests include an incorrect initial value and a
fault triggered only by one accumulator value outside the caller's domain.

## Alternatives and evidence

* [Microsoft Research's SymDiff](https://www.microsoft.com/en-us/research/project/symdiff-differential-program-verifier/)
  compares properties across programs. Here only a proved equality of the
  paired definitions permits sharing. The caller's two contract implications
  still need independent checks.
* [Sayedoff and Strichman](https://arxiv.org/abs/2207.14364) describe
  abstracting recursive calls and matching different recursion patterns.
  Searching for arbitrary alignments or arbitrary accumulator relations
  would raise the cost and require new proof obligations. This rule uses
  name and call order to propose pairs and one extra expansion in either direction.
* [Verus](https://verus-lang.github.io/verus/guide/recursion.html) limits
  recursive expansion. [Dafny users](https://stackoverflow.com/questions/65165650/understanding-the-fuel-attribute-in-dafny)
  have encountered surprising results when varying that limit. Increasing
  it alone cannot establish equality at every depth.
* [F*](https://fstar-lang.org/tutorial/book/part1/part1_termination.html)
  checks decreases on recursive calls. [Lean's functional induction](https://lean-lang.org/doc/reference/latest/Tactic-Proofs/Tactic-Reference/#fun_induction)
  follows the function's recursion. Accord reuses its existing termination
  checks and keeps the induction argument internal to comparison.
* [Effect's equivalence functions](https://effect.website/docs/v4/behaviour/equivalence)
  illustrate why the relation matters. A custom comparison that ignores
  part of a result would be insufficient here. The rule requires equality
  of the entire result at the same arguments.

The regression cases in `crates/accord/tests/diff.rs` exercise both
directions, helper extraction and independent contract changes. The
induction module tests changes to guards, base cases, recursive arguments
and results, including a fault outside the caller's input domain.
