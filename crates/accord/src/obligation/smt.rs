//! Writing SMT-LIB: terms, sorts and ranges, a function's prelude, and the
//! ending every script shares.

use super::calls::apply;
use super::keyed;
use super::lists::{MAX_LENGTH, contains, in_bounds, quantified};
use super::specs::{reveals, spec_definitions};
use crate::syntax::{
    Arith, Body, ClauseKind, Enum, Expr, Function, Op, Owner, Program, Role, Row, Type, Width,
};

pub(crate) fn sort(ty: &Type) -> String {
    match ty {
        Type::Parameter(b) => b.name.clone(),
        Type::Apply(..) => unreachable!("applications are resolved by the checker"),
        Type::Bool => "Bool".to_string(),
        Type::Int(_) => "Int".to_string(),
        Type::Rat => "Real".into(),
        Type::Text => "String".to_string(),
        Type::List(element) => format!("(Seq {})", sort(element)),
        Type::Bytes => "(Seq Int)".to_string(),
        Type::Map(..) | Type::Set(_) => keyed::symbol(ty, ""),
        Type::Runtime(name) => format!("rt.{name}"),
        Type::Enum(name) | Type::Record(name) => name.clone(),
    }
}
pub(crate) fn term(expr: &Expr) -> String {
    match expr {
        Expr::Fold(_) => unreachable!("`check` turns every `fold` into a call"),
        // The rest holds the value wherever the name was (the normalizer).
        Expr::Let(_, _, _, rest, _) => term(rest),
        Expr::Bool(value) => value.to_string(),
        Expr::Int(value, _) => number(*value),
        Expr::Text(text, _) => string(text),
        Expr::List(items, element, _) => {
            let units: Vec<String> = items
                .iter()
                .map(|i| format!("(seq.unit {})", term(i)))
                .collect();
            match units.len() {
                0 => format!(
                    "(as seq.empty (Seq {}))",
                    element.as_ref().map_or("Bool".to_string(), sort)
                ),
                1 => units.concat(),
                _ => format!("(seq.++ {})", units.join(" ")),
            }
        }
        Expr::Name(name, _) => name.clone(),
        Expr::Variant(owner, name, _) => format!("{owner}.{name}"),
        Expr::Not(inner) => format!("(not {})", term(inner)),
        Expr::Binary(op, left, right) => {
            let (l, r) = (term(left), term(right));
            match op {
                Op::And => format!("(and {l} {r})"),
                Op::Or => format!("(or {l} {r})"),
                Op::Implies => format!("(=> {l} {r})"),
                Op::Eq => format!("(= {l} {r})"),
                Op::Ne => format!("(not (= {l} {r}))"),
                Op::Lt => format!("(< {l} {r})"),
                Op::Le => format!("(<= {l} {r})"),
                Op::Gt => format!("(> {l} {r})"),
                Op::Ge => format!("(>= {l} {r})"),
                Op::In => contains(right, &l),
            }
        }
        Expr::Arith(op, left, right, _) => {
            let symbol = match op {
                Arith::Add => "+",
                Arith::Sub => "-",
                Arith::Mul => "*",
                Arith::Div => "/",
            };
            format!("({symbol} {} {})", term(left), term(right))
        }
        Expr::Neg(inner, _) => format!("(- {})", term(inner)),
        Expr::If(condition, then, otherwise) => {
            format!(
                "(ite {} {} {})",
                term(condition),
                term(then),
                term(otherwise)
            )
        }
        Expr::Call(name, args, site) => {
            let mut args: Vec<String> = args.iter().map(|(_, a)| term(a)).collect();
            args.extend(site.call.map(|call| call.to_string()));
            apply(name, args)
        }
        Expr::Quantified(quantifier, name, range, condition, _) => {
            quantified(*quantifier, name, range, condition)
        }
        Expr::Build(build) => super::builds::build_name(build),
        Expr::Length(list, _) => format!("(seq.len {})", term(list)),
        Expr::TextLength(text, _) => format!("(str.len {})", term(text)),
        Expr::Concat(left, right, _) => format!("(str.++ {} {})", term(left), term(right)),
        Expr::Rational(name, args, _) => {
            let x = term(&args[0]);
            match name.as_str() {
                "rat" => format!("(to_real {x})"),
                "ratio" => format!("(/ (to_real {x}) (to_real {}))", term(&args[1])),
                "parse_rat" => format!("(rat.parse {x})"),
                "format_rat" => format!("(rat.format {x} {})", term(&args[1])),
                _ => unreachable!(),
            }
        }
        // `str.from_int` gives "" for a negative, so a negative is `-`
        // followed by the text of its absolute value.
        Expr::Decimal(value, _) => {
            let n = term(value);
            format!("(ite (< {n} 0) (str.++ \"-\" (str.from_int (- {n}))) (str.from_int {n}))")
        }
        // The order is total, so `a <= b` is `b < a` not holding.
        Expr::Order(op, left, right, ordered) => {
            let (l, r) = (term(left), term(right));
            let less = |a: &str, b: &str| less(&ordered.ty, a, b);
            match op {
                Op::Eq => keyed::equal(&ordered.ty, &l, &r),
                Op::Ne => format!("(not {})", keyed::equal(&ordered.ty, &l, &r)),
                Op::Lt => less(&l, &r),
                Op::Le => format!("(not {})", less(&r, &l)),
                Op::Gt => less(&r, &l),
                Op::Ge => format!("(not {})", less(&l, &r)),
                _ => unreachable!("`check` writes only comparisons as an `Order`"),
            }
        }
        Expr::Index(list, index, _) => format!("(seq.nth {} {})", term(list), term(index)),
        Expr::Keyed(keyed, operands, ordered, _) => {
            keyed::keyed_term(*keyed, &ordered.ty, operands.iter().map(term).collect())
        }
        Expr::Slice(text, from, None, _) => format!("(str.at {} {})", term(text), term(from)),
        Expr::Slice(text, from, Some(to), _) => {
            let from = term(from);
            format!("(str.substr {} {from} (- {} {from}))", term(text), term(to))
        }
        Expr::StartsWith(text, prefix, _) => {
            format!("(str.prefixof {} {})", term(prefix), term(text))
        }
        // Identity reads a `next` as one term; a script reads it field by
        // field (`meets_invariants`).
        Expr::Next(values, _) => format!(
            "(next {})",
            values
                .iter()
                .map(|(_, value)| term(value))
                .collect::<Vec<_>>()
                .join(" ")
        ),
        Expr::Construct(owner, variant, args, _) => apply(
            &format!("{owner}.{variant}"),
            args.iter().map(|(_, a)| term(a)).collect(),
        ),
        Expr::Record(name, fields, _) => {
            apply(name, fields.iter().map(|(_, value)| term(value)).collect())
        }
        Expr::Field(value, owner, field, _) => match owner {
            Some(Owner::Variant(e, variant)) => format!("({e}.{variant}.{field} {})", term(value)),
            Some(Owner::Record(name)) => format!("({name}.{field} {})", term(value)),
            None => unreachable!("`check` resolves every field: `{field}`"),
        },
        // The arms' tests cover every variant, so the last arm needs none.
        Expr::Match(_, arms, _) => {
            let Some((last, earlier)) = arms.split_last() else {
                return String::new();
            };
            earlier.iter().rev().fold(term(&last.result), |rest, arm| {
                let test = arm.test.as_ref().map_or("true".to_string(), term);
                format!("(ite {test} {} {rest})", term(&arm.result))
            })
        }
        Expr::Is(value, e, variant) => format!("((_ is {e}.{variant}) {})", term(value)),
    }
}
/// A text as an SMT-LIB string literal. SMT-LIB reads `\u{...}` in a
/// literal as an escape, so a backslash, and every character outside
/// printable ASCII, is written as one; the text means the same to the
/// solvers as to the program.
fn string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\"\""),
            ' '..='~' if c != '\\' => out.push(c),
            _ => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
        }
    }
    out.push('"');
    out
}

