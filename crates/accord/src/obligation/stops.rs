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
//! empty takes no step. An item that is a chunk holds from 1 to [`CHUNK`]
//! bytes, which its reader is trusted to keep to.

use super::calls::{CallFacts, apply, declarations, requires_of, traversal_of};
use super::claims::claim_of;
use super::lists::list_facts;
use super::operations::{
    Guard, Operation, assumption, decimal_assumption, for_some, guard_term, operations,
};
use super::smt::{all, ending, fits, sort, term};
use super::{Obligation, Polarity, builds};
use crate::syntax::{Body, Expr, Function, ITEM, Program, Traversal, Type, stop_name};
use accord_runtime::CHUNK;

/// What an obligation of an `until` needs to be replayed.
#[derive(Clone)]
pub(crate) struct Stop<'a> {
    /// `until` as a function: its parameters are the state a step takes, the
    /// item it takes and the state it gives, the one its body reads.
    pub until: &'a Function,
    /// The `fold`'s traversal.
    pub traversal: &'a Function,
    /// The call of the step, of [`ITEM`] and the traversal's parameters.
    pub call: &'a Expr,
    /// The step, and its name as written.
    pub step: &'a Function,
    pub step_name: &'a str,
    /// The `fold`'s first state, what it reads and the step's other
    /// arguments: the traversal's, in the order of its parameters.
    pub args: Vec<&'a Expr>,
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
        let Expr::Call(step, ..) = &stepped.call else {
            unreachable!("`check` makes the step's call")
        };
        Some(Self {
            until,
            traversal: named(name).expect("a unit holds each traversal it calls"),
            call: &stepped.call,
            step: named(step).expect("a unit holds the step of each `until`"),
            step_name: &stepped.step,
            args: args.iter().map(|(_, arg)| arg).collect(),
            fold: &site.text,
            guards: op.guards.clone(),
        })
    }

    /// The names the step's call reads, each with what it means there: the
    /// state `before` the step, `item`, and the step's other arguments, made
    /// of the `fold`'s by `other`.
    pub fn bound<T, E>(
        &self,
        before: T,
        item: T,
        other: impl Fn(&'a Expr) -> Result<T, E>,
    ) -> Result<Vec<(String, T)>, E> {
        let name = |index: usize| self.traversal.params[index].0.clone();
        let mut names = vec![(name(0), before), (ITEM.to_string(), item)];
        for (index, arg) in self.args.iter().enumerate().skip(2) {
            names.push((name(index), other(arg)?));
        }
        Ok(names)
    }

    /// `call` as a script reads it: of `until`'s first two parameters and
    /// the function's own terms.
    fn step_call(&self) -> Expr {
        let param = |index: usize| Expr::Name(self.until.params[index].0.clone(), 0);
        let Ok(names) = self.bound(param(0), param(1), |arg| {
            Ok::<_, std::convert::Infallible>(arg.clone())
        });
        let mut call = self.call.clone();
        if let Expr::Call(_, args, _) = &mut call {
            for (_, arg) in args {
                if let Expr::Name(name, _) = arg
                    && let Some((_, value)) = names.iter().find(|(n, _)| n == name)
                {
                    *arg = value.clone();
                }
            }
        }
        call
    }

    /// The canonical text of what a run of the `fold` reads beside the
    /// unit's callees: `until`, the `fold`'s arguments, the conditions it
    /// runs under, and which of `calls`, the script's constants, stands for
    /// which call.
    pub fn identity(&self, calls: &[(String, &Expr)]) -> String {
        let Body::Expr(until) = &self.until.body else {
            unreachable!("an `until` is an expression")
        };
        let mut out = format!(" (until {} {}", self.traversal.name, term(until));
        for arg in &self.args {
            out += &format!(" (arg {})", term(arg));
        }
        for guard in &self.guards {
            out += &format!(" (guard {})", guard_term(guard));
        }
        for (constant, call) in calls {
            out += &format!(" (call {constant} {})", term(call));
        }
        out + ")"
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
    if let [_, (chunk, Type::Bytes), _] = stop.until.params.as_slice() {
        assumed.push(format!(
            "(and (<= 1 (seq.len {chunk})) (<= (seq.len {chunk}) {CHUNK}))"
        ));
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
                site: 0,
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
