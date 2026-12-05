//! Native code compared with the interpreter, beyond what `accord build`
//! writes.
//!
//! Every exported function of a conformance program that native code
//! builds, whose program is proved, is called natively through a generated
//! entry point on the inputs the TypeScript differential test uses, and
//! each result is compared with the interpreter's. An input that breaks the
//! function's `requires` isn't compared: native code checks `requires` only
//! at `main`'s boundary. An input that needs more calls inside one another
//! than a run holds isn't compared either, as in the TypeScript test.
//!
//! The cases in `conformance/native` marked `unproved` are built without
//! their proof, which `accord build` would refuse, and run: each check the
//! compiled code makes must stop the run as the interpreter does.
//!
//! These tests need clang, found as `accord build` finds it; without one
//! they say so and pass, except in CI (`CI` set), where they fail.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::ir::{Module, Ty, elements, lower};
use super::{Clang, Native, ir, link};
use crate::interpret::{self, Value};
use crate::syntax::{Function, Program};
use crate::typescript::differential::inputs::{Seeded, inputs};
use crate::typescript::differential::programs;
use crate::{Solvers, Sources};

fn clang() -> Option<Clang> {
    match Clang::from_env() {
        Ok(clang) => Some(clang),
        Err(why) => {
            assert!(
                std::env::var_os("CI").is_none(),
                "CI must have a clang: {why}"
            );
            eprintln!("native tests skipped: {why}");
            None
        }
    }
}