fn number(value: i128) -> String {
    if value < 0 {
        format!("(- {})", value.unsigned_abs())
    } else {
        value.to_string()
    }
}
/// That `term` is a value of `width`.
pub(crate) fn in_range(term: &str, width: Width) -> String {
    format!(
        "(and (<= {} {term}) (<= {term} {}))",
        number(width.min()),
        number(width.max())
    )
}
fn condition(row: &Row) -> String {
    row.condition.as_ref().map_or("true".to_string(), term)
}
/// `and` or `or` over any number of terms; SMT-LIB needs two or more.
pub(crate) fn all(op: &str, terms: Vec<String>, empty: &str) -> String {
    match terms.len() {
        0 => empty.to_string(),
        1 => terms.concat(),
        _ => format!("({op} {})", terms.join(" ")),
    }
}
/// The value of a decision table: the first row whose condition holds. Past
/// the last row the value is the last row's; coverage is its own obligation.
fn decide_term(rows: &[Row]) -> String {
    let Some((last, earlier)) = rows.split_last() else {
        return String::new();
    };
    earlier.iter().rev().fold(term(&last.result), |rest, row| {
        format!("(ite {} {} {rest})", condition(row), term(&row.result))
    })
}
/// That `term`, a value of `ty`, is one a program can hold: each integer in
/// it within its width and each list within its length; `None` when every
/// value of `ty` is.
pub(crate) fn fits(term: &str, ty: &Type, program: &Program) -> Option<String> {
    fits_at(term, ty, program, 0)
}
/// [`fits`], inside `depth` lists, so each list's index is a name of its own.
fn fits_at(term: &str, ty: &Type, program: &Program, depth: usize) -> Option<String> {
    let fits = |term: &str, ty: &Type, program: &Program| fits_at(term, ty, program, depth);
    let conjunction = |parts: Vec<String>| (!parts.is_empty()).then(|| all("and", parts, "true"));
    match ty {
        Type::Parameter(_) | Type::Apply(..) | Type::Runtime(_) => None,
        Type::Int(width) => Some(in_range(term, *width)),
        Type::List(element) => {
            let length = format!("(<= (seq.len {term}) {MAX_LENGTH})");
            let index = format!("element{depth}!");
            let each = fits_at(
                &format!("(seq.nth {term} {index})"),
                element,
                program,
                depth + 1,
            );
            Some(match each {
                None => length,
                Some(each) => format!(
                    "(and {length} (forall (({index} Int)) (=> {} {each})))",
                    in_bounds(term, &index)
                ),
            })
        }
        Type::Bytes => Some(format!(
            "(and (<= (seq.len {term}) {MAX_LENGTH}) (forall ((byte! Int)) (=> {} {})))",
            in_bounds(term, "byte!"),
            in_range(&format!("(seq.nth {term} byte!)"), Width::U8)
        )),
        Type::Map(..) | Type::Set(_) => Some(keyed::fits(
            term,
            ty,
            &|term, ty| fits_at(term, ty, program, depth + 1),
            depth,
        )),
        Type::Record(name) => {
            let record = program.records.iter().find(|r| r.name == *name)?;
            conjunction(
                record
                    .fields
                    .iter()
                    .filter_map(|(field, ty)| {
                        fits(&format!("({name}.{field} {term})"), ty, program)
                    })
                    .collect(),
            )
        }
        Type::Enum(name) => {
            let e = program.enums.iter().find(|e| e.name == *name)?;
            conjunction(
                e.variants
                    .iter()
                    .zip(&e.fields)
                    .filter_map(|(variant, fields)| {
                        let each = conjunction(
                            fields
                                .iter()
                                .filter_map(|(field, ty)| {
                                    fits(&format!("({name}.{variant}.{field} {term})"), ty, program)
                                })
                                .collect(),
                        )?;
                        Some(format!("(=> ((_ is {name}.{variant}) {term}) {each})"))
                    })
                    .collect(),
            )
        }
        Type::Rat | Type::Bool | Type::Text => None,
    }
}
/// What every script about `function` starts with: the types it uses, its
/// parameters within their ranges, and its `requires` assumed.
pub(crate) fn prelude(function: &Function, program: &Program, datatypes: &str) -> String {
    let mut prelude = format!("(set-option :produce-models true)\n(set-logic ALL)\n{datatypes}");
    for (name, ty) in &function.params {
        prelude += &format!("(declare-const {name} {})\n", sort(ty));
        // A spec function is defined for every input, its integers
        // mathematical: nothing is assumed of its parameters.
        if let Some(fact) = fits(name, ty, program).filter(|_| !function.spec) {
            prelude += &format!("(assert {fact})\n");
        }
    }
    // An init has no state before it, so no invariant to assume.
    let reads_state = function.machine.is_none_or(|m| m.role != Role::Init);
    for clause in function.clauses.iter().filter(|c| match c.kind {
        ClauseKind::Requires => true,
        ClauseKind::Invariant => reads_state,
        ClauseKind::Ensures | ClauseKind::Decreases | ClauseKind::Open => false,
    }) {
        prelude += &format!("(assert {})\n", term(&clause.expr));
        if clause.kind == ClauseKind::Requires {
            prelude += &reveals(&clause.expr, program);
        }
    }
    prelude
}
/// A script's ending: check, then the values of `names`, then why an
/// `unknown` was unknown. Asked last, so its error after `sat` never precedes
/// the values.
pub(crate) fn ending(names: &[String]) -> String {
    let values = if names.is_empty() {
        String::new()
    } else {
        format!("(get-value ({}))\n", names.join(" "))
    };
    format!("(check-sat)\n{values}(get-info :reason-unknown)\n")
}
/// A body's value as a term, and for a decision table the condition that some
/// row matches.
/// An init or event has no value to speak of: its `next` is read field by
/// field.
pub(crate) fn value(function: &Function) -> (String, Option<String>) {
    let transition = function.machine.is_some_and(|m| m.role != Role::Observer);
    match &function.body {
        Body::Runtime | Body::Fold(_) => {
            unreachable!("a runtime function is never a unit's function")
        }
        Body::Expr(_) if transition => (String::new(), None),
        Body::Expr(body) => (term(body), None),
        Body::Decide(rows, _) => (
            if transition {
                String::new()
            } else {
                decide_term(rows)
            },
            Some(all("or", rows.iter().map(condition).collect(), "false")),
        ),
    }
}

