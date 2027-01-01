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
//!
//! A `fold` that threads a state `r` through a function, the step, gives
//! `Fed<R>`, where `R` is the record the step gives. Its traversal's
//! `requires` is the step's `requires` that don't read the item, of the
//! first state, and its trusted `ensures` that they hold of the last. Those
//! clauses become an `ensures` of the step too, read of its result, so the
//! step's own obligations prove that each step gives them back; the runtime
//! checks the others of each item before the step. The item is a `Text` of an
//! `Items`, or a chunk, a `Bytes`, of a `Chunks`.

use super::Types;
use super::calls::ordered;
use super::expr::Scope;
use super::type_name;
use crate::Diagnostic;
use crate::syntax::{
    Body, CHUNKS_TYPE, Clause, ClauseKind, ENDED, Enum, Expr, Fed, Feed, Fold, Function,
    INTERRUPTED, ITEM, ITEMS, ITEMS_TYPE, Machine, Op, Owner, Program, Record, STATE, Start,
    Stepped, Traversal, Type, fed, stepped_name, traversal_name,
};

/// The parameter of a traversal that holds the chunks: a keyword, so no
/// init's parameter has its name.
const CHUNKS: &str = ITEMS;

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

/// What `expr`'s `fold`s give a `Fed` of, added to `out`: the machine each
/// feeds, or the name of the type the step of each that threads a state
/// gives, as `functions` declare it.
fn folded(expr: &Expr, functions: &[Function], out: &mut Vec<String>) {
    if let Expr::Fold(fold) = expr {
        match &fold.start {
            Start::Machine { machine, .. } => out.push(machine.clone()),
            Start::State { step, .. } => {
                if let Some(Type::Enum(name) | Type::Record(name)) =
                    functions.iter().find(|f| f.name == *step).map(|f| &f.ret)
                {
                    out.push(name.clone());
                }
            }
        }
    }
    for child in expr.children() {
        folded(child, functions, out);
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

/// The functions `function`'s `fold`s pass each item to, before they are
/// lowered.
pub(super) fn steps(function: &Function) -> Vec<String> {
    fn find(expr: &Expr, out: &mut Vec<String>) {
        if let Expr::Fold(fold) = expr
            && let Start::State { step, .. } = &fold.start
        {
            out.push(step.clone());
        }
        for child in expr.children() {
            find(child, out);
        }
    }
    let mut out = Vec::new();
    for expr in body_exprs(function) {
        find(expr, &mut out);
    }
    out
}

/// Declares, for each machine a `Fed<M>` names or a `fold` feeds, the record
/// `M` of its state and the enum `Fed<M>`; for each record, the enum
/// `Fed<R>`. A name that is neither is left for the checker to reject.
pub(super) fn declare(program: &mut Program) {
    let mut wanted = Vec::new();
    let members = program.machines.iter().flat_map(Machine::members);
    for function in program.functions.iter().chain(members) {
        for (_, ty) in &function.params {
            named(ty, &mut wanted);
        }
        named(&function.ret, &mut wanted);
        for expr in body_exprs(function) {
            folded(expr, &program.functions, &mut wanted);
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
        let state = (String::from("state"), Type::Enum(name.clone()));
        let Some(machine) = program.machines.iter().find(|m| m.name == name) else {
            if let Some(record) = program.records.iter().find(|r| r.name == name) {
                let (line, file, public) = (record.line, record.file, record.public);
                program.enums.push(Enum {
                    generic: Default::default(),
                    name: fed(&name),
                    public,
                    variants: vec![ENDED.to_string(), INTERRUPTED.to_string()],
                    values: vec![None, None],
                    fields: vec![
                        vec![state.clone()],
                        vec![state, (String::from("message"), Type::Text)],
                    ],
                    line,
                    file,
                });
                declared.push(name);
            }
            continue;
        };
        program.records.push(Record {
            generic: Default::default(),
            name: name.clone(),
            public: machine.public,
            fields: machine.state.clone(),
            line: machine.line,
            file: machine.file,
        });
        program.enums.push(Enum {
            generic: Default::default(),
            name: fed(&name),
            public: machine.public,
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
            format!(
                "`{name}` is what a `fold` gives, and there is no machine or record `{machine}`"
            ),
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

fn any_fold(function: &Function, test: &impl Fn(&Fold) -> bool) -> bool {
    fn holds(expr: &Expr, test: &impl Fn(&Fold) -> bool) -> bool {
        matches!(expr, Expr::Fold(fold) if test(fold))
            || expr.children().into_iter().any(|child| holds(child, test))
    }
    body_exprs(function)
        .into_iter()
        .any(|expr| holds(expr, test))
}

/// Whether `function`'s body holds a `fold`.
pub(super) fn holds_fold(function: &Function) -> bool {
    any_fold(function, &|_| true)
}

/// Whether a `fold` in `function` uses the function itself as its step.
pub(super) fn is_own_step(function: &Function) -> bool {
    any_fold(
        function,
        &|fold| matches!(&fold.start, Start::State { step, .. } if *step == function.name),
    )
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
        let source = self.infer(&mut fold.source, None)?;
        if !matches!(source, Type::Runtime(_)) {
            return err(format!(
                "a `fold` reads its items from a value of a runtime type, not a `{}`",
                type_name(&source)
            ));
        }
        fold.source_type = Some(source.clone());
        if fold.chunk == "result" || self.param(&fold.chunk).is_some() {
            return err(format!("`{}` is already a name here", fold.chunk));
        }
        let chunk = fold.chunk.clone();
        match &mut fold.start {
            Start::Machine {
                machine,
                init,
                init_args,
                event,
                event_args,
            } => {
                if source != Type::Runtime(CHUNKS_TYPE.to_string()) {
                    return err(format!(
                        "a `fold` that feeds a machine reads `{CHUNKS_TYPE}`, not a `{}`",
                        type_name(&source)
                    ));
                }
                self.feed(machine, init, init_args, event, event_args, &chunk, line)
            }
            Start::State {
                name,
                first,
                step,
                step_args,
                until,
                ..
            } => {
                let read = match &source {
                    Type::Runtime(name) if name == ITEMS_TYPE => ("item", Type::Text),
                    Type::Runtime(name) if name == CHUNKS_TYPE => ("chunk", Type::Bytes),
                    _ => {
                        return err(format!(
                            "a `fold` that threads a state reads `{ITEMS_TYPE}` or `{CHUNKS_TYPE}`, not a `{}`",
                            type_name(&source)
                        ));
                    }
                };
                let bound = (chunk.as_str(), read.0, &read.1);
                self.stepped(name, first, step, step_args, until.as_mut(), bound, line)
            }
        }
    }

    /// Checks a `fold` over a machine: its init's arguments as a call's,
    /// and its event takes the chunk, a `Bytes`, as its one parameter.
    #[expect(
        clippy::too_many_arguments,
        reason = "one parameter per part of the `fold` it checks"
    )]
    fn feed(
        &self,
        machine: &str,
        init: &str,
        init_args: &mut Vec<(Option<String>, Expr)>,
        event: &str,
        event_args: &mut Vec<(Option<String>, Expr)>,
        chunk: &str,
        line: usize,
    ) -> Result<Type, Diagnostic> {
        let err = |message: String| Err(Diagnostic::new(line, message));
        let Some(machine) = self.types.machines.iter().find(|m| m.name == machine) else {
            return err(format!("unknown machine `{machine}`"));
        };
        let Some(init) = machine.inits.iter().find(|f| f.name == init) else {
            return err(format!("`{init}` isn't an init of `{}`", machine.name));
        };
        let Some(event) = machine.events.iter().find(|f| f.name == event) else {
            return err(format!("`{event}` isn't an event of `{}`", machine.name));
        };
        let start = format!("{}.{}", machine.name, init.name);
        let given = ordered(&start, &init.params, std::mem::take(init_args), line)?;
        for ((param, ty), mut expr) in init.params.iter().zip(given) {
            self.value(
                &mut expr,
                ty,
                &format!("`{param}` needs a `{}`", type_name(ty)),
            )?;
            init_args.push((Some(param.clone()), expr));
        }
        let [(param, Type::Bytes)] = event.params.as_slice() else {
            return err(format!(
                "`{}` can't take the chunks: an event a `fold` applies has one parameter, a `Bytes`",
                event.name
            ));
        };
        let given = ordered(&event.name, &event.params, std::mem::take(event_args), line)?;
        if !matches!(given.as_slice(), [Expr::Name(name, _)] if name == chunk) {
            return err(format!(
                "`{}` takes the chunk itself: `{}({param}: {chunk})`",
                event.name, event.name
            ));
        }
        *event_args = vec![(Some(param.clone()), Expr::Name(chunk.to_string(), line))];
        Ok(Type::Enum(fed(&machine.name)))
    }

    /// Checks a `fold` that threads the state `name` through `step`: the
    /// step takes the state, which `first` starts, and what the `fold` reads,
    /// named `item`, a `noun` of type `read`, each as itself, and its other
    /// arguments are of the scope around the
    /// `fold`; it gives the state again, a record. `until` reads the state
    /// alone. It gives `Fed<R>`.
    #[expect(
        clippy::too_many_arguments,
        reason = "one parameter per part of the `fold` it checks"
    )]
    fn stepped(
        &self,
        name: &str,
        first: &mut Expr,
        step: &str,
        step_args: &mut Vec<(Option<String>, Expr)>,
        until: Option<&mut Expr>,
        (item, noun, read): (&str, &str, &Type),
        line: usize,
    ) -> Result<Type, Diagnostic> {
        let err = |message: String| Err(Diagnostic::new(line, message));
        if name == "result" || self.param(name).is_some() || name == item {
            return err(format!("`{name}` is already a name here"));
        }
        let functions = self.functions.unwrap_or_default();
        let Some(callee) = functions.iter().find(|f| f.name == step) else {
            return err(format!("unknown function `{step}`"));
        };
        if callee.spec || !callee.state.is_empty() {
            return err(format!(
                "`{step}` can't be a `fold`'s step: a step is a function that runs"
            ));
        }
        let Type::Record(record) = &callee.ret else {
            return err(format!(
                "`{step}` can't be a `fold`'s step: it gives a `{}`, and a step gives a record, the state",
                type_name(&callee.ret)
            ));
        };
        self.value(
            first,
            &callee.ret,
            &format!("`{name}` starts as a `{record}`, which `{step}` gives"),
        )?;
        let given = ordered(step, &callee.params, std::mem::take(step_args), line)?;
        let (mut state, mut taken) = (None, None);
        for ((param, ty), mut expr) in callee.params.iter().zip(given) {
            if matches!(&expr, Expr::Name(n, _) if n == name) {
                if *ty != callee.ret || state.replace(param).is_some() {
                    return err(format!(
                        "`{step}` takes the state `{name}` once, as a parameter of its result's type, `{record}`"
                    ));
                }
            } else if matches!(&expr, Expr::Name(n, _) if n == item) {
                if ty != read || taken.replace(param).is_some() {
                    return err(format!(
                        "`{step}` takes the {noun} `{item}` once, as a `{}` parameter",
                        type_name(read)
                    ));
                }
            } else if mentions(&expr, name) || mentions(&expr, item) {
                return err(format!(
                    "`{step}`'s `{param}` is computed once, before the first {noun}: it can't read `{name}` or `{item}`, which `{step}` takes as they are"
                ));
            } else {
                self.value(
                    &mut expr,
                    ty,
                    &format!("`{param}` needs a `{}`", type_name(ty)),
                )?;
            }
            step_args.push((Some(param.clone()), expr));
        }
        if state.is_none() || taken.is_none() {
            return err(format!(
                "`{step}` takes the state and the {noun} themselves: `{step}(…: {name}, …: {item})`"
            ));
        }
        if let Some(until) = until {
            let params = [(name.to_string(), callee.ret.clone())];
            let scope = Scope {
                params: &params,
                ..*self
            };
            scope.condition(until)?;
            if scope.effectful(until) {
                return err("`until` only reads the state: it can't touch the world".to_string());
            }
        }
        Ok(Type::Enum(fed(record)))
    }
}

/// Whether `expr` reads the name `name`: a field `name.field` is a variant
/// until the checker resolves it.
fn mentions(expr: &Expr, name: &str) -> bool {
    matches!(expr, Expr::Name(n, _) | Expr::Variant(n, ..) if n == name)
        || expr.children().into_iter().any(|c| mentions(c, name))
}

/// `expr` with each `name` it reads replaced by `with`.
fn substituted(expr: &Expr, name: &str, with: &Expr) -> Expr {
    let mut out = expr.clone();
    fn replace(expr: &mut Expr, name: &str, with: &Expr) {
        if matches!(expr, Expr::Name(n, _) if n == name) {
            *expr = with.clone();
            return;
        }
        for child in expr.children_mut() {
            replace(child, name, with);
        }
    }
    replace(&mut out, name, with);
    out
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
fn traversal(name: &str, fold: &Fold, machine: &Machine, init: &str, event: &str) -> Function {
    let init = machine
        .inits
        .iter()
        .find(|f| f.name == init)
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
        generic: Default::default(),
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
        body: Body::Fold(Box::new(Traversal::Machine(Feed {
            machine: machine.clone(),
            init: init.name.clone(),
            event: event.to_string(),
        }))),
        written: None,
        capabilities: Vec::new(),
        operation: None,
        machine: None,
    }
}

/// The `requires` of `step` that a `fold` over it proves of each state:
/// those that don't read `item`, its parameter that takes the item, each
/// with its place among the step's clauses.
fn kept<'a>(step: &'a Function, item: &str) -> impl Iterator<Item = (usize, &'a Clause)> {
    step.clauses
        .iter()
        .enumerate()
        .filter(move |(_, c)| c.kind == ClauseKind::Requires && !mentions(&c.expr, item))
}

/// The traversal of a checked `fold` that threads a state through `step`,
/// with the step's parameters that take the state and the item: a function
/// the runtime provides, of the first state, the items and the step's other
/// arguments. Its `requires` are the step's that don't read the item, of the
/// first state, and its trusted `ensures` that those that read the state
/// hold of the last.
fn stepped_traversal(
    name: &str,
    fold: &Fold,
    step: &Function,
    (state, item): (&str, &str),
    until: Option<&Expr>,
    binder: &str,
) -> Function {
    let line = fold.site.line;
    let Type::Record(record) = &step.ret else {
        unreachable!("`check` found that `{}` gives a record", step.name)
    };
    let mut params = vec![
        (STATE.to_string(), step.ret.clone()),
        (
            ITEMS.to_string(),
            fold.source_type.clone().expect("`check` typed the items"),
        ),
    ];
    params.extend(
        step.params
            .iter()
            .filter(|(p, _)| p != state && p != item)
            .cloned(),
    );
    let first = Expr::Name(STATE.to_string(), line);
    let mut clauses: Vec<Clause> = kept(step, item)
        .map(|(_, c)| Clause {
            expr: substituted(&c.expr, state, &first),
            ..c.clone()
        })
        .collect();
    let fed = fed(record);
    let result = Expr::Name("result".to_string(), line);
    let held: Vec<&Clause> = kept(step, item)
        .map(|(_, c)| c)
        .filter(|c| mentions(&c.expr, state))
        .collect();
    if let Some(held) = held
        .iter()
        .map(|c| c.expr.clone())
        .reduce(|all, next| Expr::Binary(Op::And, Box::new(all), Box::new(next)))
    {
        let met = |variant: &str| {
            let last = Expr::Field(
                Box::new(result.clone()),
                Some(Owner::Variant(fed.clone(), variant.to_string())),
                "state".to_string(),
                line,
            );
            substituted(&held, state, &last)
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
                "the state a `fold` over `{}` gives meets its `requires` on `{state}`",
                step.name
            ),
            line,
        });
    }
    let args = step
        .params
        .iter()
        .map(|(p, _)| {
            let arg = if p == state {
                STATE
            } else if p == item {
                ITEM
            } else {
                p
            };
            (Some(p.clone()), Expr::Name(arg.to_string(), line))
        })
        .collect();
    let mut site = fold.site.clone();
    site.call = None;
    Function {
        generic: Default::default(),
        name: name.to_string(),
        public: false,
        spec: false,
        intent: None,
        line,
        file: step.file,
        params,
        ret: Type::Enum(fed.clone()),
        effects: Vec::new(),
        clauses,
        body: Body::Fold(Box::new(Traversal::State(Stepped {
            step: step.name.clone(),
            call: Expr::Call(step.name.clone(), args, site),
            until: until.map(|u| substituted(u, binder, &first)),
            gives: Fed {
                name: fed,
                ended: ENDED.to_string(),
                interrupted: INTERRUPTED.to_string(),
                state: "state".to_string(),
                message: "message".to_string(),
            },
        }))),
        written: None,
        capabilities: Vec::new(),
        operation: None,
        machine: None,
    }
}

