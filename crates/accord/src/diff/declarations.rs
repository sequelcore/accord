//! Declarations outside the function strength relation. Compare checked
//! structure, keeping source locations and formatting out of the decision.

use super::{Change, ExampleChange, IntentChange, Loosening, MachineChange};
use crate::identity::expression_key;
use crate::syntax::{ClauseKind, Function, Machine, Program, Role, Type};
use crate::{evidence, identity};

pub(super) fn intent(
    edits: &mut Vec<IntentChange>,
    name: &str,
    old: &Option<String>,
    new: &Option<String>,
) {
    if old != new {
        edits.push(IntentChange {
            name: name.to_owned(),
            old: old.clone(),
            new: new.clone(),
        });
    }
}

/// An example's identity excludes the body it exercises. Ordinary arguments
/// are already ordered by parameter, so labels need not survive a rename.
#[derive(PartialEq)]
struct Example<'a> {
    machine: bool,
    name: &'a str,
    inputs: Vec<Vec<u8>>,
    expected: Vec<u8>,
}

fn examples_in(program: &Program) -> Vec<(Example<'_>, &str)> {
    let calls = program.examples.iter().map(|e| {
        let key = Example {
            machine: false,
            name: &e.function,
            inputs: e.args.iter().map(|(_, x)| expression_key(x)).collect(),
            expected: expression_key(&e.expected),
        };
        (key, e.text.as_str())
    });
    let runs = program.machine_examples.iter().map(|e| {
        let key = Example {
            machine: true,
            name: &e.machine,
            inputs: e.steps.iter().map(expression_key).collect(),
            expected: expression_key(&e.gives),
        };
        (key, e.text.as_str())
    });
    calls.chain(runs).collect()
}

pub(super) fn examples(old: &Program, new: &Program) -> Vec<ExampleChange> {
    let mut remaining = examples_in(old);
    let mut edits = Vec::new();
    for (key, text) in examples_in(new) {
        if let Some(i) = remaining.iter().position(|(old, _)| *old == key) {
            remaining.remove(i);
        } else {
            edits.push(ExampleChange {
                name: key.name.to_owned(),
                text: text.to_owned(),
                change: Change::Added,
            });
        }
    }
    edits.extend(remaining.into_iter().map(|(key, text)| ExampleChange {
        name: key.name.to_owned(),
        text: text.to_owned(),
        change: Change::Removed,
    }));
    edits
}

pub(super) fn machines(
    old: &Program,
    new: &Program,
    intents: &mut Vec<IntentChange>,
) -> Vec<MachineChange> {
    let mut changes = Vec::new();
    for m in &new.machines {
        let change = match old.machines.iter().find(|a| a.name == m.name) {
            Some(a) => compare_machine((old, a), (new, m), intents),
            None => Change::Added,
        };
        changes.push(MachineChange {
            name: m.name.clone(),
            change,
        });
    }
    for m in &old.machines {
        if !new.machines.iter().any(|b| m.name == b.name) {
            changes.push(MachineChange {
                name: m.name.clone(),
                change: Change::Removed,
            });
        }
    }
    changes
}

fn member_name(f: &Function) -> String {
    let kind = match f.machine.map(|m| m.role) {
        Some(Role::Init) => "init",
        Some(Role::Event) => "event",
        Some(Role::Observer) => "observer",
        None => unreachable!("only machine members are compared here"),
    };
    format!("{kind} {}", f.name)
}

/// Checking copies each invariant onto every member. Compare them once so
/// adding a claim doesn't also look like rewriting every transition.
fn without_invariants(machine: &Machine) -> Machine {
    let mut m = machine.clone();
    for f in m
        .inits
        .iter_mut()
        .chain(&mut m.events)
        .chain(&mut m.observers)
    {
        f.clauses.retain(|c| c.kind != ClauseKind::Invariant);
    }
    m
}

fn compare_machine(
    (old, a): (&Program, &Machine),
    (new, b): (&Program, &Machine),
    intents: &mut Vec<IntentChange>,
) -> Change {
    intent(intents, &b.name, &a.intent, &b.intent);
    let mut removed = Vec::new();
    let mut changed = Vec::new();
    if a.public != b.public {
        changed.push("visibility".to_owned());
    }
    if a.state != b.state
        || a.state.iter().any(|(_, ty)| {
            let Type::Enum(name) = ty else { return false };
            let before = old.enums.iter().find(|e| e.name == *name);
            let after = new.enums.iter().find(|e| e.name == *name);
            before.map(|e| (&e.variants, &e.values)) != after.map(|e| (&e.variants, &e.values))
        })
    {
        changed.push("state fields".to_owned());
    }

    let mut claims: Vec<_> = b
        .invariants
        .iter()
        .map(|c| (c.helper, expression_key(&c.expr)))
        .collect();
    let mut missing = Vec::new();
    for c in &a.invariants {
        let key = (c.helper, expression_key(&c.expr));
        if let Some(i) = claims.iter().position(|other| *other == key) {
            claims.swap_remove(i);
        } else {
            missing.push(c.text.clone());
        }
    }
    if claims.is_empty() {
        removed.extend(missing);
    } else {
        changed.extend(missing);
    }

    let left = evidence::callee_view(old, a);
    let right = evidence::callee_view(new, b);
    let before = without_invariants(a);
    let after = without_invariants(b);
    let members = identity::members(&right, &after);
    for u in identity::members(&left, &before) {
        let f = u.source;
        let Some(v) = members.iter().find(|v| v.source.name == f.name) else {
            removed.push(member_name(f));
            continue;
        };
        intent(
            intents,
            &format!("{}.{}", b.name, f.name),
            &f.intent,
            &v.source.intent,
        );
        if u.hash != v.hash || u.callee_bodies != v.callee_bodies {
            changed.push(member_name(f));
        }
    }
    for v in &members {
        if !a.members().any(|f| f.name == v.source.name) {
            changed.push(format!("added {}", member_name(v.source)));
        }
    }
    if !removed.is_empty() {
        Change::Weaker(Loosening::Removed(removed))
    } else if !changed.is_empty() {
        Change::Undecided(format!("machine changed: {}", changed.join(", ")))
    } else if !claims.is_empty() {
        Change::Stronger
    } else {
        Change::Equivalent
    }
}