/// The terms of the fields of the state an init or event ends in, in order:
/// the field's value in the branch or row that runs.
fn next_terms(function: &Function) -> Vec<String> {
    let count = function.machine.map_or(0, |m| m.state);
    (0..count)
        .map(|field| match &function.body {
            Body::Runtime | Body::Fold(_) => {
                unreachable!("the parser gives a machine's member a body")
            }
            Body::Expr(body) => next_term(body, field),
            Body::Decide(rows, _) => {
                let Some((last, earlier)) = rows.split_last() else {
                    return String::new();
                };
                earlier
                    .iter()
                    .rev()
                    .fold(next_term(&last.result, field), |rest, row| {
                        format!(
                            "(ite {} {} {rest})",
                            condition(row),
                            next_term(&row.result, field)
                        )
                    })
            }
        })
        .collect()
}

fn next_term(expr: &Expr, field: usize) -> String {
    match expr {
        // Identity has already put each `let`'s value where its name was.
        Expr::Let(_, _, _, rest, _) => next_term(rest, field),
        Expr::If(c, then, otherwise) => format!(
            "(ite {} {} {})",
            term(c),
            next_term(then, field),
            next_term(otherwise, field)
        ),
        Expr::Next(values, _) => term(&values[field].1),
        _ => unreachable!("`check` ends every init and event in a `next`"),
    }
}

