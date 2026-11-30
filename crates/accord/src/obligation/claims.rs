//! What each obligation claims, and the claim an operation carries.

use super::calls::{has_requires, requires_of};
use super::lengths::MAX_TEXT_LENGTH;
use super::lists::in_bounds;
use super::operations::{Guard, Operation};
use super::smt::{in_range, term};
use crate::syntax::{ClauseKind, Expr, Function, Program, Site, Width};

/// What an obligation states, for admitted inputs (every `requires` holds).
pub(crate) enum Claim<'a> {
    /// The `ensures` holds of the body's value.
    Ensures(&'a Expr),
    /// The state a machine's init or event ends in meets every invariant and
    /// helper invariant.
    Invariants,
    /// A machine's init has some input its `requires` admits, or its event
    /// is allowed in some state that meets the invariants.
    Allowed,
    /// Some row of the decision table matches.
    Covered,
    /// The row at this index is the first that matches.
    Reaches(usize),
    /// Where the guards hold, `expr` stays within `width`.
    InRange {
        expr: &'a Expr,
        width: Width,
        guards: Vec<Guard<'a>>,
    },
    /// Where the guards hold, the text `expr` makes, a join or a `decimal`,
    /// holds at most `at_most` code points.
    TextFits {
        expr: &'a Expr,
        at_most: u64,
        guards: Vec<Guard<'a>>,
    },
    /// Where the guards hold, the callee's `requires` holds of `call`'s
    /// arguments.
    Requires {
        call: &'a Expr,
        guards: Vec<Guard<'a>>,
    },
    /// Where the guards hold, the function's `measure` at `call`'s arguments
    /// is non-negative and smaller than at its own parameters.
    Decreases {
        call: &'a Expr,
        measure: &'a Expr,
        guards: Vec<Guard<'a>>,
    },
    /// The function's `decreases` measure is below `MAX_DEPTH`, so the
    /// calls it makes to itself, which nest, nest no deeper.
    Depth { measure: &'a Expr },
    /// Where the guards hold, `index`'s index is in range; in an `ensures`,
    /// with `result` the body's value.
    InBounds {
        index: &'a Expr,
        guards: Vec<Guard<'a>>,
        ensures: bool,
    },
}
/// What a call `function` makes to itself claims of its `decreases`
/// measure, with its clause and line, and the claim's negation; `None` for
/// any other operation.
pub(super) fn termination_of<'a>(
    function: &'a Function,
    op: &Operation<'a>,
) -> Option<(String, usize, Claim<'a>, String)> {
    let Expr::Call(name, args, site) = op.expr else {
        return None;
    };
    let measure = function
        .clauses
        .iter()
        .find(|c| c.kind == ClauseKind::Decreases)?;
    if *name != function.name {
        return None;
    }
    let old = term(&measure.expr);
    let bindings: Vec<String> = function
        .params
        .iter()
        .zip(args)
        .map(|((param, _), (_, arg))| format!("({param} {})", term(arg)))
        .collect();
    let new = if bindings.is_empty() {
        old.clone()
    } else {
        format!("(let ({}) {old})", bindings.join(" "))
    };
    Some((
        format!("`{}` meets `{}`", site.text, measure.text),
        site.line,
        Claim::Decreases {
            call: op.expr,
            measure: &measure.expr,
            guards: op.guards.clone(),
        },
        format!("(not (and (<= 0 {new}) (< {new} {old})))"),
    ))
}

/// The most characters `decimal(n)` gives for an `n` of its width: those
/// of the width's least or greatest value, whichever is longer.
pub(super) fn decimal_length(site: &Site) -> u64 {
    let Some(width) = site.width else {
        // `check` sets every width before obligations are generated.
        unreachable!("`decimal` without a width: `{}`", site.text)
    };
    let digits = |n: i128| n.to_string().len() as u64;
    digits(width.min()).max(digits(width.max()))
}

/// What an operation claims, with its clause and line, and the claim's
/// negation; `None` for one that claims nothing.
pub(super) fn claim_of<'a>(
    program: &Program,
    op: Operation<'a>,
    ensures: bool,
) -> Option<(String, usize, Claim<'a>, String)> {
    let Operation { expr, guards, .. } = op;
    Some(match expr {
        Expr::Arith(.., site) | Expr::Neg(_, site) => {
            let Some(width) = site.width else {
                // `check` sets every width before obligations are generated.
                unreachable!("arithmetic without a width: `{}`", site.text)
            };
            (
                format!("`{}` stays within `{}`", site.text, width.name()),
                site.line,
                Claim::InRange {
                    expr,
                    width,
                    guards,
                },
                format!("(not {})", in_range(&term(expr), width)),
            )
        }
        Expr::Concat(.., site) => (
            format!("`{}` stays within `Text`'s length", site.text),
            site.line,
            Claim::TextFits {
                expr,
                at_most: MAX_TEXT_LENGTH,
                guards,
            },
            format!("(not (<= (str.len {}) {MAX_TEXT_LENGTH}))", term(expr)),
        ),
        Expr::Decimal(_, site) => {
            let at_most = decimal_length(site);
            (
                format!("`{}` holds at most {at_most} characters", site.text),
                site.line,
                Claim::TextFits {
                    expr,
                    at_most,
                    guards,
                },
                format!("(not (<= (str.len {}) {at_most}))", term(expr)),
            )
        }
        Expr::Call(name, _, site) if has_requires(program, expr) => {
            // The call as written starts with its callee's source name;
            // `name` may be normalized.
            let callee = site.text.split('(').next().unwrap_or(name).trim();
            (
                format!("`{}` meets `{callee}`'s requires", site.text),
                site.line,
                Claim::Requires { call: expr, guards },
                format!("(not {})", requires_of(program, expr)),
            )
        }
        Expr::Index(list, index, site) => (
            format!("`{}` is within its list", site.text),
            site.line,
            Claim::InBounds {
                index: expr,
                guards,
                ensures,
            },
            format!("(not {})", in_bounds(&term(list), &term(index))),
        ),
        _ => return None,
    })
}
