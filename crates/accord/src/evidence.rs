//! Everything one check establishes: each obligation's outcome, each
//! example's run, and the standing they add up to.

mod machine;
mod stand_in;
mod standing;

use standing::{file_standing, standing_of, with_callees, withhold, withhold_openness};

use crate::syntax::{Clause, ClauseKind, Expr};
use crate::{
    Definition, DefinitionKind, Determinacy, ExampleRun, IdleEnsures, Inputs, ObligationKind,
    Outcome, Refutation, Report, Run, Solvers, Standing, Verdict, identity, interpret, mutation,
    obligation, openness, syntax,
};

/// The value a model gives each runtime call of `o`, named by the call as
/// written and its place among the function's potentially effectful calls.
fn runtime_values(unit: &identity::Unit, o: &obligation::Obligation, model: &Inputs) -> Inputs {
    o.calls
        .iter()
        .filter_map(|(constant, call)| {
            let syntax::Expr::Call(name, _, site) = call else {
                return None;
            };
            let callee = o
                .program
                .functions
                .iter()
                .find(|f| f.name == *name && f.is_runtime())?;
            let value = model.iter().find(|(n, _)| n == constant)?.1.clone();
            Some((
                format!("{} #{}", site.text, site.call? + 1),
                unit.source_typed_value(&value, &callee.ret),
            ))
        })
        .collect()
}

/// The value of `o`'s `until`'s parameter at `index`, in source terms, when
/// it is about one.
fn taken(
    unit: &identity::Unit,
    o: &obligation::Obligation,
    model: &Inputs,
    index: usize,
) -> Option<String> {
    let (name, ty) = o.stop.as_ref()?.until.params.get(index)?;
    let (_, value) = model.iter().find(|(n, _)| n == name)?;
    Some(unit.source_typed_value(value, ty))
}

/// The input of the run that breaks `o`, a claim of an `until`: the `fold`
/// takes the model's item again and again.
fn fold_input(
    unit: &identity::Unit,
    o: &obligation::Obligation,
    model: &Inputs,
) -> Option<(String, String)> {
    let stop = o.stop.as_ref()?;
    let noun = match stop.until.params.get(1)?.1 {
        crate::Type::Bytes => "chunk",
        _ => "item",
    };
    Some((
        format!("every {noun} of `{}`", stop.fold),
        taken(unit, o, model, 1)?,
    ))
}

/// The state a model has the step of `o`'s `fold` give, by the step's name.
fn step_result(
    unit: &identity::Unit,
    o: &obligation::Obligation,
    model: &Inputs,
) -> Option<(String, String)> {
    let stop = o.stop.as_ref()?;
    Some((stop.step_name.to_string(), taken(unit, o, model, 2)?))
}

/// What the solvers established about `o`, in source terms: a model's call
/// values are kept only to show what a weak callee contract allowed.
fn outcome_of(unit: &identity::Unit, o: &obligation::Obligation, outcome: Outcome) -> Outcome {
    let is_param = |name: &str| o.function.params.iter().any(|(p, _)| p == name);
    let params = |inputs: &Inputs| -> Inputs {
        inputs
            .iter()
            .filter(|(name, _)| is_param(name))
            .cloned()
            .collect()
    };
    let model = match &outcome {
        Outcome::Refuted {
            evidence: Refutation::Counterexample(inputs),
        } => inputs.clone(),
        _ => Inputs::new(),
    };
    let outcome = match outcome {
        Outcome::Proved {
            witness: Some(inputs),
        } => Outcome::Proved {
            witness: Some(params(&inputs)),
        },
        Outcome::Refuted {
            evidence: Refutation::Counterexample(inputs),
        } => Outcome::Refuted {
            evidence: Refutation::Counterexample(params(&inputs)),
        },
        Outcome::WeakCallee { inputs, .. } => {
            let calls = o
                .calls
                .iter()
                .filter_map(|(constant, call)| {
                    let syntax::Expr::Call(name, _, site) = call else {
                        return None;
                    };
                    let value = inputs.iter().find(|(n, _)| n == constant)?.1.clone();
                    let callee = o.program.functions.iter().find(|f| f.name == *name)?;
                    // What the runtime gives before a `fold` isn't what its
                    // `until` rests on: a step's result is.
                    if o.stop.is_some() && callee.is_runtime() {
                        return None;
                    }
                    Some((
                        site.text.clone(),
                        unit.source_typed_value(&value, &callee.ret),
                    ))
                })
                .chain(step_result(unit, o, &inputs))
                .collect();
            Outcome::WeakCallee {
                inputs: params(&inputs),
                calls,
            }
        }
        other => other,
    };
    // The runtime may give any value of its type, so a counterexample
    // through it names the value each runtime call gave, after the inputs.
    match unit.source_outcome(outcome) {
        Outcome::Refuted {
            evidence: Refutation::Counterexample(mut inputs),
        } => {
            inputs.extend(runtime_values(unit, o, &model));
            inputs.extend(fold_input(unit, o, &model));
            Outcome::Refuted {
                evidence: Refutation::Counterexample(inputs),
            }
        }
        other => other,
    }
}

