//! Keep the two revisions' spec definitions separate, including nested calls.
use crate::identity::Unit;
use crate::syntax::{Body, ClauseKind, Expr, Function, Program};
use crate::{Solvers, Standing, check, evidence, obligation};
use std::collections::BTreeMap;

/// Only definitions reachable from a contract belong in its comparison.
fn dependencies(f: &Function, program: &Program) -> Vec<String> {
    let mut names = Vec::new();
    for clause in &f.clauses {
        if matches!(
            clause.kind,
            ClauseKind::Requires | ClauseKind::Ensures | ClauseKind::Open
        ) {
            check::callees(&clause.expr, &mut names);
        }
    }
    let mut i = 0;
    while i < names.len() {
        if let Some(spec) = program
            .functions
            .iter()
            .find(|s| s.spec && s.name == names[i])
        {
            for name in check::body_callees(spec) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        i += 1;
    }
    names
}

/// Source names, in source order, before normalization separates revisions.
pub(super) struct Contracts {
    callers: Vec<(String, Vec<String>)>,
    failed: Vec<String>,
}

impl Contracts {
    /// Check spec functions once, using the same definedness and
    /// transitive withholding rules as a regular check.
    pub(super) fn check(program: &Program, solvers: &Solvers) -> Self {
        let callers: Vec<_> = program
            .functions
            .iter()
            .map(|f| (f.name.clone(), dependencies(f, program)))
            .filter(|(_, names)| !names.is_empty())
            .collect();
        if callers.is_empty() {
            return Self {
                callers,
                failed: Vec::new(),
            };
        }
        let mut specs = program.clone();
        // Keep definitions needed only by termination measures, too.
        specs.functions.retain(|f| f.spec);
        specs.examples.clear();
        specs.machines.clear();
        specs.machine_examples.clear();
        let failed = evidence::report(&specs, None, &[], solvers)
            .definitions
            .into_iter()
            .filter(|d| d.standing != Standing::Verified)
            .map(|d| d.name)
            .collect();
        Self { callers, failed }
    }

    pub(super) fn failure(&self, caller: &str, side: &str) -> Option<String> {
        let (_, names) = self.callers.iter().find(|(name, _)| name == caller)?;
        names
            .iter()
            .find(|name| self.failed.contains(name))
            .map(|name| format!("{side} spec function `{name}` was not proved defined"))
    }

    pub(super) fn changed_callers(
        &self,
        previous: &Self,
        old: &Function,
        new: &Function,
    ) -> Option<Vec<String>> {
        if !old.spec
            || !new.spec
            || old.written.as_ref().map(|(_, s)| s) == new.written.as_ref().map(|(_, s)| s)
        {
            return None;
        }
        let mut callers = Vec::new();
        for (name, specs) in self.callers.iter().chain(&previous.callers) {
            if specs.contains(&new.name) && !callers.contains(name) {
                callers.push(name.clone());
            }
        }
        Some(callers)
    }
}

fn rename_calls(expr: &mut Expr, names: &BTreeMap<String, String>) {
    if let Expr::Call(name, ..) = expr
        && let Some(new) = names.get(name)
    {
        name.clone_from(new);
    }
    for child in expr.children_mut() {
        rename_calls(child, names);
    }
}

pub(super) fn retain_contract_specs(unit: &mut Unit) {
    let program = &mut unit.program;
    let names = dependencies(&program.functions[0], program);
    program.functions = program
        .functions
        .drain(..)
        .enumerate()
        .filter_map(|(i, f)| (i == 0 || (f.spec && names.contains(&f.name))).then_some(f))
        .collect();
}

/// Normalization gives both revisions names like f0. Rename at the syntax
/// level so a literal containing a function name stays untouched.
fn rename_old(program: &mut Program, paired: &[&Function]) {
    let mut pairs = paired.iter();
    let mut names = BTreeMap::new();
    for f in &mut program.functions[1..] {
        let new = if obligation::recursive(f) {
            pairs.next()
        } else {
            None
        };
        let name = new.map_or_else(|| format!("old.{}", f.name), |g| g.name.clone());
        names.insert(std::mem::replace(&mut f.name, name), f.name.clone());
    }
    for clause in &mut program.functions[0].clauses {
        rename_calls(&mut clause.expr, &names);
    }
    for f in &mut program.functions[1..] {
        match &mut f.body {
            Body::Expr(expr) => rename_calls(expr, &names),
            Body::Decide(rows, _) => {
                for row in rows {
                    if let Some(condition) = &mut row.condition {
                        rename_calls(condition, &names);
                    }
                    rename_calls(&mut row.result, &names);
                }
            }
            Body::Runtime | Body::Fold(_) => unreachable!("spec functions are pure"),
        }
    }
}

/// Normalized names reflect first use, which can change when terms move.
/// Reserve matching source names first and pair remaining calls in order.
fn recursions<'a>(unit: &'a Unit) -> Vec<(&'a str, &'a Function)> {
    unit.program.functions[1..]
        .iter()
        .filter(|f| obligation::recursive(f))
        .filter_map(|f| {
            let index = f.name.strip_prefix('f')?.parse::<usize>().ok()?;
            Some((unit.callees.get(index)?.as_str(), f))
        })
        .collect()
}

