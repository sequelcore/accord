//! `accord diff`: planted weakenings are detected, each with what it newly
//! allows, and strengthenings aren't flagged.

use accord::Solvers;
use accord::diff::{Change, Comparison, Loosening, Verdict, diff};

fn compare(old: &str, new: &str) -> Comparison {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    diff(old, new, &solvers).expect("both revisions check")
}

fn json(comparison: &Comparison) -> serde_json::Value {
    serde_json::from_str(&accord::diff::json(comparison, "old", "new")).unwrap()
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

const MACHINE: &str = "machine Counter {
    intent \"Count presses.\"
    state { presses: i32 }
    init start() { next { presses: 0 } }
    event press() requires presses < 100 { next { presses: presses + 1 } }
    fn full() -> Bool { presses == 100 }
    invariant bounded: presses >= 0 and presses <= 100
}
";

#[test]
fn machines_report_the_member_or_claim_that_changed() {
    let unchanged = compare(MACHINE, &MACHINE.replace("next {", "\n    next  {"));
    assert_eq!(unchanged.verdict, Verdict::Kept);
    assert_eq!(unchanged.machines[0].change, Change::Equivalent);
    for (from, to, detail) in [
        ("presses <= 100", "presses <= 200", "invariant"),
        ("presses < 100", "presses < 50", "event press"),
        ("presses + 1", "presses + 2", "event press"),
        ("presses: 0", "presses: 1", "init start"),
        ("presses == 100", "presses == 99", "observer full"),
        ("presses: i32", "presses: i64", "state"),
    ] {
        let result = compare(MACHINE, &MACHINE.replace(from, to));
        assert_eq!(result.verdict, Verdict::Undecided, "{result:?}");
        assert!(accord::diff::text(&result).contains(detail), "{result:?}");
    }
    for removed in ["invariant bounded", "event press", "fn full"] {
        let fewer = MACHINE
            .lines()
            .filter(|line| !line.contains(removed))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(compare(MACHINE, &fewer).verdict, Verdict::Weakened);
        if removed == "invariant bounded" {
            assert_eq!(compare(&fewer, MACHINE).verdict, Verdict::Kept);
        }
    }
    let both = format!("{ADD}\n{MACHINE}");
    let added = compare(ADD, &both);
    assert_eq!(added.machines[0].change, Change::Added);
    assert_eq!(added.verdict, Verdict::Kept);
    let removed = compare(&both, ADD);
    assert_eq!(removed.machines[0].change, Change::Removed);
    assert_eq!(removed.verdict, Verdict::Weakened);
}

#[test]
fn a_machine_depends_on_the_body_its_event_calls() {
    let helper = "fn step(n: i32) -> i32 { n + 1 }";
    let source = format!(
        "{helper}\n{}",
        MACHINE.replace("presses + 1", "step(presses)")
    );
    let changed = compare(&source, &source.replace("n + 1", "n + 2"));
    assert_eq!(changed.functions[0].change, Change::NoContract);
    assert_eq!(changed.verdict, Verdict::Undecided);
    assert!(accord::diff::text(&changed).contains("event press"));
}

#[test]
fn a_decision_without_a_postcondition_cannot_flip_silently() {
    let rule = "fn allow(ok: Bool) -> Bool decide { | ok => true | otherwise => false }";
    for after in [
        rule.replace("=> true", "=> false"),
        rule.replace("| ok", "| not ok"),
        "fn allow(ok: Bool) -> Bool { not ok }".to_owned(),
    ] {
        let result = compare(rule, &after);
        assert_eq!(result.verdict, Verdict::Undecided);
        assert!(matches!(only(&result), Change::Undecided(s) if s.contains("decide")));
    }
    let guarded = rule.replace("decide", "requires ok decide");
    let changed = guarded.replace("=> true", "=> false");
    assert_eq!(compare(&guarded, &changed).verdict, Verdict::Undecided);
    assert_eq!(compare(&guarded, rule).verdict, Verdict::Kept);
    let renamed = rule.replace("ok", "valid").replace(" |", "\n    |");
    assert_eq!(compare(rule, &renamed).verdict, Verdict::Kept);
    let indirect = "fn answer() -> Bool { true }
fn allow() -> Bool decide { | otherwise => answer() }";
    let flipped = indirect.replace("{ true }", "{ false }");
    assert_eq!(compare(indirect, &flipped).verdict, Verdict::Undecided);
}

