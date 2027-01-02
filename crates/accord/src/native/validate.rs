//! One-step translation validation from checked syntax to counted flow.
//! Inputs range over the entire representation, even outside requires.
//! A tail jump ends the step with the next parameter tuple. Matching calls
//! in evaluation order lets us couple arbitrary replies, including effects:
//! a call that stops or diverges has the same prefix on both sides.
//!
//! Booleans are 0 or 1. Arithmetic uses mathematical integers and a guarded
//! stop before an out-of-range result can be observed. No expression from
//! the program is interpolated as SMT text.
use super::{
    flow::{Block, ENTRY, Function, Instruction, Terminator, Value},
    ir::{Code, Ty},
    lower::Op,
    ownership,
};
use crate::{
    Solvers,
    syntax::{Arith, Body, Expr, MAX_DEPTH, Op as Binary, Program, Quantifier, Range, Type, Width},
};
use std::collections::HashMap;

pub(super) mod fold;
mod graph;
#[cfg(test)]
mod llvm;
pub(super) mod proofs;
#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq)]
pub(super) enum Verdict {
    Validated,
    Unsupported,
    Rejected,
    Undecided(String),
}

fn scalar(t: &Type) -> Option<Ty> {
    match t {
        Type::Bool => Some(Ty::Bool),
        Type::Int(w) => Some(Ty::Int(*w)),
        _ => None,
    }
}
fn number(n: i128) -> String {
    if n < 0 {
        format!("(- {})", n.unsigned_abs())
    } else {
        n.to_string()
    }
}

