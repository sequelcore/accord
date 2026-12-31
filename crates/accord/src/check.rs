//! Name and type checks that run before any obligation is generated. They
//! also resolve what needs the expected type: each bare variant's enum, and
//! the width of each integer literal and arithmetic operation.

mod calls;
mod capabilities;
mod example;
mod expr;
mod fold;
mod generics;
mod keyed;
mod lists;
mod machine;
mod names;
mod operators;
mod sql;
mod structured;

use calls::{Signature, check_recursion, ordered};
pub(crate) use calls::{body_callees, callees};
use expr::Scope;

use crate::Diagnostic;
use crate::syntax::{
    Body, ClauseKind, Effect, Enum, Function, Machine, Program, Record, Type, Width,
};

fn type_name(ty: &Type) -> String {
    ty.name()
}

/// The types a program declares.
#[derive(Clone, Copy)]
pub(super) struct Types<'a> {
    instances: Option<&'a generics::Instances<'a>>,
    pub enums: &'a [Enum],
    pub records: &'a [Record],
    /// The machines a `fold` may feed.
    pub machines: &'a [Machine],
}

impl Types<'_> {
    pub(super) fn enumeration(&self, name: &str) -> Option<&Enum> {
        self.enums.iter().find(|e| e.name == name)
    }

    pub(super) fn record(&self, name: &str) -> Option<&Record> {
        self.records.iter().find(|r| r.name == name)
    }

    /// The types `ty`'s values are made of, one level down: a list's
    /// element, a record's fields, each variant's fields.
    fn parts(&self, ty: &Type) -> Vec<Type> {
        match ty {
            Type::List(element) | Type::Set(element) => vec![(**element).clone()],
            Type::Map(key, value) => vec![(**key).clone(), (**value).clone()],
            Type::Bytes => vec![Type::Int(Width::U8)],
            Type::Record(name) => self
                .record(name)
                .map(|r| r.fields.iter().map(|(_, t)| t.clone()).collect())
                .unwrap_or_default(),
            Type::Enum(name) => self
                .enumeration(name)
                .map(|e| e.fields.iter().flatten().map(|(_, t)| t.clone()).collect())
                .unwrap_or_default(),
            Type::Parameter(_)
            | Type::Apply(..)
            | Type::Bool
            | Type::Int(_)
            | Type::Rat
            | Type::Text
            | Type::Runtime(_) => Vec::new(),
        }
    }

    /// Whether `ty`'s values hold, anywhere inside, a value that `holds`
    /// accepts; `ty` itself included.
    pub(super) fn holds(&self, ty: &Type, holds: &impl Fn(&Type) -> bool) -> bool {
        let mut pending = vec![ty.clone()];
        let mut seen: Vec<Type> = Vec::new();
        while let Some(ty) = pending.pop() {
            if holds(&ty) {
                return true;
            }
            if !seen.contains(&ty) {
                pending.extend(self.parts(&ty));
                seen.push(ty);
            }
        }
        false
    }

    /// Whether `ty` is or holds a record or a variant with fields.
    pub(super) fn structured(&self, ty: &Type) -> bool {
        self.holds(ty, &|t| match t {
            Type::Record(_) => true,
            Type::Enum(name) => self.enumeration(name).is_some_and(Enum::has_fields),
            _ => false,
        })
    }
}

/// `ty` with each name of a record read as the record's type: the parser
/// reads every name it doesn't know as an enum's.
fn resolve(ty: &mut Type, records: &[Record], runtime: &[String]) {
    match ty {
        Type::Enum(name) if records.iter().any(|r| r.name == *name) => {
            *ty = Type::Record(std::mem::take(name));
        }
        Type::Enum(name) if runtime.contains(name) => {
            *ty = Type::Runtime(std::mem::take(name));
        }
        Type::List(element) | Type::Set(element) => resolve(element, records, runtime),
        Type::Map(key, value) => {
            resolve(key, records, runtime);
            resolve(value, records, runtime);
        }
        _ => {}
    }
}

