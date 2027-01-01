//! The interpreter: it runs `example`s, and replays each model a solver gives
//! so no counterexample or witness is taken on the solver's word alone.
//!
//! It evaluates in one of two modes. Code that runs is evaluated with each
//! arithmetic result checked against its width; specifications, and the
//! solvers' scripts, use mathematical integers.
//!
//! A call runs the callee's body, after checking its `requires`. A solver's
//! model of a caller is replayed twice when it doesn't reproduce as run:
//! once more with each call taking the value the model gives it, which tells
//! a counterexample to the code from one that rests on a callee's contract
//! being weaker than its body.

mod enumerate;
mod eval;
mod machine;
mod providers;
mod replay;
mod stops;
mod value;

pub(crate) use enumerate::{Enumeration, enumerate, has_admitted_input};
pub(crate) use eval::{Budget, MAX_STEPS};
use eval::{Env, Mode, body};
#[cfg(test)]
pub(crate) use eval::{too_deep, too_long};
pub(crate) use machine::{broken_invariant, fields, run as run_machine, transition};
pub(crate) use providers::{Provided, Providers};
pub(crate) use replay::{Replay, assumed, fails, replay};
#[cfg(test)]
pub(crate) use value::insert;
pub(crate) use value::{Value, read};

use crate::Inputs;
use crate::syntax::{ClauseKind, Example, Function, Program, Role, Type};

/// The first clause of `kind` that doesn't hold, as written. A clause may
/// call the spec functions among `functions`.
pub(crate) fn broken(
    function: &Function,
    names: &[(String, Value)],
    kind: ClauseKind,
    functions: &[Function],
) -> Result<Option<String>, String> {
    first_broken(function, names, None, kind, functions)
}

/// The first `ensures` of `function` that `result`, its value on `names`,
/// doesn't meet, as written.
#[cfg(test)]
pub(crate) fn broken_ensures(
    function: &Function,
    names: &[(String, Value)],
    result: &Value,
    functions: &[Function],
) -> Result<Option<String>, String> {
    first_broken_within(
        function,
        names,
        Some(result),
        ClauseKind::Ensures,
        functions,
        Some(&Budget::new(MAX_STEPS)),
    )
}

fn first_broken(
    function: &Function,
    names: &[(String, Value)],
    result: Option<&Value>,
    kind: ClauseKind,
    functions: &[Function],
) -> Result<Option<String>, String> {
    first_broken_within(function, names, result, kind, functions, None)
}

fn first_broken_within(
    function: &Function,
    names: &[(String, Value)],
    result: Option<&Value>,
    kind: ClauseKind,
    functions: &[Function],
    budget: Option<&Budget>,
) -> Result<Option<String>, String> {
    let env = Env {
        budget,
        ..Env::contract(names, result, functions)
    };
    for clause in function.clauses.iter().filter(|c| c.kind == kind) {
        if !env.boolean(&clause.expr)? {
            return Ok(Some(clause.text.clone()));
        }
    }
    Ok(None)
}

/// The first `requires` that doesn't hold, as written.
pub(crate) fn broken_requires(
    function: &Function,
    names: &[(String, Value)],
    functions: &[Function],
) -> Result<Option<String>, String> {
    broken(function, names, ClauseKind::Requires, functions)
}

/// Runs `function` in code on `names`: its value, provided its `requires`
/// hold, nothing overflows and, with a `budget`, the calls fit in it.
pub(crate) fn execute(
    function: &Function,
    names: &[(String, Value)],
    functions: &[Function],
    budget: Option<&Budget>,
) -> Result<Value, String> {
    if let Some(clause) = broken_requires(function, names, functions)? {
        return Err(format!("the call breaks `{clause}`"));
    }
    let env = Env {
        names,
        result: None,
        mode: Mode::Code,
        functions,
        assumed: None,
        runtime: None,
        host: None,
        depth: 0,
        budget,
    };
    body(function, &env)
}

/// What `accord run` provides: the runtime's functions, run for real.
pub(crate) trait Host: Sync {
    /// The value runtime function `name` gives for `args`, its parameters
    /// with their values, or why it gives none.
    fn call(&self, name: &str, args: &[(String, Value)]) -> Result<Value, String>;

    /// The next chunk of `chunks`, a runtime type's value; `None` once its
    /// input has ended, or why reading it failed.
    fn chunk(&self, chunks: &Value) -> Result<Option<Vec<u8>>, String>;

    /// The next item of `items`, a runtime type's value, as its bytes;
    /// `None` once its input has ended, or why reading it failed.
    fn item(&self, items: &Value) -> Result<Option<Vec<u8>>, String> {
        Err(format!("no items `{}` to read", items.source()))
    }

    /// Where the files opened from now on start: a call of a function that
    /// may open files takes it when it starts, and gives it to
    /// [`Host::release`] when it returns.
    fn mark(&self) -> usize {
        0
    }

    /// Closes every file opened since `mark` that is still open. Nothing
    /// can read one of them any more: no function gives an input back.
    fn release(&self, _mark: usize) {}

    /// Whether a parameter of `function` can hold an open input, so that
    /// calling itself in tail position may carry the files it opened on.
    fn carries(&self, _function: &str) -> bool {
        true
    }

    /// What runs in place of `operation`, a capability's, or none when
    /// nothing is bound to it.
    fn provided(&self, _operation: &str) -> Option<Provided<'_>> {
        None
    }
}

