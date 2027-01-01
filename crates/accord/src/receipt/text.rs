//! The full text review and the failure-first summary for `accord check`.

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
            Some(state) => format!("{} leaves {}", step.call, values(state)),
            None => format!("{} fails here", step.call),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `text` under a line of the receipt, each of its lines indented to follow
/// the label.
fn under(text: &str) -> String {
    text.lines()
        .map(|line| format!("\n             {line}"))
        .collect()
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
        line = format!("{line}{}", under(&trace_text(trace)));
    }
    Some(line)
}

fn verdict_text(verdict: &Verdict) -> String {
    let outcome = outcome_text(verdict);
    match exploration_text(verdict).filter(|_| verdict.stand_in.is_empty()) {
        Some(note) => format!("{outcome}\n{note}"),
        None => outcome,
    }
}

impl Verdict {
    /// What the receipt says beneath the obligation, unindented: the inputs
    /// or the run that refute it or reach it, or why it isn't settled.
    /// `None` for a proof with nothing to show.
    pub(crate) fn detail(&self) -> Option<String> {
        let detail = match &self.outcome {
            Outcome::Proved { witness: None } => return None,
            Outcome::Proved {
                witness: Some(inputs),
            } => format!("reached with {}", values(inputs)),
            Outcome::Refuted {
                evidence: Refutation::Counterexample(inputs),
            } => format!("fails with {}", values(inputs)),
            Outcome::Refuted {
                evidence: Refutation::NoSuchInput,
            } => "no input reaches it".to_string(),
            Outcome::Refuted {
                evidence: Refutation::Trace(steps),
            } => trace_text(steps),
            Outcome::NotInductive {
                inputs,
                unenumerated,
            } if unenumerated.is_empty() => format!(
                "not proved from the invariants alone: from {}, which no run from an init was found to reach; a helper invariant may settle it",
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
                    "not proved from the invariants alone: from {}; the explorer couldn't enumerate {names}, so no run tried this step: bound {names} with a `requires`",
                    values(inputs)
                )
            }
            Outcome::Undecided { reason } | Outcome::Unsupported { reason } => reason.clone(),
            Outcome::Blocked => review::WITHHELD.to_string(),
            Outcome::WeakCallee { inputs, calls } => format!(
                "not proved from the contracts it calls: fails with {} only when {}, which the callee's contract allows and its body doesn't give",
                values(inputs),
                calls
                    .iter()
                    .map(|(call, value)| format!("`{call}` gives {value}"))
                    .collect::<Vec<_>>()
                    .join(" and ")
            ),
        };
        if self.stand_in.is_empty() {
            return Some(detail);
        }
        let args = self
            .stand_in
            .iter()
            .map(|(n, t)| format!("{n} = {}", t.name()))
            .collect::<Vec<_>>()
            .join(", ");
        Some(format!("{detail}\nconcrete stand-in {args}"))
    }
}

