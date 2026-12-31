//! Resolves capabilities before any name or type is checked. Each operation
//! becomes a function: a capability's has its contract and no body, as a
//! caller knows it, and a provider's has a body that must prove that
//! contract. So a caller's obligations never name a provider. Each `bind` and
//! each example's `with` becomes the bindings of the capabilities it reaches.

use std::collections::BTreeMap;

use super::{Reach, body_callees};
use crate::Diagnostic;
use crate::syntax::{
    Binder, Body, Capability, ClauseKind, Expr, Function, Generics, Operation, Program, Provider,
    ProviderBinding, Record, Site, Type, With, operation_name,
};

/// A rejection, with the index of the file it is in.
type Rejected = (Diagnostic, usize);

/// What a stateful provider's operation gives, as its source writes it.
const REPLY: &str = "Reply";

/// The built-in record's name in the program. No declaration can have it:
/// `std` holds no record, and no package may be called so.
const REPLY_RECORD: &str = "std.Reply";
const REPLY_STATE: &str = "state";
const REPLY_VALUE: &str = "value";

/// Names no capability, provider or bundle can have: a type's or a word's
/// meaning is built in.
const TAKEN: [&str; 11] = [
    "Bool", "Rat", "Text", "Bytes", "List", "Map", "Set", "u8", "i32", "i64", REPLY,
];

/// The package a declaration is named after, empty for the root package's.
fn package(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(package, _)| package)
}

/// `name`, as the declarations of `package` write it.
fn within<'a>(name: &'a str, package: &str) -> &'a str {
    name.strip_prefix(package)
        .and_then(|rest| rest.strip_prefix('.'))
        .unwrap_or(name)
}

fn reject<T>(line: usize, file: usize, message: impl Into<String>) -> Result<T, Rejected> {
    Err((Diagnostic::new(line, message), file))
}

/// Makes `program`'s operations functions and resolves every call of one, and
/// every binding. After it, no capability or provider holds an operation.
pub(super) fn resolve(program: &mut Program, reach: &[Reach]) -> Result<(), Rejected> {
    check_names(program)?;
    let resolver = Resolver::new(program, reach);
    let mut operations = resolver.capabilities(program)?;
    let implementations = resolver.providers(program, &operations)?;
    let replies = program.providers.iter().find(|p| p.state.is_some());
    if let Some(provider) = replies {
        program.records.push(reply(provider));
    }
    for function in &mut program.functions {
        resolver.function(function)?;
    }
    for machine in &mut program.machines {
        for member in machine
            .inits
            .iter_mut()
            .chain(&mut machine.events)
            .chain(&mut machine.observers)
        {
            resolver.function(member)?;
        }
        for clause in &mut machine.invariants {
            resolver.expr(&mut clause.expr, None, machine.file)?;
        }
    }
    for example in &mut program.examples {
        let file = example.file;
        for (_, arg) in &mut example.args {
            resolver.expr(arg, None, file)?;
        }
        resolver.expr(&mut example.expected, None, file)?;
        for binding in example.with.iter_mut().flat_map(|w| &mut w.bindings) {
            resolver.state(binding, file)?;
        }
    }
    for example in &mut program.machine_examples {
        for step in &mut example.steps {
            resolver.expr(step, None, example.file)?;
        }
        resolver.expr(&mut example.gives, None, example.file)?;
    }
    for bundle in &mut program.bundles {
        for binding in &mut bundle.bindings {
            resolver.state(binding, bundle.file)?;
        }
    }
    operations.extend(implementations);
    program.functions.extend(operations);
    for capability in &mut program.capabilities {
        capability.operations.clear();
    }
    for provider in &mut program.providers {
        provider.operations.clear();
    }
    bind(program)
}

