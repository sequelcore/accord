//! Replaying a solver's model, so no counterexample or witness is taken on
//! the solver's word alone. A replay runs on the model's values, so it gives
//! up after `MAX_STEPS` calls.

use super::eval::{Env, Mode, body, first_row};
use super::stops;
use super::{Budget, MAX_STEPS, Names, Value, admitted, broken_invariant, broken_requires, given};
use crate::Inputs;
use crate::obligation::{Claim, Guard, Obligation, term};
use crate::syntax::{Expr, Function, Keyed, MAX_DEPTH, Program, Range};

/// How a solver's model of an obligation reproduces when the interpreter
/// replays it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Replay {
    /// It does what the solver says when the code runs as written.
    Runs,
    /// It does only when each call takes the value the model gives it: the
    /// model rests on a callee's contract allowing a result its body never
    /// gives.
    Assumed,
}

/// Whether `inputs` do what the solver says of `obligation`, with each call
/// running, or taking the model's value when `assumed` is given, within
/// `budget`.
pub(super) fn reproduces(
    obligation: &Obligation,
    names: &Names,
    assumed: Option<&[(String, Value)]>,
    runtime: Option<&[(String, Value)]>,
    budget: &Budget,
) -> Result<bool, String> {
    let function = obligation.function;
    let env = Env {
        names,
        result: None,
        mode: Mode::Math,
        functions: &obligation.program.functions,
        assumed,
        runtime,
        host: None,
        depth: 0,
        budget: Some(budget),
    };
    Ok(match &obligation.claim {
        Claim::Allowed => true,
        Claim::Invariants => {
            // A step whose arithmetic leaves its type ends in no state; its
            // own obligation reports that.
            let code = Env {
                mode: Mode::Code,
                ..env
            };
            match body(function, &code) {
                Ok(Value::List(next)) => broken_invariant(function, &next)?.is_some(),
                Ok(_) => return Err("a transition ends in a state".to_string()),
                Err(_) => false,
            }
        }
        Claim::Ensures(clause) => {
            let result = body(function, &env)?;
            let with_result = Env {
                mode: Mode::Spec,
                result: Some(&result),
                ..env
            };
            !with_result.boolean(clause)?
        }
        Claim::Covered => first_row(function, &env)?.is_none(),
        Claim::Reaches(index) => first_row(function, &env)? == Some(*index),
        // A `sum` leaves its width when any running total does.
        Claim::InRange {
            expr: Expr::Build(build),
            width,
            guards,
        } => {
            runs(&env, guards)?
                && env
                    .running_totals(build)?
                    .iter()
                    .any(|total| !(width.min()..=width.max()).contains(total))
        }
        Claim::InRange {
            expr,
            width,
            guards,
        } => runs(&env, guards)? && !(width.min()..=width.max()).contains(&env.int(expr)?),
        Claim::Fits {
            expr,
            at_most,
            guards,
        } => {
            runs(&env, guards)?
                && match env.eval(expr)? {
                    Value::Text(text) => text.chars().count() as u64 > *at_most,
                    Value::Map(entries) => entries.len() as u64 > *at_most,
                    Value::Set(values) => values.len() as u64 > *at_most,
                    _ => return Err("a join is a `Text`, an `insert` a map or a set".to_string()),
                }
        }
        Claim::Requires { call, guards } => {
            let runs = runs(&env, guards)?;
            let Some((callee, names)) = arguments(obligation, &env, call)? else {
                return Ok(false);
            };
            runs && broken_requires(callee, &names, &obligation.program.functions)?.is_some()
        }
        Claim::Decreases {
            call,
            measure,
            guards,
        } => {
            let runs = runs(&env, guards)?;
            let Some((_, names)) = arguments(obligation, &env, call)? else {
                return Ok(false);
            };
            let old = env.int(measure)?;
            let new = Env {
                names: &names,
                ..env
            }
            .int(measure)?;
            runs && !(0 <= new && new < old)
        }
        Claim::Depth { measure } => env.int(measure)? >= MAX_DEPTH as i128,
        Claim::InBounds {
            index,
            guards,
            ensures,
        } => {
            let result = if *ensures {
                Some(body(function, &env)?)
            } else {
                None
            };
            let env = Env {
                result: result.as_ref(),
                ..env
            };
            runs(&env, guards)?
                && match index {
                    Expr::Arith(crate::syntax::Arith::Div, _, right, _) => {
                        matches!(env.eval(right)?,Value::Rat(x) if x.zero())
                    }
                    Expr::Rational(name, args, _) if name == "ratio" => env.int(&args[1])? == 0,
                    Expr::Rational(name, args, _) if name == "format_rat" => {
                        !(0..=1000).contains(&env.int(&args[1])?)
                    }
                    Expr::Index(list, at, _) => {
                        let length = env.list(list)?.len() as i128;
                        !(0..length).contains(&env.int(at)?)
                    }
                    Expr::Keyed(Keyed::Get, operands, ..) => match operands.as_slice() {
                        [map, key] => match env.eval(map)? {
                            Value::Map(entries) => {
                                let key = env.eval(key)?;
                                !entries.iter().any(|(k, _)| *k == key)
                            }
                            _ => return Err("a lookup is in a map".to_string()),
                        },
                        _ => false,
                    },
                    Expr::Slice(text, from, to, _) => {
                        let length = env.text(text)?.chars().count() as i128;
                        let from = env.int(from)?;
                        let to = match to {
                            Some(to) => env.int(to)?,
                            None => from + 1,
                        };
                        !(0 <= from && from <= to && to <= length)
                    }
                    _ => false,
                }
        }
    })
}

