//! How evidence adds up to a standing, for one definition and for a file.

use crate::{Definition, DefinitionKind, ExampleRun, Openness, Outcome, Run, Standing, Verdict};

/// A definition's standing from its own evidence.
pub(super) fn standing_of<'a>(
    kind: DefinitionKind,
    verdicts: impl Iterator<Item = &'a Verdict>,
    examples: impl Iterator<Item = &'a ExampleRun>,
    openness: Option<&Openness>,
) -> Standing {
    let (mut any, mut failed, mut open) = (false, false, false);
    // An open case, or a search for one that didn't settle, keeps a
    // definition from verified; whether a freedom is intended is a person's
    // decision, so it doesn't fail it.
    open |= matches!(
        openness,
        Some(Openness::Open { .. } | Openness::Undecided { .. })
    );
    for verdict in verdicts {
        any = true;
        match verdict.outcome {
            Outcome::Proved { .. } => {}
            Outcome::Refuted { .. } => failed = true,
            Outcome::Undecided { .. }
            | Outcome::Unsupported { .. }
            | Outcome::WeakCallee { .. }
            | Outcome::NotInductive { .. } => open = true,
        }
    }
    for example in examples {
        any = true;
        failed |= example.run != Run::Passed;
    }
    match (failed, open, any) {
        (true, _, _) => Standing::Failed,
        (false, true, _) => Standing::Incomplete,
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
    if own == Standing::Verified && !(callees.is_empty() && specs.is_empty()) {
        Standing::Incomplete
    } else {
        own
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
        standing_of, with_callees,
    };

    fn verdict(outcome: Outcome) -> Verdict {
        Verdict {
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
                v.iter().copied(),
                e.iter().copied(),
                None,
            )
        };
        assert_eq!(of(&[&proved], &[&example(Run::Passed)]), Standing::Verified);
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

    #[test]
    fn a_caller_waits_on_every_callee_and_spec_function() {
        let names = ["g".to_string()];
        use Standing::{Failed, Incomplete, Verified};
        assert_eq!(with_callees(Verified, &[], &[]), Verified);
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
                    kind: crate::DefinitionKind::Function,
                    support: Vec::new(),
                    intent: None,
                    line: 1,
                    params: Vec::new(),
                    result_type: Some(crate::Type::Bool),
                    effects: Vec::new(),
                    specification: Vec::new(),
                    enums: Vec::new(),
                    name: "f".to_string(),
                    file: None,
                    hash: String::new(),
                    standing,
                    unverified_callees: Vec::new(),
                    unverified_specs: Vec::new(),
                    runtime_callees: Vec::new(),
                    measures_text: false,
                    assumes_decimal_length: false,
                })
                .collect();
            file_standing(&definitions)
        };
        use Standing::{Failed, Incomplete, Unverified, Verified};
        assert_eq!(with(&[Verified, Verified]), Verified);
        assert_eq!(with(&[Verified, Unverified]), Incomplete);
        assert_eq!(with(&[Verified, Incomplete]), Incomplete);
        assert_eq!(with(&[Incomplete, Failed]), Failed);
        assert_eq!(with(&[Unverified]), Unverified);
        assert_eq!(with(&[]), Unverified);
    }
}