/// Each capability's, provider's and bundle's name once, among every
/// declaration of the program.
fn check_names(program: &Program) -> Result<(), Rejected> {
    let mut taken: Vec<&str> = program
        .runtime_types
        .iter()
        .map(|t| t.name.as_str())
        .chain(program.enums.iter().map(|e| e.name.as_str()))
        .chain(program.records.iter().map(|r| r.name.as_str()))
        .chain(program.functions.iter().map(|f| f.name.as_str()))
        .chain(program.machines.iter().map(|m| m.name.as_str()))
        .collect();
    let declared = program
        .capabilities
        .iter()
        .map(|c| (&c.name, c.line, c.file))
        .chain(program.providers.iter().map(|p| (&p.name, p.line, p.file)))
        .chain(program.bundles.iter().map(|b| (&b.name, b.line, b.file)));
    for (name, line, file) in declared {
        let local = within(name, package(name));
        let effect = crate::syntax::Effect::ALL.iter().any(|e| e.name() == local);
        if effect || TAKEN.contains(&local) {
            return reject(line, file, format!("`{local}` is already defined"));
        }
        if taken.contains(&name.as_str()) {
            return reject(line, file, format!("`{name}` is declared more than once"));
        }
        taken.push(name);
    }
    Ok(())
}

/// `record Reply<S, V> { state: S, value: V }`, placed at the provider that
/// first needs it.
fn reply(provider: &Provider) -> Record {
    let binder = |index: usize, name: &str| Binder {
        name: name.to_string(),
        bound: None,
        index,
        owner: REPLY_RECORD.to_string(),
    };
    let params = vec![binder(0, "S"), binder(1, "V")];
    let field = |name: &str, at: usize| {
        let ty = Type::Parameter(Box::new(params[at].clone()));
        (name.to_string(), ty)
    };
    let fields = vec![field(REPLY_STATE, 0), field(REPLY_VALUE, 1)];
    Record {
        generic: Generics {
            params,
            instance: None,
        },
        name: REPLY_RECORD.to_string(),
        public: true,
        fields,
        line: provider.line,
        file: provider.file,
    }
}

/// `expr`'s `result`, a `Reply` in a stateful provider, read as the value a
/// caller gets.
fn read_value(expr: &mut Expr) {
    if let Expr::Name(name, line) = expr
        && name == "result"
    {
        let line = *line;
        let reply = std::mem::replace(expr, Expr::Bool(false));
        *expr = Expr::Field(Box::new(reply), None, REPLY_VALUE.to_string(), line);
        return;
    }
    expr.children_mut().into_iter().for_each(read_value);
}

/// Names every `Reply { … }` in `expr` as the built-in record.
fn name_replies(expr: &mut Expr, package: &str) {
    if let Expr::Record(name, ..) = expr
        && within(name, package) == REPLY
    {
        *name = REPLY_RECORD.to_string();
    }
    for child in expr.children_mut() {
        name_replies(child, package);
    }
}

fn body_expressions(body: &mut Body) -> Vec<&mut Expr> {
    match body {
        Body::Runtime | Body::Fold(_) => Vec::new(),
        Body::Expr(body) => vec![body],
        Body::Decide(rows, _) => rows
            .iter_mut()
            .flat_map(|row| row.condition.iter_mut().chain([&mut row.result]))
            .collect(),
    }
}

/// What an operation's name can mean where it is called.
struct Resolver<'a> {
    reach: &'a [Reach],
    /// Each capability's operations, by name.
    operations: BTreeMap<String, Vec<String>>,
    /// The names functions are declared by.
    functions: Vec<String>,
}

/// The function a call is in: its name, its package and the capabilities it
/// lists.
struct Caller<'c> {
    name: &'c str,
    package: &'c str,
    capabilities: &'c [String],
}

impl<'a> Resolver<'a> {
    fn new(program: &Program, reach: &'a [Reach]) -> Self {
        Resolver {
            reach,
            operations: program
                .capabilities
                .iter()
                .map(|c| {
                    let names = c.operations.iter().map(|o| o.name.clone()).collect();
                    (c.name.clone(), names)
                })
                .collect(),
            functions: program.functions.iter().map(|f| f.name.clone()).collect(),
        }
    }

    /// Rejects a name in an effect list or `needs` that no capability has.
    fn known(&self, name: &str, line: usize, file: usize) -> Result<(), Rejected> {
        if self.operations.contains_key(name) {
            return Ok(());
        }
        reject(
            line,
            file,
            format!(
                "`{name}` isn't an effect or a capability: an effect is one of {}",
                crate::syntax::Effect::list()
            ),
        )
    }

