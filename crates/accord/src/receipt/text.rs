//! The receipt as text: each function's review view, then the program's
//! standing and its diagnostics.

use super::{diagnostics, json, review};
use crate::{
    Definition, DefinitionKind, Determinacy, ExampleRun, Inputs, Openness, Outcome, Refutation,
    Report, Run, Standing, Stopped, Strength, TraceStep, Verdict,
};

fn values(inputs: &Inputs) -> String {
    if inputs.is_empty() {
        return "no inputs".to_string();
    }
    inputs
        .iter()
        .map(|(n, v)| format!("{n} = {v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A run, one step to a line.
fn trace_text(steps: &[TraceStep]) -> String {
    steps
        .iter()
        .map(|step| match &step.state {
            Some(state) => format!("             {} leaves {}", step.call, values(state)),
            None => format!("             {} fails here", step.call),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// What exploring the reachable states covered, for an obligation that
/// consulted it.
fn exploration_text(verdict: &Verdict) -> Option<String> {
    let exploration = verdict.exploration.as_ref()?;
    let reach = match exploration.stopped {
        Stopped::Answered => "until every open question had a run".to_string(),
        Stopped::Exhausted if exploration.complete => "all of them".to_string(),
        Stopped::Exhausted => "not all".to_string(),
        Stopped::StateLimit => "as many as it keeps".to_string(),
        Stopped::CallLimit => format!("until its runs made {} calls", exploration.calls),
    };
    let mut line = format!(
        "             explored {}, {reach} (trusted, not proved)",
        super::states(exploration.states),
    );
    for sampled in &exploration.sampled {
        line = format!("{line}\n             it tried `{sampled}` only on a few samples");
    }
    if let Some(trace) = &exploration.trace {
        line = format!("{line}\n{}", trace_text(trace));
    }
    Some(line)
}

fn verdict_text(verdict: &Verdict) -> String {
    if !verdict.stand_in.is_empty() {
        let args = verdict
            .stand_in
            .iter()
            .map(|(n, t)| format!("{n} = {}", t.name()))
            .collect::<Vec<_>>()
            .join(", ");
        return format!(
            "{}\n             concrete stand-in {args}",
            outcome_text(verdict)
        );
    }
    match exploration_text(verdict) {
        Some(note) => format!("{}\n{note}", outcome_text(verdict)),
        None => outcome_text(verdict),
    }
}

fn outcome_text(verdict: &Verdict) -> String {
    let reused = match (verdict.reused, &verdict.outcome) {
        (false, _) => "",
        (true, Outcome::Blocked) => "  [ledger result withheld]",
        (true, _) => "  [reused]",
    };
    let clause = if verdict.kind == crate::ObligationKind::RowReachability {
        "some admitted input reaches this row first (existential)"
    } else {
        &verdict.clause
    };
    let place = format!(
        "{} (line {}): {}{reused}",
        verdict.function, verdict.line, clause
    );
    match &verdict.outcome {
        Outcome::Proved { witness: None } => format!("proved       {place}"),
        Outcome::Proved {
            witness: Some(inputs),
        } => format!(
            "proved       {place}\n             reached with {}",
            values(inputs)
        ),
        Outcome::Refuted {
            evidence: Refutation::Counterexample(inputs),
        } => format!(
            "refuted      {place}\n             fails with {}",
            values(inputs)
        ),
        Outcome::Refuted {
            evidence: Refutation::NoSuchInput,
        } => format!("refuted      {place}\n             no input reaches it"),
        Outcome::Refuted {
            evidence: Refutation::Trace(steps),
        } => format!("refuted      {place}\n{}", trace_text(steps)),
        Outcome::NotInductive {
            inputs,
            unenumerated,
        } if unenumerated.is_empty() => format!(
            "not inductive {place}\n             not proved from the invariants alone: from {}, which no run from an init was found to reach; a helper invariant may settle it",
            values(inputs)
        ),
        Outcome::NotInductive {
            inputs,
            unenumerated,
        } => {
            let names = unenumerated
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(" and ");
            format!(
                "not inductive {place}\n             not proved from the invariants alone: from {}; the explorer couldn't enumerate {names}, so no run tried this step: bound {names} with a `requires`",
                values(inputs)
            )
        }
        Outcome::Undecided { reason } => format!("undecided    {place}\n             {reason}"),
        Outcome::Unsupported { reason } => {
            format!("unsupported  {place}\n             {reason}")
        }
        Outcome::Blocked => format!("blocked      {place}\n             {}", review::WITHHELD),
        Outcome::WeakCallee { inputs, calls } => format!(
            "weak callee  {place}\n             not proved from the contracts it calls: fails with {} only when {}, which the callee's contract allows and its body doesn't give",
            values(inputs),
            calls
                .iter()
                .map(|(call, value)| format!("`{call}` gives {value}"))
                .collect::<Vec<_>>()
                .join(" and ")
        ),
    }
}

fn example_text(example: &ExampleRun) -> String {
    let place = format!(
        "{} (line {}): {}",
        example.function, example.line, example.text
    );
    match &example.run {
        Run::Passed => format!("passed       {place}"),
        Run::Failed { reason } => format!("failed       {place}\n             {reason}"),
    }
}

fn strength_text(strength: &Strength) -> Vec<String> {
    let mut lines: Vec<String> = strength
        .survivors
        .iter()
        .map(|s| {
            format!(
                "weak         {}: {}
             for {}, the code gives {} and the change gives {}; the contract allows both",
                strength.function,
                s.change,
                values(&s.inputs),
                s.original,
                s.mutant
            )
        })
        .collect();
    let not_tried = if strength.not_tried > 0 {
        format!(", {} not tried", strength.not_tried)
    } else {
        String::new()
    };
    let rejected = if strength.rejected > 0 {
        format!(", {} rejected", strength.rejected)
    } else {
        String::new()
    };
    lines.push(format!(
        "strength     {}: {} {}: {} caught{rejected}, {} equivalent, {} surviving, {} undecided{not_tried}",
        strength.function,
        strength.tried,
        if strength.tried == 1 {
            "mutant"
        } else {
            "mutants"
        },
        strength.caught,
        strength.equivalent,
        strength.survivors.len(),
        strength.undecided
    ));
    lines
}

fn openness_text(d: &Determinacy) -> Vec<String> {
    let mut lines: Vec<String> = d
        .free
        .iter()
        .map(|clause| format!("free         {}: {clause}", d.function))
        .collect();
    lines.extend(match &d.openness {
        Openness::Determined => None,
        Openness::Open {
            inputs,
            results,
            code,
        } => Some(format!(
            "open         {}: for {}, the contract allows both {} and {} (the code gives {})",
            d.function,
            values(inputs),
            results.0,
            results.1,
            code
        )),
        Openness::Undecided { reason } => Some(format!(
            "undecided    {}: whether the contract determines the result\n             {reason}",
            d.function
        )),
        Openness::Blocked => Some(format!(
            "blocked      {}: whether the contract determines the result\n             {}",
            d.function,
            review::WITHHELD
        )),
    });
    lines
}

/// A function's examples, open cases and contract strength.
fn contract_text(report: &Report, definition: &Definition) -> Vec<String> {
    let mut lines = Vec::new();
    let examples: Vec<_> = report
        .examples
        .iter()
        .filter(|e| e.function == definition.name)
        .collect();
    if examples.is_empty() {
        lines.push("examples     none declared".to_string());
    }
    lines.extend(examples.into_iter().map(example_text));
    match report
        .openness
        .iter()
        .find(|o| o.function == definition.name)
    {
        Some(o) => {
            lines.extend(openness_text(o));
            if matches!(o.openness, Openness::Determined) {
                lines.push(
                    "open_cases   none outside declared freedoms (search settled)".to_string(),
                );
            }
            if o.free.is_empty() {
                lines.push("freedoms     none declared".to_string());
            }
        }
        None => lines.push("open_cases   not searched (no ensures)".to_string()),
    }
    match report
        .strength
        .iter()
        .find(|s| s.function == definition.name)
    {
        Some(s) => lines.extend(strength_text(s)),
        None => lines.push("strength     not run".to_string()),
    }
    lines
}

/// What a spec function claims, that it is defined for every input, and
/// whether its obligations, `verdicts`, settle it.
fn definedness_text(definition: &Definition, verdicts: &[&Verdict]) -> String {
    let total = verdicts.len();
    let proved = verdicts
        .iter()
        .filter(|v| matches!(v.outcome, Outcome::Proved { .. }))
        .count();
    let claim = match (definition.standing, total) {
        (Standing::Verified, 0) => {
            "for every input (0 obligations: none of its operations can fail)".to_string()
        }
        (Standing::Verified, _) => {
            format!("for every input ({proved} of {total} obligations proved)")
        }
        // A spec function calls only spec functions, so with no obligation
        // of its own, one of those is what isn't proved defined.
        (Standing::Incomplete | Standing::Failed | Standing::Unverified, 0) => {
            "not proved (0 obligations of its own; it calls a spec function not proved defined)"
                .to_string()
        }
        (Standing::Incomplete | Standing::Failed | Standing::Unverified, _) => {
            format!("not proved ({proved} of {total} obligations proved)")
        }
    };
    format!("defined      {}: {claim}", definition.name)
}

/// What the definition trusts and no solver checked for it: each runtime
/// operation it reaches, and each order law only one solver proves.
fn trusted_text(definition: &Definition) -> Vec<String> {
    let mut lines: Vec<String> = definition
        .runtime_dependencies
        .iter()
        .map(|d| {
            let effects = if d.effects.is_empty() {
                String::new()
            } else {
                format!(" / {{ {} }}", d.effects.join(", "))
            };
            format!(
                "trusted      runtime fn {} -> {}{effects}, {}: {}",
                d.name,
                d.result_type.name(),
                if d.direct { "direct" } else { "transitive" },
                review::RUNTIME_ASSUMPTIONS.join(", ")
            )
        })
        .collect();
    lines.extend(review::trusted_axioms(definition).iter().map(|a| {
        format!(
            "trusted      order law of {}, {} on {}: {}, z3_only",
            a.parameter,
            a.law,
            a.ty.name(),
            a.statement
        )
    }));
    lines
}

/// The receipt as text: each obligation and example, each open case, each
/// contract's strength when it was judged, then each function's standing and
/// the file's.
pub fn text(report: &Report) -> String {
    let mut lines = Vec::new();
    for definition in &report.definitions {
        let file = definition
            .file
            .as_ref()
            .map_or(String::new(), |f| format!(" ({f})"));
        let spec = definition.kind == DefinitionKind::SpecFunction;
        // The signature says `spec fn`, so the label needn't.
        let label = if spec {
            DefinitionKind::Function.name()
        } else {
            definition.kind.name()
        };
        lines.push(format!(
            "{label:<13}{}{file}",
            review::signature(definition)
        ));
        let metadata = json::definition_json(report, definition);
        lines.push(format!(
            "review_hash  {}",
            metadata["review_hash"].as_str().unwrap_or_default()
        ));
        for (name, variants) in &definition.enums {
            lines.push(format!(
                "type         enum {name} {{ {} }}",
                variants.join(", ")
            ));
        }
        lines.push(match &definition.intent {
            Some(intent) => format!(
                "intent       {}{file} (unchecked): {intent}",
                definition.name
            ),
            None => format!("intent       {}{file}: not declared", definition.name),
        });
        for (line, clause) in &definition.support {
            lines.push(format!("support      line {line}: {clause}"));
        }
        if definition.specification.is_empty() {
            lines.push("specification none declared".to_string());
        }
        for (line, clause) in &definition.specification {
            lines.push(format!("specification line {line}: {clause}"));
        }
        let verdicts: Vec<_> = report
            .verdicts
            .iter()
            .filter(|v| v.function == definition.name)
            .collect();
        lines.extend(verdicts.iter().map(|v| verdict_text(v)));
        if !verdicts
            .iter()
            .any(|v| matches!(v.outcome, Outcome::Refuted { .. }))
        {
            lines.push("counterexamples none reported (this alone is not a proof)".to_string());
        }
        if spec {
            lines.push(definedness_text(definition, &verdicts));
        } else {
            lines.extend(contract_text(report, definition));
        }
        for (kind, message) in review::limits(report, definition) {
            lines.push(format!("not_proved   {kind}: {message}"));
        }
        lines.extend(trusted_text(definition));
        let named = |names: &[String]| {
            names
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut waits = Vec::new();
        if !definition.unverified_callees.is_empty() {
            waits.push(format!(
                "calls {}, not verified",
                named(&definition.unverified_callees)
            ));
        }
        if !definition.unverified_specs.is_empty() {
            waits.push(format!(
                "rests on spec fn {}, not proved defined",
                named(&definition.unverified_specs)
            ));
        }
        let callees = if waits.is_empty() {
            String::new()
        } else {
            format!(" ({})", waits.join("; "))
        };
        lines.push(format!(
            "standing     {}{file}: {}{callees}",
            definition.name,
            definition.standing.name()
        ));
    }
    for finding in diagnostics::findings(report) {
        lines.push(format!(
            "diagnostic   {} {}: {} ({})",
            finding["code"].as_str().unwrap_or_default(),
            finding["function"].as_str().unwrap_or_default(),
            finding["action"].as_str().unwrap_or_default(),
            finding["evidence"].as_str().unwrap_or_default()
        ));
    }
    let proved = report
        .verdicts
        .iter()
        .filter(|v| matches!(v.outcome, Outcome::Proved { .. }))
        .count();
    let passed = report
        .examples
        .iter()
        .filter(|e| e.run == Run::Passed)
        .count();
    let mut hits = std::collections::BTreeMap::new();
    for verdict in report.verdicts.iter().filter(|v| v.reused) {
        let outcome = match verdict.outcome {
            Outcome::Proved { .. } => "proved",
            Outcome::Refuted { .. } => "refuted",
            Outcome::Blocked => "blocked",
            Outcome::WeakCallee { .. } => "weak_callee",
            Outcome::NotInductive { .. } => "not_inductive",
            Outcome::Undecided { .. } => "undecided",
            Outcome::Unsupported { .. } => "unsupported",
        };
        *hits.entry(outcome).or_insert(0usize) += 1;
    }
    let reused = hits.values().sum::<usize>();
    let breakdown = if hits.is_empty() {
        String::new()
    } else {
        let counts = hits
            .iter()
            .map(|(name, count)| format!("{count} {name}"))
            .collect::<Vec<_>>();
        format!(" ({})", counts.join(", "))
    };
    let what = if report.definitions.iter().any(|d| d.file.is_some()) {
        "the folder"
    } else {
        "the file"
    };
    lines.push(format!(
        "standing     {what}: {} ({proved} of {} obligations proved, {reused} reused from the ledger{breakdown}; {passed} of {} examples passed)",
        report.standing.name(),
        report.verdicts.len(),
        report.examples.len()
    ));
    lines.join("\n")
}
