//! Spec functions in SMT-LIB, encoded as Dafny encodes its functions
//! (docs/design/measurements/2026-11-13-semver-contract).
//!
//! A spec function that doesn't call itself is a `define-fun`, exact. One
//! that does is an uninterpreted function of a fuel and its parameters,
//! `f.fuel`, which a call reaches through `f`, a `define-fun` that gives it
//! one unit of fuel. Its definition is the `define-fun` `f.unfold`, its body
//! with each call to itself taking the fuel it was given. Two axioms tie the
//! two together: a call with one more unit of fuel is its unfolding, and the
//! value doesn't depend on the fuel.
//!
//! With `--mbqi`, cvc5 cannot settle a quantifier over a sequence (returning
//! `unknown (incomplete)` on 1.5.0, and recursing without bound on 1.4.2,
//! cvc5/cvc5#13161), so no axiom quantifies over a parameter that
//! holds a list. [`ground_specs`] writes the axioms once for each list a
//! script calls the function with, quantified only over the fuel and the
//! other parameters, and only into scripts that call it. A parameter that
//! holds a list is named `g!` in `f.unfold`, so the script itself says which
//! parameters are ground.
//!
//! A spec function's own obligations don't assume its definition: its unit
//! declares no `f.unfold` for it, so its calls to itself are uninterpreted.
//! Its definition is sound only once it is proved to be defined and to end.

use std::collections::BTreeMap;

use super::calls::apply;
use super::lengths::{Definitions, Sexp, expand, parse, substitute};
use super::smt::{sort, term, value};
use crate::check::body_callees;
use crate::syntax::{Body, Expr, Function, Program, Type};

/// The fuel's sort, its zero and its successor.
const FUEL: &str = "Fuel";
const ZERO: &str = "Fuel.zero";
const SUCC: &str = "Fuel.succ";
/// The fuel `f.unfold` is given, as its axioms bind it.
const GIVEN: &str = "q!fuel";

/// Whether a value of `ty` holds a list, a map or a set, anywhere inside.
fn holds_list(ty: &Type, program: &Program) -> bool {
    match ty {
        Type::List(_) | Type::Bytes | Type::Map(..) | Type::Set(_) => true,
        Type::Record(name) => program
            .records
            .iter()
            .find(|r| r.name == *name)
            .is_some_and(|r| r.fields.iter().any(|(_, t)| holds_list(t, program))),
        Type::Enum(name) => program
            .enums
            .iter()
            .find(|e| e.name == *name)
            .is_some_and(|e| {
                e.fields
                    .iter()
                    .flatten()
                    .any(|(_, t)| holds_list(t, program))
            }),
        Type::Bool
        | Type::Int(_)
        | Type::Rat
        | Type::Text
        | Type::Parameter(_)
        | Type::Apply(..)
        | Type::Runtime(_) => false,
    }
}

/// Whether the spec function `f` calls itself.
pub(crate) fn recursive(f: &Function) -> bool {
    f.spec && body_callees(f).contains(&f.name)
}

/// Each name in `renamed` becomes its new name, and each call to `name`
/// becomes a call to `call`, whose name may carry leading arguments.
fn adapt(expr: &mut Expr, renamed: &BTreeMap<String, String>, name: &str, call: &str) {
    match expr {
        Expr::Name(n, _) => {
            if let Some(new) = renamed.get(n.as_str()) {
                *n = new.clone();
            }
        }
        Expr::Call(callee, ..) if callee == name => *callee = call.to_string(),
        _ => {}
    }
    for child in expr.children_mut() {
        adapt(child, renamed, name, call);
    }
}

/// `f`'s body with its parameters renamed as `f.unfold` binds them and each
/// call to itself taking the fuel `GIVEN`, as a term.
fn unfolded(f: &Function, renamed: &BTreeMap<String, String>) -> String {
    // `apply` writes the name as the head, so it may carry the fuel.
    let call = format!("{}.fuel {GIVEN}", f.name);
    step(f, renamed, &call)
}

/// The body as a function of the interpretation supplied for self calls.
pub(super) fn step(f: &Function, renamed: &BTreeMap<String, String>, call: &str) -> String {
    let mut f = f.clone();
    match &mut f.body {
        Body::Runtime | Body::Fold(_) => {}
        Body::Expr(body) => adapt(body, renamed, &f.name, call),
        Body::Decide(rows, _) => {
            for row in rows {
                if let Some(condition) = &mut row.condition {
                    adapt(condition, renamed, &f.name, call);
                }
                adapt(&mut row.result, renamed, &f.name, call);
            }
        }
    }
    value(&f).0
}

