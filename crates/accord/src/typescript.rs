//! A checked program as TypeScript modules: one per Accord file, with the
//! same base name. Each `pub` function becomes an exported function that
//! checks what the proofs assume of its caller, its parameters' types and
//! ranges and its `requires`, and then calls the function's body, written as
//! an unexported function of its own ([`names`]). Every enum becomes an
//! exported union of its values, and every record an exported object type
//! ([`structured`]).

mod boundary;
#[cfg(test)]
pub(crate) mod differential;
pub(crate) mod expr;
mod inferred;
mod keyed;
mod lists;
mod names;
mod runtime;
mod structured;
mod tail;

use std::collections::BTreeMap;

use crate::openness::{Determinacy, Openness};
use crate::run::HandlerSpec;
use crate::syntax::{
    Body, ClauseKind, Enum, Expr, Function, Machine, Program, Role, Traversal, Type, Width,
};
use crate::{Diagnostic, Report, Solvers, Sources};
use boundary::{TEXT_CHECK, TEXT_HELPERS, state_check, state_type, wrapper};
use expr::{Context, Scope, camel, string};
use inferred::Known;
use names::{body, local};
use structured::{
    Structured, checker, declarations, global, holds_i64, inner, outer_copy, reached,
};

const HEADER: &str = "// Every obligation of these functions is proved. This TypeScript is not
// proved equivalent to them: Accord tests its code generator against its
// interpreter.
// Each exported function checks its parameters and its `requires`, and
// throws a TypeError or a RangeError when one doesn't hold.
";

const MACHINE_HEADER: &str =
    "// A machine's events and observers also check that the state they are given
// has its fields and meets every invariant and helper invariant. An event
// returns the next state and leaves the one it is given unchanged.
";

const EFFECTS_HEADER: &str =
    "// A function with effects gives its result as a Promise. What it reads and
// writes goes through accord-runtime.ts, which is trusted, not proved.
";

/// One generated TypeScript module.
#[derive(Clone, Debug, PartialEq)]
pub struct Module {
    /// The relative module path, including the package directory for dependencies.
    pub name: String,
    /// Its source.
    pub source: String,
}

/// What `build` established, and the modules when it emitted them.
#[derive(Clone, Debug, PartialEq)]
pub struct Build {
    /// The check of the whole program.
    pub report: Report,
    /// One module per file, in the files' order; `None` when an obligation
    /// wasn't proved or an example didn't pass, so nothing may be emitted.
    pub modules: Option<Vec<Module>>,
}

/// Checks a program and writes it as TypeScript when every obligation is
/// proved and every example passes. An open case doesn't block it: each
/// module's header names the functions that have one.
pub fn build(sources: &Sources, solvers: &Solvers) -> Result<Build, Diagnostic> {
    let (program, names) =
        crate::profile::timed("frontend", || crate::package::program_of(sources))?;
    check_writable(&program, &names)?;
    check_public_names(&program, &names)?;
    check_exports(&program, &names)?;
    let (report, checked) = crate::evidence::CheckedProgram::for_build(&program, &names, solvers);
    let modules = checked.map(|checked| {
        let (program, names) = checked.parts();
        crate::profile::timed("lower_emit", || {
            modules(program, names, &report.openness)
                .into_iter()
                .map(|(name, source)| Module { name, source })
                .collect()
        })
    });
    Ok(Build { report, modules })
}

