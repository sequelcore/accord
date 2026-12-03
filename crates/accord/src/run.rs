//! `accord run`: a checked program's `main`, run by the interpreter with the
//! runtime's functions implemented in Rust.

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::sync::Mutex;

use crate::interpret::{Host, Value, broken_requires, launch};
use crate::syntax::{Body, Effect, Function, Program, Type, Width};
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
    params: Vec<(&'static str, Type)>,
    ret: Type,
    effects: &'static [Effect],
}

/// The runtime types `accord run` provides: the chunks of an input, which a
/// `fold` over a machine reads, and its items, which a `fold` that threads a
/// state reads.
const TYPES: [&str; 2] = ["Chunks", "Items"];

/// An enum a runtime function gives, which the program declares: its name,
/// the function, and each variant with its fields.
struct Given {
    name: &'static str,
    by: &'static str,
    variants: Vec<(&'static str, Vec<(&'static str, Type)>)>,
}

/// The enum `open_file` gives.
const OPENED: &str = "Opened";
/// The enum `file_size` gives.
const FILE_SIZE: &str = "FileSize";
/// The enum `environment` gives.
const VARIABLE: &str = "Variable";

fn given() -> [Given; 3] {
    [
        Given {
            name: OPENED,
            by: "open_file",
            variants: vec![
                (
                    "File",
                    vec![("chunks", Type::Runtime(TYPES[0].to_string()))],
                ),
                ("Missing", vec![("message", Type::Text)]),
            ],
        },
        Given {
            name: FILE_SIZE,
            by: "file_size",
            variants: vec![
                ("Regular", vec![("bytes", Type::Int(Width::I64))]),
                ("Other", Vec::new()),
                ("Unknown", Vec::new()),
            ],
        },
        Given {
            name: VARIABLE,
            by: "environment",
            variants: vec![("Set", vec![("value", Type::Text)]), ("Unset", Vec::new())],
        },
    ]
}

fn provided() -> [Provided; 7] {
    [
        Provided {
            name: "items",
            params: vec![
                ("chunks", Type::Runtime(TYPES[0].to_string())),
                ("separator", Type::Int(Width::U8)),
            ],
            ret: Type::Runtime(TYPES[1].to_string()),
            effects: &[],
        },
        Provided {
            name: "write_stdout",
            params: vec![("text", Type::Text)],
            ret: Type::Bool,
            effects: &[Effect::Stdout],
        },
        Provided {
            name: "write_stderr",
            params: vec![("text", Type::Text)],
            ret: Type::Bool,
            effects: &[Effect::Stderr],
        },
        Provided {
            name: "stdin_chunks",
            params: vec![],
            ret: Type::Runtime(TYPES[0].to_string()),
            effects: &[Effect::Stdin],
        },
        Provided {
            name: "open_file",
            params: vec![("path", Type::Text)],
            ret: Type::Enum(OPENED.to_string()),
            effects: &[Effect::Files],
        },
        Provided {
            name: "file_size",
            params: vec![("path", Type::Text)],
            ret: Type::Enum(FILE_SIZE.to_string()),
            effects: &[Effect::Files],
        },
        Provided {
            name: "environment",
            params: vec![("name", Type::Text)],
            ret: Type::Enum(VARIABLE.to_string()),
            effects: &[Effect::Env],
        },
    ]
}