/// The spec functions of `program`, each once, every one after those it
/// calls.
fn in_order(program: &Program) -> Vec<&Function> {
    fn visit<'a>(f: &'a Function, program: &'a Program, out: &mut Vec<&'a Function>) {
        if out.iter().any(|done| done.name == f.name) {
            return;
        }
        for callee in body_callees(f) {
            if callee == f.name {
                continue;
            }
            if let Some(g) = program
                .functions
                .iter()
                .find(|g| g.spec && g.name == callee)
            {
                visit(g, program, out);
            }
        }
        out.push(f);
    }
    let mut out = Vec::new();
    for f in program.functions.iter().filter(|f| f.spec) {
        visit(f, program, &mut out);
    }
    out
}

/// The SMT-LIB definitions of `program`'s spec functions. The first function
/// of a unit's program, when it is a spec function, gets no `f.unfold`: its
/// own obligations don't assume its definition.
pub(crate) fn spec_definitions(program: &Program) -> String {
    let specs = in_order(program);
    let own = program.functions.first().filter(|f| f.spec);
    let mut out = String::new();
    if specs.iter().any(|f| recursive(f)) {
        out += &format!(
            "(declare-sort {FUEL} 0)\n(declare-const {ZERO} {FUEL})\n(declare-fun {SUCC} ({FUEL}) {FUEL})\n"
        );
    }
    for f in specs {
        let params: Vec<String> = f
            .params
            .iter()
            .map(|(n, ty)| format!("({n} {})", sort(ty)))
            .collect();
        let names: Vec<String> = f.params.iter().map(|(n, _)| n.clone()).collect();
        let ret = sort(&f.ret);
        if !recursive(f) {
            out += &format!(
                "(define-fun {} ({}) {ret} {})\n",
                f.name,
                params.join(" "),
                value(f).0
            );
            continue;
        }
        let sorts: Vec<String> = f.params.iter().map(|(_, ty)| sort(ty)).collect();
        out += &format!(
            "(declare-fun {}.fuel ({FUEL} {}) {ret})\n",
            f.name,
            sorts.join(" ")
        );
        let mut given = vec![format!("({SUCC} {ZERO})")];
        given.extend(names);
        out += &format!(
            "(define-fun {} ({}) {ret} {})\n",
            f.name,
            params.join(" "),
            apply(&format!("{}.fuel", f.name), given)
        );
        if own.is_some_and(|o| o.name == f.name) {
            continue;
        }
        let renamed: BTreeMap<String, String> = f
            .params
            .iter()
            .map(|(n, ty)| {
                let mark = if holds_list(ty, program) { "g" } else { "q" };
                (n.clone(), format!("{mark}!{n}"))
            })
            .collect();
        let mut bound = vec![format!("({GIVEN} {FUEL})")];
        bound.extend(
            f.params
                .iter()
                .map(|(n, ty)| format!("({} {})", renamed[n], sort(ty))),
        );
        out += &format!(
            "(define-fun {}.unfold ({}) {ret} {})\n",
            f.name,
            bound.join(" "),
            unfolded(f, &renamed)
        );
    }
    out
}

/// One step of the unfolding of each call to a recursive spec function that
/// `expr` makes outside any quantifier: an instance of its axiom, which a
/// script about a function whose `requires` makes the call states as a
/// fact (a call-site reveal).
pub(crate) fn reveals(expr: &Expr, program: &Program) -> String {
    let mut out = String::new();
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        if expr.binder().is_some() {
            continue;
        }
        if let Expr::Call(name, args, _) = expr
            && program
                .functions
                .iter()
                .any(|f| f.name == *name && recursive(f))
        {
            let args: Vec<String> = args.iter().map(|(_, a)| term(a)).collect();
            let mut more = vec![format!("({SUCC} {ZERO})")];
            more.extend(args.iter().cloned());
            let mut less = vec![ZERO.to_string()];
            less.extend(args);
            out += &format!(
                "(assert (= {} {}))\n",
                apply(&format!("{name}.fuel"), more),
                apply(&format!("{name}.unfold"), less)
            );
        }
        pending.extend(expr.children());
    }
    out
}

/// A recursive spec function as its `f.unfold` gives it: each parameter's
/// name, sort and whether it holds a list.
struct Unfold<'a> {
    params: Vec<(String, Sexp<'a>, bool)>,
}

