//! The comparison as text for people and as JSON for agents. The JSON schema
//! is documented in `docs/diff.md`; it is versioned and may change until the
//! first release.

use super::{Change, Comparison, Loosening, Verdict};
use crate::Inputs;

/// The comparison schema's version.
pub const VERSION: u32 = 3;

fn values(inputs: &Inputs) -> String {
    if inputs.is_empty() {
        return "every input".to_string();
    }
    inputs
        .iter()
        .map(|(n, v)| format!("{n} = {v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn loosening_text(loosening: &Loosening) -> String {
    match loosening {
        Loosening::Opens(inputs) => format!("open when now covers {}", values(inputs)),
        Loosening::Effects(names) => format!("added effects: {}", names.join(", ")),
        Loosening::Removed(names) => format!("removed {}", names.join(", ")),
        Loosening::Rejects(inputs) => {
            format!("the new contract no longer accepts {}", values(inputs))
        }
        Loosening::Allows(inputs, result) => format!(
            "for {}, the new contract allows result = {result}, which the old one ruled out",
            values(inputs)
        ),
    }
}

impl Verdict {
    /// The verdict's name, as the comparison writes it.
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Kept => "kept",
            Verdict::Weakened => "weakened",
            Verdict::Undecided => "undecided",
        }
    }
}

impl Change {
    /// The change's name, as the comparison writes it.
    pub fn name(&self) -> &'static str {
        match self {
            Change::Equivalent => "equivalent",
            Change::Stronger => "stronger",
            Change::Weaker(_) => "weaker",
            Change::Incomparable(_) => "incomparable",
            Change::Undecided(_) => "undecided",
            Change::Added => "added",
            Change::Removed => "removed",
            Change::Renamed(_) => "renamed",
            Change::SignatureChanged => "signature_changed",
            Change::NoContract => "no_contract",
        }
    }
}

fn change_text(name: &str, change: &Change) -> String {
    let detail = match change {
        Change::Weaker(l) | Change::Incomparable(l) => format!(": {}", loosening_text(l)),
        Change::Undecided(reason) => format!(": {reason}"),
        Change::Renamed(old) => format!(": was `{old}`"),
        Change::Removed => ": its guarantees are gone".to_string(),
        Change::SignatureChanged => {
            ": its types, outside names, visibility or runtime status changed".to_string()
        }
        _ => String::new(),
    };
    format!("{:<12} {}{detail}", change.name(), name)
}

/// The comparison as text, followed by the verdict.
pub fn text(comparison: &Comparison) -> String {
    let mut lines: Vec<String> = comparison
        .functions
        .iter()
        .map(|f| {
            let mut line = change_text(&f.name, &f.change);
            if let Some(callers) = &f.changed_spec_callers {
                let outcomes = callers
                    .iter()
                    .filter_map(|name| {
                        comparison
                            .functions
                            .iter()
                            .find(|c| {
                                c.name == *name
                                    || matches!(&c.change, Change::Renamed(old) if old == name)
                            })
                            .map(|c| format!("{} {}", c.name, c.change.name()))
                    })
                    .collect::<Vec<_>>();
                let summary = if outcomes.is_empty() {
                    "no local contract callers".to_string()
                } else {
                    outcomes.join(", ")
                };
                line += &format!("\n             spec body changed: {} ({summary})", f.name);
            }
            line
        })
        .collect();
    for m in &comparison.machines {
        lines.push(change_text(&format!("machine {}", m.name), &m.change));
    }
    for b in &comparison.bindings {
        lines.push(change_text(&format!("{} {}", b.kind, b.name), &b.change));
    }
    for e in &comparison.examples {
        lines.push(format!("{:<12} {} ({})", e.change.name(), e.text, e.name));
    }
    let prose = |value: &Option<String>| {
        value
            .as_deref()
            .map_or_else(|| "(none)".to_owned(), crate::syntax::quoted)
    };
    for i in &comparison.intents {
        lines.push(format!(
            "intent changed: {}: {} -> {}",
            i.name,
            prose(&i.old),
            prose(&i.new)
        ));
    }
    let loosened = comparison
        .functions
        .iter()
        .filter(|f| {
            matches!(
                f.change,
                Change::Weaker(_) | Change::Incomparable(_) | Change::Removed
            )
        })
        .count();
    let mut summary = format!(
        "{loosened} of {} functions loosened",
        comparison.functions.len()
    );
    if !comparison.machines.is_empty() || !comparison.examples.is_empty() {
        summary += &format!(
            ", {} machines compared, {} example edits",
            comparison.machines.len(),
            comparison.examples.len()
        );
    }
    lines.push(format!(
        "contracts    {} ({summary})",
        comparison.verdict.name()
    ));
    lines.join("\n")
}

fn inputs_json(inputs: &Inputs) -> serde_json::Value {
    inputs
        .iter()
        .map(|(name, value)| serde_json::json!({ "name": name, "value": value }))
        .collect()
}

fn change_json(name: &str, change: &Change) -> serde_json::Value {
    let mut entry = serde_json::json!({ "name": name, "change": change.name() });
    match change {
        Change::Weaker(l) | Change::Incomparable(l) => {
            entry["loosening"] = match l {
                Loosening::Opens(inputs) => serde_json::json!({ "opens": inputs_json(inputs) }),
                Loosening::Effects(names) => serde_json::json!({ "effects": names }),
                Loosening::Removed(names) => serde_json::json!({ "removed": names }),
                Loosening::Rejects(inputs) => serde_json::json!({
                    "rejects": inputs_json(inputs),
                }),
                Loosening::Allows(inputs, result) => serde_json::json!({
                    "allows": { "inputs": inputs_json(inputs), "result": result },
                }),
            };
        }
        Change::Undecided(reason) => entry["reason"] = serde_json::json!(reason),
        Change::Renamed(old) => entry["was"] = serde_json::json!(old),
        _ => {}
    }
    entry
}

/// The comparison as JSON, for the programs at `old` and `new`.
pub fn json(comparison: &Comparison, old: &str, new: &str) -> String {
    let functions: Vec<serde_json::Value> = comparison
        .functions
        .iter()
        .map(|f| {
            let mut entry = change_json(&f.name, &f.change);
            if let Some(callers) = &f.changed_spec_callers {
                entry["spec_body_changed"] = serde_json::json!(true);
                entry["contract_callers"] = serde_json::json!(callers);
            }
            entry
        })
        .collect();
    let machines: Vec<_> = comparison
        .machines
        .iter()
        .map(|m| change_json(&m.name, &m.change))
        .collect();
    let bindings: Vec<_> = comparison
        .bindings
        .iter()
        .map(|b| {
            let mut entry = change_json(&b.name, &b.change);
            entry["kind"] = serde_json::json!(b.kind);
            entry
        })
        .collect();
    let examples: Vec<_> = comparison
        .examples
        .iter()
        .map(|e| serde_json::json!({ "name": e.name, "change": e.change.name(), "text": e.text }))
        .collect();
    let intents: Vec<_> = comparison
        .intents
        .iter()
        .map(|i| serde_json::json!({ "name": i.name, "old": i.old, "new": i.new }))
        .collect();
    let document = serde_json::json!({
        "comparison": VERSION,
        "accord": env!("CARGO_PKG_VERSION"),
        "old": old,
        "new": new,
        "verdict": comparison.verdict.name(),
        "functions": functions,
        "machines": machines,
        "bindings": bindings,
        "examples": examples,
        "intents": intents,
    });
    serde_json::to_string_pretty(&document).unwrap_or_default()
}