/// Runs `function` in code on `names`, with `host` giving each runtime
/// call its value and, with a `budget`, the calls fitting in it. Its
/// `requires` is the caller's to check.
pub(crate) fn launch(
    function: &Function,
    names: &[(String, Value)],
    functions: &[Function],
    budget: Option<&Budget>,
    host: &dyn Host,
) -> Result<Value, String> {
    let env = Env {
        names,
        result: None,
        mode: Mode::Code,
        functions,
        assumed: None,
        runtime: None,
        host: Some(host),
        depth: 0,
        budget,
    };
    body(function, &env)
}

/// Runs an example with the providers it binds: `Ok` when the call gives the
/// expected result, otherwise why it doesn't. `functions` are those its
/// function may call, the providers' operations among them.
pub(crate) fn run(
    example: &Example,
    function: &Function,
    functions: &[Function],
) -> Result<(), String> {
    let constants = Env::plain(&[], None, Mode::Code);
    let names = example
        .args
        .iter()
        .map(|(label, expr)| Ok((label.clone().unwrap_or_default(), constants.eval(expr)?)))
        .collect::<Result<Vec<_>, String>>()?;
    let got = match &example.with {
        None => execute(function, &names, functions, None)?,
        Some(with) => {
            if let Some(clause) = broken_requires(function, &names, functions)? {
                return Err(format!("the call breaks `{clause}`"));
            }
            let providers = Providers::new(&with.bindings, functions, None)?;
            launch(function, &names, functions, None, &providers)?
        }
    };
    let want = constants.eval(&example.expected)?;
    if got == want {
        Ok(())
    } else {
        Err(format!("it gives {}, not {}", got.source(), want.source()))
    }
}

/// A solver's values for `function`'s parameters, read as values, provided
/// `program` can hold each and every `requires` holds of them; a clause may
/// call `program`'s spec functions.
pub(crate) fn admitted(
    function: &Function,
    inputs: &Inputs,
    program: &Program,
) -> Result<Names, String> {
    let functions = &program.functions;
    let names = function
        .params
        .iter()
        .map(|(name, ty)| {
            let raw = inputs
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.as_str())
                .ok_or(format!("no value for `{name}`"))?;
            given(raw, ty, function, program)
                .map(|value| (name.clone(), value))
                .ok_or(format!("`{raw}` isn't a value of `{name}`'s type"))
        })
        .collect::<Result<Vec<_>, String>>()?;
    admits(function, &names, functions)?;
    Ok(names)
}

/// Whether `function`'s contract admits `names` within `budget`, or the
/// clause they break.
pub(crate) fn admits_within(
    function: &Function,
    names: &Names,
    functions: &[Function],
    budget: Option<&Budget>,
) -> Result<(), String> {
    if let Some(clause) = first_broken_within(
        function,
        names,
        None,
        ClauseKind::Requires,
        functions,
        budget,
    )? {
        return Err(format!("it breaks `{clause}`"));
    }
    // A machine's event or observer reads a state that meets its invariants.
    if function.machine.is_some_and(|m| m.role != Role::Init)
        && let Some(clause) = first_broken_within(
            function,
            names,
            None,
            ClauseKind::Invariant,
            functions,
            budget,
        )?
    {
        return Err(format!("it breaks `{clause}`"));
    }
    Ok(())
}

/// Whether `function`'s contract admits `names`, or the clause they break.
pub(crate) fn admits(
    function: &Function,
    names: &Names,
    functions: &[Function],
) -> Result<(), String> {
    admits_within(function, names, functions, None)
}

/// A solver's value for a parameter or the result of `function`, of type
/// `ty`, where `program` can hold it. A solver that gives up may still print
/// a model, and that model may break the script's own assertions, so what
/// they say of a value is asked again here. A spec function's integers are
/// mathematical, so any will do.
pub(crate) fn given(raw: &str, ty: &Type, function: &Function, program: &Program) -> Option<Value> {
    read(raw, ty).filter(|value| function.spec || value.fits(ty, program))
}

/// Parameter names with their values.
pub(crate) type Names = Vec<(String, Value)>;

/// `function`'s result for `names`, with mathematical integers; it may call
/// `functions`. With `assumed`, each call takes the value given for it
/// instead of running, where its callee's contract admits that value. The
/// names come from a solver and the function may be a mutant, so the run
/// gives up after `MAX_STEPS` calls.
pub(crate) fn result(
    function: &Function,
    names: &Names,
    functions: &[Function],
    assumed: Option<&[(String, Value)]>,
) -> Result<Value, String> {
    let budget = Budget::new(MAX_STEPS);
    let env = Env {
        names,
        result: None,
        mode: Mode::Math,
        functions,
        assumed,
        runtime: None,
        host: None,
        depth: 0,
        budget: Some(&budget),
    };
    body(function, &env)
}

/// Whether some `open when` of `function` covers `names`.
pub(crate) fn covered(
    function: &Function,
    names: &Names,
    functions: &[Function],
) -> Result<bool, String> {
    let env = Env::contract(names, None, functions);
    for clause in function
        .clauses
        .iter()
        .filter(|c| c.kind == ClauseKind::Open)
    {
        if env.boolean(&clause.expr)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether every `ensures` of `contract` holds of `result` for `names`.
pub(crate) fn meets(
    contract: &Function,
    names: &Names,
    result: &Value,
    functions: &[Function],
) -> Result<bool, String> {
    let env = Env::contract(names, Some(result), functions);
    for clause in contract
        .clauses
        .iter()
        .filter(|c| c.kind == ClauseKind::Ensures)
    {
        if !env.boolean(&clause.expr)? {
            return Ok(false);
        }
    }
    Ok(true)
}
