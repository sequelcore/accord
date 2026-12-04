//! Maps and sets in SMT-LIB. Each map or set type is a sort of its own,
//! which the solvers know only through its operations and the axioms that
//! relate them: a key is in what `insert` gives exactly when it was inserted
//! or was already there, a lookup gives the value inserted last, and `keys`
//! holds each key once, in the built-in order. A model of such a sort names
//! values the interpreter can't read back, so a counterexample with a map
//! comes only from the small inputs tried.

use super::lists::MAX_LENGTH;
use super::smt::{less, sort};
use crate::syntax::{Expr, Function, Keyed, Program, Type};

/// The SMT-LIB name of the operation `operation` of the map or set type
/// `ty`, or of the sort itself when `operation` is empty. Quoted symbols
/// can't hold `|`, so a sort inside is written without its quotes.
pub(super) fn symbol(ty: &Type, operation: &str) -> String {
    let bare = |t: &Type| sort(t).replace('|', "");
    let name = match ty {
        Type::Map(key, value) => format!("Map<{},{}>", bare(key), bare(value)),
        Type::Set(element) => format!("Set<{}>", bare(element)),
        _ => unreachable!("only a map or a set is a sort of its own"),
    };
    if operation.is_empty() {
        format!("|{name}|")
    } else {
        format!("|{name}.{operation}|")
    }
}

/// An operation on a map or a set as a term, given its operands' terms.
pub(super) fn keyed_term(keyed: Keyed, ty: &Type, operands: Vec<String>) -> String {
    let apply = |operation: &str| format!("({} {})", symbol(ty, operation), operands.join(" "));
    match keyed {
        Keyed::Empty => symbol(ty, "empty"),
        Keyed::Insert => apply("insert"),
        Keyed::Get => apply("get"),
        Keyed::Has => apply("has"),
        Keyed::Keys => apply("keys"),
        Keyed::Size => format!("(seq.len {})", apply("keys")),
    }
}

/// That `term`, a map or set of type `ty`, has at most as many keys as a
/// list holds elements, and that each of its keys and values is a value a
/// program can hold, as `fits` gives for each.
pub(super) fn fits(
    term: &str,
    ty: &Type,
    each: &dyn Fn(&str, &Type) -> Option<String>,
    depth: usize,
) -> String {
    let size = format!(
        "(<= (seq.len ({} {term})) {MAX_LENGTH})",
        symbol(ty, "keys")
    );
    let (key, value) = match ty {
        Type::Map(key, value) => (key, Some(value)),
        Type::Set(element) => (element, None),
        _ => unreachable!("only a map or a set is a sort of its own"),
    };
    let name = format!("key{depth}!");
    let mut parts: Vec<String> = each(&name, key).into_iter().collect();
    if let Some(value) = value {
        parts.extend(each(
            &format!("({} {term} {name})", symbol(ty, "get")),
            value,
        ));
    }
    if parts.is_empty() {
        return size;
    }
    format!(
        "(and {size} (forall (({name} {})) (=> ({} {term} {name}) {})))",
        sort(key),
        symbol(ty, "has"),
        super::smt::all("and", parts, "true")
    )
}

/// Every map or set type `ty` is or holds, inner ones first.
fn collected(ty: &Type, out: &mut Vec<Type>) {
    match ty {
        Type::List(element) => collected(element, out),
        Type::Map(key, value) => {
            collected(key, out);
            collected(value, out);
        }
        Type::Set(element) => collected(element, out),
        _ => return,
    }
    if matches!(ty, Type::Map(..) | Type::Set(_)) && !out.contains(ty) {
        out.push(ty.clone());
    }
}