/// That the state an init or event ends in meets every invariant and helper
/// invariant: they hold of the fields as `next` gives them.
pub(crate) fn meets_invariants(function: &Function) -> String {
    let count = function.machine.map_or(0, |m| m.state);
    let invariants = all(
        "and",
        function
            .clauses
            .iter()
            .filter(|c| c.kind == ClauseKind::Invariant)
            .map(|c| term(&c.expr))
            .collect(),
        "true",
    );
    if count == 0 {
        return invariants;
    }
    let bindings: Vec<String> = function.params[..count]
        .iter()
        .zip(next_terms(function))
        .map(|((field, _), next)| format!("({field} {next})"))
        .collect();
    format!("(let ({}) {invariants})", bindings.join(" "))
}
/// An enum's constructors: each variant, with a selector for each field.
fn constructors(e: &Enum) -> String {
    let constructors: Vec<String> = e
        .variants
        .iter()
        .zip(&e.fields)
        .map(|(v, fields)| {
            let selectors: String = fields
                .iter()
                .map(|(field, ty)| format!(" ({}.{v}.{field} {})", e.name, sort(ty)))
                .collect();
            format!("({}.{v}{selectors})", e.name)
        })
        .collect();
    format!("({})", constructors.join(" "))
}
/// What every script about `program` declares before its parameters: its
/// enums and records, then its spec functions.
pub(crate) fn definitions(program: &Program) -> String {
    data_definitions(program) + &spec_definitions(program)
}

