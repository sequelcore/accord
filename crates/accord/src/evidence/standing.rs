//! How evidence adds up to a standing, for one definition and for a file.

use crate::{
    Definition, DefinitionKind, ExampleRun, Openness, Outcome, Refutation, Run, Standing, Verdict,
};

/// A definition's standing from its own evidence.
pub(super) fn standing_of<'a>(
    kind: DefinitionKind,
    has_postcondition: bool,
    verdicts: impl Iterator<Item = &'a Verdict>,
    examples: impl Iterator<Item = &'a ExampleRun>,
    openness: Option<&Openness>,
) -> Standing {
    let (mut any, mut failed, mut open) = (false, false, false);
    // An open case, or a search for one that didn't settle or is withheld,
    // keeps a definition from verified; whether a freedom is intended is a
    // person's decision, so it doesn't fail it.
    open |= matches!(
        openness,
        Some(Openness::Open { .. } | Openness::Undecided { .. } | Openness::Blocked)
    );
    for verdict in verdicts {
        any = true;
        match verdict.outcome {
            Outcome::Proved { .. } => {}
            Outcome::Refuted { .. } => failed = true,
            Outcome::Undecided { .. }
            | Outcome::Unsupported { .. }
            | Outcome::WeakCallee { .. }
            | Outcome::NotInductive { .. }
            | Outcome::Blocked => open = true,
        }
    }
    for example in examples {
        any = true;
        failed |= example.run != Run::Passed;
    }
    match (failed, open, any) {
        (true, _, _) => Standing::Failed,
        (false, true, _) => Standing::Incomplete,
        // Providers inherit postconditions but skip the open-case search.
        (false, false, true) if kind == DefinitionKind::Function && !has_postcondition => {
            Standing::NoPostcondition
        }
        (false, false, true) => Standing::Verified,
        // A spec function claims only that its body is defined for every
        // input, and each operation that could leave it undefined carries an
        // obligation: with none, nothing can.
        (false, false, false) if kind == DefinitionKind::SpecFunction => Standing::Verified,
        (false, false, false) => Standing::Unverified,
    }
}

/// A definition's standing once its callees' are known: one whose proofs
/// assume a contract, or rest on a spec function's definition, that isn't
/// verified is incomplete at best.
pub(super) fn with_callees(own: Standing, callees: &[String], specs: &[String]) -> Standing {
    if own.passed() && !(callees.is_empty() && specs.is_empty()) {
        Standing::Incomplete
    } else {
        own
    }
}

/// Withholds what the solvers alone concluded of an obligation of a
/// definition that rests on a spec function not proved defined: a proof, or
/// a proof that no input exists. Every script of the definition holds that
/// spec function's definition, which can make a contradiction follow, so
/// either conclusion may come from it; whether a script needs it isn't
/// asked. What the interpreter replays stands: a counterexample, a witness
/// or a machine's trace. The ledger keeps the solvers' conclusion, so a
/// reused one is withheld again.
pub(super) fn withhold(outcome: &mut Outcome) {
    match outcome {
        Outcome::Proved { witness: None }
        | Outcome::Refuted {
            evidence: Refutation::NoSuchInput,
        } => *outcome = Outcome::Blocked,
        Outcome::Proved { witness: Some(_) }
        | Outcome::Refuted {
            evidence: Refutation::Counterexample(_) | Refutation::Trace(_),
        }
        | Outcome::Undecided { .. }
        | Outcome::Unsupported { .. }
        | Outcome::WeakCallee { .. }
        | Outcome::NotInductive { .. }
        | Outcome::Blocked => {}
    }
}

/// Withholds the search's finding no open case, as [`withhold`] does a
/// proof: the search proves by the same definitions. An open case it found
/// stands, since the interpreter replays both results.
pub(super) fn withhold_openness(openness: &mut Openness) {
    match openness {
        Openness::Determined => *openness = Openness::Blocked,
        Openness::Open { .. } | Openness::Undecided { .. } | Openness::Blocked => {}
    }
}

