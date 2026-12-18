//! Value-building forms in SMT-LIB: `for`, `sum`, `group` and `sort`.
//!
//! Each form is a constant named by what it builds, as a `count` is, and
//! only its axioms constrain it. A `for` without `where` and a `sum` are
//! defined exactly: the list element by element, and the sum through its
//! running totals. The rest state what holds of the value without defining
//! it: what a filtered list, a group or a sorted list holds and where each
//! element came from, its length, and that a sorted list is in order. A
//! solver can't count through a list without induction, so a claim that
//! needs one, such as a running total's bound, stays undecided.
//!
//! The axioms that don't define a value outright are trusted, as `count`'s
//! are: a `sum` is zero when it keeps no element and not negative when
//! every value it adds isn't.

use super::keyed::symbol;
use super::lists::{at_index, in_bounds, index_name};
use super::smt::{in_range, less, sort, term};
use crate::identity::hash;
use crate::syntax::{Body, Build, Form, Function, Range, Type, Width};

/// The constant `build` stands for, named by its form, its width, what it
/// ranges over and its filter and body. The range's kind is part of the
/// name, as it is of a `count`'s. The name it binds isn't: a `let`'s value
/// copied where more names are in scope binds another normalized name, and
/// is still the same value.
pub(crate) fn build_name(build: &Build) -> String {
    let kind = match build.range {
        Range::Elements(_) => "elements",
        Range::Indices(_) => "indices",
    };
    let width = build.site.width.map_or("", Width::name);
    let bound = |expr: &crate::syntax::Expr| renamed(&term(expr), &build.name, "b!x");
    let filter = build.filter.as_ref().map_or("true".to_string(), bound);
    let built = format!(
        "{} {width} {kind} {} {filter} {}",
        build.form.name(),
        term(build.range.list()),
        bound(&build.body)
    );
    format!("{}!{}", build.form.name(), &hash(&built)[..16])
}

/// `term` with each symbol `from` written `to`.
fn renamed(term: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(term.len());
    let mut symbol = String::new();
    let flush = |symbol: &mut String, out: &mut String| {
        out.push_str(if symbol == from { to } else { symbol });
        symbol.clear();
    };
    for c in term.chars() {
        if c == '(' || c == ')' || c.is_whitespace() {
            flush(&mut symbol, &mut out);
            out.push(c);
        } else {
            symbol.push(c);
        }
    }
    flush(&mut symbol, &mut out);
    out
}

/// `script` without the facts of any form in `functions` it doesn't read,
/// directly or through the facts of a form it does read. Every form's facts
/// constrain only its own constant, so leaving some out never proves more;
/// it keeps the solvers from searching through axioms an obligation doesn't
/// need.
pub(crate) fn relevant(script: String, functions: &[&Function]) -> String {
    let mut blocks: Vec<(String, String)> = Vec::new();
    for function in functions {
        let mut pending: Vec<&crate::syntax::Expr> =
            function.clauses.iter().map(|c| &c.expr).collect();
        match &function.body {
            Body::Expr(body) => pending.push(body),
            Body::Decide(rows, _) => {
                for row in rows {
                    pending.extend(&row.condition);
                    pending.push(&row.result);
                }
            }
            Body::Runtime | Body::Fold(_) => {}
        }
        while let Some(expr) = pending.pop() {
            if let crate::syntax::Expr::Build(build) = expr {
                let name = build_name(build);
                if !blocks.iter().any(|(n, _)| *n == name) {
                    blocks.push((name, build_facts(build)));
                }
            }
            pending.extend(expr.children());
        }
    }
    let mut rest = script.clone();
    for (_, facts) in &blocks {
        rest = rest.replacen(facts.as_str(), "", 1);
    }
    let mut kept = vec![false; blocks.len()];
    loop {
        let read = |name: &str| {
            rest.contains(name)
                || blocks
                    .iter()
                    .zip(&kept)
                    .any(|((_, facts), &kept)| kept && facts.contains(name))
        };
        let Some(index) = (0..blocks.len()).find(|&i| !kept[i] && read(&blocks[i].0)) else {
            break;
        };
        kept[index] = true;
    }
    let mut out = script;
    for ((_, facts), kept) in blocks.iter().zip(kept) {
        if !kept {
            out = out.replacen(facts.as_str(), "", 1);
        }
    }
    out
}

/// The running total a `sum` has after the first `n` elements.
fn total_at(build: &Build, n: &str) -> String {
    format!("({}.at {n})", build_name(build))
}

/// The claim that every running total of a `sum` fits `width`.
pub(crate) fn totals_fit(build: &Build, width: Width) -> String {
    let length = format!("(seq.len {})", term(build.range.list()));
    format!(
        "(forall ((b!n Int)) (=> (and (<= 0 b!n) (<= b!n {length})) {}))",
        in_range(&total_at(build, "b!n"), width)
    )
}

