//! `fold`: the runtime starts a machine, applies one of its events to each
//! chunk of an input until the input ends, and gives `Fed<M>`, the state
//! reached and how the input ended. The repetition is the runtime's, so it
//! needs no `decreases`.
//!
//! Checking declares `Fed<M>` and the record `M` of the machine's state, and
//! then turns each `fold` into a call of a function the runtime provides: its
//! `requires` is the init's, and its `ensures` that the state it gives meets
//! every invariant and helper invariant. That rule is trusted, not proved:
//! it holds because the init meets them and each event keeps them, which are
//! the machine's own obligations, and because the runtime checks each
//! chunk against the event's `requires` before applying it.

use super::Types;
use super::calls::ordered;
use super::expr::Scope;
use super::type_name;
use crate::Diagnostic;
use crate::syntax::{
    Body, Clause, ClauseKind, ENDED, Enum, Expr, Fold, Function, INTERRUPTED, Machine, Op, Owner,
    Program, Record, Traversal, Type, fed, traversal_name,
};

/// The parameter of a traversal that holds the chunks: a keyword, so no
/// init's parameter has its name.
const CHUNKS: &str = "in";

/// The machine a `Fed<M>` names.
fn fed_machine(name: &str) -> Option<&str> {
    name.strip_prefix("Fed<")?.strip_suffix('>')
}

/// The machines `ty` names in a `Fed<M>`, added to `out`.
fn named(ty: &Type, out: &mut Vec<String>) {
    match ty {
        Type::Enum(name) => out.extend(fed_machine(name).map(str::to_string)),
        Type::List(element) => named(element, out),
        _ => {}
    }
}

/// The machines `expr`'s `fold`s feed, added to `out`.
fn folded(expr: &Expr, out: &mut Vec<String>) {
    if let Expr::Fold(fold) = expr {
        out.push(fold.machine.clone());
    }
    for child in expr.children() {
        folded(child, out);
    }
}

/// The expressions of `function`'s body.
fn body_exprs(function: &Function) -> Vec<&Expr> {
    match &function.body {
        Body::Runtime | Body::Fold(_) => Vec::new(),
        Body::Expr(body) => vec![body],
        Body::Decide(rows, _) => rows
            .iter()
            .flat_map(|row| row.condition.iter().chain([&row.result]))
            .collect(),
    }
}

/// Declares, for each machine a `Fed<M>` names or a `fold` feeds, the record
/// `M` of its state and the enum `Fed<M>`. A name that isn't a machine's is
/// left for the checker to reject.
pub(super) fn declare(program: &mut Program) {
    let mut wanted = Vec::new();
    let members = program.machines.iter().flat_map(Machine::members);
    for function in program.functions.iter().chain(members) {
        for (_, ty) in &function.params {
            named(ty, &mut wanted);
        }
        named(&function.ret, &mut wanted);
        for expr in body_exprs(function) {
            folded(expr, &mut wanted);
        }
    }
    for (_, ty) in program.enums.iter().flat_map(|e| e.fields.iter().flatten()) {
        named(ty, &mut wanted);
    }
    for (_, ty) in program.records.iter().flat_map(|r| &r.fields) {
        named(ty, &mut wanted);
    }
    let mut declared: Vec<String> = Vec::new();
    for name in wanted {
        if declared.contains(&name) {
            continue;
        }
        let Some(machine) = program.machines.iter().find(|m| m.name == name) else {
            continue;
        };
        let state = (String::from("state"), Type::Enum(name.clone()));
        program.records.push(Record {
            name: name.clone(),
            fields: machine.state.clone(),
            line: machine.line,
            file: machine.file,
        });
        program.enums.push(Enum {
            name: fed(&name),
            variants: vec![ENDED.to_string(), INTERRUPTED.to_string()],
            values: vec![None, None],
            fields: vec![
                vec![state.clone()],
                vec![state, (String::from("message"), Type::Text)],
            ],
            line: machine.line,
            file: machine.file,
        });
        declared.push(name);
    }
}

/// A `Fed<M>` that names no machine.
pub(super) fn unknown(name: &str, line: usize) -> Option<Diagnostic> {
    fed_machine(name).map(|machine| {
        Diagnostic::new(
            line,
            format!("`{name}` is what a `fold` over a machine gives, and there is no machine `{machine}`"),
        )
    })
}