/// All body obligations share the call facts. A single number for a call
/// evaluated on each iteration would make those facts unsound, even on a
/// ledger hit. This applies equally to functions and machine members.
fn decide_body(unit: &identity::Unit, decide: impl FnOnce() -> (Outcome, bool)) -> (Outcome, bool) {
    if unit.repeated_effect {
        let reason =
            "an effectful call in a quantifier can give a different value on each iteration";
        return (
            Outcome::Unsupported {
                reason: reason.into(),
            },
            false,
        );
    }
    decide()
}

/// The runtime operations among `callees`, the runtime functions `unit`
/// reaches, as `program` declares them: those its own code calls first, then
/// those only a function it calls reaches, each in the order it is reached.
/// A `fold`'s traversal is the runtime's too, but is reported as
/// `fold_trusted`, not here.
fn runtime_dependencies(
    program: &syntax::Program,
    unit: &identity::Unit,
    callees: &[String],
) -> Vec<crate::RuntimeDependency> {
    let direct = crate::check::body_callees(unit.source);
    let mut out: Vec<crate::RuntimeDependency> = callees
        .iter()
        .filter_map(|name| {
            let declared = program
                .functions
                .iter()
                .find(|f| &f.name == name && matches!(f.body, syntax::Body::Runtime))?;
            Some(crate::RuntimeDependency {
                name: name.clone(),
                direct: direct.contains(name),
                result_type: declared.ret.clone(),
                effects: declared
                    .effects
                    .iter()
                    .map(|e| e.name().to_string())
                    .collect(),
            })
        })
        .collect();
    out.sort_by_key(|d| !d.direct);
    out
}

