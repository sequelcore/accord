//! Running a machine: an init or an event in code, the invariants of a state,
//! and an example's run.

use std::sync::Arc;

use super::eval::{Env, Mode};
use super::{Budget, Host, Names, Value, broken, broken_requires, execute};
use crate::syntax::{
    ClauseKind, ENDED, Expr, Feed, Function, INTERRUPTED, Machine, MachineExample, fed,
};

/// The state `member` ends in, as the value of each field in order, when run
/// in code on `names`: its own parameters, and for an event the state. With
/// a `budget`, its calls must fit in it.
pub(crate) fn transition(
    member: &Function,
    names: &Names,
    functions: &[Function],
    budget: Option<&Budget>,
) -> Result<Vec<Value>, String> {
    match execute(member, names, functions, budget)? {
        Value::List(state) => Ok(Arc::unwrap_or_clone(state)),
        _ => Err("a transition ends in a state".to_string()),
    }
}

/// The fields of `member`'s machine, each with its value in `state`.
pub(crate) fn fields(member: &Function, state: &[Value]) -> Names {
    let count = member.machine.map_or(0, |m| m.state);
    member.params[..count]
        .iter()
        .map(|(name, _)| name.clone())
        .zip(state.iter().cloned())
        .collect()
}

/// The first invariant, or helper invariant, that `state` breaks, as written.
pub(crate) fn broken_invariant(
    member: &Function,
    state: &[Value],
) -> Result<Option<String>, String> {
    // A machine's clauses call no function.
    broken(member, &fields(member, state), ClauseKind::Invariant, &[])
}

/// Runs a `fold`'s traversal on `names`, the init's arguments and then the
/// chunks: the init, then the event on each chunk `host` gives, each in
/// code, until the input ends or a read fails. A chunk the event's
/// `requires` doesn't admit stops the run, as the check at a boundary does;
/// `written` is the `fold` as written.
pub(super) fn traverse(
    traversal: &Feed,
    names: &Names,
    functions: &[Function],
    host: &dyn Host,
    written: &str,
) -> Result<Value, String> {
    let machine = &traversal.machine;
    let functions = machine.functions(functions);
    let member = |pool: &[Function], name: &str| {
        pool.iter()
            .find(|f| f.name == name)
            .cloned()
            .ok_or(format!("`{name}` isn't a member of `{}`", machine.name))
    };
    let (init, event) = (
        member(&machine.inits, &traversal.init)?,
        member(&machine.events, &traversal.event)?,
    );
    let Some(((_, chunks), given)) = names.split_last() else {
        return Err("a `fold` reads chunks".to_string());
    };
    let Some((chunk, _)) = event.params.get(machine.state.len()) else {
        return Err(format!("`{}` takes no chunk", event.name));
    };
    let at = |why: String| format!("`{written}`: {why}");
    let mut state = transition(&init, &given.to_vec(), &functions, None).map_err(at)?;
    let give = |variant: &str, state: &[Value], mut fields: Names| {
        let record = Value::Record(machine.name.clone(), fields_of(machine, state));
        fields.insert(0, ("state".to_string(), record));
        Value::Variant(fed(&machine.name), variant.to_string(), fields)
    };
    let mut read = 0usize;
    loop {
        match host.chunk(chunks) {
            Ok(Some(bytes)) => {
                read += 1;
                let mut names = fields(&event, &state);
                let bytes = bytes.into_iter().map(|b| Value::Int(b.into())).collect();
                names.push((chunk.clone(), Value::list(bytes)));
                if let Some(clause) = broken_requires(&event, &names, &functions)? {
                    return Err(at(format!(
                        "chunk {read} breaks `{clause}` of `{}`",
                        event.name
                    )));
                }
                state = transition(&event, &names, &functions, None).map_err(at)?;
            }
            Ok(None) => return Ok(give(ENDED, &state, Vec::new())),
            Err(message) => {
                return Ok(give(
                    INTERRUPTED,
                    &state,
                    vec![("message".to_string(), Value::Text(message))],
                ));
            }
        }
    }
}

/// The machine's fields, each with its value in `state`.
fn fields_of(machine: &Machine, state: &[Value]) -> Names {
    machine
        .state
        .iter()
        .map(|(field, _)| field.clone())
        .zip(state.iter().cloned())
        .collect()
}

