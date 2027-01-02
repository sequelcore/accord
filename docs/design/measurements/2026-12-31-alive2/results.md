# Results

Written by `trial.py`. Don't edit.

## Functions

| Program | Class | Functions | validated | refuted | undecided | unsupported | tool_failure |
| --- | --- | --- | --- | --- | --- | --- | --- |
| wc | integer | 7 | 6 | 0 | 1 | 0 | 0 |
| wc | integer record | 13 | 4 | 0 | 4 | 5 | 0 |
| safety-net | integer | 4 | 4 | 0 | 0 | 0 | 0 |
| safety-net | integer record | 0 | 0 | 0 | 0 | 0 | 0 |

| Program | Function | Class | Result | Changed by -O2 | Loops before, after | Left in the whole module | Seconds | Reason |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| wc | shown (accord.fn.17) | integer record | validated | yes | 0, 0 | no | 0.995 |  |
| wc | locale (accord.fn.53) | integer record | validated | yes | 0, 0 | yes | 2.084 |  |
| wc | start (accord.machine.0.0) | integer record | unsupported | yes | 0, 0 | no | 0.038 | program doesn't type check! |
| wc | flushed (accord.fn.26) | integer record | unsupported | yes | 0, 0 | no | 0.038 | program doesn't type check! |
| wc | ascii_space (accord.fn.21) | integer | validated | yes | 0, 0 | no | 0.046 |  |
| wc | after_character (accord.fn.27) | integer record | unsupported | yes | 0, 0 | no | 0.043 | program doesn't type check! |
| wc | started (accord.fn.28) | integer record | unsupported | yes | 0, 0 | no | 0.073 | program doesn't type check! |
| wc | two_byte_space (accord.fn.22) | integer | validated | yes | 0, 0 | no | 0.038 |  |
| wc | three_byte_space (accord.fn.23) | integer | validated | yes | 0, 0 | no | 0.051 |  |
| wc | widened (accord.fn.24) | integer | validated | yes | 0, 0 | no | 0.305 |  |
| wc | point (accord.fn.25) | integer | undecided | yes | 0, 0 | no | 20.486 | Timeout |
| wc | widths.display_width (accord.fn.79) | integer | validated | yes | 0, 0 | no | 9.671 |  |
| wc | step (accord.fn.29) | integer record | unsupported | yes | 0, 0 | no | 0.042 | program doesn't type check! |
| wc | begin (accord.machine.1.0) | integer record | validated | yes | 0, 0 | no | 0.032 |  |
| wc | plus (accord.fn.56) | integer | validated | yes | 0, 0 | no | 0.144 |  |
| wc | added (accord.fn.57) | integer record | undecided | yes | 0, 0 | no | 20.123 | Timeout |
| wc | finish (accord.fn.69) | integer record | undecided | yes | 0, 0 | yes | 1.42 | SMT Error: smt tactic failed to show goal to be sat/unsat (incomplete quantifiers) |
| wc | columns (accord.fn.18) | integer record | validated | yes | 0, 0 | no | 0.162 |  |
| wc | width (accord.fn.63) | integer record | undecided | yes | 0, 0 | yes | 20.113 | Timeout |
| wc | list_width (accord.fn.73) | integer record | undecided | yes | 0, 0 | no | 0.376 | SMT Error: smt tactic failed to show goal to be sat/unsat (incomplete quantifiers) |
| safety-net | bit (accord.fn.7) | integer | validated | yes | 0, 0 | no | 0.198 |  |
| safety-net | low_bits (accord.fn.8) | integer | validated | yes | 0, 0 | no | 0.833 |  |
| safety-net | verdict.is_blocked (accord.fn.77) | integer | validated | yes | 0, 0 | no | 0.195 |  |
| safety-net | hook.exit_code (accord.fn.205) | integer | validated | yes | 0, 0 | no | 0.196 |  |

## Planted edits

| Edit | Compared | Expected | Result | Seconds | Reason |
| --- | --- | --- | --- | --- | --- |
| nsw-plus | direct | refuted | refuted | 0.246 | Target is more poisonous than source |
| nsw-plus | optimized | validated | undecided | 21.025 | Timeout |
| nsw-flushed | direct | refuted | unsupported | 0.039 | program doesn't type check! |
| nsw-flushed | optimized | validated | unsupported | 0.04 | program doesn't type check! |
| comparison-ascii-space | direct | refuted | refuted | 0.039 | Value mismatch |
| comparison-ascii-space | optimized | refuted | refuted | 0.043 | Value mismatch |
| signedness-widened | direct | refuted | refuted | 0.167 | Value mismatch |
| signedness-widened | optimized | refuted | refuted | 0.237 | Value mismatch |
| constant-three-byte-space | direct | refuted | refuted | 0.061 | Target's return value is more undefined |
| constant-three-byte-space | optimized | refuted | refuted | 0.104 | Value mismatch |
| stop-point | direct | refuted | undecided | 23.436 | Timeout |
| stop-point | optimized | refuted | refuted | 14.106 | Source is more defined than target |
| memory-added | direct | refuted | refuted | 2.016 | Source is more defined than target |
| memory-added | optimized | refuted | refuted | 2.246 | Source is more defined than target |
| branch-bit | direct | refuted | refuted | 0.191 | Target is more poisonous than source |
| branch-bit | optimized | refuted | refuted | 0.214 | Target is more poisonous than source |
| comparison-is-blocked | direct | refuted | refuted | 0.198 | Value mismatch |
| comparison-is-blocked | optimized | refuted | refuted | 0.217 | Value mismatch |
| constant-exit-code | direct | refuted | refuted | 0.194 | Value mismatch |
| constant-exit-code | optimized | refuted | refuted | 0.227 | Value mismatch |
| harmless-nuw-widened | direct | validated | validated | 0.047 |  |
| harmless-nuw-widened | optimized | validated | validated | 0.319 |  |
| harmless-signed-ascii-space | direct | validated | validated | 0.036 |  |
| harmless-signed-ascii-space | optimized | validated | validated | 0.044 |  |

## Whole module

| Program | Defined | Left after -O2 | Eliminated |
| --- | --- | --- | --- |
| wc | 99 | 37 | 62 |
| safety-net | 455 | 173 | 282 |

## Excluded functions

| Program | Reason | Functions |
| --- | --- | --- |
| safety-net | its signature uses ptr | 358 |
| safety-net | its signature uses ptr, void | 89 |
| safety-net | its signature uses void | 4 |
| wc | its signature uses ptr | 62 |
| wc | its signature uses ptr, void | 17 |

`results.json` names each one.

## Rule

```json
{
  "valid": true,
  "tool_failures": [],
  "harmless_edits_refuted": [],
  "functions": 24,
  "decided": 14,
  "decided_at_least_half": true,
  "faults": 18,
  "faults_validated": [],
  "faults_not_refuted": [
    "edit.nsw-flushed.direct",
    "edit.stop-point.direct"
  ],
  "stopping_rule_drops_it": false
}
```
