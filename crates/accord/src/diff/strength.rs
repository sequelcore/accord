//! Whether one contract is at least as strong as another, decided by the
//! solvers, with what the weaker one newly allows where it isn't.

use super::Loosening;
use crate::identity::Unit;
use crate::interpret;
use crate::obligation::{self, Polarity};
use crate::syntax::{ClauseKind, Expr, Function};
use crate::{Inputs, Outcome, Solvers};

fn condition(function: &Function, kind: ClauseKind) -> String {
    obligation::all(
        "and",
        function
            .clauses
            .iter()
            .filter(|c| c.kind == kind)
            .map(|c| obligation::term(&c.expr))
            .collect(),
        "true",
    )
}

pub(super) fn extra_effects(new: &Function, old: &Function) -> Option<Loosening> {
    let added: Vec<_> = new
        .effects
        .iter()
        .filter(|e| !old.effects.contains(e))
        .map(|e| e.name().to_owned())
        .collect();
    (!added.is_empty()).then_some(Loosening::Effects(added))
}

/// A disjunction of open conditions becomes a conjunction of exclusions.
/// Replay reads these same clauses, including calls into each revision's specs.
fn closed(f: &Function) -> Function {
    let mut closed = f.clone();
    for c in &mut closed.clauses {
        if c.kind == ClauseKind::Open {
            c.kind = ClauseKind::Requires;
            c.expr = Expr::Not(Box::new(c.expr.clone()));
        }
    }
    closed
}

fn rejected(
    (s, unit): (&Function, &Unit),
    (w, weak_unit): (&Function, &Unit),
    prelude: &str,
    params: &[String],
    solvers: &Solvers,
) -> Result<Option<Inputs>, String> {
    let (w_requires, s_requires) = (
        condition(w, ClauseKind::Requires),
        condition(s, ClauseKind::Requires),
    );

    // Every input the weaker contract accepts, the stronger one accepts too.
    let accepts = format!(
        "{prelude}(assert (and {w_requires} (not {s_requires})))\n{}",
        obligation::ending(params)
    );
    let rejects = |inputs: &Inputs| -> Result<(), String> {
        let names = interpret::admitted(w, inputs, &weak_unit.program)?;
        match interpret::broken_requires(s, &names, &unit.program.functions)? {
            Some(_) => Ok(()),
            None => Err("the stronger contract accepts it too".to_string()),
        }
    };
    match solvers
        .decide(&accepts, params, Polarity::Universal, rejects)
        .0
    {
        Outcome::Proved { .. } => Ok(None),
        Outcome::Refuted {
            evidence: crate::Refutation::Counterexample(inputs),
        } => Ok(Some(inputs)),
        Outcome::Undecided { reason } | Outcome::Unsupported { reason } => Err(reason),
        Outcome::Refuted { .. }
        | Outcome::WeakCallee { .. }
        | Outcome::NotInductive { .. }
        | Outcome::Blocked => Err("no counterexample".to_string()),
    }
}

/// Whether `stronger` is at least as strong as `weaker`: `Ok(None)` if so,
/// `Ok(Some(loosening))` where it isn't, `Err` if undecided.
pub(super) fn at_least_as_strong(
    stronger: (&Function, &Unit),
    weaker: (&Function, &Unit),
    names_from: &Unit,
    definitions: &str,
    solvers: &Solvers,
) -> Result<Option<Loosening>, String> {
    let (s, unit) = stronger;
    let (w, weak_unit) = weaker;
    let (s_functions, w_functions) = (&unit.program.functions, &weak_unit.program.functions);
    let mut prelude = format!("(set-option :produce-models true)\n(set-logic ALL)\n{definitions}");
    for (name, ty) in &s.params {
        prelude += &format!("(declare-const {name} {})\n", obligation::sort(ty));
        if let Some(fact) = obligation::fits(name, ty, &unit.program) {
            prelude += &format!("(assert {fact})\n");
        }
    }
    let params: Vec<String> = s.params.iter().map(|(n, _)| n.clone()).collect();
    if let Some(inputs) = rejected(stronger, weaker, &prelude, &params, solvers)? {
        return Ok(Some(Loosening::Rejects(names_from.source_inputs(&inputs))));
    }
    if let Some(effects) = extra_effects(s, w) {
        return Ok(Some(effects));
    }
    // Every previously admitted, closed input must stay closed. Having
    // checked admission above, the only new rejection here is a freedom.
    if s.clauses.iter().any(|c| c.kind == ClauseKind::Open)
        && let Some(inputs) = rejected(
            (&closed(s), unit),
            (&closed(w), weak_unit),
            &prelude,
            &params,
            solvers,
        )?
    {
        return Ok(Some(Loosening::Opens(names_from.source_inputs(&inputs))));
    }
    let w_requires = condition(w, ClauseKind::Requires);
    // On those inputs, the stronger contract promises what the weaker does.
    let ret = obligation::sort(&s.ret);
    let mut result = format!("(declare-const result {ret})\n");
    if let Some(fact) = obligation::fits("result", &s.ret, &unit.program) {
        result += &format!("(assert {fact})\n");
    }
    let mut named = params;
    named.push("result".to_string());
    let promises = format!(
        "{prelude}{result}(assert (and {w_requires} {} (not {})))\n{}",
        condition(s, ClauseKind::Ensures),
        condition(w, ClauseKind::Ensures),
        obligation::ending(&named)
    );
    let allows = |inputs: &Inputs| -> Result<(), String> {
        let names = interpret::admitted(w, inputs, &weak_unit.program)?;
        let raw = inputs
            .iter()
            .find(|(n, _)| n == "result")
            .map(|(_, v)| v.as_str())
            .ok_or("no value for `result`")?;
        let value =
            interpret::given(raw, &s.ret, s, &unit.program).ok_or("an unreadable result")?;
        match (
            interpret::meets(s, &names, &value, s_functions)?,
            interpret::meets(w, &names, &value, w_functions)?,
        ) {
            (true, false) => Ok(()),
            _ => Err("the contracts agree there".to_string()),
        }
    };
    match solvers
        .decide(&promises, &named, Polarity::Universal, allows)
        .0
    {
        Outcome::Proved { .. } => Ok(None),
        Outcome::Refuted {
            evidence: crate::Refutation::Counterexample(inputs),
        } => {
            let result = inputs
                .iter()
                .find(|(n, _)| n == "result")
                .map(|(_, v)| names_from.source_value(v))
                .unwrap_or_default();
            let inputs: Inputs = inputs.into_iter().filter(|(n, _)| n != "result").collect();
            Ok(Some(Loosening::Allows(
                names_from.source_inputs(&inputs),
                result,
            )))
        }
        Outcome::Undecided { reason } | Outcome::Unsupported { reason } => Err(reason),
        Outcome::Refuted { .. }
        | Outcome::WeakCallee { .. }
        | Outcome::NotInductive { .. }
        | Outcome::Blocked => Err("no counterexample".to_string()),
    }
}
