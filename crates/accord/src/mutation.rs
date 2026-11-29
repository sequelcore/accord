//! Contract strength: small, plausible mistakes planted in a function's body
//! (mutants), each judged against the function's own contract.
//!
//! A mutant is judged as its proof would be: each call it makes, to itself
//! included, through the callee's contract. One the contract rules out is
//! **caught**. One the compiler refuses whatever the contract says, because
//! another of its obligations is refuted (it doesn't end, or breaks a call's
//! `requires`), is **rejected**. One the contract can't tell apart is either
//! **equivalent**, proved to give the original's result for every admitted
//! input, and dropped; or it **survives**: the solvers give an input on which
//! the code and the mutant differ, and the contract allows both. A surviving
//! mutant makes the contract weak, and it is reported with that input, since
//! a bare list of survivors isn't something a person can act on. Only
//! functions with an `ensures` are mutated: without a contract there is
//! nothing to catch a mistake.

mod mutants;

use std::sync::atomic::{AtomicUsize, Ordering};

use mutants::{Change, describe, mutate};

use crate::identity::Unit;
use crate::interpret::{self, Replay};
use crate::obligation::{self, Polarity};
use crate::syntax::{ClauseKind, Function};
use crate::{Inputs, Outcome, Refutation, Solvers};

/// The most mutants tried per function; the rest are counted as not tried.
pub(crate) const CAP: usize = 64;

/// A surviving mutant: the change, an input on which it differs from the
/// code, and the two results, which the contract both allows.
#[derive(Clone, Debug, PartialEq)]
pub struct Survivor {
    /// The change, in source terms.
    pub change: String,
    /// The input on which the code and the mutant differ.
    pub inputs: Inputs,
    /// The code's result there.
    pub original: String,
    /// The mutant's result there.
    pub mutant: String,
}

/// How one function's contract fared against its mutants.
#[derive(Clone, Debug, PartialEq)]
pub struct Strength {
    /// The function.
    pub function: String,
    /// Mutants tried.
    pub tried: usize,
    /// Mutants the contract ruled out.
    pub caught: usize,
    /// Mutants the compiler refuses whatever the contract says: one of
    /// their other obligations is refuted.
    pub rejected: usize,
    /// Mutants proved to behave like the code: not mistakes, so dropped.
    pub equivalent: usize,
    /// Mutants the solvers couldn't settle.
    pub undecided: usize,
    /// Mutants beyond the cap, not tried.
    pub not_tried: usize,
    /// Mutants the contract allows although they behave differently.
    pub survivors: Vec<Survivor>,
}

/// Runs every mutant of one normalized function, up to the cap.
fn judge(unit: &Unit, solvers: &Solvers) -> Option<Strength> {
    let original = unit.program.functions.first()?;
    if !original
        .clauses
        .iter()
        .any(|c| c.kind == ClauseKind::Ensures)
    {
        return None;
    }
    let datatypes = obligation::definitions(&unit.program);
    let mut strength = Strength {
        function: unit.source.name.clone(),
        tried: 0,
        caught: 0,
        rejected: 0,
        equivalent: 0,
        undecided: 0,
        not_tried: 0,
        survivors: Vec::new(),
    };
    let mut mutants = Vec::new();
    for n in 0.. {
        let mut mutant = original.clone();
        let Some(change) = mutate(&mut mutant, &unit.program, n) else {
            break;
        };
        if mutants.len() == CAP {
            strength.not_tried += 1;
            continue;
        }
        mutants.push((change, mutant));
    }
    strength.tried = mutants.len();
    let judged = in_parallel(&mutants, |(change, mutant)| {
        judge_one(original, mutant, change, unit, solvers, &datatypes)
    });
    for verdict in judged {
        match verdict {
            Judged::Caught => strength.caught += 1,
            Judged::Rejected => strength.rejected += 1,
            Judged::Undecided => strength.undecided += 1,
            Judged::Equivalent => strength.equivalent += 1,
            Judged::Survived(survivor) => strength.survivors.push(survivor),
        }
    }
    Some(strength)
}

/// What became of one mutant.
enum Judged {
    Caught,
    Rejected,
    Undecided,
    Equivalent,
    Survived(Survivor),
}