/// The declaration of the constant `build` stands for, and its axioms.
pub(crate) fn build_facts(build: &Build) -> String {
    let c = build_name(build);
    let list = term(build.range.list());
    let name = build.name.as_str();
    let index = index_name(name, &build.range);
    let within = |claim: &str| at_index(name, &build.range, claim);
    let every = |claim: &str| {
        format!(
            "(forall (({index} Int)) (=> {} {}))",
            in_bounds(&list, &index),
            within(claim)
        )
    };
    let some = |claim: &str| {
        format!(
            "(exists (({index} Int)) (and {} {}))",
            in_bounds(&list, &index),
            within(claim)
        )
    };
    let kept = build.filter.as_ref().map_or("true".to_string(), term);
    let body = term(&build.body);
    let (Some(element), Some(body_type)) = (&build.element, &build.body_type) else {
        unreachable!("`check` types every value-building form")
    };
    // That `claim` holds with `name` standing for each element of `seq`:
    // for a list of kept elements, that each was kept.
    let held = |seq: &str, claim: &str| {
        format!(
            "(forall ((b!j Int)) (=> {} (let (({name} (seq.nth {seq} b!j))) {claim})))",
            in_bounds(seq, "b!j")
        )
    };
    let mut facts = Vec::new();
    let declared = match build.form {
        Form::For => {
            if build.filter.is_none() {
                facts.push(format!("(= (seq.len {c}) (seq.len {list}))"));
                facts.push(every(&format!("(= (seq.nth {c} {index}) {body})")));
            } else {
                facts.extend(filtered(&c, &list, &kept, &every, &some));
                facts.push(format!(
                    "(forall ((b!j Int)) (=> {} {}))",
                    in_bounds(&c, "b!j"),
                    some(&format!("(and {kept} (= (seq.nth {c} b!j) {body}))"))
                ));
                facts.push(every(&format!(
                    "(=> {kept} (seq.contains {c} (seq.unit {body})))"
                )));
                if body == name {
                    facts.push(held(&c, &kept));
                }
                facts.push(format!(
                    "(=> {} {})",
                    every(&kept),
                    every(&format!("(= (seq.nth {c} {index}) {body})"))
                ));
            }
            format!("(declare-const {c} (Seq {}))\n", sort(body_type))
        }
        Form::Sum => {
            let at = |n: &str| total_at(build, n);
            facts.push(format!("(= {} 0)", at("0")));
            facts.push(every(&format!(
                "(= {} (+ {} (ite {kept} {body} 0)))",
                at(&format!("(+ {index} 1)")),
                at(&index)
            )));
            facts.push(format!("(= {c} {})", at(&format!("(seq.len {list})"))));
            facts.push(format!("(=> (not {}) (= {c} 0))", some(&kept)));
            facts.push(format!(
                "(=> {} (>= {c} 0))",
                every(&format!("(=> {kept} (>= {body} 0))"))
            ));
            let ty = sort(body_type);
            format!("(declare-const {c} {ty})\n(declare-fun {c}.at (Int) {ty})\n")
        }
        Form::Group => {
            let map = Type::Map(
                Box::new(body_type.clone()),
                Box::new(Type::List(Box::new(element.clone()))),
            );
            let (has, get, keys) = (
                symbol(&map, "has"),
                symbol(&map, "get"),
                symbol(&map, "keys"),
            );
            let key = sort(body_type);
            let group = format!("({get} {c} b!k)");
            facts.push(every(&format!("(=> {kept} ({has} {c} {body}))")));
            facts.push(every(&format!(
                "(=> {kept} (seq.contains ({get} {c} {body}) (seq.unit {name})))"
            )));
            facts.push(format!(
                "(forall ((b!k {key})) (=> ({has} {c} b!k) {}))",
                some(&format!("(and {kept} (= {body} b!k))"))
            ));
            facts.push(format!(
                "(forall ((b!k {key})) (=> ({has} {c} b!k) (< 0 (seq.len {group}))))"
            ));
            facts.push(format!(
                "(forall ((b!k {key}) (b!j Int)) (=> (and ({has} {c} b!k) {}) {}))",
                in_bounds(&group, "b!j"),
                some(&format!(
                    "(and {kept} (= {body} b!k) (= (seq.nth {group} b!j) {name}))"
                ))
            ));
            facts.push(format!(
                "(forall ((b!k {key})) (=> ({has} {c} b!k) {}))",
                held(&group, &format!("(and {kept} (= {body} b!k))"))
            ));
            facts.push(format!("(<= (seq.len ({keys} {c})) (seq.len {list}))"));
            format!("(declare-const {c} {})\n", sort(&map))
        }
        Form::Sort => {
            facts.extend(filtered(&c, &list, &kept, &every, &some));
            let key_at = |j: &str| format!("(let (({name} (seq.nth {c} {j}))) {body})");
            facts.push(format!(
                "(forall ((b!j Int)) (=> (and (<= 0 b!j) (< (+ b!j 1) (seq.len {c}))) (not {})))",
                less(body_type, &key_at("(+ b!j 1)"), &key_at("b!j"))
            ));
            facts.push(format!(
                "(forall ((b!j Int)) (=> {} {}))",
                in_bounds(&c, "b!j"),
                some(&format!("(and {kept} (= (seq.nth {c} b!j) {name}))"))
            ));
            facts.push(every(&format!(
                "(=> {kept} (seq.contains {c} (seq.unit {name})))"
            )));
            facts.push(held(&c, &kept));
            format!("(declare-const {c} (Seq {}))\n", sort(element))
        }
    };
    let asserted: String = facts.iter().map(|f| format!("(assert {f})\n")).collect();
    declared + &asserted
}

/// How long a list that keeps only some elements is: no longer than the
/// list, empty exactly when it keeps none, and as long exactly when it
/// keeps every one.
fn filtered(
    c: &str,
    list: &str,
    kept: &str,
    every: &dyn Fn(&str) -> String,
    some: &dyn Fn(&str) -> String,
) -> Vec<String> {
    if kept == "true" {
        return vec![format!("(= (seq.len {c}) (seq.len {list}))")];
    }
    vec![
        format!("(<= (seq.len {c}) (seq.len {list}))"),
        format!("(= (= (seq.len {c}) 0) (not {}))", some(kept)),
        format!("(= (= (seq.len {c}) (seq.len {list})) {})", every(kept)),
    ]
}
