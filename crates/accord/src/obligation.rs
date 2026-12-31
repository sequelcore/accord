//! Turns a checked program into SMT-LIB scripts, one per obligation.
//!
//! A universal obligation must hold for every admitted input: its script
//! asserts that it fails, so `unsat` proves it. An existential obligation
//! needs some admitted input, such as one that reaches a decision table's
//! row: its script asserts that the input exists, so `sat` proves it.
//!
//! Integers are mathematical in every script. A parameter of a fixed width is
//! assumed to be in its range, and each arithmetic operation in code that
//! runs carries the obligation that its result stays in range, so the
//! mathematical value is the one the program computes.
//!
//! A call is known to a script only through the callee's contract: where its
//! `requires` holds of the arguments, the result meets its `ensures`. Each
//! call that runs carries the obligation that the callee's `requires` holds.
//! An obligation assumes the `requires` of every call that runs before the
//! operation it is about, and a claim about the body's value assumes them
//! all, since each is an obligation of its own.
//!
//! A text's length is unbounded in SMT-LIB, so every script assumes each
//! length it takes is at most the most code points a text holds; that limit
//! is trusted, as a list's greatest length is.
//!
//! Each index carries the obligation that it is in range, in code and in an
//! `ensures`. An operation inside a quantifier's condition is about every
//! index the quantifier ranges over: its script asks for one where it fails.
//!
//! What a `fold`'s `until` evaluates carries its obligations in the function
//! the `fold` is in (`stops`).

use std::borrow::Cow;

use crate::syntax::{Body, ClauseKind, Expr, Function, MAX_DEPTH, Op, Program, Role};

mod builds;
mod calls;
mod claims;
pub(crate) mod induction;
mod keyed;
mod lengths;
mod lists;
mod operations;
mod scripts;
mod smt;
mod specs;
mod stops;
#[cfg(test)]
pub(crate) mod unroll;

use calls::{CallFacts, declarations};
pub(crate) use claims::Claim;
use claims::{claim_of, termination_of};
pub(crate) use keyed::contributes_declarations;
pub(crate) use lengths::{MAX_TEXT_LENGTH, decimal_in_body, limit_lengths, measures};
pub(crate) use lists::MAX_LENGTH;
use lists::{list_facts, result_facts};
pub(crate) use operations::Guard;
use operations::{
    Operation, assumption, body_operations, decimal_assumption, for_some, guard_term,
    range_assumption, spec_indexes,
};
pub(crate) use scripts::{MutantContext, MutantScripts, open_script};
pub(crate) use smt::{ORDER_LAWS, Z3_ONLY_ORDER_LAWS, all, definitions, ending, fits, sort, term};
use smt::{meets_invariants, prelude, value};
pub(crate) use specs::{ground_specs, recursive, spec_definitions};
pub(crate) use stops::Stop;
use stops::stop_obligations;

/// Whether an obligation is about every input or about some input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Polarity {
    Universal,
    Existential,
}
/// One logical statement that must hold, written as an SMT-LIB script, with
/// what it claims in source terms so a solver's model can be replayed.
pub(crate) struct Obligation<'a> {
    /// Within a definition, structural claim order before sorting for display.
    /// Zero is reserved for the separate domain admission query.
    pub site: usize,
    pub function: &'a Function,
    /// The program: the functions a call runs and the types a value has.
    pub program: &'a Program,
    pub clause: String,
    pub line: usize,
    /// The names a solver's model gives values to: the parameters, a
    /// constant for each call's value, then each index the claim is about.
    pub params: Vec<String>,
    /// Each call's constant, with the call.
    pub calls: Vec<(String, &'a Expr)>,
    /// The index each quantifier the claim is inside ranges over, outermost
    /// first, with the quantifier.
    pub bound: Vec<(String, &'a Expr)>,
    pub polarity: Polarity,
    pub claim: Claim<'a>,
    /// The `fold` whose `until` the claim is about, when it is about one.
    pub stop: Option<Stop<'a>>,
    pub script: String,
}

impl Obligation<'_> {
    /// What replaying a model of it runs that its script may leave out, for
    /// the ledger to key the outcome by: `callee_bodies`, its unit's, and
    /// for one about a `fold`'s `until`, that `fold`.
    pub fn runs<'b>(&self, callee_bodies: &'b str) -> Cow<'b, str> {
        match &self.stop {
            None => Cow::Borrowed(callee_bodies),
            Some(stop) => Cow::Owned(format!("{callee_bodies}{}", stop.identity(&self.calls))),
        }
    }
}