/// Judges one mutant of `original`.
fn judge_one(
    original: &Function,
    mutant: &Function,
    change: &Change,
    unit: &Unit,
    solvers: &Solvers,
    datatypes: &str,
) -> Judged {
    let params: Vec<String> = original.params.iter().map(|(n, _)| n.clone()).collect();
    let mut named = params.clone();
    named.extend(["r0".to_string(), "r1".to_string()]);
    let (survives, differs, calls) =
        obligation::mutant_scripts(original, mutant, &unit.program, datatypes);
    let functions = &unit.program.functions;
    // A counterexample here must be an input on which the mutant breaks
    // the contract: as it runs, or, as the solvers judge it, with each
    // call taking a value its callee's contract admits. A call the
    // mutant makes to itself is judged through the contract under test.
    let breaks = |inputs: &Inputs| -> Result<Replay, String> {
        let names = interpret::admitted(original, inputs, functions)?;
        if let Ok(result) = interpret::result(mutant, &names, functions, None)
            && !interpret::meets(original, &names, &result, functions)?
        {
            return Ok(Replay::Runs);
        }
        let assumed = interpret::assumed(&calls, functions, inputs)?;
        let result = interpret::result(mutant, &names, functions, Some(&assumed))?;
        match interpret::meets(original, &names, &result, functions)? {
            false => Ok(Replay::Assumed),
            true => Err("the mutant meets the contract there".to_string()),
        }
    };
    let mut with_calls = params.clone();
    with_calls.extend(calls.iter().map(|(constant, _)| constant.clone()));
    let (judged, _) = solvers.decide_calls(
        &survives,
        &unit.callee_bodies,
        &with_calls,
        Polarity::Universal,
        breaks,
    );
    let contract_allows = match judged {
        Outcome::Refuted { .. } | Outcome::WeakCallee { .. } => return Judged::Caught,
        Outcome::Proved { .. } => true,
        _ => false,
    };
    if rejected(mutant, unit, datatypes, solvers) {
        return Judged::Rejected;
    }
    if !contract_allows {
        return Judged::Undecided;
    }
    // The witness must be an input on which the two really differ.
    let apart = |inputs: &Inputs| -> Result<(), String> {
        let names = interpret::admitted(original, inputs, functions)?;
        let (ours, theirs) = (
            interpret::result(original, &names, functions, None)?,
            interpret::result(mutant, &names, functions, None)?,
        );
        if ours == theirs {
            Err("the two agree there".to_string())
        } else {
            Ok(())
        }
    };
    let (separated, _) = solvers.decide(&differs, &named, Polarity::Existential, apart);
    match separated {
        Outcome::Refuted {
            evidence: Refutation::NoSuchInput,
        } => Judged::Equivalent,
        Outcome::Proved {
            witness: Some(witness),
        } => {
            let inputs: Inputs = witness
                .iter()
                .filter(|(n, _)| params.contains(n))
                .cloned()
                .collect();
            let results = interpret::admitted(original, &inputs, functions).and_then(|names| {
                Ok((
                    interpret::result(original, &names, functions, None)?,
                    interpret::result(mutant, &names, functions, None)?,
                ))
            });
            match results {
                Ok((ours, theirs)) => Judged::Survived(Survivor {
                    change: describe(change, unit),
                    inputs: unit.source_inputs(&inputs),
                    original: unit.source_value(&ours.source()),
                    mutant: unit.source_value(&theirs.source()),
                }),
                Err(_) => Judged::Undecided,
            }
        }
        _ => Judged::Undecided,
    }
}

/// `judge` of each item, in the items' order. Each judgment runs both
/// solvers at once, so up to half the machine's threads judge at a time.
fn in_parallel<T: Sync, R: Send>(items: &[T], judge: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| (n.get() / 2).max(1))
        .min(items.len());
    let next = AtomicUsize::new(0);
    let mut out: Vec<Option<R>> = items.iter().map(|_| None).collect();
    std::thread::scope(|scope| {
        let started: Vec<_> = (0..workers)
            .filter_map(|_| {
                std::thread::Builder::new()
                    .stack_size(crate::STACK)
                    .spawn_scoped(scope, || {
                        let mut done = Vec::new();
                        loop {
                            let index = next.fetch_add(1, Ordering::Relaxed);
                            let Some(item) = items.get(index) else {
                                return done;
                            };
                            done.push((index, judge(item)));
                        }
                    })
                    .ok()
            })
            .collect();
        for thread in started {
            let done = thread
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            for (index, result) in done {
                out[index] = Some(result);
            }
        }
    });
    // Whatever no thread took, as when none could start, is judged here.
    out.into_iter()
        .zip(items)
        .map(|(result, item)| result.unwrap_or_else(|| judge(item)))
        .collect()
}

/// Whether the compiler would refuse `mutant` as a body of the unit's
/// function, whatever its contract: one of its other obligations (a call's
/// `requires`, termination, a value in range, an index) is refuted.
fn rejected(mutant: &Function, unit: &Unit, datatypes: &str, solvers: &Solvers) -> bool {
    obligation::mutant_obligations(mutant, &unit.program, datatypes)
        .iter()
        .any(|o| {
            let (outcome, _) = solvers.decide_calls(
                &o.script,
                &unit.callee_bodies,
                &o.params,
                o.polarity,
                |model| interpret::replay(o, model),
            );
            matches!(
                outcome,
                Outcome::Refuted { .. } | Outcome::WeakCallee { .. }
            )
        })
}

/// The strength of every function with an `ensures`, in source order.
pub(crate) fn strengths(units: &[Unit], solvers: &Solvers) -> Vec<Strength> {
    units
        .iter()
        .filter_map(|unit| judge(unit, solvers))
        .collect()
}
