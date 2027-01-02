//! Concrete instantiations can disprove a universal obligation. They
//! cannot establish reachability, openness or strength for every type.
use crate::{
    Inputs, Type, Width,
    identity::Unit,
    interpret, obligation,
    syntax::{Body, Expr, Traversal},
};

pub(super) struct Witness {
    pub substitution: Vec<(String, Type)>,
    pub parameters: Vec<(String, Type)>,
    pub inputs: Inputs,
}

fn replace(t: &mut Type, args: &[Type]) {
    match t {
        Type::Parameter(b) => *t = args[b.index].clone(),
        Type::List(x) | Type::Set(x) => replace(x, args),
        Type::Map(k, v) => {
            replace(k, args);
            replace(v, args);
        }
        _ => {}
    }
}

fn expression(expr: &mut Expr, args: &[Type]) {
    match expr {
        Expr::Order(_, _, _, order) => replace(&mut order.ty, args),
        Expr::Keyed(_, _, order, _) => replace(&mut order.ty, args),
        Expr::List(_, Some(t), _) | Expr::Let(_, Some(t), ..) => replace(t, args),
        _ => {}
    }
    for child in expr.children_mut() {
        expression(child, args);
    }
}

pub(super) fn search(unit: &Unit, site: usize) -> Option<Witness> {
    let int = Type::Int(Width::I64);
    for (first, rest) in [
        (int.clone(), Type::Bool),
        (int.clone(), int.clone()),
        (Type::Bool, Type::Bool),
        (Type::Text, int),
    ] {
        let args: Vec<_> = unit
            .source
            .generic
            .params
            .iter()
            .map(|b| {
                if b.index == 0 {
                    first.clone()
                } else {
                    rest.clone()
                }
            })
            .collect();
        let mut program = unit.program.clone();
        for (_, t) in program
            .enums
            .iter_mut()
            .flat_map(|e| e.fields.iter_mut().flatten())
            .chain(program.records.iter_mut().flat_map(|r| &mut r.fields))
        {
            replace(t, &args);
        }
        for f in &mut program.functions {
            f.generic.params.clear();
            for (_, t) in &mut f.params {
                replace(t, &args);
            }
            replace(&mut f.ret, &args);
            for c in &mut f.clauses {
                expression(&mut c.expr, &args);
            }
            match &mut f.body {
                Body::Expr(body) => expression(body, &args),
                Body::Decide(rows, _) => {
                    for r in rows {
                        if let Some(c) = &mut r.condition {
                            expression(c, &args);
                        }
                        expression(&mut r.result, &args);
                    }
                }
                Body::Fold(traversal) => {
                    if let Traversal::State(stepped) = &mut **traversal {
                        expression(&mut stepped.call, &args);
                        if let Some(until) = &mut stepped.until {
                            expression(until, &args);
                        }
                    }
                }
                Body::Runtime => {}
            }
        }
        // Substitution changes no expression, clause or guard, so the
        // corresponding claim has the same structural site.
        let claims = obligation::unit_obligations(&program);
        let claim = claims.iter().find(|claim| claim.site == site)?;
        if claim.polarity != obligation::Polarity::Universal {
            return None;
        }
        if let Some(inputs) = interpret::enumerate(claim, &program).found {
            let mut parameters: Vec<_> = unit
                .source
                .params
                .iter()
                .map(|(name, t)| (name.clone(), unit.instantiated(t, &args)))
                .collect();
            let item = super::fold_input(unit, claim, &inputs);
            if item.is_some() {
                parameters.extend(super::fold_item(claim).map(|(name, ty)| (name, ty.clone())));
            }
            let inputs = inputs
                .into_iter()
                .filter(|(name, _)| claim.function.params.iter().any(|(n, _)| n == name))
                .collect();
            let mut inputs = unit.inputs_at(&inputs, &claim.function.params);
            inputs.extend(item);
            let substitution = unit
                .source
                .generic
                .params
                .iter()
                .map(|b| b.name.clone())
                .zip(args)
                .collect();
            return Some(Witness {
                substitution,
                parameters,
                inputs,
            });
        }
    }
    None
}