/// Rejects a program with a `requires` that calls a spec function, or with a
/// machine whose state holds a map or a set, which aren't written as
/// TypeScript yet. A spec function is never written, so its body is no
/// obstacle.
pub(crate) fn check_writable(program: &Program, names: &[String]) -> Result<(), Diagnostic> {
    let refuse = |what: &str, line: usize, file: usize| {
        Err(Diagnostic::new(
            line,
            format!("`accord build` doesn't write {what} as TypeScript yet"),
        )
        .in_file(names.get(file).map_or("", String::as_str)))
    };
    crate::run::check_provided(program, names, "accord build")?;
    let mut own = vec![
        runtime::RUNTIME_MODULE,
        runtime::ENTRY_MODULE,
        runtime::SERVER_MODULE,
        runtime::DATABASE_MODULE,
    ];
    // An ordinary name, taken only from a program that is served.
    if handler(program).is_some() {
        own.push(runtime::SERVE_MODULE);
    }
    for (file, name) in names.iter().enumerate() {
        let stem = name.strip_suffix(".accord").unwrap_or(name);
        if own.contains(&stem) {
            return Err(Diagnostic::new(
                0,
                format!(
                    "`accord build` writes its own `{stem}.ts`, so a file can't be named `{name}`"
                ),
            )
            .in_file(names.get(file).map_or("", String::as_str)));
        }
    }
    // A caller has no database to pass, but the server that calls `handle`.
    let served = handler(program).map(|(handle, _)| handle);
    if let Some(function) = program.functions.iter().find(|f| {
        let params: Vec<&Type> = f.params.iter().map(|(_, ty)| ty).collect();
        let nested = reached(&params, program);
        exports(program, f)
            && !served.is_some_and(|handle| std::ptr::eq(handle, *f))
            && params
                .iter()
                .copied()
                .chain(nested.iter().flat_map(Structured::field_types))
                .any(|ty| matches!(ty, Type::Runtime(name) if name == runtime::DATABASE_TYPE))
    }) {
        return refuse(
            "a `pub` function that takes a `Database`",
            function.line,
            function.file,
        );
    }
    // `all`, `any` and `count` are callbacks of `every`, `some` and
    // `filter`, which can't wait on the world.
    for function in program.functions.iter().filter(|f| !f.spec) {
        let code = Scope {
            params: &function.params,
            context: Context::Code,
            functions: &program.functions,
            program,
            renamed: &[],
            indices: &[],
            known: &Known::new(),
        };
        let mut pending: Vec<&Expr> = match &function.body {
            Body::Expr(body) => vec![body],
            Body::Decide(rows, _) => rows
                .iter()
                .flat_map(|r| r.condition.iter().chain([&r.result]))
                .collect(),
            Body::Runtime | Body::Fold(_) => Vec::new(),
        };
        while let Some(expr) = pending.pop() {
            if let Expr::Quantified(_, _, _, condition, line) = expr
                && code.suspending(condition)
            {
                return refuse(
                    "a call with effects inside `all`, `any` or `count`",
                    *line,
                    function.file,
                );
            }
            pending.extend(expr.children());
        }
    }
    let members = program.machines.iter().flat_map(Machine::members);
    let spec = |expr: &Expr| {
        let mut callees = Vec::new();
        crate::check::callees(expr, &mut callees);
        callees
            .iter()
            .any(|name| program.functions.iter().any(|f| f.spec && f.name == *name))
    };
    for function in program.functions.iter().filter(|f| !f.spec).chain(members) {
        // A module checks each `requires` where it is called, so it would
        // have to run a spec function.
        if let Some(clause) = function
            .clauses
            .iter()
            .find(|c| c.kind == ClauseKind::Requires && spec(&c.expr))
        {
            return refuse(
                "a `requires` that calls a spec function",
                clause.line,
                function.file,
            );
        }
    }
    Ok(())
}

/// The public machines declared in `file`.
fn machines(program: &Program, file: usize) -> Vec<&Machine> {
    program
        .machines
        .iter()
        .filter(|m| m.file == file && m.public)
        .collect()
}

/// Rejects a name a caller sees that TypeScript can't spell: a function or a
/// field with no letter or digit left, two fields of one value that become
/// one, or a reserved type. A name only the module sees is always spelled.
fn check_public_names(program: &Program, names: &[String]) -> Result<(), Diagnostic> {
    let refuse = |line: usize, file: usize, message: String| {
        Err(Diagnostic::new(line, message).in_file(names.get(file).map_or("", String::as_str)))
    };
    let machines: Vec<&Machine> = program.machines.iter().filter(|m| m.public).collect();
    let functions = program.functions.iter().filter(|f| exports(program, f));
    for function in functions.chain(machines.iter().flat_map(|m| m.members())) {
        if names::wrapper_name(&function.name).is_empty() {
            let message = format!("the function `{}` has no name in TypeScript", function.name);
            return refuse(function.line, function.file, message);
        }
    }
    // Each type, where it is declared and the fields of each value it has.
    type Values<'a> = Vec<(String, &'a [(String, Type)])>;
    let mut types: Vec<(&str, usize, usize, Values)> = Vec::new();
    for r in &program.records {
        types.push((&r.name, r.line, r.file, vec![(r.name.clone(), &r.fields)]));
    }
    for e in &program.enums {
        let variants = e.variants.iter().zip(&e.fields);
        let values = variants.map(|(v, fields)| (format!("{}.{v}", e.name), &fields[..]));
        types.push((&e.name, e.line, e.file, values.collect()));
    }
    for m in machines {
        types.push((&m.name, m.line, m.file, vec![(m.name.clone(), &m.state)]));
    }
    for (name, line, file, values) in types {
        if names::reserved_type(name) {
            return refuse(
                line,
                file,
                format!("TypeScript reserves the type name `{name}`"),
            );
        }
        for (owner, fields) in values {
            let written: Vec<String> = fields.iter().map(|(f, _)| camel(f)).collect();
            for (index, field) in written.iter().enumerate() {
                if field.is_empty() {
                    let field = &fields[index].0;
                    let message =
                        format!("the field `{field}` of `{owner}` has no name in TypeScript");
                    return refuse(line, file, message);
                }
                if written[..index].contains(field) {
                    let message =
                        format!("two fields of `{owner}` would both be `{field}` in TypeScript");
                    return refuse(line, file, message);
                }
            }
        }
    }
    Ok(())
}

