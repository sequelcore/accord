//! What each obligation claims, and the claim an operation carries.

use super::builds::totals_fit;
use super::calls::{has_requires, requires_of, traversal_of};
use super::keyed::keyed_term;
use super::lengths::MAX_TEXT_LENGTH;
use super::lists::{MAX_LENGTH, in_bounds};
use super::operations::{Guard, Operation};
use super::smt::{in_range, term};
use crate::syntax::{ClauseKind, Expr, Form, Function, Keyed, Program, Site, Width};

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
    /// Where the guards hold, the text the join `expr` makes holds at most
    /// `at_most` code points, or the map or set `insert` makes that many
    /// keys.
    Fits {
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
    /// Where the guards hold, the index, divisor or formatting precision is valid. In an `ensures`,
    /// with `result` the body's value.
    InBounds {
        index: &'a Expr,
        guards: Vec<Guard<'a>>,
        ensures: bool,
    },
}

impl Claim<'_> {
    /// Whether it is about a limit only running code has: a width, a text's
    /// length, a map's or set's capacity or how deep calls nest, rather than
    /// whether a value is defined at all.
    pub(super) fn is_runtime_limit(&self) -> bool {
        match self {
            Claim::InRange { .. } | Claim::Fits { .. } | Claim::Depth { .. } => true,
            Claim::Ensures(_)
            | Claim::Invariants
            | Claim::Allowed
            | Claim::Covered
            | Claim::Reaches(_)
            | Claim::Requires { .. }
            | Claim::Decreases { .. }
            | Claim::InBounds { .. } => false,
        }
    }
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

/// That a slice of `text` is within it: `from <= to` both between 0 and its
/// length, or, for a code point, `from` before its end.
pub(crate) fn slice_in_bounds(text: &Expr, from: &Expr, to: Option<&Expr>) -> String {
    let (text, from) = (term(text), term(from));
    match to {
        None => format!("(and (<= 0 {from}) (< {from} (str.len {text})))"),
        Some(to) => format!(
            "(and (<= 0 {from}) (<= {from} {to}) (<= {to} (str.len {text})))",
            to = term(to)
        ),
    }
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
        Expr::Rational(name, args, site) if name == "format_rat" => {
            let p = term(&args[1]);
            (
                format!("{} uses 0 to 1000 places", site.text),
                site.line,
                Claim::InBounds {
                    index: expr,
                    guards,
                    ensures,
                },
                format!("(or (< {p} 0) (> {p} 1000))"),
            )
        }
        Expr::Rational(name, args, site) if name == "ratio" => (
            format!("{} has a nonzero denominator", site.text),
            site.line,
            Claim::InBounds {
                index: expr,
                guards,
                ensures,
            },
            format!("(= {} 0)", term(&args[1])),
        ),
        Expr::Arith(crate::syntax::Arith::Div, _, right, site) => (
            format!("{} has a nonzero divisor", site.text),
            site.line,
            Claim::InBounds {
                index: expr,
                guards,
                ensures,
            },
            format!("(= {} 0.0)", term(right)),
        ),
        Expr::Rational(..) => return None,
        Expr::Arith(.., site) | Expr::Neg(_, site) => {
            // Exact rational arithmetic has no overflow obligation.
            let width = site.width?;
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
        Expr::Build(build) if build.form == Form::Sum => {
            let Some(width) = build.site.width else {
                unreachable!("`check` sets the width of every `sum` in code")
            };
            (
                format!("`{}` stays within `{}`", build.site.text, width.name()),
                build.site.line,
                Claim::InRange {
                    expr,
                    width,
                    guards,
                },
                format!("(not {})", totals_fit(build, width)),
            )
        }
        Expr::Concat(.., site) => (
            format!("`{}` stays within `Text`'s length", site.text),
            site.line,
            Claim::Fits {
                expr,
                at_most: MAX_TEXT_LENGTH,
                guards,
            },
            format!("(not (<= (str.len {}) {MAX_TEXT_LENGTH}))", term(expr)),
        ),
        Expr::Call(name, _, site) if has_requires(program, expr) => {
            // The call as written starts with its callee's source name;
            // `name` may be normalized. A `fold` meets its init's, or its
            // step's.
            let init = traversal_of(program, expr).map(|t| match t {
                crate::syntax::Traversal::Machine(feed) => {
                    format!("{}.{}", feed.machine.name, feed.init)
                }
                crate::syntax::Traversal::State(stepped) => stepped.step.clone(),
            });
            let callee = init
                .as_deref()
                .unwrap_or_else(|| site.text.split('(').next().unwrap_or(name).trim());
            (
                format!("`{}` meets `{callee}`'s requires", site.text),
                site.line,
                Claim::Requires { call: expr, guards },
                format!("(not {})", requires_of(program, expr)),
            )
        }
        Expr::Keyed(Keyed::Insert, _, ordered, site) => (
            format!("`{}` holds at most {MAX_LENGTH} keys", site.text),
            site.line,
            Claim::Fits {
                expr,
                at_most: MAX_LENGTH,
                guards,
            },
            format!(
                "(not (<= {} {MAX_LENGTH}))",
                keyed_term(Keyed::Size, &ordered.ty, vec![term(expr)])
            ),
        ),
        Expr::Keyed(Keyed::Get, operands, ordered, site) => (
            format!("`{}` is a key of its map", site.text),
            site.line,
            Claim::InBounds {
                index: expr,
                guards,
                ensures,
            },
            format!(
                "(not {})",
                keyed_term(Keyed::Has, &ordered.ty, operands.iter().map(term).collect())
            ),
        ),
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
        Expr::Slice(text, from, to, site) => (
            format!("`{}` is within its text", site.text),
            site.line,
            Claim::InBounds {
                index: expr,
                guards,
                ensures,
            },
            format!("(not {})", slice_in_bounds(text, from, to.as_deref())),
        ),
        // Defined for every value of their operands. A call without a
        // `requires` claims nothing here; a call to itself claims its
        // measure decreases, in `termination_of`. A variant's field is read
        // only where the arm's variant is the value's.
        Expr::Bool(_)
        | Expr::Int(..)
        | Expr::Text(..)
        | Expr::List(..)
        | Expr::Name(..)
        | Expr::Variant(..)
        | Expr::Not(_)
        | Expr::Binary(..)
        | Expr::If(..)
        | Expr::Call(..)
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
        | Expr::Decimal(..)
        | Expr::StartsWith(..)
        | Expr::Keyed(Keyed::Empty | Keyed::Has | Keyed::Keys | Keyed::Size, ..)
        | Expr::Build(_) => return None,
        Expr::Fold(_) => unreachable!("`check` turns every `fold` into a call"),
    })
}
