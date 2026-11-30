//! `accord run`: a checked program's `main`, run by the interpreter with the
//! runtime's functions implemented in Rust.

use std::io::Write;

use crate::interpret::{Host, Value, broken_requires, launch};
use crate::syntax::{Effect, Function, Program, Type, Width};
use crate::{Diagnostic, Outcome, Report, Run, Solvers};

/// How a run ended.
#[derive(Debug)]
pub enum Execution {
    /// Not run: an obligation isn't proved or an example didn't pass. The
    /// report says which.
    NotRun(Report),
    /// `main` gave this exit code.
    Exited(u8),
    /// `main` didn't give an exit code, for this reason.
    Stopped(String),
}

/// A runtime function `accord run` provides: its name, its parameters, its
/// result's type and its effects, which a declaration must match exactly.
struct Provided {
    name: &'static str,
    params: &'static [(&'static str, Type)],
    ret: Type,
    effects: &'static [Effect],
}

const PROVIDED: [Provided; 2] = [
    Provided {
        name: "write_stdout",
        params: &[("text", Type::Text)],
        ret: Type::Bool,
        effects: &[Effect::Stdout],
    },
    Provided {
        name: "write_stderr",
        params: &[("text", Type::Text)],
        ret: Type::Bool,
        effects: &[Effect::Stderr],
    },
];

impl Provided {
    fn matches(&self, function: &Function) -> bool {
        function.ret == self.ret
            && function.effects == self.effects
            && function.params.len() == self.params.len()
            && function
                .params
                .iter()
                .zip(self.params)
                .all(|((name, ty), (want, want_ty))| name == want && ty == want_ty)
    }

    fn declaration(&self) -> String {
        let params = self
            .params
            .iter()
            .map(|(name, ty)| format!("{name}: {}", ty.name()))
            .collect::<Vec<_>>()
            .join(", ");
        let effects = self
            .effects
            .iter()
            .map(|e| e.name())
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "runtime fn {}({params}) -> {} / {{ {effects} }}",
            self.name,
            self.ret.name()
        )
    }
}

/// The real standard output and standard error. Each write reaches its
/// stream before the call returns, so the two interleave in the order the
/// program wrote them.
struct Std;

impl Host for Std {
    fn call(&self, name: &str, args: &[(String, Value)]) -> Result<Value, String> {
        let text = match args {
            [(_, Value::Text(text))] => text.as_bytes(),
            _ => return Err(format!("`{name}` was given the wrong arguments")),
        };
        let written = match name {
            "write_stdout" => {
                let mut out = std::io::stdout().lock();
                out.write_all(text).and_then(|()| out.flush())
            }
            "write_stderr" => {
                let mut err = std::io::stderr().lock();
                err.write_all(text).and_then(|()| err.flush())
            }
            _ => {
                return Err(format!(
                    "`accord run` provides no runtime function `{name}`"
                ));
            }
        };
        Ok(Value::Bool(written.is_ok()))
    }
}

/// Rejects a program `accord run` can't run: one without `fn main(args:
/// List<Text>) -> i32`, or with a runtime declaration the runtime doesn't
/// provide as declared.
fn check_runnable(program: &Program, names: &[String]) -> Result<(), Diagnostic> {
    let reject = |line: usize, file: usize, message: String| {
        Err(Diagnostic::new(line, message).in_file(names.get(file).map_or("", String::as_str)))
    };
    if let Some(declared) = program.runtime_types.first() {
        return reject(
            declared.line,
            declared.file,
            format!("`accord run` provides no runtime type `{}`", declared.name),
        );
    }
    for function in program.functions.iter().filter(|f| f.is_runtime()) {
        match PROVIDED.iter().find(|p| p.name == function.name) {
            None => {
                return reject(
                    function.line,
                    function.file,
                    format!(
                        "`accord run` provides no runtime function `{}`",
                        function.name
                    ),
                );
            }
            Some(provided) if !provided.matches(function) => {
                return reject(
                    function.line,
                    function.file,
                    format!(
                        "`accord run` provides `{}` as `{}`",
                        function.name,
                        provided.declaration()
                    ),
                );
            }
            Some(_) => {}
        }
    }
    let Some(main) = program.functions.iter().find(|f| f.name == "main") else {
        return Err(Diagnostic::new(
            0,
            "no `fn main(args: List<Text>) -> i32` to run",
        ));
    };
    let takes_args =
        matches!(main.params.as_slice(), [(_, Type::List(item))] if **item == Type::Text);
    if !takes_args || main.ret != Type::Int(Width::I32) || main.spec || main.is_runtime() {
        return reject(
            main.line,
            main.file,
            "`accord run` runs `fn main(args: List<Text>) -> i32`, with any effects".to_string(),
        );
    }
    Ok(())
}

/// Checks a program of one or more files, each a file's name and its source,
/// and runs its `main` on `args` when every obligation is proved and every
/// example passes, as `accord build` writes one. The runtime's functions
/// write to the real standard output and standard error.
pub fn run(
    files: &[(String, String)],
    args: &[String],
    solvers: &Solvers,
) -> Result<Execution, Diagnostic> {
    let (program, names) = crate::program_of(files)?;
    check_runnable(&program, &names)?;
    let report = crate::report(&program, None, &names, solvers);
    let proved = report
        .verdicts
        .iter()
        .all(|v| matches!(v.outcome, Outcome::Proved { .. }))
        && report.examples.iter().all(|e| e.run == Run::Passed);
    if !proved {
        return Ok(Execution::NotRun(report));
    }
    // SMT-LIB's strings, and so a `Text`, hold characters up to U+2FFFF.
    for (index, arg) in args.iter().enumerate() {
        if let Some(c) = arg.chars().find(|c| u32::from(*c) > 0x2FFFF) {
            return Ok(Execution::Stopped(format!(
                "argument {} holds U+{:X}, beyond U+2FFFF, the last character a `Text` holds",
                index + 1,
                u32::from(c)
            )));
        }
    }
    let main = program
        .functions
        .iter()
        .find(|f| f.name == "main")
        .expect("checked above");
    let list = Value::list(args.iter().map(|a| Value::Text(a.clone())).collect());
    let given = vec![(main.params[0].0.clone(), list)];
    match broken_requires(main, &given, &program.functions) {
        Ok(None) => {}
        Ok(Some(clause)) => {
            return Ok(Execution::Stopped(format!(
                "the arguments break `{clause}`"
            )));
        }
        Err(reason) => return Ok(Execution::Stopped(reason)),
    }
    Ok(match launch(main, &given, &program.functions, &Std) {
        Ok(Value::Int(code)) => match u8::try_from(code) {
            Ok(code) => Execution::Exited(code),
            Err(_) => Execution::Stopped(format!(
                "`main` gave {code}, which isn't an exit code: those run from 0 to 255"
            )),
        },
        Ok(other) => Execution::Stopped(format!("`main` gave {}", other.source())),
        Err(reason) => Execution::Stopped(reason),
    })
}
