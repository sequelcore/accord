//! `accord run`: a checked program's `main`, run by the interpreter with the
//! runtime's functions implemented in Rust; and `accord serve`: its
//! `handle`, run on the body of each request.

use std::fs::File;
use std::sync::Mutex;

use accord_runtime::db::{self, Database, DatabaseError};
use accord_runtime::net::{self, Handled, Options, Reply, Request};
use accord_runtime::{OpenFile, Splitting};

use crate::check::holds_handle;
use crate::evidence::CheckedProgram;
use crate::interpret::{Host, Providers, Value, broken_requires, launch};
use crate::syntax::{Body, ClauseKind, Effect, Function, Program, Type, Width};
use crate::{Diagnostic, Report, Solvers, Sources};

mod os;
#[cfg(test)]
mod substitution;

/// How a run ended.
#[derive(Debug)]
pub enum Execution {
    /// Not run: an obligation isn't proved or an example didn't pass. The
    /// report says which.
    NotRun(Report),
    /// `main` gave this exit code; 0 once a server ended as it should.
    Exited(u8),
    /// `main` or `handle` didn't give its result, or the server couldn't
    /// serve on, for this reason.
    Stopped(String),
    /// Not run: the options don't fit the program, for this reason.
    Misused(String),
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
/// `fold` over a machine or a state reads, and its items, which a `fold` that
/// threads a state reads; and open databases.
const TYPES: [&str; 3] = ["Chunks", "Items", "Database"];

/// An enum runtime functions give or take, which the program declares: its
/// name, the functions, and each variant with its fields.
struct Given {
    name: &'static str,
    by: &'static [&'static str],
    variants: Vec<(&'static str, Vec<(&'static str, Type)>)>,
}

/// The enum `open_file` gives.
const OPENED: &str = "Opened";
/// The enum `file_size` gives.
const FILE_SIZE: &str = "FileSize";
/// The enum `environment` gives.
const VARIABLE: &str = "Variable";
/// The value a [`STATEMENT`] is given and `select` reads.
const CELL: &str = "Cell";
/// The record `apply` and `select` take.
const STATEMENT: &str = "Statement";
/// Why an operation on a database failed.
const DATABASE_ERROR: &str = "DatabaseError";
/// The enum `open_database` gives.
const OPENED_DATABASE: &str = "OpenedDatabase";
/// The enum `apply` gives.
const APPLIED: &str = "Applied";
/// The enum `select` gives.
const SELECTED: &str = "Selected";

