//! The prototype of the tiered machine experiment, in
//! `docs/design/measurements/2026-12-30-tiered-machine-experiment`. Only
//! tests compile it: no command uses it.
//!
//! Tier 1 ([`search`]) runs the machine breadth first and stops at the first
//! run that breaks it. Tier 2 ([`induct`]) proves by k-induction that no run
//! does. Only two solvers' `unsat` proves, and only a run the interpreter
//! repeats refutes.

use std::collections::HashSet;
use std::thread;

use super::{Member, Node, Step, admits, domains, literal, path, replay};
use crate::evidence::callee_view;
use crate::interpret::{self, Value};
use crate::obligation::Polarity;
use crate::obligation::unroll::{Unrolled, argument, choice};
use crate::syntax::{Body, Expr, Program, Role, Type};
use crate::{Inputs, Outcome, Refutation, Solvers, check, identity, syntax};

/// The most calls the search attempts before it leaves the machine to the
/// solvers.
const MAX_ATTEMPTS: usize = 20_000;
/// The most values of a parameter it enumerates; past them it samples.
const MAX_ENUMERATED: usize = 64;
/// The most good states an inductive step assumes.
const MAX_K: usize = 6;

/// A run that breaks the machine, and how. Its last step has no state when
/// the step itself fails.
#[derive(Clone)]
struct Broken {
    steps: Vec<Step>,
    how: String,
}

/// What the search found.
struct Searched {
    broken: Option<Broken>,
    states: usize,
    attempts: usize,
    /// Whether it saw every reachable state. It never proves anything.
    complete: bool,
}

#[derive(Clone)]
enum Verdict {
    Proved { k: usize },
    Refuted(Broken),
    Undecided(String),
    Unsupported(String),
}

fn literals(expr: &Expr, out: &mut Vec<i128>) {
    out.extend(literal(expr));
    for child in expr.children() {
        literals(child, out);
    }
}