    /// The capabilities' operations as functions a caller knows by contract.
    fn capabilities(&self, program: &Program) -> Result<Vec<Function>, Rejected> {
        let mut out = Vec::new();
        for capability in &program.capabilities {
            check_witness(program, capability)?;
            for operation in &capability.operations {
                let builtin = super::keyed::BUILT_IN.contains(&operation.name.as_str())
                    || crate::rat::BUILT_INS.contains(&operation.name.as_str());
                if builtin {
                    return reject(
                        operation.line,
                        operation.file,
                        format!("`{}` is a built-in function", operation.name),
                    );
                }
                let mut function = operation.clone();
                function.name = operation_name(&capability.name, &operation.name);
                function.capabilities = vec![capability.name.clone()];
                function.operation = Some(Operation {
                    capability: capability.name.clone(),
                    provider: None,
                });
                self.function(&mut function)?;
                out.push(function);
            }
        }
        Ok(out)
    }

    /// The providers' operations as functions that prove the contracts of
    /// `operations`, the capabilities'.
    fn providers(
        &self,
        program: &Program,
        operations: &[Function],
    ) -> Result<Vec<Function>, Rejected> {
        let mut out = Vec::new();
        for provider in &program.providers {
            let (line, file) = (provider.line, provider.file);
            let Some(capability) = program
                .capabilities
                .iter()
                .find(|c| c.name == provider.capability)
            else {
                return reject(
                    line,
                    file,
                    format!("unknown capability `{}`", provider.capability),
                );
            };
            for need in &provider.needs {
                self.known(need, line, file)?;
                if *need == capability.name {
                    return reject(
                        line,
                        file,
                        format!(
                            "`{}` needs `{need}`, the capability it provides",
                            provider.name
                        ),
                    );
                }
            }
            if let Some(extra) = provider
                .operations
                .iter()
                .find(|o| capability.operations.iter().all(|c| c.name != o.name))
            {
                return reject(
                    extra.line,
                    file,
                    format!("`{}` has no operation `{}`", capability.name, extra.name),
                );
            }
            for declared in &capability.operations {
                let Some(own) = provider.operations.iter().find(|o| o.name == declared.name) else {
                    return reject(
                        line,
                        file,
                        format!(
                            "`{}` doesn't provide `{}`, an operation of `{}`",
                            provider.name, declared.name, capability.name
                        ),
                    );
                };
                let contract = operations
                    .iter()
                    .find(|f| f.name == operation_name(&capability.name, &declared.name))
                    .expect("each capability's operation is a function");
                out.push(self.implementation(program, provider, own, contract)?);
            }
        }
        Ok(out)
    }

    /// `own`, `provider`'s operation, as a function that must prove
    /// `contract`, the capability's.
    fn implementation(
        &self,
        program: &Program,
        provider: &Provider,
        own: &Function,
        contract: &Function,
    ) -> Result<Function, Rejected> {
        let package = package(&provider.name);
        let mut function = own.clone();
        let mut gives = contract.ret.clone();
        if let Some((_, state)) = &provider.state {
            if let Some(line) = declares_reply(program, package) {
                return reject(
                    provider.line,
                    provider.file,
                    format!(
                        "`{}` keeps a state, which it gives in a built-in `{REPLY}`, but line {line} of its package declares another `{REPLY}`",
                        provider.name
                    ),
                );
            }
            gives = Type::Apply(REPLY_RECORD.to_string(), vec![state.clone(), gives]);
            if let Type::Apply(name, _) = &mut function.ret
                && within(name, package) == REPLY
            {
                *name = REPLY_RECORD.to_string();
            }
            for expr in body_expressions(&mut function.body) {
                name_replies(expr, package);
            }
        }
        if function.params != contract.params || function.ret != gives {
            let params: Vec<String> = contract
                .params
                .iter()
                .map(|(name, ty)| format!("{name}: {}", ty.name()))
                .collect();
            return reject(
                own.line,
                own.file,
                format!(
                    "`{}` provides `{}`, so its operation is `fn {}({}) -> {}`",
                    provider.name,
                    provider.capability,
                    own.name,
                    params.join(", "),
                    gives.name().replace(REPLY_RECORD, REPLY)
                ),
            );
        }
        function.name = operation_name(&provider.name, &own.name);
        function.capabilities.clone_from(&provider.needs);
        function.effects.clone_from(&provider.effects);
        function.operation = Some(Operation {
            capability: provider.capability.clone(),
            provider: Some(provider.name.clone()),
        });
        // The contract's calls were resolved where it was written.
        self.function(&mut function)?;
        function.clauses.clone_from(&contract.clauses);
        for clause in &mut function.clauses {
            // The clause is the capability's, maybe of another file: what
            // fails is this operation.
            clause.line = own.line;
            clause.expr.relocate(own.line);
            if provider.state.is_some() && clause.kind == ClauseKind::Ensures {
                read_value(&mut clause.expr);
            }
        }
        if let Some(state) = &provider.state {
            function.params.insert(0, state.clone());
        }
        Ok(function)
    }