/// Rejects a file whose module would declare one name twice: an exported
/// function, a function's body or a machine's check, whichever it comes from.
fn check_exports(program: &Program, names: &[String]) -> Result<(), Diagnostic> {
    for (file, name) in names.iter().enumerate() {
        let functions: Vec<&Function> = program
            .functions
            .iter()
            .filter(|f| f.file == file && exports(program, f))
            .collect();
        let mut declared: Vec<(String, usize)> = Vec::new();
        let mut members: Vec<&Function> = Vec::new();
        for function in &functions {
            let exported = names::wrapper_name(&function.name);
            declared.push((body(&function.name), function.line));
            declared.push((exported, function.line));
        }
        for e in program.enums.iter().filter(|e| e.file == file) {
            declared.push((format!("type {}", e.name), e.line));
        }
        for r in program.records.iter().filter(|r| r.file == file) {
            declared.push((format!("type {}", r.name), r.line));
        }
        for machine in machines(program, file) {
            // The state of a machine a `fold` feeds is the record of the
            // same name the checker declares, written once.
            if !program
                .records
                .iter()
                .any(|r| r.file == file && r.name == machine.name)
            {
                declared.push((format!("type {}", machine.name), machine.line));
            }
            declared.push((format!("check{}$", machine.name), machine.line));
            for member in machine.members() {
                let exported = camel(&member.name);
                declared.push((body(&member.name), member.line));
                declared.push((exported, member.line));
                members.push(member);
            }
        }
        let all: Vec<&Function> = functions.iter().chain(&members).copied().collect();
        let mut fed: Vec<(String, String)> = Vec::new();
        for callee in called(program, &all) {
            match &callee.body {
                Body::Runtime => {}
                // A traversal brings its machine's init and event, unless
                // the module writes them already.
                Body::Fold(traversal) => {
                    declared.push((body(&callee.name), callee.line));
                    let Traversal::Machine(traversal) = &**traversal else {
                        continue;
                    };
                    let machine = &traversal.machine;
                    let exported = machine.public && machine.file == file;
                    for name in [&traversal.init, &traversal.event] {
                        let key = (machine.name.clone(), name.clone());
                        if !exported && !fed.contains(&key) {
                            declared.push((body(name), machine.line));
                            fed.push(key);
                        }
                    }
                }
                _ => declared.push((body(&callee.name), callee.line)),
            }
        }
        // The checks and copies a module writes for its records and variants.
        for s in reached(&signature_types(&all), program) {
            let (kind, line, _) = s.declared_at();
            declared.push((format!("check{kind}$"), line));
            declared.push((format!("outer{kind}$"), line));
        }
        for (index, (declaration, line)) in declared.iter().enumerate() {
            if declared[..index]
                .iter()
                .any(|(other, _)| other == declaration)
            {
                return Err(Diagnostic::new(
                    *line,
                    format!("`{declaration}` is declared twice in the module this file becomes"),
                )
                .in_file(name));
            }
        }
    }
    Ok(())
}

/// Whether a module exports `function`: it is `pub` and not a spec
/// function, which is never written, or it is the program's `main`, which
/// the entry point calls.
pub(crate) fn exported(function: &Function) -> bool {
    !function.generic.abstract_definition()
        && ((function.public && !function.spec) || crate::run::is_main(function))
}

/// Whether a module of `program` exports `function`: one [`exported`] is, or
/// the `handle` that `serve.ts` calls.
fn exports(program: &Program, function: &Function) -> bool {
    exported(function) || handler(program).is_some_and(|(handle, _)| std::ptr::eq(handle, function))
}

/// The `handle` that serves requests, and what it takes, when the program
/// has one `accord serve` would take. Any other function of that name is an
/// ordinary one.
fn handler(program: &Program) -> Option<(&Function, HandlerSpec)> {
    let spec = crate::run::handler(program, &[], "accord build").ok()?;
    Some((&program.functions[spec.index], spec))
}

