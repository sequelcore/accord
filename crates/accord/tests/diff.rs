//! `accord diff`: planted weakenings are detected, each with what it newly
//! allows, and strengthenings aren't flagged.

use accord::Solvers;
use accord::diff::{Change, Comparison, Loosening, Verdict, diff};

fn compare(old: &str, new: &str) -> Comparison {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    diff(old, new, &solvers).expect("both revisions check")
}

fn only(comparison: &Comparison) -> &Change {
    let [function] = comparison.functions.as_slice() else {
        panic!("{comparison:?}")
    };
    &function.change
}

const ADD: &str = "fn add(a: i32, b: i32) -> i32
    requires a + b < 100 and a + b > 0
    ensures result == a + b
{
    a + b
}
";

#[test]
fn spec_rewrites_compare_meanings_and_follow_nested_calls() {
    let old = "spec fn twice(x: i64) -> i64 { x + x }
spec fn bound(x: i64) -> Bool { twice(x: x) <= 10 }
fn ok(x: i64) -> Bool requires bound(x: x) ensures result { true }
";
    for new in [old.to_string(), old.replace("x + x", "x * 2")] {
        let result = compare(old, &new);
        assert_eq!(result.functions[2].change, Change::Equivalent);
        assert_eq!(
            result.functions[0].changed_spec_callers,
            (old != new).then(|| vec!["ok".to_owned()])
        );
        assert_eq!(result.functions[1].changed_spec_callers, None);
        assert_eq!(result.verdict, Verdict::Kept);
    }
    let tighter = old.replace("x + x", "x + x + 1");
    assert!(matches!(
        compare(old, &tighter).functions[2].change,
        Change::Weaker(Loosening::Rejects(_))
    ));
    assert_eq!(compare(&tighter, old).functions[2].change, Change::Stronger);
}

#[test]
fn introducing_a_spec_on_only_one_side_preserves_the_contract() {
    let before = "fn ok(x: i64) -> Bool requires x > 0 ensures result { true }\n";
    let after = "spec fn positive(x: i64) -> Bool { x > 0 }
fn ok(x: i64) -> Bool requires positive(x: x) ensures result { true }
";
    assert_eq!(
        compare(before, after).functions[1].change,
        Change::Equivalent
    );
    assert_eq!(
        compare(after, before).functions[0].change,
        Change::Equivalent
    );
}

#[test]
fn recursive_equivalence_checks_the_whole_step_including_the_base_case() {
    let old = "spec fn total(n: i64) -> i64 decreases n {
    if n <= 0 { 0 } else { n + total(n: n - 1) }
}
fn sum(n: i64) -> i64 ensures result == total(n: n) { n }
";
    for body in [
        "{ total(n: n - 1) + n }",
        "{ total(n: n + -1) + (n * 2 - n) }",
        "if n == 1 { 1 } else { n + (n - 1) + total(n: n - 2) }",
    ] {
        let new = old.replace("{ n + total(n: n - 1) }", body);
        for result in [compare(old, &new), compare(&new, old)] {
            assert_eq!(result.functions[1].change, Change::Equivalent, "{body}");
            assert_eq!(result.verdict, Verdict::Kept);
        }
    }
}

#[test]
fn recursion_can_move_arithmetic_into_a_helper_without_hiding_a_caller_edit() {
    let old = "spec fn total(n: i64) -> i64 decreases n {
    if n <= 0 { 0 } else { n + total(n: n - 1) }
}
fn sum(n: i64) -> i64 ensures result == total(n: n) { n }
";
    let new = format!(
        "spec fn add(a: i64, b: i64) -> i64 {{ a + b }}\n{}",
        old.replace("n + total(n: n - 1)", "add(a: total(n: n - 1), b: n)")
    );
    assert_eq!(compare(old, &new).functions[2].change, Change::Equivalent);
    assert_eq!(compare(&new, old).functions[1].change, Change::Equivalent);
    let restricted = new.replace("ensures", "requires n >= 0 ensures");
    assert!(matches!(
        compare(old, &restricted).functions[2].change,
        Change::Weaker(Loosening::Rejects(_))
    ));
}

