//! The obligations of a `fold`'s `until`, which the function the `fold` is in
//! has: those its arithmetic, indexes and calls would have anywhere else.
//!
//! `until` is evaluated only after a step, so the state it reads is one the
//! step gave. Each script takes a state the step took, an item and the state
//! it gave, and assumes the step's `requires` and `ensures` of them and of the
//! step's other arguments, which are the function's own terms. Whatever holds
//! where the `fold` runs is assumed too: the function's `requires`, the
//! conditions around the `fold` and the `requires` of the calls before it.
//!
//! None of that is assumed by any other obligation: a `fold` whose input is
//! empty takes no step.

use super::calls::{CallFacts, apply, declarations, requires_of, traversal_of};
use super::claims::claim_of;
use super::lists::list_facts;
use super::operations::{
    Guard, Operation, assumption, decimal_assumption, for_some, guard_term, operations,
};
use super::smt::{all, ending, fits, sort, term};
use super::{Obligation, Polarity, builds};
use crate::syntax::{Body, Expr, Function, Program, Traversal, stop_name};

/// What an obligation of an `until` needs to be replayed.
#[derive(Clone)]
pub(crate) struct Stop<'a> {
    /// `until` as a function: its parameters are the state a step takes, the
    /// item it takes and the state it gives, the one its body reads.
    pub until: &'a Function,
    /// The call of the step, of the first two of those parameters and then of
    /// `others`.
    pub call: &'a Expr,
    /// The step, and its name as written.
    pub step: &'a Function,
    pub step_name: &'a str,
    /// The `fold`'s first state.
    pub first: &'a Expr,
    /// The step's other arguments, each with the name `call` gives it.
    pub others: Vec<(&'a str, &'a Expr)>,
    /// The `fold` as written.
    pub fold: &'a str,
    /// The conditions under which the `fold` runs.
    pub guards: Vec<Guard<'a>>,
}

impl<'a> Stop<'a> {
    /// The `until` of the `fold` that `op` runs, in a unit's `program`;
    /// `None` for any other operation and a `fold` without one.
    fn of(program: &'a Program, op: &Operation<'a>) -> Option<Self> {
        let (Expr::Call(name, args, site), Traversal::State(stepped)) =
            (op.expr, traversal_of(program, op.expr)?)
        else {
            return None;
        };
        stepped.until.as_ref()?;
        let named = |name: &str| program.functions.iter().find(|f| f.name == name);
        let until = named(&stop_name(name)).expect("a unit holds each `until` of its function");
        let Expr::Call(step, given, _) = &stepped.call else {
            unreachable!("`check` makes the step's call")
        };
        let [(_, first), _, others @ ..] = args.as_slice() else {
            unreachable!("`check` gives a traversal a state and items")
        };
        let others = given
            .iter()
            .filter_map(|(_, arg)| match arg {
                Expr::Name(name, _) => Some(name.as_str()),
                _ => None,
            })
            .filter(|name| !until.params.iter().any(|(param, _)| param == name))
            .zip(others.iter().map(|(_, arg)| arg))
            .collect();
        Some(Self {
            until,
            call: &stepped.call,
            step: named(step).expect("a unit holds the step of each `until`"),
            step_name: &stepped.step,
            first,
            others,
            fold: &site.text,
            guards: op.guards.clone(),
        })
    }

    /// `call` as a script reads it: each other argument as the function's
    /// own term.
    fn step_call(&self) -> Expr {
        let mut call = self.call.clone();
        if let Expr::Call(_, args, _) = &mut call {
            for (_, arg) in args {
                let other = self
                    .others
                    .iter()
                    .find(|(name, _)| matches!(arg, Expr::Name(n, _) if n == name));
                if let Some((_, other)) = other {
                    *arg = (*other).clone();
                }
            }
        }
        call
    }
}

/// The obligations of the `until` of the `fold` at `index` among `ops`, the
/// operations of `function`'s body; none for any other operation. `assumed`
/// is what the function's own obligations assume up to there, and `prefix`
/// what each of their scripts starts with. Their line is the `fold`'s.
pub(super) fn stop_obligations<'a>(
    function: &'a Function,
    program: &'a Program,
    prefix: &str,
    ops: &[Operation<'a>],
    index: usize,
    assumed: &[String],
) -> Vec<Obligation<'a>> {
    let op = &ops[index];
    let Some(stop) = Stop::of(program, op) else {
        return Vec::new();
    };
    let Body::Expr(condition) = &stop.until.body else {
        unreachable!("an `until` is an expression")
    };
    let mut inner = Vec::new();
    operations(condition, &[], &[], &mut inner);
    let calls = |ops: &[Operation<'a>]| -> Vec<Operation<'a>> {
        ops.iter()
            .filter(|op| matches!(op.expr, Expr::Call(..)))
            .cloned()
            .collect()
    };
    let mut facts = CallFacts::new(program, &calls(&ops[..index]));
    facts.extend(program, &calls(&inner));

    let step_call = stop.step_call();
    let mut callees = Vec::new();
    for op in ops.iter().chain(&inner) {
        crate::check::callees(op.expr, &mut callees);
    }
    crate::check::callees(&step_call, &mut callees);

    let mut given = String::new();
    let mut assumed = assumed.to_vec();
    assumed.extend(stop.guards.iter().map(guard_term));
    for (name, ty) in &stop.until.params {
        given += &format!("(declare-const {name} {})\n", sort(ty));
        assumed.extend(fits(name, ty, program));
    }
    let Expr::Call(_, args, _) = &step_call else {
        unreachable!("the step's call is a call")
    };
    let state = stop.until.params.last().map(|(name, _)| name.clone());
    let meets = args.iter().map(|(_, arg)| term(arg)).chain(state).collect();
    assumed.push(requires_of(program, &step_call));
    assumed.push(apply(&format!("{}.ensures", stop.step.name), meets));

    let prelude = format!(
        "{prefix}{given}{}{}{}",
        declarations(program, &callees),
        list_facts(&[function, stop.until]),
        facts.script
    );
    let mut params: Vec<String> = function
        .params
        .iter()
        .chain(&stop.until.params)
        .map(|(name, _)| name.clone())
        .collect();
    params.extend(facts.names.iter().map(|(constant, _)| constant.clone()));

    let mut out = Vec::new();
    for each in inner {
        let holds = assumption(program, &each).or_else(|| decimal_assumption(&each));
        let bound = each.bound.clone();
        let mut negated: Vec<String> = each.guards.iter().map(guard_term).collect();
        if let Some((clause, _, claim, negation)) = claim_of(program, each, false) {
            negated.push(negation);
            let (indices, assertion) = for_some(&bound, all("and", negated, "true"));
            let mut conjuncts = assumed.clone();
            conjuncts.push(assertion);
            let mut named = params.clone();
            named.extend(indices.iter().cloned());
            let declared: String = indices
                .iter()
                .map(|index| format!("(declare-const {index} Int)\n"))
                .collect();
            let script = format!(
                "{prelude}{declared}(assert {})\n{}",
                all("and", conjuncts, "true"),
                ending(&named)
            );
            out.push(Obligation {
                function,
                program,
                clause,
                line: op.expr.line(),
                params: named,
                calls: facts.names.clone(),
                bound: indices.into_iter().zip(bound).collect(),
                polarity: Polarity::Universal,
                claim,
                stop: Some(stop.clone()),
                script: builds::relevant(script, &[function, stop.until]),
            });
        }
        assumed.extend(holds);
    }
    out
}
