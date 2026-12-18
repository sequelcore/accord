//! Names the checker makes that TypeScript can't spell: what a `fold`
//! gives, `Fed<M>`, is written `Fed$M`. No Accord name holds a `$`, so the
//! new name collides with none of the program's.

use crate::syntax::{Body, Expr, Function, Ordered, Owner, Program, Type};

/// A checked wrapper keeps its local name. Its private body keeps the
/// package qualifier wherever the writer copies it.
pub(super) fn wrapper_name(name: &str) -> String {
    super::camel(name.rsplit('.').next().unwrap_or(name))
}

/// Write `geo.Point` as `geo$Point` and `Fed<M>` as `Fed$M`.
pub(super) fn type_name(name: &str) -> String {
    match name.strip_prefix("Fed<").and_then(|n| n.strip_suffix('>')) {
        Some(machine) => format!("Fed${}", type_name(machine)),
        None => name
            .replace('.', "$")
            .replace('<', "$of$")
            .replace(", ", "$and$")
            .replace('>', "$end$"),
    }
}

/// `program` with every type the checker named as TypeScript spells it.
pub(super) fn spelled(program: &Program) -> Program {
    let mut program = program.clone();
    program
        .functions
        .retain(|f| !f.generic.abstract_definition());
    program.enums.retain(|e| !e.generic.abstract_definition());
    program.records.retain(|r| !r.generic.abstract_definition());
    for e in &mut program.enums {
        e.name = type_name(&e.name);
        e.fields.iter_mut().flatten().for_each(|(_, t)| ty(t));
    }
    for r in &mut program.records {
        r.name = type_name(&r.name);
        r.fields.iter_mut().for_each(|(_, t)| ty(t));
    }
    program.functions.iter_mut().for_each(function);
    for machine in &mut program.machines {
        machine.name = type_name(&machine.name);
        machine.state.iter_mut().for_each(|(_, t)| ty(t));
        machine
            .inits
            .iter_mut()
            .chain(&mut machine.events)
            .chain(&mut machine.observers)
            .for_each(function);
        machine
            .invariants
            .iter_mut()
            .for_each(|c| expr(&mut c.expr));
    }
    program
}

fn function(f: &mut Function) {
    f.params.iter_mut().for_each(|(_, t)| ty(t));
    ty(&mut f.ret);
    f.clauses.iter_mut().for_each(|c| expr(&mut c.expr));
    match &mut f.body {
        Body::Expr(body) => expr(body),
        Body::Decide(rows, _) => {
            for row in rows {
                row.condition.iter_mut().for_each(expr);
                expr(&mut row.result);
            }
        }
        Body::Runtime | Body::Fold(_) => {}
    }
}

fn ty(t: &mut Type) {
    match t {
        Type::Enum(name) | Type::Record(name) => *name = type_name(name),
        Type::List(element) | Type::Set(element) => ty(element),
        Type::Map(key, value) => {
            ty(key);
            ty(value);
        }
        _ => {}
    }
}

fn ordered(o: &mut Ordered) {
    ty(&mut o.ty);
    for (name, _) in &mut o.ranks {
        *name = type_name(name);
    }
}

fn expr(e: &mut Expr) {
    match e {
        Expr::Variant(owner, ..) | Expr::Construct(owner, ..) | Expr::Is(_, owner, _) => {
            *owner = type_name(owner);
        }
        Expr::Record(name, ..) => *name = type_name(name),
        Expr::Field(_, Some(Owner::Variant(owner, _) | Owner::Record(owner)), ..) => {
            *owner = type_name(owner);
        }
        Expr::List(_, Some(t), _) | Expr::Let(_, Some(t), ..) => ty(t),
        Expr::Order(_, _, _, o) => ordered(o),
        Expr::Keyed(_, _, o, _) => ordered(o),
        _ => {}
    }
    for child in e.children_mut() {
        expr(child);
    }
}
