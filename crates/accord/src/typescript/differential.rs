//! Differential testing: every program in `conformance` that builds is
//! written as TypeScript, run in Node with type stripping, and compared with
//! the interpreter on the same inputs. Agreement on these inputs is evidence
//! the code generator is right, not a proof.
//!
//! The inputs for each exported function are every combination of its
//! parameters' values: both `Bool`s, every variant, each width's boundaries
//! and a seeded sample for integers, and for texts the empty text, every text
//! literal in the program and characters beyond ASCII. Each `example`'s call
//! and every input a solver gave are added. Past 4,096 combinations, a seeded
//! sample of them is taken. An input that needs more calls inside one another
//! than the interpreter runs isn't compared: the interpreter gives it no
//! result to compare with.
//!
//! An input the boundary must refuse is expected to throw: a broken
//! `requires` or an `i64` that isn't a safe integer throws a `RangeError`.
//! Node must be on the `PATH`, or named by `ACCORD_NODE`; without it the
//! test fails rather than skipping. A function with effects isn't called:
//! the `accord run` cases run those programs in Node (`tests/run.rs`).
//! When `ACCORD_TSC` names a TypeScript
//! compiler, as in CI, every module is also typechecked.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value as Json, json};

pub(crate) mod inputs;

use super::expr::camel;
use crate::Solvers;
use crate::interpret::{self, Value};
use crate::parallel::{in_parallel, threads, with_solver_pairs};
use crate::syntax::{ClauseKind, Function, Machine, Program, Role, Type, Width};
use inputs::{SAFE, Seeded, inputs, member_inputs};

/// The type of `field` among `fields`.
fn field_type<'a>(fields: &'a [(String, Type)], field: &str) -> &'a Type {
    let found = fields.iter().find(|(f, _)| f == field);
    &found.expect("a field its type declares").1
}

/// `value`, of type `ty`, as the JSON the runner reads. A `Bytes` is
/// `{"$bytes": [...]}`, which the runner turns into a `Uint8Array` and back:
/// JSON has no such value, and no Accord name holds a `$`.
fn to_json(value: &Value, ty: &Type, program: &Program) -> Json {
    match (value, ty) {
        (Value::List(items), Type::Bytes) => {
            let bytes = items
                .iter()
                .map(|v| to_json(v, &Type::Int(Width::U8), program));
            json!({ "$bytes": bytes.collect::<Vec<_>>() })
        }
        (Value::List(items), Type::List(element)) => {
            Json::Array(items.iter().map(|v| to_json(v, element, program)).collect())
        }
        (Value::Bool(b), _) => json!(b),
        (Value::Rat(x), _) => {
            let (num, den) = x.parts();
            json!({"num":{"$bigint":num},"den":{"$bigint":den}})
        }
        (Value::Int(n), _) => i64::try_from(*n).map_or_else(|_| json!(n.to_string()), |n| json!(n)),
        (Value::Text(t), _) => json!(t),
        (Value::Variant(owner, name, fields), _) => {
            let e = program.enums.iter().find(|e| e.name == *owner);
            let e = e.expect("a variant of a declared enum");
            let text = e.text(name);
            if fields.is_empty() {
                return json!(text);
            }
            let mut object = serde_json::Map::new();
            object.insert("$kind".to_string(), json!(text));
            for (field, value) in fields {
                let ty = field_type(e.fields_of(name), field);
                object.insert(camel(field), to_json(value, ty, program));
            }
            object.into()
        }
        (Value::Record(name, fields), _) => {
            let r = program.records.iter().find(|r| r.name == *name);
            let types = &r.expect("a value of a declared record").fields;
            fields
                .iter()
                .map(|(field, value)| {
                    let ty = field_type(types, field);
                    (camel(field), to_json(value, ty, program))
                })
                .collect::<serde_json::Map<String, Json>>()
                .into()
        }
        (Value::List(_), other) => unreachable!("a list given as a `{}`", other.name()),
        // A map is an array of its entries and a set an array of its
        // values, both in the built-in order the interpreter keeps them in.
        (Value::Map(entries), Type::Map(key, value)) => Json::Array(
            entries
                .iter()
                .map(|(k, v)| json!([to_json(k, key, program), to_json(v, value, program)]))
                .collect(),
        ),
        (Value::Set(items), Type::Set(element)) => {
            Json::Array(items.iter().map(|v| to_json(v, element, program)).collect())
        }
        (Value::Map(_) | Value::Set(_), other) => {
            unreachable!("a map or a set given as a `{}`", other.name())
        }
        (Value::Runtime(..), _) => {
            unreachable!("no module the differential test runs takes a runtime value")
        }
    }
}

