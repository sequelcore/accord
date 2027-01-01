//! Calls between functions: their arguments, the functions a body calls,
//! and which of them may call themselves.

use super::expr::Scope;
use super::{Types, type_name};
use crate::Diagnostic;
use crate::syntax::{Body, ClauseKind, Expr, Function, Program, Start, Traversal, Type};

/// What a call needs to know about the function it calls.
#[derive(Clone)]
pub(super) struct Signature {
    pub name: String,
    /// The parameters a call gives.
    pub params: Vec<(String, Type)>,
    pub ret: Type,
    /// The machine fields an observer reads, which a call passes on as its
    /// first arguments; empty for a function.
    pub state: Vec<(String, Type)>,
    /// A spec function, which only specifications and other spec functions
    /// call.
    pub spec: bool,
    /// Whether a call may touch the world: the function has effects, or the
    /// runtime provides it.
    pub effectful: bool,
}

impl Scope<'_> {
    /// Checks a call's arguments against the function it names, puts them in
    /// the order of its parameters, each labelled, and gives its result type.
    pub(super) fn call(
        &self,
        name: &str,
        args: &mut Vec<(Option<String>, Expr)>,
        line: usize,
    ) -> Result<Type, Diagnostic> {
        let Some(functions) = self.functions else {
            return Err(Diagnostic::new(
                line,
                if self.spec {
                    "a specification can't call a function yet"
                } else {
                    "an example's arguments can't call a function"
                },
            ));
        };
        let Some(callee) = functions.iter().find(|f| f.name == name) else {
            return Err(Diagnostic::new(line, format!("unknown function `{name}`")));
        };
        // A specification, and a spec function's body, call spec functions;
        // code calls functions, which run.
        if callee.spec && !self.spec {
            return Err(Diagnostic::new(
                line,
                format!("`{name}` is a spec function: only a specification can call it"),
            ));
        }
        if !callee.spec && self.spec {
            return Err(Diagnostic::new(
                line,
                format!(
                    "`{name}` isn't a spec function: a specification can call only spec functions"
                ),
            ));
        }
        let ordered = ordered(name, &callee.params, std::mem::take(args), line)?;
        for (field, _) in &callee.state {
            args.push((Some(field.clone()), Expr::Name(field.clone(), line)));
        }
        for ((param, ty), mut expr) in callee.params.iter().zip(ordered) {
            self.value(
                &mut expr,
                ty,
                &format!("`{param}` needs a `{}`", type_name(ty)),
            )?;
            args.push((Some(param.clone()), expr));
        }
        Ok(callee.ret.clone())
    }
}

/// A call's arguments in the order of `params`, from arguments that are
/// labelled, or a single one that may not be.
pub(super) fn ordered(
    function: &str,
    params: &[(String, Type)],
    args: Vec<(Option<String>, Expr)>,
    line: usize,
) -> Result<Vec<Expr>, Diagnostic> {
    let count = params.len();
    if args.len() != count {
        return Err(Diagnostic::new(
            line,
            format!("`{function}` takes {count} arguments"),
        ));
    }
    if count > 1 && args.iter().any(|(label, _)| label.is_none()) {
        return Err(Diagnostic::new(
            line,
            format!("label every argument: `{function}` has more than one parameter"),
        ));
    }
    let mut ordered: Vec<Option<Expr>> = vec![None; count];
    for (label, expr) in args {
        let index = match &label {
            None => 0,
            Some(label) => params
                .iter()
                .position(|(name, _)| name == label)
                .ok_or_else(|| {
                    Diagnostic::new(line, format!("`{function}` has no parameter `{label}`"))
                })?,
        };
        if ordered[index].replace(expr).is_some() {
            return Err(Diagnostic::new(
                line,
                format!("`{}` is given twice", params[index].0),
            ));
        }
    }
    params
        .iter()
        .zip(ordered)
        .map(|((name, _), expr)| {
            expr.ok_or_else(|| Diagnostic::new(line, format!("`{name}` is missing")))
        })
        .collect()
}

/// The names of the functions `expr` calls, inner calls first, each once.
pub(crate) fn callees(expr: &Expr, out: &mut Vec<String>) {
    match expr {
        Expr::Fold(fold) => {
            for child in expr.children() {
                callees(child, out);
            }
            // The source, first state, arguments and `until` are children.
            // The step itself is stored by name until the fold is lowered.
            if let Start::State { step, .. } = &fold.start
                && !out.contains(step)
            {
                out.push(step.clone());
            }
        }
        Expr::Call(name, args, _) => {
            for (_, arg) in args {
                callees(arg, out);
            }
            if !out.contains(name) {
                out.push(name.clone());
            }
        }
        Expr::Not(inner) | Expr::Neg(inner, _) => callees(inner, out),
        Expr::Build(_)
        | Expr::Construct(..)
        | Expr::Record(..)
        | Expr::Field(..)
        | Expr::Match(..)
        | Expr::Slice(..)
        | Expr::StartsWith(..)
        | Expr::Is(..) => expr.children().into_iter().for_each(|c| callees(c, out)),
        Expr::Binary(_, left, right)
        | Expr::Order(_, left, right, _)
        | Expr::Arith(_, left, right, _)
        | Expr::Concat(left, right, _) => {
            callees(left, out);
            callees(right, out);
        }
        Expr::If(condition, then, otherwise) => {
            callees(condition, out);
            callees(then, out);
            callees(otherwise, out);
        }
        Expr::Let(_, _, value, rest, _) => {
            callees(value, out);
            callees(rest, out);
        }
        Expr::Rational(_, items, _) | Expr::List(items, ..) | Expr::Keyed(_, items, ..) => {
            items.iter().for_each(|item| callees(item, out))
        }
        Expr::Quantified(_, _, range, condition, _) => {
            callees(range.list(), out);
            callees(condition, out);
        }
        Expr::Length(list, _) | Expr::TextLength(list, _) | Expr::Decimal(list, _) => {
            callees(list, out)
        }
        Expr::Next(fields, _) => fields.iter().for_each(|(_, value)| callees(value, out)),
        Expr::Index(list, index, _) => {
            callees(list, out);
            callees(index, out);
        }
        Expr::Bool(_) | Expr::Int(..) | Expr::Text(..) | Expr::Name(..) | Expr::Variant(..) => {}
    }
}