#[test]
fn paired_recursions_follow_their_definitions_when_call_order_changes() {
    let old = "spec fn total(n: i64) -> i64 decreases n {
    if n <= 0 { 0 } else { n + total(n: n - 1) }
}
spec fn ticks(n: i64) -> i64 decreases n {
    if n <= 0 { 0 } else { 1 + ticks(n: n - 1) }
}
fn combined(n: i64) -> i64 ensures result == total(n: n) + ticks(n: n) { n }
";
    let new = old.replace("total(n: n) + ticks(n: n)", "ticks(n: n) + total(n: n)");
    assert_eq!(compare(old, &new).functions[2].change, Change::Equivalent);
}

#[test]
fn a_closed_formula_can_replace_a_recursive_spec() {
    let recursive = "spec fn evens(n: i64) -> i64 decreases n {
    if n <= 0 { 0 } else { 2 * n + evens(n: n - 1) }
}
fn answer(n: i64) -> i64 ensures result == evens(n: n) { n }
";
    let formula = recursive
        .replace(" decreases n", "")
        .replace("2 * n + evens(n: n - 1)", "n * (n + 1)");
    for result in [compare(recursive, &formula), compare(&formula, recursive)] {
        assert_eq!(result.functions[1].change, Change::Equivalent, "{result:?}");
        assert_eq!(result.verdict, Verdict::Kept);
    }
    let with_helper = |source: &str| {
        format!(
            "spec fn zero(n: i64) -> i64 {{ 0 }}\n{}",
            source.replace("result == evens", "result == zero(n: n) + evens")
        )
    };
    let result = compare(&with_helper(recursive), &with_helper(&formula));
    assert_eq!(result.functions[2].change, Change::Equivalent, "{result:?}");
}

#[test]
fn recursive_sum_and_product_can_thread_an_accumulator() {
    for (op, identity) in [("+", 0), ("*", 1)] {
        let plain = format!(
            "spec fn reduce(n: i64) -> i64 decreases n {{
    if n <= 0 {{ {identity} }} else {{ n {op} reduce(n: n - 1) }}
}}
fn answer(n: i64) -> i64 ensures result == reduce(n: n) {{ n }}
"
        );
        let threaded = format!(
            "spec fn reduce(acc: i64, n: i64) -> i64 decreases n {{
    if n <= 0 {{ acc }} else {{ reduce(acc: acc {op} n, n: n - 1) }}
}}
fn answer(n: i64) -> i64 ensures result == reduce(acc: {identity}, n: n) {{ n }}
"
        );
        for comparison in [compare(&plain, &threaded), compare(&threaded, &plain)] {
            assert_eq!(
                comparison.functions[1].change,
                Change::Equivalent,
                "{comparison:?}"
            );
            assert_eq!(comparison.functions[0].change, Change::SignatureChanged);
        }
    }
}

#[test]
fn an_accumulator_behind_a_wrapper_preserves_the_public_contract() {
    let old = "spec fn total(n: i64) -> i64 decreases n {
    if n <= 0 { 0 } else { n + total(n: n - 1) }
}
fn answer(n: i64) -> i64 ensures result == 7 + total(n: n) { n }
";
    let new = "spec fn running(n: i64, acc: i64) -> i64 decreases n {
    if n <= 0 { acc } else { running(n: n - 1, acc: n + acc) }
}
spec fn total(n: i64) -> i64 { running(n: n, acc: 0) }
fn answer(n: i64) -> i64 ensures result == running(n: n, acc: 7) { n }
";
    let result = compare(old, new);
    assert_eq!(result.verdict, Verdict::Kept, "{result:?}");
    assert_eq!(result.functions[2].change, Change::Equivalent);
    let wrapper = new.replace(
        "result == running(n: n, acc: 7)",
        "result == 7 + total(n: n)",
    );
    assert_eq!(compare(old, &wrapper).verdict, Verdict::Kept);
    let restricted = |s: &str| s.replace("ensures", "requires n == 0 ensures");
    let bad = restricted(new).replace("acc: 7", "acc: 8");
    let result = compare(&restricted(old), &bad);
    assert!(
        matches!(&result.functions[2].change, Change::Incomparable(Loosening::Allows(_, value)) if value == "8"),
        "{result:?}"
    );
}

