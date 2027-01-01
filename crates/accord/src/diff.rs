//! Comparing two revisions of a program's contracts. The logical part is
//! its `requires` R and its `ensures` E. The new contract is at least as
//! strong as the old when it accepts every input the old one did
//! (`R_old ⇒ R_new`) and, on those inputs, promises everything the old one
//! did (`R_old ∧ E_new ⇒ E_old`). The solvers decide both directions, so a
//! loosened contract comes with the input, or the input and result, it newly
//! allows.
//!
//! Functions are matched by name, and a removed function whose definition
//! hash reappears under another name is a rename. Both revisions are
//! normalized, so renaming a parameter changes nothing. The names that code
//! outside Accord reads are compared as written ([`outside`]).

mod bindings;
mod declarations;
mod output;
mod outside;
mod specs;
mod strength;

pub use output::{VERSION, json, text};
use strength::at_least_as_strong;

use crate::identity::{self, Unit};
use crate::syntax::{Body, ClauseKind, Function, Type};
use crate::{Diagnostic, Inputs, Solvers, Sources, package};

/// Which revision a diagnostic is about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    /// The old revision.
    Old,
    /// The new revision.
    New,
}

/// What the new revision newly allows, against the old one.
#[derive(Clone, Debug, PartialEq)]
pub enum Loosening {
    /// An input the old contract accepted and the new one doesn't.
    Rejects(Inputs),
    /// An input both accept, with a result the new contract allows and the
    /// old one ruled out.
    Allows(Inputs, String),
    /// An input newly covered by an `open when`.
    Opens(Inputs),
    /// Permissions absent from the old signature.
    Effects(Vec<String>),
    /// Machine members or invariants that are gone.
    Removed(Vec<String>),
}

/// How a definition or declaration changed.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// The same contract, in meaning.
    Equivalent,
    /// The new contract promises more, or accepts more inputs, and nothing less.
    Stronger,
    /// A known loss, even when the reverse comparison is undecided.
    Weaker(Loosening),
    /// Each is stronger somewhere; this is where the new one loosened.
    Incomparable(Loosening),
    /// The comparison did not establish a direction.
    Undecided(String),
    /// Only in the new revision.
    Added,
    /// Only in the old revision: its guarantees are gone.
    Removed,
    /// The same definition under the old name.
    Renamed(String),
    /// The types, outside names or runtime status changed, or the function
    /// is no longer public.
    SignatureChanged,
    /// Neither revision has logical clauses, and no other change was flagged.
    NoContract,
}

/// One function's change.
#[derive(Clone, Debug, PartialEq)]
pub struct FunctionChange {
    /// The function's name in the new revision, or in the old if removed.
    pub name: String,
    /// How its contract changed.
    pub change: Change,
    /// For an edited spec body, the contracts that reference it in either
    /// revision, transitively. An empty list means no local caller.
    pub changed_spec_callers: Option<Vec<String>>,
}

/// One machine's comparison.
#[derive(Clone, Debug, PartialEq)]
pub struct MachineChange {
    pub name: String,
    pub change: Change,
}

/// A changed capability, provider, bundle or entry-point binding.
#[derive(Clone, Debug, PartialEq)]
pub struct BindingChange {
    pub kind: &'static str,
    pub name: String,
    pub change: Change,
}

/// A declaration added or removed, with the checked target's qualified name.
#[derive(Clone, Debug, PartialEq)]
pub struct ExampleChange {
    pub name: String,
    pub text: String,
    pub change: Change,
}

/// An edit to unchecked prose on a definition present in both revisions.
#[derive(Clone, Debug, PartialEq)]
pub struct IntentChange {
    pub name: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

/// The comparison's overall result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    /// No contract got weaker.
    Kept,
    /// Some contract got weaker, incomparable, or was removed.
    Weakened,
    /// Nothing was proved weaker, but something couldn't be compared.
    Undecided,
}

/// The program comparison and its overall verdict.
#[derive(Clone, Debug, PartialEq)]
pub struct Comparison {
    /// One per function in either revision: the new revision's order, then
    /// removed functions in the old revision's order.
    pub functions: Vec<FunctionChange>,
    /// Machines in the same order as functions.
    pub machines: Vec<MachineChange>,
    /// Changes to capability declarations and resolved bindings.
    pub bindings: Vec<BindingChange>,
    /// Edits appear as one removal and one addition.
    pub examples: Vec<ExampleChange>,
    /// Informational only.
    pub intents: Vec<IntentChange>,
    /// The overall verdict.
    pub verdict: Verdict,
}

fn has_contract(function: &Function) -> bool {
    function.clauses.iter().any(|c| {
        matches!(
            c.kind,
            ClauseKind::Requires | ClauseKind::Ensures | ClauseKind::Open
        )
    })
}