/// A file's standing: failed if any definition failed, verified only if
/// every one is, unverified if none has evidence, and incomplete otherwise.
pub(super) fn file_standing(definitions: &[Definition]) -> Standing {
    let all = |s: Standing| definitions.iter().all(|d| d.standing == s);
    if definitions.iter().any(|d| d.standing == Standing::Failed) {
        Standing::Failed
    } else if !definitions.is_empty() && all(Standing::Verified) {
        Standing::Verified
    } else if !definitions.is_empty() && definitions.iter().all(|d| d.standing.passed()) {
        Standing::NoPostcondition
    } else if all(Standing::Unverified) {
        Standing::Unverified
    } else {
        Standing::Incomplete
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Definition, DefinitionKind, ExampleRun, Outcome, Run, Standing, Verdict, file_standing,
        standing_of, with_callees, withhold, withhold_openness,
    };

    fn verdict(outcome: Outcome) -> Verdict {
        Verdict {
            stand_in: Vec::new(),
            kind: crate::ObligationKind::Postcondition,
            function: "f".to_string(),
            clause: "ensures result".to_string(),
            line: 1,
            outcome,
            key: String::new(),
            definition: String::new(),
            reused: false,
            exploration: None,
            parameters: Vec::new(),
        }
    }

    fn example(run: Run) -> ExampleRun {
        ExampleRun {
            function: "f".to_string(),
            text: "example f() == true".to_string(),
            line: 2,
            run,
        }
    }

    #[test]
    fn a_definition_stands_on_its_own_evidence() {
        let proved = verdict(Outcome::Proved { witness: None });
        let refuted = verdict(Outcome::Refuted {
            evidence: crate::Refutation::NoSuchInput,
        });
        let undecided = verdict(Outcome::Undecided {
            reason: "timeout".to_string(),
        });
        let failed = example(Run::Failed {
            reason: "no".to_string(),
        });
        let of = |v: &[&Verdict], e: &[&ExampleRun]| {
            standing_of(
                DefinitionKind::Function,
                false,
                v.iter().copied(),
                e.iter().copied(),
                None,
            )
        };
        assert_eq!(
            of(&[&proved], &[&example(Run::Passed)]),
            Standing::NoPostcondition
        );
        assert_eq!(of(&[&proved, &undecided], &[]), Standing::Incomplete);
        assert_eq!(of(&[&undecided, &refuted], &[]), Standing::Failed);
        assert_eq!(of(&[&proved], &[&failed]), Standing::Failed);
        assert_eq!(of(&[], &[]), Standing::Unverified);
        let open = crate::Openness::Open {
            inputs: Vec::new(),
            results: ("true".to_string(), "false".to_string()),
            code: "true".to_string(),
        };
        let proved_only = [&proved];
        assert_eq!(
            standing_of(
                DefinitionKind::Function,
                true,
                proved_only.iter().copied(),
                [].iter(),
                Some(&open)
            ),
            Standing::Incomplete,
            "an open case keeps a proved definition from verified"
        );
        let failing = [&refuted];
        assert_eq!(
            standing_of(
                DefinitionKind::Function,
                true,
                failing.iter().copied(),
                [].iter(),
                Some(&open)
            ),
            Standing::Failed
        );
    }

    /// A spec function claims only that it is defined for every input: its
    /// obligations decide it, and with none it holds.
    #[test]
    fn a_spec_function_stands_on_its_definedness() {
        let spec = |v: &[&Verdict]| {
            standing_of(
                DefinitionKind::SpecFunction,
                false,
                v.iter().copied(),
                [].iter(),
                None,
            )
        };
        let proved = verdict(Outcome::Proved { witness: None });
        let refuted = verdict(Outcome::Refuted {
            evidence: crate::Refutation::NoSuchInput,
        });
        let unsupported = verdict(Outcome::Unsupported {
            reason: "not yet".to_string(),
        });
        assert_eq!(spec(&[]), Standing::Verified);
        assert_eq!(spec(&[&proved]), Standing::Verified);
        assert_eq!(spec(&[&proved, &unsupported]), Standing::Incomplete);
        assert_eq!(spec(&[&unsupported, &refuted]), Standing::Failed);
    }

    /// Only what the solvers alone concluded is withheld; what the
    /// interpreter replays, and what concludes nothing, stands.
    #[test]
    fn only_a_conclusion_of_the_solvers_alone_is_withheld() {
        use crate::{Openness, Refutation};
        let withheld = |mut outcome: Outcome| {
            withhold(&mut outcome);
            outcome
        };
        for outcome in [
            Outcome::Proved { witness: None },
            Outcome::Refuted {
                evidence: Refutation::NoSuchInput,
            },
        ] {
            assert_eq!(withheld(outcome), Outcome::Blocked);
        }
        for outcome in [
            Outcome::Proved {
                witness: Some(Vec::new()),
            },
            Outcome::Refuted {
                evidence: Refutation::Counterexample(Vec::new()),
            },
            Outcome::Refuted {
                evidence: Refutation::Trace(Vec::new()),
            },
            Outcome::Undecided {
                reason: "timeout".to_string(),
            },
        ] {
            assert_eq!(withheld(outcome.clone()), outcome);
        }
        let mut determined = Openness::Determined;
        withhold_openness(&mut determined);
        assert_eq!(determined, Openness::Blocked);
        let mut undecided = Openness::Undecided {
            reason: "timeout".to_string(),
        };
        withhold_openness(&mut undecided);
        assert!(matches!(undecided, Openness::Undecided { .. }));
    }

    #[test]
    fn a_caller_waits_on_every_callee_and_spec_function() {
        let names = ["g".to_string()];
        use Standing::{Failed, Incomplete, Verified};
        assert_eq!(with_callees(Verified, &[], &[]), Verified);
        assert_eq!(
            with_callees(Standing::NoPostcondition, &names, &[]),
            Incomplete
        );
        assert_eq!(with_callees(Verified, &names, &[]), Incomplete);
        assert_eq!(with_callees(Verified, &[], &names), Incomplete);
        assert_eq!(with_callees(Failed, &[], &names), Failed);
    }

    #[test]
    fn a_file_is_verified_only_when_every_definition_is() {
        let with = |standings: &[Standing]| {
            let definitions: Vec<Definition> = standings
                .iter()
                .map(|&standing| Definition {
                    type_parameters: Vec::new(),
                    kind: crate::DefinitionKind::Function,
                    support: Vec::new(),
                    intent: None,
                    line: 1,
                    params: Vec::new(),
                    result_type: Some(crate::Type::Bool),
                    effects: Vec::new(),
                    specification: Vec::new(),
                    enums: Vec::new(),
                    written_values: Vec::new(),
                    name: "f".to_string(),
                    file: None,
                    hash: String::new(),
                    standing,
                    unverified_callees: Vec::new(),
                    unverified_specs: Vec::new(),
                    runtime_callees: Vec::new(),
                    runtime_dependencies: Vec::new(),
                    measures_text: false,
                    assumes_decimal_length: false,
                })
                .collect();
            file_standing(&definitions)
        };
        use Standing::{Failed, Incomplete, Unverified, Verified};
        assert_eq!(
            with(&[Verified, Standing::NoPostcondition]),
            Standing::NoPostcondition
        );
        assert_eq!(with(&[Standing::NoPostcondition, Unverified]), Incomplete);
        assert_eq!(with(&[Verified, Verified]), Verified);
        assert_eq!(with(&[Verified, Unverified]), Incomplete);
        assert_eq!(with(&[Verified, Incomplete]), Incomplete);
        assert_eq!(with(&[Incomplete, Failed]), Failed);
        assert_eq!(with(&[Unverified]), Unverified);
        assert_eq!(with(&[]), Unverified);
    }
}