/// Reads every record's name in `program`'s declared types as the record's.
fn resolve_records(program: &mut Program) {
    let records = program.records.clone();
    let runtime: Vec<String> = program
        .runtime_types
        .iter()
        .map(|t| t.name.clone())
        .collect();
    let mut slots: Vec<&mut Type> = Vec::new();
    for e in &mut program.enums {
        if let Some((_, args)) = &mut e.generic.instance {
            slots.extend(args);
        }
        slots.extend(e.fields.iter_mut().flatten().map(|(_, t)| t));
    }
    for r in &mut program.records {
        if let Some((_, args)) = &mut r.generic.instance {
            slots.extend(args);
        }
        slots.extend(r.fields.iter_mut().map(|(_, t)| t));
    }
    let mut functions: Vec<&mut Function> = program.functions.iter_mut().collect();
    for m in &mut program.machines {
        slots.extend(m.state.iter_mut().map(|(_, t)| t));
        functions.extend(
            m.inits
                .iter_mut()
                .chain(&mut m.events)
                .chain(&mut m.observers),
        );
    }
    for f in functions {
        slots.extend(f.params.iter_mut().map(|(_, t)| t));
        slots.push(&mut f.ret);
    }
    for ty in slots {
        resolve(ty, &records, &runtime);
    }
}

/// A record's or a variant's fields, each with its name and type.
type Fields = [(String, Type)];

/// Every record's and enum's name once, each field's name once within its
/// record or variant, each field's type known, and no type that holds
/// itself.
fn check_declared(types: Types) -> Result<(), Diagnostic> {
    let declared: Vec<(&String, usize)> = types
        .enums
        .iter()
        .map(|e| (&e.name, e.line))
        .chain(types.records.iter().map(|r| (&r.name, r.line)))
        .collect();
    for (index, (name, line)) in declared.iter().enumerate() {
        if ["Bool", "Rat", "Map", "Set"].contains(&name.as_str())
            || declared[..index].iter().any(|(other, _)| other == name)
        {
            return Err(Diagnostic::new(
                *line,
                format!("the type `{name}` is already defined"),
            ));
        }
    }
    let mut groups: Vec<(&String, &Fields, usize)> = Vec::new();
    for e in types.enums {
        for (variant, fields) in e.variants.iter().zip(&e.fields) {
            groups.push((variant, fields, e.line));
        }
    }
    for r in types.records {
        groups.push((&r.name, &r.fields, r.line));
    }
    for (owner, fields, line) in groups {
        for (index, (field, ty)) in fields.iter().enumerate() {
            if fields[..index].iter().any(|(other, _)| other == field) {
                return Err(Diagnostic::new(
                    line,
                    format!("`{owner}` has the field `{field}` twice"),
                ));
            }
            check_type(types, ty, line)?;
        }
    }
    for (name, line) in declared {
        let own = Type::Enum(name.clone());
        let ty = if types.record(name).is_some() {
            Type::Record(name.clone())
        } else {
            own
        };
        let inside = types.parts(&ty);
        if inside.iter().any(|part| types.holds(part, &|t| *t == ty)) {
            return Err(Diagnostic::new(
                line,
                format!("`{name}` holds a `{name}`: a type can't contain itself yet"),
            ));
        }
    }
    Ok(())
}