/// Declarations shared by ordinary queries and comparisons that abstract
/// spec calls instead of unfolding them.
pub(super) fn data_definitions(program: &Program) -> String {
    let mut declarations = String::new();
    // Parsing and formatting are deterministic but otherwise opaque to proofs.
    fn converts(e: &Expr) -> bool {
        matches!(e, Expr::Rational(n, ..) if n == "parse_rat" || n == "format_rat")
            || e.children().into_iter().any(converts)
    }
    if program.functions.iter().any(|f| {
        f.clauses.iter().any(|c| converts(&c.expr))
            || match &f.body {
                Body::Expr(e) => converts(e),
                Body::Decide(rows, _) => rows.iter().any(|row| {
                    row.condition.as_ref().is_some_and(converts) || converts(&row.result)
                }),
                _ => false,
            }
    }) {
        declarations.push_str("(declare-fun rat.parse (String) (Seq Real))\n(declare-fun rat.format (Real Int) String)\n");
    }
    // A declaration's bounds affect which substitutions a proof covers,
    // even when its instantiated fields have the same SMT sorts.
    for (name, g) in program
        .enums
        .iter()
        .map(|e| (&e.name, &e.generic))
        .chain(program.records.iter().map(|r| (&r.name, &r.generic)))
        .chain(
            program
                .functions
                .iter()
                .skip(1)
                .map(|f| (&f.name, &f.generic)),
        )
    {
        if !g.params.is_empty() {
            declarations += &format!("; {name} {}\n", crate::syntax::parameter_list(&g.params));
        }
    }
    if let Some(f) = program.functions.first() {
        for binder in &f.generic.params {
            let t = &binder.name;
            declarations += &format!("; {t} {:?}\n(declare-sort {t} 0)\n", binder.bound);
            if binder.bound == Some(crate::Bound::Ord) {
                declarations += &format!(
                    "(declare-fun {t}.< ({t} {t}) Bool)\n\
                     (assert (forall ((x {t})) (not ({t}.< x x))))\n\
                     (assert (forall ((x {t}) (y {t}) (z {t})) (=> (and ({t}.< x y) ({t}.< y z)) ({t}.< x z))))\n\
                     (assert (forall ((x {t}) (y {t})) (or (= x y) ({t}.< x y) ({t}.< y x))))\n"
                );
            }
        }
    }
    declarations
        + &keyed::sorts(program)
        + &datatypes(program)
        + &orders(program)
        + &keyed::operations(program)
}