/// Everything a check establishes about a checked program's functions: all
/// of them, or only those declared in file `target`. The functions they call
/// are checked too, since a caller is verified only when its callees are,
/// but only the target's are reported.
pub(crate) fn report(
    program: &syntax::Program,
    target: Option<usize>,
    names: &[String],
    solvers: &Solvers,
) -> Report {
    let solvers = &solvers.for_check();
    let file_of = |file: usize| names.get(file).cloned();
    let all_units = identity::units(program);
    let targeted = |unit: &identity::Unit| target.is_none_or(|t| unit.source.file == t);
    let machines: Vec<_> = program
        .machines
        .iter()
        .filter(|machine| target.is_none_or(|t| machine.file == t))
        .map(|machine| (machine, machine::check(program, machine, solvers)))
        .collect();
    let needed: Vec<String> = all_units
        .iter()
        .filter(|unit| targeted(unit))
        .flat_map(|unit| {
            std::iter::once(unit.source.name.clone()).chain(unit.callees.iter().cloned())
        })
        .chain(machines.iter().flat_map(|(_, c)| c.callees.iter().cloned()))
        .collect();
    let units: Vec<_> = all_units
        .into_iter()
        .filter(|unit| needed.contains(&unit.source.name))
        .collect();
    let obligations: Vec<_> = units
        .iter()
        .flat_map(|unit| {
            obligation::unit_obligations(&unit.program)
                .into_iter()
                .enumerate()
                .map(move |(index, o)| (unit, index, o))
        })
        .collect();
    let mut verdicts = solvers.decide_batch(
        &obligations,
        |(_, _, o)| (o.polarity, &o.script),
        |(unit, index, o), script| {
            let mut stand_in = Vec::new();
            let mut parameters = Vec::new();
            let (outcome, reused) = decide_body(unit, || {
                if !unit.source.generic.params.is_empty() {
                    let (outcome, reused, search) =
                        solvers.parametric(script, &o.params, o.polarity);
                    if search
                        && o.polarity == obligation::Polarity::Universal
                        && matches!(outcome, Outcome::Undecided { .. })
                        && let Some(found) = stand_in::search(unit, *index)
                    {
                        stand_in = found.substitution;
                        parameters = found.parameters;
                        return (
                            Outcome::Refuted {
                                evidence: Refutation::Counterexample(found.inputs),
                            },
                            false,
                        );
                    }
                    return (outcome, reused);
                }
                solvers.decide_enumerating(
                    script,
                    &o.runs(&unit.callee_bodies),
                    &o.params,
                    o.polarity,
                    |model| interpret::replay(o, model),
                    Some(&|| interpret::enumerate(o, &unit.program)),
                )
            });
            Verdict {
                kind: match o.claim {
                    obligation::Claim::Ensures(_) => ObligationKind::Postcondition,
                    obligation::Claim::Covered => ObligationKind::Coverage,
                    obligation::Claim::Reaches(_) => ObligationKind::RowReachability,
                    obligation::Claim::InRange { .. } | obligation::Claim::Fits { .. } => {
                        ObligationKind::Overflow
                    }
                    obligation::Claim::Requires { .. } => ObligationKind::Precondition,
                    obligation::Claim::InBounds { .. } => ObligationKind::Bounds,
                    obligation::Claim::Decreases { .. } => ObligationKind::Termination,
                    obligation::Claim::Depth { .. } => ObligationKind::StackDepth,
                    obligation::Claim::Invariants => ObligationKind::Invariant,
                    obligation::Claim::Allowed => ObligationKind::Allowed,
                },
                outcome: if stand_in.is_empty() {
                    outcome_of(unit, o, outcome)
                } else {
                    outcome
                },
                function: unit.source.name.clone(),
                key: identity::hash(&o.script),
                definition: unit.hash.clone(),
                reused,
                clause: o.clause.clone(),
                line: o.line,
                exploration: None,
                stand_in,
                parameters,
            }
        },
    );
    drop(obligations);
    // Each run with whether it is reported: an example in the target's files.
    let runs = program
        .examples
        .iter()
        .map(|example| (example, target.is_none_or(|t| example.file == t)))
        .filter(|(example, reported)| *reported || needed.contains(&example.function))
        .filter_map(|(example, reported)| {
            let function = program
                .functions
                .iter()
                .find(|f| f.name == example.function)?;
            let run = ExampleRun {
                function: function.origin().to_owned(),
                text: example.text.clone(),
                line: example.line,
                run: match interpret::run(example, function, &program.functions) {
                    Ok(()) => Run::Passed,
                    Err(reason) => Run::Failed { reason },
                },
            };
            Some((run, reported))
        })
        .collect::<Vec<_>>();
    let mut openness = openness::determinacy(&units, solvers);
    let kind_of = |unit: &identity::Unit| {
        if unit.source.spec {
            DefinitionKind::SpecFunction
        } else {
            DefinitionKind::Function
        }
    };
    let own = |unit: &identity::Unit, verdicts: &[Verdict], openness: &[Determinacy]| {
        standing_of(
            kind_of(unit),
            verdicts.iter().filter(|v| v.function == unit.source.name),
            runs.iter()
                .map(|(run, _)| run)
                .filter(|e| e.function == unit.source.name),
            openness
                .iter()
                .find(|d| d.function == unit.source.name)
                .map(|d| &d.openness),
        )
    };
    // Each function's standing from its own evidence as the solvers decided
    // it, before anything is withheld: a spec function is listed among a
    // caller's `unverified_specs` only when its own obligations don't prove
    // it defined. One defined through another that isn't is not listed; that
    // other one is, since a caller reaches it too.
    let own_standings: Vec<(String, Standing)> = units
        .iter()
        .map(|unit| (unit.source.name.clone(), own(unit, &verdicts, &openness)))
        .collect();
    let standing_of_name = |name: &str| {
        own_standings
            .iter()
            .find(|(n, _)| n == name)
            .map_or(Standing::Unverified, |(_, s)| *s)
    };
    let runtime = |name: &str| {
        program
            .functions
            .iter()
            .any(|f| f.name == name && f.is_runtime())
    };
    let spec = |name: &str| program.functions.iter().any(|f| f.name == name && f.spec);
    // The callees of `own` that aren't verified: the functions whose
    // contracts its proofs assume, then the spec functions whose definitions
    // they rest on. A function that calls itself has its own standing
    // already, and the runtime's functions are trusted.
    let unverified = |own: &str, callees: &[String]| -> (Vec<String>, Vec<String>) {
        callees
            .iter()
            .filter(|name| *name != own && !runtime(name))
            .filter(|name| standing_of_name(name) != Standing::Verified)
            .cloned()
            .partition(|name| !spec(name))
    };
    let unverified_of: Vec<(Vec<String>, Vec<String>)> = units
        .iter()
        .map(|unit| unverified(&unit.source.name, &unit.callees))
        .collect();
    // A definition's standing is taken from what stands once that is
    // withheld: one whose only failures were withheld isn't failed.
    for (unit, (_, specs)) in units.iter().zip(&unverified_of) {
        if specs.is_empty() {
            continue;
        }
        let name = &unit.source.name;
        for verdict in verdicts.iter_mut().filter(|v| &v.function == name) {
            withhold(&mut verdict.outcome);
        }
        for found in openness.iter_mut().filter(|d| &d.function == name) {
            withhold_openness(&mut found.openness);
        }
    }
    let definitions: Vec<Definition> = units
        .iter()
        .zip(unverified_of)
        .map(|(unit, (unverified_callees, unverified_specs))| {
            let runtime_callees: Vec<String> = unit
                .callees
                .iter()
                .filter(|name| runtime(name))
                .cloned()
                .collect();
            let runtime_dependencies = runtime_dependencies(program, unit, &runtime_callees);
            let standing = with_callees(
                own(unit, &verdicts, &openness),
                &unverified_callees,
                &unverified_specs,
            );
            let mut specification: Vec<(usize, String)> = unit
                .source
                .clauses
                .iter()
                .map(|c| (c.line, c.text.clone()))
                .collect();
            // A spec function's body is the definition its callers rely on.
            specification.extend(unit.source.written.clone().filter(|_| unit.source.spec));
            Definition {
                type_parameters: unit.source.generic.params.clone(),
                kind: kind_of(unit),
                support: Vec::new(),
                name: unit.source.name.clone(),
                intent: unit.source.intent.clone(),
                line: unit.source.line,
                params: unit.source.params.clone(),
                result_type: Some(unit.source.ret.clone()),
                effects: unit
                    .source
                    .effects
                    .iter()
                    .map(|e| e.name().to_string())
                    .collect(),
                specification,
                enums: unit.source_enums(),
                written_values: unit.written_values(),
                file: file_of(unit.source.file),
                hash: unit.hash.clone(),
                standing,
                unverified_callees,
                unverified_specs,
                runtime_callees,
                runtime_dependencies,
                measures_text: obligation::takes_text_length(&unit.program),
                assumes_decimal_length: obligation::takes_decimal(&unit.program),
            }
        })
        .collect();
    let reported = |name: &str| {
        units
            .iter()
            .any(|unit| unit.source.name == name && targeted(unit))
    };
    let definitions: Vec<Definition> = definitions
        .into_iter()
        .filter(|d| reported(&d.name))
        .collect();
    let verdicts: Vec<Verdict> = verdicts
        .into_iter()
        .filter(|v| reported(&v.function))
        .collect();
    let examples: Vec<ExampleRun> = runs
        .into_iter()
        .filter_map(|(run, reported)| reported.then_some(run))
        .collect();
    let openness: Vec<Determinacy> = openness
        .into_iter()
        .filter(|d| reported(&d.function))
        .collect();
    let units: Vec<_> = units.into_iter().filter(|unit| targeted(unit)).collect();
    let (mut definitions, mut verdicts, mut examples) = (definitions, verdicts, examples);
    for (machine, mut checked) in machines {
        let mut definition = checked.definition;
        definition.file = file_of(machine.file);
        (definition.unverified_callees, definition.unverified_specs) =
            unverified(&machine.name, &checked.callees);
        // A machine is one definition: what any member reaches, all wait on.
        if !definition.unverified_specs.is_empty() {
            for verdict in &mut checked.verdicts {
                withhold(&mut verdict.outcome);
            }
        }
        definition.standing = with_callees(
            standing_of(
                DefinitionKind::Machine,
                checked.verdicts.iter(),
                checked.runs.iter(),
                None,
            ),
            &definition.unverified_callees,
            &definition.unverified_specs,
        );
        definitions.push(definition);
        verdicts.extend(checked.verdicts);
        examples.extend(checked.runs);
    }
    let standing = file_standing(&definitions);
    let strength = if solvers.mutates() {
        let proved_units: Vec<_> = units
            .into_iter()
            .filter(|unit| {
                verdicts
                    .iter()
                    .filter(|v| v.function == unit.source.name)
                    .all(|v| matches!(v.outcome, Outcome::Proved { .. }))
            })
            .collect();
        let start = solvers.on_strength.map(|notify| move || notify(standing));
        mutation::strengths(&proved_units, solvers, start)
    } else {
        Vec::new()
    };
    Report {
        verdicts,
        examples,
        definitions,
        standing,
        strength,
        openness,
    }
}

