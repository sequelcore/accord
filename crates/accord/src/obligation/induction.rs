//! A sufficient test for sharing recursive definitions in a contract diff.
//!
//! Both systems have already proved definedness and termination. Replace
//! corresponding calls by the same arbitrary functions and compare every
//! defining equation, for all inputs, including the base cases. If the
//! equations agree, the old solution solves the new system. Well-founded
//! recursion gives a unique solution, by induction on the call relation.
//! Expanding a self call once more preserves this argument: the old solution
//! still solves the expanded equation and each remaining call is smaller.

mod accumulator;

use super::smt::{data_definitions, sort, value};
use super::specs::{recursive, spec_definitions, step};
use crate::Solvers;
use crate::syntax::{Function, Program};

const STEP: &str = "induction.step";

/// The solver binds parameters, avoiding substitution through local
/// bindings or quantifiers here.
fn step_definition(f: &Function) -> String {
    let params = f
        .params
        .iter()
        .map(|(name, ty)| format!("({name} {})", sort(ty)))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "(define-fun {STEP} ({params}) {} {})\n",
        sort(&f.ret),
        value(f).0
    )
}

fn arbitrary(f: &Function) -> String {
    let sorts = f
        .params
        .iter()
        .map(|(_, ty)| sort(ty))
        .collect::<Vec<_>>()
        .join(" ");
    format!("(declare-fun {} ({sorts}) {})\n", f.name, sort(&f.ret))
}

fn inputs(f: &Function) -> String {
    let mut declarations = String::new();
    for (name, ty) in &f.params {
        declarations += &format!("(declare-const {name} {})\n", sort(ty));
    }
    declarations
}

/// After the revisions have separate names, try a stronger relation than
/// equating two recursive calls with identical arguments.
pub(crate) fn relate(program: &mut Program, split: usize, solvers: &Solvers) {
    let mut recursive_indices = program
        .functions
        .iter()
        .enumerate()
        .skip(1)
        .filter(|(_, f)| recursive(f))
        .map(|(i, _)| i);
    let Some(index) = recursive_indices.next() else {
        return;
    };
    if recursive_indices.next().is_some() {
        accumulator::relate(program, split, solvers);
        return;
    }
    // One revision replaced a recursive definition with a formula. A
    // candidate must satisfy the whole recursive equation, including all
    // base cases, without assuming that equation. Termination makes the
    // solution unique. Matching signatures alone prove nothing.
    let other = if index < split {
        &program.functions[split..]
    } else {
        &program.functions[1..split]
    };
    let original = &program.functions[index];
    let mut candidates = other
        .iter()
        .filter(|f| f.params == original.params && f.ret == original.ret)
        .peekable();
    if candidates.peek().is_none() {
        return;
    }
    let mut candidate = program.clone();
    let prelude = data_definitions(program);
    let params = inputs(original);
    let lhs = value(original).0;
    for formula in candidates {
        candidate.functions[index].body.clone_from(&formula.body);
        let script = format!(
            "(set-logic ALL)\n{prelude}{}{params}(assert (distinct {lhs} {}))\n(check-sat)\n",
            spec_definitions(&candidate),
            value(formula).0
        );
        if solvers.proves_identity(&script) {
            program.functions[index].body = candidate.functions.swap_remove(index).body;
            return;
        }
    }
}

/// Only matching normalized signatures can share an arbitrary function.
/// No input bounds from the caller apply inside a mathematical spec.
pub(crate) fn equivalent(old: &Program, new: &Program, solvers: &Solvers) -> bool {
    let mut left: Vec<_> = old.functions[1..].iter().filter(|f| recursive(f)).collect();
    let mut right: Vec<_> = new.functions[1..].iter().filter(|f| recursive(f)).collect();
    left.sort_by_key(|f| &f.name);
    right.sort_by_key(|f| &f.name);
    if left.len() != right.len()
        || left.is_empty()
        || !left
            .iter()
            .zip(&right)
            .all(|(a, b)| a.name == b.name && a.params == b.params && a.ret == b.ret)
    {
        return false;
    }
    let mut both = new.clone();
    both.functions.extend_from_slice(&old.functions[1..]);
    let mut prelude = format!("(set-logic ALL)\n{}", data_definitions(&both));
    for f in &right {
        prelude += &arbitrary(f);
    }
    both.functions.retain(|f| !recursive(f));
    prelude += &spec_definitions(&both);
    left.into_iter().zip(right).all(|(a, b)| {
        let script = format!("{prelude}{}", inputs(a));
        let (x, y) = (value(a).0, value(b).0);
        let prove = |extra: &str, lhs: &str, rhs: &str| {
            solvers.proves_identity(&format!(
                "{script}{extra}(assert (distinct {lhs} {rhs}))\n(check-sat)\n"
            ))
        };
        let expanded = |f: &Function, other: &str| {
            prove(
                &step_definition(f),
                &step(f, &Default::default(), STEP),
                other,
            )
        };
        prove("", &x, &y) || expanded(a, &y) || expanded(b, &x)
    })
}

#[cfg(test)]
mod tests {
    use super::equivalent;
    use crate::{Solvers, check, identity, syntax};

    fn caller(source: &str) -> syntax::Program {
        let mut program = syntax::parse(source).expect("parses");
        check::check(&mut program, &[]).expect("checks");
        identity::units(&program)
            .pop()
            .expect("caller")
            .program
            .clone()
    }

    #[test]
    fn a_changed_step_argument_or_base_case_cannot_share_the_recursion() {
        let source = "spec fn total(n: i64) -> i64 decreases n {
    if n <= 0 { 0 } else { n + total(n: n - 1) }
}
fn sum(n: i64) -> i64 requires n == 0 ensures result == total(n: n) { n }
";
        let solvers = Solvers::from_env().expect("solvers");
        let old = caller(source);
        for changed in [
            source.replace("n + total", "n + 1 + total"),
            source.replace("n - 1", "n - 2"),
            source.replace("{ 0 }", "{ 1 }"),
            source.replace("n <= 0", "n <= 1"),
            source.replace("n + total", "(if n == 987654321 { 0 } else { n }) + total"),
        ] {
            assert!(!equivalent(&old, &caller(&changed), &solvers), "{changed}");
        }
        let same = caller(&source.replace("n + total(n: n - 1)", "total(n: n - 1) + n"));
        assert!(equivalent(&old, &same, &solvers));
        assert!(!equivalent(
            &old,
            &same,
            &solvers.with_resource_limits(1, 1)
        ));
    }
}
