//! Names a reader would take for something else: a parameter written twice,
//! and a value, a type parameter or a function named as a declaration already
//! in view. Each reads as one thing in a contract and means another
//! (docs/design/measurements/2026-12-25-contract-traps), so it is rejected.

use crate::Diagnostic;
use crate::syntax::{Body, Enum, Expr, Function, Machine, Program, Start};

/// The package a declaration is named after, empty for the root package's.
fn package(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(package, _)| package)
}

/// A declaration's name within its package.
fn local(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(_, local)| local)
}

/// The declarations the names of one package can be taken for.
struct Names<'a> {
    program: &'a Program,
    package: &'a str,
    /// The observers of the machine whose member is checked.
    observers: &'a [Function],
}

impl Names<'_> {
    /// Whether this package names `e`'s variants: it declares `e`, or it is
    /// the root package, which can import it.
    fn sees(&self, e: &Enum) -> bool {
        package(&e.name) == self.package || self.package.is_empty() && e.public
    }

    /// The enum with a variant called `name`.
    fn variant(&self, name: &str) -> Option<&Enum> {
        let mut enums = self.program.enums.iter().filter(|e| self.sees(e));
        enums.find(|e| e.variants.iter().any(|v| v == name))
    }

    /// Whether this package declares a type called `name`.
    fn is_type(&self, name: &str) -> bool {
        let enums = self.program.enums.iter().map(|e| &e.name);
        let records = self.program.records.iter().map(|r| &r.name);
        let runtime = self.program.runtime_types.iter().map(|t| &t.name);
        enums
            .chain(records)
            .chain(runtime)
            .any(|t| package(t) == self.package && local(t) == name)
    }

    /// Rejects a value called `name` that hides a variant or a type.
    fn value(&self, name: &str, line: usize) -> Result<(), Diagnostic> {
        if let Some(e) = self.variant(name) {
            return Err(Diagnostic::new(
                line,
                format!(
                    "`{name}` is a variant of `{}`: a value needs another name",
                    e.name
                ),
            ));
        }
        if self.is_type(name) {
            return Err(Diagnostic::new(
                line,
                format!("`{name}` is a type: a value needs another name"),
            ));
        }
        Ok(())
    }

    /// Rejects a pattern's name that reads as a comparison with a constant,
    /// a pure function with no parameters.
    fn pattern(&self, name: &str, line: usize) -> Result<(), Diagnostic> {
        let mut functions = self.program.functions.iter().chain(self.observers);
        if functions.any(|f| {
            f.params.is_empty()
                && f.effects.is_empty()
                && !f.is_runtime()
                && package(&f.name) == self.package
                && local(&f.name) == name
        }) {
            return Err(Diagnostic::new(
                line,
                format!(
                    "`{name}` names a field here and isn't compared with `{name}()`: give it another name, or `_`"
                ),
            ));
        }
        self.value(name, line)
    }

    /// Checks each name `expr` binds.
    fn expr(&self, expr: &Expr) -> Result<(), Diagnostic> {
        match expr {
            Expr::Let(name, _, _, _, line) | Expr::Quantified(_, name, _, _, line) => {
                self.value(name, *line)?;
            }
            Expr::Build(build) => self.value(&build.name, build.site.line)?,
            Expr::Fold(fold) => {
                self.value(&fold.chunk, fold.site.line)?;
                if let Start::State { name, .. } = &fold.start {
                    self.value(name, fold.site.line)?;
                }
            }
            Expr::Match(_, arms, _) => {
                for arm in arms {
                    for name in arm.bindings.iter().filter_map(|(_, name)| name.as_ref()) {
                        self.pattern(name, arm.line)?;
                    }
                }
            }
            _ => {}
        }
        expr.children().into_iter().try_for_each(|e| self.expr(e))
    }

    /// Checks a function's parameters and each name its clauses and body
    /// bind.
    fn function(&self, f: &Function) -> Result<(), Diagnostic> {
        for binder in &f.generic.params {
            if self.is_type(&binder.name) {
                return Err(Diagnostic::new(
                    f.line,
                    format!("the type `{}` is already defined", binder.name),
                ));
            }
        }
        for (index, (name, _)) in f.params.iter().enumerate() {
            if f.params[..index].iter().any(|(other, _)| other == name) {
                return Err(Diagnostic::new(
                    f.line,
                    format!("`{}` has the parameter `{name}` twice", f.name),
                ));
            }
            self.value(name, f.line)?;
        }
        for clause in &f.clauses {
            self.expr(&clause.expr)?;
        }
        match &f.body {
            Body::Runtime | Body::Fold(_) => Ok(()),
            Body::Expr(body) => self.expr(body),
            Body::Decide(rows, _) => rows.iter().try_for_each(|row| {
                row.condition.iter().try_for_each(|c| self.expr(c))?;
                self.expr(&row.result)
            }),
        }
    }

    /// Rejects a function named as a variant: `Name(…)` would be the variant
    /// or the call by where it is written.
    fn declared(&self, f: &Function) -> Result<(), Diagnostic> {
        match self.variant(local(&f.name)) {
            Some(e) => Err(Diagnostic::new(
                f.line,
                format!(
                    "`{}` is a variant of `{}`: a function needs another name",
                    f.name, e.name
                ),
            )),
            None => Ok(()),
        }
    }

    fn machine(&self, m: &Machine) -> Result<(), Diagnostic> {
        for (field, _) in &m.state {
            self.value(field, m.line)?;
        }
        for observer in &m.observers {
            self.declared(observer)?;
        }
        for member in m.members() {
            self.function(member)?;
        }
        m.invariants.iter().try_for_each(|c| self.expr(&c.expr))
    }
}

/// Checks every name `program` declares or binds, before any is resolved. A
/// diagnostic names the file of the declaration it is in, which `files`
/// gives by index.
pub(super) fn check(program: &Program, files: &[String]) -> Result<(), Diagnostic> {
    let file = |index: usize| files.get(index).cloned().unwrap_or_default();
    for f in &program.functions {
        let names = Names {
            program,
            package: package(&f.name),
            observers: &[],
        };
        names
            .declared(f)
            .and_then(|()| names.function(f))
            .map_err(|d| d.in_file(&file(f.file)))?;
    }
    for m in &program.machines {
        let names = Names {
            program,
            package: package(&m.name),
            observers: &m.observers,
        };
        names.machine(m).map_err(|d| d.in_file(&file(m.file)))?;
    }
    Ok(())
}