/// The fields of the record [`STATEMENT`].
fn statement() -> [(&'static str, Type); 2] {
    [
        ("sql", Type::Text),
        ("params", Type::List(Box::new(Type::Enum(CELL.into())))),
    ]
}

fn given() -> [Given; 14] {
    let error = || vec![("error", Type::Enum(DATABASE_ERROR.into()))];
    [
        Given {
            name: "WriteResult",
            by: &["write_file", "write_stdout_bytes"],
            variants: vec![
                ("Written", vec![]),
                ("WriteFailed", vec![("message", Type::Text)]),
            ],
        },
        Given {
            name: "Made",
            by: &["make_dir"],
            variants: vec![("Created", vec![]), ("CreateFailed", vec![])],
        },
        Given {
            name: "Removed",
            by: &["remove_dir"],
            variants: vec![("Deleted", vec![]), ("DeleteFailed", vec![])],
        },
        Given {
            name: "Temporary",
            by: &["temp_dir"],
            variants: vec![
                ("Ready", vec![("path", Type::Text)]),
                ("TempFailed", vec![]),
            ],
        },
        Given {
            name: "Listing",
            by: &["list_dir"],
            variants: vec![
                ("Entries", vec![("names", Type::List(Box::new(Type::Text)))]),
                ("Missing", vec![]),
                ("ListFailed", vec![]),
            ],
        },
        Given {
            name: "ProcessResult",
            by: &["run_process"],
            variants: vec![
                (
                    "Exited",
                    vec![
                        ("code", Type::Int(Width::I64)),
                        ("output", Type::Text),
                        ("errors", Type::Text),
                    ],
                ),
                ("LaunchFailed", vec![]),
                ("TimedOut", vec![]),
                ("DecodeFailed", vec![]),
                ("CaptureFailed", vec![]),
            ],
        },
        Given {
            name: OPENED,
            by: &["open_file"],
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
            by: &["file_size"],
            variants: vec![
                ("Regular", vec![("bytes", Type::Int(Width::I64))]),
                ("Other", Vec::new()),
                ("Unknown", Vec::new()),
            ],
        },
        Given {
            name: VARIABLE,
            by: &["environment"],
            variants: vec![("Set", vec![("value", Type::Text)]), ("Unset", Vec::new())],
        },
        Given {
            name: CELL,
            by: &["apply", "select"],
            variants: vec![
                ("Null", vec![]),
                ("Integer", vec![("value", Type::Int(Width::I64))]),
                ("Words", vec![("value", Type::Text)]),
                ("Blob", vec![("value", Type::Bytes)]),
            ],
        },
        Given {
            name: DATABASE_ERROR,
            by: &["open_database", "apply", "select"],
            // Native code reads each by its place.
            variants: [
                DatabaseError::Duplicate,
                DatabaseError::Constraint,
                DatabaseError::Busy,
                DatabaseError::Unavailable,
                DatabaseError::Corrupt,
                DatabaseError::Full,
                DatabaseError::Mismatch,
                DatabaseError::Failed,
            ]
            .map(|error| (error.name(), vec![]))
            .into(),
        },
        Given {
            name: OPENED_DATABASE,
            by: &["open_database"],
            variants: vec![
                (
                    "Connected",
                    vec![("db", Type::Runtime(TYPES[2].to_string()))],
                ),
                ("NotOpened", error()),
            ],
        },
        Given {
            name: APPLIED,
            by: &["apply"],
            variants: vec![
                ("Committed", vec![("changes", Type::Int(Width::I64))]),
                ("RolledBack", error()),
            ],
        },
        Given {
            name: SELECTED,
            by: &["select"],
            variants: vec![
                (
                    "Rows",
                    vec![(
                        "rows",
                        Type::List(Box::new(Type::List(Box::new(Type::Enum(CELL.into()))))),
                    )],
                ),
                ("TooMany", vec![]),
                ("QueryFailed", error()),
            ],
        },
    ]
}

fn provided() -> [Provided; 19] {
    [
        Provided {
            name: "write_file",
            params: vec![("path", Type::Text), ("content", Type::Bytes)],
            ret: Type::Enum("WriteResult".into()),
            effects: &[Effect::FilesWrite],
        },
        Provided {
            name: "make_dir",
            params: vec![("path", Type::Text)],
            ret: Type::Enum("Made".into()),
            effects: &[Effect::FilesWrite],
        },
        Provided {
            name: "remove_dir",
            params: vec![("path", Type::Text)],
            ret: Type::Enum("Removed".into()),
            effects: &[Effect::FilesWrite],
        },
        Provided {
            name: "temp_dir",
            params: vec![("prefix", Type::Text)],
            ret: Type::Enum("Temporary".into()),
            effects: &[Effect::FilesWrite],
        },
        Provided {
            name: "list_dir",
            params: vec![("path", Type::Text)],
            ret: Type::Enum("Listing".into()),
            effects: &[Effect::FilesRead],
        },
        Provided {
            name: "run_process",
            params: vec![
                ("program", Type::Text),
                ("args", Type::List(Box::new(Type::Text))),
                ("cwd", Type::Text),
                ("timeout_ms", Type::Int(Width::I64)),
            ],
            ret: Type::Enum("ProcessResult".into()),
            effects: &[Effect::Process],
        },
        Provided {
            name: "sha256",
            params: vec![("bytes", Type::Bytes)],
            ret: Type::Text,
            effects: &[],
        },
        Provided {
            name: "utf8",
            params: vec![("text", Type::Text)],
            ret: Type::Bytes,
            effects: &[],
        },
        Provided {
            name: "items",
            params: vec![
                ("chunks", Type::Runtime(TYPES[0].to_string())),
                ("separator", Type::Int(Width::U8)),
                ("limit", Type::Int(Width::I64)),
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
            name: "write_stdout_bytes",
            params: vec![("bytes", Type::Bytes)],
            ret: Type::Enum("WriteResult".into()),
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
            effects: &[Effect::FilesRead],
        },
        Provided {
            name: "file_size",
            params: vec![("path", Type::Text)],
            ret: Type::Enum(FILE_SIZE.to_string()),
            effects: &[Effect::FilesRead],
        },
        Provided {
            name: "environment",
            params: vec![("name", Type::Text)],
            ret: Type::Enum(VARIABLE.to_string()),
            effects: &[Effect::Env],
        },
        Provided {
            name: "open_database",
            params: vec![("path", Type::Text)],
            ret: Type::Enum(OPENED_DATABASE.to_string()),
            effects: &[Effect::FilesRead, Effect::FilesWrite],
        },
        Provided {
            name: "apply",
            params: vec![
                ("db", Type::Runtime(TYPES[2].to_string())),
                (
                    "statements",
                    Type::List(Box::new(Type::Record(STATEMENT.to_string()))),
                ),
            ],
            ret: Type::Enum(APPLIED.to_string()),
            effects: &[Effect::DatabaseWrite],
        },
        Provided {
            name: "select",
            params: vec![
                ("db", Type::Runtime(TYPES[2].to_string())),
                ("query", Type::Record(STATEMENT.to_string())),
                ("limit", Type::Int(Width::I64)),
            ],
            ret: Type::Enum(SELECTED.to_string()),
            effects: &[Effect::DatabaseRead],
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
        if self.effects.is_empty() {
            return format!("runtime fn {}({params}) -> {}", self.name, self.ret.name());
        }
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

/// The standard streams a run reads and writes.
pub(crate) trait Streams: Send {
    /// The next chunk of standard input; `None` once it has ended, or why
    /// reading it failed.
    fn stdin_chunk(&mut self) -> Result<Option<Vec<u8>>, String>;

    /// Writes `text` to standard output: whether it was written.
    fn stdout(&mut self, text: &str) -> bool;

    /// Writes `bytes` to standard output, or says why it can't.
    fn stdout_bytes(&mut self, bytes: &[u8]) -> Result<(), String>;

    /// Writes `text` to standard error: whether it was written.
    fn stderr(&mut self, text: &str) -> bool;

    /// The next chunk of the body of the request being served; `None` once
    /// it has ended, or why reading it failed.
    fn request_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        Err("there is no request to read".to_string())
    }
}

/// The process's own streams, which `accord run` gives a program. Each
/// write reaches its stream before the call returns, so standard output and
/// standard error interleave in the order the program wrote them.
pub(crate) struct Process;

impl Streams for Process {
    fn stdin_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        accord_runtime::next_chunk(&mut std::io::stdin().lock())
    }

    fn stdout(&mut self, text: &str) -> bool {
        accord_runtime::write_stdout(text)
    }

    fn stdout_bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
        accord_runtime::write_stdout_bytes(bytes)
    }

    fn stderr(&mut self, text: &str) -> bool {
        accord_runtime::write_stderr(text)
    }
}

/// The request `accord serve` gives `handle`, which has no effect on the
/// process's own streams.
struct Serving(Request);

impl Streams for Serving {
    fn stdin_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        Err("`handle` has no standard input".to_string())
    }

    fn stdout(&mut self, _text: &str) -> bool {
        false
    }

    fn stdout_bytes(&mut self, _bytes: &[u8]) -> Result<(), String> {
        Err("`handle` has no standard output".to_string())
    }

    fn stderr(&mut self, _text: &str) -> bool {
        false
    }

    fn request_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        self.0.next_chunk()
    }
}