/// Runs an example: its init, then its events, each in code, then whether the
/// condition it gives holds of the state it ends in.
pub(crate) fn run(
    example: &MachineExample,
    machine: &Machine,
    functions: &[Function],
) -> Result<(), String> {
    let constants = Env::plain(&[], None, Mode::Code);
    let mut state: Option<Vec<Value>> = None;
    for (index, step) in example.steps.iter().enumerate() {
        let Expr::Call(name, args, site) = step else {
            return Err("a step is a call".to_string());
        };
        let pool = if index == 0 {
            &machine.inits
        } else {
            &machine.events
        };
        let member = pool
            .iter()
            .find(|f| f.name == *name)
            .ok_or(format!("`{name}` isn't a step of `{}`", machine.name))?;
        let mut names = match &state {
            Some(state) => fields(member, state),
            None => Vec::new(),
        };
        for (label, arg) in args {
            names.push((label.clone().unwrap_or_default(), constants.eval(arg)?));
        }
        state = Some(
            transition(member, &names, functions, None)
                .map_err(|why| format!("`{}`: {why}", site.text))?,
        );
    }
    let state = state.ok_or("the example runs nothing")?;
    let names: Names = machine
        .state
        .iter()
        .map(|(field, _)| field.clone())
        .zip(state)
        .collect();
    if Env::plain(&names, None, Mode::Math).boolean(&example.gives)? {
        Ok(())
    } else {
        let after: Vec<String> = names
            .iter()
            .map(|(field, value)| format!("{field} = {}", value.source()))
            .collect();
        Err(format!(
            "it doesn't hold after the run: {}",
            after.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use crate::interpret::{Host, Value, launch};
    use crate::{check, syntax};

    /// A runtime whose input gives `reads`, in order, then ends; it counts
    /// how many times the program asks for the input.
    struct Input {
        reads: Mutex<Vec<Result<Vec<u8>, String>>>,
        opened: Mutex<usize>,
    }

    impl Host for Input {
        fn call(&self, name: &str, _: &[(String, Value)]) -> Result<Value, String> {
            assert_eq!(name, "stdin_chunks");
            *self.opened.lock().expect("unpoisoned") += 1;
            Ok(Value::Runtime("Chunks".to_string(), "stdin".to_string()))
        }

        fn chunk(&self, _: &Value) -> Result<Option<Vec<u8>>, String> {
            let mut reads = self.reads.lock().expect("unpoisoned");
            if reads.is_empty() {
                return Ok(None);
            }
            reads.remove(0).map(Some)
        }
    }

    const COUNT: &str = "runtime type Chunks
runtime fn stdin_chunks() -> Chunks / { stdin }

machine Counter {
    state {
        lines: i64,
        bytes: i64,
    }

    init start() {
        next { lines: 0, bytes: 0 }
    }

    event take(chunk: Bytes)
        requires bytes + length(chunk) <= 3
    {
        next {
            lines: lines + (count k in indices(chunk): chunk[k] == 10),
            bytes: bytes + length(chunk),
        }
    }

    invariant within: 0 <= lines and lines <= bytes and bytes <= 3
}

fn main(args: List<Text>) -> i64 / { stdin }
{
    match fold chunk in stdin_chunks() from Counter.start(): take(chunk: chunk) {
        | Ended(counts)                         => counts.lines * 10 + counts.bytes
        | Interrupted(state: counts, message: m) => 0 - (counts.lines * 10 + counts.bytes)
    }
}
";

    /// `main`'s value on `reads`, and how many times it asked for the input.
    fn run(reads: Vec<Result<Vec<u8>, String>>) -> (Result<Value, String>, usize) {
        run_source(COUNT, reads)
    }

    fn run_source(
        source: &str,
        reads: Vec<Result<Vec<u8>, String>>,
    ) -> (Result<Value, String>, usize) {
        let mut program = syntax::parse(source).expect("parses");
        check::check(&mut program, &[]).expect("checks");
        let main = program
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("declared");
        let input = Input {
            reads: Mutex::new(reads),
            opened: Mutex::new(0),
        };
        let args = vec![("args".to_string(), Value::list(Vec::new()))];
        let value = launch(main, &args, &program.functions, None, &input);
        let opened = *input.opened.lock().expect("unpoisoned");
        (value, opened)
    }

    #[test]
    fn a_fold_applies_the_event_to_each_chunk_until_the_input_ends() {
        let (value, opened) = run(vec![Ok(b"a\n".to_vec()), Ok(b"b".to_vec())]);
        assert_eq!(value, Ok(Value::Int(13)));
        assert_eq!(opened, 1, "a `match` reads the input once");
    }

    #[test]
    fn a_failed_read_gives_the_state_after_the_last_chunk() {
        let (value, _) = run(vec![Ok(b"\n".to_vec()), Err("disk".to_string())]);
        assert_eq!(value, Ok(Value::Int(-11)));
    }

    #[test]
    fn an_interrupted_fold_can_retry_through_an_alias() {
        let (counter, _) = COUNT.split_once("fn main(").unwrap();
        let main = r#"
fn main(args: List<Text>) -> i64 / { stdin } {
    let input = stdin_chunks()
    let alias = input
    match fold chunk in input from Counter.start(): take(chunk: chunk) {
        | Ended(s) => 0
        | Interrupted(state: before, message: why) => {
            match fold chunk in alias from Counter.start(): take(chunk: chunk) {
                | Ended(after) => if why == "disk" and before.lines == 1 and before.bytes == 1 { after.bytes } else { 0 }
                | Interrupted(state: s, message: _) => 0
            }
        }
    }
}
"#;
        let reads = vec![
            Ok(b"\n".to_vec()),
            Err("disk".to_string()),
            Ok(b"ab".to_vec()),
        ];
        assert_eq!(
            run_source(&format!("{counter}{main}"), reads),
            (Ok(Value::Int(2)), 1)
        );
    }

    #[test]
    fn a_chunk_the_event_refuses_stops_the_run() {
        let (value, _) = run(vec![Ok(b"ab".to_vec()), Ok(b"cd".to_vec())]);
        let reason = value.expect_err("the second chunk breaks `take`'s `requires`");
        assert!(
            reason.ends_with("chunk 2 breaks `requires bytes + length(chunk) <= 3` of `take`"),
            "{reason}"
        );
    }
}