/// The functions declared in file `target`, or in every file, whose
/// `requires` both solvers find no input meets. That is withheld, as an
/// obligation's is, for a function whose definition among `definitions`
/// rests on a spec function not proved defined.
pub(crate) fn empty_domains(
    program: &syntax::Program,
    target: Option<usize>,
    definitions: &[Definition],
    solvers: &Solvers,
) -> Vec<String> {
    let solvers = solvers.for_check();
    let units: Vec<_> = identity::units(program)
        .into_iter()
        .filter(|unit| target.is_none_or(|t| unit.source.file == t))
        .collect();
    crate::parallel::in_parallel(&units, solvers.batch_workers(), |unit| {
        let mut outcome = admission(&unit.program, &solvers)?;
        if definitions
            .iter()
            .any(|d| d.name == unit.source.name && !d.unverified_specs.is_empty())
        {
            withhold(&mut outcome);
        }
        matches!(
            outcome,
            Outcome::Refuted {
                evidence: Refutation::NoSuchInput
            }
        )
        .then(|| unit.source.name.clone())
    })
    .into_iter()
    .flatten()
    .collect()
}

/// The `ensures` that hold an `implies` whose left side both solvers find
/// true of no admitted input, in source order, of the functions declared in
/// file `target`, or in every file. A function whose `requires` admit no
/// input is left out, since [`empty_domains`] names it. So is one whose
/// definition among `definitions` rests on a spec function not proved
/// defined.
pub(crate) fn idle_ensures(
    program: &syntax::Program,
    target: Option<usize>,
    definitions: &[Definition],
    solvers: &Solvers,
) -> Vec<IdleEnsures> {
    let solvers = solvers.for_check();
    let units: Vec<_> = identity::units(program)
        .into_iter()
        .filter(|unit| target.is_none_or(|t| unit.source.file == t))
        .filter(|unit| {
            !definitions
                .iter()
                .any(|d| d.name == unit.source.name && !d.unverified_specs.is_empty())
        })
        .collect();
    let none = |program: &syntax::Program| {
        obligation::admission(program).is_some_and(|o| solvers.find_no_input(&o.script))
    };
    // Each left side is a question of its own, so that a function with many
    // doesn't ask them in turn. The normalized clauses keep the source's
    // order.
    let mut premises = Vec::new();
    for unit in &units {
        let Some(function) = unit.program.functions.first() else {
            continue;
        };
        for (clause, written) in function.clauses.iter().zip(&unit.source.clauses) {
            if clause.kind == ClauseKind::Ensures {
                let found = obligation::premises(&clause.expr);
                premises.extend(found.into_iter().map(|premise| (unit, written, premise)));
            }
        }
    }
    let idle =
        crate::parallel::in_parallel(&premises, solvers.batch_workers(), |(unit, _, premise)| {
            none(&assuming(unit, premise))
        });
    let mut found: Vec<IdleEnsures> = premises
        .iter()
        .zip(idle)
        .filter(|(_, idle)| *idle)
        .map(|((unit, written, _), _)| IdleEnsures {
            function: unit.source.name.clone(),
            clause: written.text.clone(),
            line: written.line,
        })
        .collect();
    // A clause with several such left sides is named once.
    found.dedup();
    let admits_none: Vec<&str> = units
        .iter()
        .filter(|unit| found.iter().any(|i| i.function == unit.source.name))
        .filter(|unit| none(&unit.program))
        .map(|unit| unit.source.name.as_str())
        .collect();
    found.retain(|i| !admits_none.contains(&i.function.as_str()));
    found
}