/// Whether `source` calls the helper or import `name`: the whole name, so
/// the body `fn$text$less` isn't a call of `text$less`.
fn calls_helper(source: &str, name: &str) -> bool {
    source.match_indices(&format!("{name}(")).any(|(at, _)| {
        !source[..at].ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '$'))
    })
}

/// The modules for `program`'s files, named after `names`, in their order;
/// then the runtime, when a module calls it or names a type of its, or the
/// program has a `main`; then the database, when the program uses one; then
/// the entry point, which runs `main`; then the
/// server and the entry point that serves requests with `handle`.
fn modules(program: &Program, names: &[String], openness: &[Determinacy]) -> Vec<(String, String)> {
    let program = &names::spelled(program);
    let mut out: Vec<(String, String)> = names
        .iter()
        .enumerate()
        .map(|(file, name)| {
            let stem = name.strip_suffix(".accord").unwrap_or(name);
            (format!("{stem}.ts"), module(program, names, file, openness))
        })
        .collect();
    let main = program.functions.iter().find(|f| crate::run::is_main(f));
    let rats = out.iter().any(|(_, s)| {
        s.contains("import type { Rat$ }")
            || runtime::RAT_EXPORTS
                .iter()
                .any(|name| calls_helper(s, name))
    });
    let effects = main.is_some()
        || !program.runtime_types.is_empty()
        || program.functions.iter().any(Function::is_runtime);
    if rats || effects {
        let mut code = String::new();
        if effects {
            code.push_str(runtime::RUNTIME);
        }
        if rats {
            code.push_str(include_str!("typescript/rat.ts"));
        }
        out.push((format!("{}.ts", runtime::RUNTIME_MODULE), code));
    }
    if runtime::uses_database(program) {
        out.push((
            format!("{}.ts", runtime::DATABASE_MODULE),
            runtime::DATABASE.to_string(),
        ));
    }
    if let Some(main) = main {
        let file = &names[main.file];
        let stem = file.strip_suffix(".accord").unwrap_or(file);
        out.push((
            format!("{}.ts", runtime::ENTRY_MODULE),
            runtime::entry(file, stem),
        ));
    }
    if let Some((handle, spec)) = handler(program) {
        let file = &names[handle.file];
        let stem = file.strip_suffix(".accord").unwrap_or(file);
        out.push((
            format!("{}.ts", runtime::SERVER_MODULE),
            runtime::SERVER.to_string(),
        ));
        out.push((
            format!("{}.ts", runtime::SERVE_MODULE),
            runtime::serve(file, stem, &spec),
        ));
    }
    out
}