    /// Resolves the calls in `function`'s clauses and body.
    fn function(&self, function: &mut Function) -> Result<(), Rejected> {
        for name in &function.capabilities {
            self.known(name, function.line, function.file)?;
        }
        // An operation is named after its owner, which its package names.
        let owner = function
            .operation
            .as_ref()
            .map_or(function.name.as_str(), |o| {
                o.provider.as_ref().unwrap_or(&o.capability).as_str()
            });
        let caller = Caller {
            name: &function.name,
            package: package(owner),
            capabilities: &function.capabilities,
        };
        for clause in &mut function.clauses {
            self.expr(&mut clause.expr, Some(&caller), function.file)?;
        }
        for expr in body_expressions(&mut function.body) {
            self.expr(expr, Some(&caller), function.file)?;
        }
        Ok(())
    }

    fn state(&self, binding: &mut ProviderBinding, file: usize) -> Result<(), Rejected> {
        match &mut binding.state {
            Some(state) => self.expr(state, None, file),
            None => Ok(()),
        }
    }

    /// Names each operation `expr` calls after its capability. `caller` is
    /// the function it is in, if it is in one that may call any.
    fn expr(&self, expr: &mut Expr, caller: Option<&Caller>, file: usize) -> Result<(), Rejected> {
        match expr {
            Expr::Construct(owner, member, args, site) => {
                if let Some(operations) = self.operations.get(owner) {
                    if !operations.contains(member) {
                        return reject(
                            site.line,
                            file,
                            format!("`{owner}` has no operation `{member}`"),
                        );
                    }
                    let name = operation_name(owner, member);
                    if let Some(caller) = caller
                        && !caller.capabilities.contains(owner)
                    {
                        return missing(caller, &name, owner, site.line, file);
                    }
                    *expr = Expr::Call(name, std::mem::take(args), site.clone());
                } else {
                    // A variant's value is one wherever it is written, so
                    // nothing later sees more than its line.
                    *site = Site::at(site.line);
                }
            }
            Expr::Call(name, _, site) => {
                if let Some(caller) = caller
                    && let Some(resolved) = self.called(name, caller, site.line, file)?
                {
                    *name = resolved;
                }
            }
            _ => {}
        }
        for child in expr.children_mut() {
            self.expr(child, caller, file)?;
        }
        Ok(())
    }

    /// The operation the call `name(…)` in `caller` means, or none when it is
    /// a function's.
    fn called(
        &self,
        name: &str,
        caller: &Caller,
        line: usize,
        file: usize,
    ) -> Result<Option<String>, Rejected> {
        let short = within(name, caller.package);
        if short.contains('.') {
            return Ok(None);
        }
        let has = |capability: &String| {
            self.operations
                .get(capability)
                .is_some_and(|operations| operations.iter().any(|o| o == short))
        };
        let owners: Vec<&String> = caller.capabilities.iter().filter(|c| has(c)).collect();
        // Another package's function isn't in view by its bare name.
        let function = package(name) == caller.package && self.functions.iter().any(|f| f == name);
        match owners[..] {
            [] if function => Ok(None),
            [] => match self
                .operations
                .keys()
                .find(|c| self.sees(caller.package, c) && has(c))
            {
                Some(owner) => missing(caller, short, owner, line, file),
                None => Ok(None),
            },
            [owner] if !function => Ok(Some(operation_name(owner, short))),
            [first, ..] => {
                let mut meanings: Vec<String> = owners
                    .iter()
                    .map(|owner| format!("`{}`", operation_name(owner, short)))
                    .collect();
                if function {
                    meanings.push(format!("the function `{short}`"));
                }
                reject(
                    line,
                    file,
                    format!(
                        "`{short}` is ambiguous here: it can be {}; write `{}(…)`",
                        meanings.join(" or "),
                        operation_name(first, short)
                    ),
                )
            }
        }
    }

