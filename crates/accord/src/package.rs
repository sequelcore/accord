//! Packages: a folder of `.accord` files is one, and its `accord.toml`
//! names it and the packages it imports. A program is a root package and
//! every package it imports, checked together: each imported declaration is
//! named after its package, as `review.name`, and only a `pub` one can be
//! reached from another package.
//!
//! The standard library is a package too, `std`, which any file may import
//! without listing it. Its source is part of Accord, so it is found by that
//! place, never by a name: no package may be named `std`, so none can stand
//! in for it, and it is checked with the program like any package.

use std::path::{Path, PathBuf};

use crate::check::{Reach, check_packages};
use crate::syntax::{self, Body, Expr, Function, Program, Start, Type};
use crate::{Diagnostic, DiagnosticCode};

/// The file that names a package and the packages it imports.
pub const MANIFEST: &str = "accord.toml";

/// The name `import` reaches the standard library by.
pub(crate) const STANDARD: &str = "std";

/// The standard library's files, each with its source, in name order.
const STANDARD_FILES: [(&str, &str); 2] = [
    ("maybe.accord", include_str!("../std/maybe.accord")),
    ("result.accord", include_str!("../std/result.accord")),
];

/// The standard library as a package.
fn standard() -> Package {
    Package {
        name: STANDARD.to_string(),
        dependencies: Vec::new(),
        files: STANDARD_FILES
            .iter()
            .map(|(name, source)| ((*name).to_string(), (*source).to_string()))
            .collect(),
    }
}

/// A program's source: its root package, then each package it imports.
#[derive(Clone, Debug, PartialEq)]
pub struct Sources {
    /// The root package first.
    pub packages: Vec<Package>,
}

/// One package: its name, the packages it may import, and its files.
#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    /// The name its `accord.toml` gives it; empty for a root without one.
    pub name: String,
    /// The packages its `accord.toml` lists, by name.
    pub dependencies: Vec<String>,
    /// Each file's name and source, in name order.
    pub files: Vec<(String, String)>,
}

impl Sources {
    /// One file's or one folder's files as a program that imports nothing.
    pub fn files(files: Vec<(String, String)>) -> Sources {
        Sources {
            packages: vec![Package {
                name: String::new(),
                dependencies: Vec::new(),
                files,
            }],
        }
    }

    /// Whether the program has packages beside its root.
    pub fn imports(&self) -> bool {
        self.packages.len() > 1
    }
}

/// What an `accord.toml` says.
struct Manifest {
    name: String,
    /// Each dependency's name and its folder, relative to the manifest's.
    dependencies: Vec<(String, String)>,
}

/// Reads the package in `root` and every package it imports.
pub fn load(root: &Path) -> Result<Sources, Diagnostic> {
    let mut loader = Loader {
        packages: Vec::new(),
        places: Vec::new(),
        importing: Vec::new(),
    };
    loader.package(root, None)?;
    Ok(Sources {
        packages: loader.packages,
    })
}

struct Loader {
    packages: Vec<Package>,
    /// Each loaded package's folder, as `packages` holds them.
    places: Vec<PathBuf>,
    /// The packages being loaded, each importing the next.
    importing: Vec<(String, PathBuf)>,
}