/// The machine whose state `ty` holds outside a `Fed<M>`, if any: a
/// machine's state is a type only as a `fold` gives it.
pub(super) fn bare_state<'a>(types: Types<'a>, ty: &Type) -> Option<&'a str> {
    match ty {
        Type::Record(name) => {
            if let Some(machine) = types.machines.iter().find(|m| m.name == *name) {
                return Some(&machine.name);
            }
            let record = types.record(name)?;
            record.fields.iter().find_map(|(_, t)| bare_state(types, t))
        }
        Type::Enum(name) if fed_machine(name).is_some() => None,
        Type::Enum(name) => {
            let e = types.enumeration(name)?;
            e.fields
                .iter()
                .flatten()
                .find_map(|(_, t)| bare_state(types, t))
        }
        Type::List(element) => bare_state(types, element),
        _ => None,
    }
}

/// Whether `function`'s body holds a `fold`.
pub(super) fn holds_fold(function: &Function) -> bool {
    let mut found = Vec::new();
    for expr in body_exprs(function) {
        folded(expr, &mut found);
    }
    !found.is_empty()
}

/// Rejects a `fold` in a machine's member, a pure function of its state.
pub(super) fn check_members(machines: &[Machine]) -> Result<(), Diagnostic> {
    for member in machines.iter().flat_map(Machine::members) {
        if holds_fold(member) {
            return Err(Diagnostic::new(
                member.line,
                format!(
                    "`{}` belongs to a machine, whose members are pure functions of its state: it can't hold a `fold`",
                    member.name
                ),
            ));
        }
    }
    Ok(())
}

impl Scope<'_> {
    /// Checks a `fold`: its chunks are a runtime type's value, its init's
    /// arguments as a call's, and its event takes the chunk, a `Bytes`, as
    /// its one parameter. It gives `Fed<M>`.
    pub(super) fn fold(&self, fold: &mut Fold) -> Result<Type, Diagnostic> {
        let line = fold.site.line;
        let err = |message: String| Err(Diagnostic::new(line, message));
        if self.spec {
            return err(
                "a specification can't hold a `fold`: it feeds the runtime's input to a machine"
                    .to_string(),
            );
        }
        if self.functions.is_none() {
            return err("an example's arguments can't hold a `fold`".to_string());
        }
        let Some(machine) = self.types.machines.iter().find(|m| m.name == fold.machine) else {
            return err(format!("unknown machine `{}`", fold.machine));
        };
        let Some(init) = machine.inits.iter().find(|f| f.name == fold.init) else {
            return err(format!(
                "`{}` isn't an init of `{}`",
                fold.init, machine.name
            ));
        };
        let Some(event) = machine.events.iter().find(|f| f.name == fold.event) else {
            return err(format!(
                "`{}` isn't an event of `{}`",
                fold.event, machine.name
            ));
        };
        let source = self.infer(&mut fold.source, None)?;
        if !matches!(source, Type::Runtime(_)) {
            return err(format!(
                "a `fold` reads its chunks from a value of a runtime type, not a `{}`",
                type_name(&source)
            ));
        }
        fold.source_type = Some(source);
        if fold.chunk == "result" || self.param(&fold.chunk).is_some() {
            return err(format!("`{}` is already a name here", fold.chunk));
        }
        let start = format!("{}.{}", machine.name, init.name);
        let given = ordered(
            &start,
            &init.params,
            std::mem::take(&mut fold.init_args),
            line,
        )?;
        for ((param, ty), mut expr) in init.params.iter().zip(given) {
            self.value(
                &mut expr,
                ty,
                &format!("`{param}` needs a `{}`", type_name(ty)),
            )?;
            fold.init_args.push((Some(param.clone()), expr));
        }
        let [(param, Type::Bytes)] = event.params.as_slice() else {
            return err(format!(
                "`{}` can't take the chunks: an event a `fold` applies has one parameter, a `Bytes`",
                event.name
            ));
        };
        let given = ordered(
            &event.name,
            &event.params,
            std::mem::take(&mut fold.event_args),
            line,
        )?;
        if !matches!(given.as_slice(), [Expr::Name(name, _)] if *name == fold.chunk) {
            return err(format!(
                "`{}` takes the chunk itself: `{}({param}: {})`",
                event.name, event.name, fold.chunk
            ));
        }
        fold.event_args = vec![(Some(param.clone()), Expr::Name(fold.chunk.clone(), line))];
        Ok(Type::Enum(fed(&machine.name)))
    }
}