#[test]
fn newly_open_inputs_are_reported_and_replayed() {
    let bare = "fn allow(n: i32) -> Bool ensures result implies n >= 0 { n > 0 }";
    let open = bare.replace("{ n", "open when n > 0 { n");
    let wider = open.replace("when n > 0", "when n >= 0");
    for (old, new) in [(bare, open.as_str()), (open.as_str(), wider.as_str())] {
        let result = compare(old, new);
        assert_eq!(result.verdict, Verdict::Weakened);
        assert!(matches!(only(&result), Change::Weaker(Loosening::Opens(_))));
        assert_eq!(only(&compare(new, old)), &Change::Stronger);
    }
    let exposed = json(&compare(&open, &wider));
    assert_eq!(
        exposed["functions"][0]["loosening"]["opens"][0]["value"],
        "0"
    );
    let split = open.replace("{ n", "open when n == 0 { n");
    assert_eq!(only(&compare(&wider, &split)), &Change::Equivalent);
    let restricted = bare.replace("ensures", "requires n < 0 ensures");
    let unreachable = restricted.replace("{ n", "open when n >= 0 { n");
    assert_eq!(
        only(&compare(&restricted, &unreachable)),
        &Change::Equivalent
    );
    let spec = format!("spec fn free(n: i32) -> Bool {{ n > 0 }}\n{bare}")
        .replace("0 { n > 0 }", "0 open when free(n: n) { n > 0 }");
    let edited = spec.replacen("n > 0", "n >= 0", 1);
    assert_eq!(compare(&spec, &edited).verdict, Verdict::Weakened);
}

#[test]
fn effects_are_permissions_independent_of_the_postcondition() {
    let pure = "fn allow(n: Bool) -> Bool ensures result == n { n }";
    let writes = pure.replace(" ensures", " / { files_write, process } ensures");
    let result = compare(pure, &writes);
    assert_eq!(result.verdict, Verdict::Weakened);
    let text = accord::diff::text(&result);
    assert!(
        text.contains("files_write") && text.contains("process"),
        "{text}"
    );
    assert_eq!(only(&compare(&writes, pure)), &Change::Stronger);
    assert_eq!(
        json(&result)["functions"][0]["loosening"]["effects"],
        serde_json::json!(["files_write", "process"])
    );
    let reversed = writes.replace("files_write, process", "process, files_write");
    assert_eq!(only(&compare(&writes, &reversed)), &Change::Equivalent);
}

#[test]
fn added_effects_survive_undefined_specs_and_changed_signatures() {
    let before = "spec fn at(xs: List<Bool>, i: i64) -> Bool { xs[i] }
fn f(xs: List<Bool>) -> Bool requires at(xs: xs, i: 0) { true }";
    let after = before.replace(" requires", " / { process } requires");
    for (old, new) in [
        (before, after.as_str()),
        (
            "fn f() -> Bool { true }",
            "fn f(n: Bool) -> Bool / { process } { n }",
        ),
    ] {
        let result = compare(old, new);
        assert_eq!(result.verdict, Verdict::Weakened, "{result:?}");
        assert_eq!(
            result.functions.last().unwrap().change,
            Change::Weaker(Loosening::Effects(vec!["process".into()]))
        );
        assert_eq!(compare(new, old).verdict, Verdict::Undecided);
    }
}