/// Whether `value` holds an integer, anywhere inside, that isn't a safe
/// integer, which the boundary refuses to return.
fn holds_unsafe(value: &Value) -> bool {
    match value {
        Value::Rat(_) => false,
        Value::Int(n) => n.abs() > SAFE,
        Value::List(items) | Value::Set(items) => items.iter().any(holds_unsafe),
        Value::Map(entries) => entries
            .iter()
            .any(|(k, v)| holds_unsafe(k) || holds_unsafe(v)),
        Value::Variant(_, _, fields) | Value::Record(_, fields) => {
            fields.iter().any(|(_, v)| holds_unsafe(v))
        }
        Value::Bool(_) | Value::Text(_) | Value::Runtime(..) => false,
    }
}

/// How many sampled results were held to their function's `ensures`, and how
/// many were too deep or too long to judge. Every function built is proved,
/// so a result that breaks an `ensures` is a defect in the proof, the
/// interpreter or the sampled input's admission. Meeting them on samples is
/// an observation, never a proof.
struct Observed {
    met: AtomicUsize,
    unjudged: AtomicUsize,
}

static ENSURES: Observed = Observed {
    met: AtomicUsize::new(0),
    unjudged: AtomicUsize::new(0),
};

impl Observed {
    /// Counts `result`, `function`'s value on `names`, as meeting every
    /// `ensures` or as too deep to judge; or says which one it breaks.
    fn observe(
        &self,
        function: &Function,
        names: &interpret::Names,
        result: &Value,
        functions: &[Function],
    ) -> Result<(), String> {
        if !function
            .clauses
            .iter()
            .any(|c| c.kind == ClauseKind::Ensures)
        {
            return Ok(());
        }
        match interpret::broken_ensures(function, names, result, functions) {
            Ok(None) => {
                self.met.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            Ok(Some(clause)) => Err(format!(
                "{}: the proved `{clause}` fails for {names:?}, whose result is {}",
                function.name,
                result.source()
            )),
            Err(reason) if interpret::too_deep(&reason) || interpret::too_long(&reason) => {
                self.unjudged.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            Err(reason) => Err(format!(
                "{}: an `ensures` can't be evaluated: {reason}",
                function.name
            )),
        }
    }
}

/// What the generated function must do for `names`; `None` when the
/// interpreter needs more calls inside one another than it runs.
fn expected(
    function: &Function,
    names: &interpret::Names,
    functions: &[Function],
    program: &Program,
) -> Option<Json> {
    let unsafe_i64 = |ty: &Type, v: &Value| {
        *ty == Type::Int(Width::I64) && matches!(v, Value::Int(n) if n.abs() > SAFE)
    };
    if function
        .params
        .iter()
        .zip(names)
        .any(|((_, ty), (_, v))| unsafe_i64(ty, v))
    {
        return Some(json!({"error": "RangeError"}));
    }
    match interpret::broken_requires(function, names, functions) {
        Ok(Some(_)) => return Some(json!({"error": "RangeError"})),
        Ok(None) => {}
        Err(reason) => panic!("{}: requires can't be evaluated: {reason}", function.name),
    }
    let result = interpret::result(function, names, functions, None);
    if let Ok(result) = &result {
        ENSURES
            .observe(function, names, result, functions)
            .unwrap_or_else(|failure| panic!("{failure}"));
    }
    match result {
        Ok(result) if holds_unsafe(&result) => Some(json!({"error": "RangeError"})),
        Ok(result) => Some(json!({"ok": to_json(&result, &function.ret, program)})),
        Err(reason) if interpret::too_deep(&reason) || interpret::too_long(&reason) => None,
        Err(reason) => panic!(
            "{}: no result for an admitted input: {reason}",
            function.name
        ),
    }
}

/// A state as the object the module takes and returns.
fn state_json(machine: &Machine, values: &[Value], program: &Program) -> Json {
    machine
        .state
        .iter()
        .zip(values)
        .map(|((field, ty), value)| (camel(field), to_json(value, ty, program)))
        .collect::<serde_json::Map<String, Json>>()
        .into()
}

/// What a machine's init, event or observer must do in `state` with `args`:
/// refuse a state that breaks an invariant or helper invariant, and
/// otherwise behave as the interpreter does.
fn expected_member(
    machine: &Machine,
    member: &Function,
    state: &[Value],
    args: &[Value],
    functions: &[Function],
    program: &Program,
) -> Json {
    let skip = member.machine.map_or(0, |m| m.state);
    let role = member.machine.map(|m| m.role);
    let unsafe_i64 = |ty: &Type, v: &Value| {
        *ty == Type::Int(Width::I64) && matches!(v, Value::Int(n) if n.abs() > SAFE)
    };
    let own = &member.params[skip..];
    let mut names: interpret::Names = Vec::new();
    if role != Some(Role::Init) {
        names.extend(interpret::fields(member, state));
        if machine
            .state
            .iter()
            .zip(state)
            .any(|((_, ty), v)| unsafe_i64(ty, v))
            || !matches!(interpret::broken_invariant(member, state), Ok(None))
        {
            return json!({"error": "RangeError"});
        }
    }
    names.extend(own.iter().map(|(n, _)| n.clone()).zip(args.iter().cloned()));
    if own.iter().zip(args).any(|((_, ty), v)| unsafe_i64(ty, v)) {
        return json!({"error": "RangeError"});
    }
    // A machine's clauses call no function.
    match interpret::broken_requires(member, &names, &[]) {
        Ok(Some(_)) => return json!({"error": "RangeError"}),
        Ok(None) => {}
        Err(reason) => panic!("{}: requires can't be evaluated: {reason}", member.name),
    }
    if role == Some(Role::Observer) {
        return match interpret::result(member, &names, functions, None) {
            Ok(result) if unsafe_i64(&member.ret, &result) => json!({"error": "RangeError"}),
            Ok(result) => json!({"ok": to_json(&result, &member.ret, program)}),
            Err(reason) => panic!("{}: no result for an admitted state: {reason}", member.name),
        };
    }
    match interpret::transition(member, &names, functions, None) {
        Ok(next)
            if machine
                .state
                .iter()
                .zip(&next)
                .any(|((_, ty), v)| unsafe_i64(ty, v)) =>
        {
            json!({"error": "RangeError"})
        }
        Ok(next) => json!({"ok": state_json(machine, &next, program)}),
        Err(reason) => panic!("{}: no state for an admitted state: {reason}", member.name),
    }
}

fn conformance() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance")
}

/// Each case file alone, each folder of `programs`, each `src` folder of
/// `typescript` and the run cases that can only be built as libraries.
pub(crate) fn programs() -> Vec<(String, Vec<(String, String)>)> {
    let read = |path: &Path| std::fs::read_to_string(path).expect("readable");
    // A checked folder holds a ledger in `.accord`, which is no source.
    let entries = |dir: PathBuf, folders: bool| -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = std::fs::read_dir(dir)
            .expect("a conformance folder")
            .map(|e| e.expect("an entry").path())
            .filter(|p| {
                if folders {
                    p.is_dir() && !p.ends_with(".accord")
                } else {
                    p.is_file() && p.extension().is_some_and(|e| e == "accord")
                }
            })
            .collect();
        all.sort();
        all
    };
    let folder = |dir: &Path| -> Vec<(String, String)> {
        entries(dir.to_path_buf(), false)
            .into_iter()
            .map(|p| {
                (
                    p.file_name()
                        .expect("a name")
                        .to_string_lossy()
                        .into_owned(),
                    read(&p),
                )
            })
            .collect()
    };
    let mut found = Vec::new();
    for path in entries(conformance().join("cases"), false) {
        let name = path
            .file_name()
            .expect("a name")
            .to_string_lossy()
            .into_owned();
        found.push((name.clone(), vec![(name, read(&path))]));
    }
    for dir in entries(conformance().join("programs"), true) {
        found.push((dir.display().to_string(), folder(&dir)));
    }
    for dir in entries(conformance().join("typescript"), true) {
        found.push((dir.display().to_string(), folder(&dir.join("src"))));
    }
    // The executable tests check that these entry points are refused.
    // They still build as modules, and native code can call their functions.
    for case in ["no-main", "main-signature"] {
        let dir = conformance().join("run").join(case);
        found.push((dir.display().to_string(), folder(&dir)));
    }
    found
}