#[derive(Default)]
struct Query {
    script: String,
    terms: HashMap<String, String>,
    differences: Vec<String>,
    rows: HashMap<String, Vec<String>>,
    extended: bool,
    math: bool,
}
impl Query {
    // Flat records are tuples of scalar terms. Their handles never enter SMT.
    fn row(&mut self, fields: Vec<String>) -> String {
        let name = format!("row{}", self.rows.len());
        self.rows.insert(name.clone(), fields);
        name
    }
    fn flatten(&self, args: Vec<String>) -> Vec<String> {
        args.into_iter()
            .flat_map(|a| self.rows.get(&a).cloned().unwrap_or_else(|| vec![a]))
            .collect()
    }
    fn select(&mut self, condition: &str, a: &str, b: &str) -> Option<String> {
        match (self.rows.get(a), self.rows.get(b)) {
            (None, None) => Some(self.int(format!("(ite {condition} {a} {b})"))),
            (Some(x), Some(y)) if x.len() == y.len() => {
                let pairs = x.clone().into_iter().zip(y.clone());
                let fields = pairs
                    .map(|(x, y)| self.int(format!("(ite {condition} {x} {y})")))
                    .collect();
                Some(self.row(fields))
            }
            _ => None,
        }
    }
    fn ty(&self, p: &Program, t: &Type) -> Option<Ty> {
        if self.extended
            && let Type::Record(name) = t
        {
            let r = p.records.iter().position(|r| r.name == *name)?;
            let fields = &p.records[r].fields;
            return (!fields.is_empty() && fields.iter().all(|(_, t)| scalar(t).is_some()))
                .then_some(Ty::Record(r));
        }
        scalar(t)
    }
    fn parameter(&mut self, p: &Program, name: &str, ty: &Ty) -> Option<()> {
        if let Ty::Record(r) = ty {
            let mut fields = vec![];
            for (i, (_, t)) in p.records.get(*r)?.fields.iter().enumerate() {
                let n = format!("{name}_{i}");
                self.input(&n, &scalar(t)?)?;
                fields.push(n);
            }
            self.rows.insert(name.to_owned(), fields);
            Some(())
        } else {
            self.input(name, ty)
        }
    }
    fn input(&mut self, name: &str, ty: &Ty) -> Option<()> {
        let (lo, hi) = match ty {
            Ty::Bool => (0, 1),
            Ty::Int(w) => (w.min(), w.max()),
            Ty::Bytes => (0, u32::MAX as i128),
            _ => return None,
        };
        self.script += &format!(
            "(declare-const {name} Int)\n(assert (<= {} {name} {hi}))\n",
            number(lo)
        );
        Some(())
    }
    // Name shared subexpressions so that consecutive diamonds don't
    // duplicate their entire prefixes in the query.
    fn bind(&mut self, expr: String, sort: &str) -> String {
        if let Some(name) = self.terms.get(&expr) {
            return name.clone();
        }
        let n = format!("v{}", self.terms.len());
        self.script += &format!("(define-fun {n} () {sort} {expr})\n");
        self.terms.insert(expr, n.clone());
        n
    }
    fn int(&mut self, expr: String) -> String {
        self.bind(expr, "Int")
    }
    fn guard(&mut self, expr: String) -> String {
        self.bind(expr, "Bool")
    }
    fn compare(&mut self, a: &Trace, b: &Trace) -> Option<()> {
        // Static call order is conservative for mutually exclusive calls.
        // Each matched pair receives the same fresh, unconstrained reply.
        if a.calls.len() != b.calls.len() {
            return None;
        }
        for (x, y) in a.calls.iter().zip(&b.calls) {
            if x.kind != y.kind {
                return None;
            }
            self.differences
                .push(format!("(distinct {} {})", x.guard, y.guard));
            self.payload(x, y)?;
        }
        // Compare one symbolic outcome per side. Tag 0 means no exit,
        // and is an error even if both sides lack an exit. Guards on a
        // trace are disjoint by construction. Zero-pad shorter tuples,
        // distinguishing their arities in the tag.
        let mut tags = HashMap::new();
        let mut arity = 0;
        for e in a.exits.iter().chain(&b.exits) {
            let next = tags.len() + 1;
            tags.entry((&e.kind, e.args.len())).or_insert(next);
            arity = arity.max(e.args.len());
        }
        let mut outcome = |trace: &Trace| {
            let mut tag = "0".to_owned();
            let mut values = vec!["0".to_owned(); arity];
            for e in trace.exits.iter().rev() {
                let id = tags[&(&e.kind, e.args.len())];
                tag = self.int(format!("(ite {} {id} {tag})", e.guard));
                for (i, val) in values.iter_mut().enumerate() {
                    let arg = e.args.get(i).map_or("0", String::as_str);
                    *val = self.int(format!("(ite {} {arg} {val})", e.guard));
                }
            }
            (tag, values)
        };
        let (left, xs) = outcome(a);
        let (right, ys) = outcome(b);
        self.differences
            .push(format!("(or (= {left} 0) (distinct {left} {right}))"));
        for (x, y) in xs.iter().zip(ys) {
            self.differences.push(format!("(distinct {x} {y})"));
        }
        Some(())
    }
    fn payload(&mut self, x: &Event, y: &Event) -> Option<()> {
        if x.args.len() != y.args.len() {
            return None;
        }
        for (a, b) in x.args.iter().zip(&y.args) {
            self.differences
                .push(format!("(and {} {} (distinct {a} {b}))", x.guard, y.guard));
        }
        Some(())
    }
}

#[derive(PartialEq, Eq, Hash)]
enum Kind {
    Return,
    Stop(String, usize),
    Tail,
    Count,
    Call(usize, String),
}

/// Unmodeled source stays on the ordinary checked backend. A failed
/// simulation of modeled source must stop emission. Only Validated can
/// ever authorize an optimization.
pub(super) fn gate(
    p: &Program,
    code: Code,
    f: &Function<Op>,
    solvers: &Solvers,
) -> Result<bool, String> {
    match check(p, code, f, solvers) {
        Verdict::Validated => Ok(true),
        Verdict::Unsupported => Ok(false),
        Verdict::Rejected => panic!(
            "compiler fault: {}: lowered flow fails translation validation; this is a bug in Accord, please report it",
            f.name
        ),
        Verdict::Undecided(reason) => Err(format!(
            "translation validation for `{}` was undecided ({reason})",
            f.name
        )),
    }
}
struct Event {
    guard: String,
    kind: Kind,
    args: Vec<String>,
}
#[derive(Default)]
struct Trace {
    live: String,
    calls: Vec<Event>,
    exits: Vec<Event>,
}
impl Trace {
    fn exit(&mut self, kind: Kind, args: Vec<String>) {
        self.exits.push(Event {
            guard: self.live.clone(),
            kind,
            args,
        });
    }
    fn checked(
        &mut self,
        q: &mut Query,
        expr: String,
        w: Width,
        msg: String,
        origin: usize,
    ) -> String {
        let n = q.int(expr);
        let ok = q.guard(format!("(<= {} {n} {})", number(w.min()), w.max()));
        self.require(q, &ok, msg, origin);
        n
    }
    fn require(&mut self, q: &mut Query, ok: &str, msg: String, origin: usize) {
        let before = self.live.clone();
        self.live = q.guard(format!("(and {before} (not {ok}))"));
        self.exit(Kind::Stop(msg, origin), vec![]);
        self.live = q.guard(format!("(and {before} {ok})"));
    }
    fn call(&mut self, id: usize, msg: String, args: Vec<String>) -> String {
        let reply = format!("reply{}", self.calls.len());
        self.calls.push(Event {
            guard: self.live.clone(),
            kind: Kind::Call(id, msg),
            args,
        });
        reply
    }
}