    /// Whether the declarations of `package` can name `capability`.
    fn sees(&self, from: &str, capability: &str) -> bool {
        let declared = package(capability);
        declared == from
            || self
                .reach
                .iter()
                .any(|r| r.package == from && r.uses.iter().any(|u| u == declared))
    }
}

fn missing<T>(
    caller: &Caller,
    operation: &str,
    capability: &str,
    line: usize,
    file: usize,
) -> Result<T, Rejected> {
    reject(
        line,
        file,
        format!(
            "`{}` calls `{operation}`, which uses `{capability}`: add it to `{}`'s effects",
            caller.name, caller.name
        ),
    )
}

/// The line `package` declares a record or a generic type called `Reply` on.
/// An enum without parameters, as the `Reply` a server's `handle` gives, is
/// told apart by how it is written.
fn declares_reply(program: &Program, package: &str) -> Option<usize> {
    let own = |name: &str| self::package(name) == package && within(name, package) == REPLY;
    let records = program.records.iter().filter(|r| own(&r.name));
    let enums = program
        .enums
        .iter()
        .filter(|e| own(&e.name) && !e.generic.params.is_empty());
    records.map(|r| r.line).chain(enums.map(|e| e.line)).next()
}

/// Rejects a capability that promises an `ensures` no provider of its package
/// proves: nothing would show that a result can meet it, and one none can
/// meet would prove anything of its callers.
fn check_witness(program: &Program, capability: &Capability) -> Result<(), Rejected> {
    let promise = capability
        .operations
        .iter()
        .flat_map(|o| &o.clauses)
        .find(|c| c.kind == ClauseKind::Ensures);
    let own = package(&capability.name);
    let witnessed = program
        .providers
        .iter()
        .any(|p| p.capability == capability.name && package(&p.name) == own);
    match promise {
        Some(clause) if !witnessed => reject(
            clause.line,
            capability.file,
            format!(
                "`{}` promises `{}`, but its package has no provider that proves it: declare one, which shows that the promise can be kept",
                capability.name, clause.text
            ),
        ),
        _ => Ok(()),
    }
}

/// Checks every bundle, then gives each `bind` and each example the bindings
/// it reaches.
fn bind(program: &mut Program) -> Result<(), Rejected> {
    for bundle in &program.bundles {
        let given = given(program, &[], &bundle.bindings, bundle.line, bundle.file)?;
        let (line, file) = (bundle.line, bundle.file);
        check_cycles(program, &given, &bundle.bindings, line, file, &bundle.name)?;
    }
    if let Some(second) = program.binds.get(1) {
        return reject(
            second.line,
            second.file,
            "a program has one `bind main`: combine bundles in it, `with First, Second`",
        );
    }
    let mut binds = std::mem::take(&mut program.binds);
    for bind in &mut binds {
        let (line, file) = (bind.line, bind.file);
        let Some(main) = program.functions.iter().find(|f| f.name == bind.function) else {
            return reject(
                line,
                file,
                format!("`bind` names `{}`, which isn't declared", bind.function),
            );
        };
        let given = given(program, &bind.with.bundles, &bind.with.bindings, line, file)?;
        if let Some(stateful) = given.iter().find(|b| b.state.is_some()) {
            return reject(
                line,
                file,
                format!(
                    "`{}` keeps a state, and only an example can bind such a provider yet",
                    stateful.provider
                ),
            );
        }
        bind.with = reached(program, main, given, &bind.with, line, file)?;
    }
    program.binds = binds;
    let mut examples = std::mem::take(&mut program.examples);
    for example in &mut examples {
        let (line, file) = (example.line, example.file);
        let function = program
            .functions
            .iter()
            .find(|f| f.name == example.function);
        let Some(with) = &example.with else {
            if let Some(function) = function
                && let Some(capability) = function.capabilities.first()
            {
                return reject(
                    line,
                    file,
                    format!(
                        "`{}` uses `{capability}`: write which provider the example runs with, as `with {{ {capability} = … }}` or a bundle's name",
                        function.name
                    ),
                );
            }
            continue;
        };
        let given = given(program, &with.bundles, &with.bindings, line, file)?;
        check_cycles(
            program,
            &given,
            &with.bindings,
            line,
            file,
            &example.function,
        )?;
        let Some(function) = function else {
            // Checking the example's call reports it.
            continue;
        };
        let with = reached(program, function, given, with, line, file)?;
        check_closed(program, function, &with, line, file)?;
        example.with = Some(with);
    }
    program.examples = examples;
    Ok(())
}

