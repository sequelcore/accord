//! Everything one check establishes: each obligation's outcome, each
//! example's run, and the standing they add up to.

mod machine;
pub(crate) use machine::{callee_view, member_hash};
mod stand_in;
mod standing;

use std::collections::{HashMap, HashSet};

use standing::{file_standing, standing_of, with_callees, withhold, withhold_openness};

use crate::ledger::{Manifest, ManifestProof};
use crate::syntax::{Clause, ClauseKind, Expr};
use crate::{
    Definition, DefinitionKind, Determinacy, ExampleRun, IdleEnsures, Inputs, ObligationKind,
    Openness, Outcome, Refutation, Report, Run, Solvers, Standing, Verdict, identity, interpret,
    mutation, obligation, openness, syntax,
};

/// Each runtime call of `o`: its constant in the script, its name for a
/// person, the call as written and its place among the function's potentially
/// effectful calls, and its normalized type.
fn runtime_calls<'a>(
    o: &'a obligation::Obligation,
) -> impl Iterator<Item = (&'a str, String, &'a crate::Type)> {
    o.calls.iter().filter_map(|(constant, call)| {
        let syntax::Expr::Call(name, _, site) = call else {
            return None;
        };
        let callee = o
            .program
            .functions
            .iter()
            .find(|f| f.name == *name && f.is_runtime())?;
        let named = format!("{} #{}", site.text, site.call? + 1);
        Some((constant.as_str(), named, &callee.ret))
    })
}

/// The value a model gives each runtime call of `o`.
fn runtime_values(unit: &identity::Unit, o: &obligation::Obligation, model: &Inputs) -> Inputs {
    runtime_calls(o)
        .filter_map(|(constant, named, ty)| {
            let value = &model.iter().find(|(n, _)| n == constant)?.1;
            Some((named, unit.source_typed_value(value, ty)))
        })
        .collect()
}

/// The source type of everything a counterexample to `o` names, when it
/// names more than its function's parameters: a runtime call's value, or the
/// item each step of a `fold` takes. Empty otherwise.
fn named_types(
    unit: &identity::Unit,
    o: &obligation::Obligation,
    outcome: &Outcome,
) -> Vec<(String, crate::Type)> {
    let (Outcome::Refuted {
        evidence: Refutation::Counterexample(inputs),
    }
    | Outcome::NotInductive { inputs, .. }) = outcome
    else {
        return Vec::new();
    };
    let others: Vec<_> = runtime_calls(o)
        .map(|(_, named, ty)| (named, unit.source_type(ty)))
        .chain(fold_item(o).map(|(named, ty)| (named, unit.source_type(ty))))
        .filter(|(named, _)| inputs.iter().any(|(name, _)| name == named))
        .collect();
    if others.is_empty() {
        return others;
    }
    unit.source.params.iter().cloned().chain(others).collect()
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

/// What the steps of the `fold` whose `until` `o` is about take: its name for
/// a person and its type.
fn fold_item<'a>(o: &'a obligation::Obligation) -> Option<(String, &'a crate::Type)> {
    let stop = o.stop.as_ref()?;
    let (_, ty) = stop.until.params.get(1)?;
    let noun = match ty {
        crate::Type::Bytes => "chunk",
        _ => "item",
    };
    Some((format!("every {noun} of `{}`", stop.fold), ty))
}

/// The input of the run that breaks `o`, a claim of an `until`: the `fold`
/// takes the model's item again and again.
fn fold_input(
    unit: &identity::Unit,
    o: &obligation::Obligation,
    model: &Inputs,
) -> Option<(String, String)> {
    let (named, _) = fold_item(o)?;
    Some((named, taken(unit, o, model, 1)?))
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
                effects: declared.listed(),
            })
        })
        .collect();
    out.sort_by_key(|d| !d.direct);
    out
}

/// Whether the capability `name` promises something: an operation of it has
/// an `ensures`.
fn promises(program: &syntax::Program, name: &str) -> bool {
    program
        .functions
        .iter()
        .filter(|f| f.is_abstract_operation() && f.capabilities.iter().any(|c| c == name))
        .any(|f| f.clauses.iter().any(|c| c.kind == ClauseKind::Ensures))
}

