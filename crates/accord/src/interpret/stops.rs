//! Replaying a model of an obligation of a `fold`'s `until`.
//!
//! The model gives a state the step's contract allows, not one the `fold`
//! reaches, so on its own it only shows that the contract is too weak. What
//! refutes the obligation is a run: the `fold` from its first state, over the
//! model's item again and again.

use super::enumerate::{indices, values};
use super::eval::{Env, Mode};
use super::replay::{Replay, assumed, bind, reproduces, runs, runtime};
use super::{Budget, Host, MAX_STEPS, Names, Value, broken_requires, given, meets};
use crate::Inputs;
use crate::obligation::{Obligation, Stop};
use crate::syntax::{Body, Expr, Program};

/// The most items a run gives its step.
const MAX_ITEMS: usize = 1000;

/// How many runs are tried, each with another value for what the step's own
/// calls to the runtime give.
const RUNS: usize = 4;

/// What a step's calls to the runtime give in a run. The runtime may give
/// any value of its type, so each gives the one at `choice` among a few of
/// its type; an input it opens has ended.
struct Provided<'a> {
    program: &'a Program,
    choice: usize,
}

impl Host for Provided<'_> {
    fn call(&self, name: &str, _: &[(String, Value)]) -> Result<Value, String> {
        let functions = &self.program.functions;
        let values = functions
            .iter()
            .find(|f| f.name == name)
            .map(|f| values(&f.ret, self.program))
            .unwrap_or_default();
        values
            .iter()
            .cycle()
            .nth(self.choice)
            .cloned()
            .ok_or(format!("only the runtime gives what `{name}` does"))
    }

    fn chunk(&self, _: &Value) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }

    fn item(&self, _: &Value) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
}

/// Replays `inputs`, a model of an obligation of the `until` of `stop`, on
/// `names`, its function's parameters: `Runs` when a run of the `fold` breaks
/// the claim, `Assumed` when only a state the step's contract allows does.
pub(super) fn replay(
    obligation: &Obligation,
    stop: &Stop,
    inputs: &Inputs,
    names: &Names,
) -> Result<Replay, String> {
    let taken = stop
        .until
        .params
        .iter()
        .map(|(name, ty)| {
            let raw = inputs
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.as_str())
                .ok_or(format!("no value for `{name}`"))?;
            given(raw, ty, stop.until, obligation.program)
                .map(|value| (name.clone(), value))
                .ok_or(format!("`{raw}` isn't a value a step takes or gives"))
        })
        .collect::<Result<Names, String>>()?;
    let [before, item, after] = taken.as_slice() else {
        return Err("a step takes a state and an item and gives a state".to_string());
    };
    let provided = runtime(obligation, inputs);
    for choice in 0..RUNS {
        let run = Run {
            obligation,
            stop,
            inputs,
            names,
            runtime: provided.as_deref(),
            choice,
        };
        // A run that stops for another reason breaks nothing here.
        if run.breaks(&before.0, item) == Ok(true) {
            return Ok(Replay::Runs);
        }
    }

    let assumed = assumed(&obligation.calls, obligation.program, inputs)?;
    let functions = &obligation.program.functions;
    let budget = Budget::new(MAX_STEPS);
    let env = Env {
        names,
        result: None,
        mode: Mode::Math,
        functions,
        assumed: Some(&assumed),
        runtime: None,
        host: None,
        depth: 0,
        budget: Some(&budget),
    };
    if !runs(&env, &stop.guards)? {
        return Err("the `fold` doesn't run there".to_string());
    }
    let mut bound = vec![before.clone(), item.clone()];
    bound.extend(others(&env, stop)?);
    let given = arguments(
        &Env {
            names: &bound,
            ..env
        },
        stop,
    )?;
    if broken_requires(stop.step, &given, functions)?.is_some()
        || !meets(stop.step, &given, &after.1, functions)?
    {
        return Err("the model's step breaks its contract".to_string());
    }
    let state = bind(obligation, inputs, vec![after.clone()])?;
    if reproduces(obligation, &state, Some(&assumed), None, &budget)? {
        Ok(Replay::Assumed)
    } else {
        Err("the interpreter disagrees".to_string())
    }
}

/// The step's other arguments, evaluated once, before the first item.
fn others(env: &Env, stop: &Stop) -> Result<Names, String> {
    stop.others
        .iter()
        .map(|(name, arg)| Ok(((*name).to_string(), env.eval(arg)?)))
        .collect()
}

/// The step's parameters, with the values its call gives them.
fn arguments(env: &Env, stop: &Stop) -> Result<Names, String> {
    let Expr::Call(_, args, _) = stop.call else {
        return Err("a step is called".to_string());
    };
    stop.step
        .params
        .iter()
        .zip(args)
        .map(|((param, _), (_, arg))| Ok((param.clone(), env.eval(arg)?)))
        .collect()
}

/// A run of a `fold` over one item, given again and again.
struct Run<'a> {
    obligation: &'a Obligation<'a>,
    stop: &'a Stop<'a>,
    inputs: &'a Inputs,
    names: &'a Names,
    runtime: Option<&'a [(String, Value)]>,
    /// Which value the step's calls to the runtime give ([`Provided`]).
    choice: usize,
}

impl Run<'_> {
    /// Whether the run reaches a state that breaks the obligation's claim
    /// before `until` stops it. `state` names the state the step takes.
    fn breaks(&self, state: &str, item: &(String, Value)) -> Result<bool, String> {
        let (program, stop) = (self.obligation.program, self.stop);
        let budget = Budget::new(MAX_STEPS);
        let env = Env {
            names: self.names,
            result: None,
            mode: Mode::Code,
            functions: &program.functions,
            assumed: None,
            runtime: self.runtime,
            host: None,
            depth: 0,
            budget: Some(&budget),
        };
        if !runs(&env, &stop.guards)? {
            return Ok(false);
        }
        let host = Provided {
            program,
            choice: self.choice,
        };
        let Body::Expr(until) = &stop.until.body else {
            return Err("an `until` is an expression".to_string());
        };
        let mut bound = vec![(state.to_string(), env.eval(stop.first)?), item.clone()];
        bound.extend(others(&env, stop)?);
        let read = &stop.until.params[stop.until.params.len() - 1].0;
        for _ in 0..MAX_ITEMS {
            let given = Env {
                names: &bound,
                runtime: None,
                host: Some(&host),
                ..env
            }
            .eval(stop.call)?;
            let after = vec![(read.clone(), given.clone())];
            if self.fails(&after, &budget)? {
                return Ok(true);
            }
            let stops = Env {
                names: &after,
                runtime: None,
                ..env
            }
            .boolean(until)?;
            // The item is always the same, so a state given back stays.
            if stops || given == bound[0].1 {
                return Ok(false);
            }
            bound[0].1 = given;
        }
        Ok(false)
    }

    /// Whether the claim fails of `state`, inside a quantifier for some small
    /// index: the model's is about the model's own state.
    fn fails(&self, state: &Names, budget: &Budget) -> Result<bool, String> {
        let bound = &self.obligation.bound;
        if bound.is_empty() {
            return reproduces(self.obligation, state, None, None, budget);
        }
        for chosen in indices(bound.len()) {
            let mut inputs = self.inputs.clone();
            for ((index, _), at) in bound.iter().zip(chosen) {
                inputs.retain(|(name, _)| name != index);
                inputs.push((index.clone(), at.to_string()));
            }
            // An index past the end of its list is no index.
            let Ok(names) = bind(self.obligation, &inputs, state.clone()) else {
                continue;
            };
            if reproduces(self.obligation, &names, None, None, budget)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
