# Historical E2 scoring fixtures

These are synthetic controls from CPython 3.13.12 at Accord revision
`032740a`. There are no participant observations. The files live outside
the frozen materials manifest.

[`self-test.json`](self-test.json) records the 15 top-level scorer calls
made by the eight tests in `test_score.py`, grouped by test name in call
order. Each call includes a snapshot of its rows and key, the function,
the repetition count when applicable, and either the returned value
(`expected`) or the rejected measurement's ValueError message (`error`).
Nested summaries inside an analysis are already represented in its result.
The six materials tests discovered by the same command exercise the card
generator separately.

[`control.json`](control.json) records the full positive control. Take the
first call in `test_complete_positive_control_and_false_positive_guardrail`
from the self-test file. Run `analyze` on its 180 rows and key with 10,000
repetitions instead of 100. The historical seed is 4607. The result is
complete and meets the draft pass mark. Both files use
`json.dumps(value, indent=2, sort_keys=True, allow_nan=False)` followed
by one LF, encoded as UTF-8.

Compare deterministic counts, dispositions and validation results directly.
The bootstrap intervals record the historical Python random stream. A
different seeded generator can change resamples and interval endpoints.