/// The laws an `Ord` bound assumes of `<` on its parameter, the axioms
/// `declarations` writes for it, by name and as Accord writes them.
pub(crate) const ORDER_LAWS: [(&str, &str); 3] = [
    ("irreflexive", "not (x < x)"),
    ("transitive", "(x < y and y < z) implies x < z"),
    ("total", "x < y or x == y or y < x"),
];

/// The laws of a built-in type's order that Z3 alone proves, by type and
/// law: cvc5 settles none of them within its limits, so a proof that
/// assumes them of an `Ord` parameter trusts them for that type. Every other law of a built-in
/// order, and the step from fields' laws to a record's or enum's, both
/// solvers prove. The solver tests keep this list in step with the solvers'
/// answers.
pub(crate) static Z3_ONLY_ORDER_LAWS: [(Type, &str); 2] =
    [(Type::Text, "transitive"), (Type::Text, "total")];

/// That `a` comes before `b` in the built-in order, both values of `ty`.
pub(super) fn less(ty: &Type, a: &str, b: &str) -> String {
    match ty {
        Type::Parameter(binder) => format!("({}.< {a} {b})", binder.name),
        Type::Apply(..) => unreachable!("applications are resolved by the checker"),
        Type::Bool => format!("(and (not {a}) {b})"),
        Type::Rat | Type::Int(_) => format!("(< {a} {b})"),
        Type::Text => format!("(str.< {a} {b})"),
        Type::Enum(name) | Type::Record(name) => format!("({name}.< {a} {b})"),
        Type::List(_) | Type::Bytes | Type::Map(..) | Type::Set(_) | Type::Runtime(_) => {
            unreachable!("`check` orders no list, map, set or runtime value")
        }
    }
}

/// That `a`'s fields come before `b`'s: the first that differ decides.
/// Each field is its selector and its type.
fn fields_less(fields: &[(String, &Type)], a: &str, b: &str) -> String {
    fields
        .iter()
        .rev()
        .fold("false".to_string(), |rest, (selector, ty)| {
            let (x, y) = (format!("({selector} {a})"), format!("({selector} {b})"));
            let here = less(ty, &x, &y);
            if rest == "false" {
                here
            } else {
                format!("(or {here} (and (= {x} {y}) {rest}))")
            }
        })
}

/// Whether `ty`'s values have an order: they hold no list and no runtime
/// value.
fn orderable(ty: &Type, program: &Program) -> bool {
    match ty {
        Type::Parameter(b) => b.bound == Some(crate::Bound::Ord),
        Type::Apply(..) => false,
        Type::Rat | Type::Bool | Type::Int(_) | Type::Text => true,
        Type::List(_) | Type::Bytes | Type::Map(..) | Type::Set(_) | Type::Runtime(_) => false,
        Type::Record(name) => program
            .records
            .iter()
            .find(|r| r.name == *name)
            .is_some_and(|r| r.fields.iter().all(|(_, t)| orderable(t, program))),
        Type::Enum(name) => program
            .enums
            .iter()
            .find(|e| e.name == *name)
            .is_some_and(|e| {
                e.fields
                    .iter()
                    .flatten()
                    .all(|(_, t)| orderable(t, program))
            }),
    }
}