fn obligations_of<'a>(
    function: &'a Function,
    program: &'a Program,
    datatypes: &str,
) -> Vec<Obligation<'a>> {
    let (body, covered) = value(function);
    collect_obligations(
        function,
        program,
        &prelude(function, program, datatypes),
        &body,
        covered.as_deref(),
        true,
    )
}

fn collect_obligations<'a>(
    function: &'a Function,
    program: &'a Program,
    prefix: &str,
    body: &str,
    covered: Option<&str>,
    include_ensures: bool,
) -> Vec<Obligation<'a>> {
    let ops = body_operations(function);
    let calls: Vec<Operation> = ops
        .iter()
        .filter(|op| matches!(op.expr, Expr::Call(..)))
        .cloned()
        .collect();
    let facts = CallFacts::new(program, &calls);
    let named_calls = facts.names;
    let mut callees = Vec::new();
    for call in &calls {
        crate::check::callees(call.expr, &mut callees);
    }
    // A build's facts may range over a call, so the callees come first.
    let prelude = format!(
        "{prefix}{}{}{}",
        declarations(program, &callees),
        list_facts(&[function]),
        facts.script
    );
    let mut params: Vec<String> = function
        .params
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    params.extend(named_calls.iter().map(|(constant, _)| constant.clone()));
    // A spec function's integers are mathematical, so no width bounds its
    // `decimal`s.
    let assumptions: Vec<Option<String>> = ops
        .iter()
        .map(|op| {
            assumption(program, op)
                .or_else(|| (!function.spec).then(|| decimal_assumption(op)).flatten())
        })
        .collect();
    let before =
        |index: usize| -> Vec<String> { assumptions[..index].iter().flatten().cloned().collect() };
    let every = before(assumptions.len());
    let obligation = |clause: &str,
                      line: usize,
                      polarity: Polarity,
                      claim: Claim<'a>,
                      declare: &str,
                      assumed: &[String],
                      bound: &[&'a Expr],
                      assertion: String| {
        let (indices, assertion) = for_some(bound, assertion);
        let mut conjuncts = assumed.to_vec();
        conjuncts.push(assertion);
        let mut named = params.clone();
        named.extend(indices.iter().cloned());
        let declared: String = indices
            .iter()
            .map(|index| format!("(declare-const {index} Int)\n"))
            .collect();
        Obligation {
            site: 0,
            function,
            program,
            clause: clause.to_string(),
            line,
            params: named.clone(),
            calls: named_calls.clone(),
            bound: indices.into_iter().zip(bound.iter().copied()).collect(),
            polarity,
            claim,
            stop: None,
            script: builds::relevant(
                format!(
                    "{prelude}{declare}{declared}(assert {})\n{}",
                    all("and", conjuncts, "true"),
                    ending(&named)
                ),
                &[function],
            ),
        }
    };
    let result = format!(
        "(declare-const result {})\n{}",
        sort(&function.ret),
        result_facts(&[function])
    );
    // A claim about `result`, where `result` is the body's value.
    let of_result = |claim: String| match &covered {
        Some(covered) => format!("(and {covered} (and (= result {body}) {claim}))"),
        None => format!("(and (= result {body}) {claim})"),
    };
    let mut out = Vec::new();
    if let Some(member) = function.machine.filter(|m| m.role != Role::Observer) {
        let name = &function.name;
        let allowed = |clause: String| {
            obligation(
                &clause,
                function.line,
                Polarity::Existential,
                Claim::Allowed,
                "",
                &[],
                &[],
                "true".to_string(),
            )
        };
        let init = member.role == Role::Init;
        if init
            && function
                .clauses
                .iter()
                .any(|c| c.kind == ClauseKind::Requires)
        {
            out.push(allowed(format!("`{name}` is allowed for some input")));
        }
        // The arithmetic that makes the next state stays within its type: an
        // obligation of its own, assumed here as a call's `requires` is.
        let mut fits = every.clone();
        fits.extend(ops.iter().filter_map(range_assumption));
        let fails = format!("(not {})", meets_invariants(function));
        out.push(obligation(
            &if init {
                format!(
                    "`{name}` starts in a state that meets every invariant and helper invariant"
                )
            } else {
                format!("`{name}` preserves every invariant and helper invariant")
            },
            function.line,
            Polarity::Universal,
            Claim::Invariants,
            "",
            &fits,
            &[],
            match &covered {
                Some(covered) => format!("(and {covered} {fails})"),
                None => fails,
            },
        ));
        if !init {
            out.push(allowed(format!(
                "`{name}` is allowed in some state an init reaches"
            )));
        }
    }
    let ensures = function
        .clauses
        .iter()
        .filter(|c| c.kind == ClauseKind::Ensures);
    if include_ensures {
        for clause in ensures.clone() {
            out.push(obligation(
                &clause.text,
                clause.line,
                Polarity::Universal,
                Claim::Ensures(&clause.expr),
                &result,
                &every,
                &[],
                of_result(format!("(not {})", term(&clause.expr))),
            ));
        }
    }
    if let (Body::Decide(rows, line), Some(covered)) = (&function.body, &covered) {
        out.push(obligation(
            "every input reaches a row",
            *line,
            Polarity::Universal,
            Claim::Covered,
            "",
            &every,
            &[],
            format!("(not {covered})"),
        ));
        for (index, row) in rows.iter().enumerate() {
            let mut reaches: Vec<Guard> = rows[..index]
                .iter()
                .map(|earlier| Guard {
                    condition: earlier.condition.as_ref(),
                    holds: false,
                })
                .collect();
            reaches.push(Guard {
                condition: row.condition.as_ref(),
                holds: true,
            });
            out.push(obligation(
                &row.text,
                row.line,
                Polarity::Existential,
                Claim::Reaches(index),
                "",
                &every,
                &[],
                all("and", reaches.iter().map(guard_term).collect(), "true"),
            ));
        }
    }
    for clause in ensures {
        let mut indexes = Vec::new();
        spec_indexes(&clause.expr, &[], &[], &mut indexes);
        for op in indexes {
            let bound = op.bound.clone();
            let mut negated: Vec<String> = op.guards.iter().map(guard_term).collect();
            let Some((text, line, claim, negation)) = claim_of(program, op, true) else {
                continue;
            };
            negated.push(negation);
            out.push(obligation(
                &text,
                line,
                Polarity::Universal,
                claim,
                &result,
                &every,
                &bound,
                of_result(all("and", negated, "true")),
            ));
        }
    }
    for (index, op) in ops.iter().cloned().enumerate() {
        let bound = op.bound.clone();
        let guards: Vec<String> = op.guards.iter().map(guard_term).collect();
        let termination = termination_of(function, &op);
        // A spec function's values are mathematical, since it never runs:
        // only a claim that its body is defined applies to it.
        let claim = claim_of(program, op, false)
            .filter(|(_, _, claim, _)| !(function.spec && claim.is_runtime_limit()));
        for (text, line, claim, negation) in claim.into_iter().chain(termination) {
            let mut negated = guards.clone();
            negated.push(negation);
            out.push(obligation(
                &text,
                line,
                Polarity::Universal,
                claim,
                "",
                &before(index),
                &bound,
                all("and", negated, "true"),
            ));
        }
        // Where a `fold` runs, its own `requires` was met too.
        let met = before(index + 1);
        out.extend(stop_obligations(
            function, program, prefix, &ops, index, &met,
        ));
    }
    // Calls to itself that nest are bounded by the measure: at most one more
    // than its value at the first call. A spec function never runs as code.
    let measure = function
        .clauses
        .iter()
        .find(|c| c.kind == ClauseKind::Decreases);
    if let Some(measure) =
        measure.filter(|_| !function.spec && !function.nested_self_calls().is_empty())
    {
        out.push(obligation(
            &format!("`{}` stays below {MAX_DEPTH}", measure.text),
            measure.line,
            Polarity::Universal,
            Claim::Depth {
                measure: &measure.expr,
            },
            "",
            &[],
            &[],
            format!("(not (< {} {MAX_DEPTH}))", term(&measure.expr)),
        ));
    }
    // Distinguish even identical claims. Reflow can change display order.
    for (site, claim) in out.iter_mut().enumerate() {
        claim.site = site + 1;
    }
    // Stable, so obligations on one line keep the order above.
    out.sort_by_key(|o| o.line);
    out
}
/// The obligations of every function, in source order: one per `ensures`;
/// for a decision table, that every input reaches a row and that each row
/// can be the first to hold; that each arithmetic operation in code stays
/// in its type's range; that each call meets its callee's `requires`; and
/// that each index is in range, in a `fold`'s `until` too.
#[cfg(test)]
pub(crate) fn obligations(program: &Program) -> Vec<Obligation<'_>> {
    let datatypes = definitions(program);
    program
        .functions
        .iter()
        .flat_map(|function| obligations_of(function, program, &datatypes))
        .collect()
}
/// The obligations of `mutant`, a mutant of the first function in
/// `program`, other than its `ensures`: what the compiler requires of any
/// body, whatever its contract. A call it makes, to itself too, runs the
/// program's functions.
pub(crate) fn mutant_obligations<'a>(scripts: &MutantScripts<'a>) -> Vec<Obligation<'a>> {
    // Indexes in postconditions still need their own bounds checks.
    collect_obligations(
        scripts.mutant,
        scripts.context.program,
        &scripts.context.prelude,
        &scripts.theirs,
        scripts.their_cover.as_deref(),
        false,
    )
}