impl Given {
    /// The enum as `accord run` gives it.
    fn declaration(&self) -> String {
        let variants = self
            .variants
            .iter()
            .map(|(variant, fields)| {
                if fields.is_empty() {
                    return (*variant).to_string();
                }
                let fields = fields
                    .iter()
                    .map(|(name, ty)| format!("{name}: {}", ty.name()))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{variant}({fields})")
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!("enum {} {{ {variants} }}", self.name)
    }

    /// Whether the program declares the enum as `accord run` gives it.
    fn matches(&self, declared: &crate::syntax::Enum) -> bool {
        // The TypeScript runtime gives each variant as its default value.
        declared.values.iter().all(Option::is_none)
            && declared.variants.len() == self.variants.len()
            && declared
                .variants
                .iter()
                .zip(&declared.fields)
                .zip(&self.variants)
                .all(|((variant, fields), (want_variant, want_fields))| {
                    variant == want_variant
                        && fields.len() == want_fields.len()
                        && fields.iter().zip(want_fields).all(
                            |((name, ty), (want_name, want_ty))| name == want_name && ty == want_ty,
                        )
                })
    }
}

/// How many bytes a chunk holds at most.
const CHUNK: usize = 64 * 1024;

impl Provided {
    fn matches(&self, function: &Function) -> bool {
        function.ret == self.ret
            && function.effects == self.effects
            && function.params.len() == self.params.len()
            && function
                .params
                .iter()
                .zip(&self.params)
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
/// program wrote them. It also holds the files `open_file` opened, which a
/// `Chunks` names by its index here, and what each `Items` has read.
#[derive(Default)]
struct Std {
    files: Mutex<Vec<File>>,
    items: Mutex<Vec<Splitting>>,
}

/// An input `items` splits: its chunks, the byte that ends each item, the
/// bytes read past the last item given, and whether the input has ended.
struct Splitting {
    chunks: Value,
    separator: u8,
    pending: Vec<u8>,
    ended: bool,
}

/// What an `Items` holds before its index in `Std`.
const ITEMS: &str = "items ";

/// What a `Chunks` of a file holds before the file's index in `Std`.
const FILE: &str = "file ";

fn file_chunks(index: usize) -> String {
    format!("{FILE}{index}")
}

/// Why a file can't be opened or read: for the usual reasons, the words
/// C's `strerror` gives them on every system, as `wc` and the other Unix
/// tools print them; else the operating system's.
fn failure(error: &std::io::Error) -> String {
    match error.kind() {
        ErrorKind::NotFound => "No such file or directory".to_string(),
        ErrorKind::PermissionDenied => "Permission denied".to_string(),
        ErrorKind::IsADirectory => "Is a directory".to_string(),
        _ => as_text(error),
    }
}

/// The next chunk `input` gives, `None` at its end.
fn next_chunk(input: &mut impl Read) -> Result<Option<Vec<u8>>, String> {
    let mut buffer = vec![0; CHUNK];
    loop {
        match input.read(&mut buffer) {
            Ok(0) => return Ok(None),
            Ok(read) => {
                buffer.truncate(read);
                return Ok(Some(buffer));
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(failure(&error)),
        }
    }
}

/// A reason from the operating system as a `Text`, which holds characters
/// up to U+2FFFF.
fn as_text(error: &std::io::Error) -> String {
    error
        .to_string()
        .chars()
        .map(|c| {
            if u32::from(c) > 0x2FFFF {
                '\u{FFFD}'
            } else {
                c
            }
        })
        .collect()
}

impl Host for Std {
    fn chunk(&self, chunks: &Value) -> Result<Option<Vec<u8>>, String> {
        let Value::Runtime(_, which) = chunks else {
            return Err("a `fold` was given something other than `Chunks`".to_string());
        };
        if which == "stdin" {
            return next_chunk(&mut std::io::stdin().lock());
        }
        let mut files = self
            .files
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let index = which
            .strip_prefix(FILE)
            .and_then(|n| n.parse::<usize>().ok());
        match index.and_then(|index| files.get_mut(index)) {
            Some(file) => next_chunk(file),
            None => Err(format!("`accord run` gave no chunks `{which}`")),
        }
    }

    fn item(&self, items: &Value) -> Result<Option<Vec<u8>>, String> {
        let Value::Runtime(_, which) = items else {
            return Err("a `fold` was given something other than `Items`".to_string());
        };
        let mut all = self
            .items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let index = which
            .strip_prefix(ITEMS)
            .and_then(|n| n.parse::<usize>().ok());
        let Some(split) = index.and_then(|index| all.get_mut(index)) else {
            return Err(format!("`accord run` gave no items `{which}`"));
        };
        loop {
            if let Some(end) = split.pending.iter().position(|b| *b == split.separator) {
                let mut item: Vec<u8> = split.pending.drain(..=end).collect();
                item.pop();
                return Ok(Some(item));
            }
            if split.ended {
                return Ok((!split.pending.is_empty()).then(|| std::mem::take(&mut split.pending)));
            }
            match self.chunk(&split.chunks)? {
                Some(bytes) => split.pending.extend(bytes),
                None => split.ended = true,
            }
        }
    }

    fn call(&self, name: &str, args: &[(String, Value)]) -> Result<Value, String> {
        if name == "stdin_chunks" {
            return Ok(Value::Runtime(TYPES[0].to_string(), "stdin".to_string()));
        }
        if name == "items" {
            let [(_, chunks), (_, Value::Int(separator))] = args else {
                return Err("`items` was given the wrong arguments".to_string());
            };
            let separator = u8::try_from(*separator)
                .map_err(|_| "`items` was given a separator that isn't a byte".to_string())?;
            let mut all = self
                .items
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            all.push(Splitting {
                chunks: chunks.clone(),
                separator,
                pending: Vec::new(),
                ended: false,
            });
            return Ok(Value::Runtime(
                TYPES[1].to_string(),
                format!("{ITEMS}{}", all.len() - 1),
            ));
        }
        if name == "open_file" {
            let [(_, Value::Text(path))] = args else {
                return Err("`open_file` was given the wrong arguments".to_string());
            };
            let variant = |name: &str, field: &str, value: Value| {
                Value::Variant(
                    OPENED.to_string(),
                    name.to_string(),
                    vec![(field.to_string(), value)],
                )
            };
            return Ok(match File::open(path) {
                Ok(file) => {
                    let mut files = self
                        .files
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let which = file_chunks(files.len());
                    files.push(file);
                    variant(
                        "File",
                        "chunks",
                        Value::Runtime(TYPES[0].to_string(), which),
                    )
                }
                Err(error) => variant("Missing", "message", Value::Text(failure(&error))),
            });
        }
        if name == "file_size" {
            let [(_, Value::Text(path))] = args else {
                return Err("`file_size` was given the wrong arguments".to_string());
            };
            let size = |variant: &str, fields| {
                Value::Variant(FILE_SIZE.to_string(), variant.to_string(), fields)
            };
            return Ok(match std::fs::metadata(path) {
                Ok(meta) if meta.is_file() => size(
                    "Regular",
                    vec![("bytes".to_string(), Value::Int(i128::from(meta.len())))],
                ),
                Ok(_) => size("Other", Vec::new()),
                Err(_) => size("Unknown", Vec::new()),
            });
        }
        if name == "environment" {
            let [(_, Value::Text(variable))] = args else {
                return Err("`environment` was given the wrong arguments".to_string());
            };
            let unset = Value::Variant(VARIABLE.to_string(), "Unset".to_string(), Vec::new());
            // No variable can have such a name, and `var_os` may panic on one.
            if variable.is_empty() || variable.contains(['=', '\0']) {
                return Ok(unset);
            }
            return Ok(match std::env::var_os(variable) {
                Some(value) => Value::Variant(
                    VARIABLE.to_string(),
                    "Set".to_string(),
                    vec![(
                        "value".to_string(),
                        Value::Text(value.to_string_lossy().into_owned()),
                    )],
                ),
                None => unset,
            });
        }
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
    check_provided(program, names, "accord run")?;
    let reject = |line: usize, file: usize, message: String| {
        Err(Diagnostic::new(line, message).in_file(names.get(file).map_or("", String::as_str)))
    };
    let Some(main) = program.functions.iter().find(|f| f.name == "main") else {
        return Err(Diagnostic::new(
            0,
            "no `fn main(args: List<Text>) -> i32` to run",
        ));
    };
    if !is_main(main) {
        return reject(
            main.line,
            main.file,
            "`accord run` runs `fn main(args: List<Text>) -> i32`, with any effects".to_string(),
        );
    }
    Ok(())
}

/// Whether `function` is a program's entry point as `accord run` runs it:
/// `fn main(args: List<Text>) -> i32`, with any effects.
pub(crate) fn is_main(function: &Function) -> bool {
    let takes_args =
        matches!(function.params.as_slice(), [(_, Type::List(item))] if **item == Type::Text);
    function.name == "main"
        && takes_args
        && function.ret == Type::Int(Width::I32)
        && !function.spec
        && !function.is_runtime()
}

/// Rejects a runtime declaration that the runtime `command` gives doesn't
/// provide as declared. `accord run`'s runtime, in Rust, and the one
/// `accord build` writes, in TypeScript, provide the same declarations.
pub(crate) fn check_provided(
    program: &Program,
    names: &[String],
    command: &str,
) -> Result<(), Diagnostic> {
    let reject = |line: usize, file: usize, message: String| {
        Err(Diagnostic::new(line, message).in_file(names.get(file).map_or("", String::as_str)))
    };
    if let Some(declared) = program
        .runtime_types
        .iter()
        .find(|t| !TYPES.contains(&t.name.as_str()))
    {
        return reject(
            declared.line,
            declared.file,
            format!("`{command}` provides no runtime type `{}`", declared.name),
        );
    }
    let provided = provided();
    // A `fold`'s traversal is the runtime's too, but the program declares
    // none: only its machine.
    let declared = program
        .functions
        .iter()
        .filter(|f| matches!(f.body, Body::Runtime));
    for function in declared {
        match provided.iter().find(|p| p.name == function.name) {
            None => {
                return reject(
                    function.line,
                    function.file,
                    format!(
                        "`{command}` provides no runtime function `{}`",
                        function.name
                    ),
                );
            }
            Some(provided) if !provided.matches(function) => {
                return reject(
                    function.line,
                    function.file,
                    format!(
                        "`{command}` provides `{}` as `{}`",
                        function.name,
                        provided.declaration()
                    ),
                );
            }
            Some(_) => {}
        }
    }
    // The result of `open_file`, `file_size` or `environment` is an enum the program
    // declares, so it must be the one the runtime gives.
    for given in given() {
        let calls = program.functions.iter().any(|f| f.name == given.by);
        let declared = program.enums.iter().find(|e| e.name == given.name);
        if let (true, Some(declared)) = (calls, declared)
            && !given.matches(declared)
        {
            return reject(
                declared.line,
                declared.file,
                format!(
                    "`{command}` provides `{}`'s result as `{}`",
                    given.by,
                    given.declaration()
                ),
            );
        }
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
    Ok(
        match launch(main, &given, &program.functions, &Std::default()) {
            Ok(Value::Int(code)) => match u8::try_from(code) {
                Ok(code) => Execution::Exited(code),
                Err(_) => Execution::Stopped(format!(
                    "`main` gave {code}, which isn't an exit code: those run from 0 to 255"
                )),
            },
            Ok(other) => Execution::Stopped(format!("`main` gave {}", other.source())),
            Err(reason) => Execution::Stopped(reason),
        },
    )
}

#[cfg(test)]
mod tests {
    use std::io::{Error, ErrorKind};

    use super::failure;

    #[test]
    fn the_usual_failures_are_given_as_strerror_words_them_on_every_system() {
        for (kind, words) in [
            (ErrorKind::NotFound, "No such file or directory"),
            (ErrorKind::PermissionDenied, "Permission denied"),
            (ErrorKind::IsADirectory, "Is a directory"),
        ] {
            assert_eq!(failure(&Error::from(kind)), words);
        }
    }
}