fn module(program: &Program, names: &[String], file: usize, openness: &[Determinacy]) -> String {
    let functions: Vec<&Function> = program
        .functions
        .iter()
        .filter(|f| f.file == file && exports(program, f))
        .collect();
    let machines = machines(program, file);
    let members: Vec<&Function> = machines.iter().flat_map(|m| m.members()).collect();
    let mut out = format!(
        "// Generated by accord from {}. Do not edit.\n{HEADER}",
        names[file]
    );
    if !machines.is_empty() {
        out += MACHINE_HEADER;
    }
    if functions.iter().any(|f| expr::suspends(f)) {
        out += EFFECTS_HEADER;
    }
    for function in &functions {
        let found = openness.iter().find(|d| d.function == function.name);
        match found.map(|d| &d.openness) {
            Some(Openness::Open { .. }) => {
                out += &format!(
                    "// Open case in {}: its contract allows more than one result for some inputs.\n",
                    names::wrapper_name(&function.name)
                )
            }
            Some(Openness::Undecided { .. }) => {
                out += &format!(
                    "// Open-case search undecided in {}: whether its contract allows more than one result wasn't settled.\n",
                    names::wrapper_name(&function.name)
                )
            }
            None | Some(Openness::Determined | Openness::Blocked) => {}
        }
    }
    let mut items = Vec::new();
    let everything: Vec<&Function> = functions.iter().chain(&members).copied().collect();
    let mut written = everything.clone();
    written.extend(called(program, &everything));
    let mut text = false;
    for function in &functions {
        let (wrapper, uses_text) = wrapper(program, function, None);
        text |= uses_text;
        items.push(wrapper);
        items.push(core(function, program, &program.functions));
    }
    for machine in &machines {
        // A machine a `fold` feeds has its state declared as a record of
        // the same name and shape already.
        if !program
            .records
            .iter()
            .any(|r| r.file == file && r.name == machine.name)
        {
            items.push(state_type(machine, program));
        }
        let (check, uses_text) = state_check(program, machine);
        text |= uses_text;
        items.push(check);
        let callable = machine.functions(&program.functions);
        for member in machine.members() {
            let (wrapper, uses_text) = wrapper(program, member, Some(machine));
            text |= uses_text;
            items.push(wrapper);
            items.push(match member.machine.map(|m| m.role) {
                Some(Role::Observer) => core(member, program, &callable),
                _ => transition_core(member, machine, program, &callable),
            });
        }
    }
    // A called function's body is written into every module that calls it,
    // unexported, so no module exports an unchecked entry point. A runtime
    // function's is the runtime's, which the module imports. A `fold`'s
    // traversal needs its machine's init and event, and the observers they
    // may call, written here unless the module already exports them.
    let mut members_written: Vec<(String, String)> = machines
        .iter()
        .flat_map(|m| m.members().map(|f| (m.name.clone(), f.name.clone())))
        .collect();
    for function in called(program, &everything) {
        match &function.body {
            Body::Runtime => {}
            Body::Fold(written) => {
                let Traversal::Machine(traversal) = &**written else {
                    items.push(runtime::traversal(function, written, program));
                    continue;
                };
                let machine = &traversal.machine;
                let callable = machine.functions(&program.functions);
                for member in machine.members() {
                    let role = member.machine.map(|m| m.role);
                    let fed = member.name == traversal.init || member.name == traversal.event;
                    let key = (machine.name.clone(), member.name.clone());
                    if !(fed || role == Some(Role::Observer)) || members_written.contains(&key) {
                        continue;
                    }
                    items.push(match role {
                        Some(Role::Observer) => core(member, program, &callable),
                        _ => transition_core(member, machine, program, &callable),
                    });
                    members_written.push(key);
                }

                items.push(runtime::traversal(function, written, program));
            }
            _ => items.push(core(function, program, &program.functions)),
        }
    }
    // The checks of what exported functions take, and the copies of what
    // they return that holds an `i64`.
    let params: Vec<&Type> = functions
        .iter()
        .flat_map(|f| f.params.iter().map(|(_, t)| t))
        .collect();
    let results: Vec<&Type> = functions.iter().map(|f| &f.ret).collect();
    let (checked, copied) = (reached(&params, program), reached(&results, program));
    let named = |set: &[Structured]| -> Vec<String> {
        set.iter().map(|s| s.declared_at().0.to_string()).collect()
    };
    let (checked, copied) = (named(&checked), named(&copied));
    let mut all: Vec<&Type> = params.clone();
    all.extend(&results);
    for s in reached(&all, program) {
        let name = s.declared_at().0;
        if checked.iter().any(|n| n == name) {
            let (check, uses_text) = checker(&s, program);
            text |= uses_text;
            items.push(check);
        }
        if copied.iter().any(|n| n == name) && holds_i64(&s.ty(), program) {
            items.push(outer_copy(&s, program));
        }
    }
    if text {
        items.push(TEXT_CHECK.to_string());
    }
    // Each order a written order calls, and each one those call in turn.
    let ordered: Vec<Type> = program
        .enums
        .iter()
        .map(|e| Type::Enum(e.name.clone()))
        .chain(program.records.iter().map(|r| Type::Record(r.name.clone())))
        .collect();
    let mut written_orders: Vec<&Type> = Vec::new();
    while let Some(ty) = ordered.iter().find(|ty| {
        let (Type::Enum(name) | Type::Record(name)) = ty else {
            return false;
        };
        !written_orders.contains(ty)
            && items
                .iter()
                .any(|item| calls_helper(item, &format!("less${name}")))
    }) {
        written_orders.push(ty);
        items.extend(structured::order(ty, program));
    }
    for (call, helper) in TEXT_HELPERS
        .iter()
        .chain(&structured::HELPERS)
        .chain(&keyed::HELPERS)
    {
        if items
            .iter()
            .any(|item| calls_helper(item, call.trim_end_matches('(')))
        {
            items.push(helper.to_string());
        }
    }
    let mut types = type_items(program, names, file, &written, &items);
    types.append(&mut items);
    items = types;
    // What the module takes from the runtime, first.
    let imported = |exports: &[&'static str]| -> Vec<&'static str> {
        let mut used: Vec<&str> = exports
            .iter()
            .filter(|name| items.iter().any(|item| calls_helper(item, name)))
            .copied()
            .collect();
        used.sort_unstable();
        used
    };
    let used = imported(&[&runtime::EXPORTS[..], &runtime::RAT_EXPORTS].concat());
    let mut from_runtime = String::new();
    if items.iter().any(|s| s.contains("Rat$")) {
        from_runtime += "import type { Rat$ } from \"./accord-runtime.ts\";\n";
    }
    let (databases, mut types): (Vec<&str>, Vec<&str>) = program
        .runtime_types
        .iter()
        .map(|t| t.name.as_str())
        .partition(|name| *name == runtime::DATABASE_TYPE);
    if types
        .iter()
        .any(|name| items.iter().any(|item| item.contains(name)))
    {
        types.sort_unstable();
        from_runtime += &format!(
            "import type {{ {} }} from \"./{}.ts\";\n",
            types.join(", "),
            runtime::RUNTIME_MODULE
        );
    }
    if !used.is_empty() {
        from_runtime += &format!(
            "import {{ {} }} from \"./{}.ts\";\n",
            used.join(", "),
            runtime::RUNTIME_MODULE
        );
    }
    if databases
        .iter()
        .any(|name| items.iter().any(|item| names_type(item, name)))
    {
        from_runtime += &format!(
            "import type {{ {} }} from \"./{}.ts\";\n",
            runtime::DATABASE_TYPE,
            runtime::DATABASE_MODULE
        );
    }
    let used = imported(&runtime::DATABASE_EXPORTS);
    if !used.is_empty() {
        from_runtime += &format!(
            "import {{ {} }} from \"./{}.ts\";\n",
            used.join(", "),
            runtime::DATABASE_MODULE
        );
    }
    if !from_runtime.is_empty() {
        items.insert(0, from_runtime);
    }
    for item in items {
        out += "\n";
        out += &item;
    }
    out
}

/// The types a module declares and imports: its file's own, and those its
/// functions, the ones it copies (`written`) and their bodies, in `items`,
/// name.
fn type_items(
    program: &Program,
    names: &[String],
    file: usize,
    written: &[&Function],
    items: &[String],
) -> Vec<String> {
    let mut types = signature_types(written);
    for record in program.records.iter().filter(|r| r.file == file) {
        types.extend(record.fields.iter().map(|(_, t)| t));
    }
    for e in program.enums.iter().filter(|e| e.file == file) {
        types.extend(e.fields.iter().flatten().map(|(_, t)| t));
    }
    for machine in machines(program, file) {
        types.extend(machine.state.iter().map(|(_, t)| t));
    }
    // A body can say a type no signature here has.
    let enums = program.enums.iter().map(|e| Type::Enum(e.name.clone()));
    let records = program.records.iter().map(|r| Type::Record(r.name.clone()));
    let said: Vec<Type> = enums
        .chain(records)
        .filter(|ty| {
            let (Type::Enum(name) | Type::Record(name)) = ty else {
                return false;
            };
            let within = names::inside(name);
            items
                .iter()
                .any(|item| names_type(item, name) || names_type(item, &within))
        })
        .collect();
    types.extend(&said);
    let structures = reached(&types, program);
    for s in &structures {
        types.extend(s.field_types());
    }
    let mut out = Vec::new();
    let imports = imports(program, names, file, &types);
    if !imports.is_empty() {
        out.push(imports);
    }
    for e in program.enums.iter().filter(|e| e.file == file) {
        if e.has_fields() {
            out.extend(declarations(&Structured::Enum(e), program, true));
            continue;
        }
        let values: Vec<String> = e.variants.iter().map(|v| string(&e.text(v))).collect();
        out.push(format!(
            "export type {} = {};\n",
            e.name,
            values.join(" | ")
        ));
    }
    for r in program.records.iter().filter(|r| r.file == file) {
        out.extend(declarations(&Structured::Record(r), program, true));
    }
    // Another file's type that holds an `i64` gets its body's declaration
    // here too, unexported.
    for s in structures {
        if s.declared_at().2 != file {
            out.extend(declarations(&s, program, false));
        }
    }
    out
}

/// Whether `source` names the type `name`: the whole name, and not the enum
/// of a variant, as in the text of a `requires`.
fn names_type(source: &str, name: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    source.match_indices(name).any(|(at, _)| {
        !source[..at].ends_with(part)
            && !source[at + name.len()..].starts_with(|c| part(c) || c == '.')
    })
}

/// The types `functions` take and return.
fn signature_types<'a>(functions: &[&'a Function]) -> Vec<&'a Type> {
    functions
        .iter()
        .flat_map(|f| f.params.iter().map(|(_, t)| t).chain([&f.ret]))
        .collect()
}

