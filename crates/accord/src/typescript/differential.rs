//! Differential testing: every program in `conformance` that builds is
//! written as TypeScript, run in Node with type stripping, and compared with
//! the interpreter on the same inputs. Agreement on these inputs is evidence
//! the code generator is right, not a proof.
//!
//! The inputs are those `crate::differential` generates for both
//! differential tests.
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
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value as Json, json};

use super::expr::camel;
use crate::Solvers;
use crate::differential::inputs::{SAFE, Seeded, inputs, member_inputs};
use crate::differential::{
    Checked, assert_refused_never_run, checked, conformance, package_programs, sampled_in_node,
};
use crate::interpret::{self, Value};
use crate::parallel::{case_workers, in_parallel};
use crate::syntax::{ClauseKind, Function, Machine, Program, Role, Type, Width};

/// The type of `field` among `fields`.
fn field_type<'a>(fields: &'a [(String, Type)], field: &str) -> &'a Type {
    let found = fields.iter().find(|(f, _)| f == field);
    &found.expect("a field its type declares").1
}

/// `value`, of type `ty`, as the JSON the runner reads. A `Bytes` is
/// `{"$bytes": [...]}`, which the runner turns into a `Uint8Array` and back:
/// JSON has no such value, and no Accord name holds a `$`.
pub(crate) fn to_json(value: &Value, ty: &Type, program: &Program) -> Json {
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

/// These counts describe interpreter samples, never solver outcomes.
struct Observed {
    met: AtomicUsize,
    unjudged: AtomicUsize,
}

static ENSURES: Observed = Observed::new();
static CALLEES: Observed = Observed::new();
static STATES: Observed = Observed::new();
static SKIPPED: AtomicUsize = AtomicUsize::new(0);

impl Observed {
    const fn new() -> Self {
        Self {
            met: AtomicUsize::new(0),
            unjudged: AtomicUsize::new(0),
        }
    }

    fn report(&self, what: &str) {
        let met = self.met.load(Ordering::Relaxed);
        let unjudged = self.unjudged.load(Ordering::Relaxed);
        assert!(met > 0, "no sampled {what} checked");
        eprintln!(
            "{what}: {met} sampled results met their claims, {unjudged} skipped at interpreter limits"
        );
    }

    fn observe(
        &self,
        function: &Function,
        names: &[(String, Value)],
        result: &Value,
        functions: &[Function],
    ) -> Result<(), String> {
        let transition = function.machine.is_some_and(|m| m.role != Role::Observer);
        let kind = if transition {
            ClauseKind::Invariant
        } else {
            ClauseKind::Ensures
        };
        if !function.clauses.iter().any(|c| c.kind == kind) {
            return Ok(());
        }
        let broken = if transition {
            let Value::List(next) = result else {
                unreachable!("a transition returns its fields")
            };
            interpret::broken_invariant(function, next)
        } else {
            interpret::broken_ensures(function, names, result, functions)
        };
        let call = || {
            let args = names
                .iter()
                .map(|(n, v)| format!("{n}: {}", v.source()))
                .collect::<Vec<_>>();
            format!("{}({})", function.name, args.join(", "))
        };
        match broken {
            Ok(None) => {
                self.met.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            Ok(Some(clause)) => Err(format!(
                "{} returned {}, breaking `{clause}`",
                call(),
                result.source()
            )),
            Err(reason) if interpret::too_deep(&reason) || interpret::too_long(&reason) => {
                self.unjudged.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            Err(reason) => Err(format!("{}: can't evaluate claim: {reason}", call())),
        }
    }
}

/// Use a fresh budget for each admitted input. The nested calls share
/// that budget, while checking their claims consumes none of it.
fn sample(
    program_name: &str,
    machine: Option<&Machine>,
    function: &Function,
    names: &interpret::Names,
    functions: &[Function],
) -> Option<Value> {
    let context = || match machine {
        Some(machine) => format!("{program_name}: {}", machine.name),
        None => program_name.to_string(),
    };
    let mut budget = interpret::Budget::new(interpret::MAX_STEPS);
    budget.check_return =
        Some(|f, args, value, functions| CALLEES.observe(f, args, value, functions));
    match interpret::execute(function, names, functions, Some(&budget)) {
        Ok(value) => {
            let observed = if function.machine.is_some_and(|m| m.role != Role::Observer) {
                &STATES
            } else {
                &ENSURES
            };
            observed
                .observe(function, names, &value, functions)
                .unwrap_or_else(|failure| panic!("{}: {failure}", context()));
            Some(value)
        }
        Err(reason) if interpret::too_deep(&reason) || interpret::too_long(&reason) => {
            SKIPPED.fetch_add(1, Ordering::Relaxed);
            None
        }
        Err(reason) => panic!(
            "{}: {reason} (sampling {} on {names:?})",
            context(),
            function.name
        ),
    }
}

/// What the generated function must do for `names`; `None` when the
/// interpreter needs more calls inside one another than it runs.
fn expected(
    program_name: &str,
    function: &Function,
    names: &interpret::Names,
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
    match interpret::broken_requires(function, names, &program.functions) {
        Ok(Some(_)) => return Some(json!({"error": "RangeError"})),
        Ok(None) => {}
        Err(reason) => panic!(
            "{program_name}: {}: requires can't be evaluated: {reason}",
            function.name
        ),
    }
    let result = sample(program_name, None, function, names, &program.functions)?;
    if holds_unsafe(&result) {
        Some(json!({"error": "RangeError"}))
    } else {
        Some(json!({"ok": to_json(&result, &function.ret, program)}))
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
    program_name: &str,
    machine: &Machine,
    member: &Function,
    state: &[Value],
    args: &[Value],
    functions: &[Function],
    program: &Program,
) -> Option<Json> {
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
            || interpret::broken_invariant(member, state)
                .unwrap_or_else(|reason| {
                    panic!(
                        "{program_name}: {}: {}: can't check state {state:?}: {reason}",
                        machine.name, member.name
                    )
                })
                .is_some()
        {
            return Some(json!({"error": "RangeError"}));
        }
    }
    names.extend(own.iter().map(|(n, _)| n.clone()).zip(args.iter().cloned()));
    if own.iter().zip(args).any(|((_, ty), v)| unsafe_i64(ty, v)) {
        return Some(json!({"error": "RangeError"}));
    }
    // A machine's clauses call no function.
    match interpret::broken_requires(member, &names, &[]) {
        Ok(Some(_)) => return Some(json!({"error": "RangeError"})),
        Ok(None) => {}
        Err(reason) => panic!(
            "{program_name}: {}: {}: requires can't be evaluated: {reason}",
            machine.name, member.name
        ),
    }
    let result = sample(program_name, Some(machine), member, &names, functions)?;
    if holds_unsafe(&result) {
        return Some(json!({"error": "RangeError"}));
    }
    let value = if role == Some(Role::Observer) {
        to_json(&result, &member.ret, program)
    } else {
        let Value::List(next) = result else {
            unreachable!("a transition returns its fields")
        };
        state_json(machine, &next, program)
    };
    Some(json!({"ok": value}))
}

/// Typechecks every module under `root` with the compiler `ACCORD_TSC`
/// names, under the settings in `scripts/typecheck`, when it names one: Node
/// strips types without checking them. CI names it.
pub(crate) fn try_typecheck(root: &Path) -> Result<(), String> {
    let Ok(tsc) = std::env::var("ACCORD_TSC") else {
        return Ok(());
    };
    let settings = conformance().join("../scripts/typecheck/tsconfig.json");
    if !settings.is_file() {
        return Err(format!("{} does not exist", settings.display()));
    }
    let config = json!({
        "extends": settings.display().to_string(),
        "include": ["**/*.ts"],
    });
    let config_path = root.join("tsconfig.json");
    std::fs::write(&config_path, config.to_string()).map_err(|e| e.to_string())?;
    let output = Command::new(&tsc)
        .arg("-p")
        .arg(&config_path)
        .output()
        .map_err(|error| format!("`{tsc}` runs: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "the generated modules don't typecheck:\n{}",
            String::from_utf8_lossy(&output.stdout)
        ));
    }
    Ok(())
}

pub(crate) fn typecheck(root: &Path) {
    if let Err(err) = try_typecheck(root) {
        panic!("{err}");
    }
}

/// Also exercise emission on well-typed programs whose obligations prevent
/// a public build, just as native differential tests do for checked stops.
pub(crate) fn emit(program: &Program, names: &[String]) -> Vec<(String, String)> {
    super::modules(program, names, &[])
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
            let Some(want) = expected(name, function, &names, program) else {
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
            let qualified = format!("{}.{}", machine.name, member.name);
            let reads = member.machine.is_some_and(|m| m.role != Role::Init);
            for (state, args) in member_inputs(program, machine, member, &mut seeded) {
                let Some(want) =
                    expected_member(name, machine, member, &state, &args, &callable, program)
                else {
                    continue;
                };
                wanted.push((name.clone(), qualified.clone(), want));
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
    assert_refused_never_run();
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
    for (some, more) in in_parallel(&chosen, case_workers(), |&(index, checked)| {
        program_calls(&root, index, checked)
    }) {
        calls.extend(some);
        wanted.extend(more);
    }
    assert!(built > 0, "no program built");
    ENSURES.report("function and observer postconditions");
    CALLEES.report("callee postconditions");
    STATES.report("resulting state invariants");
    eprintln!(
        "{} admitted calls skipped at interpreter limits (sampling, not proof)",
        SKIPPED.load(Ordering::Relaxed)
    );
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
        let observed = Observed::new();
        let outcome = observed.observe(function, &names, &result, &program.functions);
        (outcome, observed.met.into_inner())
    };
    let (broken, met) = check("result > x");
    let broken = broken.expect_err("a result equal to x breaks `result > x`");
    assert!(
        broken.contains("f(x: 1) returned 1, breaking `ensures result > x`"),
        "{broken}"
    );
    assert_eq!(met, 0);
    assert_eq!(check("result == x"), (Ok(()), 1));
}

/// These bodies typecheck but deliberately violate their claims. Exercise
/// the same admission and execution paths as the proved corpus.
#[test]
#[should_panic(expected = "calls.accord: inner(x: 3) returned 0, breaking `ensures result == x`")]
fn a_sampled_private_callee_cannot_hide_behind_a_correct_caller() {
    let mut program = crate::syntax::parse(
        "fn inner(x: i32) -> i32 requires x > 0 ensures result == x { 0 }
         fn outer(y: i32) -> i32 ensures result == 1 { let ignored = inner(x: y) 1 }",
    )
    .unwrap();
    crate::check::check(&mut program, &[]).unwrap();
    expected(
        "calls.accord",
        &program.functions[1],
        &vec![("y".into(), Value::Int(3))],
        &program,
    );
}

#[test]
#[should_panic(
    expected = "gauge.accord: Gauge: set(level: 1, to: 2) returned [2], breaking `invariant bounded: level <= 1`"
)]
fn a_sampled_event_cannot_leave_an_admitted_state_outside_the_invariant() {
    let mut program = crate::syntax::parse(
        "machine Gauge {
            state { level: i32 }
            init start() { next { level: 1 } }
            event set(to: i32) requires to > 0 { next { level: to } }
            invariant bounded: level <= 1
        }",
    )
    .unwrap();
    crate::check::check(&mut program, &[]).unwrap();
    let machine = &program.machines[0];
    expected_member(
        "gauge.accord",
        machine,
        &machine.events[0],
        &[Value::Int(1)],
        &[Value::Int(2)],
        &[],
        &program,
    );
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