impl Loader {
    /// Loads the package in `dir`: the root, or a dependency with the name
    /// it is listed under and the manifest that lists it, where a problem
    /// with the listing is reported.
    fn package(&mut self, dir: &Path, listed: Option<(&str, &str)>) -> Result<(), Diagnostic> {
        let place = std::fs::canonicalize(dir).map_err(|e| unavailable(dir, &e))?;
        let own = listed.map_or(MANIFEST.to_string(), |(name, _)| {
            format!("{name}/{MANIFEST}")
        });
        let manifest_path = dir.join(MANIFEST);
        let manifest = if manifest_path.is_file() {
            let text = std::fs::read_to_string(&manifest_path).map_err(|e| unavailable(dir, &e))?;
            Some(manifest(&text).map_err(|d| d.in_file(&own))?)
        } else {
            None
        };
        if let Some((expected, by)) = listed {
            match &manifest {
                None => {
                    return Err(rejected(
                        by,
                        format!("`{expected}`'s folder has no `{MANIFEST}` that names it"),
                    ));
                }
                Some(m) if m.name != expected => {
                    return Err(rejected(
                        by,
                        format!(
                            "`{expected}`'s folder holds the package `{}`, which must be listed as `{}`",
                            m.name, m.name
                        ),
                    ));
                }
                Some(_) => {}
            }
        }
        let (name, dependencies) =
            manifest.map_or((String::new(), Vec::new()), |m| (m.name, m.dependencies));
        let by = listed.map_or(MANIFEST, |(_, by)| by);
        if let Some(start) = self.importing.iter().position(|(_, p)| *p == place) {
            let cycle: Vec<&str> = self.importing[start..]
                .iter()
                .map(|(n, _)| n.as_str())
                .chain([name.as_str()])
                .collect();
            return Err(rejected(
                by,
                format!("packages import each other: {}", cycle.join(" imports ")),
            ));
        }
        if let Some(index) = self.packages.iter().position(|p| p.name == name) {
            if self.places[index] == place {
                return Ok(());
            }
            return Err(rejected(
                by,
                format!("two folders hold a package named `{name}`"),
            ));
        }
        let files = folder(dir).map_err(|e| unavailable(dir, &e))?;
        self.packages.push(Package {
            name: name.clone(),
            dependencies: dependencies.iter().map(|(n, _)| n.clone()).collect(),
            files,
        });
        self.places.push(place.clone());
        self.importing.push((name, place));
        for (dependency, path) in &dependencies {
            self.package(&dir.join(path), Some((dependency, &own)))?;
        }
        self.importing.pop();
        Ok(())
    }
}
/// A folder's `.accord` files, not its subfolders', in name order, each with
/// its source.
pub(crate) fn folder(dir: &Path) -> std::io::Result<Vec<(String, String)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_file() && path.extension().is_some_and(|e| e == "accord") {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            files.push((name.unwrap_or_default(), std::fs::read_to_string(&path)?));
        }
    }
    files.sort();
    Ok(files)
}

fn unavailable(dir: &Path, error: &std::io::Error) -> Diagnostic {
    Diagnostic {
        code: DiagnosticCode::InputUnavailable,
        file: None,
        line: 0,
        message: format!("{}: {error}", dir.display()),
    }
}

fn rejected(file: &str, message: String) -> Diagnostic {
    Diagnostic::new(0, message).in_file(file)
}

/// Reads an `accord.toml`: `[package]` with its `name`, and `[dependencies]`,
/// each `name = { path = "folder" }`. Anything else is an error.
fn manifest(text: &str) -> Result<Manifest, Diagnostic> {
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| {
        let line = e
            .span()
            .map_or(0, |span| text[..span.start].matches('\n').count() + 1);
        Diagnostic::new(line, e.message().trim().to_string())
    })?;
    let fail = |message: String| Err(Diagnostic::new(0, message));
    if let Some(key) = table
        .keys()
        .find(|k| *k != "package" && *k != "dependencies")
    {
        return fail(format!("`{key}` isn't a table an `{MANIFEST}` has"));
    }
    let Some(package) = table.get("package").and_then(toml::Value::as_table) else {
        return fail(format!("an `{MANIFEST}` needs `[package]` with its `name`"));
    };
    if let Some(key) = package.keys().find(|k| *k != "name") {
        return fail(format!("`package.{key}` isn't a field an `{MANIFEST}` has"));
    }
    let Some(name) = package.get("name").and_then(toml::Value::as_str) else {
        return fail("`package.name` must be a text".to_string());
    };
    valid_name(name)?;
    let mut dependencies = Vec::new();
    if let Some(listed) = table.get("dependencies") {
        let Some(listed) = listed.as_table() else {
            return fail("`dependencies` must be a table".to_string());
        };
        for (dependency, entry) in listed {
            valid_name(dependency)?;
            let path = entry.as_table().and_then(|entry| {
                let only_path = entry.keys().all(|k| k == "path");
                entry
                    .get("path")
                    .and_then(toml::Value::as_str)
                    .filter(|_| only_path)
            });
            let Some(path) = path else {
                return fail(format!(
                    "`dependencies.{dependency}` must be `{{ path = \"folder\" }}`"
                ));
            };
            dependencies.push((dependency.clone(), path.to_string()));
        }
    }
    Ok(Manifest {
        name: name.to_string(),
        dependencies,
    })
}