/// A standard input given in full, and the standard output and standard
/// error written so far.
#[cfg(test)]
pub(crate) struct Scripted {
    stdin: std::io::Cursor<Vec<u8>>,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

#[cfg(test)]
impl Scripted {
    pub(crate) fn new(stdin: Vec<u8>) -> Scripted {
        Scripted {
            stdin: std::io::Cursor::new(stdin),
            stdout: Vec::new(),
            stderr: Vec::new(),
        }
    }
}

#[cfg(test)]
impl Streams for Scripted {
    fn stdin_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        accord_runtime::next_chunk(&mut self.stdin)
    }

    fn stdout(&mut self, text: &str) -> bool {
        self.stdout.extend_from_slice(text.as_bytes());
        true
    }

    fn stdout_bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.stdout.extend_from_slice(bytes);
        Ok(())
    }

    fn stderr(&mut self, text: &str) -> bool {
        self.stderr.extend_from_slice(text.as_bytes());
        true
    }
}

/// How many files, items and databases there were at a mark.
type Starts = (usize, usize, usize);

/// The runtime's functions, on `streams`. It also holds the files
/// `open_file` opened, which a `Chunks` names by its index here, what
/// each `Items` has read, the databases `open_database` opened, and the
/// functions of the program a parameter of which can hold an open input or
/// database.
pub(crate) struct Std<S: Streams> {
    streams: Mutex<S>,
    files: Mutex<Vec<OpenFile>>,
    items: Mutex<Vec<(Value, Splitting)>>,
    databases: Mutex<Vec<Database>>,
    /// The starts at each mark not yet released, the innermost call's last.
    marks: Mutex<Vec<Starts>>,
    carriers: Vec<String>,
}

impl<S: Streams> Std<S> {
    pub(crate) fn new(streams: S, program: &Program) -> Std<S> {
        let carriers = program
            .functions
            .iter()
            .filter(|f| {
                f.params
                    .iter()
                    .any(|(_, ty)| holds_handle(ty, &program.enums, &program.records))
            })
            .map(|f| f.name.clone())
            .collect();
        Std {
            streams: Mutex::new(streams),
            files: Mutex::new(Vec::new()),
            items: Mutex::new(Vec::new()),
            databases: Mutex::new(Vec::new()),
            marks: Mutex::new(Vec::new()),
            carriers,
        }
    }

    fn files(&self) -> std::sync::MutexGuard<'_, Vec<OpenFile>> {
        self.files
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn items(&self) -> std::sync::MutexGuard<'_, Vec<(Value, Splitting)>> {
        self.items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn databases(&self) -> std::sync::MutexGuard<'_, Vec<Database>> {
        self.databases
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// `open_database`, `apply` or `select`, if `name` is one of them.
    fn database(&self, name: &str, args: &[(String, Value)]) -> Option<Result<Value, String>> {
        let failed = |ty: &str, variant: &str, error: DatabaseError| {
            let error = Value::Variant(DATABASE_ERROR.into(), error.name().into(), vec![]);
            one(ty, variant, "error", error)
        };
        let on = |which: &str, run: &dyn Fn(&Database) -> Value| {
            let databases = self.databases();
            let index = which
                .strip_prefix(DATABASE)
                .and_then(|n| n.parse::<usize>().ok());
            index
                .and_then(|index| databases.get(index))
                .map(run)
                .ok_or_else(|| format!("`accord run` gave no database `{which}`"))
        };
        let wrong = || format!("`{name}` was given the wrong arguments");
        Some(match (name, args) {
            ("open_database", [(_, Value::Text(path))]) => Ok(match Database::open(path) {
                Ok(opened) => {
                    let mut databases = self.databases();
                    databases.push(opened);
                    let which = database(databases.len() - 1);
                    let db = Value::Runtime(TYPES[2].to_string(), which);
                    one(OPENED_DATABASE, "Connected", "db", db)
                }
                Err(error) => failed(OPENED_DATABASE, "NotOpened", error),
            }),
            ("apply", [(_, Value::Runtime(_, which)), (_, Value::List(statements))]) => statements
                .iter()
                .map(to_statement)
                .collect::<Option<Vec<_>>>()
                .ok_or_else(wrong)
                .and_then(|statements| {
                    on(which, &|database| match database.apply(&statements) {
                        Ok(changes) => {
                            let changes = Value::Int(i128::from(changes));
                            one(APPLIED, "Committed", "changes", changes)
                        }
                        Err(error) => failed(APPLIED, "RolledBack", error),
                    })
                }),
            (
                "select",
                [
                    (_, Value::Runtime(_, which)),
                    (_, query),
                    (_, Value::Int(limit)),
                ],
            ) => to_statement(query)
                .zip(i64::try_from(*limit).ok())
                .ok_or_else(wrong)
                .and_then(|(query, limit)| {
                    on(which, &|database| match database.select(&query, limit) {
                        Ok(db::Selected::Rows(rows)) => {
                            let rows = rows
                                .into_iter()
                                .map(|row| Value::list(row.into_iter().map(from_cell).collect()));
                            one(SELECTED, "Rows", "rows", Value::list(rows.collect()))
                        }
                        Ok(db::Selected::TooMany) => {
                            Value::Variant(SELECTED.into(), "TooMany".into(), vec![])
                        }
                        Err(error) => failed(SELECTED, "QueryFailed", error),
                    })
                }),
            ("open_database" | "apply" | "select", _) => Err(wrong()),
            _ => return None,
        })
    }