/// `<Type>.<`, the built-in order, for each enum and record whose values
/// have one, each after the types it holds. An enum's variants come in the
/// order declared, then by their fields.
fn orders(program: &Program) -> String {
    let mut done: Vec<String> = Vec::new();
    let mut out = String::new();
    let mut pending: Vec<Type> = program
        .enums
        .iter()
        .map(|e| Type::Enum(e.name.clone()))
        .chain(program.records.iter().map(|r| Type::Record(r.name.clone())))
        .filter(|t| orderable(t, program))
        .rev()
        .collect();
    while let Some(ty) = pending.pop() {
        let (Type::Enum(name) | Type::Record(name)) = &ty else {
            continue;
        };
        if done.contains(name) {
            continue;
        }
        let parts: Vec<Type> = match &ty {
            Type::Record(_) => program
                .records
                .iter()
                .filter(|r| r.name == *name)
                .flat_map(|r| r.fields.iter().map(|(_, t)| t.clone()))
                .collect(),
            _ => program
                .enums
                .iter()
                .filter(|e| e.name == *name)
                .flat_map(|e| e.fields.iter().flatten().map(|(_, t)| t.clone()))
                .collect(),
        };
        let waiting: Vec<Type> = parts
            .into_iter()
            .filter(|t| matches!(t, Type::Enum(n) | Type::Record(n) if !done.contains(n)))
            .collect();
        if !waiting.is_empty() {
            pending.push(ty);
            pending.extend(waiting);
            continue;
        }
        let body = match &ty {
            Type::Record(_) => {
                let record = program.records.iter().find(|r| r.name == *name);
                let fields: Vec<(String, &Type)> = record
                    .iter()
                    .flat_map(|r| &r.fields)
                    .map(|(field, t)| (format!("{name}.{field}"), t))
                    .collect();
                fields_less(&fields, "a", "b")
            }
            _ => {
                let Some(e) = program.enums.iter().find(|e| e.name == *name) else {
                    continue;
                };
                // The last variant is the one no test picks.
                let rank = |v: &str| {
                    let earlier = &e.variants[..e.variants.len().saturating_sub(1)];
                    earlier.iter().enumerate().rev().fold(
                        earlier.len().to_string(),
                        |rest, (index, variant)| {
                            format!("(ite ((_ is {name}.{variant}) {v}) {index} {rest})")
                        },
                    )
                };
                let (ra, rb) = (rank("a"), rank("b"));
                let same = e.variants.iter().zip(&e.fields).rev().fold(
                    "false".to_string(),
                    |rest, (variant, declared)| {
                        if declared.is_empty() {
                            return rest;
                        }
                        let fields: Vec<(String, &Type)> = declared
                            .iter()
                            .map(|(field, t)| (format!("{name}.{variant}.{field}"), t))
                            .collect();
                        format!(
                            "(ite ((_ is {name}.{variant}) a) {} {rest})",
                            fields_less(&fields, "a", "b")
                        )
                    },
                );
                if same == "false" {
                    format!("(< {ra} {rb})")
                } else {
                    format!("(or (< {ra} {rb}) (and (= {ra} {rb}) {same}))")
                }
            }
        };
        out += &format!("(define-fun {name}.< ((a {name}) (b {name})) Bool {body})\n");
        done.push(name.clone());
    }
    out
}

/// The SMT-LIB declarations of a program's enums and records. Enums without
/// fields come first, each on its own; the rest are declared together, so
/// each may hold the others whatever their order.
fn datatypes(program: &Program) -> String {
    let (plain, structured): (Vec<&Enum>, Vec<&Enum>) =
        program.enums.iter().partition(|e| !e.has_fields());
    let mut out: String = program
        .runtime_types
        .iter()
        .map(|t| {
            format!(
                "(declare-sort {} 0)\n",
                sort(&Type::Runtime(t.name.clone()))
            )
        })
        .collect();
    out += &plain
        .iter()
        .map(|e| format!("(declare-datatype {} {})\n", e.name, constructors(e)))
        .collect::<String>();
    let mut names: Vec<&str> = structured.iter().map(|e| e.name.as_str()).collect();
    let mut bodies: Vec<String> = structured.iter().map(|e| constructors(e)).collect();
    for record in &program.records {
        names.push(&record.name);
        let selectors: String = record
            .fields
            .iter()
            .map(|(field, ty)| format!(" ({}.{field} {})", record.name, sort(ty)))
            .collect();
        bodies.push(format!("(({}{selectors}))", record.name));
    }
    if !names.is_empty() {
        let sorts: Vec<String> = names.iter().map(|name| format!("({name} 0)")).collect();
        out += &format!(
            "(declare-datatypes ({}) ({}))\n",
            sorts.join(" "),
            bodies.join(" ")
        );
    }
    out
}
