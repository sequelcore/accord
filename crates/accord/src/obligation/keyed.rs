//! Maps and sets in SMT-LIB. Each map or set type is a sort of its own,
//! which the solvers know only through its operations and the axioms that
//! relate them: a key is in what `insert` gives exactly when it was inserted
//! or was already there, a lookup gives the value inserted last, and `keys`
//! holds each key once, in the built-in order. A model of such a sort names
//! values the interpreter can't read back, so a counterexample with a map
//! comes only from the small inputs tried.

use super::lists::MAX_LENGTH;
use super::smt::{less, sort};
use crate::syntax::{Expr, Function, Keyed, Op, Program, Type};

/// Name the sort and its operations by the full Accord type. Using the
/// lowered SMT sorts here would give all integer widths the same name.
pub(super) fn symbol(ty: &Type, operation: &str) -> String {
    let name = ty.name();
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

/// Every function of `program`, a machine's members included.
fn functions(program: &Program) -> Vec<&Function> {
    let mut functions: Vec<&Function> = program.functions.iter().collect();
    for m in &program.machines {
        functions.extend(m.members());
    }
    functions
}

/// Every expression `function` holds at its top: its clauses and its body.
fn roots(function: &Function) -> Vec<&Expr> {
    let mut out: Vec<&Expr> = function.clauses.iter().map(|c| &c.expr).collect();
    match &function.body {
        crate::syntax::Body::Expr(body) => out.push(body),
        crate::syntax::Body::Decide(rows, _) => {
            for row in rows {
                out.extend(row.condition.iter());
                out.push(&row.result);
            }
        }
        crate::syntax::Body::Runtime | crate::syntax::Body::Fold(_) => {}
    }
    out
}

/// Can this function affect declarations when it appears in a caller's
/// normalized program? A negative answer lets manifest lookup skip lowering.
pub(crate) fn contributes_declarations(f: &Function) -> bool {
    if f.spec || !f.generic.params.is_empty() {
        return true;
    }
    let mut types = Vec::new();
    collected(&f.ret, &mut types);
    for (_, ty) in &f.params {
        collected(ty, &mut types);
    }
    let mut pending = roots(f);
    while let Some(expr) = pending.pop() {
        match expr {
            Expr::Keyed(..) | Expr::Build(..) => return true,
            Expr::Order(Op::Eq | Op::Ne, _, _, ordered)
                if matches!(ordered.ty, Type::Map(..) | Type::Set(_)) =>
            {
                return true;
            }
            Expr::Rational(n, ..) if n == "parse_rat" || n == "format_rat" => return true,
            _ => pending.extend(expr.children()),
        }
    }
    !types.is_empty()
}

/// Whether every record and enum `ty` names is one `program` declares. A
/// normalized unit declares those its function and its direct callees'
/// contracts name, while it keeps deeper callees' bodies; a map type only
/// such a body uses names sorts its script never declares, and no term
/// the script encodes reads it.
fn declared(ty: &Type, program: &Program) -> bool {
    match ty {
        Type::Record(name) => program.records.iter().any(|r| r.name == *name),
        Type::Enum(name) => program.enums.iter().any(|e| e.name == *name),
        Type::List(element) | Type::Set(element) => declared(element, program),
        Type::Map(key, value) => declared(key, program) && declared(value, program),
        _ => true,
    }
}

/// Every map or set type `program` uses: in a declaration, or as the value
/// of an operation on one.
fn collections(program: &Program) -> Vec<Type> {
    let mut out = Vec::new();
    for m in &program.machines {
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
    for f in functions(program) {
        for (_, ty) in &f.params {
            collected(ty, &mut out);
        }
        collected(&f.ret, &mut out);
        pending.extend(roots(f));
    }
    while let Some(expr) = pending.pop() {
        if let Expr::Keyed(_, _, ordered, _) = expr {
            collected(&ordered.ty, &mut out);
        }
        if let Expr::Build(build) = expr
            && let Some(built) = build.built()
        {
            collected(&built, &mut out);
        }
        pending.extend(expr.children());
    }
    out.retain(|ty| declared(ty, program));
    out
}

/// Every map or set type whose contents `program` compares: with `==` or
/// `!=`, or as the value at a key of a map it compares.
fn compared(program: &Program) -> Vec<Type> {
    let mut pending: Vec<&Expr> = functions(program).into_iter().flat_map(roots).collect();
    pending.extend(
        program
            .machines
            .iter()
            .flat_map(|m| m.invariants.iter().map(|c| &c.expr)),
    );
    let mut out: Vec<Type> = Vec::new();
    while let Some(expr) = pending.pop() {
        if let Expr::Order(Op::Eq | Op::Ne, _, _, ordered) = expr {
            let mut ty = Some(&ordered.ty);
            while let Some(t @ (Type::Map(..) | Type::Set(_))) = ty {
                if !out.contains(t) {
                    out.push(t.clone());
                }
                ty = match t {
                    Type::Map(_, value) => Some(&**value),
                    _ => None,
                };
            }
        }
        pending.extend(expr.children());
    }
    out
}

/// That `a` and `b`, both of type `ty`, are equal: maps and sets by their
/// contents, any other value as SMT-LIB's `=`. A value that holds a map or
/// a set, such as a record, compares as `=`, which equal contents imply
/// but which no axiom here derives from them.
pub(super) fn equal(ty: &Type, a: &str, b: &str) -> String {
    match ty {
        Type::Map(..) | Type::Set(_) => format!("({} {a} {b})", symbol(ty, "same")),
        _ => format!("(= {a} {b})"),
    }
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
    let compared = compared(program);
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
        // An element of `keys` is a key: the solvers don't read that off
        // `seq.contains` when a key is reached by its index.
        out += &format!(
            "(assert (forall ((m {own}) (i Int)) (! (=> (and (<= 0 i) (< i (seq.len ({keys} m)))) ({has} m {a})) :pattern ({a}))))\n"
        );
        out += &format!(
            "(assert (forall ((m {own}) (i Int)) (! (=> (and (<= 0 i) (< (+ i 1) (seq.len ({keys} m)))) {}) :pattern ({a}))))\n",
            less(key, &a, &b)
        );
        if compared.contains(&ty) {
            out += &same(&ty, key, value);
        }
    }
    out
}

/// `same`, content equality on the map or set type `ty`, whose keys are of
/// type `key` and values of type `value`: both hold the same keys and, at
/// each key either holds, equal values; and two values with the same
/// contents are one value. A lookup is read only at a key the map holds, so
/// what a lookup gives elsewhere never tells two maps apart.
///
/// The axioms hold of finite maps and sets as the interpreter has them, with
/// any one value for a lookup of an absent key: `keys` and `length` depend
/// only on the contents, and `insert` gives contents alone. An operation
/// whose axioms tell apart values with the same contents would make them
/// contradictory.
fn same(ty: &Type, key: &Type, value: Option<&Type>) -> String {
    let (own, k) = (symbol(ty, ""), sort(key));
    let (same, has) = (symbol(ty, "same"), symbol(ty, "has"));
    let mut contents = format!("(= ({has} a x) ({has} b x))");
    if let Some(value) = value {
        let get = symbol(ty, "get");
        let equal = equal(value, &format!("({get} a x)"), &format!("({get} b x)"));
        contents = format!("(and {contents} (=> ({has} a x) {equal}))");
    }
    format!(
        "(declare-fun {same} ({own} {own}) Bool)\n\
         (assert (forall ((a {own}) (b {own})) (! (= ({same} a b) (forall ((x {k})) {contents})) :pattern (({same} a b)))))\n\
         (assert (forall ((a {own}) (b {own})) (! (=> ({same} a b) (= a b)) :pattern (({same} a b)))))\n"
    )
}

#[cfg(test)]
mod tests {
    use super::operations;
    use crate::syntax::Program;
    use crate::{check, syntax};

    fn checked(source: &str) -> Program {
        let mut program = syntax::parse(source).expect("parses");
        check::check(&mut program, &[]).expect("checks");
        program
    }

    #[test]
    fn content_equality_is_declared_only_where_a_program_compares_contents() {
        let program = checked(
            "fn grow(m: Map<i64, Bool>, s: Set<Text>) -> i64 { length(insert(m, 1, true)) + length(s) }",
        );
        assert!(!operations(&program).contains(".same|"));
    }

    #[test]
    fn a_compared_map_compares_its_values_by_their_contents() {
        let program = checked(
            "fn equal(a: Map<i64, Set<i64>>, b: Map<i64, Set<i64>>, s: Set<Bool>) -> Bool { a == b and length(s) == 0 }",
        );
        let script = operations(&program);
        let declared = |ty: &str| script.find(&format!("(declare-fun |{ty}.same|"));
        let (inner, outer) = (declared("Set<i64>"), declared("Map<i64, Set<i64>>"));
        // The inner set's equality is declared before the map's reads it.
        assert!(
            inner.is_some_and(|i| outer.is_some_and(|o| i < o)),
            "{script}"
        );
        assert!(declared("Set<Bool>").is_none(), "{script}");
        // A value is read only at a key the map holds.
        let map = "|Map<i64, Set<i64>>";
        let read =
            format!("(=> ({map}.has| a x) (|Set<i64>.same| ({map}.get| a x) ({map}.get| b x)))");
        assert!(script.contains(&read), "{script}");
    }

    #[test]
    fn each_width_has_its_own_content_equality() {
        let program = checked(
            "fn equal(a: Map<u8, u8>, b: Map<u8, u8>, c: Map<i64, i64>, d: Map<i64, i64>) -> Bool { a == b and c != d }",
        );
        let script = operations(&program);
        assert!(
            script.contains("(declare-fun |Map<u8, u8>.same|"),
            "{script}"
        );
        assert!(
            script.contains("(declare-fun |Map<i64, i64>.same|"),
            "{script}"
        );
    }
}