/// Why no package can be named `std`.
fn standard_name_taken() -> String {
    format!(
        "`{STANDARD}` can't name a package: it is the standard library's, which ships with Accord and is imported without listing it"
    )
}

/// A package's name: lowercase letters, digits and `_`, starting with a
/// letter, not a keyword, and not the standard library's.
fn valid_name(name: &str) -> Result<(), Diagnostic> {
    let well_formed = name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if name == STANDARD {
        Err(Diagnostic::new(0, standard_name_taken()))
    } else if well_formed && !syntax::is_keyword(name) {
        Ok(())
    } else {
        Err(Diagnostic::new(
            0,
            format!(
                "`{name}` can't name a package: a package's name is lowercase letters, digits and `_`, and not a keyword"
            ),
        ))
    }
}

/// A program's packages parsed into one program and checked, with each
/// file's name: a root file's own, an imported package's after its package,
/// as `review/review.accord`.
pub(crate) fn program_of(sources: &Sources) -> Result<(Program, Vec<String>), Diagnostic> {
    let mut names = Vec::new();
    let mut parsed = Vec::new();
    let mut reach = Vec::new();
    if sources.packages.iter().any(|p| p.name == STANDARD) {
        return Err(Diagnostic::new(0, standard_name_taken()));
    }
    let standard = standard();
    // The program's packages, then the standard library once a file
    // imports it.
    let mut packages: Vec<&Package> = sources.packages.iter().collect();
    let mut index = 0;
    while let Some(&package) = packages.get(index) {
        let mut part = empty();
        let mut uses = package.dependencies.clone();
        for (name, source) in &package.files {
            let file = if index == 0 {
                name.clone()
            } else {
                format!("{}/{name}", package.name)
            };
            let (mut declared, imports) =
                syntax::parse_file(source, &package.dependencies).map_err(|d| d.in_file(&file))?;
            if imports.iter().any(|(import, _)| import == STANDARD) {
                if !packages.iter().any(|p| p.name == STANDARD) {
                    packages.push(&standard);
                }
                if !uses.iter().any(|u| u == STANDARD) {
                    uses.push(STANDARD.to_string());
                }
            }
            if let Some((import, line)) = imports
                .iter()
                .find(|(import, _)| import != STANDARD && !package.dependencies.contains(import))
            {
                return Err(Diagnostic::new(
                    *line,
                    format!(
                        "`{import}` isn't among the dependencies in its package's `{MANIFEST}`"
                    ),
                )
                .in_file(&file));
            }
            let runtime = declared
                .runtime_types
                .iter()
                .map(|t| t.line)
                .chain(
                    declared
                        .functions
                        .iter()
                        .filter(|f| f.is_runtime())
                        .map(|f| f.line),
                )
                .min();
            if let (true, Some(line)) = (index > 0, runtime) {
                return Err(Diagnostic::new(
                    line,
                    "a runtime declaration belongs to the program's root package, not to a package it imports",
                )
                .in_file(&file));
            }
            set_file(&mut declared, names.len());
            names.push(file);
            append(&mut part, declared);
        }
        reach.push(Reach {
            package: if index == 0 {
                String::new()
            } else {
                package.name.clone()
            },
            uses,
        });
        parsed.push(part);
        index += 1;
    }
    let publics: Vec<Vec<String>> = parsed.iter().map(publics).collect();
    for part in &mut parsed {
        reachable(part, &packages, &publics).map_err(|(d, file)| d.in_file(&names[file]))?;
        public_types(part).map_err(|(d, file)| d.in_file(&names[file]))?;
    }
    let mut program = empty();
    for (index, mut part) in parsed.into_iter().enumerate() {
        if index > 0 {
            qualify(&mut part, &packages[index].name);
        }
        append(&mut program, part);
    }
    check_packages(&mut program, &names, &reach)?;
    Ok((program, names))
}