/// What lowering adds to the program: each traversal once, and each
/// `ensures` a step needs, once for the step, its parameter that takes the
/// state and the place of the `requires` among the step's clauses.
#[derive(Default)]
struct Made {
    traversals: Vec<Function>,
    ensures: Vec<((String, String, usize), Clause)>,
}

/// Turns each `fold` in `expr` into a call of its traversal, adding the
/// traversal to `made` the first time.
fn lower_expr(expr: &mut Expr, machines: &[Machine], functions: &[Function], made: &mut Made) {
    for child in expr.children_mut() {
        lower_expr(child, machines, functions, made);
    }
    let Expr::Fold(fold) = expr else {
        return;
    };
    let source = fold
        .source_type
        .as_ref()
        .map_or_else(String::new, Type::name);
    let args = match &fold.start {
        Start::Machine {
            machine,
            init,
            init_args,
            event,
            ..
        } => {
            let Some(found) = machines.iter().find(|m| m.name == *machine) else {
                unreachable!("`check` found the machine `{machine}`")
            };
            let name = traversal_name(&source, machine, init, event);
            if !made.traversals.iter().any(|f| f.name == name) {
                made.traversals
                    .push(traversal(&name, fold, found, init, event));
            }
            let mut args = init_args.clone();
            args.push((Some(CHUNKS.to_string()), fold.source.clone()));
            (name, args)
        }
        Start::State {
            name: binder,
            first,
            step,
            step_args,
            until,
            until_text,
        } => {
            let Some(found) = functions.iter().find(|f| f.name == *step) else {
                unreachable!("`check` found the step `{step}`")
            };
            let param_of = |bound: &str| {
                step_args
                    .iter()
                    .find(|(_, arg)| matches!(arg, Expr::Name(n, _) if n == bound))
                    .and_then(|(label, _)| label.clone())
                    .expect("`check` labelled the step's arguments")
            };
            let (state, item) = (param_of(binder), param_of(&fold.chunk));
            let name = stepped_name(
                &source,
                binder,
                step,
                (&state, &item),
                until.is_some().then_some(until_text.as_str()),
            );
            if !made.traversals.iter().any(|f| f.name == name) {
                made.traversals.push(stepped_traversal(
                    &name,
                    fold,
                    found,
                    (&state, &item),
                    until.as_ref(),
                    binder,
                ));
            }
            let result = Expr::Name("result".to_string(), fold.site.line);
            for (index, clause) in kept(found, &item).filter(|(_, c)| mentions(&c.expr, &state)) {
                // A clause can read two parameters that `fold`s pass the
                // state as, and says another thing of the result as each.
                let need = (step.clone(), state.clone(), index);
                if made.ensures.iter().any(|(made, _)| *made == need) {
                    continue;
                }
                let text = format!(
                    "`{}` holds of `{step}`'s result as its `{state}` too, as a `fold` over it needs",
                    clause.text
                );
                made.ensures.push((
                    need,
                    Clause {
                        kind: ClauseKind::Ensures,
                        helper: false,
                        expr: substituted(&clause.expr, &state, &result),
                        text,
                        line: clause.line,
                    },
                ));
            }
            let mut args = vec![
                (Some(STATE.to_string()), first.clone()),
                (Some(ITEMS.to_string()), fold.source.clone()),
            ];
            args.extend(
                step_args
                    .iter()
                    .filter(|(label, _)| {
                        label.as_deref() != Some(state.as_str())
                            && label.as_deref() != Some(item.as_str())
                    })
                    .cloned(),
            );
            (name, args)
        }
    };
    let site = fold.site.clone();
    *expr = Expr::Call(args.0, args.1, site);
}

