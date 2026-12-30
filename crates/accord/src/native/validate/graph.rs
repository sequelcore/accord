//! Symbolically execute the CFG once between cut points. Merge incoming
//! values with guarded selections instead of enumerating paths.
use super::{
    Arith, Block, Code, ENTRY, Function, Instruction, Kind, Op, Program, Query, Terminator, Trace,
    Ty, Value, Width, number, scalar,
};

fn order(f: &Function<Op>, head: Option<Block>) -> Option<Vec<Block>> {
    let mut work = vec![(ENTRY, false)];
    let mut seen = vec![false; f.blocks.len()];
    let mut out = vec![];
    while let Some((at, done)) = work.pop() {
        if done {
            out.push(at);
            continue;
        }
        if std::mem::replace(&mut seen[at.0], true) {
            continue;
        }
        work.push((at, true));
        match f.blocks[at.0].end {
            Terminator::Branch {
                then, otherwise, ..
            } => work.extend([(then, false), (otherwise, false)]),
            Terminator::Jump { target, .. }
                if target != ENTRY && (Some(target) != head || at == ENTRY) =>
            {
                work.push((target, false))
            }
            _ => {}
        }
    }
    out.reverse();
    (out.len() == f.blocks.len()).then_some(out)
}

fn define(
    q: &mut Query,
    t: &mut Trace,
    p: &Program,
    op: &Op,
    ty: &Ty,
    args: &[(Ty, String)],
    count: bool,
) -> Option<String> {
    let i64 = Ty::Int(Width::I64);
    let expr = match (op, args) {
        (Op::Constant(s), []) => {
            return match ty {
                Ty::Bool => Some(u8::from(s.parse::<bool>().ok()?).to_string()),
                Ty::Int(w) => {
                    let n = s.parse::<i128>().ok()?;
                    (s == &n.to_string() && (w.min()..=w.max()).contains(&n)).then(|| number(n))
                }
                _ => None,
            };
        }
        (Op::Not, [(Ty::Bool, a)]) if ty == &Ty::Bool => format!("(- 1 {a})"),
        (Op::And | Op::Or | Op::Implies, [(Ty::Bool, a), (Ty::Bool, b)]) if ty == &Ty::Bool => {
            match op {
                Op::And => format!("(ite (= {a} 1) {b} 0)"),
                Op::Or => format!("(ite (= {a} 1) 1 {b})"),
                _ => format!("(ite (= {a} 1) {b} 1)"),
            }
        }
        (Op::Compare(pred), [(x, a), (y, b)])
            if x == y && ty == &Ty::Bool && matches!(x, Ty::Int(_) | Ty::Bool) =>
        {
            let unsigned = matches!(x, Ty::Int(Width::U8) | Ty::Bool);
            let op = match *pred {
                "eq" => "=",
                "ne" => "distinct",
                s if s.starts_with(if unsigned { 'u' } else { 's' }) => match &s[1..] {
                    "lt" => "<",
                    "gt" => ">",
                    "le" => "<=",
                    "ge" => ">=",
                    _ => return None,
                },
                _ => return None,
            };
            format!("(ite ({op} {a} {b}) 1 0)")
        }
        (
            Op::Checked {
                origin,
                arith,
                width,
                message,
            },
            [(x, a), (y, b)],
        ) if ty == x && x == y && ty == &Ty::Int(*width) => {
            let expr = match arith {
                Arith::Add => format!("(+ {a} {b})"),
                Arith::Sub => format!("(- {a} {b})"),
                Arith::Mul => format!("(* {a} {b})"),
                Arith::Div => return None,
            };
            return Some(t.checked(q, expr, *width, message.clone(), *origin));
        }
        (
            Op::Call {
                code: Code::Function(id),
                message,
                arity,
            },
            _,
        ) => {
            let g = p.functions.get(*id)?;
            if q.ty(p, &g.ret)?.ne(ty)
                || *arity != args.len()
                || args.len() != g.params.len()
                || args
                    .iter()
                    .zip(&g.params)
                    .any(|((x, _), (_, y))| q.ty(p, y).as_ref() != Some(x))
            {
                return None;
            }
            return Some(t.call(
                *id,
                message.clone(),
                q.flatten(args.iter().map(|(_, a)| a.clone()).collect()),
            ));
        }
        (Op::Length, [(Ty::Bytes, n)]) if (count || q.extended) && ty == &i64 => {
            return Some(n.clone());
        }
        (Op::Field(i), [(Ty::Record(r), row)]) if q.extended => {
            if &scalar(&p.records.get(*r)?.fields.get(*i)?.1)? != ty {
                return None;
            }
            return q.rows.get(row)?.get(*i).cloned();
        }
        (
            Op::Index {
                message: Some(msg),
                origin,
            },
            [(Ty::Bytes, n), (Ty::Int(_), i)],
        ) if q.extended && !count && ty == &Ty::Int(Width::U8) => {
            t.require(
                q,
                &format!("(and (<= 0 {i}) (< {i} {n}))"),
                msg.clone(),
                *origin,
            );
            format!("(byte {i})")
        }
        (
            Op::Index {
                message: Some(_), ..
            },
            [(Ty::Bytes, n), (x, i)],
        ) if count && x == &i64 && ty == &Ty::Int(Width::U8) => {
            // The only modeled read is the current byte. Prove the check
            // cannot fail and the index really is the header's index.
            q.differences
                .push(format!("(and {} (not (and (= {i} k) (< k {n}))))", t.live));
            return Some("byte".into());
        }
        (Op::Next, [(x, i)]) if count && x == &i64 && ty == &i64 => {
            q.differences
                .push(format!("(and {} (not (= {i} k)))", t.live));
            format!("(+ {i} 1)")
        }
        (Op::Tally, [(x, a), (Ty::Bool, b)]) if count && x == &i64 && ty == &i64 => {
            q.differences
                .push(format!("(and {} (not (= {a} acc)))", t.live));
            format!("(+ {a} {b})")
        }
        _ => return None,
    };
    Some(q.int(expr))
}

