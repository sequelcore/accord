//! Compare checked declarations and resolved choices. A change of provider
//! may preserve its contract while changing the program's behavior.

use super::{BindingChange, Change, FunctionChange};
use crate::identity;
use crate::syntax::{Expr, Program, ProviderBinding};
use std::collections::BTreeMap;

pub(super) type Renames = BTreeMap<String, String>;

/// Only a whole-provider rename can preserve an example. A different
/// provider that was already available is a new choice even if its body
/// happens to be identical.
pub(super) fn provider_renames(
    old: &Program,
    new: &Program,
    functions: &[FunctionChange],
) -> Renames {
    let mut result = Renames::new();
    for p in &new.providers {
        if old.providers.iter().any(|o| o.name == p.name) {
            continue;
        }
        let operations = |program: &Program, name: &str| {
            program
                .functions
                .iter()
                .filter(|f| f.operation.as_ref().and_then(|o| o.provider.as_deref()) == Some(name))
                .count()
        };
        let count = operations(new, &p.name);
        if count == 0 {
            continue;
        }
        let prior: Option<Vec<_>> = functions
            .iter()
            .filter(|f| {
                f.name
                    .rsplit_once('.')
                    .is_some_and(|(owner, _)| owner == p.name)
            })
            .map(|f| {
                let Change::Renamed(was) = &f.change else {
                    return None;
                };
                let (before, op) = was.rsplit_once('.')?;
                (f.name.rsplit_once('.')?.1 == op).then_some(before)
            })
            .collect();
        let Some(names) = prior else { continue };
        if names.len() != count {
            continue;
        }
        let before = names[0];
        if names.iter().all(|n| *n == before)
            && !new.providers.iter().any(|other| other.name == before)
            && old
                .providers
                .iter()
                .any(|o| o.name == before && o.capability == p.capability && !o.public)
            && operations(old, before) == count
        {
            result.insert(p.name.clone(), before.to_owned());
        }
    }
    result
}

#[derive(PartialEq)]
pub(super) struct Choice {
    capability: String,
    provider: String,
    state: Option<Vec<u8>>,
}

pub(super) fn choices(
    bindings: &[ProviderBinding],
    value: &impl Fn(&Expr) -> Vec<u8>,
    renamed: &Renames,
) -> Vec<Choice> {
    let mut choices: Vec<_> = bindings
        .iter()
        .map(|b| Choice {
            capability: b.capability.clone(),
            provider: renamed.get(&b.provider).unwrap_or(&b.provider).clone(),
            state: b.state.as_ref().map(value),
        })
        .collect();
    choices.sort_by(|a, b| a.capability.cmp(&b.capability));
    choices
}

#[derive(PartialEq)]
enum Detail {
    Capability,
    Provider(String, bool),
    Choices(Vec<Choice>),
}

type Key = (&'static str, String);

fn declarations(program: &Program, renamed: &Renames) -> BTreeMap<Key, (bool, Detail)> {
    let mut out = BTreeMap::new();
    for c in &program.capabilities {
        out.insert(
            ("capability", c.name.clone()),
            (c.public, Detail::Capability),
        );
    }
    for p in &program.providers {
        let name = renamed.get(&p.name).unwrap_or(&p.name);
        // The operation signatures already compare state types by structure.
        let state = p.state.is_some();
        out.insert(
            ("provider", name.clone()),
            (p.public, Detail::Provider(p.capability.clone(), state)),
        );
    }
    if !program.bundles.is_empty() || !program.binds.is_empty() {
        let value = identity::example_keys(program);
        for b in &program.bundles {
            out.insert(
                ("bundle", b.name.clone()),
                (
                    b.public,
                    Detail::Choices(choices(&b.bindings, &value, renamed)),
                ),
            );
        }
        for b in &program.binds {
            out.insert(
                ("bind", b.function.clone()),
                (
                    false,
                    Detail::Choices(choices(&b.with.bindings, &value, renamed)),
                ),
            );
        }
    }
    out
}

pub(super) fn changes(
    old: &Program,
    new: &Program,
    renamed: &Renames,
    functions: &[FunctionChange],
) -> Vec<BindingChange> {
    let mut before = declarations(old, &Renames::new());
    let mut edits = Vec::new();
    for ((kind, name), (public, detail)) in declarations(new, renamed) {
        let change = match before.remove(&(kind, name.clone())) {
            Some((true, _)) if !public => Change::Undecided("no longer public".into()),
            Some((true, Detail::Capability))
                if functions.iter().any(|f| {
                    f.name
                        .rsplit_once('.')
                        .is_some_and(|(owner, _)| owner == name)
                        && matches!(
                            f.change,
                            Change::Added | Change::Stronger | Change::Renamed(_)
                        )
                }) =>
            {
                Change::Undecided(
                    "external providers may need to implement a new or stronger operation".into(),
                )
            }
            Some((_, prior)) if prior == detail => continue,
            Some(_) if kind == "provider" => {
                Change::Undecided("provided capability or state type changed".into())
            }
            None if kind != "bind" => Change::Added,
            _ => Change::Undecided("provider selection or initial state changed".into()),
        };
        edits.push(BindingChange { kind, name, change });
    }
    for ((kind, name), _) in before {
        let change = if kind == "bind" {
            Change::Undecided("entry point no longer binds providers".into())
        } else {
            Change::Removed
        };
        edits.push(BindingChange { kind, name, change });
    }
    edits
}
