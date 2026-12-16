//! Two solvers' answers become one outcome. A proof, or a proof that no
//! input exists, rests on both solvers' `unsat`. Anything that rests on an
//! input rests on the interpreter: an input that it replays doing what the
//! obligation is about settles it, whichever solver gave it, and a second
//! solver's `sat` adds nothing to it.

use super::reply::Answer;
use crate::interpret::Replay;
use crate::obligation::Polarity;
use crate::{Inputs, Outcome, Refutation};

/// The outcome of `z3`'s and `cvc5`'s answers. Two `unsat` prove a universal
/// obligation and refute an existential one. An `unsat` against any other
/// answer is undecided: against a `sat`, a disagreement, which a replayed
/// input doesn't overrule. Otherwise each model, from a `sat` or from an
/// `unknown` that still printed one, is replayed in turn: the first that
/// reproduces as the code runs refutes a universal obligation or proves an
/// existential one. A counterexample that reproduces only with each call
/// taking the model's value means a callee's contract is too weak.
pub(crate) fn settle(
    z3: &Answer,
    cvc5: &Answer,
    polarity: Polarity,
    mut replay: impl FnMut(&Inputs) -> Result<Replay, String>,
) -> Outcome {
    let answers = [("Z3", z3), ("cvc5", cvc5)];
    match (z3, cvc5, polarity) {
        (Answer::Unsat, Answer::Unsat, Polarity::Universal) => {
            return Outcome::Proved { witness: None };
        }
        (Answer::Unsat, Answer::Unsat, Polarity::Existential) => {
            return Outcome::Refuted {
                evidence: Refutation::NoSuchInput,
            };
        }
        (Answer::Sat(_), Answer::Unsat, _) | (Answer::Unsat, Answer::Sat(_), _) => {
            return Outcome::Undecided {
                reason: "the solvers disagree: one found an input and the other proved none exists"
                    .to_string(),
            };
        }
        _ => {}
    }
    if let Some((solver, answer)) = answers
        .iter()
        .find(|(_, a)| matches!(a, Answer::Unsat))
        .and_then(|_| answers.iter().find(|(_, a)| !matches!(a, Answer::Unsat)))
    {
        return Outcome::Undecided {
            reason: format!("{solver}: {}", reason(answer)),
        };
    }
    let kind = match polarity {
        Polarity::Universal => "counterexample",
        Polarity::Existential => "witness",
    };
    let (mut assumed, mut failed) = (None, None);
    for (solver, answer) in answers {
        let (Answer::Sat(model) | Answer::Guess(_, model)) = answer else {
            continue;
        };
        match replay(model) {
            Ok(Replay::Runs) => {
                return match polarity {
                    Polarity::Universal => Outcome::Refuted {
                        evidence: Refutation::Counterexample(model.clone()),
                    },
                    Polarity::Existential => Outcome::Proved {
                        witness: Some(model.clone()),
                    },
                };
            }
            Ok(Replay::Assumed) => {
                assumed.get_or_insert((solver, model.clone()));
            }
            // A guess claims nothing, so one that doesn't reproduce says
            // less than why its solver gave no answer.
            Err(why) if matches!(answer, Answer::Sat(_)) => {
                failed.get_or_insert(format!("{solver}'s {kind} doesn't reproduce: {why}"));
            }
            Err(_) => {}
        }
    }
    match (assumed, polarity) {
        (Some((_, model)), Polarity::Universal) => {
            return Outcome::WeakCallee {
                inputs: model,
                calls: Vec::new(),
            };
        }
        (Some((solver, _)), Polarity::Existential) => {
            return Outcome::Undecided {
                reason: format!(
                    "{solver}'s witness reaches it only with a call result its callee's contract allows and its body doesn't give"
                ),
            };
        }
        (None, _) => {}
    }
    if let Some(reason) = failed {
        return Outcome::Undecided { reason };
    }
    let (solver, answer) = answers
        .iter()
        .find(|(_, a)| matches!(a, Answer::Unknown(_) | Answer::Guess(..)))
        .unwrap_or(&answers[0]);
    Outcome::Undecided {
        reason: format!("{solver}: {}", reason(answer)),
    }
}