#[test]
fn making_a_function_private_cannot_pass_as_a_rename() {
    let public = "pub fn allow() -> Bool ensures result { true }";
    let private = public.replace("pub ", "");
    assert_eq!(only(&compare(public, &private)), &Change::SignatureChanged);
    let moved = compare(public, &private.replace("allow", "permit"));
    assert_eq!(moved.verdict, Verdict::Weakened);
    assert_eq!(moved.functions[1].change, Change::Removed);
}

#[test]
fn runtime_signatures_also_declare_effects_and_intent() {
    let before = "runtime fn coin() -> Bool / { stdin }";
    let after = "runtime fn coin() -> Bool / { stdin, process } intent \"Flip a coin.\"";
    let result = compare(before, after);
    assert!(matches!(
        only(&result),
        Change::Weaker(Loosening::Effects(_))
    ));
    assert_eq!(result.intents[0].old, None);
    assert_eq!(result.intents[0].new.as_deref(), Some("Flip a coin."));
}

#[test]
fn examples_are_compared_as_declarations_including_machine_runs() {
    let function = "fn allow(n: Bool) -> Bool ensures result == n { n }\n";
    for (source, example, from, to) in [
        (
            function,
            "example allow(true) == true",
            "== true",
            "== false",
        ),
        (
            MACHINE,
            "example Counter\n    start()\n    press()\n    gives presses == 1",
            "== 1",
            "== 2",
        ),
    ] {
        let before = format!("{source}{example}\n");
        let edited = before.replace(from, to);
        for after in [source, &edited] {
            let result = compare(&before, after);
            assert_eq!(result.verdict, Verdict::Weakened);
            assert!(accord::diff::text(&result).contains("removed      example"));
        }
        assert_eq!(compare(source, &before).verdict, Verdict::Kept);
        let formatted = before.replace("==", "  ==  ");
        assert_eq!(compare(&before, &formatted).verdict, Verdict::Kept);
    }
    let once = format!("{function}example allow(true) == true\n");
    let edited = once.replace("allow(true)", "allow(false)");
    assert_eq!(compare(&once, &edited).verdict, Verdict::Weakened);
    let twice = format!("{once}example allow(true) == true\n");
    let removed = compare(&twice, &once);
    assert_eq!(removed.verdict, Verdict::Weakened);
    assert_eq!(json(&removed)["examples"][0]["change"], "removed");
}

#[test]
fn examples_follow_renames_and_ignore_unused_standard_imports() {
    let before = "fn allow(ok: Bool) -> Bool { ok }\nexample allow(true) == true";
    let after = before.replace("allow", "permit");
    let renamed = compare(before, &after);
    assert_eq!(only(&renamed), &Change::Renamed("allow".into()));
    assert!(renamed.examples.is_empty());
    assert_eq!(renamed.verdict, Verdict::Kept);
    let changed = compare(before, &after.replace("== true", "== false"));
    assert_eq!(changed.verdict, Verdict::Weakened);
    assert_eq!(changed.examples[1].name, "allow");
    let dropped = compare(&format!("import std\n{before}"), before);
    assert_eq!(only(&dropped), &Change::NoContract);
    assert_eq!(dropped.verdict, Verdict::Kept);

    // Both the name and the generated instance number change.
    let generic = "fn keep<T>(v: T) -> T { v }\nexample keep(true) == true";
    let moved = compare(
        &format!("import std\n{generic}"),
        &generic.replace("keep", "retain"),
    );
    assert_eq!(only(&moved), &Change::Renamed("keep".into()));
    assert!(moved.examples.is_empty());
}

#[test]
fn private_type_renames_preserve_generic_examples() {
    let source = "record Pair { first: Bool }
fn keep<T>(v: T) -> T { v }
example keep(Pair { first: true }) == Pair { first: true }";
    let result = compare(source, &source.replace("Pair", "Duo"));
    assert!(result.examples.is_empty(), "{result:?}");
    assert_eq!(result.verdict, Verdict::Kept);
}

