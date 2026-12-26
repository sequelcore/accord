//! The operations that carry obligations, each with the conditions under
//! which it is evaluated and the quantifiers around it: arithmetic, calls
//! and indexing in code, and indexing in an `ensures`.

use super::builds::totals_fit;
use super::calls::{has_requires, requires_of};
use super::claims::decimal_length;
use super::lists::{at_index, in_bounds, index_name};
use super::smt::{all, in_range, term};
use crate::syntax::{Arm, Body, Expr, Form, Function, Keyed, Op, Owner, Program};

/// A condition that must have a given value for code to run; `None` is a
/// row's `otherwise`, which always holds.
#[derive(Clone, Copy)]
pub(crate) struct Guard<'a> {
    pub condition: Option<&'a Expr>,
    pub holds: bool,
}
pub(super) fn guard_term(guard: &Guard) -> String {
    let c = guard.condition.map_or("true".to_string(), term);
    if guard.holds { c } else { format!("(not {c})") }
}
/// One operation, with the conditions under which it is evaluated and the
/// quantifiers it is inside, outermost first.
#[derive(Clone)]
pub(super) struct Operation<'a> {
    pub(super) expr: &'a Expr,
    pub(super) guards: Vec<Guard<'a>>,
    pub(super) bound: Vec<&'a Expr>,
}
/// `guards` and the condition under which `arm` runs: its variant is the
/// value matched.
fn arm_guards<'a>(guards: &[Guard<'a>], arm: &'a Arm) -> Vec<Guard<'a>> {
    let mut out = guards.to_vec();
    out.push(Guard {
        condition: arm.test.as_ref(),
        holds: true,
    });
    out
}
/// Whether an operation is an arithmetic operation, a join of texts, a
/// `decimal`, a call, an index or a slice.
fn carries_obligation(expr: &Expr) -> bool {
    match expr {
        Expr::Rational(..)
        | Expr::Arith(..)
        | Expr::Concat(..)
        | Expr::Decimal(..)
        | Expr::Neg(..)
        | Expr::Call(..)
        | Expr::Index(..)
        | Expr::Slice(..)
        | Expr::Keyed(Keyed::Insert | Keyed::Get, ..) => true,
        // A `sum`'s running total must stay within its type in code.
        Expr::Build(build) => build.form == Form::Sum && build.site.width.is_some(),
        Expr::Bool(_)
        | Expr::Int(..)
        | Expr::Text(..)
        | Expr::List(..)
        | Expr::Name(..)
        | Expr::Variant(..)
        | Expr::Not(_)
        | Expr::Binary(..)
        | Expr::If(..)
        | Expr::Quantified(..)
        | Expr::Length(..)
        | Expr::Next(..)
        | Expr::Construct(..)
        | Expr::Record(..)
        | Expr::Field(..)
        | Expr::Match(..)
        | Expr::Let(..)
        | Expr::Is(..)
        | Expr::TextLength(..)
        | Expr::Order(..)
        | Expr::StartsWith(..)
        | Expr::Keyed(Keyed::Empty | Keyed::Has | Keyed::Keys | Keyed::Size, ..)
        | Expr::Fold(_) => false,
    }
}
/// `ops`, the operations of a `let`'s `rest`, but those in a copy of its
/// `value`. The value's operations run once, where it is written; the
/// normalizer copies the value, sites included, wherever the rest reads the
/// name. A copy's operations are the value's under more conditions, so the
/// value's obligations cover them. An operation the rest writes again is no
/// copy, whatever its term, and keeps its own.
fn outside_copies<'a>(
    value: &Expr,
    rest: &'a Expr,
    ops: Vec<Operation<'a>>,
) -> impl Iterator<Item = Operation<'a>> {
    fn copied<'a>(value: &Expr, expr: &'a Expr, in_copy: bool, out: &mut Vec<&'a Expr>) {
        let in_copy = in_copy || expr == value;
        if in_copy {
            out.push(expr);
        }
        for child in expr.children() {
            copied(value, child, in_copy, out);
        }
    }
    let mut copies = Vec::new();
    copied(value, rest, false, &mut copies);
    ops.into_iter()
        .filter(move |op| !copies.iter().any(|copy| std::ptr::eq(*copy, op.expr)))
}
/// Every arithmetic operation, call and index in `expr`, in the order they
/// run: operands and arguments first. Only the branch of an `if` that runs is
/// guarded by its condition; both operands of `and` and `or` run, whatever
/// the other's value, and a quantifier's condition runs for every element.
pub(super) fn operations<'a>(
    expr: &'a Expr,
    guards: &[Guard<'a>],
    bound: &[&'a Expr],
    out: &mut Vec<Operation<'a>>,
) {
    let each = |inner: &'a Expr, out: &mut Vec<Operation<'a>>| {
        operations(inner, guards, bound, out);
    };
    match expr {
        Expr::Fold(_) => unreachable!("`check` turns every `fold` into a call"),
        Expr::Let(_, _, value, rest, _) => {
            each(value, out);
            let mut inner = Vec::new();
            operations(rest, guards, bound, &mut inner);
            out.extend(outside_copies(value, rest, inner));
        }
        Expr::Arith(_, left, right, _)
        | Expr::Concat(left, right, _)
        | Expr::Binary(_, left, right)
        | Expr::Order(_, left, right, _)
        | Expr::Index(left, right, _) => {
            each(left, out);
            each(right, out);
        }
        Expr::Neg(inner, _)
        | Expr::Not(inner)
        | Expr::Length(inner, _)
        | Expr::TextLength(inner, _)
        | Expr::Decimal(inner, _) => each(inner, out),
        Expr::Call(_, args, _) => args.iter().for_each(|(_, arg)| each(arg, out)),
        Expr::Slice(..) | Expr::StartsWith(..) => {
            expr.children()
                .into_iter()
                .for_each(|child| each(child, out));
        }
        Expr::Rational(_, items, _) | Expr::List(items, ..) => {
            items.iter().for_each(|item| each(item, out))
        }
        Expr::Keyed(keyed, items, ..) => {
            for item in keyed.evaluated(items) {
                each(item, out);
            }
        }
        Expr::Next(fields, _) => fields.iter().for_each(|(_, value)| each(value, out)),
        Expr::If(condition, then, otherwise) => {
            each(condition, out);
            let guard = |holds| Guard {
                condition: Some(condition),
                holds,
            };
            operations(then, &[guards, &[guard(true)]].concat(), bound, out);
            operations(otherwise, &[guards, &[guard(false)]].concat(), bound, out);
        }
        Expr::Quantified(_, _, range, condition, _) => {
            each(range.list(), out);
            operations(condition, guards, &[bound, &[expr]].concat(), out);
        }
        // The filter runs for every element, the body for those it keeps.
        Expr::Build(build) => {
            each(build.range.list(), out);
            let inner = [bound, &[expr]].concat();
            let mut kept = guards.to_vec();
            if let Some(filter) = &build.filter {
                operations(filter, guards, &inner, out);
                kept.push(Guard {
                    condition: Some(filter),
                    holds: true,
                });
            }
            operations(&build.body, &kept, &inner, out);
        }
        Expr::Construct(_, _, args, _) => args.iter().for_each(|(_, arg)| each(arg, out)),
        Expr::Record(_, fields, _) => fields.iter().for_each(|(_, value)| each(value, out)),
        Expr::Field(value, Some(Owner::Record(_)), ..) => each(value, out),
        Expr::Match(value, arms, _) => {
            each(value, out);
            for arm in arms {
                operations(&arm.result, &arm_guards(guards, arm), bound, out);
            }
        }
        // The value an arm reads a field of, or tests, is the one its
        // `match` already evaluated.
        Expr::Field(..)
        | Expr::Is(..)
        | Expr::Bool(_)
        | Expr::Int(..)
        | Expr::Text(..)
        | Expr::Name(..)
        | Expr::Variant(..) => {}
    }
    if carries_obligation(expr) {
        out.push(Operation {
            expr,
            guards: guards.to_vec(),
            bound: bound.to_vec(),
        });
    }
}
/// Every partial operation in a specification, with the conditions under which it is
/// evaluated: the right of `implies` and `and` where the left holds, the
/// right of `or` where it doesn't, the branch of an `if` that runs, and a
/// quantifier's condition for each index in range.
pub(super) fn spec_indexes<'a>(
    expr: &'a Expr,
    guards: &[Guard<'a>],
    bound: &[&'a Expr],
    out: &mut Vec<Operation<'a>>,
) {
    let after = |left: &'a Expr, holds| {
        [
            guards,
            &[Guard {
                condition: Some(left),
                holds,
            }],
        ]
        .concat()
    };
    // Whether `expr` is itself an index, which must be in range.
    let index = match expr {
        Expr::Fold(_) => unreachable!("`check` turns every `fold` into a call"),
        Expr::Let(_, _, value, rest, _) => {
            spec_indexes(value, guards, bound, out);
            let mut inner = Vec::new();
            spec_indexes(rest, guards, bound, &mut inner);
            out.extend(outside_copies(value, rest, inner));
            false
        }
        Expr::Binary(op @ (Op::Implies | Op::And | Op::Or), left, right) => {
            spec_indexes(left, guards, bound, out);
            spec_indexes(right, &after(left, *op != Op::Or), bound, out);
            false
        }
        Expr::If(condition, then, otherwise) => {
            spec_indexes(condition, guards, bound, out);
            spec_indexes(then, &after(condition, true), bound, out);
            spec_indexes(otherwise, &after(condition, false), bound, out);
            false
        }
        Expr::Quantified(_, _, range, condition, _) => {
            spec_indexes(range.list(), guards, bound, out);
            spec_indexes(condition, guards, &[bound, &[expr]].concat(), out);
            false
        }
        Expr::Build(build) => {
            spec_indexes(build.range.list(), guards, bound, out);
            let inner = [bound, &[expr]].concat();
            let mut kept = guards.to_vec();
            if let Some(filter) = &build.filter {
                spec_indexes(filter, guards, &inner, out);
                kept.push(Guard {
                    condition: Some(filter),
                    holds: true,
                });
            }
            spec_indexes(&build.body, &kept, &inner, out);
            false
        }
        Expr::Index(list, at, _) => {
            spec_indexes(list, guards, bound, out);
            spec_indexes(at, guards, bound, out);
            true
        }
        Expr::Arith(_, left, right, _)
        | Expr::Concat(left, right, _)
        | Expr::Binary(_, left, right)
        | Expr::Order(_, left, right, _)
        | Expr::StartsWith(left, right, _) => {
            spec_indexes(left, guards, bound, out);
            spec_indexes(right, guards, bound, out);
            matches!(expr, Expr::Arith(crate::syntax::Arith::Div, ..))
        }
        Expr::Neg(inner, _)
        | Expr::Not(inner)
        | Expr::Length(inner, _)
        | Expr::TextLength(inner, _)
        | Expr::Decimal(inner, _) => {
            spec_indexes(inner, guards, bound, out);
            false
        }
        Expr::Rational(..) | Expr::Slice(..) => {
            for child in expr.children() {
                spec_indexes(child, guards, bound, out);
            }
            true
        }
        Expr::List(items, ..) => {
            for item in items {
                spec_indexes(item, guards, bound, out);
            }
            false
        }
        Expr::Keyed(keyed, items, ..) => {
            for item in keyed.evaluated(items) {
                spec_indexes(item, guards, bound, out);
            }
            match keyed {
                Keyed::Get => true,
                Keyed::Empty | Keyed::Insert | Keyed::Has | Keyed::Keys | Keyed::Size => false,
            }
        }
        Expr::Call(_, args, _) | Expr::Construct(_, _, args, _) => {
            for (_, arg) in args {
                spec_indexes(arg, guards, bound, out);
            }
            false
        }
        Expr::Record(_, fields, _) => {
            for (_, value) in fields {
                spec_indexes(value, guards, bound, out);
            }
            false
        }
        Expr::Field(value, Some(Owner::Record(_)), ..) => {
            spec_indexes(value, guards, bound, out);
            false
        }
        Expr::Match(value, arms, _) => {
            spec_indexes(value, guards, bound, out);
            for arm in arms {
                spec_indexes(&arm.result, &arm_guards(guards, arm), bound, out);
            }
            false
        }
        Expr::Field(..)
        | Expr::Is(..)
        | Expr::Bool(_)
        | Expr::Int(..)
        | Expr::Text(..)
        | Expr::Name(..)
        | Expr::Variant(..)
        | Expr::Next(..) => false,
    };
    if index {
        out.push(Operation {
            expr,
            guards: guards.to_vec(),
            bound: bound.to_vec(),
        });
    }
}
/// The names of the indices `bound`'s quantifiers range over, outermost
/// first, and `claim` for some value of each: every index in range, and an
/// element's name standing for the element at its index.
pub(super) fn for_some(bound: &[&Expr], claim: String) -> (Vec<String>, String) {
    let mut names = Vec::new();
    let mut out = claim;
    for quantified in bound.iter().rev() {
        let Some((name, range)) = quantified.binder() else {
            continue;
        };
        let index = index_name(name, range);
        out = format!(
            "(and {} {})",
            in_bounds(&term(range.list()), &index),
            at_index(name, range, &out)
        );
        names.insert(0, index);
    }
    (names, out)
}
/// `claim` for every index of `bound`'s quantifiers in range.
pub(super) fn for_every(bound: &[&Expr], claim: String) -> String {
    let mut out = claim;
    for quantified in bound.iter().rev() {
        let Some((name, range)) = quantified.binder() else {
            continue;
        };
        let index = index_name(name, range);
        out = format!(
            "(forall (({index} Int)) (=> {} {}))",
            in_bounds(&term(range.list()), &index),
            at_index(name, range, &out)
        );
    }
    out
}
/// That where `op` runs, an arithmetic operation stays within its type; `None`
/// for any other operation.
pub(super) fn range_assumption(op: &Operation) -> Option<String> {
    let (Expr::Arith(.., site) | Expr::Neg(_, site)) = op.expr else {
        let Expr::Build(build) = op.expr else {
            return None;
        };
        let width = build.site.width.filter(|_| build.form == Form::Sum)?;
        let guards = all("and", op.guards.iter().map(guard_term).collect(), "true");
        let holds = format!("(=> {guards} {})", totals_fit(build, width));
        return Some(for_every(&op.bound, holds));
    };
    let width = site.width?;
    let guards = all("and", op.guards.iter().map(guard_term).collect(), "true");
    let holds = format!("(=> {guards} {})", in_range(&term(op.expr), width));
    Some(for_every(&op.bound, holds))
}

/// That where `op` runs, a `decimal`'s text holds at most as many characters
/// as its width's longest value: a fact of `str.from_int` that is trusted,
/// not proved, and that the receipt lists. The solvers prove it of an `i32`
/// but not, on every build, of an `i64`, and a join over a `decimal` needs
/// it; `None` for any other operation.
pub(super) fn decimal_assumption(op: &Operation) -> Option<String> {
    let Expr::Decimal(_, site) = op.expr else {
        return None;
    };
    let guards = all("and", op.guards.iter().map(guard_term).collect(), "true");
    let holds = format!(
        "(=> {guards} (<= (str.len {}) {}))",
        term(op.expr),
        decimal_length(site)
    );
    Some(for_every(&op.bound, holds))
}

/// That where `op` runs, its callee's `requires` holds; `None` for an
/// operation that isn't a call to a function with a `requires`.
pub(super) fn assumption(program: &Program, op: &Operation) -> Option<String> {
    if !matches!(op.expr, Expr::Call(..)) || !has_requires(program, op.expr) {
        return None;
    }
    let guards = all("and", op.guards.iter().map(guard_term).collect(), "true");
    let holds = format!("(=> {guards} {})", requires_of(program, op.expr));
    Some(for_every(&op.bound, holds))
}
/// Every operation in `function`'s body, in the order they run; a decision
/// table's rows run in order, each only when no earlier row's condition holds.
pub(super) fn body_operations(function: &Function) -> Vec<Operation<'_>> {
    let mut ops = Vec::new();
    match &function.body {
        Body::Runtime | Body::Fold(_) => {}
        Body::Expr(body) => operations(body, &[], &[], &mut ops),
        Body::Decide(rows, _) => {
            for (index, row) in rows.iter().enumerate() {
                let mut reaches: Vec<Guard> = rows[..index]
                    .iter()
                    .map(|earlier| Guard {
                        condition: earlier.condition.as_ref(),
                        holds: false,
                    })
                    .collect();
                if let Some(c) = &row.condition {
                    operations(c, &reaches, &[], &mut ops);
                }
                reaches.push(Guard {
                    condition: row.condition.as_ref(),
                    holds: true,
                });
                operations(&row.result, &reaches, &[], &mut ops);
            }
        }
    }
    ops
}
/// Every call in `function`'s body, in the order they run.
pub(super) fn calls_in<'a>(function: &'a Function, out: &mut Vec<Operation<'a>>) {
    out.extend(
        body_operations(function)
            .into_iter()
            .filter(|op| matches!(op.expr, Expr::Call(..))),
    );
}