/// Why a solver gave no answer.
fn reason(answer: &Answer) -> String {
    match answer {
        Answer::Unknown(reason) | Answer::Guess(reason, _) => reason.clone(),
        Answer::Sat(_) => "found an input".to_string(),
        Answer::Unsat => "proved no input exists".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Answer, Replay, settle};
    use crate::obligation::Polarity::{Existential, Universal};
    use crate::{Outcome, Refutation};

    fn a(value: &str) -> Vec<(String, String)> {
        vec![("a".to_string(), value.to_string())]
    }

    /// Replays a model whose `a` is "1"; any other value doesn't reproduce.
    fn one(model: &crate::Inputs) -> Result<Replay, String> {
        match model[0].1.as_str() {
            "1" => Ok(Replay::Runs),
            _ => Err("no".to_string()),
        }
    }

    fn never(_: &crate::Inputs) -> Result<Replay, String> {
        Err("never called".to_string())
    }

    #[test]
    fn only_two_unsat_answers_prove_a_universal_obligation() {
        assert_eq!(
            settle(&Answer::Unsat, &Answer::Unsat, Universal, never),
            Outcome::Proved { witness: None }
        );
        let unknown = Answer::Unknown("ran out of time".to_string());
        for polarity in [Universal, Existential] {
            for (z3, cvc5) in [(&Answer::Unsat, &unknown), (&unknown, &Answer::Unsat)] {
                assert!(matches!(
                    settle(z3, cvc5, polarity, never),
                    Outcome::Undecided { .. }
                ));
            }
        }
    }

    #[test]
    fn two_unsat_answers_refute_an_existential_obligation() {
        assert_eq!(
            settle(&Answer::Unsat, &Answer::Unsat, Existential, never),
            Outcome::Refuted {
                evidence: Refutation::NoSuchInput
            }
        );
    }

    #[test]
    fn a_sat_against_an_unsat_is_a_disagreement_even_if_it_replays() {
        let sat = Answer::Sat(a("1"));
        for polarity in [Universal, Existential] {
            for (z3, cvc5) in [(&sat, &Answer::Unsat), (&Answer::Unsat, &sat)] {
                match settle(z3, cvc5, polarity, one) {
                    Outcome::Undecided { reason } => assert!(reason.contains("disagree")),
                    other => panic!("{other:?}"),
                }
            }
        }
        // A guess against an `unsat` is no answer against a proof.
        let guess = Answer::Guess("ran out of time".to_string(), a("1"));
        assert!(matches!(
            settle(&guess, &Answer::Unsat, Universal, one),
            Outcome::Undecided { .. }
        ));
    }

    #[test]
    fn one_replayed_input_settles_it_whichever_solver_gave_it() {
        let unknown = Answer::Unknown("ran out of time".to_string());
        let guess = Answer::Guess("ran out of time".to_string(), a("1"));
        let sat = Answer::Sat(a("1"));
        for (z3, cvc5) in [(&unknown, &sat), (&sat, &unknown), (&unknown, &guess)] {
            assert_eq!(
                settle(z3, cvc5, Universal, one),
                Outcome::Refuted {
                    evidence: Refutation::Counterexample(a("1"))
                }
            );
            assert_eq!(
                settle(z3, cvc5, Existential, one),
                Outcome::Proved {
                    witness: Some(a("1"))
                }
            );
        }
        // A second solver's model that doesn't reproduce takes nothing away.
        let (good, bad) = (Answer::Sat(a("1")), Answer::Sat(a("2")));
        for (z3, cvc5) in [(&bad, &good), (&good, &bad)] {
            assert_eq!(
                settle(z3, cvc5, Universal, one),
                Outcome::Refuted {
                    evidence: Refutation::Counterexample(a("1"))
                }
            );
        }
    }

    #[test]
    fn no_model_that_replays_leaves_it_undecided() {
        let bad = Answer::Sat(a("2"));
        let guess = Answer::Guess("ran out of time".to_string(), a("2"));
        for polarity in [Universal, Existential] {
            for (z3, cvc5) in [(&bad, &bad), (&guess, &bad)] {
                match settle(z3, cvc5, polarity, one) {
                    Outcome::Undecided { reason } => assert!(reason.contains("doesn't reproduce")),
                    other => panic!("{other:?}"),
                }
            }
        }
        let unknown = Answer::Unknown("ran out of time".to_string());
        assert_eq!(
            settle(&unknown, &unknown, Universal, never),
            Outcome::Undecided {
                reason: "Z3: ran out of time".to_string()
            }
        );
        // A guess that doesn't reproduce leaves its solver's own reason.
        assert_eq!(
            settle(&unknown, &guess, Universal, one),
            Outcome::Undecided {
                reason: "Z3: ran out of time".to_string()
            }
        );
    }

    #[test]
    fn a_counterexample_that_needs_a_callees_contract_is_a_weak_callee() {
        let sat = Answer::Sat(a("3"));
        let assumed = |_: &crate::Inputs| Ok(Replay::Assumed);
        assert!(matches!(
            settle(&sat, &sat, Universal, assumed),
            Outcome::WeakCallee { .. }
        ));
        assert!(matches!(
            settle(&sat, &sat, Existential, assumed),
            Outcome::Undecided { .. }
        ));
    }
}