#[test]
fn recursive_changes_must_not_be_accepted_by_induction() {
    let old = "spec fn total(n: i64) -> i64 decreases n {
    if n <= 0 { 0 } else { n + total(n: n - 1) }
}
fn sum(n: i64) -> i64 requires n == 0 ensures result == total(n: n) { n }
";
    let new = old.replace("{ 0 }", "{ 1 }");
    let result = compare(old, &new);
    assert_eq!(result.verdict, Verdict::Weakened, "{result:?}");
}

#[test]
fn identical_recursive_specs_share_the_same_unfolding() {
    let source = "spec fn total(n: i64) -> i64 decreases n {
    if n <= 0 { 0 } else { n + total(n: n - 1) }
}
fn sum(n: i64) -> i64 ensures result == total(n: n) { n }
";
    let result = compare(source, source);
    assert_eq!(result.functions[1].change, Change::Equivalent);
    assert_eq!(result.functions[0].changed_spec_callers, None);
}

#[test]
fn an_undefined_spec_cannot_establish_contract_equivalence() {
    let bad = "spec fn bad(x: i64) -> i64 decreases x { bad(x: x) + 1 }
fn same(x: i64) -> i64 ensures result == bad(x: x) { x }
fn other(x: i64) -> i64 ensures result == x { x }
";
    let result = compare(bad, bad);
    assert!(
        matches!(&result.functions[1].change, Change::Undecided(reason) if reason.contains("bad"))
    );
    assert_eq!(result.functions[2].change, Change::Equivalent);
    assert_eq!(result.verdict, Verdict::Undecided);
}

#[test]
fn a_collection_comparison_in_only_one_contract_is_declared_in_both_directions() {
    for ty in ["Map<i64, Bool>", "Set<i64>"] {
        let equal = format!("fn ok(m: {ty}) -> Bool requires m == m ensures result {{ true }}\n");
        let plain = equal.replace("m == m", "true");
        assert_eq!(only(&compare(&equal, &plain)), &Change::Equivalent);
        assert_eq!(only(&compare(&plain, &equal)), &Change::Equivalent);
    }
}

#[test]
fn renaming_and_restating_the_same_contract_is_equivalent() {
    let restated = "fn add(x: i32, y: i32) -> i32
    requires x + y > 0
    requires x + y < 100
    ensures result == y + x
{
    x + y
}
";
    let comparison = compare(ADD, restated);
    assert_eq!(only(&comparison), &Change::Equivalent);
    assert_eq!(comparison.verdict, Verdict::Kept);
}

#[test]
fn a_looser_ensures_is_weaker_with_the_result_it_newly_allows() {
    let looser = ADD.replace("ensures result == a + b", "ensures result >= a + b");
    let comparison = compare(ADD, &looser);
    let Change::Weaker(Loosening::Allows(inputs, result)) = only(&comparison) else {
        panic!("{comparison:?}")
    };
    let value = |name: &str| -> i64 {
        inputs
            .iter()
            .find(|(n, _)| n == name)
            .and_then(|(_, v)| v.parse().ok())
            .expect("an integer input")
    };
    let result: i64 = result.parse().expect("an integer result");
    assert!(result > value("a") + value("b"), "{inputs:?} {result}");
    assert_eq!(comparison.verdict, Verdict::Weakened);
}

#[test]
fn a_deleted_ensures_is_weaker() {
    let deleted = ADD.replace("    ensures result == a + b\n", "");
    assert!(matches!(only(&compare(ADD, &deleted)), Change::Weaker(_)));
}

#[test]
fn a_narrower_requires_is_weaker_with_the_input_it_no_longer_accepts() {
    let narrower = ADD.replace("a + b > 0", "a + b > 10");
    let comparison = compare(ADD, &narrower);
    let Change::Weaker(Loosening::Rejects(inputs)) = only(&comparison) else {
        panic!("{comparison:?}")
    };
    assert_eq!(inputs.len(), 2, "{inputs:?}");
}

