//! Replaying a model of an obligation of a `fold`'s `until`.
//!
//! The model gives a state the step's contract allows, not one the `fold`
//! reaches, so on its own it only shows that the contract is too weak. What
//! refutes the obligation is a run: the `fold` from its first state, over the
//! model's item again and again, provided the `fold`'s input can give it.

use std::sync::atomic::{AtomicBool, Ordering};

use accord_runtime::{CHUNK, ITEM_LIMIT};

use super::enumerate::{indices, values};
use super::eval::{Env, Mode};
use super::replay::{Replay, assumed, bind, reproduces, runs, runtime};
use super::{Budget, Host, MAX_STEPS, Names, Value, broken_requires, given, meets};
use crate::Inputs;
use crate::obligation::{Obligation, Stop};
use crate::syntax::{Body, CHUNKS_TYPE, Expr, Function, ITEMS_TYPE, Program, Traversal, Type};

/// The most items a run gives its step.
const MAX_ITEMS: usize = 1000;

/// How many runs are tried, each with another value for what the step's own
/// calls to the runtime give.
const RUNS: usize = 4;

/// What a step's calls to the runtime give in a run. The runtime may give
/// any value of its type, so each gives the one at `choice` among a few of
/// its type; an input it reads has ended.
struct Provided<'a> {
    program: &'a Program,
    choice: usize,
    /// Whether the step found an input ended. It may be the `fold`'s own,
    /// which then gives no other item.
    ended: AtomicBool,
    /// Whether the step asked for what this can't give.
    unknown: AtomicBool,
}

impl Host for Provided<'_> {
    fn call(&self, name: &str, args: &[(String, Value)]) -> Result<Value, String> {
        let functions = &self.program.functions;
        let callee = functions.iter().find(|f| f.name == name);
        // Items are named by their limit, which `item` reads back.
        match (callee.map(|f| &f.ret), args) {
            (Some(Type::Runtime(ty)), []) if ty == CHUNKS_TYPE => {
                return Ok(Value::Runtime(ty.clone(), name.to_string()));
            }
            (Some(Type::Runtime(ty)), [_, _, (_, Value::Int(limit))]) if ty == ITEMS_TYPE => {
                return Ok(Value::Runtime(ty.clone(), limit.to_string()));
            }
            _ => {}
        }
        let values = callee
            .map(|f| values(&f.ret, self.program))
            .unwrap_or_default();
        values
            .iter()
            .cycle()
            .nth(self.choice)
            .cloned()
            .ok_or_else(|| {
                self.unknown.store(true, Ordering::Relaxed);
                format!("only the runtime gives what `{name}` does")
            })
    }

    fn chunk(&self, _: &Value) -> Result<Option<Vec<u8>>, String> {
        self.ended.store(true, Ordering::Relaxed);
        Ok(None)
    }

    fn item(&self, items: &Value) -> Result<Option<Vec<u8>>, String> {
        self.ended.store(true, Ordering::Relaxed);
        match items {
            Value::Runtime(_, limit) => match limit.parse::<i128>() {
                Ok(limit) if limit < 1 => Err(ITEM_LIMIT.to_string()),
                Ok(_) => Ok(None),
                // The function's own, whose limit the model doesn't give.
                Err(_) => {
                    self.unknown.store(true, Ordering::Relaxed);
                    Ok(None)
                }
            },
            _ => Err("a `fold` was given something other than items".to_string()),
        }
    }
}

/// Whether a run of `step` may feed a machine, whose traversal keeps the
/// source's names, which mean nothing to a unit's functions.
fn feeds_machine(step: &Function, program: &Program) -> bool {
    let mut names = vec![step.name.clone()];
    let mut next = 0;
    while let Some(name) = names.get(next) {
        next += 1;
        let Some(function) = program.functions.iter().find(|f| f.name == *name) else {
            continue;
        };
        if let Body::Fold(traversal) = &function.body
            && matches!(**traversal, Traversal::Machine(_))
        {
            return true;
        }
        for callee in crate::check::body_callees(function) {
            if !names.contains(&callee) {
                names.push(callee);
            }
        }
    }
    false
}

