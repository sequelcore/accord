// Scratch bridge for Accord #175: exposes a native program's function text,
// the typed expressions of its scalar functions, and the interpreter's
// verdict on concrete arguments. Appended to `native.rs` with `include!`.
//
//   probe STEM            the native IR of every function `main` reaches
//   probe STEM NAME       NAME's typed form as JSON, or `unsupported`
//   probe STEM NAME ARG.. the interpreter's value, `stop` on overflow,
//                         `excluded` when a `requires` is broken, else `fail`
//
// Exit codes: 0 for an answer, 1 for `fail`, 2 for `unsupported`.

/// The outcome the probe prints, and how it exits.
pub enum ProbeOutcome {
    /// Text for standard output; exit 0.
    Answer(String),
    /// A form the restricted reader doesn't take, and why; exit 2.
    Unsupported(String),
    /// Anything else that went wrong, and why; exit 1.
    Fail(String),
}

/// Runs the probe on the command line's arguments.
pub fn probe(args: &[String]) -> ProbeOutcome {
    match probe_result(args) {
        Ok(outcome) => outcome,
        Err(reason) => ProbeOutcome::Fail(reason),
    }
}

fn probe_result(args: &[String]) -> Result<ProbeOutcome, String> {
    let Some(stem) = args.first() else {
        return Err("usage: probe STEM [NAME [ARG...]]".to_string());
    };
    let path = format!("{stem}.accord");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
    let native = program(&Sources::files(vec![("main.accord".into(), text)]))
        .map_err(|d| format!("{d:?}"))?;
    let Some(name) = args.get(1) else {
        return Ok(ProbeOutcome::Answer(native.functions.clone()));
    };
    let functions = &native.program.functions;
    let mut found = functions
        .iter()
        .enumerate()
        .filter(|(_, f)| &f.name == name);
    let Some((index, function)) = found.next() else {
        return Err(format!("no function `{name}`"));
    };
    if found.next().is_some() {
        return Err(format!("more than one function `{name}`"));
    }
    let given = &args[2..];
    if given.is_empty() {
        return Ok(match typed_json(function, index) {
            Ok(json) => ProbeOutcome::Answer(json.to_string()),
            Err(reason) => ProbeOutcome::Unsupported(reason),
        });
    }
    if given.len() != function.params.len() {
        return Err(format!(
            "`{name}` takes {} arguments, given {}",
            function.params.len(),
            given.len()
        ));
    }
    let mut names = Vec::with_capacity(given.len());
    for ((param, ty), raw) in function.params.iter().zip(given) {
        let crate::syntax::Type::Int(width) = ty else {
            return Err(format!("parameter `{param}` is a `{}`", ty.name()));
        };
        let value: i128 = raw
            .parse()
            .map_err(|_| format!("`{raw}` is not a decimal integer"))?;
        if !(width.min()..=width.max()).contains(&value) {
            return Err(format!("`{raw}` is outside `{}`", width.name()));
        }
        names.push((param.clone(), crate::interpret::Value::Int(value)));
    }
    if crate::interpret::broken_requires(function, &names, functions)?.is_some() {
        return Ok(ProbeOutcome::Answer("excluded".to_string()));
    }
    match crate::interpret::execute(function, &names, functions, None) {
        Ok(crate::interpret::Value::Int(n)) => Ok(ProbeOutcome::Answer(n.to_string())),
        Ok(other) => Err(format!("non-integer result {}", other.source())),
        Err(reason) if reason.starts_with('`') && reason.contains("` overflows `") => {
            Ok(ProbeOutcome::Answer("stop".to_string()))
        }
        Err(reason) => Err(reason),
    }
}

/// What a probe expression gives.
#[derive(Clone, Copy, PartialEq)]
enum ProbeKind {
    Int,
    Bool,
}