    fn marks(&self) -> std::sync::MutexGuard<'_, Vec<Starts>> {
        self.marks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The streams, once the run is over.
    pub(crate) fn into_streams(self) -> S {
        self.streams
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn streams(&self) -> std::sync::MutexGuard<'_, S> {
        self.streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// What the `Chunks` of the request being served holds: its host owns it, so
/// it is among no function's files.
const REQUEST: &str = "request";

/// What an `Items` holds before its index in `Std`.
const ITEMS: &str = "items ";

/// What a `Chunks` of a file holds before the file's index in `Std`.
const FILE: &str = "file ";

fn file_chunks(index: usize) -> String {
    format!("{FILE}{index}")
}

/// What a `Database` holds before its index in `Std`.
const DATABASE: &str = "database ";

fn database(index: usize) -> String {
    format!("{DATABASE}{index}")
}

/// The variant `variant` of the enum `ty`, with its one field.
fn one(ty: &str, variant: &str, field: &str, value: Value) -> Value {
    Value::Variant(ty.into(), variant.into(), vec![(field.into(), value)])
}

/// A `Statement` as the runtime takes it, or `None` for another value.
fn to_statement(value: &Value) -> Option<db::Statement> {
    let Value::Record(_, fields) = value else {
        return None;
    };
    let [(_, Value::Text(sql)), (_, Value::List(params))] = fields.as_slice() else {
        return None;
    };
    Some(db::Statement {
        sql: sql.clone(),
        params: params.iter().map(to_cell).collect::<Option<_>>()?,
    })
}

/// A `Cell` as the runtime takes it, or `None` for another value.
fn to_cell(value: &Value) -> Option<db::Cell> {
    let Value::Variant(_, variant, fields) = value else {
        return None;
    };
    Some(match (variant.as_str(), fields.as_slice()) {
        ("Null", []) => db::Cell::Null,
        ("Integer", [(_, Value::Int(value))]) => db::Cell::Integer(i64::try_from(*value).ok()?),
        ("Words", [(_, Value::Text(value))]) => db::Cell::Words(value.clone()),
        ("Blob", [(_, Value::List(value))]) => db::Cell::Blob(os::bytes(value)?),
        _ => return None,
    })
}

/// A `Cell` the runtime read.
fn from_cell(cell: db::Cell) -> Value {
    match cell {
        db::Cell::Null => Value::Variant(CELL.into(), "Null".into(), vec![]),
        db::Cell::Integer(value) => one(CELL, "Integer", "value", Value::Int(i128::from(value))),
        db::Cell::Words(value) => one(CELL, "Words", "value", Value::Text(value)),
        db::Cell::Blob(value) => {
            let bytes = value.into_iter().map(|b| Value::Int(i128::from(b)));
            one(CELL, "Blob", "value", Value::list(bytes.collect()))
        }
    }
}

impl<S: Streams> Host for Std<S> {
    fn chunk(&self, chunks: &Value) -> Result<Option<Vec<u8>>, String> {
        let Value::Runtime(_, which) = chunks else {
            return Err("a `fold` was given something other than `Chunks`".to_string());
        };
        if which == "stdin" {
            return self.streams().stdin_chunk();
        }
        if which == REQUEST {
            return self.streams().request_chunk();
        }
        let mut files = self.files();
        let index = which
            .strip_prefix(FILE)
            .and_then(|n| n.parse::<usize>().ok());
        match index.and_then(|index| files.get_mut(index)) {
            Some(file) => file.next_chunk(),
            None => Err(format!("`accord run` gave no chunks `{which}`")),
        }
    }

    fn item(&self, items: &Value) -> Result<Option<Vec<u8>>, String> {
        let Value::Runtime(_, which) = items else {
            return Err("a `fold` was given something other than `Items`".to_string());
        };
        let mut all = self.items();
        let index = which
            .strip_prefix(ITEMS)
            .and_then(|n| n.parse::<usize>().ok());
        let Some((chunks, split)) = index.and_then(|index| all.get_mut(index)) else {
            return Err(format!("`accord run` gave no items `{which}`"));
        };
        split.next(|| self.chunk(chunks))
    }

    fn call(&self, name: &str, args: &[(String, Value)]) -> Result<Value, String> {
        if name == "stdin_chunks" {
            return Ok(Value::Runtime(TYPES[0].to_string(), "stdin".to_string()));
        }
        if name == "items" {
            let [
                (_, chunks),
                (_, Value::Int(separator)),
                (_, Value::Int(limit)),
            ] = args
            else {
                return Err("`items` was given the wrong arguments".to_string());
            };
            let separator = u8::try_from(*separator)
                .map_err(|_| "`items` was given a separator that isn't a byte".to_string())?;
            let limit = i64::try_from(*limit)
                .map_err(|_| "`items` was given a limit that isn't an `i64`".to_string())?;
            let mut all = self.items();
            all.push((chunks.clone(), Splitting::new(separator, limit)));

            return Ok(Value::Runtime(
                TYPES[1].to_string(),
                format!("{ITEMS}{}", all.len() - 1),
            ));
        }
        if name == "write_stdout_bytes" {
            let [(_, Value::List(bytes))] = args else {
                return Err("`write_stdout_bytes` was given the wrong arguments".to_string());
            };
            let bytes = os::bytes(bytes)
                .ok_or("`write_stdout_bytes` was given something other than bytes")?;
            return Ok(os::write_result(self.streams().stdout_bytes(&bytes)));
        }
        if let Some(value) = os::call(name, args) {
            return Ok(value);
        }
        if let Some(value) = self.database(name, args) {
            return value;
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
                    let mut files = self.files();
                    let which = file_chunks(files.len());
                    files.push(OpenFile::new(file));
                    variant(
                        "File",
                        "chunks",
                        Value::Runtime(TYPES[0].to_string(), which),
                    )
                }
                Err(error) => variant(
                    "Missing",
                    "message",
                    Value::Text(accord_runtime::failure(&error)),
                ),
            });
        }
        if name == "file_size" {
            let [(_, Value::Text(path))] = args else {
                return Err("`file_size` was given the wrong arguments".to_string());
            };
            let size = |variant: &str, fields| {
                Value::Variant(FILE_SIZE.to_string(), variant.to_string(), fields)
            };
            return Ok(match accord_runtime::file_size(path) {
                accord_runtime::FileSize::Regular(bytes) => size(
                    "Regular",
                    vec![("bytes".to_string(), Value::Int(i128::from(bytes)))],
                ),
                accord_runtime::FileSize::Other => size("Other", Vec::new()),
                accord_runtime::FileSize::Unknown => size("Unknown", Vec::new()),
            });
        }
        if name == "environment" {
            let [(_, Value::Text(variable))] = args else {
                return Err("`environment` was given the wrong arguments".to_string());
            };
            return Ok(match accord_runtime::environment(variable) {
                Some(value) => Value::Variant(
                    VARIABLE.to_string(),
                    "Set".to_string(),
                    vec![("value".to_string(), Value::Text(value))],
                ),
                None => Value::Variant(VARIABLE.to_string(), "Unset".to_string(), Vec::new()),
            });
        }
        let [(_, Value::Text(text))] = args else {
            return Err(format!("`{name}` was given the wrong arguments"));
        };
        let written = match name {
            "write_stdout" => self.streams().stdout(text),
            "write_stderr" => self.streams().stderr(text),
            _ => {
                return Err(format!(
                    "`accord run` provides no runtime function `{name}`"
                ));
            }
        };
        Ok(Value::Bool(written))
    }

    /// The place in `marks` of where the files, items and databases start.
    fn mark(&self) -> usize {
        let starts = (
            self.files().len(),
            self.items().len(),
            self.databases().len(),
        );
        let mut marks = self.marks();
        marks.push(starts);
        marks.len() - 1
    }

    fn release(&self, mark: usize) {
        let mut marks = self.marks();
        let Some(&(files, items, databases)) = marks.get(mark) else {
            return;
        };
        marks.truncate(mark);
        // Dropping a file closes it.
        self.files().truncate(files);
        self.items().truncate(items);
        db::close_since(&mut self.databases(), databases);
    }

    fn carries(&self, function: &str) -> bool {
        self.carriers.iter().any(|name| name == function)
    }
}