/// Rejects a cycle among the needs of `bindings`, reached or not. They can
/// leave a need to another bundle.
fn check_cycles(
    program: &Program,
    given: &[ProviderBinding],
    bindings: &[ProviderBinding],
    line: usize,
    file: usize,
    from: &str,
) -> Result<(), Rejected> {
    for binding in bindings {
        Closure::new(program, given, line, file, from, true).reach(&binding.capability)?;
    }
    Ok(())
}

/// The bindings of `bundles` and those written in place, each checked, and
/// each capability bound once.
fn given(
    program: &Program,
    bundles: &[String],
    in_place: &[ProviderBinding],
    line: usize,
    file: usize,
) -> Result<Vec<ProviderBinding>, Rejected> {
    // Each binding with the bundle it comes from.
    let mut all: Vec<(&ProviderBinding, Option<&str>)> =
        in_place.iter().map(|b| (b, None)).collect();
    for (index, name) in bundles.iter().enumerate() {
        if bundles[..index].contains(name) {
            return reject(line, file, format!("`{name}` is listed twice"));
        }
        let Some(bundle) = program.bundles.iter().find(|b| b.name == *name) else {
            return reject(line, file, format!("unknown bundle `{name}`"));
        };
        all.extend(bundle.bindings.iter().map(|b| (b, Some(name.as_str()))));
    }
    for (index, (binding, bundle)) in all.iter().enumerate() {
        // A bundle's own check reports what is wrong inside it.
        let line = bundle.map_or(binding.line, |_| line);
        check_binding(program, binding, line, file)?;
        if let Some((_, other)) = all[..index]
            .iter()
            .find(|(b, _)| b.capability == binding.capability)
        {
            let whose = match (other, bundle) {
                (Some(first), Some(second)) if first != second => {
                    format!(": by `{first}` and by `{second}`")
                }
                _ => String::new(),
            };
            return reject(
                line,
                file,
                format!("`{}` is bound twice{whose}", binding.capability),
            );
        }
    }
    Ok(all.into_iter().map(|(b, _)| b.clone()).collect())
}

fn check_binding(
    program: &Program,
    binding: &ProviderBinding,
    line: usize,
    file: usize,
) -> Result<(), Rejected> {
    let (capability, name) = (&binding.capability, &binding.provider);
    if program.capabilities.iter().all(|c| c.name != *capability) {
        return reject(line, file, format!("unknown capability `{capability}`"));
    }
    let Some(provider) = program.providers.iter().find(|p| p.name == *name) else {
        return reject(line, file, format!("unknown provider `{name}`"));
    };
    if provider.capability != *capability {
        return reject(
            line,
            file,
            format!(
                "`{name}` provides `{}`, not `{capability}`",
                provider.capability
            ),
        );
    }
    match (&provider.state, &binding.state) {
        (Some((_, ty)), None) => reject(
            line,
            file,
            format!(
                "`{name}` keeps a `{}`: give its first state, `{name}(…)`",
                ty.name()
            ),
        ),
        (None, Some(_)) => reject(
            line,
            file,
            format!("`{name}` keeps no state: write `{name}`"),
        ),
        _ => Ok(()),
    }
}

/// The bindings `function` reaches: those of the capabilities it lists, and
/// of what their providers need.
fn reached(
    program: &Program,
    function: &Function,
    given: Vec<ProviderBinding>,
    with: &With,
    line: usize,
    file: usize,
) -> Result<With, Rejected> {
    let mut closure = Closure::new(program, &given, line, file, &function.name, false);
    for capability in &function.capabilities {
        closure.reach(capability)?;
    }
    let mut names = closure.done;
    names.sort_unstable();
    let bindings = names
        .iter()
        .filter_map(|name| given.iter().find(|b| b.capability == **name))
        .cloned()
        .collect();
    let unreached = with
        .bindings
        .iter()
        .filter(|b| !names.contains(&b.capability))
        .cloned()
        .collect();
    Ok(With {
        bundles: with.bundles.clone(),
        bindings,
        unreached,
        line: with.line,
    })
}