/// Every map or set type `program` uses: in a declaration, or as the value
/// of an operation on one.
fn collections(program: &Program) -> Vec<Type> {
    let mut out = Vec::new();
    let mut functions: Vec<&Function> = program.functions.iter().collect();
    for m in &program.machines {
        functions.extend(m.inits.iter().chain(&m.events).chain(&m.observers));
        for (_, ty) in &m.state {
            collected(ty, &mut out);
        }
    }
    let fields = program
        .records
        .iter()
        .flat_map(|r| &r.fields)
        .chain(program.enums.iter().flat_map(|e| e.fields.iter().flatten()));
    for (_, ty) in fields {
        collected(ty, &mut out);
    }
    let mut pending: Vec<&Expr> = Vec::new();
    for f in functions {
        for (_, ty) in &f.params {
            collected(ty, &mut out);
        }
        collected(&f.ret, &mut out);
        pending.extend(f.clauses.iter().map(|c| &c.expr));
        match &f.body {
            crate::syntax::Body::Expr(body) => pending.push(body),
            crate::syntax::Body::Decide(rows, _) => {
                for row in rows {
                    pending.extend(row.condition.iter());
                    pending.push(&row.result);
                }
            }
            crate::syntax::Body::Runtime | crate::syntax::Body::Fold(_) => {}
        }
    }
    while let Some(expr) = pending.pop() {
        if let Expr::Keyed(_, _, ordered, _) = expr {
            collected(&ordered.ty, &mut out);
        }
        pending.extend(expr.children());
    }
    out
}

/// The sorts of every map and set type `program` uses, which its records
/// and enums may hold.
pub(super) fn sorts(program: &Program) -> String {
    collections(program)
        .iter()
        .map(|ty| format!("(declare-sort {} 0)\n", symbol(ty, "")))
        .collect()
}

/// The operations of every map and set type `program` uses, and their
/// axioms. Each axiom is triggered by the terms it is about.
pub(super) fn operations(program: &Program) -> String {
    let mut out = String::new();
    for ty in collections(program) {
        let (key, value) = match &ty {
            Type::Map(key, value) => (&**key, Some(&**value)),
            Type::Set(element) => (&**element, None),
            _ => continue,
        };
        let own = symbol(&ty, "");
        let (k, n) = (sort(key), |op: &str| symbol(&ty, op));
        let (insert, has, keys, empty) = (n("insert"), n("has"), n("keys"), n("empty"));
        out += &format!("(declare-const {empty} {own})\n");
        out += &format!("(declare-fun {has} ({own} {k}) Bool)\n");
        out += &format!("(declare-fun {keys} ({own}) (Seq {k}))\n");
        // What `insert` takes after the map or set, and those as terms.
        let (taken, inserted) = match value {
            Some(value) => {
                let get = n("get");
                let v = sort(value);
                out += &format!("(declare-fun {get} ({own} {k}) {v})\n");
                out += &format!("(declare-fun {insert} ({own} {k} {v}) {own})\n");
                let grown = format!("({insert} m k v)");
                out += &format!(
                    "(assert (forall ((m {own}) (k {k}) (v {v}) (x {k})) (! (= ({get} {grown} x) (ite (= x k) v ({get} m x))) :pattern (({get} {grown} x)))))\n"
                );
                (format!("(m {own}) (k {k}) (v {v})"), grown)
            }
            None => {
                out += &format!("(declare-fun {insert} ({own} {k}) {own})\n");
                (format!("(m {own}) (k {k})"), format!("({insert} m k)"))
            }
        };
        out += &format!(
            "(assert (forall ({taken} (x {k})) (! (= ({has} {inserted} x) (or (= x k) ({has} m x))) :pattern (({has} {inserted} x)))))\n"
        );
        out += &format!(
            "(assert (forall ({taken}) (! (= (seq.len ({keys} {inserted})) (ite ({has} m k) (seq.len ({keys} m)) (+ (seq.len ({keys} m)) 1))) :pattern ({inserted}))))\n"
        );
        out += &format!("(assert (forall ((x {k})) (not ({has} {empty} x))))\n");
        out += &format!("(assert (= (seq.len ({keys} {empty})) 0))\n");
        out += &format!(
            "(assert (forall ((m {own}) (x {k})) (! (= ({has} m x) (seq.contains ({keys} m) (seq.unit x))) :pattern (({has} m x)))))\n"
        );
        let a = format!("(seq.nth ({keys} m) i)");
        let b = format!("(seq.nth ({keys} m) (+ i 1))");
        out += &format!(
            "(assert (forall ((m {own}) (i Int)) (! (=> (and (<= 0 i) (< (+ i 1) (seq.len ({keys} m)))) {}) :pattern ({a}))))\n",
            less(key, &a, &b)
        );
    }
    out
}