/// Whether `obligation`'s universal claim fails on `names`, which give a value
/// to every parameter of its function, with each call running within
/// `budget`.
pub(crate) fn fails(
    obligation: &Obligation,
    names: &Names,
    budget: &Budget,
) -> Result<bool, String> {
    reproduces(obligation, names, None, None, budget)
}

/// The function `call` names, with its parameters named by the arguments'
/// values; `None` when it names none.
fn arguments<'a>(
    obligation: &'a Obligation,
    env: &Env,
    call: &Expr,
) -> Result<Option<(&'a Function, Names)>, String> {
    let Expr::Call(name, args, _) = call else {
        return Ok(None);
    };
    let Some(callee) = obligation
        .program
        .functions
        .iter()
        .find(|f| f.name == *name)
    else {
        return Ok(None);
    };
    let names = callee
        .params
        .iter()
        .zip(args)
        .map(|((param, _), (_, arg))| Ok((param.clone(), env.eval(arg)?)))
        .collect::<Result<Names, String>>()?;
    Ok(Some((callee, names)))
}

/// Whether every guard holds, each evaluated whatever the others give.
pub(super) fn runs(env: &Env, guards: &[Guard]) -> Result<bool, String> {
    let mut runs = true;
    for guard in guards {
        runs &= env.guard(guard)?;
    }
    Ok(runs)
}

/// `names` with each quantifier's name bound to the element or index the
/// model gives, outermost first, provided each index is in range.
pub(super) fn bind(
    obligation: &Obligation,
    inputs: &Inputs,
    mut names: Names,
) -> Result<Names, String> {
    for (index, quantified) in &obligation.bound {
        let Some((name, range)) = quantified.binder() else {
            continue;
        };
        let raw = inputs
            .iter()
            .find(|(n, _)| n == index)
            .map(|(_, v)| v.as_str())
            .ok_or(format!("no value for `{index}`"))?;
        let at: usize = raw.parse().map_err(|_| format!("`{raw}` isn't an index"))?;
        let budget = Budget::new(MAX_STEPS);
        let env = Env {
            names: &names,
            result: None,
            mode: Mode::Math,
            functions: &obligation.program.functions,
            assumed: None,
            runtime: None,
            host: None,
            depth: 0,
            budget: Some(&budget),
        };
        let items = env.list(range.list())?;
        let item = items
            .get(at)
            .cloned()
            .ok_or(format!("the model's index {at} is out of range"))?;
        let value = match range {
            Range::Elements(_) => item,
            Range::Indices(_) => Value::Int(at as i128),
        };
        names.push((name.to_string(), value));
    }
    Ok(names)
}