#[test]
fn strengthenings_are_not_flagged() {
    // A wider `requires` accepts more inputs and promises the same on them.
    let wider = ADD.replace("a + b > 0", "a + b > -10");
    // From a looser start, a precise `ensures` promises more.
    let looser = ADD.replace("ensures result == a + b", "ensures result >= a + b");
    for (old, new) in [(ADD.to_string(), wider), (looser, ADD.to_string())] {
        let comparison = compare(&old, &new);
        assert_eq!(only(&comparison), &Change::Stronger, "{new}");
        assert_eq!(comparison.verdict, Verdict::Kept);
    }
    // A promise the old contract already implied adds nothing.
    let implied = ADD.replace(
        "    ensures result == a + b\n",
        "    ensures result == a + b\n    ensures result > 0\n",
    );
    assert_eq!(only(&compare(ADD, &implied)), &Change::Equivalent);
}

#[test]
fn two_different_promises_are_incomparable() {
    let old =
        "fn pick(a: Bool, b: Bool) -> Bool\n    ensures result implies a\n{\n    a and b\n}\n";
    let new = old.replace("ensures result implies a", "ensures result implies b");
    let comparison = compare(old, &new);
    assert!(
        matches!(only(&comparison), Change::Incomparable(_)),
        "{comparison:?}"
    );
    assert_eq!(comparison.verdict, Verdict::Weakened);
}

#[test]
fn removed_added_and_renamed_functions() {
    let two = format!("{ADD}\nfn same(a: Bool) -> Bool\n    ensures result == a\n{{\n    a\n}}\n");
    let removed = compare(&two, ADD);
    assert_eq!(removed.functions[1].change, Change::Removed);
    assert_eq!(removed.verdict, Verdict::Weakened);

    let added = compare(ADD, &two);
    assert_eq!(added.functions[1].change, Change::Added);
    assert_eq!(added.verdict, Verdict::Kept);

    let renamed = compare(ADD, &ADD.replace("fn add(", "fn sum("));
    assert_eq!(only(&renamed), &Change::Renamed("add".to_string()));
    assert_eq!(renamed.verdict, Verdict::Kept);
}

#[test]
fn a_changed_signature_or_no_contract_is_reported_as_such() {
    let wider_type = ADD.replace("i32", "i64");
    let changed = compare(ADD, &wider_type);
    assert_eq!(only(&changed), &Change::SignatureChanged);
    assert_eq!(changed.verdict, Verdict::Undecided);

    let bare = "fn same(a: Bool) -> Bool\n{\n    a\n}\n";
    assert_eq!(
        only(&compare(bare, &bare.replace("{\n    a", "{\n    not a"))),
        &Change::NoContract
    );
}

#[test]
fn a_dropped_property_of_the_ported_rule_is_caught() {
    let rule = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../conformance/cases/proof-outcome.accord"
    ))
    .expect("the ported rule");
    let dropped = rule.replace(
        "    ensures not cancelled and timed_out implies result == TimedOut\n",
        "",
    );
    let comparison = compare(&rule, &dropped);
    let Change::Weaker(Loosening::Allows(inputs, result)) = only(&comparison) else {
        panic!("{comparison:?}")
    };
    // A timed-out run may now be reported as something else.
    assert!(
        inputs.iter().any(|(n, v)| n == "timed_out" && v == "true"),
        "{inputs:?}"
    );
    assert_ne!(result, "ProofOutcome.TimedOut");
}

#[test]
fn a_machine_on_either_side_is_refused() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let machine = "machine Switch {
    state { presses: i32 }
    init start() { next { presses: 0 } }
    invariant bounded: presses >= 0
}
";
    let Err((side, refusal)) = diff(ADD, machine, &solvers) else {
        panic!("a machine was compared");
    };
    assert_eq!(side, accord::diff::Side::New);
    assert!(refusal.message.contains("machines aren't compared yet"));
    let Err((side, _)) = diff(machine, ADD, &solvers) else {
        panic!("a machine was compared");
    };
    assert_eq!(side, accord::diff::Side::Old);
}

const GUARD: &str = "pub enum Verdict { Allow = \"allow\", Block = \"block\" }

pub fn judge(danger: Bool) -> Verdict
    ensures danger implies result == Block
    ensures not danger implies result == Allow
{
    if danger { Block } else { Allow }
}
";

/// `source` with `a` and `b` exchanged.
fn swapped(source: &str, a: &str, b: &str) -> String {
    source.replace(a, "\0").replace(b, a).replace('\0', b)
}

#[test]
fn swapped_written_values_are_not_the_same_contract() {
    let result = compare(GUARD, &swapped(GUARD, "\"allow\"", "\"block\""));
    assert_eq!(only(&result), &Change::SignatureChanged);
    assert_eq!(result.verdict, Verdict::Undecided);
}