/// `expr`, a machine's invariant, read of the state `state`, a record `M`.
fn of_state(expr: &Expr, fields: &[(String, Type)], state: &Expr, record: &str) -> Expr {
    let mut out = expr.clone();
    fn replace(expr: &mut Expr, fields: &[(String, Type)], state: &Expr, record: &str) {
        if let Expr::Name(name, line) = expr
            && fields.iter().any(|(field, _)| field == name)
        {
            *expr = Expr::Field(
                Box::new(state.clone()),
                Some(Owner::Record(record.to_string())),
                std::mem::take(name),
                *line,
            );
            return;
        }
        for child in expr.children_mut() {
            replace(child, fields, state, record);
        }
    }
    replace(&mut out, fields, state, record);
    out
}

/// The traversal of `fold`, over a checked `machine`: a function the runtime
/// provides, of the init's parameters and the chunks.
fn traversal(name: &str, fold: &Fold, machine: &Machine) -> Function {
    let init = machine
        .inits
        .iter()
        .find(|f| f.name == fold.init)
        .expect("`check` found the init");
    let line = fold.site.line;
    let mut params = init.params[machine.state.len()..].to_vec();
    params.push((
        CHUNKS.to_string(),
        fold.source_type.clone().expect("`check` typed the chunks"),
    ));
    let fed = fed(&machine.name);
    let result = Expr::Name("result".to_string(), line);
    let invariants = machine
        .invariants
        .iter()
        .map(|c| c.expr.clone())
        .reduce(|all, next| Expr::Binary(Op::And, Box::new(all), Box::new(next)));
    let mut clauses: Vec<Clause> = init
        .clauses
        .iter()
        .filter(|c| c.kind == ClauseKind::Requires)
        .cloned()
        .collect();
    if let Some(invariants) = invariants {
        let met = |variant: &str| {
            let state = Expr::Field(
                Box::new(result.clone()),
                Some(Owner::Variant(fed.clone(), variant.to_string())),
                "state".to_string(),
                line,
            );
            of_state(&invariants, &machine.state, &state, &machine.name)
        };
        clauses.push(Clause {
            kind: ClauseKind::Ensures,
            helper: false,
            expr: Expr::If(
                Box::new(Expr::Is(
                    Box::new(result.clone()),
                    fed.clone(),
                    ENDED.to_string(),
                )),
                Box::new(met(ENDED)),
                Box::new(met(INTERRUPTED)),
            ),
            text: format!(
                "the state a `fold` over `{}` gives meets every invariant and helper invariant",
                machine.name
            ),
            line,
        });
    }
    Function {
        name: name.to_string(),
        public: false,
        spec: false,
        intent: None,
        line,
        file: machine.file,
        params,
        ret: Type::Enum(fed),
        effects: Vec::new(),
        clauses,
        body: Body::Fold(Box::new(Traversal {
            machine: machine.clone(),
            init: fold.init.clone(),
            event: fold.event.clone(),
        })),
        machine: None,
    }
}

/// Turns each `fold` in `expr` into a call of its traversal, adding the
/// traversal to `made` the first time.
fn lower_expr(expr: &mut Expr, machines: &[Machine], made: &mut Vec<Function>) {
    for child in expr.children_mut() {
        lower_expr(child, machines, made);
    }
    let Expr::Fold(fold) = expr else {
        return;
    };
    let Some(machine) = machines.iter().find(|m| m.name == fold.machine) else {
        unreachable!("`check` found the machine `{}`", fold.machine)
    };
    let source = fold
        .source_type
        .as_ref()
        .map_or_else(String::new, Type::name);
    let name = traversal_name(&source, &fold.machine, &fold.init, &fold.event);
    if !made.iter().any(|f| f.name == name) {
        made.push(traversal(&name, fold, machine));
    }
    let Expr::Fold(fold) = std::mem::replace(expr, Expr::Bool(false)) else {
        unreachable!("matched above")
    };
    let Fold {
        source,
        init_args,
        site,
        ..
    } = *fold;
    let mut args = init_args;
    args.push((Some(CHUNKS.to_string()), source));
    *expr = Expr::Call(name, args, site);
}

/// Turns every `fold` in the program's functions into a call of its
/// traversal, and adds each traversal to the program's functions.
pub(super) fn lower(program: &mut Program) {
    let mut made = Vec::new();
    for function in &mut program.functions {
        match &mut function.body {
            Body::Runtime | Body::Fold(_) => {}
            Body::Expr(body) => lower_expr(body, &program.machines, &mut made),
            Body::Decide(rows, _) => {
                for row in rows {
                    if let Some(condition) = &mut row.condition {
                        lower_expr(condition, &program.machines, &mut made);
                    }
                    lower_expr(&mut row.result, &program.machines, &mut made);
                }
            }
        }
    }
    program.functions.extend(made);
}