/// The command that runs a program without building it.
const RUN: &str = "accord run";

/// Rejects a program `accord run` can't run: one without `fn main(args:
/// List<Text>) -> i32`, or with a runtime declaration the runtime doesn't
/// provide as declared.
fn check_runnable(program: &Program, names: &[String]) -> Result<(), Diagnostic> {
    check_provided(program, names, RUN)?;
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
    if let Some(capability) = main.capabilities.first()
        && program.binds.is_empty()
    {
        return reject(
            main.line,
            main.file,
            format!(
                "`main` uses `{capability}`, and nothing chooses its provider: write `bind main with` a bundle that binds it"
            ),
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

/// The enum `handle` gives.
fn reply() -> Given {
    Given {
        name: "Reply",
        by: &[],
        variants: vec![
            ("Answered", vec![("text", Type::Text)]),
            ("Refused", vec![("reason", Type::Text)]),
        ],
    }
}

/// The `handle` a program serves requests with, and what it takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HandlerSpec {
    /// Its place in `program.functions`.
    pub(crate) index: usize,
    /// The HTTP header each leading `Text` parameter is read from, in order:
    /// `x-accord-job-key` for `job_key`.
    pub(crate) headers: Vec<String>,
    /// Whether it takes the server's `Database`, last.
    pub(crate) has_db: bool,
}

/// The HTTP header the parameter `param` is read from, or `None` when its
/// name isn't words of ASCII lower-case letters and digits, each after one
/// `_`: any other could share its header with another parameter, or have
/// none HTTP can spell.
fn header(param: &str) -> Option<String> {
    let word = |word: &str| {
        !word.is_empty()
            && word
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    param
        .split('_')
        .all(word)
        .then(|| format!("x-accord-{}", param.replace('_', "-")))
}

/// The `handle` that `command` serves requests with, or why there is none.
/// It takes the request's body and gives a [`reply`], and its one effect is
/// `input`. It may also take the server's `Database` after the body, which
/// it may read and change, and then the values of headers before it. It has
/// no `requires`, since a client can send anything.
pub(crate) fn handler(
    program: &Program,
    names: &[String],
    command: &str,
) -> Result<HandlerSpec, Diagnostic> {
    const HANDLE: &str = "fn handle(body: Chunks) -> Reply / { input }";
    const STORING: &str = "fn handle(<header>: Text, ..., body: Chunks, db: Database) -> Reply / { input, database_read, database_write }";
    let Some(index) = program.functions.iter().position(|f| f.name == "handle") else {
        return Err(Diagnostic::new(
            0,
            format!("no `{HANDLE}` or `{STORING}` to serve"),
        ));
    };
    let handle = &program.functions[index];
    let reject = |line: usize, file: usize, message: String| {
        Err(Diagnostic::new(line, message).in_file(names.get(file).map_or("", String::as_str)))
    };
    let reply = reply();
    let is = |ty: &Type, name: &str| matches!(ty, Type::Runtime(given) if given == name);
    let taken = match handle.params.as_slice() {
        [(_, body)] if is(body, TYPES[0]) => Some((&[][..], false)),
        [texts @ .., (_, body), (_, db)]
            if is(body, TYPES[0])
                && is(db, TYPES[2])
                && texts.iter().all(|(_, ty)| *ty == Type::Text) =>
        {
            Some((texts, true))
        }
        _ => None,
    };
    let Some((texts, has_db)) = taken.filter(|_| {
        handle.ret == Type::Enum(reply.name.to_string()) && !handle.spec && !handle.is_runtime()
    }) else {
        return reject(
            handle.line,
            handle.file,
            format!("`{command}` serves `{HANDLE}` or `{STORING}`"),
        );
    };
    let (allowed, may, form): (&[Effect], _, _) = if has_db {
        (
            &[Effect::Input, Effect::DatabaseRead, Effect::DatabaseWrite],
            "`input`, `database_read` and `database_write`",
            STORING,
        )
    } else {
        (&[Effect::Input], "`input`", HANDLE)
    };
    if let Some(effect) = handle.effects.iter().find(|e| !allowed.contains(e)) {
        return reject(
            handle.line,
            handle.file,
            format!(
                "`handle` may only use {may}, not `{}`: `{command}` serves `{form}`",
                effect.name()
            ),
        );
    }
    let mut headers = Vec::new();
    for (param, _) in texts {
        let Some(header) = header(param) else {
            return reject(
                handle.line,
                handle.file,
                format!(
                    "`{command}` reads `{param}` from an HTTP header, so its name must be in snake_case with ASCII letters, like `job_key`"
                ),
            );
        };
        headers.push(header);
    }
    if let Some(clause) = handle
        .clauses
        .iter()
        .find(|c| c.kind == ClauseKind::Requires)
    {
        return reject(
            clause.line,
            handle.file,
            "`handle` can't have a `requires`: a client can send anything".to_string(),
        );
    }
    if let Some(declared) = program.enums.iter().find(|e| e.name == reply.name)
        && !reply.matches(declared)
    {
        return reject(
            declared.line,
            declared.file,
            format!(
                "`{command}` takes `handle`'s result as `{}`",
                reply.declaration()
            ),
        );
    }
    Ok(HandlerSpec {
        index,
        headers,
        has_db,
    })
}

/// Rejects a runtime declaration that the runtime `command` gives doesn't
/// provide as declared, and capabilities, which only `accord run` runs yet. `accord run`'s runtime, in Rust, and the one
/// `accord build` writes, in TypeScript, provide the same declarations.
pub(crate) fn check_provided(
    program: &Program,
    names: &[String],
    command: &str,
) -> Result<(), Diagnostic> {
    let reject = |line: usize, file: usize, message: String| {
        Err(Diagnostic::new(line, message).in_file(names.get(file).map_or("", String::as_str)))
    };
    if command != RUN
        && let Some(capability) = program.capabilities.first()
    {
        return reject(
            capability.line,
            capability.file,
            format!(
                "`{command}` doesn't write capabilities yet, and this program declares `{}`: `{RUN}` runs it",
                capability.name
            ),
        );
    }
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
        .filter(|f| matches!(f.body, Body::Runtime) && !f.is_abstract_operation());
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
    // So must the record a database's functions take.
    if let Some(by) = program
        .functions
        .iter()
        .find(|f| f.is_runtime() && ["apply", "select"].contains(&f.name.as_str()))
        && let Some(declared) = program.records.iter().find(|r| r.name == STATEMENT)
    {
        let fields = statement();
        let matches = declared.fields.len() == fields.len()
            && declared
                .fields
                .iter()
                .zip(&fields)
                .all(|((name, ty), (want, want_ty))| name == want && ty == want_ty);
        if !matches {
            let fields = fields.map(|(name, ty)| format!("{name}: {}", ty.name()));
            return reject(
                declared.line,
                declared.file,
                format!(
                    "`{command}` provides `{}` with `record {STATEMENT} {{ {} }}`",
                    by.name,
                    fields.join(", ")
                ),
            );
        }
    }
    // An enum declared for a runtime result must match the provider exactly.
    for given in given() {
        let by = program
            .functions
            .iter()
            .find(|f| f.is_runtime() && given.by.contains(&f.name.as_str()));
        let declared = program.enums.iter().find(|e| e.name == given.name);
        if let (Some(by), Some(declared)) = (by, declared)
            && !given.matches(declared)
        {
            return reject(
                declared.line,
                declared.file,
                if by.ret == Type::Enum(given.name.to_string()) {
                    format!(
                        "`{command}` provides `{}`'s result as `{}`",
                        by.name,
                        given.declaration()
                    )
                } else {
                    format!(
                        "`{command}` provides `{}` with `{}`",
                        by.name,
                        given.declaration()
                    )
                },
            );
        }
    }
    Ok(())
}

/// Checks a program and runs its `main` on `args` when every obligation is
/// proved and every example passes, as `accord build` writes one. The
/// runtime's functions write to the real standard output and standard error.
pub fn run(sources: &Sources, args: &[String], solvers: &Solvers) -> Result<Execution, Diagnostic> {
    if std::env::var_os("ACCORD_BACKEND").as_deref() == Some("fast_x64_ram".as_ref()) {
        #[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
        return crate::native::fast_x64::ram::run(sources, args, solvers);
        #[cfg(not(all(windows, target_arch = "x86_64", target_env = "msvc")))]
        return Err(Diagnostic::new(
            0,
            "fast_x64_ram requires Windows x86-64 MSVC",
        ));
    }
    let (program, names) =
        crate::profile::timed("frontend", || crate::package::program_of(sources))?;
    check_runnable(&program, &names)?;
    let checked = match CheckedProgram::for_run(program, &names, solvers) {
        Ok(checked) => checked,
        Err(report) => return Ok(Execution::NotRun(*report)),
    };
    solvers.end_idle();
    Ok(crate::profile::timed("execution", || {
        run_checked(checked, args)
    }))
}

fn run_checked(checked: CheckedProgram<Program>, args: &[String]) -> Execution {
    let program = checked.program();
    for (index, arg) in args.iter().enumerate() {
        if let Err(reason) = accord_runtime::holdable(index, arg) {
            return Execution::Stopped(reason);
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
            return Execution::Stopped(format!("the arguments break `{clause}`"));
        }
        Err(reason) => return Execution::Stopped(reason),
    }
    let runtime = Std::new(Process, program);
    let bindings = program.binds.first().map_or(&[][..], |b| &b.with.bindings);
    let providers = match Providers::new(bindings, &program.functions, Some(&runtime)) {
        Ok(providers) => providers,
        Err(reason) => return Execution::Stopped(reason),
    };
    match launch(main, &given, &program.functions, None, &providers) {
        Ok(Value::Int(code)) => match i32::try_from(code)
            .map_err(|_| {
                format!("`main` gave {code}, which isn't an exit code: those run from 0 to 255")
            })
            .and_then(accord_runtime::exit_code)
        {
            Ok(code) => Execution::Exited(code),
            Err(reason) => Execution::Stopped(reason),
        },
        Ok(other) => Execution::Stopped(format!("`main` gave {}", other.source())),
        Err(reason) => Execution::Stopped(reason),
    }
}

/// Checks a program as [`run`] does and, when it may run, serves requests
/// with its `handle` as `options` say: `Exited(0)` once one connection has
/// been taken and closed, whatever the answer, or once a server that goes on
/// was told to stop and did. When `handle` stops, a server that takes one
/// connection closes it with no answer; one that goes on answers with a 500
/// and says why on standard error after `name`. Options that name a database
/// for a `handle` that takes none, or none for one that does, are `Misused`,
/// found before `solvers` is called for the solvers.
pub fn serve(
    sources: &Sources,
    options: &Options,
    name: &str,
    solvers: impl FnOnce() -> Result<Solvers, Diagnostic>,
) -> Result<Execution, Diagnostic> {
    let (program, names) = crate::package::program_of(sources)?;
    check_provided(&program, &names, "accord serve")?;
    let spec = handler(&program, &names, "accord serve")?;
    if let Some(misfit) = options.misfit(spec.has_db) {
        return Ok(Execution::Misused(misfit.to_string()));
    }
    let solvers = solvers()?;
    let checked = match CheckedProgram::for_run(program, &names, &solvers) {
        Ok(checked) => checked,
        Err(report) => return Ok(Execution::NotRun(*report)),
    };
    solvers.end_idle();
    let HandlerSpec { index, headers, .. } = spec;
    let ended = net::serve(options, &headers, name, move |request| {
        replied(checked.program(), index, request)
    });
    Ok(match ended {
        Ok(()) => Execution::Exited(0),
        Err(reason) => Execution::Stopped(reason),
    })
}

/// What `program.functions[handle]` gives of `request`: of its headers' values,
/// its body and the server's database, as far as it takes each. Or why it
/// stopped. With the request.
fn replied(program: &Program, handle: usize, mut request: Request) -> Handled {
    let handle = &program.functions[handle];
    let own = |ty: &str, which: &str| Value::Runtime(ty.to_string(), which.to_string());
    let values = request
        .take_headers()
        .into_iter()
        .map(Value::Text)
        .chain([own(TYPES[0], REQUEST), own(TYPES[2], &database(0))]);
    // A `handle` that takes no database has no parameter for the last.
    let given: Vec<(String, Value)> = handle
        .params
        .iter()
        .map(|(param, _)| param.clone())
        .zip(values)
        .collect();
    let host = Std::new(Serving(request), program);
    // Lent to `host`, not left on this thread: a call may run on another.
    // `handle` opens none, so it is the first, and none it calls closes it.
    host.databases().extend(db::lend());
    let reply = launch(handle, &given, &program.functions, None, &host).and_then(|value| {
        if let Value::Variant(_, variant, fields) = &value {
            match (variant.as_str(), fields.as_slice()) {
                ("Answered", [(_, Value::Text(text))]) => {
                    return Ok(Reply::Answered(text.clone()));
                }
                ("Refused", [(_, Value::Text(reason))]) => {
                    return Ok(Reply::Refused(reason.clone()));
                }
                _ => {}
            }
        }
        Err(format!("`handle` gave {}", value.source()))
    });
    if let Some(database) = host.databases().pop() {
        db::keep(database);
    }
    let Serving(request) = host.into_streams();
    (request, reply)
}

#[cfg(test)]
mod tests {
    use super::{HandlerSpec, handler};

    /// What serves a program whose `handle` has this signature.
    fn spec(signature: &str) -> Result<HandlerSpec, String> {
        let source = format!(
            "runtime type Chunks\nruntime type Database\n\
             enum Reply {{ Answered(text: Text), Refused(reason: Text) }}\n\
             fn handle({signature}\n{{ Answered(text: \"\") }}\n"
        );
        let sources = crate::Sources::files(vec![("main.accord".into(), source)]);
        let (program, names) = crate::package::program_of(&sources).expect("checks");
        handler(&program, &names, "accord serve").map_err(|refused| refused.message)
    }

    #[test]
    fn a_handler_takes_headers_only_beside_a_database() {
        let takes = |headers: &[&str], has_db| {
            Ok(HandlerSpec {
                index: 0,
                headers: headers.iter().map(|h| h.to_string()).collect(),
                has_db,
            })
        };
        let all = "{ input, database_read, database_write }";
        assert_eq!(
            spec("body: Chunks) -> Reply / { input }"),
            takes(&[], false)
        );
        assert_eq!(
            spec(&format!("body: Chunks, db: Database) -> Reply / {all}")),
            takes(&[], true)
        );
        assert_eq!(
            spec(&format!(
                "job_key: Text, filename: Text, sha256: Text, body: Chunks, db: Database) -> Reply / {all}"
            )),
            takes(
                &["x-accord-job-key", "x-accord-filename", "x-accord-sha256"],
                true
            )
        );
        for (signature, why) in [
            ("key: Text, body: Chunks) -> Reply", "serves `fn handle("),
            ("db: Database, body: Chunks) -> Reply", "serves `fn handle("),
            (
                "body: Chunks, key: Text, db: Database) -> Reply",
                "serves `fn handle(",
            ),
            (
                "key: i64, body: Chunks, db: Database) -> Reply",
                "serves `fn handle(",
            ),
            ("db: Database) -> Reply", "serves `fn handle("),
            (
                "body: Chunks) -> Reply / { database_read }",
                "not `database_read`",
            ),
            (
                "body: Chunks, db: Database) -> Reply / { files_read }",
                "not `files_read`",
            ),
            (
                "body: Chunks, db: Database) -> Reply / { files_write }",
                "not `files_write`",
            ),
            (
                "body: Chunks, db: Database) -> Reply / { stdout }",
                "not `stdout`",
            ),
            (
                "body: Chunks, db: Database) -> Reply / { process }",
                "not `process`",
            ),
            (
                "body: Chunks, db: Database) -> Reply\n    requires true",
                "a `requires`",
            ),
            (
                "jobKey: Text, body: Chunks, db: Database) -> Reply",
                "snake_case",
            ),
            (
                "a__b: Text, body: Chunks, db: Database) -> Reply",
                "snake_case",
            ),
            (
                "a_: Text, body: Chunks, db: Database) -> Reply",
                "snake_case",
            ),
            (
                "clé: Text, body: Chunks, db: Database) -> Reply",
                "snake_case",
            ),
        ] {
            let refused = spec(signature).expect_err(signature);
            assert!(refused.contains(why), "{signature}: {refused}");
        }
    }
}