fn empty() -> Program {
    Program {
        runtime_types: Vec::new(),
        enums: Vec::new(),
        records: Vec::new(),
        functions: Vec::new(),
        machines: Vec::new(),
        examples: Vec::new(),
        machine_examples: Vec::new(),
    }
}

fn set_file(program: &mut Program, file: usize) {
    program.runtime_types.iter_mut().for_each(|t| t.file = file);
    program.enums.iter_mut().for_each(|e| e.file = file);
    program.records.iter_mut().for_each(|r| r.file = file);
    program.functions.iter_mut().for_each(|f| f.file = file);
    program.machines.iter_mut().for_each(|m| m.file = file);
    program.examples.iter_mut().for_each(|e| e.file = file);
    program
        .machine_examples
        .iter_mut()
        .for_each(|e| e.file = file);
}

fn append(program: &mut Program, part: Program) {
    program.runtime_types.extend(part.runtime_types);
    program.enums.extend(part.enums);
    program.records.extend(part.records);
    program.functions.extend(part.functions);
    program.machines.extend(part.machines);
    program.examples.extend(part.examples);
    program.machine_examples.extend(part.machine_examples);
}

/// The names a package's `pub` declarations have.
fn publics(program: &Program) -> Vec<String> {
    let functions = program
        .functions
        .iter()
        .filter(|f| f.public)
        .map(|f| &f.name);
    let enums = program.enums.iter().filter(|e| e.public).map(|e| &e.name);
    let records = program.records.iter().filter(|r| r.public).map(|r| &r.name);
    let machines = program
        .machines
        .iter()
        .filter(|m| m.public)
        .map(|m| &m.name);
    functions
        .chain(enums)
        .chain(records)
        .chain(machines)
        .cloned()
        .collect()
}

/// How a name is used where [`names`] finds it.
#[derive(Clone, Copy, PartialEq)]
enum Use {
    /// It names a declaration of the program: a function, enum, record,
    /// machine or runtime type.
    Declaration,
    /// It refers to a declaration: a type, a call, a variant's enum, a
    /// record's value, an example's function or machine.
    Reference,
    /// A name an expression reads: a parameter, a binding, or a bare variant.
    Value,
}

/// A rejection, with the index of the file it is in.
type Rejected = (Diagnostic, usize);

/// What [`names`] calls with each name: the name, how it is used, and the
/// index of its file and its line.
type Visit<'a> = dyn FnMut(&mut String, Use, usize, usize) -> Result<(), Rejected> + 'a;