/// The names of the functions `function`'s body calls, each once: for a
/// `fold`'s traversal that threads a state, its step and those `until` calls.
pub(crate) fn body_callees(function: &Function) -> Vec<String> {
    let mut out = Vec::new();
    match &function.body {
        Body::Fold(traversal) => {
            if let Traversal::State(stepped) = &**traversal {
                out.push(stepped.step.clone());
                if let Some(until) = &stepped.until {
                    callees(until, &mut out);
                }
            }
        }
        Body::Runtime => {}
        Body::Expr(body) => callees(body, &mut out),
        Body::Decide(rows, _) => {
            for row in rows {
                if let Some(condition) = &row.condition {
                    callees(condition, &mut out);
                }
                callees(&row.result, &mut out);
            }
        }
    }
    out
}

/// Each call `expr` makes to `name`.
fn calls_to<'a>(expr: &'a Expr, name: &str, out: &mut Vec<&'a Expr>) {
    if let Expr::Call(callee, ..) = expr
        && callee == name
    {
        out.push(expr);
    }
    for child in expr.children() {
        calls_to(child, name, out);
    }
}

/// Rejects a spec function whose call to itself changes a parameter that
/// holds a list: the solvers unfold it only at the lists an obligation
/// names, never at one its recursion makes.
fn check_spec_recursion(types: Types, function: &Function) -> Result<(), Diagnostic> {
    let Body::Expr(body) = &function.body else {
        return Ok(());
    };
    let mut calls = Vec::new();
    calls_to(body, &function.name, &mut calls);
    for call in calls {
        let Expr::Call(_, args, _) = call else {
            continue;
        };
        for ((param, ty), (_, arg)) in function.params.iter().zip(args) {
            let unchanged = matches!(arg, Expr::Name(name, _) if name == param);
            if !unchanged && types.holds(ty, &|t| matches!(t, Type::List(_) | Type::Bytes)) {
                return Err(Diagnostic::new(
                    function.line,
                    format!(
                        "`{}` calls itself with another `{param}`: a spec function's call to itself must pass each list unchanged",
                        function.name
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// Accepts a function that calls itself only with a `decreases` measure,
/// and a measure only on a function that calls itself. Rejects functions
/// that call each other, whose termination isn't proved.
pub(super) fn check_recursion(program: &Program) -> Result<(), Diagnostic> {
    let types = Types {
        instances: None,
        enums: &program.enums,
        records: &program.records,
        machines: &program.machines,
    };
    for function in &program.functions {
        if function.spec {
            check_spec_recursion(types, function)?;
        }
        let callees = body_callees(function);
        let direct = callees.contains(&function.name);
        // Only explicit self-calls have arguments at which we can prove a
        // decrease. The traversal supplies each step's state and item.
        if direct && super::fold::is_own_step(function) {
            return Err(Diagnostic::new(
                function.line,
                format!(
                    "`{}` calls itself as a `fold` step: recursion through a step isn't supported",
                    function.name
                ),
            ));
        }
        let mut pending: Vec<String> = callees
            .into_iter()
            .filter(|name| *name != function.name)
            .collect();
        let mut seen: Vec<String> = Vec::new();
        while let Some(name) = pending.pop() {
            if name == function.name {
                return Err(Diagnostic::new(
                    function.line,
                    format!(
                        "`{}` calls itself through another function: recursion through other functions isn't supported",
                        function.name
                    ),
                ));
            }
            if seen.contains(&name) {
                continue;
            }
            if let Some(callee) = program.functions.iter().find(|f| f.name == name) {
                pending.extend(body_callees(callee));
            }
            seen.push(name);
        }
        let measured = function
            .clauses
            .iter()
            .any(|c| c.kind == ClauseKind::Decreases);
        if direct && !measured {
            return Err(Diagnostic::new(
                function.line,
                format!(
                    "`{}` calls itself: give it a `decreases` measure",
                    function.name
                ),
            ));
        }
        if measured && !direct {
            return Err(Diagnostic::new(
                function.line,
                format!(
                    "`{}` has a `decreases` measure but doesn't call itself",
                    function.name
                ),
            ));
        }
    }
    Ok(())
}