/// The value a solver's model gives each of `calls`, by the call's term.
pub(crate) fn assumed(
    calls: &[(String, &Expr)],
    program: &Program,
    inputs: &Inputs,
) -> Result<Vec<(String, Value)>, String> {
    let mut assumed = Vec::new();
    for (constant, call) in calls {
        let Expr::Call(name, ..) = call else {
            continue;
        };
        let Some(callee) = program.functions.iter().find(|f| f.name == *name) else {
            continue;
        };
        let raw = inputs
            .iter()
            .find(|(n, _)| n == constant)
            .map(|(_, v)| v.as_str())
            .ok_or(format!("no value for `{constant}`"))?;
        let value = given(raw, &callee.ret, callee, program)
            .ok_or(format!("`{raw}` isn't a result of `{name}`"))?;
        assumed.push((term(call), value));
    }
    Ok(assumed)
}

/// The value a solver's model gives each of `obligation`'s calls to the
/// runtime, by the call's term. The runtime may give any value of its type,
/// so they are values the program can meet: with them, the code runs.
pub(super) fn runtime(obligation: &Obligation, inputs: &Inputs) -> Option<Vec<(String, Value)>> {
    let values = assumed(&obligation.calls, obligation.program, inputs).ok()?;
    let provided = |key: &String| {
        obligation.calls.iter().any(|(_, call)| {
            term(call) == *key
                && matches!(call, Expr::Call(name, ..)
                    if obligation.program.functions.iter().any(|f| f.name == *name && f.is_runtime()))
        })
    };
    Some(
        values
            .into_iter()
            .filter(|(key, _)| provided(key))
            .collect(),
    )
}