/// Every function `functions` call, directly or not, that isn't among them,
/// in program order. A `fold` calls its machine's init and event, and so
/// what they call.
fn called<'a>(program: &'a Program, functions: &[&Function]) -> Vec<&'a Function> {
    let mut names: Vec<String> = Vec::new();
    let mut pending: Vec<String> = functions
        .iter()
        .flat_map(|f| crate::check::body_callees(f))
        .collect();
    while let Some(name) = pending.pop() {
        if names.contains(&name) || functions.iter().any(|f| f.name == name) {
            continue;
        }
        if let Some(callee) = program.functions.iter().find(|f| f.name == name) {
            pending.extend(crate::check::body_callees(callee));
            if let Body::Fold(traversal) = &callee.body {
                match &**traversal {
                    Traversal::Machine(traversal) => {
                        let fed = traversal.machine.members().filter(|member| {
                            member.name == traversal.init
                                || member.name == traversal.event
                                || member.machine.is_some_and(|m| m.role == Role::Observer)
                        });
                        pending.extend(fed.flat_map(crate::check::body_callees));
                    }
                    // `body_callees` gives its step and what `until` calls.
                    Traversal::State(_) => {}
                }
            }
        }
        names.push(name);
    }
    program
        .functions
        .iter()
        .filter(|f| names.contains(&f.name))
        .collect()
}