/// Each list that a call to a recursive spec function names, where no
/// quantifier binds it.
/// Store the rendered arguments. An unfolding can discover new grounds
/// whose atoms borrow from the temporary script used to expand it.
type Grounds = Vec<(String, Vec<String>)>;

/// Whether `expr` mentions any of `bound`.
fn mentions(expr: &Sexp, bound: &[String]) -> bool {
    match expr {
        Sexp::Atom(atom) => bound.iter().any(|n| n == atom),
        Sexp::List(items) => items.iter().any(|i| mentions(i, bound)),
    }
}

/// Each call in `expr` to a function of `unfolds` whose lists are closed:
/// they mention no name a quantifier binds, once each name a `let` binds is
/// replaced by its value.
fn calls<'a>(
    expr: &Sexp<'a>,
    unfolds: &BTreeMap<String, Unfold>,
    bound: &mut Vec<String>,
    lets: &mut Vec<BTreeMap<String, Sexp<'a>>>,
    fresh: &mut usize,
    found: &mut Grounds,
) {
    let items = expr.items();
    match (expr.head(), items.get(1), items.get(2)) {
        (Some("forall" | "exists"), Some(bindings), Some(body)) => {
            let names: Vec<String> = bindings
                .items()
                .iter()
                .filter_map(|b| match b.items().first() {
                    Some(Sexp::Atom(n)) => Some(n.to_string()),
                    _ => None,
                })
                .collect();
            let depth = bound.len();
            bound.extend(names);
            calls(body, unfolds, bound, lets, fresh, found);
            bound.truncate(depth);
        }
        (Some("let"), Some(bindings), Some(body)) => {
            let mut env = BTreeMap::new();
            for binding in bindings.items() {
                if let [Sexp::Atom(name), value] = binding.items() {
                    calls(value, unfolds, bound, lets, fresh, found);
                    env.insert(name.to_string(), value.clone());
                }
            }
            lets.push(env);
            calls(body, unfolds, bound, lets, fresh, found);
            lets.pop();
        }
        // An annotated term: its patterns aren't terms the script asserts.
        (Some("!"), Some(term), _) => calls(term, unfolds, bound, lets, fresh, found),
        (Some(head), ..) => {
            if let Some(name) = head.strip_suffix(".fuel")
                && let Some(unfold) = unfolds.get(name)
            {
                let mut grounds = Vec::new();
                let mut closed = true;
                let args = items.get(2..).unwrap_or_default();
                for ((_, _, ground), arg) in unfold.params.iter().zip(args) {
                    if !ground {
                        continue;
                    }
                    let arg = lets
                        .iter()
                        .rev()
                        .fold(arg.clone(), |arg, env| substitute(&arg, env, fresh));
                    closed &= !mentions(&arg, bound);
                    grounds.push(arg.show());
                }
                if closed && !found.iter().any(|(n, args)| n == name && *args == grounds) {
                    found.push((name.to_string(), grounds));
                }
            }
            items
                .iter()
                .for_each(|i| calls(i, unfolds, bound, lets, fresh, found));
        }
        _ => items
            .iter()
            .for_each(|i| calls(i, unfolds, bound, lets, fresh, found)),
    }
}

