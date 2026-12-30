//! Prove one transition of a pure byte fold against the ASCII recurrence.
//! No function, parameter or field names are part of the recognition rule.
use super::{
    Arith, Binary, Body, Code, Expr, Program, Query, Solvers, Source, Trace, Ty, Type, Width,
    proofs::Proofs,
};
use std::collections::HashSet;

pub(in crate::native) const DEPTH: usize = 3;

impl Source<'_> {
    // Inlining stops at the depth reserved by the vector guard. An integer
    // helper (e.g. a Unicode width table) is not part of this recurrence.
    // Such a call must be unreachable, even if its result is unused.
    pub(super) fn expand(
        &mut self,
        q: &mut Query,
        id: usize,
        args: Vec<String>,
        depth: usize,
    ) -> Option<String> {
        let (_, proofs) = self.inline?;
        let g = &self.p.functions[id];
        if !g.effects.is_empty() || args.len() != g.params.len() {
            return None;
        }
        let ty = q.ty(self.p, &g.ret)?;
        if depth == 0 || matches!(ty, Ty::Int(_)) {
            q.differences.push(self.trace.live.clone());
            let name = format!("dead{}", q.differences.len());
            q.parameter(self.p, &name, &ty)?;
            return Some(name);
        }
        let Body::Expr(body) = &g.body else {
            return None;
        };
        let mut child = Source {
            p: self.p,
            code: Code::Function(id),
            names: g.params.iter().map(|(n, _)| n.clone()).zip(args).collect(),
            trace: std::mem::take(&mut self.trace),
            bytes: None,
            counted: false,
            branched: false,
            inline: Some((depth - 1, proofs)),
        };
        let value = child.value(q, body, false)?;
        self.trace = child.trace;
        Some(value)
    }
}

pub(super) fn recognize(
    p: &Program,
    code: Code,
    sites: &HashSet<(usize, String)>,
    proofs: &Proofs,
    solvers: &Solvers,
) -> Option<()> {
    if !cfg!(target_endian = "little") || sites.len() != 2 {
        return None;
    }
    let f = code.of(p).0;
    let [
        (xs, Type::Bytes),
        (k, Type::Int(Width::I64)),
        (state, Type::Record(record)),
    ] = &f.params[..]
    else {
        return None;
    };
    let named = |e: &Expr, n: &str| matches!(e,Expr::Name(x,_) if x==n);
    let Body::Expr(Expr::If(test, done, next)) = &f.body else {
        return None;
    };
    let Expr::Binary(Binary::Eq, left, right) = &**test else {
        return None;
    };
    let Expr::Length(list, _) = &**right else {
        return None;
    };
    let Expr::Call(back, args, _) = &**next else {
        return None;
    };
    let [
        (_, chunk),
        (_, Expr::Arith(Arith::Add, i, one, _)),
        (_, Expr::Call(step, params, _)),
    ] = &args[..]
    else {
        return None;
    };
    let [(_, s), (_, Expr::Index(bytes, pos, _))] = &params[..] else {
        return None;
    };
    if !named(left, k)
        || !named(list, xs)
        || !named(done, state)
        || *back != f.name
        || !named(chunk, xs)
        || !named(i, k)
        || !matches!(**one, Expr::Int(1, _))
        || !named(s, state)
        || !named(bytes, xs)
        || !named(pos, k)
    {
        return None;
    }
    let r = p.records.iter().position(|r| r.name == *record)?;
    let long = Type::Int(Width::I64);
    let byte = Type::Int(Width::U8);
    let layout = [
        &long,
        &long,
        &long,
        &Type::Bool,
        &long,
        &byte,
        &byte,
        &byte,
        &byte,
        &byte,
        &Type::Bool,
        &long,
        &long,
        &long,
    ];
    if p.records[r].fields.iter().map(|(_, ty)| ty).ne(layout) {
        return None;
    }
    let id = p.functions.iter().position(|g| g.name == *step)?;
    let mut q = Query {
        script: "(set-logic QF_NIA)\n".into(),
        extended: true,
        ..Default::default()
    };
    q.parameter(p, "s", &Ty::Record(r))?;
    q.input("b", &Ty::Int(Width::U8))?;
    // The emission guard reserves 16 increments. Each iteration consumes
    // at most one in every counter and preserves phase in 0..7.
    q.script += "(assert (and (= s_4 0) (<= 0 s_12 7) (< b 128) (distinct b 9 10 12 13)
        (< s_1 9223372036854775807) (< s_2 9223372036854775807) (< s_11 9223372036854775807)))\n";
    let mut src = Source {
        p,
        code,
        names: vec![],
        trace: Trace {
            live: "true".into(),
            ..Default::default()
        },
        bytes: None,
        counted: false,
        branched: false,
        inline: Some((DEPTH, proofs)),
    };
    let result = src.expand(&mut q, id, vec!["s".into(), "b".into()], DEPTH)?;
    q.differences
        .extend(src.trace.exits.into_iter().map(|e| e.guard));
    let word = q.int("(ite (or (= b 32) (= b 11)) 0 1)".into());
    let width = q.int("(ite (<= 32 b 126) 1 0)".into());
    let words = format!("(+ s_1 (ite (= s_3 1) 0 {word}))");
    let column = format!("(+ s_11 {width})");
    let phase = format!("(ite (= (+ s_12 {width}) 8) 0 (+ s_12 {width}))");
    let expected = [
        "s_0",
        &words,
        "(+ s_2 1)",
        &word,
        "0",
        "128",
        "191",
        "0",
        "0",
        "0",
        "s_10",
        &column,
        &phase,
        "s_13",
    ];
    let actual = q.rows.get(&result)?;
    if actual.len() != expected.len() {
        return None;
    }
    for (a, b) in actual.iter().zip(expected) {
        q.differences.push(format!("(distinct {a} {b})"));
    }
    q.proved(solvers).then_some(())
}
