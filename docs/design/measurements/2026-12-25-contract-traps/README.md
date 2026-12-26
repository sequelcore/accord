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

## Results

[`observed-14e8fce.json`](observed-14e8fce.json) holds what the registered
revision reported for each probe, and [`observed-after.json`](observed-after.json)
what the revision that adds this section reports. Rerun either with:

```sh
python run.py <accord> <output.json>
```

At `14e8fce`, 33 of the 67 probes are silent traps and 9 are reported traps.
The other 25 are not traps. `a18` counts as reported because its machine is
`incomplete`, though what stays undecided isn't the repeated name.

[Contracts that say less than they read](../../../misreadings.md) explains
the confirmed traps to a reviewer.

### Changes after registration

- `run.py` passed `--json` before the path, which `accord check` refuses. It
  now passes it after, takes the output file as an argument, and can run
  some probes alone.
- The manifests of `a16` and `a17` had no `[package]` line and were refused
  before the names they test.
- `a18` was added once `a06` had been accepted, to try the same in an event.

No other probe changed.

### Predictions that were wrong

| Probe | Predicted | Observed |
| --- | --- | --- |
| `a06` | Rejected | Verified: a parameter written twice was accepted, and the name meant the second |
| `a18` | Verified | Incomplete: whether the event is ever allowed was undecided |
| `f01` | Undecided | Verified. The claim is true, so this is no trap |

### Confirmed traps, now diagnosed

Each is a silent trap at `14e8fce` except `d03` and `a18`, which were
reported in another way.

| Probe | Reads as | Means | Conformance case | Diagnostic |
| --- | --- | --- | --- | --- |
| `a01` | `Below(cap)` compares the field with `cap()` | It binds a new name | `match-binder-named-as-function` | Rejected |
| `a06` | Both parameters named `n` are read | Only the second is | `parameter-twice` | Rejected |
| `a18` | The same, in an event | The same | `machine-parameter-twice` | Rejected |
| `a07` | `Passed` is the variant | It is the parameter | `parameter-named-as-variant`, and `packages/variant-names` across packages | Rejected |
| `a10` | `Below(…)` is the variant | It is the function on one side of `==`, the variant on the other | `function-named-as-variant` | Rejected |
| `a11` | `Outcome` is the type | It is the parameter | `parameter-named-as-type` | Rejected |
| `a15` | `Light` is the enum | It is any type | `type-parameter-named-as-type`, `enum-parameter-named-as-type`, `record-parameter-named-as-type` | Rejected |
| `d01` | A quantity of 0 gives 0 | No caller may pass 0 | `misread-premise-excluded` | Warning |
| `d02` | Large readings give 0 | No `i32` is that large | `misread-premise-width` | Warning |
| `d03` | The one `ensures` limits the result | Its left side never holds, so any result will do | `misread-premise-alone` | Warning, and the open case |
| `d04` | An order in both states is flagged | No order is in both | `misread-premise-contradiction` | Warning |
| `j01` | The receipt shows the clause | It showed the clause's first line | `clause-over-lines` | The receipt shows all of it |
| `j02` | The receipt shows the clause | It cut the text at `//` | `clause-text-slashes` | The receipt shows all of it |

`a09` is `a10` with the sides of `==` swapped, where both readings agree. It
is rejected with it. `a14`'s clause was cut as `j01`'s was, which hid its
labels.

The warnings are printed in the text view only and change no standing, exit
code or receipt. `obligation::premises` and `evidence::idle_ensures` decide
them, and only where both solvers find no input.

### Confirmed traps with no new diagnostic

Each has a conformance case that fixes what it means.

