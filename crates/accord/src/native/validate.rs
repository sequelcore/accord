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

mod graph;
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
}
impl Query {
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
    Stop(String),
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
) -> Result<(), String> {
    match check(p, code, f, solvers) {
        Verdict::Validated | Verdict::Unsupported => Ok(()),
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
    fn checked(&mut self, q: &mut Query, expr: String, w: Width, msg: String) -> String {
        let n = q.int(expr);
        let ok = q.guard(format!("(<= {} {n} {})", number(w.min()), w.max()));
        let before = self.live.clone();
        self.live = q.guard(format!("(and {before} (not {ok}))"));
        self.exit(Kind::Stop(msg), vec![]);
        self.live = q.guard(format!("(and {before} {ok})"));
        n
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
                scalar(ty)?;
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
                self.trace.live = if yes == then_guard && self.trace.live == else_guard {
                    before
                } else {
                    q.guard(format!("(or {yes} {})", self.trace.live))
                };
                q.int(format!("(ite (= {c} 1) {a} {b})"))
            }
            Expr::Not(x) => {
                let a = self.value(q, x, false)?;
                q.int(format!("(- 1 {a})"))
            }
            Expr::Binary(op, x, y) => {
                let a = self.value(q, x, false)?;
                let b = self.value(q, y, false)?;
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
                let w = site.width?;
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
                self.trace.checked(
                    q,
                    expr,
                    w,
                    format!("`{}` overflows `{}`", site.text, w.name()),
                )
            }
            Expr::Call(name, args, site) => {
                let id = self.p.functions.iter().position(|g| g.name == *name)?;
                let g = &self.p.functions[id];
                if g.spec || g.is_runtime() || g.params.iter().any(|(_, t)| scalar(t).is_none()) {
                    return None;
                }
                let args = args
                    .iter()
                    .map(|(_, e)| self.value(q, e, false))
                    .collect::<Option<Vec<_>>>()?;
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
                    q.input(&reply, &scalar(&g.ret)?)?;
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
    };
    let mut params = vec![];
    for (i, (name, t)) in f.params.iter().enumerate() {
        let n = format!("p{i}");
        let ty = if *t == Type::Bytes && machine.is_some() && source.bytes.is_none() {
            source.bytes = Some(n.clone());
            Ty::Bytes
        } else {
            scalar(t)?
        };
        q.input(&n, &ty)?;
        params.push(ty);
        source.names.push((name.clone(), n));
    }
    source.trace.live = if source.bytes.is_some() {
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
        let ty = scalar(&f.ret)?;
        let value = source.value(q, body, true)?;
        source.trace.exit(Kind::Return, vec![value]);
        ty
    };
    if source.bytes.is_some() != source.counted {
        return None;
    }
    Some((source.trace, params, result, source.counted))
}

pub(super) fn check(p: &Program, code: Code, f: &Function<Op>, solvers: &Solvers) -> Verdict {
    let mut q = Query {
        script: "(set-logic QF_NIA)\n".into(),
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