impl ExampleRun {
    /// What the receipt says beneath an example that failed; `None` for one
    /// that passed.
    pub(crate) fn detail(&self) -> Option<&str> {
        match &self.run {
            Run::Passed => None,
            Run::Failed { reason } => Some(reason),
        }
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
    let label = match &verdict.outcome {
        Outcome::Proved { .. } => "proved",
        Outcome::Refuted { .. } => "refuted",
        Outcome::NotInductive { .. } => "not inductive",
        Outcome::Undecided { .. } => "undecided",
        Outcome::Unsupported { .. } => "unsupported",
        Outcome::Blocked => "blocked",
        Outcome::WeakCallee { .. } => "weak callee",
    };
    let detail = verdict.detail().map_or(String::new(), |d| under(&d));
    format!("{label:<12} {place}{detail}")
}

fn example_text(example: &ExampleRun) -> String {
    let place = format!(
        "{} (line {}): {}",
        example.function, example.line, example.text
    );
    match example.detail() {
        None => format!("passed       {place}"),
        Some(reason) => format!("failed       {place}{}", under(reason)),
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
        None if review::has_clause(definition, "ensures") => {
            lines.push("open_cases   not searched (the contract is its capability's)".to_string())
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
        (_, 0) => {
            "not proved (0 obligations of its own; it calls a spec function not proved defined)"
                .to_string()
        }
        (_, _) => {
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
                "trusted      {} {} -> {}{effects}, {}: {}",
                if d.is_operation() {
                    "operation"
                } else {
                    "runtime fn"
                },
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
    check_output(report, true)
}

/// The command's text view. Keep the original report in source order so
/// diagnostic pointers still refer to the same entries in the JSON receipt.
#[doc(hidden)]
pub fn check_output(report: &Report, verbose: bool) -> String {
    let mut lines = Vec::new();
    let mut warnings = Vec::new();
    for name in &report.empty_domains {
        warnings.push(format!(
            "warning      {name}: no input satisfies all its `requires` clauses\n             \
             The proof covers no calls. Check the requirements."
        ));
    }
    for idle in &report.idle_ensures {
        warnings.push(format!(
            "warning      {}: no input satisfies the left side of an `implies`\n             \
             line {}: {}\n             \
             That part of the clause claims nothing. Check its condition.",
            idle.function, idle.line, idle.clause
        ));
    }
    let counts = if verbose {
        lines.append(&mut warnings);
        reviews(report, report.definitions.iter(), &mut lines, true);
        String::new()
    } else {
        let definitions = &report.definitions;
        for standing in [
            Standing::Failed,
            Standing::Incomplete,
            Standing::Unverified,
            Standing::NoPostcondition,
        ] {
            let group = definitions.iter().filter(|d| d.standing == standing);
            reviews(report, group, &mut lines, false);
        }
        let verified = definitions
            .iter()
            .filter(|d| d.standing == Standing::Verified)
            .count();
        format!("{verified} of {} definitions verified; ", definitions.len())
    };
    let mut findings = diagnostics::findings(report);
    if !verbose {
        findings.sort_by_key(|f| {
            let standing = report
                .definitions
                .iter()
                .find(|d| f["function"] == d.name)
                .map(|d| d.standing);
            (
                f["severity"] == "warning",
                match standing {
                    Some(Standing::Failed) => 0,
                    Some(Standing::Incomplete) => 1,
                    _ => 2,
                },
            )
        });
    }
    for finding in findings {
        if finding["severity"] == "warning" {
            lines.append(&mut warnings);
        }
        let place = match (verbose, finding["line"].as_u64()) {
            (false, Some(line)) => match finding["file"].as_str() {
                Some(file) => format!(" ({file}:{line})"),
                None => format!(" (line {line})"),
            },
            _ => String::new(),
        };
        lines.push(format!(
            "diagnostic   {} {}: {} ({}){place}",
            finding["code"].as_str().unwrap_or_default(),
            finding["function"].as_str().unwrap_or_default(),
            finding["action"].as_str().unwrap_or_default(),
            finding["evidence"].as_str().unwrap_or_default()
        ));
    }
    lines.extend(warnings);
    lines.push(standing_text(report, &counts));
    lines.join("\n")
}

fn reviews<'a>(
    report: &Report,
    definitions: impl Iterator<Item = &'a Definition>,
    lines: &mut Vec<String>,
    verbose: bool,
) {
    for definition in definitions {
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
        if verbose {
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
        } else {
            let verdicts = || {
                report
                    .verdicts
                    .iter()
                    .filter(|v| v.function == definition.name)
            };
            lines.extend(
                verdicts()
                    .filter(|v| matches!(v.outcome, Outcome::Refuted { .. }))
                    .map(verdict_text),
            );
            lines.extend(
                report
                    .examples
                    .iter()
                    .filter(|e| e.function == definition.name && e.run != Run::Passed)
                    .map(example_text),
            );
            if let Some(o) = report
                .openness
                .iter()
                .find(|o| o.function == definition.name)
            {
                lines.extend(openness_text(o));
            }
            lines.extend(
                verdicts()
                    .filter(|v| {
                        !matches!(
                            v.outcome,
                            Outcome::Refuted { .. } | Outcome::Proved { witness: None }
                        )
                    })
                    .map(verdict_text),
            );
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
}

fn standing_text(report: &Report, counts: &str) -> String {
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
    format!(
        "standing     {what}: {} ({counts}{proved} of {} obligations proved, {reused} reused from the ledger{breakdown}; {passed} of {} examples passed)",
        report.standing.name(),
        report.verdicts.len(),
        report.examples.len()
    )
}

#[cfg(test)]
mod tests {
    use super::{example_text, verdict_text};
    use crate::{
        ExampleRun, Inputs, ObligationKind, Outcome, Refutation, Run, TraceStep, Type, Verdict,
        Width,
    };

    fn verdict(outcome: Outcome) -> Verdict {
        Verdict {
            stand_in: Vec::new(),
            kind: ObligationKind::Postcondition,
            function: "f".to_string(),
            clause: "ensures result > 0".to_string(),
            line: 2,
            outcome,
            key: String::new(),
            definition: String::new(),
            reused: false,
            exploration: None,
            parameters: Vec::new(),
        }
    }

    fn input(name: &str, value: &str) -> Inputs {
        vec![(name.to_string(), value.to_string())]
    }

    #[test]
    fn a_detail_is_the_receipts_text_without_its_layout() {
        let counterexample = Outcome::Refuted {
            evidence: Refutation::Counterexample(input("n", "-1")),
        };
        let refuted = verdict(counterexample.clone());
        assert_eq!(refuted.detail().as_deref(), Some("fails with n = -1"));
        assert_eq!(
            verdict_text(&refuted),
            "refuted      f (line 2): ensures result > 0\n             fails with n = -1"
        );

        let mut generic = verdict(counterexample);
        generic.stand_in = vec![("T".to_string(), Type::Int(Width::I64))];
        assert_eq!(
            generic.detail().as_deref(),
            Some("fails with n = -1\nconcrete stand-in T = i64")
        );

        let run = verdict(Outcome::Refuted {
            evidence: Refutation::Trace(vec![
                TraceStep {
                    call: "start()".to_string(),
                    state: Some(input("level", "0")),
                },
                TraceStep {
                    call: "drop()".to_string(),
                    state: None,
                },
            ]),
        });
        assert_eq!(
            run.detail().as_deref(),
            Some("start() leaves level = 0\ndrop() fails here")
        );
        assert_eq!(
            verdict_text(&run),
            "refuted      f (line 2): ensures result > 0\n             start() leaves level = 0\n             drop() fails here"
        );

        let proved = verdict(Outcome::Proved { witness: None });
        assert_eq!(proved.detail(), None);
        assert_eq!(
            verdict_text(&proved),
            "proved       f (line 2): ensures result > 0"
        );
        let stuck = verdict(Outcome::NotInductive {
            inputs: input("level", "3"),
            unenumerated: Vec::new(),
        });
        assert!(verdict_text(&stuck).starts_with("not inductive f (line 2)"));
    }

    #[test]
    fn a_failed_example_gives_its_reason() {
        let mut example = ExampleRun {
            function: "f".to_string(),
            text: "example f(n: 1) == 2".to_string(),
            line: 5,
            run: Run::Failed {
                reason: "it gives 1".to_string(),
            },
        };
        assert_eq!(example.detail(), Some("it gives 1"));
        assert_eq!(
            example_text(&example),
            "failed       f (line 5): example f(n: 1) == 2\n             it gives 1"
        );
        example.run = Run::Passed;
        assert_eq!(example.detail(), None);
    }
}