/// Replays a solver's model of an obligation's script: how the inputs do
/// what the solver says they do (break a universal claim, or satisfy an
/// existential one), or why they don't.
pub(crate) fn replay(obligation: &Obligation, inputs: &Inputs) -> Result<Replay, String> {
    let names = admitted(obligation.function, inputs, obligation.program)?;
    if let Some(stop) = &obligation.stop {
        return stops::replay(obligation, stop, inputs, &names);
    }
    let names = bind(obligation, inputs, names)?;
    let runtime = runtime(obligation, inputs);
    if reproduces(
        obligation,
        &names,
        None,
        runtime.as_deref(),
        &Budget::new(MAX_STEPS),
    )? {
        return Ok(Replay::Runs);
    }
    if obligation.calls.is_empty() {
        return Err("the interpreter disagrees".to_string());
    }
    let assumed = assumed(&obligation.calls, obligation.program, inputs)?;
    if reproduces(
        obligation,
        &names,
        Some(&assumed),
        None,
        &Budget::new(MAX_STEPS),
    )? {
        Ok(Replay::Assumed)
    } else {
        Err("the interpreter disagrees".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::replay;
    use crate::obligation::{Obligation, obligations};
    use crate::{check, syntax};

    fn inputs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(n, v)| ((*n).to_string(), (*v).to_string()))
            .collect()
    }

    /// Replays `model` against the obligation whose clause contains `clause`.
    fn replays(source: &str, clause: &str, model: &[(&str, &str)]) -> Result<(), String> {
        let mut program = syntax::parse(source).expect("parses");
        check::check(&mut program, &[]).expect("checks");
        let all: Vec<Obligation> = obligations(&program);
        let obligation = all
            .iter()
            .find(|o| o.clause.contains(clause))
            .expect("the obligation exists");
        replay(obligation, &inputs(model)).map(|_| ())
    }

    /// A solver's model may be a guess that breaks the script's own
    /// assertions, so replay asks again that a program can hold it.
    #[test]
    fn a_value_no_program_can_hold_is_no_input() {
        let source = "record Slot { day: i32, on: Bytes }
enum Job { Idle, Busy(slot: Slot) }
fn f(n: i32, xs: List<List<i32>>, m: Map<i32, i32>, s: Set<u8>, j: Job) -> Bool
    ensures not result
{ true }";
        let good = [
            ("n", "2147483647"),
            ("xs", "[[1], [-2147483648]]"),
            ("m", "insert(Map.empty, 1, 2)"),
            ("s", "insert(Set.empty, 255)"),
            ("j", "Job.Busy(slot: Slot { day: 1, on: [255] })"),
        ];
        assert_eq!(replays(source, "not result", &good), Ok(()));
        for (name, value) in [
            ("n", "2147483648"),
            ("xs", "[[1], [3000000000]]"),
            ("m", "insert(Map.empty, 3000000000, 2)"),
            ("m", "insert(Map.empty, 1, 3000000000)"),
            ("s", "insert(Set.empty, 256)"),
            ("j", "Job.Busy(slot: Slot { day: 3000000000, on: [] })"),
        ] {
            let mut model = good;
            for entry in &mut model {
                if entry.0 == name {
                    entry.1 = value;
                }
            }
            let refused = replays(source, "not result", &model).expect_err(value);
            assert!(refused.contains("isn't a value of"), "{refused}");
        }
    }

    #[test]
    fn a_callee_gives_only_what_its_type_holds() {
        let source = "fn g(n: i32) -> i32 { n }
fn f(n: i32) -> Bool
    ensures not result
{ g(n: n) > 2147483647 }";
        let model = |value| [("n", "1"), ("c!0", value)];
        let refused = replays(source, "not result", &model("2147483648")).unwrap_err();
        assert!(refused.contains("isn't a result of `g`"), "{refused}");
    }

    #[test]
    fn a_spec_functions_integers_are_mathematical() {
        let source = "spec fn f(m: Map<i32, i32>, k: i32) -> i32 { m[k] }";
        let model = [("m", "Map.empty"), ("k", "2147483648")];
        assert_eq!(replays(source, "m", &model), Ok(()));
    }

    const TABLE: &str = "enum Light { Red, Amber, Green }
fn next(light: Light) -> Light
    ensures result != light
decide {
    | light == Red   => Green
    | light == Green => Amber
}
";

    #[test]
    fn a_counterexample_to_an_ensures_must_break_it() {
        let source = "fn add(a: i32, b: i32) -> i32
    ensures result > a
{
    a + b
}
";
        assert!(replays(source, "ensures", &[("a", "1"), ("b", "0")]).is_ok());
        assert!(replays(source, "ensures", &[("a", "1"), ("b", "5")]).is_err());
    }

    #[test]
    fn a_counterexample_to_coverage_must_reach_no_row() {
        assert!(replays(TABLE, "every input", &[("light", "Light.Amber")]).is_ok());
        assert!(replays(TABLE, "every input", &[("light", "Light.Red")]).is_err());
    }

    #[test]
    fn a_witness_must_reach_its_row_first() {
        assert!(replays(TABLE, "light == Green", &[("light", "Light.Green")]).is_ok());
        assert!(replays(TABLE, "light == Green", &[("light", "Light.Red")]).is_err());
    }

    #[test]
    fn an_overflow_counterexample_must_overflow_where_the_code_runs() {
        let source = "fn step(a: i32) -> i32
{
    if a < 0 { a } else { a + 1 }
}
";
        assert!(replays(source, "stays within", &[("a", "2147483647")]).is_ok());
        assert!(replays(source, "stays within", &[("a", "5")]).is_err());
        // Overflows, but on the branch that doesn't run.
        let guarded = "fn step(a: i32) -> i32
{
    if a > 0 { a } else { a - 1 }
}
";
        assert!(replays(guarded, "stays within", &[("a", "2147483647")]).is_err());
    }

    #[test]
    fn a_model_must_admit_every_requires_and_read_as_a_value() {
        let source = "fn add(a: i32, b: i32) -> i32
    requires a > 0
    ensures result > a
{
    a + b
}
";
        assert!(replays(source, "ensures", &[("a", "-1"), ("b", "0")]).is_err());
        assert!(replays(source, "ensures", &[("a", "x"), ("b", "0")]).is_err());
        assert!(replays(source, "ensures", &[("a", "1")]).is_err());
    }
}