/// Whether `chunk` can be one: an input gives no empty chunk, nor one longer
/// than [`CHUNK`].
fn is_chunk(chunk: &[Value]) -> bool {
    (1..=CHUNK).contains(&chunk.len())
}

/// Replays `inputs`, a model of an obligation of the `until` of `stop`, on
/// `names`, its function's parameters: `Runs` when a run of the `fold` breaks
/// the claim, `Assumed` when only a state the step's contract allows does,
/// and an error when a run asks for what this can't give.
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
    if matches!(&item.1, Value::List(bytes) if !is_chunk(bytes)) {
        return Err("no input gives that chunk".to_string());
    }
    let mut unknown = feeds_machine(stop.step, obligation.program);
    let run = Run {
        obligation,
        stop,
        inputs,
        names,
        runtime: runtime(obligation, inputs),
    };
    for choice in 0..RUNS {
        if unknown {
            return Err("the step reads what only the runtime gives".to_string());
        }
        let host = Provided {
            program: obligation.program,
            choice,
            ended: AtomicBool::new(false),
            unknown: AtomicBool::new(false),
        };
        // A run that stops for another reason breaks nothing here.
        if run.breaks(&host, &item.1) == Ok(true) {
            return Ok(Replay::Runs);
        }
        unknown = host.unknown.into_inner();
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
    let bound = stop.bound(before.1.clone(), item.1.clone(), |arg| env.eval(arg))?;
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
    /// What the model has the function's own calls to the runtime give.
    runtime: Option<Vec<(String, Value)>>,
}

impl Run<'_> {
    /// Whether what the `fold` reads can give `item`, which it can't when
    /// that is unknown. The caller of a function may give it any `Items`,
    /// and some hold any text: no UTF-8 has the byte 255. Those that
    /// `items` splits hold no separator, and at most `limit` bytes.
    fn holds(&self, env: &Env, item: &Value) -> Result<bool, String> {
        let text = match item {
            Value::List(bytes) => return Ok(is_chunk(bytes)),
            Value::Text(text) => text,
            _ => return Ok(false),
        };
        match self.stop.args[1] {
            Expr::Name(..) => Ok(true),
            Expr::Call(name, args, _) => {
                let functions = &self.obligation.program.functions;
                let given = functions.iter().find(|f| f.name == *name);
                let (true, [_, (_, separator), (_, limit)]) =
                    (given.is_some_and(Function::is_runtime), args.as_slice())
                else {
                    return Ok(false);
                };
                let (Value::Int(separator), Value::Int(limit)) =
                    (env.eval(separator)?, env.eval(limit)?)
                else {
                    return Ok(false);
                };
                Ok(limit >= 1
                    && text.len() as i128 <= limit
                    && !text.bytes().any(|byte| i128::from(byte) == separator))
            }
            _ => Ok(false),
        }
    }

    /// Whether the run reaches a state that breaks the obligation's claim
    /// before `until` stops it, over `item` and with what `host` gives.
    fn breaks(&self, host: &Provided, item: &Value) -> Result<bool, String> {
        let (program, stop) = (self.obligation.program, self.stop);
        let budget = Budget::new(MAX_STEPS);
        let env = Env {
            names: self.names,
            result: None,
            mode: Mode::Code,
            functions: &program.functions,
            assumed: None,
            runtime: self.runtime.as_deref(),
            host: None,
            depth: 0,
            budget: Some(&budget),
        };
        if !runs(&env, &stop.guards)? || !self.holds(&env, item)? {
            return Ok(false);
        }
        let Body::Expr(until) = &stop.until.body else {
            return Err("an `until` is an expression".to_string());
        };
        let first = env.eval(stop.args[0])?;
        let mut bound = stop.bound(first, item.clone(), |arg| env.eval(arg))?;
        let read = &stop.until.params[stop.until.params.len() - 1].0;
        for _ in 0..MAX_ITEMS {
            let given = Env {
                names: &bound,
                runtime: None,
                host: Some(host),
                ..env
            }
            .eval(stop.call)?;
            if host.unknown.load(Ordering::Relaxed) {
                return Ok(false);
            }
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
            if stops || given == bound[0].1 || host.ended.load(Ordering::Relaxed) {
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
