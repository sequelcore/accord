//! Review metadata and limits shared by the text and JSON projections.
use crate::{Definition, DefinitionKind, Openness, Outcome, Report, Run};

/// Why a definition's blocked outcomes and open-case search are withheld:
/// its `unverified_spec` limit, and the text receipt's note on each.
pub(super) const WITHHELD: &str = "Withheld because this definition reaches a spec function whose definedness has not been established. Accord currently withholds solver conclusions for the whole definition.";

/// What a call to a runtime operation is trusted to do, as the receipt
/// names it: return, touch only its declared effects and give a valid value
/// of its declared result type.
pub(super) const RUNTIME_ASSUMPTIONS: [&str; 3] = ["returns", "respects_effects", "valid_values"];

/// An order law a definition's proofs assume of an `Ord` parameter that
/// only Z3 proves of a built-in type's order.
pub(super) struct TrustedAxiom<'a> {
    pub parameter: &'a str,
    pub law: &'static str,
    pub statement: &'static str,
    pub ty: &'static crate::Type,
}

/// The order laws `d`'s proofs trust, for each of its `Ord` parameters in
/// declaration order, each law in the order `ORDER_LAWS` gives.
pub(super) fn trusted_axioms(d: &Definition) -> Vec<TrustedAxiom<'_>> {
    let ordered = d
        .type_parameters
        .iter()
        .filter(|b| b.bound == Some(crate::Bound::Ord));
    let mut out = Vec::new();
    for binder in ordered {
        for (law, statement) in crate::obligation::ORDER_LAWS {
            for (ty, _) in crate::obligation::Z3_ONLY_ORDER_LAWS
                .iter()
                .filter(|(_, n)| *n == law)
            {
                out.push(TrustedAxiom {
                    parameter: &binder.name,
                    law,
                    statement,
                    ty,
                });
            }
        }
    }
    out
}

pub(super) fn signature(d: &Definition) -> String {
    let Some(result_type) = &d.result_type else {
        return format!("machine {}", d.name);
    };
    let spec = if d.kind == DefinitionKind::SpecFunction {
        "spec "
    } else {
        ""
    };
    let params = d
        .params
        .iter()
        .map(|(name, ty)| format!("{name}: {}", ty.name()))
        .collect::<Vec<_>>()
        .join(", ");
    let effects = if d.effects.is_empty() {
        String::new()
    } else {
        format!(" / {{ {} }}", d.effects.join(", "))
    };
    format!(
        "{spec}fn {}{}({params}) -> {}{effects}",
        d.name,
        crate::syntax::parameter_list(&d.type_parameters),
        result_type.name()
    )
}

/// Whether `d` has a clause of the kind `keyword` names. A clause's text
/// begins with its keyword, a reserved word, whatever follows it.
pub(super) fn has_clause(d: &Definition, keyword: &str) -> bool {
    d.specification.iter().any(|(_, text)| {
        text.strip_prefix(keyword)
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
    })
}

