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
//! Arguments on the heap are literals, and each result is let go once
//! compared, so the runtime's count of values alive at exit checks every
//! count the compiled functions made.
//!
//! The cases in `conformance/native` marked `unproved` are built without
//! their proof, which `accord build` would refuse, and run: each check the
//! compiled code makes must stop the run as the interpreter does.
//!
//! These tests need clang, found as `accord build` finds it; without one
//! they say so and pass, except in CI (`CI` set), where they fail.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::ir::{Helper, Module, Ty, counted, elements, lower};
use super::{Clang, Native, compile, ir};
use crate::interpret::{self, Value};
use crate::parallel::{half_the_threads, in_parallel, threads};
use crate::syntax::Program;
use crate::typescript::differential::inputs::{Seeded, inputs};
use crate::typescript::differential::{Checked, checked};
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

/// Writes `ir` in `dir`, links it and runs it there: its exit code,
/// standard output and standard error.
fn compile_and_run(clang: &Clang, dir: &Path, ir: &str) -> (Option<i32>, String, String) {
    compile_and_run_with(clang, dir, ir, &[])
}

/// [`compile_and_run`], passing clang `flags` as well.
fn compile_and_run_with(
    clang: &Clang,
    dir: &Path,
    ir: &str,
    flags: &[&str],
) -> (Option<i32>, String, String) {
    let source = dir.join("main.ll");
    let executable = dir.join(format!("main{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&source, ir).expect("written");
    if let Err(words) = compile(clang, &source, &executable, flags) {
        panic!("{} doesn't build: {words}", source.display());
    }
    let ran = Command::new(&executable)
        .current_dir(dir)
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

/// `value`, of type `ty`, as an LLVM constant: a value on the heap is a
/// literal, whose count of 0 the code it is passed to never changes.
fn constant(module: &mut Module, value: &Value, ty: &Ty, program: &Program) -> String {
    match (ty, value) {
        (Ty::Bool, Value::Bool(b)) => b.to_string(),
        (Ty::Int(_), Value::Int(n)) => n.to_string(),
        (Ty::Enum, Value::Variant(owner, variant, _)) => {
            let e = program.enums.iter().find(|e| e.name == *owner);
            let place = e.and_then(|e| e.variants.iter().position(|v| v == variant));
            place.expect("a declared variant").to_string()
        }
        (Ty::Text, Value::Text(text)) => module.text(text),
        (Ty::Bytes | Ty::List(_), Value::List(items)) => {
            let of = ty.items().expect("a list holds items");
            let parts: Vec<String> = items
                .iter()
                .map(|item| constant(module, item, &of, program))
                .collect();
            module.literal(&of, &parts)
        }
        (Ty::Record(_), Value::Record(_, fields)) => {
            let parts: Vec<String> = fields
                .iter()
                .zip(elements(ty, program))
                .map(|((_, field), part)| {
                    format!(
                        "{} {}",
                        part.llvm(),
                        constant(module, field, &part, program)
                    )
                })
                .collect();
            format!("{{ {} }}", parts.join(", "))
        }
        (Ty::Variant(index), Value::Variant(_, variant, fields)) => {
            let e = &program.enums[*index];
            let place = e.variants.iter().position(|v| v == variant);
            let place = place.expect("a declared variant");
            let mut parts = vec![format!("i32 {place}")];
            let mut types = elements(ty, program).into_iter().skip(1);
            for (slot, declared) in e.fields.iter().enumerate() {
                for (name, _) in declared {
                    let part = types.next().expect("an element per field");
                    let field = fields.iter().find(|(n, _)| n == name).map(|(_, v)| v);
                    let written = match field {
                        Some(field) if slot == place => constant(module, field, &part, program),
                        _ => part.zero().to_string(),
                    };
                    parts.push(format!("{} {written}", part.llvm()));
                }
            }
            format!("{{ {} }}", parts.join(", "))
        }
        (_, other) => unreachable!("`{}` isn't a value of {ty:?}", other.source()),
    }
}

/// The functions of `program` the differential test calls: exported, run
/// as code with no effects, and built by native code.
fn callable(program: &Program) -> Vec<usize> {
    (0..program.functions.len())
        .filter(|&index| left_out(program, index).is_none())
        .collect()
}

/// Why the function at `index` isn't called natively, if it isn't.
fn left_out(program: &Program, index: usize) -> Option<&'static str> {
    let f = &program.functions[index];
    let lowered =
        f.params.iter().all(|(_, ty)| lower(ty, program).is_ok()) && lower(&f.ret, program).is_ok();
    if !f.public {
        Some("not exported")
    } else if f.spec {
        Some("a spec function")
    } else if !f.effects.is_empty() {
        Some("effects")
    } else if f.machine.is_some() {
        Some("a machine's")
    } else if f.is_runtime() {
        Some("the runtime's")
    } else if !lowered {
        Some("a type native code doesn't lower")
    } else if Module::new(program).function(index).is_err() {
        Some("a construct native code doesn't build")
    } else {
        None
    }
}

/// Why no function of `program` is called natively: each reason its
/// functions are left out, once.
fn none_callable(program: &Program) -> String {
    let reasons: BTreeSet<&str> = (0..program.functions.len())
        .filter_map(|index| left_out(program, index))
        .collect();
    if reasons.is_empty() {
        "no function".to_string()
    } else {
        reasons.into_iter().collect::<Vec<_>>().join(", ")
    }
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
    // `conformance/native`'s cases, checked here; the other programs are
    // checked once for both differential tests.
    let cases = in_parallel(&native_cases(), half_the_threads(), |(name, files)| {
        let (program, names) =
            crate::package::program_of(&Sources::files(files.clone())).map_err(|_| name.clone())?;
        let report = crate::report(&program, None, &names, &solvers);
        Ok(Checked {
            name: name.clone(),
            program,
            names,
            report,
        })
    });
    let entries: Vec<(usize, &Result<Checked, String>)> =
        checked().iter().chain(&cases).enumerate().collect();
    let outcomes = in_parallel(&entries, threads(), |&(index, checked)| {
        compare(&clang, index, checked)
    });
    let (mut built, mut compared) = (0, 0);
    // Each program no call reached, by why: what this test leaves to
    // `tests/native.rs` and `tests/run.rs`, which build `main`.
    let mut skipped: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (outcome, (_, checked)) in outcomes.into_iter().zip(&entries) {
        match outcome {
            Ok(calls) => {
                built += 1;
                compared += calls;
            }
            Err(why) => {
                let name = match checked {
                    Ok(checked) => checked.name.clone(),
                    Err(name) => name.clone(),
                };
                skipped.entry(why).or_default().push(name);
            }
        }
    }
    assert!(built > 0, "no program compared");
    eprintln!("{built} programs, {compared} calls compared natively");
    for (why, names) in &skipped {
        eprintln!("{} programs not compared: {why}", names.len());
        for name in names {
            eprintln!("  {name}");
        }
    }
}

/// One program's functions called natively and compared with the
/// interpreter, in a scratch folder of its own: how many calls, or why none
/// was made. Its inputs are seeded by its place, so they don't depend on
/// which thread takes it.
fn compare(
    clang: &Clang,
    index: usize,
    checked: &Result<Checked, String>,
) -> Result<usize, String> {
    let Ok(Checked {
        name,
        program,
        report,
        ..
    }) = checked
    else {
        return Err("not checked".to_string());
    };
    let chosen = callable(program);
    if chosen.is_empty() {
        return Err(none_callable(program));
    }
    if !crate::typescript::proved(report) {
        return Err("not proved".to_string());
    }
    let mut seeded = Seeded(5 + index as u64);
    let mut module = Module::new(program);
    let mut calls = Vec::new();
    for &at in &chosen {
        let function = &program.functions[at];
        let symbol = module.function(at).expect("built above");
        let types: Vec<Ty> = function
            .params
            .iter()
            .map(|(_, ty)| lower(ty, program).expect("chosen above"))
            .collect();
        let ret = lower(&function.ret, program).expect("chosen above");
        for args in inputs(program, report, function, &mut seeded) {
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
                .map(|(a, ty)| {
                    let value = constant(&mut module, a, ty, program);
                    format!("{} {value}", ty.llvm())
                })
                .collect();
            let expected = constant(&mut module, &want, &ret, program);
            let compare = ret.compound().then(|| module.helper(Helper::Compare, &ret));
            let release = counted(&ret, program).then(|| module.helper(Helper::Release, &ret));
            let message = module.message(&words);
            calls.push((
                format!("{} {symbol}({})", ret.llvm(), operands.join(", ")),
                ret.llvm(),
                expected,
                compare,
                release,
                message,
            ));
        }
    }
    if calls.is_empty() {
        return Err("no input compared".to_string());
    }
    // It stands in for `main`, which owns the arguments: here an empty
    // list, with no elements to let go.
    let mut entry = String::from(
        "define internal i32 @accord.differential(ptr %args) {\nstart:\n  call void @accord_free(ptr %args)\n",
    );
    for (k, (call, t, expected, compare, release, (constant, length))) in calls.iter().enumerate() {
        entry.push_str(&format!("  %r.{k} = call {call}\n"));
        entry.push_str(&match compare {
            Some(compare) => format!(
                "  %o.{k} = call i32 {compare}({t} %r.{k}, {t} {expected})\n  %e.{k} = icmp eq i32 %o.{k}, 0\n"
            ),
            None => format!("  %e.{k} = icmp eq {t} %r.{k}, {expected}\n"),
        });
        // Let the result go, so the runtime's count of values alive at
        // exit checks the counts the compiled code made.
        if let Some(release) = release {
            entry.push_str(&format!("  call void {release}({t} %r.{k})\n"));
        }
        entry.push_str(&format!(
            "  br i1 %e.{k}, label %next.{k}, label %bad.{k}\nbad.{k}:\n  call void @accord_stop(ptr {constant}, i64 {length})\n  ret i32 1\nnext.{k}:\n"
        ));
    }
    entry.push_str("  ret i32 0\n}\n");
    let functions = format!("{}\n{entry}", module.finish());
    let dir = scratch(&format!("differential-{index}"));
    let got = compile_and_run(clang, &dir, &ir(name, &functions, "@accord.differential"));
    assert_eq!(
        got,
        (Some(0), String::new(), String::new()),
        "{name}: native code disagrees with the interpreter; the IR is in {}",
        dir.display()
    );
    let _ = std::fs::remove_dir_all(&dir);
    Ok(calls.len())
}

#[cfg(target_os = "linux")]
/// The cases in `conformance/native` that build, each with its program's
/// `main` as IR and the exit code it must give.
fn built_cases() -> Vec<(String, String, Option<i32>)> {
    native_cases()
        .into_iter()
        .map(|(name, files)| {
            let sources = Sources::files(files);
            let Native {
                functions, main, ..
            } = super::program(&sources).unwrap_or_else(|d| panic!("{name}: {}", d.message));
            let exit = read(&Path::new(&name).join("exit")).trim().parse().ok();
            (name, ir("main.accord", &functions, &main), exit)
        })
        .collect()
}

/// A run that ends with a value still allocated, or frees one more often
/// than it was allocated, stops: the runtime's count of values alive
/// catches a fault in the counts the compiler inserts.
#[test]
fn a_leak_or_a_double_free_stops_the_run() {
    let Some(clang) = clang() else { return };
    for (what, body, words) in [
        (
            "leak",
            "  %v = call ptr @accord_alloc(i64 1, i64 4)
",
            "values never freed: 1",
        ),
        (
            "double-free",
            "  %v = call ptr @accord_alloc(i64 1, i64 4)
  call void @accord_free(ptr %v)
  call void @accord_free(ptr %v)
",
            "a value was freed more often than allocated",
        ),
    ] {
        let functions = format!(
            "declare ptr @accord_alloc(i64, i64)
declare void @accord_free(ptr)

define internal i32 @accord.fault(ptr %args) {{
start:
  call void @accord_free(ptr %args)
{body}  ret i32 0
}}
"
        );
        let dir = scratch(what);
        let got = compile_and_run(
            &clang,
            &dir,
            &ir("main.accord", &functions, "@accord.fault"),
        );
        assert_eq!(
            got,
            (
                Some(4),
                String::new(),
                format!(
                    "main.accord: the native runtime stopped: {words}
"
                )
            ),
            "{what}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(target_os = "linux")]
/// `ir` with every function it defines marked `sanitize_address`: the
/// sanitizer instruments only a function so marked, which a C front end
/// does and Accord's IR doesn't.
fn sanitized(ir: &str) -> String {
    ir.lines()
        .map(|line| match line.strip_suffix(") {") {
            Some(head) if line.starts_with("define ") => format!("{head}) sanitize_address {{"),
            _ => line.to_string(),
        })
        .collect::<Vec<_>>()
        .join(
            "
",
        )
}

/// Every case that builds runs under AddressSanitizer as it runs without:
/// no value is read after it is freed or freed twice. On Linux, where the
/// sanitizer's runtime links statically; on Windows its DLL must be on the
/// `PATH`.
#[test]
#[cfg(target_os = "linux")]
fn cases_run_clean_under_address_sanitizer() {
    let Some(clang) = clang() else { return };
    let flags = ["-fsanitize=address", "-g"];
    // A planted read after a free, which the sanitizer must report: a
    // build it didn't instrument would pass every case unseen.
    let planted = "declare ptr @accord_alloc(i64, i64)
declare void @accord_free(ptr)

define internal i32 @accord.fault(ptr %args) {
start:
  %v = call ptr @accord_alloc(i64 1, i64 4)
  call void @accord_free(ptr %v)
  %count = load i64, ptr %v
  %code = trunc i64 %count to i32
  ret i32 %code
}
";
    let dir = scratch("sanitized-fault");
    let planted = sanitized(&ir("main.accord", planted, "@accord.fault"));
    let (code, _, stderr) = compile_and_run_with(&clang, &dir, &planted, &flags);
    assert!(
        code != Some(0) && stderr.contains("heap-use-after-free"),
        "AddressSanitizer didn't report the planted read after a free: {code:?} {stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
    for (name, ir, exit) in built_cases() {
        let dir = scratch("sanitized");
        // A case may read its own source, as `tests/native.rs` runs it.
        std::fs::copy(
            Path::new(&name).join("main.accord"),
            dir.join("main.accord"),
        )
        .expect("the case's source copied");
        let (got, _, stderr) = compile_and_run_with(&clang, &dir, &sanitized(&ir), &flags);
        assert_eq!(got, exit, "{name} under AddressSanitizer: {stderr}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