/// `unit`'s program with `premise` one more `requires` of its function.
fn assuming(unit: &identity::Unit, premise: &Expr) -> syntax::Program {
    let mut program = unit.program.clone();
    if let Some(function) = program.functions.first_mut() {
        function.clauses.push(Clause {
            kind: ClauseKind::Requires,
            helper: false,
            expr: premise.clone(),
            text: String::new(),
            line: 0,
        });
    }
    program
}

/// Whether some input meets every `requires` of a unit's function, when it
/// has one. It is refuted only when both solvers find none; an unknown, a
/// disagreement or a solver that didn't answer leaves it undecided.
fn admission(program: &syntax::Program, solvers: &Solvers) -> Option<Outcome> {
    let o = obligation::admission(program)?;
    let replay = |model: &Inputs| interpret::replay(&o, model);
    Some(
        solvers
            .decide_calls(&o.script, "", &o.params, o.polarity, replay)
            .0,
    )
}

#[cfg(test)]
mod tests {
    use crate::{Outcome, Refutation, Solvers, check, identity, syntax};

    /// What the solvers establish of whether some input meets the first
    /// function's `requires`, or `None` when it has none.
    fn admits(source: &str, solvers: &Solvers) -> Option<Outcome> {
        let mut program = syntax::parse(source).expect("parses");
        check::check(&mut program, &[]).expect("checks");
        let units = identity::units(&program);
        super::admission(&units[0].program, solvers)
    }

