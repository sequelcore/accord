//! Elaborate applications before ordinary checking. The checker requests
//! instances using the same expression inference it uses for ordinary calls.
//! Only the abstract source definition is a proof target.
use std::cell::{Cell, RefCell};

use super::{Scope, Types, check_program, check_type, ordered};
use crate::syntax::{Expr, Function, Generics, Program, Type, Width};
use crate::{Bound, Diagnostic};

pub(super) fn require(
    types: Types,
    ty: &Type,
    bound: Bound,
    line: usize,
) -> Result<(), Diagnostic> {
    let mut pending = vec![ty.clone()];
    let mut seen = Vec::new();
    while let Some(part) = pending.pop() {
        if seen.contains(&part) {
            continue;
        }
        match &part {
            Type::Parameter(b) if b.bound < Some(bound) => {
                return Err(Diagnostic::new(
                    line,
                    format!(
                        "Declare {}: {bound:?} in {}'s type parameters",
                        b.name, b.owner
                    ),
                ));
            }
            Type::Runtime(_) => {
                return Err(Diagnostic::new(
                    line,
                    format!("a runtime value has no {bound:?}"),
                ));
            }
            Type::List(_) | Type::Bytes | Type::Map(..) | Type::Set(_) if bound == Bound::Ord => {
                return Err(Diagnostic::new(
                    line,
                    format!("`{}` has no order", ty.name()),
                ));
            }
            _ => pending.extend(types.parts(&part)),
        }
        seen.push(part);
    }
    Ok(())
}

fn arguments(
    types: Types,
    generic: &Generics,
    args: &[Type],
    line: usize,
) -> Result<(), Diagnostic> {
    for (b, ty) in generic.params.iter().zip(args) {
        check_type(types, ty, line)?;
        if types.holds(ty, &|t| matches!(t, Type::Runtime(_))) {
            return Err(Diagnostic::new(
                line,
                "a runtime handle cannot be a type argument",
            ));
        }
        if let Some(bound) = b.bound {
            require(types, ty, bound, line)?;
        }
    }
    Ok(())
}

/// A record or enum application carries its arguments even when a parameter
/// occurs in no field. In particular, two phantom arguments remain distinct.
fn data<'a>(types: Types<'a>, ty: &Type) -> Option<&'a (String, Vec<Type>)> {
    match ty {
        Type::Enum(n) => types
            .enums
            .iter()
            .find(|e| e.name == *n)?
            .generic
            .instance
            .as_ref(),
        Type::Record(n) => types
            .records
            .iter()
            .find(|e| e.name == *n)?
            .generic
            .instance
            .as_ref(),
        _ => None,
    }
}