/// A fresh temporary folder named after `what`.
fn scratch(what: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("accord-native-{what}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    dir
}

/// Writes `ir` in `dir`, links it and runs it: its exit code, standard
/// output and standard error.
fn compile_and_run(clang: &Clang, dir: &Path, ir: &str) -> (Option<i32>, String, String) {
    let source = dir.join("main.ll");
    let executable = dir.join(format!("main{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&source, ir).expect("written");
    if let Err(words) = link(clang, &source, &executable) {
        panic!("{} doesn't build: {words}", source.display());
    }
    let ran = Command::new(&executable)
        .output()
        .expect("the executable runs");
    (
        ran.status.code(),
        String::from_utf8(ran.stdout).expect("UTF-8 output"),
        String::from_utf8(ran.stderr).expect("UTF-8 errors"),
    )
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

#[test]
fn unproved_cases_stop_as_the_interpreter_does() {
    let Some(clang) = clang() else { return };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/native");
    let mut cases: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("conformance/native")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.join("unproved").is_file())
        .collect();
    cases.sort();
    assert!(!cases.is_empty(), "no unproved cases");
    for case in cases {
        let name = case
            .file_name()
            .expect("a name")
            .to_string_lossy()
            .into_owned();
        let source = read(&case.join("main.accord"));
        let sources = Sources::files(vec![("main.accord".to_string(), source)]);
        let Native {
            program,
            functions,
            main,
            ..
        } = super::program(&sources).unwrap_or_else(|d| panic!("{name}: {}", d.message));
        let want = (
            read(&case.join("exit")).trim().parse::<i32>().ok(),
            read(&case.join("stdout")),
            read(&case.join("stderr")),
        );
        // The interpreter, run as `accord run` would run it if it were
        // proved: `main` on no arguments.
        let entry = program.functions.iter().find(|f| f.name == "main");
        let entry = entry.expect("a main");
        let given = vec![(entry.params[0].0.clone(), Value::list(Vec::new()))];
        let interpreted = match interpret::execute(entry, &given, &program.functions, None) {
            Ok(value) => panic!("{name}: the interpreter gives {}", value.source()),
            Err(reason) => (Some(4), String::new(), format!("main.accord: {reason}\n")),
        };
        assert_eq!(
            interpreted, want,
            "{name} (interpreter): exit, stdout, stderr"
        );
        let dir = scratch(&name);
        let native = compile_and_run(&clang, &dir, &ir("main.accord", &functions, &main));
        assert_eq!(native, want, "{name} (native): exit, stdout, stderr");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Each scalar inside `value`, of type `ty`, with the indices that reach
/// it in its struct and its type, in the struct's order: a variant's
/// place, then every variant's fields, those of the variants it isn't zero.
fn leaves(
    value: Option<&Value>,
    ty: Ty,
    program: &Program,
    path: &[usize],
) -> Vec<(Vec<usize>, Ty, String)> {
    let scalar = |text: String| vec![(path.to_vec(), ty, text)];
    let inner = |at: usize, value: Option<&Value>, ty: Ty| {
        let mut deeper = path.to_vec();
        deeper.push(at);
        leaves(value, ty, program, &deeper)
    };
    match (ty, value) {
        (Ty::Record(index), _) => {
            let fields = match value {
                Some(Value::Record(_, fields)) => Some(fields),
                _ => None,
            };
            elements(ty, program)
                .into_iter()
                .enumerate()
                .flat_map(|(at, part)| {
                    let name = &program.records[index].fields[at].0;
                    let field =
                        fields.and_then(|f| f.iter().find(|(n, _)| n == name).map(|(_, v)| v));
                    inner(at, field, part)
                })
                .collect()
        }
        (Ty::Variant(index), _) => {
            let e = &program.enums[index];
            let (variant, fields) = match value {
                Some(Value::Variant(_, variant, fields)) => (Some(variant), Some(fields)),
                _ => (None, None),
            };
            let place = variant.and_then(|v| e.variants.iter().position(|n| n == v));
            let mut out = inner(
                0,
                place.map(|p| Value::Int(p as i128)).as_ref(),
                Ty::Int(crate::syntax::Width::I32),
            );
            let mut at = 1;
            for (slot, declared) in e.fields.iter().enumerate() {
                for (name, field_ty) in declared {
                    let part = super::ir::lower(field_ty, program).expect("lowered with its enum");
                    let field = (place == Some(slot))
                        .then(|| {
                            fields.and_then(|f| f.iter().find(|(n, _)| n == name).map(|(_, v)| v))
                        })
                        .flatten();
                    out.extend(inner(at, field, part));
                    at += 1;
                }
            }
            out
        }
        (_, None) => scalar(ty.zero().to_string()),
        (_, Some(Value::Bool(b))) => scalar(b.to_string()),
        (_, Some(Value::Int(n))) => scalar(n.to_string()),
        (_, Some(Value::Variant(owner, variant, _))) => {
            let e = program.enums.iter().find(|e| e.name == *owner);
            let tag = e.and_then(|e| e.variants.iter().position(|v| v == variant));
            scalar(tag.expect("a declared variant").to_string())
        }
        (_, Some(other)) => unreachable!("native code holds no `{}` yet", other.source()),
    }
}

/// `value`, of type `ty`, as an LLVM constant.
fn constant(value: &Value, ty: Ty, program: &Program) -> String {
    let parts = elements(ty, program);
    if parts.is_empty() {
        return leaves(Some(value), ty, program, &[]).remove(0).2;
    }
    // A struct constant: each element typed, built from the same leaves.
    fn build(
        ty: Ty,
        program: &Program,
        leaves: &mut std::vec::IntoIter<(Vec<usize>, Ty, String)>,
    ) -> String {
        let parts = elements(ty, program);
        if parts.is_empty() {
            return leaves.next().expect("a leaf per scalar").2;
        }
        let inner: Vec<String> = parts
            .into_iter()
            .map(|part| format!("{} {}", part.llvm(), build(part, program, leaves)))
            .collect();
        format!("{{ {} }}", inner.join(", "))
    }
    build(
        ty,
        program,
        &mut leaves(Some(value), ty, program, &[]).into_iter(),
    )
}

/// The functions of `program` the differential test calls: exported, run
/// as code with no effects, and built by native code.
fn callable(program: &Program) -> Vec<usize> {
    let scalar = |f: &Function| {
        f.params.iter().all(|(_, ty)| lower(ty, program).is_ok()) && lower(&f.ret, program).is_ok()
    };
    (0..program.functions.len())
        .filter(|&index| {
            let f = &program.functions[index];
            f.public
                && !f.spec
                && f.effects.is_empty()
                && f.machine.is_none()
                && !f.is_runtime()
                && scalar(f)
                && Module::new(program).function(index).is_ok()
        })
        .collect()
}

/// The programs in `conformance/native` that `accord build` writes.
fn native_cases() -> Vec<(String, Vec<(String, String)>)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/native");
    let mut cases: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("conformance/native")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.join("exit").is_file() && !path.join("unproved").is_file())
        .collect();
    cases.sort();
    cases
        .into_iter()
        .map(|case| {
            let source = read(&case.join("main.accord"));
            (
                case.display().to_string(),
                vec![("main.accord".to_string(), source)],
            )
        })
        .collect()
}

#[test]
fn exported_functions_agree_with_the_interpreter() {
    let Some(clang) = clang() else { return };
    let solvers = Solvers::from_env().expect("Z3 and cvc5 are available");
    let mut seeded = Seeded(5);
    let (mut built, mut compared) = (0, 0);
    for (index, (name, files)) in programs().into_iter().chain(native_cases()).enumerate() {
        let Ok((program, names)) = crate::package::program_of(&Sources::files(files)) else {
            continue;
        };
        let chosen = callable(&program);
        if chosen.is_empty() {
            continue;
        }
        let report = crate::report(&program, None, &names, &solvers);
        if !crate::typescript::proved(&report) {
            continue;
        }
        let mut module = Module::new(&program);
        let mut calls = Vec::new();
        for &at in &chosen {
            let function = &program.functions[at];
            let symbol = module.function(at).expect("built above");
            let types: Vec<Ty> = function
                .params
                .iter()
                .map(|(_, ty)| lower(ty, &program).expect("chosen above"))
                .collect();
            let ret = lower(&function.ret, &program).expect("chosen above");
            for args in inputs(&program, &report, function, &mut seeded) {
                let given: Vec<(String, Value)> = function
                    .params
                    .iter()
                    .map(|(n, _)| n.clone())
                    .zip(args.iter().cloned())
                    .collect();
                if !matches!(
                    interpret::broken_requires(function, &given, &program.functions),
                    Ok(None)
                ) {
                    continue;
                }
                let want = match interpret::execute(function, &given, &program.functions, None) {
                    Ok(value) => value,
                    Err(reason) if interpret::too_deep(&reason) => continue,
                    Err(reason) => panic!("{name}: {}: no result: {reason}", function.name),
                };
                let shown: Vec<String> = args.iter().map(Value::source).collect();
                let words = format!(
                    "`{}({})` doesn't give {}",
                    function.name,
                    shown.join(", "),
                    want.source()
                );
                let operands: Vec<String> = args
                    .iter()
                    .zip(&types)
                    .map(|(a, ty)| format!("{} {}", ty.llvm(), constant(a, *ty, &program)))
                    .collect();
                let message = module.message(&words);
                calls.push((
                    format!("{ret} {symbol}({})", operands.join(", "), ret = ret.llvm()),
                    ret,
                    leaves(Some(&want), ret, &program, &[]),
                    message,
                ));
            }
        }
        if calls.is_empty() {
            continue;
        }
        built += 1;
        compared += calls.len();
        let mut entry =
            String::from("define internal i32 @accord.differential(ptr %args) {\nstart:\n");
        for (k, (call, ret, want, (constant, length))) in calls.iter().enumerate() {
            entry.push_str(&format!("  %r.{k} = call {call}\n"));
            let mut all = "true".to_string();
            for (j, (path, ty, value)) in want.iter().enumerate() {
                let read = if path.is_empty() {
                    format!("%r.{k}")
                } else {
                    let indices: Vec<String> = path.iter().map(usize::to_string).collect();
                    entry.push_str(&format!(
                        "  %v.{k}.{j} = extractvalue {} %r.{k}, {}\n",
                        ret.llvm(),
                        indices.join(", ")
                    ));
                    format!("%v.{k}.{j}")
                };
                entry.push_str(&format!(
                    "  %e.{k}.{j} = icmp eq {} {read}, {value}\n  %a.{k}.{j} = and i1 {all}, %e.{k}.{j}\n",
                    ty.llvm()
                ));
                all = format!("%a.{k}.{j}");
            }
            entry.push_str(&format!(
                "  br i1 {all}, label %next.{k}, label %bad.{k}\nbad.{k}:\n  call void @accord_stop(ptr {constant}, i64 {length})\n  ret i32 1\nnext.{k}:\n"
            ));
        }
        entry.push_str("  ret i32 0\n}\n");
        let functions = format!("{}\n{entry}", module.finish());
        let dir = scratch(&format!("differential-{index}"));
        let got = compile_and_run(&clang, &dir, &ir(&name, &functions, "@accord.differential"));
        assert_eq!(
            got,
            (Some(0), String::new(), String::new()),
            "{name}: native code disagrees with the interpreter; the IR is in {}",
            dir.display()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    assert!(built > 0, "no program compared");
    eprintln!("{built} programs, {compared} calls compared natively");
}