pub(super) fn simulate(
    p: &Program,
    f: &Function<Op>,
    params: &[Ty],
    count: bool,
    q: &mut Query,
) -> Option<Trace> {
    let entry = f.blocks.first()?;
    let ty = |v: Value| &f.values[v.0].ty;
    if entry.params.iter().map(|v| ty(*v)).ne(params)
        || f.values.iter().any(|v| v.counted != (v.ty == Ty::Bytes))
    {
        return None;
    }
    let head = if count {
        let Terminator::Jump { target, .. } = entry.end else {
            return None;
        };
        if target == ENTRY {
            return None;
        }
        Some(target)
    } else {
        None
    };
    let mut terms = vec![None; f.values.len()];

    for (i, v) in entry.params.iter().enumerate() {
        terms[v.0] = Some(format!("p{i}"));
    }
    let mut incoming: Vec<Vec<(String, Vec<String>)>> = vec![vec![]; f.blocks.len()];
    let mut done = vec![false; f.blocks.len()];
    let mut trace = Trace::default();
    let order = order(f, head)?;
    for &at in &order {
        let block = &f.blocks[at.0];
        done[at.0] = true;
        trace.live = if at == ENTRY {
            if count { "base".into() } else { "true".into() }
        } else if Some(at) == head {
            let [k, acc] = block.params[..] else {
                return None;
            };
            if *ty(k) != Ty::Int(Width::I64) || ty(k) != ty(acc) {
                return None;
            }
            terms[k.0] = Some("k".into());
            terms[acc.0] = Some("acc".into());
            "(not base)".into()
        } else {
            let paths = &incoming[at.0];
            let (first, values) = paths.first()?;
            let mut live = first.clone();
            let mut merged = values.clone();
            for (guard, args) in &paths[1..] {
                live = q.guard(format!("(or {live} {guard})"));
                for (prev, next) in merged.iter_mut().zip(args) {
                    *prev = q.select(guard, next, prev)?;
                }
            }
            for (v, n) in block.params.iter().zip(merged) {
                terms[v.0] = Some(n);
            }
            live
        };
        for ins in &block.instructions {
            let Instruction::Define {
                value,
                op,
                operands,
            } = ins
            else {
                if !matches!(ins,Instruction::Release(v) if ty(*v)==&Ty::Bytes) {
                    return None;
                }
                continue;
            };
            if count
                && at == ENTRY
                && !matches!(
                    op,
                    Op::Length
                        | Op::Constant(_)
                        | Op::Not
                        | Op::And
                        | Op::Or
                        | Op::Implies
                        | Op::Compare(_)
                )
            {
                return None;
            }
            let args = operands
                .iter()
                .map(|v| Some((ty(*v).clone(), terms[v.0].clone()?)))
                .collect::<Option<Vec<_>>>()?;
            if let (Op::Record { arity }, Ty::Record(r)) = (op, ty(*value)) {
                let fields = &p.records.get(*r)?.fields;
                if *arity != fields.len()
                    || args.len() != fields.len()
                    || fields
                        .iter()
                        .zip(&args)
                        .any(|((_, t), (x, _))| scalar(t).as_ref() != Some(x))
                {
                    return None;
                }
                terms[value.0] = Some(q.row(args.into_iter().map(|(_, n)| n).collect()));
            } else {
                terms[value.0] = Some(define(q, &mut trace, p, op, ty(*value), &args, count)?);
            }
        }
        match &block.end {
            Terminator::Return(v) => {
                if ty(*v) != &f.result {
                    return None;
                }
                let values = q.flatten(vec![terms[v.0].clone()?]);
                trace.exit(Kind::Return, values);
            }
            Terminator::Stop(msg) => trace.exit(Kind::Stop(msg.clone(), 0), vec![]),
            Terminator::Branch {
                condition,
                then,
                otherwise,
            } => {
                if ty(*condition) != &Ty::Bool {
                    return None;
                }
                let cond = terms[condition.0].as_ref()?;
                for (target, bit) in [(then, 1), (otherwise, 0)] {
                    if done[target.0] || Some(*target) == head {
                        return None;
                    }
                    let guard = q.guard(format!("(and {} (= {cond} {bit}))", trace.live));
                    incoming[target.0].push((guard, vec![]));
                }
            }
            Terminator::Jump { target, args } => {
                let args = args
                    .iter()
                    .map(|v| terms[v.0].clone())
                    .collect::<Option<Vec<_>>>()?;
                if Some(*target) == head {
                    trace.exit(Kind::Count, args);
                } else if *target == ENTRY && !count {
                    trace.exit(Kind::Tail, q.flatten(args));
                } else if done[target.0] {
                    return None;
                } else {
                    incoming[target.0].push((trace.live.clone(), args));
                }
            }
            Terminator::Refused { .. } => return None,
        }
    }
    // For a branching scalar function whose only exits are returns,
    // reconstruct the result backwards. A single selection per branch
    // avoids asking the solvers to rediscover that hundreds of leaf
    // guards partition the input. Calls still have their forward guards.
    if matches!(f.result, Ty::Bool | Ty::Int(_))
        && trace.exits.iter().all(|e| e.kind == Kind::Return)
        && f.blocks
            .iter()
            .all(|b| matches!(b.end, Terminator::Branch { .. } | Terminator::Return(_)))
    {
        let mut results: Vec<Option<String>> = vec![None; f.blocks.len()];
        for at in order.into_iter().rev() {
            let result = match f.blocks[at.0].end {
                Terminator::Return(v) => terms[v.0].clone()?,
                Terminator::Branch {
                    condition,
                    then,
                    otherwise,
                } => {
                    let cond = terms[condition.0].as_ref()?;
                    let a = results[then.0].as_ref()?;
                    let b = results[otherwise.0].as_ref()?;
                    q.int(format!("(ite (= {cond} 1) {a} {b})"))
                }
                _ => return None,
            };
            results[at.0] = Some(result);
        }
        trace.exits.clear();
        trace.live = "true".into();
        trace.exit(Kind::Return, vec![results[ENTRY.0].take()?]);
    }
    Some(trace)
}