| Probe | Reads as | Means | Conformance case | Why no diagnostic |
| --- | --- | --- | --- | --- |
| `a13` | One name | Two that look alike | `misread-look-alike-names` | Refusing characters changes which source is accepted |
| `a14` | The fields in order | The labels swap them | `misread-pattern-labels` | A label may be followed by any name, and swapped names are sometimes meant |
| `b01` | Whether the sum wraps | Always `false` | `misread-wraparound` | Clauses are mathematical on purpose. A test for a clause that is always false is separate work |
| `c01` | Every blocked payment is denied | Only those no row above takes | `misread-row-order` | It is what a table means. An `ensures` catches it (`c02`, `misread-row-order-fault`) |
| `c04` | The row denies many amounts | It is reached at one | `misread-row-for-one-input` | The same: a row reached at all has a use |
| `d05` | A locked door stays shut | No event locks it | `misread-premise-unreached` | It needs a proof over reachable states, not one query over inputs |
| `d06` | Two limits on the callers | No call is allowed | `misread-requires-contradict` | Already warned of |
| `d07` | `result` says whether `n` is positive | It may be `false` for a positive `n` | `misread-implies-one-way` | Already an open case |
| `d08` | `(a implies b) implies result` | `a implies (b implies result)` | `misread-implies-chain` | Already an open case. Requiring parentheses changes the syntax |
| `e01` | Every score passes, and it is signed | `signed` is asked for each score | `misread-quantifier-and` | Requiring parentheses changes the syntax |
| `e02` | One zero makes `result` true | The `implies` is inside the `any` | `misread-quantifier-implies` | The same |
| `e03` | The result holds the values over the limit | `[]` will do | `misread-all-of-result` | Already an open case |
| `e04` | The reviewers approved | There may be none | `misread-all-of-nothing` | `all` over an empty list is right in most contracts |
| `e05` | The same elements in another order | Repeats aren't compared | `misread-same-members` | Already an open case |
| `f04` | The result is sorted | What `is_sorted`'s body says | `misread-spec-fn-name` | No check can judge a name. The receipt shows the body |
| `f05` | The element at `k` | A default outside the list | `misread-spec-fn-default` | A spec function has a value everywhere. Its body says which |
| `g01` | It doubles | It stays in range | `misread-no-ensures` | [#269](https://github.com/sequelcore/accord/issues/269) owns the standing of a function with no `ensures` |
| `g03` | The intent was proved | Nothing checks it | `misread-intent` | Listed for every function as `intent_alignment` |
| `g04` | Callers know the example | They know the `ensures` | `misread-example` | Already a weak callee |
| `g05` | Free at 0 only | Free for every `n` from 0 | `misread-freedom` | The receipt lists each freedom |
| `h01` | The machine keeps rules | It states none | `misread-machine-no-rules` | It belongs with #269: what `verified` says when nothing was claimed |
| `h02` | `cancel` stops the job | Invariants limit states, not events | `misread-event-name` | No clause can say what an event does, so a claim needs new syntax |
| `i01` | `admin` is refused | The literal holds an unseen character | `misread-unseen-character` | Refusing characters changes which source is accepted |
| `i02` | Equal texts | Two ways to write `é` | `misread-composed-accent` | The same |
| `i03` | A clause | Part of a comment, after a carriage return | `misread-comment-return` | The same |
| `i04` | A clause | Part of a comment, by its direction | `misread-comment-direction` | The same |
| `i05` | Dictionary order | Code point order | `misread-text-order` | The order is documented, and a language's order depends on the reader |
| `k01` | The text was written | It may be | `misread-effect` | No clause can speak of an effect, so a claim needs new syntax |

`g02`, a function with only an intent, is `unverified`, and that says it.

### Tried and not found

| Probes | Tried | Observed |
| --- | --- | --- |
| `a02`, `a03`, `a04` | A pattern, a quantifier or a `let` that hides a parameter | Rejected |
| `a05` | A parameter named `result` | Rejected |
| `a12` | A function named as a built-in one | Rejected |
| `a17` | A parameter named as an imported package | Rejected |
| `a08` | A variant that two enums have | Each side's type decides, so both readings agree |
| `a16` | An import that changes what a name means | Both readings agree |
| `b02`, `b04` | A clause that holds past the width, over code that would wrap | Overflow refuted |
| `b03` | An unsigned difference below zero | Refuted |
| `b05` | A `u8` spec function at an argument past 255, to prove a false claim | The spec function's termination is refuted, and the claim is blocked |
| `b06` | A spec function's result past its width | Refuted |
| `b07`, `b09` | The length limits of texts and maps, to prove a claim false past them | Undecided |
| `b08` | A `decimal` product taken as exact | Refuted |
| `c02` | A row out of order against an `ensures` | Refuted |
| `c03` | A row nothing reaches | Refuted |
| `f01` | A true claim that needs more than one unfolding | Proved |
| `f02` | A false claim past one unfolding | Refuted |
| `f03` | A claim that needs induction | Undecided |
| `g06` | A freedom that drops an `ensures` | Refuted: the `ensures` still holds everywhere |
| `h03` | An event nothing allows | Refuted |
| `k02` | A third of a number, three times | Exact |

No probe gave a proof of a claim that is false as Accord defines it.

### Effect on existing programs

No existing conformance case uses a name that is now rejected: each keeps its
declared outcome.

The `implies` warning was looked for in 68 existing cases, those that are
accepted and hold an `ensures` with an `implies` on one line, and in nine
programs of `conformance/programs`: `axios-retry`, `cedar`, `db-counts`,
`file-counter-ui`, `opossum`, `semver`, `serve-items`, `shared-enum` and
`tesota`. None is warned of. A later scan asked the same of `wc`,
`e2-scorer`, `e2-materials`, `file-counter-service` and `serve-wc`, with the
solvers' usual limits and with the smaller ones below. It gave no warning
either. The faulty copies weren't scanned.

Once `main` at `c98e5c6` was merged, the packages and programs in
`conformance` were scanned again with the smaller limits, `safety-net` and the
faulty copies included. The 209 that are accepted get no warning. The only
names rejected are the two that `packages/variant-names` is there to reject.

### Cost of the warning

The warning first asked both solvers each question with their usual limits. A
left side neither could settle then used all of both, on every check, since
only a settled answer is kept. It now asks Z3 first and cvc5 only where Z3
finds no input, each with a fiftieth of its usual limit (300,000 and 20,000
units), and asks every question at once.

`accord::idle_ensures` alone, a release build, three rounds with no stored
answer, on 12 threads with other work running:

| Program | Before | After |
| --- | --- | --- |
| `e2-materials` | 17.0, 55.1 and 33.0 s | 2.5, 2.3 and 2.4 s |
| A function over a `Map<Text, i64>` with two `implies` | 94.0, 94.0 and 93.4 s | 0.2 s each |

The limits were chosen on `d01` to `d04`, their four conformance cases, and
one contract each over a map, a list, a text and a record. All 12 are warned
of at 30,000 and 2,000 units. At 10,000 and 700 the list's warning is lost.

### Left for a decision

These change what source Accord accepts, its receipt or its claims, so they
are recorded here and not made:

1. **Characters** (`a13`, `i01` to `i04`). Refuse a carriage return that
   ends no line and the characters that change direction anywhere in a file,
   and require an escape for one a literal can't show. `i03` and `i04` hide a
   whole clause from a person, so they come first.
2. **Quantifiers** (`e01`, `e02`). Ask for parentheses where part of a
   condition doesn't read the name it binds.
3. **The receipt.** Put the `requires` and `implies` warnings in its JSON,
   which changes its schema. A tool that reads only JSON doesn't see them.
4. **Machines** (`d05`, `h01`). Report an invariant whose `implies` no
   reachable state meets, and a machine that states no invariant.