pub(super) fn limits(report: &Report, d: &Definition) -> Vec<(&'static str, &'static str)> {
    let mut out = vec![
        (
            "intent_alignment",
            "The compiler does not prove that the specification captures the intended requirement.",
        ),
        (
            "integration",
            "Callers, external interpretation of inputs, and surrounding system behavior were not checked.",
        ),
        (
            "trusted_components",
            "The parser, obligation generator, solvers, and interpreter are trusted, not proved correct here.",
        ),
    ];
    // A spec function's proofs assume nothing of its parameters.
    if d.kind != DefinitionKind::SpecFunction
        && d.params
            .iter()
            .any(|(_, ty)| matches!(ty, crate::Type::List(_) | crate::Type::Bytes))
    {
        out.push((
            "list_assumptions",
            "Every list is assumed to hold at most 4,294,967,295 elements, as a TypeScript array does, and `count` is known to the solvers only through trusted axioms: its bounds, when it is zero and when it is the length.",
        ));
    }
    if d.measures_text {
        out.push((
            "text_assumptions",
            "Every text is assumed to hold at most 9,007,199,254,740,991 code points. For |x| at most 10^1000 and 0 to 1000 places, `format_rat(x, places)` is assumed to use at most places + 1003 code points.",
        ));
    }
    let (folds, provided): (Vec<&String>, Vec<&String>) = d
        .runtime_callees
        .iter()
        .partition(|name| crate::syntax::is_traversal(name));
    macro_rules! operations {
        () => {
            "It calls operations of capabilities, and its proofs know only their contracts: they assume each `ensures`, and that each call returns a valid value of its own. A provider written in Accord proves the `ensures`, and this receipt doesn't say which provider a program binds."
        };
    }
    macro_rules! runtime {
        () => {
            "It calls functions the runtime provides, which are trusted, not proved: its proofs know only the type of each one's result, a value of its own for every call. Each is trusted to return, to touch only its declared effects and to give a valid value of its result type; `runtime_dependencies` lists them."
        };
    }
    macro_rules! process {
        () => {
            "Runtime calls are trusted to return valid values and respect their declared effects. A child launched with process runs outside Accord's effect restrictions. It can read or write files and launch other programs. See runtime_dependencies."
        };
    }
    let operations = d.runtime_dependencies.iter().filter(|r| r.is_operation());
    let operations = operations.count();
    let launches = d
        .runtime_dependencies
        .iter()
        .any(|r| r.effects.iter().any(|e| e == "process"));
    if !provided.is_empty() {
        out.push((
            "runtime_trusted",
            match (launches, operations) {
                (true, 0) => process!(),
                (true, _) => concat!(process!(), " ", operations!()),
                (false, 0) => runtime!(),
                (false, n) if n == provided.len() => operations!(),
                (false, _) => concat!(runtime!(), " ", operations!()),
            },
        ));
    }
    if !trusted_axioms(d).is_empty() {
        out.push((
            "order_axioms",
            "Its proofs assume that `<` is a strict total order on each `Ord` parameter. For `Text`, Z3 alone proves that the built-in order is transitive and total, and cvc5 settles neither within its limits, so both are trusted there; `trusted_axioms` lists them.",
        ));
    }
    // A machine's traversal is `fold(Chunks, Counter.start, take)`; one that
    // threads a state names it: `fold(Items, r = visited(r: r, name: item))`.
    let (stepped, fed): (Vec<&String>, Vec<&String>) =
        folds.iter().partition(|name| name.contains(" = "));
    macro_rules! fed {
        () => {
            "It feeds input to a machine with `fold`, which the runtime runs: its proofs assume that the state a `fold` gives meets the machine's invariants and helper invariants, a rule that is trusted, not proved. It rests on the machine's own obligations and on the runtime checking each chunk against the event's `requires`."
        };
    }
    macro_rules! stepped {
        () => {
            "It threads a state through a step with `fold`, which the runtime runs: its proofs assume that the state a `fold` gives meets the step's `requires` on the state, a rule that is trusted, not proved. It rests on the step's own obligation that its result meets them again, and on the runtime checking each item against the step's `requires`."
        };
    }
    match (fed.is_empty(), stepped.is_empty()) {
        (false, true) => out.push(("fold_trusted", fed!())),
        (true, false) => out.push(("fold_trusted", stepped!())),
        (false, false) => out.push(("fold_trusted", concat!(fed!(), " ", stepped!()))),
        (true, true) => {}
    }
    if d.assumes_decimal_length {
        out.push((
            "decimal_assumptions",
            "Each `decimal(n)` is assumed to hold at most as many characters as its width's longest value, 3 for `u8`, 11 for `i32` and 20 for `i64`: a fact of the solvers' `str.from_int` that is trusted, not proved.",
        ));
    }
    let verdicts: Vec<_> = report
        .verdicts
        .iter()
        .filter(|v| v.function == d.name)
        .collect();
    if verdicts
        .iter()
        .any(|v| matches!(v.outcome, Outcome::Refuted { .. }))
    {
        out.push(("refuted_obligation", "At least one obligation was refuted; inspect its counterexample or unreachable-row finding."));
    }
    if verdicts
        .iter()
        .any(|v| matches!(v.outcome, Outcome::Undecided { .. }))
    {
        out.push((
            "undecided_obligation",
            "At least one obligation did not settle; no proof is claimed for it.",
        ));
    }
    if verdicts
        .iter()
        .any(|v| matches!(v.outcome, Outcome::WeakCallee { .. }))
    {
        out.push((
            "weak_callee_contract",
            "At least one obligation was not proved because a callee's contract allows results its body never gives.",
        ));
    }
    if !d.unverified_callees.is_empty() {
        out.push((
            "unverified_callee",
            "It calls a function that isn't verified; its own proofs assume that function's contract.",
        ));
    }
    if !d.unverified_specs.is_empty() {
        out.push(("unverified_spec", WITHHELD));
    }
    let not_inductive = verdicts.iter().filter_map(|v| match &v.outcome {
        Outcome::NotInductive { unenumerated, .. } => Some(unenumerated.is_empty()),
        _ => None,
    });
    let (mut any, mut every_enumerated) = (false, true);
    for enumerated in not_inductive {
        any = true;
        every_enumerated &= enumerated;
    }
    if any {
        out.push((
            "not_inductive_obligation",
            if every_enumerated {
                "At least one obligation was not proved because a state that meets every invariant and helper invariant leaves them, though no run from an init was found to reach it; a helper invariant may settle it."
            } else {
                "At least one obligation was not proved because a state that meets every invariant and helper invariant leaves them, though no run from an init was found to reach it; where a step has a parameter the explorer couldn't enumerate, no run tried that step, and a `requires` that bounds the parameter lets it."
            },
        ));
    }
    if verdicts.iter().any(|v| v.exploration.is_some()) {
        out.push((
            "exploration",
            "Exploring a machine's reachable states runs the interpreter over finitely many states and arguments; what it covers is trusted, and it proves nothing.",
        ));
    }
    if verdicts
        .iter()
        .any(|v| matches!(v.outcome, Outcome::Unsupported { .. }))
    {
        out.push((
            "unsupported_obligation",
            "At least one obligation is outside the supported checks.",
        ));
    }
    // A spec function is a definition, not a contract: it has no examples,
    // `ensures` or mutants, and its callers' proofs read its body.
    if d.kind == DefinitionKind::SpecFunction {
        out.push((
            "spec_unfolding",
            "A caller's proof knows this function by one step of its definition at each call; a fact about it that needs induction over the definition isn't proved.",
        ));
        return out;
    }
    let examples: Vec<_> = report
        .examples
        .iter()
        .filter(|e| e.function == d.name)
        .collect();
    if examples.is_empty() {
        out.push((
            "no_examples",
            "No declared example was executed for this function.",
        ));
    } else if examples.iter().any(|e| matches!(e.run, Run::Failed { .. })) {
        out.push(("failed_example", "At least one declared example failed."));
    }
    if has_clause(d, "requires") {
        out.push(("admitted_domain", "Guarantees apply only to inputs meeting requires; no behavior is promised for excluded inputs."));
    }
    if d.result_type.is_none() {
        return out;
    }
    match report.openness.iter().find(|o| o.function == d.name) {
        // A provider's operation, whose open cases aren't searched.
        None if has_clause(d, "ensures") => out.push(("openness_not_searched", "The contract is its capability's, which may leave a choice to each provider, so open cases were not searched.")),
        None => out.push(("no_postcondition", "No ensures was declared; no postcondition or open-case search establishes the intended result.")),
        Some(o) => {
            match o.openness {
                Openness::Open { .. } => out.push(("open_case", "The contract permits two results for an input outside declared freedoms.")),
                Openness::Undecided { .. } => out.push(("openness_undecided", "The open-case search did not settle.")),
                // `unverified_spec` already says why it is withheld.
                Openness::Determined | Openness::Blocked => {}
            }
            if !o.free.is_empty() {
                out.push(("declared_freedoms", "Declared freedoms permit multiple contract-compliant results; their acceptability is not proved or approved here."));
            }
        }
    }
    match report.strength.iter().find(|s| s.function == d.name) {
        None => out.push((
            "mutation_not_run",
            "Mutation analysis was not run for this function.",
        )),
        Some(s) => {
            out.push(("mutation_sample", "Only the reported finite sample of mutants was checked; contract adequacy is not proved."));
            if !s.survivors.is_empty() {
                out.push(("surviving_mutants", "The contract allows behavior-changing mutants; inspect their distinguishing inputs."));
            }
            if s.undecided > 0 || s.not_tried > 0 {
                out.push((
                    "mutation_incomplete",
                    "Some mutants were undecided or not tried; they are not counted as caught.",
                ));
            }
        }
    }
    out
}
