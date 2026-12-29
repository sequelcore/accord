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

use mutants::{Change, count, describe, mutate};

use crate::identity::Unit;
use crate::interpret::{self, Replay};
use crate::obligation::{self, Polarity};
use crate::parallel::in_parallel;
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
    context: &obligation::MutantContext,
    mutant: &Function,
    change: &Change,
    unit: &Unit,
    solvers: &Solvers,
) -> Judged {
    let original = context.original;
    let scripts = context.scripts(mutant);
    let functions = &unit.program.functions;
    // A counterexample here must be an input on which the mutant breaks
    // the contract: as it runs, or, as the solvers judge it, with each
    // call taking a value its callee's contract admits. A call the
    // mutant makes to itself is judged through the contract under test.
    let breaks = |inputs: &Inputs| -> Result<Replay, String> {
        let names = interpret::admitted(original, inputs, &unit.program)?;
        if let Ok(result) = interpret::result(mutant, &names, functions, None)
            && !interpret::meets(original, &names, &result, functions)?
        {
            return Ok(Replay::Runs);
        }
        let assumed = interpret::assumed(&scripts.calls, &unit.program, inputs)?;
        let result = interpret::result(mutant, &names, functions, Some(&assumed))?;
        match interpret::meets(original, &names, &result, functions)? {
            false => Ok(Replay::Assumed),
            true => Err("the mutant meets the contract there".to_string()),
        }
    };
    let (judged, _) = solvers.decide_mutant(
        &scripts.survives_script(),
        &unit.callee_bodies,
        &scripts.with_calls,
        Polarity::Universal,
        breaks,
    );
    let contract_allows = match judged {
        Outcome::Refuted { .. } | Outcome::WeakCallee { .. } => return Judged::Caught,
        Outcome::Proved { .. } => true,
        _ => false,
    };
    if rejected(&scripts, unit, solvers) {
        return Judged::Rejected;
    }
    if !contract_allows {
        return Judged::Undecided;
    }
    // The witness must be an input on which the two really differ.
    let apart = |inputs: &Inputs| -> Result<(), String> {
        let names = interpret::admitted(original, inputs, &unit.program)?;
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
    let (separated, _) = solvers.decide_mutant(
        &scripts.differs_script(),
        &unit.callee_bodies,
        &context.named,
        Polarity::Existential,
        |inputs| apart(inputs).map(|()| Replay::Runs),
    );
    match separated {
        Outcome::Refuted {
            evidence: Refutation::NoSuchInput,
        } => Judged::Equivalent,
        Outcome::Proved {
            witness: Some(witness),
        } => {
            let inputs: Inputs = witness
                .iter()
                .filter(|(n, _)| context.params.contains(n))
                .cloned()
                .collect();
            let results = interpret::admitted(original, &inputs, &unit.program).and_then(|names| {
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

/// Whether the compiler would refuse `mutant` as a body of the unit's
/// function, whatever its contract: one of its other obligations (a call's
/// `requires`, termination, a value in range, an index) is refuted.
fn rejected(scripts: &obligation::MutantScripts, unit: &Unit, solvers: &Solvers) -> bool {
    obligation::mutant_obligations(scripts).iter().any(|o| {
        let (outcome, _) = solvers.decide_mutant(
            &o.script,
            &o.runs(&unit.callee_bodies),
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
pub(crate) fn strengths(
    units: &[&Unit],
    solvers: &Solvers,
    start: Option<impl FnOnce()>,
) -> Vec<Strength> {
    let mut strengths = Vec::new();
    let mut contracts = Vec::new();
    let mut mutants = Vec::new();
    for unit in units {
        let Some(original) = unit.program.functions.first() else {
            continue;
        };
        if !original
            .clauses
            .iter()
            .any(|c| c.kind == ClauseKind::Ensures)
        {
            continue;
        }
        let index = strengths.len();

        // Count in one walk. Only workers need a copy of the body.
        let total = count(original, &unit.program);
        let tried = total.min(CAP);
        // A fold has no mutations and no SMT result term.
        if tried > 0 {
            let contract = contracts.len();
            mutants.extend((0..tried).map(|n| (contract, n)));
            contracts.push((
                unit,
                obligation::MutantContext::new(original, &unit.program),
                index,
            ));
        }
        strengths.push(Strength {
            function: unit.source.name.clone(),
            tried,
            caught: 0,
            rejected: 0,
            equivalent: 0,
            undecided: 0,
            not_tried: total - tried,
            survivors: Vec::new(),
        });
    }

    if !mutants.is_empty()
        && let Some(notify) = start
    {
        notify();
    }
    // A slow mutant doesn't hold up work on the next function. The queue
    // records both function order and change order within a function.
    let judged = in_parallel(&mutants, solvers.mutation_workers(), |&(index, n)| {
        let (unit, context, _) = &contracts[index];
        let mut mutant = context.original.clone();
        let Some(change) = mutate(&mut mutant, &unit.program, n) else {
            unreachable!("count and mutate walk the same changes");
        };
        judge_one(context, &mutant, &change, unit, solvers)
    });
    for ((index, _), verdict) in mutants.into_iter().zip(judged) {
        let strength = &mut strengths[contracts[index].2];
        match verdict {
            Judged::Caught => strength.caught += 1,
            Judged::Rejected => strength.rejected += 1,
            Judged::Undecided => strength.undecided += 1,
            Judged::Equivalent => strength.equivalent += 1,
            Judged::Survived(survivor) => strength.survivors.push(survivor),
        }
    }
    strengths
}