/// Each name a package's declarations hold, with how it is used, its file
/// and its line, for `visit` to read or change.
fn names(program: &mut Program, visit: &mut Visit) -> Result<(), Rejected> {
    for t in &mut program.runtime_types {
        visit(&mut t.name, Use::Declaration, t.file, t.line)?;
    }
    for e in &mut program.enums {
        visit(&mut e.name, Use::Declaration, e.file, e.line)?;
        for (_, ty) in e.fields.iter_mut().flatten() {
            type_names(ty, &mut |n| visit(n, Use::Reference, e.file, e.line))?;
        }
    }
    for r in &mut program.records {
        visit(&mut r.name, Use::Declaration, r.file, r.line)?;
        for (_, ty) in &mut r.fields {
            type_names(ty, &mut |n| visit(n, Use::Reference, r.file, r.line))?;
        }
    }
    for f in &mut program.functions {
        visit(&mut f.name, Use::Declaration, f.file, f.line)?;
        let file = f.file;
        function_names(f, file, visit)?;
    }
    for m in &mut program.machines {
        visit(&mut m.name, Use::Declaration, m.file, m.line)?;
        for (_, ty) in &mut m.state {
            type_names(ty, &mut |n| visit(n, Use::Reference, m.file, m.line))?;
        }
        let file = m.file;
        for member in m
            .inits
            .iter_mut()
            .chain(&mut m.events)
            .chain(&mut m.observers)
        {
            function_names(member, file, visit)?;
        }
        for clause in &mut m.invariants {
            expr_names(&mut clause.expr, file, visit)?;
        }
    }
    for e in &mut program.examples {
        visit(&mut e.function, Use::Reference, e.file, e.line)?;
        for (_, arg) in &mut e.args {
            expr_names(arg, e.file, visit)?;
        }
        expr_names(&mut e.expected, e.file, visit)?;
    }
    for e in &mut program.machine_examples {
        visit(&mut e.machine, Use::Reference, e.file, e.line)?;
        for step in &mut e.steps {
            expr_names(step, e.file, visit)?;
        }
        expr_names(&mut e.gives, e.file, visit)?;
    }
    Ok(())
}

/// The names a function's signature, clauses and body hold, but not its own;
/// `file` is the file it is declared in.
fn function_names(f: &mut Function, file: usize, visit: &mut Visit) -> Result<(), Rejected> {
    let line = f.line;
    for (_, ty) in &mut f.params {
        type_names(ty, &mut |n| visit(n, Use::Reference, file, line))?;
    }
    type_names(&mut f.ret, &mut |n| visit(n, Use::Reference, file, line))?;
    for clause in &mut f.clauses {
        expr_names(&mut clause.expr, file, visit)?;
    }
    match &mut f.body {
        Body::Expr(body) => expr_names(body, file, visit)?,
        Body::Decide(rows, _) => {
            for row in rows {
                if let Some(condition) = &mut row.condition {
                    expr_names(condition, file, visit)?;
                }
                expr_names(&mut row.result, file, visit)?;
            }
        }
        Body::Runtime | Body::Fold(_) => {}
    }
    Ok(())
}

fn type_names(
    ty: &mut Type,
    visit: &mut dyn FnMut(&mut String) -> Result<(), Rejected>,
) -> Result<(), Rejected> {
    match ty {
        Type::Apply(name, args) => {
            visit(name)?;
            for arg in args {
                type_names(arg, visit)?;
            }
            Ok(())
        }
        Type::Parameter(_) => Ok(()),
        Type::Enum(name) | Type::Record(name) | Type::Runtime(name) => visit(name),
        Type::List(inner) | Type::Set(inner) => type_names(inner, visit),
        Type::Map(key, value) => {
            type_names(key, visit)?;
            type_names(value, visit)
        }
        Type::Bool | Type::Int(_) | Type::Rat | Type::Text | Type::Bytes => Ok(()),
    }
}

fn expr_names(expr: &mut Expr, file: usize, visit: &mut Visit) -> Result<(), Rejected> {
    let line = expr.line();
    match expr {
        Expr::Name(name, _) => visit(name, Use::Value, file, line)?,
        Expr::Call(name, ..)
        | Expr::Record(name, ..)
        | Expr::Variant(name, ..)
        | Expr::Construct(name, ..) => visit(name, Use::Reference, file, line)?,
        Expr::Fold(fold) => match &mut fold.start {
            Start::Machine { machine, .. } => visit(machine, Use::Reference, file, line)?,
            Start::State { step, .. } => visit(step, Use::Reference, file, line)?,
        },
        _ => {}
    }
    for child in expr.children_mut() {
        expr_names(child, file, visit)?;
    }
    Ok(())
}

