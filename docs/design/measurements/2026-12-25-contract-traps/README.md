# Contracts that say less than they read (2026-12-25)

An adversarial audit of the contract language for
[#257](https://github.com/sequelcore/accord/issues/257): which constructs
read as one claim and mean a weaker or different one, so that a person who
reviews a proved contract accepts less than they think.

## Registered before the run

This section and the files in [`probes/`](probes) were committed before any
probe was run.

- **Revision:** `14e8fce`, `accord` built with `cargo build --locked --bin
  accord`.
- **Solvers:** Z3 5.4.1 (build `145c0c51570a`) and cvc5 1.5.0 (git
  `2a078f0`), the versions `scripts/install-solvers.sh` pins.
- **Platform:** Windows 11, x86-64.

### Method

Each probe is one program whose first three lines give what its contract
reads as, what it means, and what `accord check` is predicted to report. The
body breaks the first reading wherever the construct allows it, so that a
proof of it shows the two readings differ. [`run.py`](run.py) checks each
probe in an empty folder, once as JSON and once as text.

The readings are one person's judgment of what a reviewer could plausibly
think. No reader was asked, so this audit says that a gap exists, not how
often people fall into it.

A probe is judged by what the check reported:

| Verdict | Rule |
| --- | --- |
| Silent trap | The program breaks the first reading and is `verified`, and neither a warning nor an open case says so |
| Reported trap | The program breaks the first reading and the obligations are proved, but the check reports the gap: an open case, a warning, or a standing other than `verified` |
| Not a trap | The program is rejected or refuted, or both readings are the same |

A limit listed under `not_proved` in every receipt doesn't count as
reporting a gap, but it is recorded.

### Cases

| Group | What it tries |
| --- | --- |
| `a` | Shadowing: a pattern, quantifier, `let`, parameter, type parameter, function, variant or import that reuses a name, or one that looks the same |
| `b` | Mathematical integers in clauses against fixed-width values, and the limits the solvers assume of texts, maps and `decimal` |
| `c` | The order of a decision table's rows |
| `d` | `implies` whose premise can't hold, `requires` that no input meets, and `implies` read the wrong way |
| `e` | Quantifiers: how far a condition extends, empty lists, repeated elements |
| `f` | Spec functions: one unfolding per call, names that say more than bodies, values outside the domain |
| `g` | Standing without `ensures`, intents, examples and permitted freedoms |
| `h` | Machines: no invariants, events that do nothing, events never allowed |
| `i` | Characters a reader can't see or tell apart, comments and text order |
| `j` | Whether the receipt shows a clause as it is written |
| `k` | Effects and rationals |