/// Types used by signatures, copied bodies and structured fields.
fn imports(program: &Program, names: &[String], file: usize, types: &[&Type]) -> String {
    let mut by_file: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut pending: Vec<&Type> = types.to_vec();
    while let Some(ty) = pending.pop() {
        let (name, owner) = match ty {
            Type::List(element) | Type::Set(element) => {
                pending.push(element);
                continue;
            }
            Type::Map(key, value) => {
                pending.extend([&**key, &**value]);
                continue;
            }
            Type::Enum(name) => (name, enumeration(program, name).map(|e| e.file)),
            Type::Record(name) => (
                name,
                program
                    .records
                    .iter()
                    .find(|r| r.name == *name)
                    .map(|r| r.file),
            ),
            _ => continue,
        };
        if let Some(owner) = owner
            && owner != file
        {
            let stem = names[owner]
                .strip_suffix(".accord")
                .unwrap_or(&names[owner]);
            by_file.entry(stem).or_default().push(name);
        }
    }
    let mut out = String::new();
    for (stem, mut types) in by_file {
        types.sort_unstable();
        types.dedup();
        // Each imported package sits one level below the root.
        let path = match names[file].split_once('/') {
            Some((package, _)) => match stem.split_once('/') {
                Some((other, local)) if package == other => format!("./{local}"),
                _ => format!("../{stem}"),
            },
            None => format!("./{stem}"),
        };
        out += &format!(
            "import type {{ {} }} from {};\n",
            types.join(", "),
            string(&format!("{path}.js"))
        );
    }
    out
}

fn enumeration<'a>(program: &'a Program, name: &str) -> Option<&'a Enum> {
    program.enums.iter().find(|e| e.name == name)
}

/// A body's name, parameters and result; the result in a `Promise` when the
/// function `waits`.
fn signature(function: &Function, name: &str, program: &Program, waits: bool) -> String {
    let params: Vec<String> = function
        .params
        .iter()
        .map(|(n, t)| format!("{}: {}", local(n), inner(t, program)))
        .collect();
    let ret = inner(&function.ret, program);
    let ret = if waits {
        format!("{}<{ret}>", global("Promise", program))
    } else {
        ret
    };
    format!("{name}({}): {ret}", params.join(", "))
}

/// The body of an init or event, unexported: it takes the state's fields,
/// for an event, then its own parameters, and returns the next state.
fn transition_core(
    function: &Function,
    machine: &Machine,
    program: &Program,
    functions: &[Function],
) -> String {
    let skip = match function.machine {
        Some(member) if member.role == Role::Init => member.state,
        _ => 0,
    };
    let params: Vec<String> = function.params[skip..]
        .iter()
        .map(|(n, t)| format!("{}: {}", local(n), inner(t, program)))
        .collect();
    let code = Scope {
        params: &function.params,
        context: Context::Code,
        functions,
        program,
        renamed: &[],
        indices: &[],
        known: &Known::new(),
    };
    let mut out = format!(
        "function {}({}): {} {{\n",
        body(&function.name),
        params.join(", "),
        machine.name
    );
    match &function.body {
        Body::Runtime | Body::Fold(_) => {
            unreachable!("`accord build` refuses a program with a runtime declaration")
        }
        Body::Expr(body) => out += &transition(&code, machine, body, "  "),
        Body::Decide(rows, _) => {
            let mut known = Known::new();
            for row in rows {
                let code = Scope {
                    known: &known,
                    ..code
                };
                let Some(condition) = &row.condition else {
                    out += &transition(&code, machine, &row.result, "  ");
                    continue;
                };
                out += &branch(&code, machine, condition, &row.result, "  ");
                known = code.outcomes(condition).1;
            }
            if rows.last().is_some_and(|row| row.condition.is_some()) {
                out += &format!(
                    "  throw new Error({});\n",
                    string(&format!("{}: no row matched", camel(&function.name)))
                );
            }
        }
    }
    out + "}\n"
}