/// Typechecks every module under `root` with the compiler `ACCORD_TSC`
/// names, under the settings in `scripts/typecheck`, when it names one: Node
/// strips types without checking them. CI names it.
fn typecheck(root: &Path) {
    let Ok(tsc) = std::env::var("ACCORD_TSC") else {
        return;
    };
    let settings = conformance().join("../scripts/typecheck/tsconfig.json");
    assert!(settings.is_file(), "{} exists", settings.display());
    let config = json!({
        "extends": settings.display().to_string(),
        "include": ["**/*.ts"],
    });
    let config_path = root.join("tsconfig.json");
    std::fs::write(&config_path, config.to_string()).expect("written");
    let output = Command::new(&tsc)
        .arg("-p")
        .arg(&config_path)
        .output()
        .unwrap_or_else(|error| panic!("`{tsc}` runs: {error}"));
    assert!(
        output.status.success(),
        "the generated modules don't typecheck:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

/// A conformance program as `accord build` checks it, with its check's
/// report: proved once, for both differential tests.
pub(crate) struct Checked {
    pub(crate) name: String,
    pub(crate) program: Program,
    pub(crate) names: Vec<String>,
    pub(crate) report: crate::Report,
}

impl Checked {
    pub(crate) fn builds_typescript(&self) -> bool {
        self.report.permits_execution() && super::check_writable(&self.program, &self.names).is_ok()
    }

    /// Require full parity for the shared subset. The native test still
    /// compares every callable function in a mixed program.
    pub(crate) fn native_matches_typescript(&self) -> bool {
        self.builds_typescript() && !uses_non_native_values(&self.program)
    }
}

/// Keep this independent of the native writer's success or failure. Its
/// documented exclusions include Rat, maps, sets and list-building forms.
fn uses_non_native_values(program: &Program) -> bool {
    fn ty(t: &Type) -> bool {
        match t {
            Type::Rat | Type::Map(..) | Type::Set(_) => true,
            Type::List(element) => ty(element),
            _ => false,
        }
    }
    fn expr(e: &crate::syntax::Expr) -> bool {
        use crate::syntax::Expr;
        matches!(e, Expr::Keyed(..) | Expr::Build(..) | Expr::Rational(..))
            || e.children().into_iter().any(expr)
    }
    let types = program
        .records
        .iter()
        .flat_map(|r| r.fields.iter().map(|(_, t)| t))
        .chain(
            program
                .enums
                .iter()
                .flat_map(|e| e.fields.iter().flatten().map(|(_, t)| t)),
        )
        .chain(
            program
                .functions
                .iter()
                .flat_map(|f| f.params.iter().map(|(_, t)| t).chain([&f.ret])),
        );
    let bodies = program.functions.iter().flat_map(|f| {
        let body: Vec<&crate::syntax::Expr> = match &f.body {
            crate::syntax::Body::Expr(e) => vec![e],
            crate::syntax::Body::Decide(rows, _) => rows
                .iter()
                .flat_map(|r| r.condition.iter().chain([&r.result]))
                .collect(),
            crate::syntax::Body::Runtime | crate::syntax::Body::Fold(_) => Vec::new(),
        };
        body.into_iter().chain(f.clauses.iter().map(|c| &c.expr))
    });
    types.into_iter().any(ty) || bodies.into_iter().any(expr)
}

/// Functions called by the Node runner. Native-only calls must not advance
/// the sequence of inputs shared with these functions.
pub(crate) fn sampled_in_node(function: &Function) -> bool {
    super::exported(function) && function.public && !super::expr::suspends(function)
}

/// Each program `programs` finds, checked, or its name when it doesn't
/// check. The checks run once per test process.
pub(crate) fn checked() -> &'static [Result<Checked, String>] {
    static CHECKED: OnceLock<Vec<Result<Checked, String>>> = OnceLock::new();
    CHECKED.get_or_init(|| {
        let solvers =
            Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
        with_solver_pairs(&programs(), |(name, files)| {
            // A solver timeout must not quietly remove a positive case
            // from both backends. Use the fixture's independent expectation.
            let expected = (Path::new(name).is_absolute() && Path::new(name).join("out").is_dir())
                || files.iter().all(|(_, source)| {
                    source
                        .lines()
                        .next()
                        .and_then(|line| line.strip_prefix("// expect:"))
                        .is_some_and(|list| {
                            list.split(',')
                                .all(|item| matches!(item.trim(), "" | "proved" | "passed"))
                        })
                });
            let root = Path::new(name);
            let sources = if root.is_absolute() && root.join(crate::MANIFEST).is_file() {
                crate::load(root).expect("load program and its dependencies")
            } else {
                crate::Sources::files(files.clone())
            };
            let (program, names) = crate::package::program_of(&sources).map_err(|diagnostic| {
                assert!(!expected, "{name}: {}", diagnostic.message);
                name.clone()
            })?;
            let report = crate::report(&program, None, &names, &solvers);
            assert!(
                !expected || report.permits_execution(),
                "{name}: expected every obligation proved and every example passed, first unproved outcome: {:?}",
                report.verdicts.iter().map(|v| &v.outcome).find(|o| !matches!(o, crate::Outcome::Proved { .. }))
            );
            Ok(Checked {
                name: name.clone(),
                program,
                names,
                report,
            })
        })
    })
}

/// Each program in `conformance/packages` whose root package is `main`, with
/// every package it imports, the standard library included, checked; or its
/// name when it doesn't load or check, as some are written not to.
fn package_programs() -> Vec<Result<Checked, String>> {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let mut roots: Vec<PathBuf> = std::fs::read_dir(conformance().join("packages"))
        .expect("conformance/packages")
        .map(|e| e.expect("an entry").path().join("main"))
        .filter(|p| p.is_dir())
        .collect();
    roots.sort();
    with_solver_pairs(&roots, |root| {
        let name = root.display().to_string();
        let sources = crate::package::load(root).map_err(|_| name.clone())?;
        let (program, names) = crate::package::program_of(&sources).map_err(|_| name.clone())?;
        let report = crate::report(&program, None, &names, &solvers);
        Ok(Checked {
            name,
            program,
            names,
            report,
        })
    })
}

/// The calls to make in Node for one program, written as modules in a
/// folder of its own under `root`, each with the interpreter's result. Its
/// inputs are seeded by its place, so they don't depend on which thread
/// takes it.
fn program_calls(
    root: &Path,
    index: usize,
    checked: &Checked,
) -> (Vec<Json>, Vec<(String, String, Json)>) {
    let Checked {
        name,
        program,
        names,
        report,
    } = checked;
    let mut seeded = Seeded::for_program(index);
    let (mut calls, mut wanted) = (Vec::new(), Vec::new());
    let dir = root.join(index.to_string());
    std::fs::create_dir_all(&dir).expect("a module folder");
    // An imported package's modules sit in a folder named after it.
    for (module, source) in super::modules(program, names, &report.openness) {
        let path = dir.join(module);
        std::fs::create_dir_all(path.parent().expect("a module's folder")).expect("a folder");
        std::fs::write(path, source).expect("written");
    }
    // A function with effects reads and writes the world, so it isn't
    // called with generated inputs; the run cases run those in Node.
    for function in program.functions.iter().filter(|f| sampled_in_node(f)) {
        let module = dir.join(format!(
            "{}.ts",
            names[function.file]
                .strip_suffix(".accord")
                .unwrap_or(&names[function.file])
        ));
        for args in inputs(program, report, function, &mut seeded) {
            let names: Vec<(String, Value)> = function
                .params
                .iter()
                .map(|(n, _)| n.clone())
                .zip(args.iter().cloned())
                .collect();
            let Some(want) = expected(function, &names, &program.functions, program) else {
                continue;
            };
            wanted.push((checked.name.clone(), function.name.clone(), want));
            calls.push(json!({
                "module": module.display().to_string(),
                "name": super::names::wrapper_name(&function.name),
                "args": args
                    .iter()
                    .zip(&function.params)
                    .map(|(a, (_, ty))| to_json(a, ty, program))
                    .collect::<Vec<_>>(),
            }));
        }
    }
    for machine in program.machines.iter().filter(|m| m.public) {
        let module = dir.join(format!(
            "{}.ts",
            names[machine.file]
                .strip_suffix(".accord")
                .unwrap_or(&names[machine.file])
        ));
        let callable = machine.functions(&program.functions);
        for member in machine.members() {
            let reads = member.machine.is_some_and(|m| m.role != Role::Init);
            for (state, args) in member_inputs(program, machine, member, &mut seeded) {
                wanted.push((
                    name.clone(),
                    member.name.clone(),
                    expected_member(machine, member, &state, &args, &callable, program),
                ));
                let mut given: Vec<Json> = Vec::new();
                if reads {
                    given.push(state_json(machine, &state, program));
                }
                let own = &member.params[member.machine.map_or(0, |m| m.state)..];
                given.extend(
                    args.iter()
                        .zip(own)
                        .map(|(a, (_, ty))| to_json(a, ty, program)),
                );
                calls.push(json!({
                    "module": module.display().to_string(),
                    "name": super::names::wrapper_name(&member.name),
                    "args": given,
                }));
            }
        }
    }
    (calls, wanted)
}

#[test]
fn generated_modules_agree_with_the_interpreter() {
    let root = std::env::temp_dir().join(format!("accord-differential-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("a temporary folder");
    std::fs::write(root.join("package.json"), "{\"type\":\"module\"}\n").expect("written");
    let packages = package_programs();
    assert!(
        packages
            .iter()
            .flatten()
            .any(|c| c.names.iter().any(|n| n.starts_with("std/")) && c.builds_typescript()),
        "no package program that imports the standard library was built"
    );
    let chosen: Vec<(usize, &Checked)> = checked()
        .iter()
        .chain(&packages)
        .enumerate()
        .filter_map(|(index, checked)| Some((index, checked.as_ref().ok()?)))
        // What `accord build` refuses, it never writes.
        .filter(|(_, c)| c.builds_typescript())
        .collect();
    let built = chosen.len();
    let (mut calls, mut wanted) = (Vec::new(), Vec::new());
    for (some, more) in in_parallel(&chosen, threads(), |&(index, checked)| {
        program_calls(&root, index, checked)
    }) {
        calls.extend(some);
        wanted.extend(more);
    }
    assert!(built > 0, "no program built");
    let (met, unjudged) = (
        ENSURES.met.load(Ordering::Relaxed),
        ENSURES.unjudged.load(Ordering::Relaxed),
    );
    // The samples are an observation beside the proofs; none is skipped
    // without being counted.
    assert!(met > 0, "no sampled result was held to an `ensures`");
    eprintln!("{met} sampled results met every proved `ensures`; {unjudged} too deep to judge");
    compare_modules(root, built, calls, wanted);
}

#[test]
fn keyed_modules_agree_with_the_interpreter() {
    let root = std::env::temp_dir().join(format!("accord-keyed-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("a temporary folder");
    std::fs::write(root.join("package.json"), r#"{"type":"module"}"#).expect("written");
    let solvers = Solvers::from_env().expect("solvers");
    let cases = ["typescript/maps/src", "packages/standard/main"];
    let (mut calls, mut wanted) = (Vec::new(), Vec::new());
    for (index, case) in cases.iter().enumerate() {
        let sources = crate::load(&conformance().join(case)).expect("load keyed fixture");
        let (program, names) = crate::package::program_of(&sources).expect("checked fixture");
        let report = crate::report(&program, None, &names, &solvers);
        let checked = Checked {
            name: case.to_string(),
            program,
            names,
            report,
        };
        assert!(checked.builds_typescript(), "{case}");
        let (some, more) = program_calls(&root, index, &checked);
        assert!(!some.is_empty(), "{case}");
        calls.extend(some);
        wanted.extend(more);
    }
    compare_modules(root, cases.len(), calls, wanted);
}

#[test]
fn rational_modules_agree_with_the_interpreter() {
    let root = std::env::temp_dir().join(format!("accord-rationals-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("a temporary folder");
    std::fs::write(root.join("package.json"), r#"{"type":"module"}"#).expect("written");
    let solvers = Solvers::from_env().expect("solvers");
    let cases = ["rat", "rat-values", "rat-operators"];
    let (mut calls, mut wanted) = (Vec::new(), Vec::new());
    for (index, case) in cases.iter().enumerate() {
        let name = format!("{case}.accord");
        let source =
            std::fs::read_to_string(conformance().join("cases").join(&name)).expect("case");
        let sources = crate::Sources::files(vec![(name.clone(), source)]);
        let (program, names) = crate::package::program_of(&sources).expect("checked rational case");
        let report = crate::report(&program, None, &names, &solvers);
        let checked = Checked {
            name,
            program,
            names,
            report,
        };
        assert!(checked.builds_typescript(), "{}", checked.name);
        let (some, more) = program_calls(&root, index, &checked);
        assert!(!some.is_empty(), "{}", checked.name);
        calls.extend(some);
        wanted.extend(more);
    }
    let script = r#"
        import assert from "node:assert/strict";
        import { rounded } from "./1/rat-values.ts";
        assert.throws(() => rounded({num: 1, den: 2}), TypeError);
        assert.throws(() => rounded({num: 1n, den: 2n, extra: 0}), TypeError);
        for (const den of [0n, -1n, 4n]) {
          assert.throws(() => rounded({num: 2n, den}), RangeError);
        }
        let reads = 0;
        assert.equal(rounded({num: 1n, get den() { return ++reads === 1 ? 8n : 0n; }}), "0.12");
        assert.equal(reads, 1);
    "#;
    let node = std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".into());
    let result = Command::new(node)
        .current_dir(&root)
        .args([
            "--experimental-strip-types",
            "--input-type=module",
            "-e",
            script,
        ])
        .output()
        .expect("Node runs");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    compare_modules(root, cases.len(), calls, wanted);
}

fn compare_modules(
    root: PathBuf,
    built: usize,
    calls: Vec<Json>,
    wanted: Vec<(String, String, Json)>,
) {
    typecheck(&root);
    let runner = root.join("runner.mjs");
    std::fs::write(&runner, RUNNER).expect("written");
    let calls_file = root.join("calls.json");
    std::fs::write(&calls_file, Json::Array(calls.clone()).to_string()).expect("written");
    let node = std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".to_string());
    let output = Command::new(&node)
        .arg("--experimental-strip-types")
        .arg(&runner)
        .arg(&calls_file)
        .output()
        .unwrap_or_else(|error| panic!("`{node}` runs (Node 22.6 or later): {error}"));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let got: Vec<Json> = serde_json::from_slice(&output.stdout).expect("the runner's JSON");
    assert_eq!(got.len(), wanted.len());
    let differing: Vec<String> = wanted
        .iter()
        .zip(&got)
        .zip(&calls)
        .filter(|(((.., want), got), _)| want != *got)
        .map(|(((program, function, want), got), call)| {
            format!(
                "{program}: {function}({}): want {want}, got {got}",
                call["args"]
            )
        })
        .take(20)
        .collect();
    assert!(
        differing.is_empty(),
        "{} programs, {} calls:\n{}",
        built,
        wanted.len(),
        differing.join("\n")
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// The check of sampled results finds a result an `ensures` doesn't allow,
/// and counts one it does. Neither function here is proved: the check reads
/// only the clauses and the interpreter.
#[test]
fn a_sampled_result_that_breaks_an_ensures_is_reported() {
    let check = |ensures: &str| {
        let source = format!("fn f(x: i32) -> i32\n    ensures {ensures}\n{{\n    x\n}}\n");
        let mut program = crate::syntax::parse(&source).expect("parses");
        crate::check::check(&mut program, &[]).expect("checks");
        let names = vec![("x".to_string(), Value::Int(1))];
        let function = &program.functions[0];
        let result = interpret::result(function, &names, &program.functions, None).unwrap();
        let observed = Observed {
            met: AtomicUsize::new(0),
            unjudged: AtomicUsize::new(0),
        };
        let outcome = observed.observe(function, &names, &result, &program.functions);
        (outcome, observed.met.into_inner())
    };
    let (broken, met) = check("result > x");
    let broken = broken.expect_err("a result equal to x breaks `result > x`");
    assert!(
        broken.contains("the proved `ensures result > x` fails"),
        "{broken}"
    );
    assert_eq!(met, 0);
    assert_eq!(check("result == x"), (Ok(()), 1));
}

const RUNNER: &str = r#"import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

// A `Bytes` travels as `{"$bytes": [...]}`, which JSON can hold.
const revive = (key, value) => value?.$bigint !== undefined ? BigInt(value.$bigint) :
  value !== null && typeof value === "object" && Array.isArray(value.$bytes) ? new Uint8Array(value.$bytes) : value;
const encode = (key, value) => typeof value === "bigint" ? { $bigint: String(value) } : (value instanceof Uint8Array ? { $bytes: Array.from(value) } : value);

const calls = JSON.parse(readFileSync(process.argv[2], "utf8"), revive);
const results = [];
for (const call of calls) {
  const module = await import(pathToFileURL(call.module).href);
  try {
    results.push({ ok: module[call.name](...call.args) });
  } catch (error) {
    results.push({ error: error.constructor.name });
  }
}
process.stdout.write(JSON.stringify(results, encode));
"#;