/// `function` as `{args, type, requires, body, index}`, or why the restricted
/// reader can't take it.
fn typed_json(
    function: &crate::syntax::Function,
    index: usize,
) -> Result<serde_json::Value, String> {
    use crate::syntax::{Body, ClauseKind, Expr, Op, Type};
    let width_name = |ty: &Type, what: &str| match ty {
        Type::Int(width) => Ok(width.name()),
        other => Err(format!("{what} is a `{}`", other.name())),
    };
    if !function.effects.is_empty() || function.machine.is_some() {
        return Err("effects or a machine role".to_string());
    }
    let mut params = Vec::new();
    let mut args = Vec::new();
    for (name, ty) in &function.params {
        let ty = width_name(ty, &format!("parameter `{name}`"))?;
        params.push(name.as_str());
        args.push(serde_json::json!({ "name": name, "type": ty }));
    }
    let ret = width_name(&function.ret, "the result")?;
    let mut requires = Vec::new();
    for clause in &function.clauses {
        if clause.kind != ClauseKind::Requires {
            return Err(format!("clause `{}` is not a `requires`", clause.text));
        }
        let mut stack = vec![&clause.expr];
        let mut conjuncts = Vec::new();
        while let Some(expr) = stack.pop() {
            match expr {
                Expr::Binary(Op::And, left, right) => {
                    stack.push(right);
                    stack.push(left);
                }
                other => conjuncts.push(other),
            }
        }
        for conjunct in conjuncts {
            requires.push(probe_expr(conjunct, &params, ProbeKind::Bool)?);
        }
    }
    let Body::Expr(body) = &function.body else {
        return Err("the body is not an expression".to_string());
    };
    let body = probe_expr(body, &params, ProbeKind::Int)?;
    Ok(serde_json::json!({
        "args": args,
        "type": ret,
        "requires": requires,
        "body": body,
        "index": index,
    }))
}

/// `expr` as a probe expression of kind `want`, or why it isn't one.
fn probe_expr(
    expr: &crate::syntax::Expr,
    params: &[&str],
    want: ProbeKind,
) -> Result<serde_json::Value, String> {
    use crate::syntax::{Arith, Expr, Op};
    use serde_json::json;
    let line = expr.line();
    let (kind, value) = match expr {
        Expr::Int(n, _) => (ProbeKind::Int, json!(["lit", n.to_string()])),
        Expr::Name(name, _) if params.contains(&name.as_str()) => {
            (ProbeKind::Int, json!(["var", name]))
        }
        Expr::Neg(inner, _) => (
            ProbeKind::Int,
            json!(["neg", probe_expr(inner, params, ProbeKind::Int)?]),
        ),
        Expr::Arith(op, left, right, _) => {
            let symbol = match op {
                Arith::Add => "+",
                Arith::Sub => "-",
                Arith::Mul => "*",
            };
            (
                ProbeKind::Int,
                json!([
                    symbol,
                    probe_expr(left, params, ProbeKind::Int)?,
                    probe_expr(right, params, ProbeKind::Int)?
                ]),
            )
        }
        Expr::Binary(op, left, right) => {
            let symbol = match op {
                Op::Lt => "<",
                Op::Le => "<=",
                Op::Gt => ">",
                Op::Ge => ">=",
                Op::Eq => "==",
                Op::Ne => "!=",
                other => return Err(format!("line {line}: operator {other:?}")),
            };
            (
                ProbeKind::Bool,
                json!([
                    symbol,
                    probe_expr(left, params, ProbeKind::Int)?,
                    probe_expr(right, params, ProbeKind::Int)?
                ]),
            )
        }
        Expr::If(condition, yes, no) => (
            want,
            json!([
                "if",
                probe_expr(condition, params, ProbeKind::Bool)?,
                probe_expr(yes, params, want)?,
                probe_expr(no, params, want)?
            ]),
        ),
        other => return Err(format!("line {line}: unsupported form {other:?}")),
    };
    if kind != want {
        let name = |k: ProbeKind| {
            if k == ProbeKind::Int {
                "an integer"
            } else {
                "a Boolean"
            }
        };
        return Err(format!(
            "line {line}: expected {}, found {}",
            name(want),
            name(kind)
        ));
    }
    Ok(value)
}