fn check_enums(enums: &[Enum]) -> Result<(), Diagnostic> {
    for e in enums {
        for (i, variant) in e.variants.iter().enumerate() {
            if e.variants[..i].contains(variant) {
                return Err(Diagnostic::new(
                    e.line,
                    format!("`{}` lists `{variant}` twice", e.name),
                ));
            }
            let text = e.text(variant);
            if let Some(other) = e.variants[..i].iter().find(|o| e.text(o) == text) {
                return Err(Diagnostic::new(
                    e.line,
                    format!(
                        "`{other}` and `{variant}` of `{}` are both \"{text}\"",
                        e.name
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// The runtime type whose values are open databases.
const DATABASE: &str = "Database";

/// The runtime types whose values are open inputs or databases, which the
/// function that opened them owns: none can be given back from an Accord
/// function.
const HANDLES: [&str; 3] = ["Chunks", "Items", DATABASE];

fn is_handle(ty: &Type, handle: &str) -> bool {
    matches!(ty, Type::Runtime(name) if name == handle)
}

/// Whether a call of `function` owns the files it opens: it may open one,
/// and every executor closes those still open when it returns.
pub(crate) fn owns_files(function: &Function) -> bool {
    function.effects.contains(&Effect::FilesRead) && !function.is_runtime()
}

/// Whether a value of `ty` can hold an open input, `Chunks` or `Items`, or
/// an open `Database`, anywhere inside. An executor closes the files and
/// databases a function opened when it returns, and when it calls itself in
/// tail position only if no parameter can carry one of them on.
pub(crate) fn holds_handle(ty: &Type, enums: &[Enum], records: &[Record]) -> bool {
    let types = Types {
        instances: None,
        enums,
        records,
        machines: &[],
    };
    HANDLES
        .into_iter()
        .any(|handle| types.holds(ty, &|t| is_handle(t, handle)))
}

/// A list of bytes is `Bytes`; a list, map or set holds no value only the
/// runtime makes; and the keys of a map and the values of a set have the
/// built-in order.
pub(super) fn check_type(types: Types, ty: &Type, line: usize) -> Result<(), Diagnostic> {
    match ty {
        Type::Map(key, _) | Type::Set(key) => {
            for part in types.parts(ty) {
                check_type(types, &part, line)?;
            }
            if types.holds(ty, &|t| matches!(t, Type::Runtime(_))) {
                return Err(Diagnostic::new(
                    line,
                    format!("`{}` can't hold a runtime type's value", type_name(ty)),
                ));
            }
            if types.holds(key, &|t| matches!(t, Type::List(_) | Type::Bytes)) {
                return Err(Diagnostic::new(
                    line,
                    format!(
                        "`{}` has no order, which a map's keys and a set's values need: lists have no order yet",
                        type_name(key)
                    ),
                ));
            }
            if types.instances.is_some() {
                generics::require(types, key, crate::Bound::Ord, line)?;
            }
            // Maps and sets have no order, including inside records and
            // enums, so none can be a key.
            if types.holds(key, &|t| matches!(t, Type::Map(..) | Type::Set(_))) {
                return Err(Diagnostic::new(
                    line,
                    format!(
                        "`{}` has no order, which a map's keys and a set's values need: maps and sets have no order",
                        type_name(key)
                    ),
                ));
            }
            Ok(())
        }
        Type::List(element) => {
            check_type(types, element, line)?;
            if matches!(**element, Type::Int(Width::U8)) {
                return Err(Diagnostic::new(line, "a list of `u8` is written `Bytes`"));
            }
            if types.holds(element, &|t| matches!(t, Type::Runtime(_))) {
                return Err(Diagnostic::new(
                    line,
                    format!("lists of `{}` aren't supported yet", type_name(element)),
                ));
            }
            Ok(())
        }
        Type::Apply(name, _) => Err(Diagnostic::new(
            line,
            format!("unknown generic type `{name}`"),
        )),
        Type::Enum(name) if types.enumeration(name).is_none() => Err(fold::unknown(name, line)
            .unwrap_or_else(|| Diagnostic::new(line, format!("unknown type `{name}`")))),
        _ => Ok(()),
    }
}

/// Every function's name once across the folder.
fn check_names(program: &Program) -> Result<(), Diagnostic> {
    for (index, f) in program.functions.iter().enumerate() {
        if keyed::BUILT_IN.contains(&f.name.as_str())
            || crate::rat::BUILT_INS.contains(&f.name.as_str())
        {
            return Err(Diagnostic::new(
                f.line,
                format!("`{}` is a built-in function", f.name),
            ));
        }
        if program.functions[..index].iter().any(|o| o.name == f.name) {
            return Err(Diagnostic::new(
                f.line,
                format!("`{}` is declared more than once", f.name),
            ));
        }
    }
    Ok(())
}

/// A package and the others whose `pub` declarations it can use.
pub(crate) struct Reach {
    /// The name its declarations' names begin with, empty for the root's.
    pub package: String,
    /// The packages it lists, and `std` when it imports it.
    pub uses: Vec<String>,
}

/// As [`check_packages`], for a program of one package that imports none.
pub(crate) fn check(program: &mut Program, files: &[String]) -> Result<(), Diagnostic> {
    check_packages(program, files, &[])
}

/// Checks names and types in every function and example, and resolves bare
/// variants. A diagnostic's line is in the file of the declaration it names,
/// which `files` gives by index. `reach` says what each package that uses
/// others can use.
pub(crate) fn check_packages(
    program: &mut Program,
    files: &[String],
    reach: &[Reach],
) -> Result<(), Diagnostic> {
    capabilities::resolve(program, reach)
        .map_err(|(d, file)| d.in_file(files.get(file).map_or("", String::as_str)))?;
    names::check(program, files, reach)?;
    if files.is_empty() {
        return generics::expand(program, files);
    }
    let source = program.clone();
    generics::expand(program, files).map_err(|d| in_declaring_file(source, files, d))
}

/// `diagnostic` with the file of the declaration it is about. The checks of
/// whole declarations give only the declaration's line, which declarations in
/// other files can share, so `source` is checked again with each
/// declaration's line replaced by a number of its own. A check reads a line
/// only to report it, so the same declaration is rejected.
fn in_declaring_file(mut source: Program, files: &[String], diagnostic: Diagnostic) -> Diagnostic {
    if diagnostic.file.is_some() {
        return diagnostic;
    }
    let mut places = Vec::new();
    let mut number = |line: &mut usize, file: usize| {
        places.push((*line, file));
        *line = places.len();
    };
    for t in &mut source.runtime_types {
        number(&mut t.line, t.file);
    }
    for e in &mut source.enums {
        number(&mut e.line, e.file);
    }
    for r in &mut source.records {
        number(&mut r.line, r.file);
    }
    for f in &mut source.functions {
        number(&mut f.line, f.file);
    }
    for m in &mut source.machines {
        number(&mut m.line, m.file);
        for f in m
            .inits
            .iter_mut()
            .chain(&mut m.events)
            .chain(&mut m.observers)
        {
            number(&mut f.line, m.file);
        }
    }
    let place = generics::expand(&mut source, files)
        .err()
        .filter(|numbered| numbered.file.is_none())
        .and_then(|numbered| places.get(numbered.line.checked_sub(1)?));
    match place {
        Some(&(line, file)) if line == diagnostic.line => {
            diagnostic.in_file(files.get(file).map_or("", String::as_str))
        }
        _ => diagnostic,
    }
}

/// As [`check`], for one set of instances. A diagnostic about a whole
/// declaration names no file: [`in_declaring_file`] adds it.
fn check_program(
    program: &mut Program,
    files: &[String],
    instances: Option<&generics::Instances>,
) -> Result<(), Diagnostic> {
    let name = |file: usize| files.get(file).cloned().unwrap_or_default();
    fold::declare(program);
    resolve_records(program);
    let types = Types {
        instances,
        enums: &program.enums,
        records: &program.records,
        machines: &program.machines,
    };
    check_runtime_types(program)?;
    check_declared(types)?;
    generics::validate(types)?;
    check_enums(&program.enums)?;
    check_names(program)?;
    fold::check_members(&program.machines)?;
    let types = Types {
        instances,
        enums: &program.enums,
        records: &program.records,
        machines: &program.machines,
    };
    let signatures: Vec<Signature> = program
        .functions
        .iter()
        .map(|f| Signature {
            name: f.name.clone(),
            params: f.params.clone(),
            ret: f.ret.clone(),
            state: Vec::new(),
            spec: f.spec,
            effectful: f.is_effectful() || f.is_runtime(),
        })
        .collect();
    for (index, function) in program.functions.iter_mut().enumerate() {
        if let Some(ctx) = instances {
            ctx.current.set(Some(index));
        }
        let file = name(function.file);
        check_function(types, &signatures, function).map_err(|d| d.in_file(&file))?;
    }
    if let Some(ctx) = instances {
        ctx.current.set(None);
    }
    check_recursion(program)?;
    for (index, machine) in program.machines.iter().enumerate() {
        if program.machines[..index]
            .iter()
            .any(|other| other.name == machine.name)
            || program.functions.iter().any(|f| f.name == machine.name)
        {
            return Err(Diagnostic::new(
                machine.line,
                format!("`{}` is declared more than once", machine.name),
            )
            .in_file(&name(machine.file)));
        }
    }
    // A machine's members can't hold a `fold` (`fold::check_members`).
    let types = Types {
        instances,
        enums: &program.enums,
        records: &program.records,
        machines: &[],
    };
    for machine in &mut program.machines {
        let file = name(machine.file);
        machine::check(types, &signatures, &program.functions, machine)
            .map_err(|d| d.in_file(&file))?;
    }
    check_effects(program).map_err(|(d, file)| d.in_file(&name(file)))?;
    // Before a `fold` leaves the function it is written in.
    sql::check(program).map_err(|(d, file)| d.in_file(&name(file)))?;
    fold::lower(program);
    let types = Types {
        instances,
        enums: &program.enums,
        records: &program.records,
        machines: &program.machines,
    };
    let functions = &program.functions;
    for example in &mut program.examples {
        let file = name(example.file);
        if instances.is_some() {
            let scope = Scope {
                types,
                params: &[],
                result: None,
                spec: false,
                functions: None,
                indexing: false,
                bound: false,
            };
            scope
                .specialize(&mut example.function, &example.args, None, example.line)
                .map_err(|d| d.in_file(&file))?;
        }
        example::check(types, functions, example).map_err(|d| d.in_file(&file))?;
        for binding in example
            .with
            .iter_mut()
            .flat_map(|w| w.bindings.iter_mut().chain(&mut w.unreached))
        {
            example::state(types, functions, binding).map_err(|d| d.in_file(&file))?;
        }
    }
    for bundle in &mut program.bundles {
        let file = name(bundle.file);
        for binding in &mut bundle.bindings {
            example::state(types, functions, binding).map_err(|d| d.in_file(&file))?;
        }
    }
    for run in &mut program.machine_examples {
        let file = name(run.file);
        machine::check_run(types, &program.machines, run).map_err(|d| d.in_file(&file))?;
    }
    Ok(())
}

/// Each runtime type's name once, and none an enum's or a record's.
fn check_runtime_types(program: &Program) -> Result<(), Diagnostic> {
    for (index, t) in program.runtime_types.iter().enumerate() {
        let taken = t.name == "Bool"
            || program.runtime_types[..index]
                .iter()
                .any(|o| o.name == t.name)
            || program.enums.iter().any(|e| e.name == t.name)
            || program.records.iter().any(|r| r.name == t.name);
        if taken {
            return Err(Diagnostic::new(
                t.line,
                format!("`{}` is declared more than once", t.name),
            ));
        }
    }
    Ok(())
}

/// The effect rule: a function calls, itself or as a `fold`'s step, only
/// functions whose effects and capabilities are within its own; a spec function, a machine's member and an example touch
/// nothing. Or the diagnostic, with the file it is in.
fn check_effects(program: &Program) -> Result<(), (Diagnostic, usize)> {
    let members = program.machines.iter().flat_map(Machine::members);
    for function in program.functions.iter().chain(members) {
        let at = |message: String| Err((Diagnostic::new(function.line, message), function.file));
        // The chunks a `fold` reads came with the effect that gave them.
        if function.effects.is_empty() && !function.spec && fold::holds_fold(function) {
            return at(format!(
                "`{}` holds a `fold`, which reads input: give it the effects of what it reads, such as `stdin`, or `input` when it was given it",
                function.name
            ));
        }
        if function.is_effectful() {
            if function.spec {
                return at(format!(
                    "`{}` is a spec function, which is never run, so it has no effects",
                    function.name
                ));
            }
            if function.machine.is_some() {
                return at(format!(
                    "`{}` belongs to a machine, whose members are pure functions of its state",
                    function.name
                ));
            }
        }
        let runtime = |name: &String| {
            program
                .functions
                .iter()
                .any(|f| f.name == *name && f.is_runtime())
        };
        let operation = |name: &String| {
            let mut functions = program.functions.iter();
            functions.any(|f| f.name == *name && f.is_abstract_operation())
        };
        let mut in_clauses = Vec::new();
        for clause in &function.clauses {
            callees(&clause.expr, &mut in_clauses);
        }
        let body = body_callees(function);
        if let Some(callee) = in_clauses
            .iter()
            .chain(body.iter().filter(|_| function.spec))
            .find(|name| runtime(name))
        {
            return at(format!(
                "`{}` calls `{callee}`, which {}, where only Accord's own definitions can run: a spec function or a clause",
                function.name,
                if operation(callee) {
                    "a provider gives"
                } else {
                    "the runtime provides"
                }
            ));
        }
        let mut called = body;
        called.extend(in_clauses);
        called.extend(fold::steps(function));
        for callee in called {
            let Some(callee) = program.functions.iter().find(|f| f.name == callee) else {
                continue;
            };
            if let Some(missing) = callee
                .effects
                .iter()
                .find(|e| !function.effects.contains(e))
            {
                return at(format!(
                    "`{}` calls `{}`, which uses `{}`: add it to `{}`'s effects",
                    function.name,
                    callee.name,
                    missing.name(),
                    function.name
                ));
            }
            if let Some(missing) = callee
                .capabilities
                .iter()
                .find(|c| !function.capabilities.contains(c))
            {
                return at(format!(
                    "`{}` calls `{}`, which uses `{missing}`: add it to `{}`'s effects",
                    function.name, callee.name, function.name
                ));
            }
        }
    }
    for example in &program.examples {
        if let Some(f) = program
            .functions
            .iter()
            .find(|f| f.name == example.function && f.is_runtime())
        {
            return Err((
                Diagnostic::new(
                    example.line,
                    format!(
                        "`{}` is the runtime's, and an example runs while the program is checked, without it",
                        f.name
                    ),
                ),
                example.file,
            ));
        }
        if let Some(f) = program
            .functions
            .iter()
            .find(|f| f.name == example.function && !f.effects.is_empty())
        {
            return Err((
                Diagnostic::new(
                    example.line,
                    format!(
                        "`{}` has effects, and an example runs while the program is checked",
                        f.name
                    ),
                ),
                example.file,
            ));
        }
    }
    Ok(())
}

/// Checks each clause of `function` against its parameters. A clause may
/// call the spec functions among `functions`; with `None`, nothing.
fn check_clauses(
    types: Types,
    functions: Option<&[Signature]>,
    function: &mut Function,
) -> Result<(), Diagnostic> {
    let mut measured = false;
    for clause in &function.clauses {
        match clause.kind {
            ClauseKind::Decreases if measured => {
                return Err(Diagnostic::new(
                    clause.line,
                    "a function has one `decreases` measure",
                ));
            }
            ClauseKind::Decreases => measured = true,
            ClauseKind::Requires if measured => {
                return Err(Diagnostic::new(
                    clause.line,
                    "`decreases` comes after every `requires`",
                ));
            }
            _ => {}
        }
    }
    for clause in &mut function.clauses {
        if clause.kind == ClauseKind::Decreases {
            let scope = Scope {
                types,
                params: &function.params,
                result: None,
                spec: true,
                functions,
                indexing: false,
                bound: false,
            };
            let hint = scope
                .needs_context(&clause.expr)
                .then_some(Type::Int(Width::I64));
            if !matches!(scope.infer(&mut clause.expr, hint.as_ref())?, Type::Int(_)) {
                return Err(Diagnostic::new(
                    clause.line,
                    "a `decreases` measure must be an integer",
                ));
            }
            continue;
        }
        let scope = Scope {
            types,
            params: &function.params,
            result: (clause.kind == ClauseKind::Ensures).then_some(&function.ret),
            spec: true,
            functions,
            indexing: clause.kind == ClauseKind::Ensures,
            bound: false,
        };
        if scope.infer(&mut clause.expr, Some(&Type::Bool))? != Type::Bool {
            return Err(Diagnostic::new(
                clause.line,
                "a clause must be a `Bool` condition",
            ));
        }
    }
    Ok(())
}

/// A spec function is its own definition, for every input: it has no
/// `requires`, `ensures` or `open when`, and returns no list, since its
/// encoding unfolds it only at the lists an obligation names.
fn check_spec(types: Types, function: &Function) -> Result<(), Diagnostic> {
    for clause in &function.clauses {
        let what = match clause.kind {
            ClauseKind::Requires => "`requires`: its body must be defined for every input",
            ClauseKind::Ensures => "`ensures`: its body is its definition",
            ClauseKind::Open => "`open when`: it has no contract to relax",
            ClauseKind::Decreases | ClauseKind::Invariant => continue,
        };
        return Err(Diagnostic::new(
            clause.line,
            format!("a spec function has no {what}"),
        ));
    }
    if types.holds(&function.ret, &|t| matches!(t, Type::List(_) | Type::Bytes)) {
        return Err(Diagnostic::new(
            function.line,
            format!(
                "`{}` returns a `{}`: a spec function can't return a list yet",
                function.name,
                function.ret.name()
            ),
        ));
    }
    Ok(())
}

fn check_function(
    types: Types,
    signatures: &[Signature],
    function: &mut Function,
) -> Result<(), Diagnostic> {
    for ty in function
        .params
        .iter()
        .map(|(_, ty)| ty)
        .chain([&function.ret])
    {
        check_type(types, ty, function.line)?;
        if function.operation.is_some() && types.holds(ty, &|t| matches!(t, Type::Runtime(_))) {
            return Err(Diagnostic::new(
                function.line,
                format!(
                    "`{}` takes or gives a value only the runtime makes, which no provider can: an operation's types are Accord's own",
                    function.name
                ),
            ));
        }
        if let Some(machine) = fold::bare_state(types, ty) {
            return Err(Diagnostic::new(
                function.line,
                format!(
                    "`{}` takes or gives the state of `{machine}`, which is a type only inside `Fed<{machine}>`",
                    function.name
                ),
            ));
        }
    }
    if !function.is_runtime()
        && let Some(handle) = HANDLES
            .into_iter()
            .find(|handle| types.holds(&function.ret, &|t| is_handle(t, handle)))
    {
        let ret = type_name(&function.ret);
        let (open, it, used) = if handle == DATABASE {
            ("an open database", "a database", "use")
        } else {
            ("an open input", "an input", "read")
        };
        let what = if ret == handle {
            format!("`{ret}`, {open}")
        } else {
            format!("`{ret}`, which holds `{handle}`, {open}")
        };
        return Err(Diagnostic::new(
            function.line,
            format!(
                "`{}` gives {what}: {it} stays in the function that opened it, which closes it when it returns, so pass it down to the functions that {used} it instead of giving it back",
                function.name
            ),
        ));
    }
    if function.spec {
        check_spec(types, function)?;
    }
    // A machine's clauses call no function yet, spec or not.
    let callable = function.machine.is_none().then_some(signatures);
    check_clauses(types, callable, function)?;
    let scope = Scope {
        types,
        params: &function.params,
        result: None,
        spec: function.spec,
        functions: Some(signatures),
        indexing: true,
        bound: false,
    };
    let message = "the body's type isn't the function's return type";
    match &mut function.body {
        Body::Runtime | Body::Fold(_) => {}
        Body::Expr(body) => scope.value(body, &function.ret, message)?,
        Body::Decide(rows, _) => {
            for row in rows {
                if let Some(condition) = &mut row.condition {
                    scope.condition(condition)?;
                }
                scope.value(&mut row.result, &function.ret, message)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::package::{Sources, program_of};

    /// The file and line a folder of `a.accord` and `b.accord` is rejected at.
    fn rejected(a: &str, b: &str) -> (Option<String>, usize) {
        let sources = Sources::files(vec![
            ("a.accord".to_string(), a.to_string()),
            ("b.accord".to_string(), b.to_string()),
        ]);
        let diagnostic = program_of(&sources).expect_err("b.accord is wrong");
        (diagnostic.file, diagnostic.line)
    }

    #[test]
    fn a_declaration_is_rejected_in_its_own_file_when_lines_match() {
        // Every one of these also fits line 1 of `a.accord`.
        let valid = [
            "enum Fine { One, Two }",
            "record Fine { n: i64 }",
            "runtime type Fine",
            "fn fine() -> i64 { 1 }",
            "machine Fine { state { n: i64 }\n init start() { next { n: 0 } } }",
            // Generic declarations take another path through the check.
            "record Fine<T> { value: T }",
            "import std",
        ];
        let wrong = [
            "enum Bad { One, One }",
            "enum Bad { One(a: i64, a: i64) }",
            "record Bad { n: Missing }",
            "record Bad { n: i64, n: i64 }",
            "record Bad { inner: Bad }",
            "record Bad { inner: List<Missing<i64>> }",
            "record Bool { n: i64 }",
            "runtime type Bool",
            "fn length() -> i64 { 1 }",
            "fn bad(n: i64) -> i64 { bad(n: n) }",
            "fn bad(n: Missing) -> i64 { 1 }",
        ];
        for a in valid {
            for b in wrong {
                assert_eq!(
                    rejected(a, b),
                    (Some("b.accord".to_string()), 1),
                    "{a}\n{b}"
                );
            }
        }
    }

    #[test]
    fn a_name_declared_twice_is_rejected_where_it_is_repeated() {
        for (a, b) in [
            ("enum Same { One }", "record Same { n: i64 }"),
            ("record Same { n: i64 }", "record Same { n: i64 }"),
            ("record Same { n: i64 }", "runtime type Same"),
            ("fn same() -> i64 { 1 }", "fn same() -> i64 { 1 }"),
        ] {
            assert_eq!(rejected(a, b), (Some("b.accord".to_string()), 1), "{b}");
        }
    }
}