/// The providers of `program` that can show the promises of the capability
/// `name` can be kept: those of its own package. One that promises nothing
/// can be shown by any package's, as any can close a cycle of needs.
fn witnesses<'p>(
    program: &'p syntax::Program,
    name: &str,
) -> impl Iterator<Item = &'p syntax::Provider> {
    let package = |name: &str| {
        name.rsplit_once('.')
            .map(|(package, _)| package.to_string())
    };
    let anywhere = !promises(program, name);
    program.providers.iter().filter(move |p| {
        p.capability == name && (anywhere || package(&p.name) == package(&p.capability))
    })
}

/// `needed`, with the operations of every provider that can show that the
/// capabilities it reaches keep their promises, and what those reach. A
/// provider reaches each capability it needs, called or not.
fn with_witnesses<'u>(
    program: &'u syntax::Program,
    units: &'u [identity::Unit<'_>],
    mut needed: HashSet<&'u str>,
) -> HashSet<&'u str> {
    if program.providers.is_empty() {
        return needed;
    }
    let mut reached: HashSet<&str> = HashSet::new();
    loop {
        let capabilities: Vec<&str> = program
            .functions
            .iter()
            .filter(|f| f.operation.is_some() && needed.contains(f.name.as_str()))
            .flat_map(|f| f.capabilities.iter().map(String::as_str))
            .filter(|capability| reached.insert(capability))
            .collect();
        if capabilities.is_empty() {
            return needed;
        }
        let providers: HashSet<&str> = capabilities
            .into_iter()
            .flat_map(|capability| witnesses(program, capability))
            .map(|provider| provider.name.as_str())
            .collect();
        for unit in units {
            let operation = unit.source.operation.as_ref();
            if operation
                .and_then(|o| o.provider.as_deref())
                .is_some_and(|p| providers.contains(p))
            {
                needed.insert(&unit.source.name);
                needed.extend(unit.inventory().callees.iter().map(String::as_str));
            }
        }
    }
}

/// The capabilities' operations whose promises some provider keeps, by name.
/// One of a capability that promises nothing counts too, unless the program
/// has providers of it and each needs something that isn't shown.
///
/// A provider's proof may assume the promises of what it needs, so it shows
/// nothing until those are kept, whether or not its body calls them: what it
/// declares is what `bind` follows. Starting from none and adding what follows
/// keeps two providers that need each other's capability from each resting on
/// the other's impossible promise.
fn witnessed<'p>(
    program: &'p syntax::Program,
    units: &[&identity::Unit<'_>],
    standing: impl Fn(&str) -> Standing,
) -> HashSet<&'p str> {
    let mut kept: HashSet<&str> = HashSet::new();
    // The capabilities whose operations are in `kept`.
    let mut shown: HashSet<&str> = HashSet::new();
    let abstracts: HashSet<&str> = program
        .functions
        .iter()
        .filter(|f| f.is_abstract_operation())
        .map(|f| f.name.as_str())
        .collect();
    let runtime: HashSet<&str> = program
        .functions
        .iter()
        .filter(|f| f.is_runtime())
        .map(|f| f.name.as_str())
        .collect();
    loop {
        let before = shown.len();
        for capability in &program.capabilities {
            let needs_shown = |provider: &syntax::Provider| {
                provider.needs.iter().all(|n| shown.contains(n.as_str()))
            };
            let keeps = |provider: &syntax::Provider| {
                needs_shown(provider)
                    && units
                        .iter()
                        .filter(|unit| {
                            let operation = unit.source.operation.as_ref();
                            operation.and_then(|o| o.provider.as_deref())
                                == Some(provider.name.as_str())
                        })
                        .all(|unit| {
                            // One with nothing to prove has no evidence, and
                            // promises nothing.
                            matches!(
                                standing(&unit.source.name),
                                Standing::Verified
                                    | Standing::NoPostcondition
                                    | Standing::Unverified
                            ) && unit.inventory().callees.iter().all(|callee| {
                                let callee = callee.as_str();
                                if abstracts.contains(callee) {
                                    kept.contains(callee)
                                } else {
                                    *callee == unit.source.name
                                        || runtime.contains(callee)
                                        || standing(callee).passed()
                                }
                            })
                        })
            };
            // One that promises nothing has nothing to prove, and still can't
            // close a cycle of needs.
            let mut providers = witnesses(program, &capability.name).peekable();
            let is_shown = if promises(program, &capability.name) {
                providers.any(keeps)
            } else {
                providers.peek().is_none() || providers.any(needs_shown)
            };
            if is_shown {
                let operations = program.functions.iter().filter(|f| {
                    f.is_abstract_operation() && f.capabilities.contains(&capability.name)
                });
                kept.extend(operations.map(|f| f.name.as_str()));
                shown.insert(&capability.name);
            }
        }
        if shown.len() == before {
            return kept;
        }
    }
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
    let units = crate::profile::timed("normalize", || identity::units(program));
    report_with_units(program, &units, target, names, solvers)
}

