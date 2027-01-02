# Length of a formatted rational

[Issue #243](https://github.com/sequelcore/accord/issues/243) asks why a
program that prints a price checks the examples but cannot run. On the
original encoding the two joins in the constant price and the two in a
bounded function stayed undecided. The three examples passed. The solver
sees an uninterpreted formatter and can assign its result any length up to
the limit on `Text`. The interpreter cannot replay that length.

## Decision rule

Keep the length bound only if both solvers prove all seven obligations in
[`rat-format-join.accord`](../../../../conformance/cases/rat-format-join.accord)
with the existing limits. The program in
[`price`](../../../../conformance/run/price/main.accord) must print
`Total: $287.50` followed by a newline. The checks in
[`rat-format-join-fault.accord`](../../../../conformance/cases/rat-format-join-fault.accord)
must leave both unsafe joins unproved. One prefix can already fill a
`Text`. One amount has unrestricted magnitude. The negative rounding
example exercises a carry and a tie.

## Bound

Represent the absolute value as `n / d` with `d > 0`. At `p` places let
`q` be the nonnegative integer whose digits the formatter writes with a
decimal point inserted. Even rounding up by a whole unit of the last
place gives `q * d <= n * 10^p + d`. If `n <= 10^k * d`, then
`q < 10^(k+p+1)`. Writing `q` takes at most `k+p+1` digits, including
padding for values below one. A minus sign and a decimal point take at
most two more characters.

[FormatLength.lean](FormatLength.lean) checks this arithmetic for every
natural `k` and `p`, given those premises and the place value of a leading
digit. Run `lean FormatLength.lean` with Lean 4.38.0-rc2. No additional
libraries are required.

For the solver query choose `k = 1000`, the same budget as the maximum
number of fractional digits. This is a sufficient condition. It does
not restrict the magnitude of an Accord `Rat`. Outside either guard the
query keeps the ordinary length limit. The bound applies only to the
formatted part, under the surrounding bindings and guards. Every join
still has its own obligation.

## Trust

The theorem does not check the formatter implementations or the translation
to solver terms. The checker trusts the rounding error, decimal representation
and character counts just described. It says so under `text_assumptions`.
The formatter's actual characters remain opaque to the solvers.

The E2 material generator still needs its guard. Its
[`join`](../../../../conformance/programs/e2-materials/text.accord)
combines an arbitrary list of texts with an arbitrary separator. Neither
the size of the list nor a bound on one number proves that their total fits.