    fn solvers() -> Solvers {
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)")
    }

    #[test]
    fn standing_is_reported_once_per_check_with_mutants() {
        use crate::{Standing, verify};
        use std::sync::Mutex;

        static UPDATES: Mutex<Vec<Standing>> = Mutex::new(Vec::new());
        let mut solvers = solvers().with_mutation();
        solvers.on_strength = Some(|standing| UPDATES.lock().unwrap().push(standing));
        let source = "fn positive(n: i32) -> Bool ensures result == (n > 0) { n > 0 }
fn negative(n: i32) -> Bool ensures result == (n < 0) { n < 0 }";
        for example in ["true", "false"] {
            let program = format!("{source}\nexample positive(n: 1) == {example}");
            let report = verify(&program, &solvers).unwrap();
            assert_eq!(report.strength.len(), 2);
            assert!(report.strength.iter().all(|s| s.tried > 0));
            let updates = std::mem::take(&mut *UPDATES.lock().unwrap());
            assert_eq!(updates, [report.standing]);
        }
        verify("fn one() -> i64 { 1 }", &solvers).unwrap();
        assert!(UPDATES.lock().unwrap().is_empty());
    }

    const CONTRADICTORY: &str = "fn identity(x: i32) -> i32
    requires x > 0 and x < 0
    ensures result != x
{
    x
}
";

    const NO_INPUT: Option<Outcome> = Some(Outcome::Refuted {
        evidence: Refutation::NoSuchInput,
    });

    #[test]
    fn empty_domains_refreshes_the_ledger_between_calls() {
        let dir = std::env::temp_dir().join(format!("accord-domains-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let solvers = solvers().with_ledger(&dir);
        let mut program = syntax::parse(CONTRADICTORY).unwrap();
        check::check(&mut program, &[]).unwrap();
        let domains = || super::empty_domains(&program, None, &[], &solvers);
        assert_eq!(domains(), ["identity"]);
        let shard = std::fs::read_dir(dir.join("evidence"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let entry = std::fs::read_dir(shard)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        std::fs::remove_file(&entry).unwrap();
        assert_eq!(domains(), ["identity"]);
        assert!(entry.is_file(), "the missing outcome must be written again");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn requires_no_input_meets_are_refuted() {
        assert_eq!(admits(CONTRADICTORY, &solvers()), NO_INPUT);
        // Two clauses that each admit an input, but not together.
        let split = CONTRADICTORY.replace(
            "    requires x > 0 and x < 0\n",
            "    requires x > 0\n    requires x < 0\n",
        );
        assert_eq!(admits(&split, &solvers()), NO_INPUT);
    }

    #[test]
    fn a_requires_only_its_type_excludes_is_refuted() {
        let source = "fn big(x: u8) -> u8
    requires x > 300
{
    x
}
";
        assert_eq!(admits(source, &solvers()), NO_INPUT);
    }

    #[test]
    fn a_requires_some_input_meets_is_proved_by_a_replayed_witness() {
        let source = CONTRADICTORY.replace("x > 0 and x < 0", "x > 0");
        assert!(matches!(
            admits(&source, &solvers()),
            Some(Outcome::Proved { witness: Some(_) })
        ));
    }

    #[test]
    fn a_function_without_requires_has_nothing_to_admit() {
        let source = CONTRADICTORY.replace("    requires x > 0 and x < 0\n", "");
        assert_eq!(admits(&source, &solvers()), None);
    }

    #[test]
    fn without_answers_no_input_is_never_claimed_missing() {
        let mut missing = solvers();
        missing.z3 = "no-such-solver-z3".into();
        assert!(matches!(
            admits(CONTRADICTORY, &missing),
            Some(Outcome::Undecided { .. })
        ));
    }
}