/// Checks that each `package.name` a package's files write names a `pub`
/// declaration of that package, and that no declaration is named so.
fn reachable(
    program: &mut Program,
    packages: &[&Package],
    publics: &[Vec<String>],
) -> Result<(), Rejected> {
    names(program, &mut |name, used, file, line| {
        let Some((head, rest)) = name.split_once('.') else {
            return Ok(());
        };
        let Some(index) = packages.iter().position(|p| p.name == head) else {
            return Ok(());
        };
        let member = rest.split('.').next().unwrap_or(rest);
        let rejected = |message: String| Err((Diagnostic::new(line, message), file));
        if used == Use::Declaration {
            return rejected(format!(
                "`{name}` can't name a declaration: `{head}` is an imported package"
            ));
        }
        if !publics[index].iter().any(|p| p == member) {
            return rejected(format!(
                "`{head}` has no `pub` declaration `{member}`: only a `pub` declaration is reached from another package"
            ));
        }
        Ok(())
    })
}

/// Checks that a package's `pub` declarations name only types other
/// packages can name too: a `pub` function's parameters and result, a `pub`
/// record's fields, a `pub` enum's variants' fields and a `pub` machine's
/// state. A runtime type is the runtime's, never `pub`, and only the root
/// package declares one.
fn public_types(program: &Program) -> Result<(), Rejected> {
    let private: Vec<&str> = program
        .enums
        .iter()
        .filter(|e| !e.public)
        .map(|e| e.name.as_str())
        .chain(
            program
                .records
                .iter()
                .filter(|r| !r.public)
                .map(|r| r.name.as_str()),
        )
        .collect();
    let check = |owner: &str, ty: &Type, file: usize, line: usize| {
        let mut found = None;
        let mut ty = ty.clone();
        let _ = type_names(&mut ty, &mut |n| {
            if found.is_none() && private.contains(&n.as_str()) {
                found = Some(n.clone());
            }
            Ok(())
        });
        match found {
            Some(hidden) => Err((
                Diagnostic::new(
                    line,
                    format!(
                        "`{owner}` is `pub` but names `{hidden}`, which isn't: make `{hidden}` `pub`, or `{owner}` not"
                    ),
                ),
                file,
            )),
            None => Ok(()),
        }
    };
    for f in program.functions.iter().filter(|f| f.public) {
        for (_, ty) in f
            .params
            .iter()
            .chain([(String::new(), f.ret.clone())].iter())
        {
            check(&f.name, ty, f.file, f.line)?;
        }
    }
    for r in program.records.iter().filter(|r| r.public) {
        for (_, ty) in &r.fields {
            check(&r.name, ty, r.file, r.line)?;
        }
    }
    for e in program.enums.iter().filter(|e| e.public) {
        for (_, ty) in e.fields.iter().flatten() {
            check(&e.name, ty, e.file, e.line)?;
        }
    }
    for m in program.machines.iter().filter(|m| m.public) {
        for (_, ty) in &m.state {
            check(&m.name, ty, m.file, m.line)?;
        }
    }
    Ok(())
}

/// Names each of an imported package's declarations after the package, as
/// `review.name`, where it is declared and wherever the package refers to it.
fn qualify(program: &mut Program, package: &str) {
    let own: Vec<String> = program
        .runtime_types
        .iter()
        .map(|t| &t.name)
        .chain(program.enums.iter().map(|e| &e.name))
        .chain(program.records.iter().map(|r| &r.name))
        .chain(program.functions.iter().map(|f| &f.name))
        .chain(program.machines.iter().map(|m| &m.name))
        .cloned()
        .collect();
    let qualified = names(program, &mut |name, used, _, _| {
        let head = name.split('.').next().unwrap_or(name);
        if used != Use::Value && own.iter().any(|o| o == head) {
            *name = format!("{package}.{name}");
        }
        Ok(())
    });
    qualified.expect("qualifying rejects nothing");
}