/// The same signature, enums included, after normalization.
fn same_signature(old: &Unit, new: &Unit) -> bool {
    let (Some(a), Some(b)) = (old.program.functions.first(), new.program.functions.first()) else {
        return false;
    };
    let shape =
        |u: &Unit| -> Vec<usize> { u.program.enums.iter().map(|e| e.variants.len()).collect() };
    let types = |f: &Function| -> Vec<Type> { f.params.iter().map(|(_, t)| t.clone()).collect() };
    a.is_runtime() == b.is_runtime()
        && a.generic.params == b.generic.params
        && types(a) == types(b)
        && a.ret == b.ret
        && shape(old) == shape(new)
        && old.program.records.iter().map(|r| &r.fields).eq(new
            .program
            .records
            .iter()
            .map(|r| &r.fields))
        && old.program.enums.iter().map(|e| &e.fields).eq(new
            .program
            .enums
            .iter()
            .map(|e| &e.fields))
}

fn uncontracted_table(f: &Function) -> bool {
    matches!(f.body, Body::Decide(..)) && !f.clauses.iter().any(|c| c.kind == ClauseKind::Ensures)
}

fn table_changed(old: &Unit, new: &Unit) -> bool {
    (uncontracted_table(old.source) || uncontracted_table(new.source))
        && (old.callee_bodies != new.callee_bodies
            || identity::decision_key(old) != identity::decision_key(new))
}

fn compare(old: &mut Unit, new: &Unit, solvers: &Solvers, failed: Option<String>) -> Change {
    let added = strength::extra_effects(new.source, old.source);
    let removed = strength::extra_effects(old.source, new.source);
    let blocked = failed
        .map(Change::Undecided)
        .or_else(|| (!same_signature(old, new)).then_some(Change::SignatureChanged));
    // A permission alone can witness a loss. Removing one can establish
    // strength only when the logical comparison also succeeds.
    if blocked.is_some() || (!has_contract(old.source) && !has_contract(new.source)) {
        return match (added, removed, blocked) {
            (Some(l), Some(_), _) => Change::Incomparable(l),
            (Some(l), None, _) => Change::Weaker(l),
            (None, _, Some(change)) => change,
            (None, Some(_), None) => Change::Stronger,
            (None, None, None) => Change::NoContract,
        };
    }
    // Both queries mention both contracts. A collection comparison may
    // occur only in the old clauses, even when the signatures match.
    let mut declarations = new.program.clone();
    specs::merge(old, new, &mut declarations, solvers);
    let (a, b) = (&old.program.functions[0], &new.program.functions[0]);
    declarations.functions[0]
        .clauses
        .extend_from_slice(&a.clauses);
    let definitions = crate::obligation::definitions(&declarations);
    // The new revision's names read the loosenings in source terms.
    let new_is_strong = match added {
        Some(loss) => Ok(Some(loss)),
        None => at_least_as_strong((b, new), (a, old), new, &definitions, solvers),
    };
    let old_is_strong = match removed {
        Some(loss) => Ok(Some(loss)),
        None => at_least_as_strong((a, old), (b, new), new, &definitions, solvers),
    };
    directions(new_is_strong, old_is_strong)
}

fn directions(
    new_is_strong: Result<Option<Loosening>, String>,
    old_is_strong: Result<Option<Loosening>, String>,
) -> Change {
    match (new_is_strong, old_is_strong) {
        (Ok(Some(loosening)), Ok(Some(_))) => Change::Incomparable(loosening),
        (Ok(Some(loosening)), _) => Change::Weaker(loosening),
        (Err(reason), _) | (_, Err(reason)) => Change::Undecided(reason),
        (Ok(None), Ok(None)) => Change::Equivalent,
        (Ok(None), Ok(Some(_))) => Change::Stronger,
    }
}

/// Compares two single-file programs.
pub fn diff(old: &str, new: &str, solvers: &Solvers) -> Result<Comparison, (Side, Diagnostic)> {
    let file = |source: &str| Sources::files(vec![(String::new(), source.to_owned())]);
    programs(&file(old), &file(new), solvers)
}