/// The left side of each `implies` that `ensures`, a clause's condition,
/// states of its own: at its top, on either side of an `and`, or to the
/// right of another `implies`, whose left side it then takes with its own.
/// One that reads `result` is left out: whether it can hold is the body's
/// question, not the inputs'.
pub(crate) fn premises(ensures: &Expr) -> Vec<Expr> {
    fn reads_result(expr: &Expr) -> bool {
        matches!(expr, Expr::Name(name, _) if name == "result")
            || expr.children().into_iter().any(reads_result)
    }
    let mut found = Vec::new();
    let mut pending = vec![(ensures, None::<Expr>)];
    while let Some((expr, before)) = pending.pop() {
        match expr {
            Expr::Binary(Op::And, left, right) => {
                pending.push((right, before.clone()));
                pending.push((left, before));
            }
            Expr::Binary(Op::Implies, left, right) if !reads_result(left) => {
                let premise = match before {
                    Some(before) => Expr::Binary(Op::And, Box::new(before), left.clone()),
                    None => (**left).clone(),
                };
                found.push(premise.clone());
                pending.push((right, Some(premise)));
            }
            _ => {}
        }
    }
    found
}

/// Whether some input meets every `requires` of a unit's function, the first
/// in its program, as its parameters' types allow: an existential question
/// whose answer, when no input does, makes each universal obligation of the
/// function hold only because nothing is admitted. `None` for a function
/// without a `requires`, a runtime function, and a machine's member, whose
/// own obligations already ask whether it is allowed.
pub(crate) fn admission(program: &Program) -> Option<Obligation<'_>> {
    let function = program.functions.first()?;
    let requires = function
        .clauses
        .iter()
        .any(|c| c.kind == ClauseKind::Requires);
    if !requires || function.machine.is_some() || function.is_runtime() {
        return None;
    }
    let params: Vec<String> = function.params.iter().map(|(n, _)| n.clone()).collect();
    let script = format!(
        "{}{}(assert true)\n{}",
        prelude(function, program, &definitions(program)),
        list_facts(&[function]),
        ending(&params)
    );
    Some(Obligation {
        site: 0,
        function,
        program,
        clause: format!("`{}` is allowed for some input", function.name),
        line: function.line,
        params,
        calls: Vec::new(),
        bound: Vec::new(),
        polarity: Polarity::Existential,
        claim: Claim::Allowed,
        stop: None,
        script,
    })
}

/// The obligations of a unit's function, the first in its program; the
/// others are its callees, known only through their contracts.
pub(crate) fn unit_obligations(program: &Program) -> Vec<Obligation<'_>> {
    let datatypes = definitions(program);
    program
        .functions
        .first()
        .map(|function| obligations_of(function, program, &datatypes))
        .unwrap_or_default()
}