/// `script` with each recursive spec function's two axioms written, before
/// its first `check-sat`, once for each list a call in its assertions names
/// and for each list a call in that unfolding names in turn. A script that
/// defines no `f.unfold`, or doesn't parse, is returned as it is.
pub(crate) fn ground_specs(script: &str) -> String {
    if !script.contains(".unfold ") {
        return script.to_string();
    }
    let Some(commands) = parse(script) else {
        return script.to_string();
    };
    let mut definitions = Definitions::new();
    let mut unfolds = BTreeMap::new();
    let mut claims = Vec::new();
    let mut check = None;
    for (start, command) in &commands {
        match (command.head(), command.items()) {
            (Some("define-fun"), [_, Sexp::Atom(name), params, _, body]) => {
                let params: Vec<(String, Sexp)> = params
                    .items()
                    .iter()
                    .filter_map(|p| match p.items() {
                        [Sexp::Atom(n), s] => Some((n.to_string(), s.clone())),
                        _ => None,
                    })
                    .collect();
                if let Some(f) = name.strip_suffix(".unfold") {
                    let params = params
                        .iter()
                        .skip(1)
                        .map(|(n, s)| (n.clone(), s.clone(), n.starts_with("g!")))
                        .collect();
                    unfolds.insert(f.to_string(), Unfold { params });
                }
                definitions.insert(
                    name.to_string(),
                    (params.into_iter().map(|(n, _)| n).collect(), body),
                );
            }
            (Some("assert"), [_, claim]) => claims.push(claim),
            (Some("check-sat"), _) => {
                check = Some(*start);
                break;
            }
            _ => {}
        }
    }
    let Some(at) = check else {
        return script.to_string();
    };
    let mut fresh = 0;
    let mut found = Grounds::new();
    for claim in claims {
        let expanded = expand(claim, &definitions, &mut fresh);
        calls(
            &expanded,
            &unfolds,
            &mut Vec::new(),
            &mut Vec::new(),
            &mut fresh,
            &mut found,
        );
    }
    let mut axioms = String::new();
    let mut index = 0;
    while index < found.len() {
        let (name, grounds) = found[index].clone();
        index += 1;
        let unfold = &unfolds[&name];
        let mut grounds = grounds.into_iter();
        let mut binders = vec![format!("({GIVEN} {FUEL})")];
        let mut args = Vec::new();
        let mut bound = vec![GIVEN.to_string()];
        for (param, sort, ground) in &unfold.params {
            if *ground {
                args.push(grounds.next().unwrap_or_default());
            } else {
                binders.push(format!("({param} {})", sort.show()));
                args.push(param.clone());
                bound.push(param.clone());
            }
        }
        let binders = binders.join(" ");
        let at_fuel = |fuel: &str| {
            let mut all = vec![fuel.to_string()];
            all.extend(args.iter().cloned());
            all
        };
        let succ = apply(
            &format!("{name}.fuel"),
            at_fuel(&format!("({SUCC} {GIVEN})")),
        );
        let given = apply(&format!("{name}.fuel"), at_fuel(GIVEN));
        let unfolding = apply(&format!("{name}.unfold"), at_fuel(GIVEN));
        axioms += &format!(
            "(assert (forall ({binders}) (! (= {succ} {unfolding}) :pattern ({succ}))))\n"
        );
        axioms += &format!(
            "(assert (forall ({binders}) (! (= {given} {}) :pattern ({given}))))\n",
            apply(&format!("{name}.fuel"), at_fuel(ZERO))
        );
        // The lists the unfolding's own calls name.
        let Some((_, unfolded)) = parse(&unfolding).and_then(|c| c.into_iter().next()) else {
            continue;
        };
        let expanded = expand(&unfolded, &definitions, &mut fresh);
        calls(
            &expanded,
            &unfolds,
            &mut bound,
            &mut Vec::new(),
            &mut fresh,
            &mut found,
        );
    }
    if axioms.is_empty() {
        return script.to_string();
    }
    format!("{}{axioms}{}", &script[..at], &script[at..])
}

#[cfg(test)]
mod tests {
    use super::ground_specs;

    #[test]
    fn grounds_let_arguments_once_and_follows_nested_unfoldings_in_order() {
        let script =
            "(define-fun f.unfold ((q!fuel Fuel) (g!xs (Seq Int))) Int (g.fuel q!fuel g!xs))
(define-fun g.unfold ((q!fuel Fuel) (g!xs (Seq Int))) Int 0)
(assert (let ((s xs)) (= (f.fuel Fuel.zero s) (f.fuel Fuel.zero xs))))
";
        let axioms = "(assert (forall ((q!fuel Fuel)) (! (= (f.fuel (Fuel.succ q!fuel) xs) (f.unfold q!fuel xs)) :pattern ((f.fuel (Fuel.succ q!fuel) xs)))))
(assert (forall ((q!fuel Fuel)) (! (= (f.fuel q!fuel xs) (f.fuel Fuel.zero xs)) :pattern ((f.fuel q!fuel xs)))))
(assert (forall ((q!fuel Fuel)) (! (= (g.fuel (Fuel.succ q!fuel) xs) (g.unfold q!fuel xs)) :pattern ((g.fuel (Fuel.succ q!fuel) xs)))))
(assert (forall ((q!fuel Fuel)) (! (= (g.fuel q!fuel xs) (g.fuel Fuel.zero xs)) :pattern ((g.fuel q!fuel xs)))))
";
        assert_eq!(
            ground_specs(&format!("{script}(check-sat)\n")),
            format!("{script}{axioms}(check-sat)\n")
        );
    }
}
