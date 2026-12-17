//! A function that calls itself in tail position, written as a loop: the
//! call gives the parameters their new values and the body runs again, in
//! the same frame, so such calls take no stack however many there are, as
//! in the interpreter.

use super::expr::{FILES, Scope, camel, reference, replace};
use crate::check::{holds_handle, owns_files};
use crate::syntax::{Body, Expr, Function, Type, Width};

/// Whether `function` makes a call to itself in tail position.
pub(super) fn loops(function: &Function) -> bool {
    function
        .tail_positions()
        .iter()
        .any(|expr| function.is_tail_call(expr))
}

/// The body of `function`'s core as a loop. `no_row` is the statement that
/// ends a decision table no row of which matched.
pub(super) fn looped(
    code: &Scope,
    function: &Function,
    want: Option<Width>,
    no_row: Option<String>,
) -> String {
    let indent = "    ";
    let mut out = "  for (;;) {\n".to_string();
    match &function.body {
        Body::Runtime | Body::Fold(_) => {
            unreachable!("`accord build` refuses a program with a runtime declaration")
        }
        Body::Expr(body) => out += &statement(code, function, body, want, indent),
        Body::Decide(rows, _) => {
            for row in rows {
                out += &match &row.condition {
                    Some(condition) => {
                        let condition = code.bare(condition, None);
                        guarded(code, function, &condition, &row.result, want, indent)
                    }
                    None => statement(code, function, &row.result, want, indent),
                };
            }
            if let Some(no_row) = no_row {
                out += &format!("{indent}{no_row}\n");
            }
        }
    }
    out + "  }\n"
}

/// What `expr`, in tail position, does: returns its value, or, for a call
/// the function makes to itself, gives the parameters the call's arguments
/// and runs the body again.
fn statement(
    code: &Scope,
    function: &Function,
    expr: &Expr,
    want: Option<Width>,
    indent: &str,
) -> String {
    match expr {
        Expr::If(condition, then, otherwise) => {
            let condition = code.bare(condition, None);
            guarded(code, function, &condition, then, want, indent)
                + &statement(code, function, otherwise, want, indent)
        }
        // A value that isn't a name or a field is bound once, as the
        // expression form binds it.
        Expr::Match(value, arms, line) if !reference(value) => {
            let name = format!("match{}$", code.params.len());
            let bound = Expr::Name(name.clone(), *line);
            let mut arms = arms.clone();
            for arm in &mut arms {
                arm.test.iter_mut().for_each(|t| replace(t, value, &bound));
                replace(&mut arm.result, value, &bound);
            }
            let mut params = code.params.to_vec();
            params.extend(code.ty(value).map(|ty| (name.clone(), ty)));
            let inner = Scope {
                params: &params,
                ..*code
            };
            let matched = Expr::Match(Box::new(bound), arms, *line);
            format!("{indent}const {name} = {};\n", code.bare(value, None))
                + &statement(&inner, function, &matched, want, indent)
        }
        // The arms' tests cover every variant, so the last arm needs none.
        Expr::Match(_, arms, _) => {
            let Some((last, earlier)) = arms.split_last() else {
                return String::new();
            };
            let mut out = String::new();
            for arm in earlier {
                let test = arm
                    .test
                    .as_ref()
                    .map_or("true".to_string(), |t| code.bare(t, None));
                out += &guarded(code, function, &test, &arm.result, want, indent);
            }
            out + &statement(code, function, &last.result, want, indent)
        }
        Expr::Call(name, args, _) if *name == function.name => again(code, function, args, indent),
        Expr::Let(name, ty, value, rest, _) => {
            let (inner, value_want) = code.binding(name, ty.as_ref());
            format!(
                "{indent}const {} = {};\n",
                camel(name),
                code.bare(value, value_want)
            ) + &inner.with(|scope| statement(scope, function, rest, want, indent))
        }
        _ => format!("{indent}return {};\n", code.bare(expr, want)),
    }
}

/// `if (condition)` and what `then`, in tail position, does.
fn guarded(
    code: &Scope,
    function: &Function,
    condition: &str,
    then: &Expr,
    want: Option<Width>,
    indent: &str,
) -> String {
    let returns = !matches!(then, Expr::If(..) | Expr::Match(..) | Expr::Let(..))
        && !matches!(then, Expr::Call(name, ..) if *name == function.name);
    if returns {
        return format!(
            "{indent}if ({condition}) return {};\n",
            code.bare(then, want)
        );
    }
    format!(
        "{indent}if ({condition}) {{\n{}{indent}}}\n",
        statement(code, function, then, want, &format!("{indent}  "))
    )
}

/// The parameters a call to the function itself changes, given their new
/// values all at once, then the body again.
fn again(
    code: &Scope,
    function: &Function,
    args: &[(Option<String>, Expr)],
    indent: &str,
) -> String {
    let changed: Vec<(String, String)> = function
        .params
        .iter()
        .zip(args)
        .filter(|((param, _), (_, arg))| !matches!(arg, Expr::Name(name, _) if name == param))
        .map(|((param, ty), (_, arg))| {
            let want = match ty {
                Type::Int(width) => Some(*width),
                _ => None,
            };
            (camel(param), code.bare(arg, want))
        })
        .collect();
    let assign = match changed.as_slice() {
        [] => String::new(),
        [(param, value)] => format!("{indent}{param} = {value};\n"),
        _ => {
            let (params, values): (Vec<String>, Vec<String>) = changed.into_iter().unzip();
            format!(
                "{indent}[{}] = [{}];\n",
                params.join(", "),
                values.join(", ")
            )
        }
    };
    // The call ends this run of the body, so the files it opened close,
    // unless a parameter can carry one on.
    let carries = function
        .params
        .iter()
        .any(|(_, ty)| holds_handle(ty, &code.program.enums, &code.program.records));
    let close = if owns_files(function) && !carries {
        format!("{indent}await {FILES}.close();\n")
    } else {
        String::new()
    };
    assign + &close + &format!("{indent}continue;\n")
}