/// A walk of the static graph from capability to provider to what it needs.
struct Closure<'g> {
    program: &'g Program,
    given: &'g [ProviderBinding],
    line: usize,
    file: usize,
    /// What the walk starts from, for its diagnostics.
    from: &'g str,
    /// Whether a need may have no binding.
    partial: bool,
    /// The capabilities being walked, each needing the next.
    path: Vec<String>,
    /// Those whose needs are all met.
    done: Vec<String>,
}

impl<'g> Closure<'g> {
    fn new(
        program: &'g Program,
        given: &'g [ProviderBinding],
        line: usize,
        file: usize,
        from: &'g str,
        partial: bool,
    ) -> Self {
        Closure {
            program,
            given,
            line,
            file,
            from,
            partial,
            path: Vec::new(),
            done: Vec::new(),
        }
    }

    fn provider(&self, capability: &str) -> Option<&'g Provider> {
        let binding = self.given.iter().find(|b| b.capability == capability)?;
        self.program
            .providers
            .iter()
            .find(|p| p.name == binding.provider)
    }

    /// `path` as `A (P) needs B (Q) needs C`, each with its provider.
    fn shown(&self, path: &[String]) -> String {
        path.iter()
            .map(|capability| match self.provider(capability) {
                Some(provider) => format!("`{capability}` (`{}`)", provider.name),
                None => format!("`{capability}`"),
            })
            .collect::<Vec<_>>()
            .join(" needs ")
    }

    fn reach(&mut self, capability: &str) -> Result<(), Rejected> {
        if self.done.iter().any(|d| d == capability) {
            return Ok(());
        }
        let start = self.path.iter().position(|p| p == capability);
        self.path.push(capability.to_string());
        if let Some(start) = start {
            return reject(
                self.line,
                self.file,
                format!(
                    "the providers `{}` binds need each other: {}",
                    self.from,
                    self.shown(&self.path[start..])
                ),
            );
        }
        match self.provider(capability) {
            Some(provider) => {
                for need in &provider.needs {
                    self.reach(need)?;
                }
            }
            None if self.partial => {}
            None => {
                let through = if self.path.len() > 1 {
                    format!(": {}", self.shown(&self.path))
                } else {
                    String::new()
                };
                return reject(
                    self.line,
                    self.file,
                    format!(
                        "`{}` reaches `{capability}`, and nothing here binds it{through}",
                        self.from
                    ),
                );
            }
        }
        self.path.pop();
        self.done.push(capability.to_string());
        Ok(())
    }
}

/// Rejects an example that could reach the host: it runs while the program is
/// checked, and its pass is stored.
fn check_closed(
    program: &Program,
    function: &Function,
    with: &With,
    line: usize,
    file: usize,
) -> Result<(), Rejected> {
    let bound = |f: &&Function| {
        let provider = f.operation.as_ref().and_then(|o| o.provider.as_ref());
        provider.is_some_and(|p| with.bindings.iter().any(|b| b.provider == *p))
    };
    for start in std::iter::once(function).chain(program.functions.iter().filter(bound)) {
        let provider = start.operation.as_ref().and_then(|o| o.provider.as_ref());
        let who = provider.unwrap_or(&start.name);
        if let (Some(_), Some(effect)) = (provider, start.effects.first()) {
            return reject(
                line,
                file,
                format!(
                    "`{who}` has `{}`, and an example runs while the program is checked: it binds only providers that reach nothing outside Accord",
                    effect.name()
                ),
            );
        }
        let mut pending = body_callees(start);
        let mut seen: Vec<String> = Vec::new();
        while let Some(name) = pending.pop() {
            if seen.contains(&name) {
                continue;
            }
            let callee = program.functions.iter().find(|f| f.name == name);
            if callee.is_some_and(|f| f.is_runtime() && !f.is_abstract_operation()) {
                return reject(
                    line,
                    file,
                    format!(
                        "`{who}` reaches `{name}`, which the runtime provides, and an example runs while the program is checked, without it"
                    ),
                );
            }
            pending.extend(callee.map(body_callees).unwrap_or_default());
            seen.push(name);
        }
    }
    Ok(())
}