/// The statements that return the state an `if`, a `let` or a `next` ends
/// in.
fn transition(code: &Scope, machine: &Machine, expr: &Expr, indent: &str) -> String {
    match expr {
        Expr::Let(name, ty, value, rest, _) => {
            let (inner, value_want) = code.binding(name, ty.as_ref());
            format!(
                "{indent}const {} = {};\n",
                local(name),
                code.constant(value, ty.as_ref(), value_want)
            ) + &inner.with(|scope| transition(scope, machine, rest, indent))
        }
        Expr::If(condition, then, otherwise) => {
            branch(code, machine, condition, then, indent)
                + &code.assuming(condition, false, |scope| {
                    transition(scope, machine, otherwise, indent)
                })
        }
        Expr::Next(fields, _) => {
            format!("{indent}return {};\n", state_object(code, machine, fields))
        }
        _ => unreachable!("`check` ends every init and event in a `next`"),
    }
}

/// `if (condition)` and what returns the state `then` ends in.
fn branch(code: &Scope, machine: &Machine, condition: &Expr, then: &Expr, indent: &str) -> String {
    let test = code.bare(condition, None);
    code.assuming(condition, true, |scope| match then {
        Expr::Next(fields, _) => format!(
            "{indent}if ({test}) return {};\n",
            state_object(scope, machine, fields)
        ),
        _ => format!(
            "{indent}if ({test}) {{\n{}{indent}}}\n",
            transition(scope, machine, then, &format!("{indent}  "))
        ),
    })
}

/// The state as an object literal, every field in the state's order.
fn state_object(code: &Scope, machine: &Machine, fields: &[(String, Expr)]) -> String {
    let parts: Vec<String> = fields
        .iter()
        .zip(&machine.state)
        .map(|((_, value), (field, ty))| {
            let want = match ty {
                Type::Int(width) => Some(*width),
                _ => None,
            };
            let value = code.bare(value, want);
            let value = if *ty == Type::Int(Width::I64) {
                format!("Number({value})")
            } else {
                value
            };
            format!("{}: {value}", camel(field))
        })
        .collect();
    format!("{{ {} }}", parts.join(", "))
}

/// The function's body, unexported; it may call `functions`.
fn core(function: &Function, program: &Program, functions: &[Function]) -> String {
    let name = body(&function.name);
    let code = Scope {
        params: &function.params,
        context: Context::Code,
        functions,
        program,
        renamed: &[],
        indices: &[],
        known: &Known::new(),
    };
    let want = match function.ret {
        Type::Int(width) => Some(width),
        _ => None,
    };
    let waits = expr::suspends(function);
    let out = format!(
        "{}function {} {{\n",
        if waits { "async " } else { "" },
        signature(function, &name, program, waits)
    );
    let no_row = match &function.body {
        Body::Decide(rows, _) if rows.last().is_some_and(|row| row.condition.is_some()) => {
            Some(format!(
                "throw new Error({});",
                string(&format!("{}: no row matched", camel(&function.name)))
            ))
        }
        _ => None,
    };
    if tail::loops(function) {
        let looped = tail::looped(&code, function, want, no_row);
        return out + &expr::owned(function, &looped) + "}\n";
    }
    let mut body = String::new();
    match &function.body {
        Body::Runtime | Body::Fold(_) => {
            unreachable!("`accord build` refuses a program with a runtime declaration")
        }
        Body::Expr(expr) => body += &format!("  return {};\n", code.bare(expr, want)),
        Body::Decide(rows, _) => {
            let mut known = Known::new();
            for row in rows {
                let code = Scope {
                    known: &known,
                    ..code
                };
                let Some(condition) = &row.condition else {
                    body += &format!("  return {};\n", code.bare(&row.result, want));
                    continue;
                };
                let result = code.assuming(condition, true, |scope| scope.bare(&row.result, want));
                body += &format!("  if ({}) return {result};\n", code.bare(condition, None));
                known = code.outcomes(condition).1;
            }
            if let Some(no_row) = no_row {
                body += &format!("  {no_row}\n");
            }
        }
    }
    out + &expr::owned(function, &body) + "}\n"
}