/// Checks both revisions as complete programs before comparing their declarations.
pub fn programs(
    old: &Sources,
    new: &Sources,
    solvers: &Solvers,
) -> Result<Comparison, (Side, Diagnostic)> {
    let solvers = &solvers.for_check();
    let revision = |sources: &Sources, side| {
        if sources.packages.first().is_none_or(|p| p.files.is_empty()) {
            return Err((side, Diagnostic::new(0, "no `.accord` file in this folder")));
        }
        package::program_of(sources).map_err(|d| (side, d))
    };
    let (old_program, _) = revision(old, Side::Old)?;
    let (new_program, _) = revision(new, Side::New)?;
    let (mut old_units, mut new_units) = (
        identity::declarations(&old_program),
        identity::declarations(&new_program),
    );
    let old_specs = specs::Contracts::check(&old_program, solvers);
    let new_specs = specs::Contracts::check(&new_program, solvers);
    for unit in old_units.iter_mut().chain(&mut new_units) {
        specs::retain_contract_specs(unit);
    }
    let find = |units: &[Unit<'_>], name: &str| units.iter().position(|u| u.source.name == name);
    let interface_changed = |old: &Function, new: &Function| {
        (old.public && !new.public) || outside::renamed((&old_program, old), (&new_program, new))
    };
    let mut functions = Vec::new();
    let mut intents = Vec::new();
    let mut matched_old = vec![false; old_units.len()];
    for unit in &new_units {
        let name = unit.source.name.clone();
        let mut changed_spec_callers = None;
        let change = match find(&old_units, &name) {
            Some(i) => {
                matched_old[i] = true;
                declarations::intent(
                    &mut intents,
                    &name,
                    &old_units[i].source.intent,
                    &unit.source.intent,
                );
                changed_spec_callers =
                    new_specs.changed_callers(&old_specs, old_units[i].source, unit.source);
                let failed = old_specs
                    .failure(&name, "old")
                    .or_else(|| new_specs.failure(&name, "new"));
                let old_source = old_units[i].source;
                match compare(&mut old_units[i], unit, solvers, failed) {
                    Change::Equivalent | Change::Stronger | Change::NoContract
                        if interface_changed(old_source, unit.source) =>
                    {
                        Change::SignatureChanged
                    }
                    Change::Equivalent | Change::Stronger | Change::NoContract
                        if table_changed(&old_units[i], unit) =>
                    {
                        Change::Undecided(
                            "decide table or a dependency changed without an ensures".into(),
                        )
                    }
                    change => change,
                }
            }
            None => Change::Added,
        };
        functions.push(FunctionChange {
            name,
            change,
            changed_spec_callers,
        });
    }
    // Compare the structural identities captured before trimming to contracts.
    // Equal result terms alone can hide an edited, evaluated initializer.
    // A private definition can match either visibility. Reserve public
    // candidates for the definitions that require them first.
    let mut unmatched: Vec<_> = old_units
        .iter()
        .enumerate()
        .filter(|(i, _)| !matched_old[*i])
        .map(|(_, unit)| unit)
        .collect();
    unmatched.sort_by_key(|unit| !unit.source.public);
    for old_unit in unmatched {
        let renamed = functions.iter_mut().find(|f| {
            f.change == Change::Added
                && new_units.iter().any(|u| {
                    u.source.name == f.name
                        && u.hash == old_unit.hash
                        && (old_unit.source.operation.is_none()
                            || (u.callee_bodies == old_unit.callee_bodies
                                && identity::decision_key(old_unit) == identity::decision_key(u)))
                        && !table_changed(old_unit, u)
                        && !interface_changed(old_unit.source, u.source)
                })
        });
        match renamed {
            Some(f) => {
                if let Some(i) = find(&new_units, &f.name) {
                    declarations::intent(
                        &mut intents,
                        &f.name,
                        &old_unit.source.intent,
                        &new_units[i].source.intent,
                    );
                }
                f.change = Change::Renamed(old_unit.source.name.clone());
            }
            None => functions.push(FunctionChange {
                name: old_unit.source.name.clone(),
                change: Change::Removed,
                changed_spec_callers: None,
            }),
        }
    }
    let machines = declarations::machines(&old_program, &new_program, &mut intents);
    let renamed = bindings::provider_renames(&old_program, &new_program, &functions);
    let bindings = bindings::changes(&old_program, &new_program, &renamed, &functions);
    let examples = declarations::examples(&old_program, &new_program, &functions, &renamed);
    let mut verdict = Verdict::Kept;
    for change in functions
        .iter()
        .map(|f| &f.change)
        .chain(machines.iter().map(|m| &m.change))
        .chain(bindings.iter().map(|b| &b.change))
        .chain(examples.iter().map(|e| &e.change))
    {
        match change {
            Change::Weaker(_) | Change::Incomparable(_) | Change::Removed => {
                verdict = Verdict::Weakened;
                break;
            }
            Change::Undecided(_) | Change::SignatureChanged => verdict = Verdict::Undecided,
            _ => {}
        }
    }
    Ok(Comparison {
        functions,
        machines,
        bindings,
        examples,
        intents,
        verdict,
    })
}

#[cfg(test)]
mod tests {
    use super::{Change, Loosening, directions};

    #[test]
    fn an_unknown_reverse_direction_cannot_erase_a_counterexample() {
        let loss = Loosening::Rejects(Vec::new());
        assert_eq!(
            directions(Ok(Some(loss.clone())), Err("unknown".into())),
            Change::Weaker(loss.clone())
        );
        assert_eq!(
            directions(Err("unknown".into()), Ok(Some(loss))),
            Change::Undecided("unknown".into())
        );
    }
}