#[test]
fn a_renamed_variant_changes_the_value_it_has_by_default() {
    let bare = GUARD
        .replace(" = \"allow\"", "")
        .replace(" = \"block\"", "");
    let result = compare(&bare, &swapped(&bare, "Allow", "Block"));
    assert_eq!(only(&result), &Change::SignatureChanged);
    // Writing out the default changes nothing outside.
    assert_eq!(only(&compare(&bare, GUARD)), &Change::Equivalent);
    let kept = GUARD.replace("Allow", "Permit");
    assert_eq!(only(&compare(GUARD, &kept)), &Change::Equivalent);
}

const RANGE: &str = "pub record Range { low: i64, high: i64 }
pub enum Bound<T> { Open, Between(least: T, most: T) }

pub fn range(a: i64) -> Range
    ensures result.low == 0 and result.high == a
{
    Range { low: 0, high: a }
}

pub fn bound(ranges: List<Range>, a: i64) -> Bound<i64>
    ensures result == Between(least: 0, most: a)
{
    Between(least: 0, most: a)
}
";

#[test]
fn swapped_field_names_are_not_the_same_contract() {
    let fields = compare(RANGE, &swapped(RANGE, "low", "high"));
    // `bound` takes a list of ranges, so its callers write those names too.
    assert_eq!(fields.functions[0].change, Change::SignatureChanged);
    assert_eq!(fields.functions[1].change, Change::SignatureChanged);
    let labels = compare(RANGE, &swapped(RANGE, "least", "most"));
    assert_eq!(labels.functions[0].change, Change::Equivalent);
    assert_eq!(labels.functions[1].change, Change::SignatureChanged);
}

#[test]
fn names_only_accord_reads_can_change() {
    let private = GUARD.replace("pub ", "");
    let renamed = private
        .replace("Allow = \"allow\"", "Permit")
        .replace("Allow", "Permit")
        .replace("danger", "risky");
    assert_eq!(only(&compare(&private, &renamed)), &Change::Equivalent);
    let retyped = GUARD
        .replace("Verdict", "Answer")
        .replace("danger", "risky");
    assert_eq!(only(&compare(GUARD, &retyped)), &Change::Equivalent);
}

#[test]
fn a_loosening_is_reported_even_when_written_values_change() {
    let looser = swapped(GUARD, "\"allow\"", "\"block\"")
        .replace("    ensures danger implies result == Block\n", "");
    assert!(matches!(only(&compare(GUARD, &looser)), Change::Weaker(_)));
}

#[test]
fn a_function_without_a_contract_still_reports_changed_written_values() {
    let bare = "pub enum Verdict { Allow, Block }

pub fn judge(danger: Bool) -> Verdict { if danger { Block } else { Allow } }
";
    let result = compare(bare, &swapped(bare, "Allow", "Block"));
    assert_eq!(only(&result), &Change::SignatureChanged);
}

#[test]
fn a_rename_does_not_hide_swapped_written_values() {
    let moved = swapped(GUARD, "\"allow\"", "\"block\"").replace("judge", "settle");
    let result = compare(GUARD, &moved);
    assert_eq!(result.functions[0].change, Change::Added);
    assert_eq!(result.functions[1].change, Change::Removed);
    assert_eq!(result.verdict, Verdict::Weakened);
}

#[test]
fn a_rename_cannot_hide_an_edit_to_an_evaluated_expression() {
    for source in [
        "fn f(a: u8, b: u8) -> Bool { let unused = a + 1\n true }",
        "enum Tag { A(value: u8) }\nfn f(a: u8, b: u8) -> Bool { match Tag.A(value: a + 1) { | A(_) => true } }",
    ] {
        let renamed = source.replace("fn f(", "fn g(");
        assert_eq!(
            only(&compare(source, &renamed)),
            &Change::Renamed("f".into())
        );
        let edited = compare(source, &renamed.replace("a + 1", "a + b"));
        assert_eq!(edited.functions[0].change, Change::Added);
        assert_eq!(edited.functions[1].change, Change::Removed);
        assert_eq!(edited.verdict, Verdict::Weakened);
    }
}