fn infer(
    types: Types,
    formal: &Type,
    actual: &Type,
    bindings: &mut [Option<Type>],
    line: usize,
) -> Result<(), Diagnostic> {
    match (formal, actual) {
        (Type::Parameter(b), t) => {
            if bindings[b.index].as_ref().is_some_and(|prior| prior != t) {
                return Err(Diagnostic::new(
                    line,
                    format!("conflicting types for `{}`", b.name),
                ));
            }
            bindings[b.index] = Some(t.clone());
        }
        (Type::Map(k, v), Type::Map(a, b)) => {
            infer(types, k, a, bindings, line)?;
            infer(types, v, b, bindings, line)?;
        }
        (Type::List(x), Type::List(y)) | (Type::Set(x), Type::Set(y)) => {
            infer(types, x, y, bindings, line)?
        }
        (Type::List(x), Type::Bytes) => infer(types, x, &Type::Int(Width::U8), bindings, line)?,
        (Type::Apply(name, params), _) => {
            if let Some((owner, args)) = data(types, actual)
                && name == owner
            {
                for (p, t) in params.iter().zip(args) {
                    infer(types, p, t, bindings, line)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

pub(super) struct Instances<'a> {
    source: &'a Program,
    known: &'a [Function],
    pub(super) current: Cell<Option<usize>>,
    pending: RefCell<Option<(usize, Vec<Type>)>>,
}

impl Scope<'_> {
    pub(super) fn specialize(
        &self,
        name: &mut String,
        args: &[(Option<String>, Expr)],
        expected: Option<&Type>,
        line: usize,
    ) -> Result<(), Diagnostic> {
        let Some(ctx) = self.types.instances else {
            return Ok(());
        };
        let Some((index, f)) = ctx
            .source
            .functions
            .iter()
            .enumerate()
            .find(|(_, f)| f.name == *name && !f.generic.params.is_empty())
        else {
            return Ok(());
        };
        let mut bindings = vec![None; f.generic.params.len()];
        if let Some(t) = expected {
            infer(self.types, &f.ret, t, &mut bindings, line)?;
        }
        let mut given = ordered(name, &f.params, args.to_vec(), line)?;
        for ((_, formal), expr) in f.params.iter().zip(&mut given) {
            // The ordinary argument check below supplies the expected
            // type once inference is complete. Avoid re-inferring a nested
            // call at every enclosing level.
            if bindings.iter().all(Option::is_some) {
                break;
            }
            if !self.needs_context(expr) {
                let ty = self.infer(expr, None)?;
                infer(self.types, formal, &ty, &mut bindings, line)?;
            }
        }
        let args = bindings
            .into_iter()
            .zip(&f.generic.params)
            .map(|(t, b)| {
                t.ok_or_else(|| {
                    Diagnostic::new(
                        line,
                        format!("cannot infer type argument `{}` of `{name}`", b.name),
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        arguments(self.types, &f.generic, &args, line)?;
        if let Some(caller) = ctx.current.get().map(|i| &ctx.known[i])
            && caller.origin() == name
        {
            let own = caller.generic.arguments();
            if args != own {
                return Err(Diagnostic::new(
                    line,
                    "a recursive call must preserve its type arguments",
                ));
            }
            name.clone_from(&caller.name);
            return Ok(());
        }
        if let Some(instance) = ctx.known.iter().find(|c| {
            c.generic
                .instance
                .as_ref()
                .is_some_and(|(n, a)| n == name && *a == args)
        }) {
            name.clone_from(&instance.name);
            return Ok(());
        }
        ctx.pending.replace(Some((index, args)));
        // The caller is checked again after the requested declaration has
        // been added. No partially checked tree escapes this pass.
        Err(Diagnostic::new(line, "unresolved generic call"))
    }
}

impl Generics {
    pub(crate) fn abstract_definition(&self) -> bool {
        self.instance.as_ref().map_or_else(
            || !self.params.is_empty(),
            |(_, args)| args.iter().any(abstract_type),
        )
    }

    fn arguments(&self) -> Vec<Type> {
        self.instance.as_ref().map_or_else(
            || {
                self.params
                    .iter()
                    .cloned()
                    .map(Box::new)
                    .map(Type::Parameter)
                    .collect()
            },
            |(_, args)| args.clone(),
        )
    }
}

fn substitute(ty: &mut Type, args: &[Type]) {
    match ty {
        Type::Parameter(b) => *ty = args[b.index].clone(),
        // Source List<u8> is still rejected. Only substitution can
        // turn a previously abstract element into a byte.
        Type::List(t) if matches!(**t, Type::Parameter(_)) => {
            substitute(t, args);
            if **t == Type::Int(Width::U8) {
                *ty = Type::Bytes;
            }
        }
        Type::List(t) | Type::Set(t) => substitute(t, args),
        Type::Map(k, v) => {
            substitute(k, args);
            substitute(v, args);
        }
        Type::Apply(_, inner) => {
            for t in inner {
                substitute(t, args);
            }
        }
        _ => {}
    }
}

struct Data<'a> {
    source: &'a Program,
    program: &'a mut Program,
    expanding: Vec<String>,
}

impl Data<'_> {
    fn lower(&mut self, ty: &mut Type, line: usize) -> Result<(), Diagnostic> {
        match ty {
            Type::List(t) | Type::Set(t) => self.lower(t, line)?,
            Type::Map(k, v) => {
                self.lower(k, line)?;
                self.lower(v, line)?;
            }
            Type::Enum(n)
                if self
                    .source
                    .records
                    .iter()
                    .any(|r| r.name == *n && r.generic.params.is_empty()) =>
            {
                *ty = Type::Record(n.clone())
            }
            Type::Enum(n)
                if self
                    .source
                    .enums
                    .iter()
                    .any(|e| e.name == *n && !e.generic.params.is_empty())
                    || self
                        .source
                        .records
                        .iter()
                        .any(|r| r.name == *n && !r.generic.params.is_empty()) =>
            {
                return Err(Diagnostic::new(line, format!("`{n}` needs type arguments")));
            }
            Type::Apply(name, args) => {
                for arg in args.iter_mut() {
                    self.lower(arg, line)?;
                }
                *ty = self.apply(name, args, line)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn apply(&mut self, name: &str, args: &[Type], line: usize) -> Result<Type, Diagnostic> {
        let enumeration = self.source.enums.iter().find(|e| e.name == name);
        let record = self.source.records.iter().find(|r| r.name == name);
        let Some(generic) = enumeration
            .map(|e| &e.generic)
            .or_else(|| record.map(|r| &r.generic))
        else {
            return Err(Diagnostic::new(
                line,
                format!("unknown generic type `{name}`"),
            ));
        };
        if args.len() != generic.params.len() {
            return Err(Diagnostic::new(
                line,
                format!("`{name}` takes {} type arguments", generic.params.len()),
            ));
        }
        if self.expanding.iter().any(|n| n == name) {
            return Err(Diagnostic::new(
                line,
                format!("recursive type `{name}` cannot contain itself"),
            ));
        }
        let same = |g: &Generics| {
            g.instance
                .as_ref()
                .is_some_and(|(n, a)| n == name && a == args)
        };
        if let Some(e) = self.program.enums.iter().find(|e| same(&e.generic)) {
            return Ok(Type::Enum(e.name.clone()));
        }
        if let Some(r) = self.program.records.iter().find(|r| same(&r.generic)) {
            return Ok(Type::Record(r.name.clone()));
        }
        let mut generic = generic.clone();
        generic.instance = Some((name.to_string(), args.to_vec()));
        let mut id = Type::Apply(name.to_owned(), args.to_vec()).name();
        if args.iter().any(abstract_type) {
            id += &format!("!{}", self.program.enums.len() + self.program.records.len());
        }
        self.expanding.push(name.to_string());
        let mut field = |ty: &mut Type| -> Result<(), Diagnostic> {
            substitute(ty, args);
            self.lower(ty, line)
        };
        let ty = if let Some(mut e) = enumeration.cloned() {
            for (_, t) in e.fields.iter_mut().flatten() {
                field(t)?;
            }
            e.generic = generic;
            e.name = id.clone();
            self.program.enums.push(e);
            Type::Enum(id)
        } else if let Some(mut r) = record.cloned() {
            for (_, t) in &mut r.fields {
                field(t)?;
            }
            r.generic = generic;
            r.name = id.clone();
            self.program.records.push(r);
            Type::Record(id)
        } else {
            unreachable!("the declaration was found above")
        };
        self.expanding.pop();
        Ok(ty)
    }

    fn signature(&mut self, f: &mut Function) -> Result<(), Diagnostic> {
        let args = f.generic.arguments();
        for ty in f.params.iter_mut().map(|(_, t)| t).chain([&mut f.ret]) {
            substitute(ty, &args);
            self.lower(ty, f.line)?;
        }
        Ok(())
    }
}

pub(crate) fn abstract_type(ty: &Type) -> bool {
    match ty {
        Type::Parameter(_) => true,
        Type::Enum(n) | Type::Record(n) => n.contains('!'),
        Type::List(t) | Type::Set(t) => abstract_type(t),
        Type::Map(k, v) => abstract_type(k) || abstract_type(v),
        _ => false,
    }
}

pub(super) fn validate(types: Types) -> Result<(), Diagnostic> {
    let all = types
        .enums
        .iter()
        .map(|e| (&e.generic, e.line))
        .chain(types.records.iter().map(|r| (&r.generic, r.line)));
    for (g, line) in all {
        if let Some((_, args)) = &g.instance {
            arguments(types, g, args, line)?;
        }
    }
    Ok(())
}

fn prepare(source: &Program, program: &mut Program) -> Result<(), Diagnostic> {
    // Check mutual recursion on the finite source graph, before specializing.
    for f in &source.functions {
        if f.name == "main" && !f.generic.params.is_empty() {
            return Err(Diagnostic::new(f.line, "main needs a concrete signature"));
        }
        let calls = |f: &Function| {
            let mut out = super::body_callees(f);
            for clause in &f.clauses {
                super::callees(&clause.expr, &mut out);
            }
            out
        };
        let mut pending = calls(f);
        pending.retain(|n| *n != f.name);
        let mut seen = Vec::new();
        while let Some(n) = pending.pop() {
            if n == f.name {
                return Err(Diagnostic::new(
                    f.line,
                    "mutually recursive functions are not supported",
                ));
            }
            if !seen.contains(&n)
                && let Some(callee) = source.functions.iter().find(|c| c.name == n)
            {
                seen.push(n);
                pending.extend(calls(callee));
            }
        }
    }
    let mut names = Vec::new();
    program.enums.clear();
    program.records.clear();
    let mut data = Data {
        source,
        program,
        expanding: Vec::new(),
    };
    for (name, g, line) in source
        .enums
        .iter()
        .map(|e| (&e.name, &e.generic, e.line))
        .chain(source.records.iter().map(|r| (&r.name, &r.generic, r.line)))
    {
        if names.contains(&name) || matches!(name.as_str(), "Bool" | "Rat" | "Set" | "Map") {
            return Err(Diagnostic::new(
                line,
                format!("the type `{name}` is already defined"),
            ));
        }
        names.push(name);
        if !g.params.is_empty() {
            data.apply(name, &g.arguments(), line)?;
        }
    }
    for mut e in source
        .enums
        .iter()
        .filter(|e| e.generic.params.is_empty())
        .cloned()
    {
        for (_, ty) in e.fields.iter_mut().flatten() {
            data.lower(ty, e.line)?;
        }
        data.program.enums.push(e);
    }
    for mut r in source
        .records
        .iter()
        .filter(|r| r.generic.params.is_empty())
        .cloned()
    {
        for (_, ty) in &mut r.fields {
            data.lower(ty, r.line)?;
        }
        data.program.records.push(r);
    }
    let mut functions = std::mem::take(&mut data.program.functions);
    for f in &mut functions {
        data.signature(f)?;
    }
    data.program.functions = functions;
    let mut machines = std::mem::take(&mut data.program.machines);
    for m in &mut machines {
        for (_, ty) in &mut m.state {
            data.lower(ty, m.line)?;
        }
        for f in m
            .inits
            .iter_mut()
            .chain(&mut m.events)
            .chain(&mut m.observers)
        {
            data.signature(f)?;
        }
    }
    data.program.machines = machines;
    Ok(())
}

pub(super) fn expand(program: &mut Program, files: &[String]) -> Result<(), Diagnostic> {
    if program
        .functions
        .iter()
        .all(|f| f.generic.params.is_empty())
        && program.records.iter().all(|r| r.generic.params.is_empty())
        && program.enums.iter().all(|e| e.generic.params.is_empty())
    {
        return check_program(program, files, None);
    }
    let source = program.clone();
    prepare(&source, program)?;
    loop {
        let ctx = Instances {
            source: &source,
            known: &program.functions,
            current: Cell::new(None),
            pending: RefCell::new(None),
        };
        let mut candidate = program.clone();
        let result = check_program(&mut candidate, files, Some(&ctx));
        let Some((index, args)) = ctx.pending.into_inner() else {
            result?;
            *program = candidate;
            return Ok(());
        };
        let mut f = source.functions[index].clone();
        f.generic.instance = Some((f.name.clone(), args));
        f.name = format!("{}$instance{}", f.name, program.functions.len());
        f.public = false;
        Data {
            source: &source,
            program,
            expanding: Vec::new(),
        }
        .signature(&mut f)?;
        program.functions.push(f);
    }
}