/// The integers worth trying for a parameter whose values can't all be: the
/// small ones, and each literal of the machine with its neighbours.
fn samples(members: &[Member]) -> Vec<i128> {
    let mut found = vec![-1, 0, 1, 2];
    for member in members {
        let function = member.function();
        let mut written = Vec::new();
        for clause in &function.clauses {
            literals(&clause.expr, &mut written);
        }
        match &function.body {
            Body::Expr(body) => literals(body, &mut written),
            Body::Decide(rows, _) => {
                for row in rows {
                    row.condition.iter().for_each(|c| literals(c, &mut written));
                    literals(&row.result, &mut written);
                }
            }
            Body::Runtime | Body::Fold(_) => {}
        }
        found.extend(written.into_iter().flat_map(|n| [n - 1, n, n + 1]));
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// The arguments the search tries for a member, and whether they are all
/// there are; `None` when it can't call the member at all.
fn arguments(member: &Member, samples: &[i128]) -> Option<(Vec<Vec<Value>>, bool)> {
    let function = member.function();
    let skip = function.machine.map_or(0, |m| m.state);
    let types = function.params[skip..].iter().map(|(_, ty)| ty);
    let mut every = true;
    let mut combinations = vec![Vec::new()];
    for ((_, domain), ty) in domains(member).zip(types) {
        every &= *ty != Type::Bytes;
        let values = match (domain, ty) {
            (Some(values), _) if values.len() <= MAX_ENUMERATED => values,
            (domain, Type::Int(width)) => {
                every = false;
                let known = |n: &Value| domain.as_ref().is_none_or(|values| values.contains(n));
                samples
                    .iter()
                    .copied()
                    .chain([width.min(), width.max()])
                    .filter(|n| (width.min()..=width.max()).contains(n))
                    .map(Value::Int)
                    .filter(known)
                    .collect()
            }
            _ => return None,
        };
        if combinations.len() * values.len() > MAX_ATTEMPTS {
            return None;
        }
        combinations = combinations
            .iter()
            .flat_map(|prefix: &Vec<Value>| {
                values.iter().map(move |value| {
                    let mut args = prefix.clone();
                    args.push(value.clone());
                    args
                })
            })
            .collect();
    }
    Some((combinations, every))
}

/// How the call `args` of `member` from `state` breaks the machine, when it
/// is allowed and does; or the state it leaves; or nothing when it isn't
/// allowed.
fn call(
    member: &Member,
    state: Option<&[Value]>,
    args: &[Value],
) -> Option<(Option<Vec<Value>>, Option<String>)> {
    if !admits(member, &member.names(state, args)) {
        return None;
    }
    Some(match member.run(state, args, None) {
        Err(why) => (None, Some(why)),
        Ok(next) => {
            let how = match interpret::broken_invariant(member.function(), &next) {
                Ok(how) => how,
                Err(why) => Some(why),
            };
            (Some(next), how)
        }
    })
}

/// Whether the interpreter, from the init again, repeats `broken`.
fn repeats(members: &[Member], broken: &Broken) -> bool {
    let Some((last, before)) = broken.steps.split_last() else {
        return false;
    };
    let member = &members[last.member];
    let state = if before.is_empty() {
        if member.role() != Role::Init {
            return false;
        }
        None
    } else {
        if member.role() != Role::Event {
            return false;
        }
        match replay(members, before) {
            Ok(state) => Some(state),
            Err(_) => return false,
        }
    };
    call(member, state.as_deref(), &last.args)
        .is_some_and(|(next, how)| next == last.state && how.as_ref() == Some(&broken.how))
}

/// Tier 1: the shortest run that breaks the machine among those it tries.
fn search(members: &[Member]) -> Searched {
    let samples = samples(members);
    let tried: Vec<Option<(Vec<Vec<Value>>, bool)>> =
        members.iter().map(|m| arguments(m, &samples)).collect();
    let every = members
        .iter()
        .zip(&tried)
        .all(|(m, t)| m.role() == Role::Observer || t.as_ref().is_some_and(|(_, every)| *every));
    let mut nodes: Vec<Node> = Vec::new();
    let mut seen = HashSet::new();
    let mut attempts = 0;
    let mut at = None;
    loop {
        let role = if at.is_none() {
            Role::Init
        } else {
            Role::Event
        };
        let state = at.map(|at: usize| nodes[at].state.clone());
        for (m, member) in members.iter().enumerate() {
            let (true, Some((instances, _))) = (member.role() == role, &tried[m]) else {
                continue;
            };
            for args in instances {
                attempts += 1;
                if attempts > MAX_ATTEMPTS {
                    return Searched {
                        broken: None,
                        states: nodes.len(),
                        attempts: MAX_ATTEMPTS,
                        complete: false,
                    };
                }
                let Some((next, how)) = call(member, state.as_deref(), args) else {
                    continue;
                };
                if let Some(how) = how {
                    let mut steps = at.map_or_else(Vec::new, |at| path(&nodes, at));
                    steps.push(Step {
                        member: m,
                        args: args.clone(),
                        state: next,
                    });
                    let broken = Broken { steps, how };
                    let broken = repeats(members, &broken).then_some(broken);
                    return Searched {
                        broken,
                        states: nodes.len(),
                        attempts,
                        complete: false,
                    };
                }
                if let Some(next) = next
                    && seen.insert(next.clone())
                {
                    nodes.push(Node {
                        state: next,
                        via: (at, m, args.clone()),
                    });
                }
            }
        }
        // The nodes are also the queue: each is visited in the order found.
        let following = at.map_or(0, |at| at + 1);
        if following == nodes.len() {
            return Searched {
                broken: None,
                states: nodes.len(),
                attempts,
                complete: every,
            };
        }
        at = Some(following);
    }
}

/// The step a solver's `model` takes at `step`.
fn taken(members: &[Member], model: &Inputs, step: usize) -> Result<(usize, Vec<Value>), String> {
    let value = |name: &str| {
        model
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
            .ok_or(format!("no value for `{name}`"))
    };
    let m: usize = value(&choice(step))?
        .parse()
        .map_err(|_| "no such event".to_string())?;
    let member = members.get(m).ok_or("no such event")?;
    let function = member.function();
    let skip = function.machine.map_or(0, |x| x.state);
    let args = function.params[skip..]
        .iter()
        .enumerate()
        .map(|(own, (name, ty))| {
            let raw = value(&argument(step, m, own))?;
            interpret::given(raw, ty, function, &member.unit.program)
                .ok_or(format!("`{raw}` isn't a value of `{name}`"))
        })
        .collect::<Result<_, String>>()?;
    Ok((m, args))
}

/// The run a model of [`Unrolled::base`] gives, if the interpreter repeats
/// it and it breaks the machine.
fn decode(members: &[Member], model: &Inputs) -> Result<Broken, String> {
    let mut steps: Vec<Step> = Vec::new();
    loop {
        let (m, args) = taken(members, model, steps.len())?;
        let state = steps.last().and_then(|step| step.state.clone());
        let (next, how) =
            call(&members[m], state.as_deref(), &args).ok_or("the model's step isn't allowed")?;
        steps.push(Step {
            member: m,
            args,
            state: next,
        });
        if let Some(how) = how {
            let broken = Broken { steps, how };
            return if repeats(members, &broken) {
                Ok(broken)
            } else {
                Err("the run doesn't repeat".to_string())
            };
        }
    }
}

/// Tier 2: k-induction for k from 1. `started` says a run of an init is
/// already known, without which a machine that never starts would prove
/// anything.
fn induct(members: &[Member], started: bool, solvers: &Solvers) -> Verdict {
    induct_with(members, started, solvers, |_k, script| {
        solvers.validates_translation(script)
    })
}

fn induct_with(
    members: &[Member],
    started: bool,
    solvers: &Solvers,
    check_step: impl Fn(usize, &str) -> Result<bool, String> + Sync,
) -> Verdict {
    let functions: Vec<_> = members
        .iter()
        .map(|m| (m.function(), &m.unit.program))
        .collect();
    let unrolled = match Unrolled::new(&functions) {
        Ok(unrolled) => unrolled,
        Err(reason) => return Verdict::Unsupported(reason),
    };
    let starts = || {
        let (script, names) = unrolled.starts();
        let ran = |model: &Inputs| {
            let (m, args) = taken(members, model, 0)?;
            call(&members[m], None, &args)
                .map(|_| ())
                .ok_or("the init isn't allowed".to_string())
        };
        solvers
            .decide(&script, &names, Polarity::Existential, ran)
            .0
    };
    let base = |events: usize| {
        let (script, names) = unrolled.base(events);
        let ran = |model: &Inputs| decode(members, model).map(|_| ());
        solvers.decide(&script, &names, Polarity::Universal, ran).0
    };
    let mut last = String::new();
    for k in 1..=MAX_K {
        let (began, based, stepped) = thread::scope(|scope| {
            let began = (k == 1 && !started).then(|| scope.spawn(starts));
            let stepped = scope.spawn(|| check_step(k, &unrolled.step(k)));
            let based = base(k - 1);
            (
                began.map(|t| t.join().expect("the init query ran")),
                based,
                stepped.join().expect("the step query ran"),
            )
        });
        match based {
            Outcome::Proved { .. } => {}
            Outcome::Refuted {
                evidence: Refutation::Counterexample(model),
            } => {
                return match decode(members, &model) {
                    Ok(broken) => Verdict::Refuted(broken),
                    Err(why) => Verdict::Undecided(why),
                };
            }
            other => {
                return Verdict::Undecided(format!("runs of {} events: {other:?}", k - 1));
            }
        }
        if let Some(began) = began
            && !matches!(began, Outcome::Proved { witness: Some(_) })
        {
            return Verdict::Undecided(format!("no init is known to be allowed: {began:?}"));
        }
        match stepped {
            Ok(true) => return Verdict::Proved { k },
            Ok(false) => last = "both solvers leave good states for a bad one".to_string(),
            Err(why) => return Verdict::Undecided(format!("{k}-step solver error: {why}")),
        }
    }
    Verdict::Undecided(format!("not {MAX_K}-inductive: {last}"))
}

/// Both tiers: the solvers only see a machine the search didn't break.
fn both(members: &[Member], solvers: &Solvers) -> Verdict {
    let searched = search(members);
    match searched.broken {
        Some(broken) => Verdict::Refuted(broken),
        None => induct(members, searched.states > 0, solvers),
    }
}

/// The members of the one machine in `source`, or why it is rejected.
fn with_members<T>(source: &str, run: impl FnOnce(&[Member]) -> T) -> Result<T, String> {
    let mut program: Program = syntax::parse(source).map_err(|d| d.message)?;
    check::check(&mut program, &[]).map_err(|d| d.message)?;
    let machine = program.machines.first().ok_or("no machine")?;
    let view = callee_view(&program, machine);
    let units = identity::members(&view, machine);
    let members: Vec<Member> = units
        .iter()
        .map(|unit| Member {
            unit,
            obligations: &[],
        })
        .collect();
    Ok(run(&members))
}

/// A run in source terms, its fields left out.
fn calls(members: &[Member], broken: &Broken) -> Vec<String> {
    broken
        .steps
        .iter()
        .map(|step| {
            let unit = members[step.member].unit;
            let args: Vec<String> = step
                .args
                .iter()
                .map(|value| unit.source_of(value))
                .collect();
            format!("{}({})", unit.source.name, args.join(", "))
        })
        .collect()
}

#[cfg(test)]
mod tests;