#[test]
fn matching_renames_reserves_public_candidates_for_public_functions() {
    let result = compare(
        "fn a() -> Bool { true }\npub fn b() -> Bool { true }",
        "pub fn c() -> Bool { true }\nfn d() -> Bool { true }",
    );
    assert_eq!(result.verdict, Verdict::Kept);
    assert_eq!(result.functions.len(), 2);
    assert!(
        result
            .functions
            .iter()
            .all(|f| matches!(f.change, Change::Renamed(_)))
    );
}

#[test]
fn examples_bind_variants_and_record_fields_by_position() {
    let before = "enum Mode { A, B }
fn allow(m: Mode) -> Bool ensures m == A implies result open when m == B { true }
example allow(B) == true";
    let after = "enum Mode { B, A }
fn allow(m: Mode) -> Bool ensures m == B implies result open when m == A { m == B }
example allow(B) == true";
    let record = "record Pair { first: Bool, second: Bool }
fn read(p: Pair) -> Bool { p.first }
example read(Pair { first: true, second: false }) == true";
    let reordered = record.replace("first: Bool, second: Bool", "second: Bool, first: Bool");
    let expected = "enum Mode { A, B }\nfn pick() -> Mode { B }\nexample pick() == B";
    let swapped = expected.replace("A, B", "B, A");
    for (old, new) in [
        (before, after),
        (record, reordered.as_str()),
        (expected, swapped.as_str()),
    ] {
        let result = compare(old, new);
        assert_eq!(result.verdict, Verdict::Weakened, "{result:?}");
        assert_eq!(result.examples[1].change, Change::Removed);
    }
    let renamed = before
        .replace("Mode", "Choice")
        .replace(" B ", " Second ")
        .replace("(B)", "(Second)");
    assert_eq!(compare(before, &renamed).verdict, Verdict::Kept);
    let renamed = record.replace("first", "left");
    assert_eq!(compare(record, &renamed).verdict, Verdict::Kept);
}

#[test]
fn runs_bind_event_arguments_by_position_and_steps_by_name() {
    let before = "enum Mode { A, B }
machine Switch {
    state { on: Bool }
    init start() { next { on: false } }
    event set(m: Mode) { next { on: m == B } }
    event reset(m: Mode) { next { on: false } }
}
example Switch start() set(B) gives on";
    let reordered = before.replace("A, B", "B, A").replace("m == B", "m == A");
    for after in [reordered, before.replace("set(B)", "reset(B)")] {
        let result = compare(before, &after);
        assert_eq!(result.verdict, Verdict::Weakened, "{result:?}");
        assert_eq!(result.examples[1].change, Change::Removed);
    }
    let renamed = before.replace("m:", "mode:").replace("m ==", "mode ==");
    assert_eq!(compare(before, &renamed).verdict, Verdict::Kept);
}

#[test]
fn intent_edits_are_visible_without_a_proof_claim() {
    let old = format!("fn allow() -> Bool intent \"Allow.\" {{ true }}\n{MACHINE}");
    let new = old
        .replace("Allow.", "Deny.")
        .replace("Count presses.", "Count taps.")
        .replace("press() requires", "press() intent \"Count one.\" requires");
    let result = compare(&old, &new);
    assert_eq!(result.verdict, Verdict::Kept);
    let text = accord::diff::text(&result);
    let json = json(&result);
    assert!(
        text.contains("intent changed") && text.contains("Deny."),
        "{text}"
    );
    assert_eq!(json["intents"][0]["old"], "Allow.");
    assert_eq!(json["intents"][0]["new"], "Deny.");
    assert_eq!(json["intents"][1]["name"], "Counter");
    assert_eq!(json["intents"][2]["name"], "Counter.press");
}