fn pairing<'a>(old: &Unit, new: &'a Unit) -> Option<Vec<&'a Function>> {
    let left = recursions(old);
    let right = recursions(new);
    if left.is_empty() || left.len() != right.len() {
        return None;
    }
    let mut unmatched = right
        .iter()
        .filter(|(name, _)| !left.iter().any(|(n, _)| n == name));
    left.iter()
        .map(|(name, _)| {
            right
                .iter()
                .find(|(n, _)| n == name)
                .or_else(|| unmatched.next())
                .map(|(_, f)| *f)
        })
        .collect()
}

/// A pairing is only a proof candidate. Keep ordinary helpers separate so
/// extracting one, or editing a caller independently, cannot hide a change.
pub(super) fn merge(old: &mut Unit, new: &Unit, declarations: &mut Program, solvers: &Solvers) {
    if obligation::spec_definitions(&old.program) == obligation::spec_definitions(declarations) {
        return;
    }
    if let Some(paired) = pairing(old, new) {
        let mut candidate = old.program.clone();
        rename_old(&mut candidate, &paired);
        if obligation::induction::equivalent(&candidate, declarations, solvers) {
            old.program = candidate;
            declarations.functions.extend(
                old.program.functions[1..]
                    .iter()
                    .filter(|f| !obligation::recursive(f))
                    .cloned(),
            );
            return;
        }
    }
    rename_old(&mut old.program, &[]);
    let split = declarations.functions.len();
    declarations
        .functions
        .extend_from_slice(&old.program.functions[1..]);
    obligation::induction::relate(declarations, split, solvers);
}

#[cfg(test)]
mod tests {
    use super::{merge, retain_contract_specs};
    use crate::{Solvers, check, identity, obligation, syntax};

    fn program(source: &str) -> syntax::Program {
        let mut p = syntax::parse(source).expect("parses");
        check::check(&mut p, &[]).expect("checks");
        p
    }

    fn remaining(old: &syntax::Program, source: &str, solvers: &Solvers) -> usize {
        let new = program(source);
        let mut a = identity::units(old).pop().expect("caller");
        let mut b = identity::units(&new).pop().expect("caller");
        retain_contract_specs(&mut a);
        retain_contract_specs(&mut b);
        let mut joint = b.program.clone();
        merge(&mut a, &b, &mut joint, solvers);
        joint
            .functions
            .iter()
            .filter(|f| obligation::recursive(f))
            .count()
    }

    #[test]
    fn a_formula_must_solve_both_the_base_and_step() {
        let solvers = Solvers::from_env().expect("solvers");
        let plain = "spec fn evens(n: i64) -> i64 decreases n {
    if n <= 0 { 0 } else { 2 * n + evens(n: n - 1) }
}
fn answer(n: i64) -> i64 requires n == 0 ensures result == evens(n: n) { n }
";
        let old = program(plain);
        let formula = plain
            .replace(" decreases n", "")
            .replace("2 * n + evens(n: n - 1)", "n * (n + 1)");
        assert_eq!(remaining(&old, &formula, &solvers), 0);
        for fault in [
            formula
                .replace("{ 0 }", "{ 1 }")
                .replace("n * (n + 1)", "n * (n + 1) + 1"),
            formula.replace("n + 1", "n + 2"),
            formula.replace("n <= 0", "n == 0"),
        ] {
            assert_eq!(remaining(&old, &fault, &solvers), 1, "{fault}");
        }
        assert_eq!(
            remaining(&old, &formula, &solvers.with_resource_limits(1, 1)),
            1
        );
    }

    #[test]
    fn sharing_an_accumulator_needs_the_relation_on_every_step() {
        let plain = "spec fn total(n: i64) -> i64 decreases n {
    if n <= 0 { 0 } else { n + total(n: n - 1) }
}
fn answer(n: i64) -> i64 requires n == 0 ensures result == total(n: n) { n }
";
        let running = "spec fn total(n: i64, acc: i64) -> i64 decreases n {
    if n <= 0 { acc } else { total(n: n - 1, acc: acc + n) }
}
fn answer(n: i64) -> i64 requires n == 0 ensures result == total(n: n, acc: 0) { n }
";
        let old = program(plain);
        let solvers = Solvers::from_env().expect("solvers");
        assert_eq!(remaining(&old, running, &solvers), 1);
        for fault in [
            running.replace("acc + n", "acc + n + 1"),
            running.replace("n - 1", "n - 2"),
            running.replace("{ acc }", "{ acc + 1 }"),
            running.replace("acc + n", "if acc == 12345 { 0 } else { acc + n }"),
        ] {
            assert_eq!(remaining(&old, &fault, &solvers), 2, "{fault}");
        }
        assert_eq!(
            remaining(&old, running, &solvers.with_resource_limits(1, 1)),
            2
        );
    }
}