pub(crate) fn report_with_units(
    program: &syntax::Program,
    all_units: &[identity::Unit<'_>],
    target: Option<usize>,
    names: &[String],
    solvers: &Solvers,
) -> Report {
    check_with_units(program, all_units, target, names, solvers, false)
        .expect("a report was requested")
}

/// Only a whole-program check can grant access. No caller can supply a
/// report from another program or one filtered to a single file.
/// Builds borrow their sources. Runs own the program so a server can
/// move it into the handler shared by its worker threads.
pub(crate) struct CheckedProgram<P>(P);

impl<'p, 'n> CheckedProgram<(&'p syntax::Program, &'n [String])> {
    pub(crate) fn parts(self) -> (&'p syntax::Program, &'n [String]) {
        self.0
    }

    pub(crate) fn for_build(
        program: &'p syntax::Program,
        names: &'n [String],
        solvers: &Solvers,
    ) -> (Report, Option<Self>) {
        let report = crate::receipt_report(program, None, names, solvers);
        let checked = report.permits_execution().then_some(Self((program, names)));
        (report, checked)
    }
}

impl CheckedProgram<syntax::Program> {
    pub(crate) fn program(&self) -> &syntax::Program {
        &self.0
    }

    /// A run needs a report only on refusal. The fast path checks the
    /// same verdicts and examples before it skips report construction.
    pub(crate) fn for_run(
        program: syntax::Program,
        names: &[String],
        solvers: &Solvers,
    ) -> Result<Self, Box<Report>> {
        let report = crate::profile::timed("verify", || {
            let units = crate::profile::timed("normalize", || identity::units(&program));
            check_with_units(&program, &units, None, names, solvers, true)
        });
        match report {
            Some(report) if !report.permits_execution() => Err(Box::new(report)),
            _ => Ok(Self(program)),
        }
    }
}

fn check_with_units(
    program: &syntax::Program,
    all_units: &[identity::Unit<'_>],
    target: Option<usize>,
    names: &[String],
    solvers: &Solvers,
    execution_only: bool,
) -> Option<Report> {
    let solvers = &solvers.for_check();
    let file_of = |file: usize| names.get(file).cloned();
    let targeted = |unit: &identity::Unit| target.is_none_or(|t| unit.source.file == t);
    let machines: Vec<_> = program
        .machines
        .iter()
        .filter(|machine| target.is_none_or(|t| machine.file == t))
        .map(|machine| (machine, machine::check(program, machine, solvers)))
        .collect();
    let needed: HashSet<&str> = all_units
        .iter()
        .filter(|unit| targeted(unit))
        .flat_map(|unit| {
            std::iter::once(unit.source.name.as_str())
                .chain(unit.inventory().callees.iter().map(String::as_str))
        })
        .chain(
            machines
                .iter()
                .flat_map(|(_, c)| c.callees.iter().map(String::as_str)),
        )
        .collect();
    let needed = with_witnesses(program, all_units, needed);
    let units: Vec<_> = all_units
        .iter()
        .filter(|unit| needed.contains(unit.source.name.as_str()))
        .collect();
    let ledger = solvers.manifest_ledger();
    let manifests = if let Some(ledger) = ledger {
        crate::parallel::in_parallel(&units, solvers.batch_workers(), |&unit| {
            // Repeated effects always take the path through decide_body.
            if unit.repeated_effect {
                return (None, None);
            }
            let key = ledger.manifest_key(unit);
            let hit = ledger.get_manifest(&key, &unit.callee_bodies);
            (Some(key), hit)
        })
    } else {
        units.iter().map(|_| (None, None)).collect()
    };
    let misses: Vec<_> = units
        .iter()
        .zip(&manifests)
        .enumerate()
        .filter_map(|(slot, (&unit, (_, hit)))| hit.is_none().then_some((slot, unit)))
        .collect();
    let obligations: Vec<_> = crate::profile::timed("obligations", || {
        crate::parallel::in_parallel(&misses, solvers.batch_workers(), |&(slot, unit)| {
            obligation::unit_obligations(&unit.program)
                .into_iter()
                .map(|o| (slot, unit, o))
                .collect::<Vec<_>>()
        })
        .into_iter()
        .flatten()
        .collect()
    });
    let decisions = crate::profile::timed("decisions", || {
        solvers.decide_batch(
            &obligations,
            |(_, _, o)| (o.polarity, &o.script),
            |(_, unit, o), script| {
                let mut stand_in = Vec::new();
                let mut parameters = Vec::new();
                let (outcome, reused) = decide_body(unit, || {
                    if !unit.source.generic.params.is_empty() {
                        let (outcome, reused, search) =
                            solvers.parametric(script, &o.params, o.polarity);
                        if search
                            && o.polarity == obligation::Polarity::Universal
                            && matches!(outcome, Outcome::Undecided { .. })
                            && let Some(found) = stand_in::search(unit, o.site)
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
                let outcome = match outcome {
                    Outcome::Proved { witness } => Outcome::Proved {
                        witness: witness.map(|mut inputs| {
                            inputs.retain(|(name, _)| {
                                o.function.params.iter().any(|(p, _)| p == name)
                            });
                            inputs
                        }),
                    },
                    other if stand_in.is_empty() => outcome_of(unit, o, other),
                    other => other,
                };
                if stand_in.is_empty() {
                    parameters = named_types(unit, o, &outcome);
                }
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
                    outcome,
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
        )
    });
    let mut by_unit = vec![Vec::new(); units.len()];
    for ((slot, _, _), verdict) in obligations.iter().zip(decisions) {
        by_unit[*slot].push(verdict);
    }
    drop(obligations);
    let mut functions = HashMap::new();
    for function in &program.functions {
        functions.entry(function.name.as_str()).or_insert(function);
    }
    // Each run with whether it is reported: an example in the target's files.
    let runs = crate::profile::timed("examples", || {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let ledger = solvers.example_ledger();
        let executions = std::env::var_os("ACCORD_PROFILE")
            .is_some_and(|v| v == "1")
            .then(|| AtomicUsize::new(0));
        let examples: Vec<_> = program
            .examples
            .iter()
            .map(|example| (example, target.is_none_or(|t| example.file == t)))
            .filter(|(example, reported)| *reported || needed.contains(example.function.as_str()))
            .filter_map(|(example, reported)| {
                Some((
                    example,
                    reported,
                    *functions.get(example.function.as_str())?,
                ))
            })
            .collect();
        let runs = crate::parallel::in_parallel(
            &examples,
            solvers.batch_workers(),
            |&(example, reported, function)| {
                let execute = || {
                    if let Some(count) = &executions {
                        count.fetch_add(1, Ordering::Relaxed);
                    }
                    match interpret::run(example, function, &program.functions) {
                        Ok(()) => Run::Passed,
                        Err(reason) => Run::Failed { reason },
                    }
                };
                let run = if let Some(ledger) = ledger
                    && let Some(hash) = identity::example_hash(all_units, example)
                {
                    ledger.example_run(&hash, execute)
                } else {
                    execute()
                };
                let run = ExampleRun {
                    function: function.origin().to_owned(),
                    text: example.text.clone(),
                    line: example.line,
                    run,
                };
                (run, reported)
            },
        );
        if let Some(executions) = executions {
            eprintln!(
                "accord profile: example executions={}",
                executions.into_inner()
            );
        }
        runs
    });
    let slots: Vec<_> = units.iter().zip(manifests).collect();
    let openness = crate::profile::timed("openness", || {
        crate::parallel::in_parallel(&slots, solvers.batch_workers(), |(unit, (_, hit))| {
            // A capability's contract may leave a choice to its providers,
            // so a case it leaves open is no fault of one.
            if unit.source.operation.is_some() {
                None
            } else if hit.as_ref().is_some_and(|manifest| manifest.determined) {
                Some(openness::describe(unit, Openness::Determined))
            } else {
                openness::search(unit, solvers)
            }
        })
    });
    let mut verdicts: Vec<_> = slots
        .into_iter()
        .zip(by_unit)
        .zip(&openness)
        .flat_map(|(((&unit, (key, hit)), mut verdicts), openness)| {
            if let Some(manifest) = hit {
                verdicts = manifest
                    .proofs
                    .into_iter()
                    .map(|proof| Verdict {
                        kind: proof.kind,
                        function: unit.source.name.clone(),
                        clause: proof.clause,
                        line: proof.line,
                        outcome: Outcome::Proved {
                            witness: proof.witness,
                        },
                        key: proof.script_hash,
                        definition: unit.hash.clone(),
                        reused: true,
                        exploration: None,
                        stand_in: Vec::new(),
                        parameters: Vec::new(),
                    })
                    .collect();
            } else if let (Some(ledger), Some(key)) = (ledger, key)
                && let Some(proofs) = verdicts
                    .iter()
                    .map(|v| match &v.outcome {
                        Outcome::Proved { witness } => Some(ManifestProof {
                            kind: v.kind,
                            clause: v.clause.clone(),
                            line: v.line,
                            script_hash: v.key.clone(),
                            witness: witness.clone(),
                        }),
                        _ => None,
                    })
                    .collect()
            {
                ledger.put_manifest(
                    &key,
                    &unit.callee_bodies,
                    &Manifest {
                        proofs,
                        determined: openness
                            .as_ref()
                            .is_some_and(|d| d.openness == Openness::Determined),
                    },
                );
            }
            for verdict in &mut verdicts {
                if let Outcome::Proved {
                    witness: Some(inputs),
                } = &mut verdict.outcome
                {
                    *inputs = unit.source_inputs(inputs);
                }
            }
            verdicts
        })
        .collect();
    let mut openness: Vec<_> = openness.into_iter().flatten().collect();
    let mut verdicts_by_function = HashMap::<_, Vec<_>>::new();
    for (index, verdict) in verdicts.iter().enumerate() {
        verdicts_by_function
            .entry(verdict.function.clone())
            .or_default()
            .push(index);
    }
    let mut runs_by_function = HashMap::<_, Vec<_>>::new();
    for (run, _) in &runs {
        runs_by_function
            .entry(run.function.as_str())
            .or_default()
            .push(run);
    }
    let mut openness_by_function = HashMap::<_, Vec<_>>::new();
    for (index, found) in openness.iter().enumerate() {
        openness_by_function
            .entry(found.function.clone())
            .or_default()
            .push(index);
    }
    let kind_of = |unit: &identity::Unit| {
        if unit.source.spec {
            DefinitionKind::SpecFunction
        } else {
            DefinitionKind::Function
        }
    };
    let own = |unit: &identity::Unit, verdicts: &[Verdict], openness: &[Determinacy]| {
        let name = &unit.source.name;
        standing_of(
            kind_of(unit),
            unit.source
                .clauses
                .iter()
                .any(|c| c.kind == syntax::ClauseKind::Ensures),
            verdicts_by_function
                .get(name)
                .into_iter()
                .flatten()
                .map(|&index| &verdicts[index]),
            runs_by_function
                .get(name.as_str())
                .into_iter()
                .flatten()
                .copied(),
            openness_by_function
                .get(name)
                .and_then(|indices| indices.first())
                .map(|&index| &openness[index].openness),
        )
    };
    // Each function's standing from its own evidence as the solvers decided
    // it, before anything is withheld: a spec function is listed among a
    // caller's `unverified_specs` only when its own obligations don't prove
    // it defined. One defined through another that isn't is not listed; that
    // other one is, since a caller reaches it too.
    let own_standings: HashMap<_, _> = units
        .iter()
        .map(|unit| (unit.source.name.as_str(), own(unit, &verdicts, &openness)))
        .collect();
    let standing_of_name = |name: &str| {
        own_standings
            .get(name)
            .copied()
            .unwrap_or(Standing::Unverified)
    };
    let runtime = |name: &str| functions.get(name).is_some_and(|f| f.is_runtime());
    let spec = |name: &str| functions.get(name).is_some_and(|f| f.spec);
    let witnessed = witnessed(program, &units, standing_of_name);
    let operation = |name: &str| {
        let function = functions.get(name);
        function.is_some_and(|f| f.is_abstract_operation())
    };
    // The callees of `own` that aren't verified: the functions whose
    // contracts its proofs assume, then the spec functions whose definitions
    // they rest on. A function that calls itself has its own standing
    // already, and the runtime's functions are trusted. A capability's
    // operation is verified once a provider shows its promise can be kept.
    let unverified = |own: &str, callees: &[String]| -> (Vec<String>, Vec<String>) {
        callees
            .iter()
            .filter(|name| *name != own)
            .filter(|name| {
                if runtime(name) {
                    operation(name) && !witnessed.contains(name.as_str())
                } else {
                    !standing_of_name(name).passed()
                }
            })
            .cloned()
            .partition(|name| !spec(name))
    };
    let unverified_of: Vec<(Vec<String>, Vec<String>)> = units
        .iter()
        .map(|unit| unverified(&unit.source.name, &unit.inventory().callees))
        .collect();
    // A definition's standing is taken from what stands once that is
    // withheld: one whose only failures were withheld isn't failed.
    for (unit, (_, specs)) in units.iter().zip(&unverified_of) {
        if specs.is_empty() {
            continue;
        }
        let name = &unit.source.name;
        for &index in verdicts_by_function.get(name).into_iter().flatten() {
            withhold(&mut verdicts[index].outcome);
        }
        for &index in openness_by_function.get(name).into_iter().flatten() {
            withhold_openness(&mut openness[index].openness);
        }
    }
    // Machine evidence can depend on spec functions as well. Settle those
    // dependencies before deciding whether execution needs a report.
    let machines: Vec<_> = machines
        .into_iter()
        .map(|(machine, mut checked)| {
            (
                checked.definition.unverified_callees,
                checked.definition.unverified_specs,
            ) = unverified(&machine.name, &checked.callees);
            if !checked.definition.unverified_specs.is_empty() {
                for verdict in &mut checked.verdicts {
                    withhold(&mut verdict.outcome);
                }
            }
            (machine, checked)
        })
        .collect();
    if execution_only
        && !solvers.mutates()
        && crate::permits_execution(
            verdicts
                .iter()
                .chain(machines.iter().flat_map(|(_, c)| &c.verdicts)),
            runs.iter()
                .map(|(run, _)| run)
                .chain(machines.iter().flat_map(|(_, c)| &c.runs)),
        )
    {
        return None;
    }
    let definitions: Vec<Definition> = units
        .iter()
        .zip(unverified_of)
        .map(|(unit, (unverified_callees, unverified_specs))| {
            let runtime_callees: Vec<String> = unit
                .inventory()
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
                effects: unit.source.listed(),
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
                measures_text: unit.measures_text,
                assumes_decimal_length: unit.assumes_decimal_length,
            }
        })
        .collect();
    let reported_names: HashSet<_> = units
        .iter()
        .filter(|unit| targeted(unit))
        .map(|unit| unit.source.name.as_str())
        .collect();
    let reported = |name: &str| reported_names.contains(name);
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
    for (machine, checked) in machines {
        let mut definition = checked.definition;
        definition.file = file_of(machine.file);
        definition.standing = with_callees(
            standing_of(
                DefinitionKind::Machine,
                false,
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
    let strength = crate::profile::timed("mutation", || {
        if solvers.mutates() {
            let unproved: HashSet<_> = verdicts
                .iter()
                .filter(|v| !matches!(v.outcome, Outcome::Proved { .. }))
                .map(|v| v.function.as_str())
                .collect();
            let proved_units: Vec<_> = units
                .into_iter()
                .filter(|unit| !unproved.contains(unit.source.name.as_str()))
                .collect();
            let start = solvers.on_strength.map(|notify| move || notify(standing));
            mutation::strengths(&proved_units, solvers, start)
        } else {
            Vec::new()
        }
    });
    Some(Report {
        verdicts,
        examples,
        definitions,
        standing,
        strength,
        openness,
        empty_domains: Vec::new(),
        idle_ensures: Vec::new(),
    })
}

/// The functions declared in file `target`, or in every file, whose
/// `requires` both solvers find no input meets. That is withheld, as an
/// obligation's is, for a function whose definition among `definitions`
/// rests on a spec function not proved defined.
pub(crate) fn empty_domains(
    units: &[identity::Unit<'_>],
    target: Option<usize>,
    definitions: &[Definition],
    solvers: &Solvers,
) -> Vec<String> {
    let solvers = solvers.for_check();
    let withheld = withheld_specs(definitions);
    let units: Vec<_> = units
        .iter()
        .filter(|unit| target.is_none_or(|t| unit.source.file == t))
        .filter(|unit| !withheld.contains(unit.source.name.as_str()))
        .filter(|unit| {
            unit.source
                .clauses
                .iter()
                .any(|c| c.kind == ClauseKind::Requires)
        })
        .collect();
    crate::parallel::in_parallel(&units, solvers.batch_workers(), |unit| {
        let function = unit.program.functions.first()?;
        // An actual admitted input rules out an empty domain. An unsuccessful
        // or budget-exhausted search leaves the same solver query as before.
        if interpret::has_admitted_input(function, &unit.program) {
            return None;
        }
        matches!(
            admission(&unit.program, &solvers),
            Some(Outcome::Refuted {
                evidence: Refutation::NoSuchInput
            })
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
    units: &[identity::Unit<'_>],
    target: Option<usize>,
    definitions: &[Definition],
    solvers: &Solvers,
    empty: &[String],
) -> Vec<IdleEnsures> {
    let solvers = solvers.for_check();
    let withheld = withheld_specs(definitions);
    let units: Vec<_> = units
        .iter()
        .filter(|unit| target.is_none_or(|t| unit.source.file == t))
        .filter(|unit| !withheld.contains(unit.source.name.as_str()))
        .filter(|unit| !empty.contains(&unit.source.name))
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
    let has_idle: HashSet<_> = found.iter().map(|idle| idle.function.as_str()).collect();
    let candidates: Vec<_> = units
        .iter()
        .filter(|unit| has_idle.contains(unit.source.name.as_str()))
        .collect();
    let admits_none: HashSet<_> =
        crate::parallel::in_parallel(&candidates, solvers.batch_workers(), |unit| {
            none(&unit.program).then_some(unit.source.name.as_str())
        })
        .into_iter()
        .flatten()
        .collect();
    found.retain(|i| !admits_none.contains(&i.function.as_str()));
    found
}

fn withheld_specs(definitions: &[Definition]) -> HashSet<&str> {
    definitions
        .iter()
        .filter(|definition| !definition.unverified_specs.is_empty())
        .map(|definition| definition.name.as_str())
        .collect()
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
        let units = crate::identity::units(&program);
        let domains = || super::empty_domains(&units, None, &[], &solvers);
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
    fn unknown_admission_never_produces_a_vacuity_warning() {
        let limited = solvers().with_resource_limits(1, 1);
        let source = "fn f(x: i32) -> i32 requires x * x == 1234567890 ensures result == x { x }";
        assert!(matches!(
            admits(source, &limited),
            Some(Outcome::Undecided { .. })
        ));
        let report = crate::verify(source, &limited).unwrap();
        let json = crate::receipt::json(&report, "limited");
        assert!(!json.contains("ACC0019"), "{json}");
    }

    #[test]
    fn without_answers_no_input_is_never_claimed_missing() {
        let mut missing = solvers();
        missing.z3 = "no-such-solver-z3".into();
        let source = include_str!("../../../conformance/cases/receipt-vacuity.accord");
        let report = crate::verify(source, &missing).unwrap();
        let json = crate::receipt::json(&report, "missing");
        assert!(
            !json.contains("ACC0019") && !json.contains("ACC0020"),
            "{json}"
        );
        assert!(matches!(
            admits(CONTRADICTORY, &missing),
            Some(Outcome::Undecided { .. })
        ));
    }
}