/// Turns every `fold` in the program's functions into a call of its
/// traversal, and adds each traversal to the program's functions, and to
/// each step the `ensures` that its `fold`s need.
pub(super) fn lower(program: &mut Program) {
    let mut made = Made::default();
    let functions = program.functions.clone();
    for function in &mut program.functions {
        match &mut function.body {
            Body::Runtime | Body::Fold(_) => {}
            Body::Expr(body) => lower_expr(body, &program.machines, &functions, &mut made),
            Body::Decide(rows, _) => {
                for row in rows {
                    if let Some(condition) = &mut row.condition {
                        lower_expr(condition, &program.machines, &functions, &mut made);
                    }
                    lower_expr(&mut row.result, &program.machines, &functions, &mut made);
                }
            }
        }
    }
    for ((step, ..), clause) in made.ensures {
        if let Some(function) = program.functions.iter_mut().find(|f| f.name == step) {
            function.clauses.push(clause);
        }
    }
    program.functions.extend(made.traversals);
}

#[cfg(test)]
mod tests {
    use crate::syntax::{ClauseKind, Function, is_traversal, parse};

    /// The functions of a program whose step `counted` has the clauses
    /// `requires`, and whose `fold`s stop at each of `untils`.
    fn lowered(requires: &str, untils: &[&str]) -> Vec<Function> {
        let mut source = format!(
            "runtime type Items
runtime fn items() -> Items / {{ stdin }}
record Tally {{ n: i64 }}
fn counted(r: Tally, name: Text) -> Tally
{requires}
{{ r }}
"
        );
        for (index, until) in untils.iter().enumerate() {
            source += &format!(
                "fn f{index}() -> Fed<Tally> / {{ stdin }} {{
    let first = Tally {{ n: 0 }}
    fold name in items() from r = first: counted(r: r, name: name) until {until}
}}
"
            );
        }
        let mut program = parse(&source).expect("parses");
        crate::check::check(&mut program, &[]).expect("checks");
        program.functions
    }

    fn ensures(functions: &[Function]) -> usize {
        let step = functions.iter().find(|f| f.name == "counted");
        let clauses = &step.expect("the step").clauses;
        clauses
            .iter()
            .filter(|c| c.kind == ClauseKind::Ensures)
            .count()
    }

    #[test]
    fn a_step_keeps_each_clause_once_whatever_its_layout() {
        let wrapped = "requires r.n >= 0\n and r.n < 9\nrequires r.n >= 0\n and r.n < 5";
        assert_eq!(ensures(&lowered(wrapped, &["r.n > 3"])), 2);
        // Two `fold`s over a step need the same of it.
        assert_eq!(ensures(&lowered(wrapped, &["r.n > 3", "r.n > 4"])), 2);
        // Two written clauses keep both obligations, on one line or two,
        // and aren't duplicated across two `fold`s.
        for again in [
            "requires r.n >= 0 requires r.n >= 0",
            "requires r.n >= 0\nrequires r.n\n>=0",
        ] {
            assert_eq!(
                ensures(&lowered(again, &["r.n > 3", "r.n > 4"])),
                2,
                "{again}"
            );
        }
        // A block's `let` is part of what a clause says.
        let lets = "requires { let a = r.n a > 0 } requires { let a = r.n + 1 a > 0 }";
        assert_eq!(ensures(&lowered(lets, &["r.n > 3"])), 2);
    }

    #[test]
    fn one_until_makes_one_traversal_however_it_is_spaced() {
        let traversals = |untils: &[&str]| -> Vec<String> {
            lowered("", untils)
                .into_iter()
                .map(|f| f.name)
                .filter(|name| is_traversal(name))
                .collect()
        };
        assert_eq!(
            traversals(&["r.n > 3", "r.n>3", "r.n\n    > 3 // three"]),
            ["fold(Items, r = counted(r: r, name: item) until r.n > 3)"]
        );
        assert_eq!(traversals(&["r.n > 3", "r.n > 4"]).len(), 2);
    }
}