struct Source<'a> {
    p: &'a Program,
    code: Code,
    names: Vec<(String, String)>,
    trace: Trace,
    bytes: Option<String>,
    counted: bool,
    branched: bool,
    inline: Option<(usize, &'a proofs::Proofs)>,
}

impl Source<'_> {
    fn value(&mut self, q: &mut Query, e: &Expr, tail: bool) -> Option<String> {
        let value = match e {
            Expr::Int(n, _) => number(*n),
            Expr::Bool(b) => u8::from(*b).to_string(),
            Expr::Name(n, _) => self
                .names
                .iter()
                .rev()
                .find(|(name, _)| name == n)?
                .1
                .clone(),
            Expr::Let(n, Some(ty), v, rest, _) => {
                q.ty(self.p, ty)?;
                let val = self.value(q, v, false)?;
                self.names.push((n.clone(), val));
                let r = self.value(q, rest, tail)?;
                self.names.pop();
                r
            }
            Expr::If(c, t, f) => {
                self.branched = true;
                let c = self.value(q, c, false)?;
                let before = self.trace.live.clone();
                self.trace.live = q.guard(format!("(and {before} (= {c} 1))"));
                let then_guard = self.trace.live.clone();
                let a = self.value(q, t, tail)?;
                let yes = self.trace.live.clone();
                self.trace.live = q.guard(format!("(and {before} (= {c} 0))"));
                let else_guard = self.trace.live.clone();
                let b = self.value(q, f, tail)?;
                let other = self.trace.live.clone();
                self.trace.live = if yes == then_guard && self.trace.live == else_guard {
                    before
                } else {
                    q.guard(format!("(or {yes} {})", self.trace.live))
                };
                if tail && (q.rows.contains_key(&a) || q.rows.contains_key(&b)) {
                    self.trace.live = yes;
                    self.trace.exit(Kind::Return, q.flatten(vec![a]));
                    self.trace.live = other;
                    self.trace.exit(Kind::Return, q.flatten(vec![b]));
                    self.trace.live = "false".into();
                    "0".into()
                } else {
                    q.select(&format!("(= {c} 1)"), &a, &b)?
                }
            }
            Expr::Not(x) => {
                let a = self.value(q, x, false)?;
                q.int(format!("(- 1 {a})"))
            }
            Expr::Binary(op, x, y) => {
                let a = self.value(q, x, false)?;
                let b = self.value(q, y, false)?;
                if q.rows.contains_key(&a) || q.rows.contains_key(&b) {
                    return None;
                }
                let op = match op {
                    Binary::And => format!("(and (= {a} 1) (= {b} 1))"),
                    Binary::Or => format!("(or (= {a} 1) (= {b} 1))"),
                    Binary::Implies => format!("(=> (= {a} 1) (= {b} 1))"),
                    Binary::Eq => format!("(= {a} {b})"),
                    Binary::Ne => format!("(distinct {a} {b})"),
                    Binary::Lt => format!("(< {a} {b})"),
                    Binary::Le => format!("(<= {a} {b})"),
                    Binary::Gt => format!("(> {a} {b})"),
                    Binary::Ge => format!("(>= {a} {b})"),
                    Binary::In => return None,
                };
                q.int(format!("(ite {op} 1 0)"))
            }
            Expr::Arith(_, _, _, site) | Expr::Neg(_, site) => {
                let expr = match e {
                    Expr::Arith(op, x, y, _) => {
                        let a = self.value(q, x, false)?;
                        let b = self.value(q, y, false)?;
                        let symbol = match op {
                            Arith::Add => "+",
                            Arith::Sub => "-",
                            Arith::Mul => "*",
                            Arith::Div => return None,
                        };
                        format!("({symbol} {a} {b})")
                    }
                    Expr::Neg(x, _) => format!("(- {})", self.value(q, x, false)?),
                    _ => return None,
                };
                if q.math {
                    return Some(q.int(expr));
                }
                let w = site.width?;
                let msg = format!("`{}` overflows `{}`", site.text, w.name());
                if let Some((_, proofs)) = self.inline
                    && !proofs
                        .sites
                        .get(&self.code.of(self.p).0.name)
                        .is_some_and(|s| s.contains_key(&(site.origin, msg.clone())))
                {
                    q.differences.push(self.trace.live.clone());
                }
                self.trace.checked(q, expr, w, msg, site.origin)
            }
            Expr::Field(x, Some(crate::syntax::Owner::Record(name)), field, _) if q.extended => {
                let r = self.p.records.iter().find(|r| r.name == *name)?;
                let i = r.fields.iter().position(|(n, _)| n == field)?;
                let x = self.value(q, x, false)?;
                q.rows.get(&x)?.get(i)?.clone()
            }
            Expr::Record(name, fields, _) if q.extended => {
                let r = self.p.records.iter().find(|r| r.name == *name)?;
                if r.fields
                    .iter()
                    .map(|(n, _)| n)
                    .ne(fields.iter().map(|(n, _)| n))
                {
                    return None;
                }
                let xs = fields
                    .iter()
                    .map(|(_, e)| self.value(q, e, false))
                    .collect::<Option<_>>()?;
                q.row(xs)
            }
            Expr::Index(xs, i, site) if q.extended && !q.math => {
                let n = self.value(q, xs, false)?;
                if Some(&n) != self.bytes.as_ref() {
                    return None;
                }
                let k = self.value(q, i, false)?;
                self.trace.require(
                    q,
                    &format!("(and (<= 0 {k}) (< {k} {n}))"),
                    format!("`{}` is out of range", site.text),
                    site.origin,
                );
                q.int(format!("(byte {k})"))
            }
            Expr::Call(name, args, site) if !q.math => {
                let id = self.p.functions.iter().position(|g| g.name == *name)?;
                let g = &self.p.functions[id];
                if g.spec
                    || g.is_runtime()
                    || g.params.iter().any(|(_, t)| {
                        q.ty(self.p, t).is_none()
                            && !(tail && self.code == Code::Function(id) && *t == Type::Bytes)
                    })
                {
                    return None;
                }
                let args = args
                    .iter()
                    .map(|(_, e)| self.value(q, e, false))
                    .collect::<Option<Vec<_>>>()?;
                if let Some((depth, _)) = self.inline {
                    return self.expand(q, id, args, depth);
                }
                let args = q.flatten(args);
                if tail && self.code == Code::Function(id) {
                    self.trace.exit(Kind::Tail, args);
                    self.trace.live = "false".into();
                    "0".into()
                } else {
                    let msg = format!(
                        "`{}` runs more than {MAX_DEPTH} calls inside one another",
                        site.text
                    );
                    let reply = self.trace.call(id, msg, args);
                    q.parameter(self.p, &reply, &q.ty(self.p, &g.ret)?)?;
                    reply
                }
            }
            Expr::Length(x, _) if matches!(**x, Expr::Name(..)) => {
                let n = self.value(q, x, false)?;
                (Some(&n) == self.bytes.as_ref()).then_some(n)?
            }
            Expr::Quantified(Quantifier::Count, k, Range::Indices(xs), predicate, _) => {
                // A single unconditional count over the sole byte input.
                // Cut at its header. Base and step share the same obligation
                // with disjoint phases and arbitrary valid prefix lengths.
                if self.counted
                    || self.branched
                    || self.trace.live != "base"
                    || !self.trace.calls.is_empty()
                {
                    return None;
                }
                let Expr::Binary(Binary::Eq, index, literal) = &**predicate else {
                    return None;
                };
                let Expr::Index(list, pos, _) = &**index else {
                    return None;
                };
                let Expr::Int(byte, _) = **literal else {
                    return None;
                };
                if !matches!(&**pos,Expr::Name(n,_) if n==k)
                    || !matches!(**list, Expr::Name(..))
                    || !matches!(**xs, Expr::Name(..))
                {
                    return None;
                }
                let n = self.value(q, xs, false)?;
                if self.bytes.as_ref() != Some(&n) || self.value(q, list, false)? != n {
                    return None;
                }
                self.counted = true;
                q.script += &format!(
                    "(declare-const k Int)\n(declare-const acc Int)\n(assert (<= 0 acc k {n}))\n"
                );
                q.input("byte", &Ty::Int(Width::U8))?;
                self.trace.exit(Kind::Count, vec!["0".into(), "0".into()]);
                self.trace.live = format!("(and (not base) (< k {n}))");
                self.trace.exit(
                    Kind::Count,
                    vec![
                        "(+ k 1)".into(),
                        format!("(ite (= byte {byte}) (+ acc 1) acc)"),
                    ],
                );
                self.trace.live = format!("(and (not base) (= k {n}))");
                "acc".into()
            }
            _ => return None,
        };
        Some(value)
    }
}