#[test]
fn folder_diff_rejects_a_root_with_only_nested_sources() {
    use std::{fs, process::Command};
    let root = std::env::temp_dir().join(format!("accord-nested-diff-{}", std::process::id()));
    let src = root.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("rule.accord"), ADD).unwrap();
    for (old, new) in [(&root, &src), (&src, &root)] {
        let result = Command::new(env!("CARGO_BIN_EXE_accord"))
            .arg("diff")
            .arg(old)
            .arg(new)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(4), "{result:?}");
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(error.contains(&format!("{}:", root.display())), "{error}");
        assert!(error.contains(".accord"), "{error}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn folder_diff_checks_the_gate_rule_with_its_sibling_type() {
    use std::{fs, process::Command};
    let root = std::env::temp_dir().join(format!("accord-gate-diff-{}", std::process::id()));
    let original = root.join("original");
    let edited = root.join("edited");
    let gate = include_str!("../../../conformance/programs/tesota/gate-rule.accord");
    let outcomes = include_str!("../../../conformance/programs/tesota/proof-outcome-rule.accord");
    for dir in [&original, &edited] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("gate-rule.accord"), gate).unwrap();
        fs::write(dir.join("proof-outcome-rule.accord"), outcomes).unwrap();
    }
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_accord"))
            .arg("diff")
            .arg(&original)
            .arg(&edited)
            .arg("--json")
            .output()
            .unwrap()
    };
    let same = run();
    let path = edited.join("gate-rule.accord");
    fs::write(
        &path,
        gate.replace("ensures changed or selected implies result", ""),
    )
    .unwrap();
    let weaker = run();
    fs::write(&path, "fn broken() -> Bool { missing }").unwrap();
    let rejected = run();

    let table = "fn ok() -> Bool decide { | otherwise => true }";
    fs::write(&path, format!("{table}\n{MACHINE}")).unwrap();
    let changed = format!(
        "{}\n{}",
        table.replace("true", "false"),
        MACHINE.replace("presses + 1", "presses + 2")
    );
    fs::write(original.join("gate-rule.accord"), changed).unwrap();
    let undecided = run();
    fs::remove_dir_all(root).unwrap();
    assert_eq!(same.status.code(), Some(0), "{same:?}");
    assert_eq!(weaker.status.code(), Some(1), "{weaker:?}");
    let json: serde_json::Value = serde_json::from_slice(&weaker.stdout).unwrap();
    assert!(
        json["functions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| { f["name"] == "verification_required" && f["change"] == "weaker" })
    );
    assert_eq!(rejected.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("gate-rule.accord:1:"));
    assert_eq!(undecided.status.code(), Some(3), "{undecided:?}");
    let json: serde_json::Value = serde_json::from_slice(&undecided.stdout).unwrap();
    assert_eq!(json["functions"][0]["change"], "undecided");
    assert_eq!(json["machines"][0]["change"], "undecided");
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

#[test]
fn capabilities_and_provider_needs_are_permissions() {
    let pure = "capability Clock { fn now_ms() -> i64 }
capability Seed { fn seed() -> i64 }
provider Fixed for Clock { fn now_ms() -> i64 { 0 } }
fn f() -> i64 { 0 }";
    let clock = pure.replace("f() -> i64 { 0 }", "f() -> i64 / { Clock } { now_ms() }");
    let change = |old, new, name: &str| {
        compare(old, new)
            .functions
            .into_iter()
            .find(|f| f.name == name)
            .unwrap()
            .change
    };
    assert_eq!(
        change(pure, &clock, "f"),
        Change::Weaker(Loosening::Effects(vec!["Clock".into()]))
    );
    assert_eq!(change(&clock, pure, "f"), Change::Stronger);
    let seed = clock.replace("/ { Clock } { now_ms()", "/ { Seed } { seed()");
    assert_eq!(
        change(&clock, &seed, "f"),
        Change::Incomparable(Loosening::Effects(vec!["Seed".into()]))
    );
    let needs = pure.replace("for Clock {", "for Clock needs { Seed } {");
    assert_eq!(
        change(pure, &needs, "Fixed.now_ms"),
        Change::Weaker(Loosening::Effects(vec!["Seed".into()]))
    );
}

#[test]
fn examples_compare_resolved_providers_and_initial_state() {
    let base = include_str!("../../../conformance/cases/capability-state.accord");
    for new in [
        base.replace("Ticks", "Moments"),
        base.replace("Ticking", "Counting"),
    ] {
        assert_eq!(compare(base, &new).verdict, Verdict::Kept);
    }
    let before = base.replace(
        "elapsed() with Fixed",
        "elapsed() with { Clock = Ticking(Ticks { now: 0 }) }",
    );
    assert_eq!(compare(base, &before).verdict, Verdict::Kept);
    let after = before.replace("now: 0 }) } == 1000", "now: 5 }) } == 1000");
    let edits = compare(&before, &after);
    assert_eq!(edits.examples.len(), 2, "{edits:?}");
    assert_eq!(edits.verdict, Verdict::Weakened);
    let fixed = "capability Clock { fn now_ms() -> i64 }
provider A for Clock { fn now_ms() -> i64 { 1 } }
provider B for Clock { fn now_ms() -> i64 { 1 } }
fn f() -> i64 / { Clock } { now_ms() }
example f() with { Clock = A } == 1";
    let switched = fixed.replace("Clock = A", "Clock = B");
    assert_eq!(compare(fixed, &switched).verdict, Verdict::Weakened);
}

#[test]
fn changing_a_helper_is_not_a_provider_rename() {
    let old = "capability Clock { fn now_ms() -> i64 }
fn one() -> i64 { 1 }
fn two() -> i64 { 2 }
provider A for Clock { fn now_ms() -> i64 { one() } }
bundle Live { Clock = A }
fn main(args: List<Text>) -> i32 / { Clock } { if now_ms() > 1 { 0 } else { 1 } }
bind main with Live";
    let new = old
        .replace("A for Clock", "B for Clock")
        .replace("= A", "= B")
        .replace("{ one() }", "{ two() }");
    assert_ne!(compare(old, &new).verdict, Verdict::Kept);
}

#[test]
fn public_capabilities_also_have_external_implementers() {
    let old = "pub capability Clock { fn now_ms() -> i64 ensures result >= 0 }
provider A for Clock { fn now_ms() -> i64 { 10 } }";
    let added = old
        .replace(">= 0 }", ">= 0\nfn reset() -> i64 }")
        .replace("{ 10 } }", "{ 10 }\nfn reset() -> i64 { 0 } }");
    for new in [added, old.replace(">= 0", ">= 10")] {
        let result = compare(old, &new);
        assert_eq!(result.verdict, Verdict::Undecided, "{result:?}");
    }
}

#[test]
fn binding_changes_and_lost_visibility_cannot_claim_preservation() {
    let before = "pub capability Clock { fn now_ms() -> i64 }
pub provider A for Clock { fn now_ms() -> i64 { 1 } }
pub provider B for Clock { fn now_ms() -> i64 { 2 } }
pub bundle Live { Clock = A }
fn main(args: List<Text>) -> i32 / { Clock } { if now_ms() > 0 { 0 } else { 1 } }
bind main with Live";
    assert_eq!(compare(before, before).verdict, Verdict::Kept);
    let after = before.replace("Clock = A", "Clock = B");
    let changed = compare(before, &after);
    assert_eq!(changed.verdict, Verdict::Undecided);
    let doc = json(&changed);
    for (kind, name) in [("bundle", "Live"), ("bind", "main")] {
        assert!(
            doc["bindings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|b| b["kind"] == kind && b["name"] == name && b["change"] == "undecided"),
            "{doc}"
        );
    }
    for (lines, kind) in [(1, "capability"), (2, "provider"), (4, "bundle")] {
        let old = before.lines().take(lines).collect::<Vec<_>>().join("\n");
        let new = old.replace(&format!("pub {kind}"), kind);
        assert_eq!(compare(&old, &new).verdict, Verdict::Undecided, "{kind}");
    }
}