fn source(p: &Program, code: Code, q: &mut Query) -> Option<(Trace, Vec<Ty>, Ty, bool)> {
    let (f, machine) = code.of(p);
    let Body::Expr(body) = &f.body else {
        return None;
    };
    if f.spec || crate::check::owns_files(f) {
        return None;
    }
    let mut source = Source {
        p,
        code,
        names: vec![],
        trace: Trace::default(),
        bytes: None,
        counted: false,
        branched: false,
        inline: None,
    };
    let mut params = vec![];
    for (i, (name, t)) in f.params.iter().enumerate() {
        let n = format!("p{i}");
        let ty = if *t == Type::Bytes && (machine.is_some() || q.extended) && source.bytes.is_none()
        {
            source.bytes = Some(n.clone());
            Ty::Bytes
        } else {
            q.ty(p, t)?
        };
        q.parameter(p, &n, &ty)?;
        params.push(ty);
        source.names.push((name.clone(), n));
    }
    if source.bytes.is_some() && machine.is_none() {
        q.script += "(declare-fun byte (Int) Int)\n";
    }
    source.trace.live = if source.bytes.is_some() && machine.is_some() {
        q.script += "(declare-const base Bool)\n";
        "base".into()
    } else {
        "true".into()
    };
    let result = if let (Some(m), Expr::Next(fields, _)) = (machine, body) {
        let state = &p.machines[m];
        let record = p
            .records
            .iter()
            .position(|r| r.name == state.name && r.fields == state.state)?;
        if state.state.iter().any(|(_, ty)| scalar(ty).is_none()) {
            return None;
        }
        let values = fields
            .iter()
            .map(|(_, e)| source.value(q, e, false))
            .collect::<Option<Vec<_>>>()?;
        source.trace.exit(Kind::Return, values);
        Ty::Record(record)
    } else {
        let ty = q.ty(p, &f.ret)?;
        let value = source.value(q, body, true)?;
        source.trace.exit(Kind::Return, q.flatten(vec![value]));
        ty
    };
    if machine.is_some() && source.bytes.is_some() != source.counted {
        return None;
    }
    Some((source.trace, params, result, source.counted))
}

pub(super) fn check(p: &Program, code: Code, f: &Function<Op>, solvers: &Solvers) -> Verdict {
    let mut q = Query {
        script: "(set-logic QF_UFNIA)\n".into(),
        extended: matches!(code, Code::Function(_)),
        ..Default::default()
    };
    let Some((expected, params, result, count)) = source(p, code, &mut q) else {
        return Verdict::Unsupported;
    };
    if f.name != code.of(p).0.name || f.result != result || ownership::verify(f).is_err() {
        return Verdict::Rejected;
    }
    let Some(actual) = graph::simulate(p, f, &params, count, &mut q) else {
        return Verdict::Rejected;
    };
    if q.compare(&expected, &actual).is_none() {
        return Verdict::Rejected;
    }
    q.script += &format!("(assert (or {}))\n(check-sat)\n", q.differences.join(" "));
    match solvers.validates_translation(&q.script) {
        Ok(true) => Verdict::Validated,
        Ok(false) => Verdict::Rejected,
        Err(reason) => Verdict::Undecided(reason),
    }
}
