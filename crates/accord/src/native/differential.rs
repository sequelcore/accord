//! Native code compared with the interpreter, beyond what `accord build`
//! writes.
//!
//! Every function and machine member of a conformance program that native
//! code builds, whose program is proved, is called natively through a
//! generated entry point on the inputs the TypeScript differential test
//! uses, and each result is compared with the interpreter's: a function's
//! value, an observer's, and the state an init or event ends in. An input
//! that breaks a `requires`, or a state that breaks an invariant, isn't
//! compared: native code checks them only at `main`'s boundary. An input
//! that needs more calls inside one another than a run holds, or more than
//! `MAX_STEPS` calls in all, isn't compared either, as in the TypeScript
//! test. A function whose effects are on standard input, output or error
//! is called by a run of its own, on a standard input the interpreter reads
//! too, and what the run writes is compared with what the interpreter
//! wrote; effects on files, the environment or the exit code are left out.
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

mod seeded;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::ir::{Helper, Module, Ty, counted, elements, lower, state_type};
use super::{Clang, compile, ir, maps};
use crate::differential::inputs::{Seeded, inputs, member_inputs};
use crate::differential::{Checked, checked, sampled_in_node};
use crate::interpret::{self, Budget, MAX_STEPS, Value};
use crate::parallel::{in_parallel, threads, with_solver_pairs};
use crate::run::{Scripted, Std};
use crate::syntax::{Effect, Function, Program, Record, Role, Type, Width};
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
    let executable = build(clang, dir, ir, flags);
    run(&executable, dir, None, b"")
}

/// Writes `ir` in `dir` and links it there with clang `flags`: the
/// executable.
fn build(clang: &Clang, dir: &Path, ir: &str, flags: &[&str]) -> PathBuf {
    let source = dir.join("main.ll");
    let executable = dir.join(format!("main{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&source, ir).expect("written");
    if let Err(words) = compile(clang, &source, &executable, flags) {
        panic!("{} doesn't build: {words}", source.display());
    }
    executable
}

/// The variable that tells a [`harness`] which of its runs to make.
const CHOICE: &str = "ACCORD_TEST_CALL";

/// The [`CHOICE`] that makes every call without effects.
const PURE: &str = "pure";

/// Runs `executable` in `dir`, reading `stdin` from a file, as
/// [`accord_runtime::next_chunk`] reads the same bytes from a `Cursor` in
/// the interpreter: its exit code, standard output and standard error. A
/// [`harness`] makes the run `choice` names. It isn't an argument, so the
/// command line never changes: Windows can take a quarter of a second to
/// start a long one it hasn't seen. Each choice has an input file of its own,
/// so runs of different choices can share `dir` at the same time.
fn run(
    executable: &Path,
    dir: &Path,
    choice: Option<&str>,
    stdin: &[u8],
) -> (Option<i32>, String, String) {
    let input = dir.join(format!("stdin-{}", choice.unwrap_or_default()));
    std::fs::write(&input, stdin).expect("written");
    let mut command = Command::new(executable);
    // One set where the tests run must not stand in for a missing one.
    command.env_remove(CHOICE);
    if let Some(choice) = choice {
        command.env(CHOICE, choice);
    }
    let ran = command
        .current_dir(dir)
        .stdin(std::fs::File::open(&input).expect("just written"))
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
        let native = super::program(&sources).unwrap_or_else(|d| panic!("{name}: {}", d.message));
        let program = &native.program;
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
            Ok(Value::Int(code)) => (i32::try_from(code).ok(), String::new(), String::new()),
            Ok(value) => panic!("{name}: the interpreter gives {}", value.source()),
            Err(reason) => (Some(4), String::new(), format!("main.accord: {reason}\n")),
        };
        assert_eq!(
            interpreted, want,
            "{name} (interpreter): exit, stdout, stderr"
        );
        let dir = scratch(&name);
        let llvm = native
            .emit("main.accord")
            .unwrap_or_else(|d| panic!("{name}: {}", d.message));
        let native = compile_and_run(&clang, &dir, &llvm);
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
        (Ty::Rat, Value::Rat(r)) => match r.inner() {
            accord_runtime::rat::Rat::Small(a, b) => format!("{{ i64 {a}, i64 {} }}", *b as i64),
            big => {
                let (meta, limbs) = big.big_literal().expect("big rational");
                let items: Vec<String> =
                    limbs.iter().map(|&w| format!("i64 {}", w as i64)).collect();
                let n = limbs.len();
                let global = module.global(
                    format!("{{ i64, i64, [{n} x i64] }}"),
                    format!(
                        "{{ i64 0, i64 {meta}, [{n} x i64] [{}] }}",
                        items.join(", ")
                    ),
                );
                format!("{{ i64 ptrtoint (ptr {global} to i64), i64 0 }}")
            }
        },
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
        (Ty::Map(key, Some(held)), Value::Map(entries)) => {
            let entries: Vec<Vec<String>> = entries
                .iter()
                .map(|(k, v)| {
                    vec![
                        constant(module, k, key, program),
                        constant(module, v, held, program),
                    ]
                })
                .collect();
            maps::literal(module, ty, &entries)
        }
        (Ty::Map(key, None), Value::Set(values)) => {
            let entries: Vec<Vec<String>> = values
                .iter()
                .map(|k| vec![constant(module, k, key, program)])
                .collect();
            maps::literal(module, ty, &entries)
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

/// The functions of `program` the differential test calls: run as code
/// with no effect but on the standard streams, and built by native code.
fn callable(program: &Program) -> Vec<usize> {
    (0..program.functions.len())
        .filter(|&index| left_out(program, index).is_none())
        .collect()
}

/// The effects a call can have and still be compared: the same standard
/// input gives the same run, and what it writes is compared. Files, the
/// environment and the exit code depend on the machine the test runs on.
const STREAMS: [Effect; 3] = [Effect::Stdin, Effect::Stdout, Effect::Stderr];

/// The standard inputs calls with effects read, in turn: none, lines, items
/// each ended by a zero byte, an item longer than 100 bytes, an empty item
/// first and the word `stop`, and lines filling more than one chunk.
fn stdins() -> Vec<Vec<u8>> {
    let long = "n".repeat(120);
    let mut chunks = String::new();
    let mut line = 0;
    while chunks.len() <= accord_runtime::CHUNK {
        chunks.push_str(&format!("line {line}\n"));
        line += 1;
    }
    [
        String::new(),
        "one\ntwo\n\nthree".to_string(),
        "a\0bb\0\0é\0".to_string(),
        format!("{long}\0short\0{long}\n"),
        "\0first\0stop\0after\0".to_string(),
        chunks,
    ]
    .into_iter()
    .map(String::into_bytes)
    .collect()
}

/// Whether a value of `ty` can hold a value of a runtime type, which only
/// the runtime makes, so that no input of it can be written.
fn holds_runtime(ty: &Type, program: &Program) -> bool {
    match ty {
        Type::Apply(..) | Type::Parameter(_) | Type::Runtime(_) => true,
        Type::List(element) | Type::Set(element) => holds_runtime(element, program),
        Type::Map(key, value) => holds_runtime(key, program) || holds_runtime(value, program),
        Type::Record(name) => program
            .records
            .iter()
            .filter(|r| r.name == *name)
            .flat_map(|r| &r.fields)
            .any(|(_, field)| holds_runtime(field, program)),
        Type::Enum(name) => program
            .enums
            .iter()
            .filter(|e| e.name == *name)
            .flat_map(|e| e.fields.iter().flatten())
            .any(|(_, field)| holds_runtime(field, program)),
        Type::Bool | Type::Int(_) | Type::Rat | Type::Text | Type::Bytes => false,
    }
}

/// Why the function at `index` isn't called natively, if it isn't.
fn left_out(program: &Program, index: usize) -> Option<&'static str> {
    let f = &program.functions[index];
    let lowered =
        f.params.iter().all(|(_, ty)| lower(ty, program).is_ok()) && lower(&f.ret, program).is_ok();
    if f.spec {
        Some("a spec function")
    } else if f.effects.iter().any(|e| !STREAMS.contains(e)) {
        Some("effects beyond the standard streams")
    } else if f.machine.is_some() {
        Some("a machine's")
    } else if f.is_runtime() {
        Some("the runtime's")
    } else if f.params.iter().any(|(_, ty)| holds_runtime(ty, program)) {
        Some("a parameter holding a value only the runtime makes")
    } else if !lowered {
        Some("a type native code doesn't lower")
    } else if Module::new(program).function(index).is_err() {
        Some("a construct native code doesn't build")
    } else {
        None
    }
}

/// The members of `program`'s machines the differential test calls, each
/// as its machine's place and its own among the machine's members: those
/// native code builds.
fn callable_members(program: &Program) -> Vec<(usize, usize)> {
    members(program)
        .filter(|&(machine, member)| Module::new(program).member(machine, member).is_ok())
        .collect()
}

/// `program`, with the record each machine's state is declared for every
/// machine: `check` declares it only for a machine a `fold` feeds, the one
/// way native code reaches a machine, so that its members are built and
/// compared even where no `fold` feeds it.
fn with_states(program: &Program) -> Program {
    let mut program = program.clone();
    for machine in &program.machines {
        if !program.records.iter().any(|r| r.name == machine.name) {
            program.records.push(Record {
                generic: Default::default(),
                name: machine.name.clone(),
                public: machine.public,
                fields: machine.state.clone(),
                line: machine.line,
                file: machine.file,
            });
        }
    }
    program
}

/// Every member of `program`'s machines, as [`callable_members`] places it.
fn members(program: &Program) -> impl Iterator<Item = (usize, usize)> {
    let machines = program.machines.iter().enumerate();
    machines
        .flat_map(|(at, machine)| (0..machine.members().count()).map(move |member| (at, member)))
}

/// Why no function or machine member of `program` is called natively: each
/// reason one is left out, once.
fn none_callable(program: &Program) -> String {
    let refused = |(machine, member): (usize, usize)| {
        let built = Module::new(program).member(machine, member);
        built.err().map(|refused| match refused.reason {
            super::ir::Reason::Unsupported(what) => format!("a machine member: {what}"),
            super::ir::Reason::Undecided(reason) | super::ir::Reason::Ownership(reason) => {
                panic!("{reason}")
            }
        })
    };
    let reasons: BTreeSet<String> = (0..program.functions.len())
        .filter_map(|index| left_out(program, index).map(str::to_string))
        .chain(members(program).filter_map(refused))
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
fn functions_and_machines_agree_with_the_interpreter() {
    let Some(clang) = clang() else { return };
    let solvers = Solvers::from_env().expect("Z3 and cvc5 are available");
    // `conformance/native`'s cases, checked here; the other programs are
    // checked once for both differential tests.
    let cases = with_solver_pairs(&native_cases(), |(name, files)| {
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
    let entries: Vec<&Result<Checked, String>> = checked().iter().chain(&cases).collect();
    let mut parts: Vec<(usize, Part)> = entries
        .iter()
        .enumerate()
        .flat_map(|(index, checked)| Part::all(checked).map(move |part| (index, part)))
        .collect();
    // First parts also interpret the calls with effects, so they start before
    // the rest.
    parts.sort_by_key(|(_, part)| part.place);
    let compared_parts = in_parallel(&parts, threads(), |&(index, part)| {
        compare(&clang, index, part, entries[index])
    });
    // One program can have thousands of calls with effects. Its part would
    // make them on one thread, so they are spread over the workers here, once
    // every executable has started: the first start of each is slow, and
    // others wait for it.
    let streaming: Vec<&Streaming> = compared_parts
        .iter()
        .flatten()
        .filter_map(|(_, streaming)| streaming.as_ref())
        .collect();
    let runs: Vec<(&Streaming, usize)> = streaming
        .iter()
        .flat_map(|&part| (0..part.calls.len()).map(move |k| (part, k)))
        .collect();
    in_parallel(&runs, threads(), |&(part, k)| part.check(k));
    for part in streaming {
        let _ = std::fs::remove_dir_all(&part.dir);
    }
    // Each program's calls are those of its parts together.
    let mut outcomes: Vec<Result<usize, String>> = vec![Ok(0); entries.len()];
    for ((index, _), part) in parts.iter().zip(compared_parts) {
        outcomes[*index] = match (std::mem::replace(&mut outcomes[*index], Ok(0)), part) {
            (Ok(before), Ok((calls, _))) => Ok(before + calls),
            (Err(why), _) | (_, Err(why)) => Err(why),
        };
    }
    let (mut built, mut compared) = (0, 0);
    // Each program no call reached, by why: what this test leaves to
    // `tests/native.rs` and `tests/run.rs`, which build `main`.
    let mut skipped: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (outcome, checked) in outcomes.into_iter().zip(&entries) {
        let outcome = match outcome {
            Ok(0) => Err("no input compared".to_string()),
            outcome => outcome,
        };
        match outcome {
            Ok(calls) => {
                built += 1;
                compared += calls;
            }
            Err(why) => {
                let name = match checked {
                    Ok(checked) => {
                        let only_external_effects = checked.program.machines.is_empty()
                            && checked.program.functions.iter().all(|f| {
                                f.spec
                                    || f.is_runtime()
                                    || f.effects.iter().any(|e| !STREAMS.contains(e))
                            });
                        assert!(
                            !checked.native_matches_typescript()
                                || checked.program.functions.iter().any(crate::run::is_main)
                                || only_external_effects,
                            "{}: no native comparison for a buildable library: {why}",
                            checked.name
                        );
                        checked.name.clone()
                    }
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

/// `value`, of type `ty`, as an argument of a call.
fn operand(module: &mut Module, value: &Value, ty: &Ty, program: &Program) -> String {
    format!("{} {}", ty.llvm(), constant(module, value, ty, program))
}

/// A call the entry point makes and checks: the call, its result's type,
/// the result it must give, the helpers that compare that result and let
/// it go, if its type needs them, and what a mismatch means. The words stay
/// out of the module: written there, those of one program took 500 MB.
struct Call {
    call: String,
    ty: String,
    expected: String,
    compare: Option<String>,
    release: Option<String>,
    words: String,
}

/// The call of `symbol` on `operands`, which must give `want`, of type
/// `ret`; `words` say what a mismatch means.
fn call(
    module: &mut Module,
    program: &Program,
    symbol: &str,
    operands: &[String],
    ret: &Ty,
    want: &Value,
    words: String,
) -> Call {
    let expected = constant(module, want, ret, program);
    Call {
        call: format!("{} {symbol}({})", ret.llvm(), operands.join(", ")),
        ty: ret.llvm(),
        expected,
        compare: ret.compound().then(|| module.helper(Helper::Compare, ret)),
        release: counted(ret, program).then(|| module.helper(Helper::Release, ret)),
        words,
    }
}

/// A call with effects, made by a run of its own: the call, the standard
/// input the run reads, and what the interpreter wrote on the same input.
struct Streamed {
    call: Call,
    stdin: Vec<u8>,
    stdout: String,
    stderr: String,
}

/// The calls with effects of a part whose other calls already agree, still to
/// be made by `executable`, which is in `dir`.
struct Streaming {
    name: String,
    dir: PathBuf,
    executable: PathBuf,
    calls: Vec<Streamed>,
}

impl Streaming {
    /// Makes the call at `k` in a process of its own, which must give and
    /// write what the interpreter did.
    fn check(&self, k: usize) {
        let Streamed {
            call,
            stdin,
            stdout,
            stderr,
        } = &self.calls[k];
        let choice = (k + 1).to_string();
        let got = run(&self.executable, &self.dir, Some(&choice), stdin);
        assert_eq!(
            got,
            (Some(0), stdout.clone(), stderr.clone()),
            "{}: {}, on standard input {:?}: native code disagrees with the interpreter; the IR is in {}",
            self.name,
            call.words,
            String::from_utf8_lossy(stdin),
            self.dir.display()
        );
    }
}

/// Some of a program's functions, compared in a module of their own. A
/// program of hundreds of functions is called hundreds of thousands of times,
/// which one thread interprets, and one clang compiles in gigabytes of memory.
#[derive(Clone, Copy)]
struct Part {
    place: usize,
    of: usize,
}

impl Part {
    /// How many functions a part takes, those not called included.
    const FUNCTIONS: usize = 32;

    /// The parts of a program, which take each function once.
    fn all(checked: &Result<Checked, String>) -> impl Iterator<Item = Part> + use<> {
        let functions = checked.as_ref().map_or(0, |c| c.program.functions.len());
        let of = functions.div_ceil(Part::FUNCTIONS).max(1);
        (0..of).map(move |place| Part { place, of })
    }

    /// Whether it takes `function`, the program's function at `index`. The
    /// first part takes every one with effects, whose calls read the standard
    /// inputs in turn, and the machines' members.
    fn takes(self, index: usize, function: &Function) -> bool {
        if function.effects.is_empty() {
            index % self.of == self.place
        } else {
            self.takes_members()
        }
    }

    fn takes_members(self) -> bool {
        self.place == 0
    }
}

/// How many calls one function of the entry point makes.
const GROUP: usize = 64;

/// The function `symbol` that makes `calls`, numbered from `first`, in turn:
/// 0 once all give the results expected; the first that doesn't stops the
/// run with its number. clang doesn't optimize it (`optnone`, which needs
/// `noinline`), so its time goes to the program's functions, optimized as
/// `accord build` does, and it calls those rather than copies inlined here.
fn checking(symbol: &str, first: usize, calls: &[Call]) -> String {
    let mut lines = format!("define internal i32 {symbol}() noinline optnone {{\nstart:\n");
    for (k, call) in calls.iter().enumerate() {
        lines.push_str(&checked_call(first + k, call));
    }
    lines.push_str("  ret i32 0\n}\n");
    lines
}

/// The entry point's lines that make `call`, numbered `k`, and stop the run
/// unless it gives the result expected; they end at the label `next.{k}`.
fn checked_call(k: usize, call: &Call) -> String {
    let Call {
        call,
        ty: t,
        expected,
        compare,
        release,
        words: _,
    } = call;
    let mut lines = format!("  %r.{k} = call {call}\n");
    lines.push_str(&match compare {
        Some(compare) => format!(
            "  %o.{k} = call i32 {compare}({t} %r.{k}, {t} {expected})\n  %e.{k} = icmp eq i32 %o.{k}, 0\n"
        ),
        None => format!("  %e.{k} = icmp eq {t} %r.{k}, {expected}\n"),
    });
    // Let the result go, so the runtime's count of values alive at exit
    // checks the counts the compiled code made.
    if let Some(release) = release {
        lines.push_str(&format!("  call void {release}({t} %r.{k})\n"));
    }
    lines.push_str(&format!(
        "  br i1 %e.{k}, label %next.{k}, label %bad.{k}\nbad.{k}:\n  call void @accord.mismatch(i64 {k})\n  ret i32 1\nnext.{k}:\n"
    ));
    lines
}

/// What a run says after a line with the number of the call that stopped it.
const MISMATCH: &str = "this call doesn't give what the interpreter does";

/// Why a run that isn't told which calls to make stops before any.
const UNCHOSEN: &str = "ACCORD_TEST_CALL names no run";

/// `module` with `@accord.differential`, which stands in for `main` and owns
/// the arguments. [`CHOICE`] picks the run: [`PURE`] makes every one of
/// `calls`, and `k` makes the one of `streamed` numbered `k`, from 1. Any
/// other text, or none, stops the run before a call. The calls are spread
/// over functions of a few each, which clang compiles in time linear in their
/// number, where one function of thousands of calls takes it minutes.
fn harness(mut module: Module, program: &Program, calls: &[Call], streamed: &[Streamed]) -> String {
    let strings = lower(&Type::List(Box::new(Type::Text)), program).expect("a list of text");
    let release = module.helper(Helper::Release, &strings);
    let compare_text = module.helper(Helper::Compare, &Ty::Text);
    let release_text = module.helper(Helper::Release, &Ty::Text);
    let choice = module.text(CHOICE);
    let groups: Vec<&[Call]> = calls.chunks(GROUP).collect();
    let (stop, length) = module.message(MISMATCH);
    let (unchosen, unchosen_length) = module.message(UNCHOSEN);
    let newline = module.text("\n");
    let mut entry = format!(
        "define internal void @accord.mismatch(i64 %call) noinline optnone {{
start:
  %number = call ptr @accord_decimal(i64 %call)
  %written = call i8 @accord_write_stderr(ptr %number)
  %ended = call i8 @accord_write_stderr(ptr {newline})
  call void @accord_stop(ptr {stop}, i64 {length})
  ret void
}}
"
    );
    for (g, group) in groups.iter().enumerate() {
        entry.push_str(&checking(&format!("@accord.calls.{g}"), g * GROUP, group));
    }
    for (k, run) in streamed.iter().enumerate() {
        entry.push_str(&checking(
            &format!("@accord.streamed.{}", k + 1),
            calls.len() + k,
            std::slice::from_ref(&run.call),
        ));
    }
    entry.push_str("define internal i32 @accord.pure() noinline optnone {\nstart:\n");
    for g in 0..groups.len() {
        entry.push_str(&format!(
            "  %g.{g} = call i32 @accord.calls.{g}()\n  %ok.{g} = icmp eq i32 %g.{g}, 0\n  br i1 %ok.{g}, label %after.{g}, label %stop\nafter.{g}:\n"
        ));
    }
    entry.push_str("  ret i32 0\nstop:\n  ret i32 1\n}\n");
    // Each choice beside the function that makes its run.
    let runs: Vec<String> = std::iter::once((PURE.to_string(), "@accord.pure".to_string()))
        .chain((1..=streamed.len()).map(|k| (k.to_string(), format!("@accord.streamed.{k}"))))
        .map(|(name, function)| {
            let name = module.text(&name);
            format!("{{ ptr, ptr }} {{ ptr {name}, ptr {function} }}")
        })
        .collect();
    entry.push_str(&format!(
        "@accord.runs = private unnamed_addr constant [{n} x {{ ptr, ptr }}] [{runs}]

define internal i32 @accord.differential(ptr %args) noinline optnone {{
start:
  call void {release}(ptr %args)
  %chosen = call ptr @accord_environment(ptr {choice})
  %missing = icmp eq ptr %chosen, null
  br i1 %missing, label %unchosen, label %head
head:
  %k = phi i64 [ 0, %start ], [ %next, %body ]
  %more = icmp ult i64 %k, {n}
  br i1 %more, label %body, label %unchosen
body:
  %name.at = getelementptr {{ ptr, ptr }}, ptr @accord.runs, i64 %k, i32 0
  %name = load ptr, ptr %name.at
  %order = call i32 {compare_text}(ptr %name, ptr %chosen)
  %same = icmp eq i32 %order, 0
  %next = add i64 %k, 1
  br i1 %same, label %found, label %head
found:
  call void {release_text}(ptr %chosen)
  %run.at = getelementptr {{ ptr, ptr }}, ptr @accord.runs, i64 %k, i32 1
  %run = load ptr, ptr %run.at
  %code = call i32 %run()
  ret i32 %code
unchosen:
  call void @accord_stop(ptr {unchosen}, i64 {unchosen_length})
  ret i32 1
}}
",
        n = runs.len(),
        runs = runs.join(", "),
    ));
    format!("{}\n{entry}", module.finish())
}

/// What the mismatch that stopped a run means, if one did: the first line of
/// `stderr` is the number of its call.
fn mismatch<'a>(calls: &'a [Call], stderr: &str) -> Option<&'a str> {
    let (number, _) = stderr.split_once('\n')?;
    let call = calls.get(number.parse::<usize>().ok()?)?;
    Some(&call.words)
}

/// The functions and machine members `part` takes of one program, called
/// natively and compared with the interpreter, in a scratch folder of its
/// own: how many calls, or why the program can't be called. The program's
/// inputs are seeded by its place, so they depend neither on which thread
/// takes a part nor on how many there are. Calls with no effects are made here
/// by one run. Those with effects are counted but left to [`Streaming`], which
/// makes each by a run of its own, on a standard input of its own, and
/// compares its output too.
fn compare(
    clang: &Clang,
    index: usize,
    part: Part,
    checked: &Result<Checked, String>,
) -> Result<(usize, Option<Streaming>), String> {
    let Ok(checked) = checked else {
        return Err("not checked, or declared refused".to_string());
    };
    let name = &checked.name;
    let report = &checked.report;
    if !report.permits_execution() {
        return Err("not proved".to_string());
    }
    let program = &with_states(&checked.program);
    let chosen = callable(program);
    let chosen_members = callable_members(program);
    if checked.native_matches_typescript() {
        for (at, function) in program.functions.iter().enumerate() {
            if sampled_in_node(function) {
                assert!(
                    chosen.contains(&at),
                    "{name}: {} left out of native comparisons: {:?}",
                    function.name,
                    left_out(program, at)
                );
            }
        }
        for (at, place) in members(program) {
            assert!(
                chosen_members.contains(&(at, place)),
                "{name}: {} member {place} left out of native comparisons",
                program.machines[at].name
            );
        }
    }
    if chosen.is_empty() && chosen_members.is_empty() {
        return Err(none_callable(program));
    }
    // Node visits only public, synchronous functions and public machines.
    // Keep its sequence intact when we also call private or effectful code.
    let mut shared = Seeded::for_program(index);
    let mut extra = Seeded::for_program(index);
    let mut module = Module::new(program);
    let mut calls = Vec::new();
    let mut streamed = Vec::new();
    let stdins = stdins();
    for &at in &chosen {
        let function = &program.functions[at];
        let seeded = if sampled_in_node(function) {
            &mut shared
        } else {
            &mut extra
        };
        // Another part's inputs are drawn too, to leave the next function's
        // as they are.
        let given_inputs = inputs(program, report, function, seeded);
        if !part.takes(at, function) {
            continue;
        }
        let symbol = module.function(at).expect("built above");
        let types: Vec<Ty> = function
            .params
            .iter()
            .map(|(_, ty)| lower(ty, program).expect("chosen above"))
            .collect();
        let ret = lower(&function.ret, program).expect("chosen above");
        for args in given_inputs {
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
            let budget = Budget::new(MAX_STEPS);
            let stdin = &stdins[streamed.len() % stdins.len()];
            let (ran, written) = if function.effects.is_empty() {
                let host = Std::new(Scripted::new(Vec::new()), program);
                let ran =
                    interpret::launch(function, &given, &program.functions, Some(&budget), &host);
                (ran, None)
            } else {
                let host = Std::new(Scripted::new(stdin.clone()), program);
                let ran =
                    interpret::launch(function, &given, &program.functions, Some(&budget), &host);
                (ran, Some(host.into_streams()))
            };
            let want = match ran {
                Ok(value) => value,
                Err(reason) if interpret::too_deep(&reason) || interpret::too_long(&reason) => {
                    continue;
                }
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
                .map(|(a, ty)| operand(&mut module, a, ty, program))
                .collect();
            let made = call(&mut module, program, &symbol, &operands, &ret, &want, words);
            match written {
                None => calls.push(made),
                Some(written) => streamed.push(Streamed {
                    call: made,
                    stdin: stdin.clone(),
                    stdout: String::from_utf8(written.stdout).expect("UTF-8 output"),
                    stderr: String::from_utf8(written.stderr).expect("UTF-8 errors"),
                }),
            }
        }
    }
    for &(at, place) in chosen_members.iter().filter(|_| part.takes_members()) {
        let machine = &program.machines[at];
        let member = machine
            .members()
            .nth(place)
            .expect("a member of its machine");
        let symbol = module.member(at, place).expect("built above");
        let role = member.machine.expect("a machine's member").role;
        let lowered = |ty| lower(ty, program).expect("built above");
        let fields: Vec<Ty> = machine.state.iter().map(|(_, ty)| lowered(ty)).collect();
        let own = &member.params[fields.len()..];
        let types: Vec<Ty> = own.iter().map(|(_, ty)| lowered(ty)).collect();
        let ret = match role {
            Role::Observer => lowered(&member.ret),
            Role::Init | Role::Event => state_type(program, at).expect("built above"),
        };
        let functions = machine.functions(&program.functions);
        let seeded = if machine.public {
            &mut shared
        } else {
            &mut extra
        };
        for (state, args) in member_inputs(program, machine, member, seeded) {
            let mut given = Vec::new();
            if role != Role::Init {
                if !matches!(interpret::broken_invariant(member, &state), Ok(None)) {
                    continue;
                }
                given.extend(interpret::fields(member, &state));
            }
            given.extend(own.iter().map(|(n, _)| n.clone()).zip(args.iter().cloned()));
            // A machine's clauses call no function.
            if !matches!(interpret::broken_requires(member, &given, &[]), Ok(None)) {
                continue;
            }
            let budget = Budget::new(MAX_STEPS);
            let ran = match role {
                Role::Observer => interpret::execute(member, &given, &functions, Some(&budget)),
                Role::Init | Role::Event => {
                    interpret::transition(member, &given, &functions, Some(&budget)).map(|next| {
                        let named = machine.state.iter().map(|(field, _)| field.clone());
                        Value::Record(machine.name.clone(), named.zip(next).collect())
                    })
                }
            };
            let want = match ran {
                Ok(value) => value,
                Err(reason) if interpret::too_deep(&reason) || interpret::too_long(&reason) => {
                    continue;
                }
                Err(reason) => panic!("{name}: {}: no result: {reason}", member.name),
            };
            let shown: Vec<String> = given
                .iter()
                .map(|(n, v)| format!("{n}: {}", v.source()))
                .collect();
            let words = format!(
                "`{}` on {} doesn't give {}",
                member.name,
                shown.join(", "),
                want.source()
            );
            // An init doesn't read the fields it is given.
            let mut operands: Vec<String> = match role {
                Role::Init => fields
                    .iter()
                    .map(|ty| format!("{} {}", ty.llvm(), ty.zero()))
                    .collect(),
                Role::Event | Role::Observer => state
                    .iter()
                    .zip(&fields)
                    .map(|(v, ty)| operand(&mut module, v, ty, program))
                    .collect(),
            };
            operands.extend(
                args.iter()
                    .zip(&types)
                    .map(|(a, ty)| operand(&mut module, a, ty, program)),
            );
            calls.push(call(
                &mut module,
                program,
                &symbol,
                &operands,
                &ret,
                &want,
                words,
            ));
        }
    }
    if calls.is_empty() && streamed.is_empty() {
        return Ok((0, None));
    }
    let functions = harness(module, program, &calls, &streamed);
    let dir = scratch(&format!("differential-{index}-{}", part.place));
    let executable = build(
        clang,
        &dir,
        &ir(name, &functions, "@accord.differential"),
        &[],
    );
    let got = run(&executable, &dir, Some(PURE), b"");
    assert_eq!(
        got,
        (Some(0), String::new(), String::new()),
        "{name}: native code disagrees with the interpreter: {}; the IR is in {}",
        mismatch(&calls, &got.2).unwrap_or("the run failed outside a comparison"),
        dir.display()
    );
    let made = calls.len() + streamed.len();
    if streamed.is_empty() {
        let _ = std::fs::remove_dir_all(&dir);
        return Ok((made, None));
    }
    let streaming = Streaming {
        name: name.clone(),
        dir,
        executable,
        calls: streamed,
    };
    Ok((made, Some(streaming)))
}

/// A wrong result in any group of calls stops the run, and its number leads
/// back to the call.
#[test]
fn a_call_that_disagrees_stops_the_run_and_is_named() {
    let Some(clang) = clang() else { return };
    let source = "fn same(n: i64) -> i64 { n }".to_string();
    let sources = Sources::files(vec![("main.accord".into(), source)]);
    let program = crate::package::program_of(&sources).expect("checks").0;
    let ty = Ty::Int(Width::I64);
    for wrong in [None, Some(0), Some(GROUP + 1)] {
        let mut module = Module::new(&program);
        let symbol = module.function(0).expect("builds");
        let calls: Vec<Call> = (0..GROUP + 3)
            .map(|k| {
                let given = k as i128;
                let want = Value::Int(given + i128::from(wrong == Some(k)));
                let operands = [operand(&mut module, &Value::Int(given), &ty, &program)];
                let words = format!("call {k}");
                call(&mut module, &program, &symbol, &operands, &ty, &want, words)
            })
            .collect();
        let functions = harness(module, &program, &calls, &[]);
        let dir = scratch("mismatch");
        let ir = ir("main.accord", &functions, "@accord.differential");
        let executable = build(&clang, &dir, &ir, &[]);
        let (code, stdout, stderr) = run(&executable, &dir, Some(PURE), b"");
        let named = wrong.map(|k| format!("call {k}"));
        assert_eq!(mismatch(&calls, &stderr), named.as_deref(), "{stderr}");
        assert_eq!(stdout, "");
        assert_eq!(code, Some(if wrong.is_some() { 4 } else { 0 }), "{stderr}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Each choice makes its own run, and anything that isn't exactly a choice
/// stops before a call. Every call here expects a wrong result, so the number
/// of the call that stopped a run says which one it made.
#[test]
fn a_run_makes_only_the_calls_chosen() {
    let Some(clang) = clang() else { return };
    let source = "fn same(n: i64) -> i64 { n }".to_string();
    let sources = Sources::files(vec![("main.accord".into(), source)]);
    let program = crate::package::program_of(&sources).expect("checks").0;
    let ty = Ty::Int(Width::I64);
    let mut module = Module::new(&program);
    let symbol = module.function(0).expect("builds");
    let mut wrong = || {
        let operands = [operand(&mut module, &Value::Int(7), &ty, &program)];
        let want = Value::Int(8);
        let words = "wrong".to_string();
        call(&mut module, &program, &symbol, &operands, &ty, &want, words)
    };
    let calls = [wrong()];
    let streamed = [wrong(), wrong()].map(|call| Streamed {
        call,
        stdin: Vec::new(),
        stdout: String::new(),
        stderr: String::new(),
    });
    let functions = harness(module, &program, &calls, &streamed);
    let dir = scratch("choice");
    let ir = ir("main.accord", &functions, "@accord.differential");
    let executable = build(&clang, &dir, &ir, &[]);
    let stopped = |stderr: String| (Some(4), String::new(), stderr);
    for (number, choice) in [PURE, "1", "2"].into_iter().enumerate() {
        let got = run(&executable, &dir, Some(choice), b"");
        let want = format!("{number}\nmain.accord: {MISMATCH}\n");
        assert_eq!(got, stopped(want), "{choice}");
    }
    for choice in [None, Some(""), Some("0"), Some("3"), Some("01"), Some("1 ")] {
        let got = run(&executable, &dir, choice, b"");
        let want = format!("main.accord: {UNCHOSEN}\n");
        assert_eq!(got, stopped(want), "{choice:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "linux")]
/// The cases in `conformance/native` that build, each with its program's
/// `main` as IR and the exit code it must give.
fn built_cases() -> Vec<(String, String, Option<i32>)> {
    native_cases()
        .into_iter()
        .map(|(name, files)| {
            let sources = Sources::files(files);
            let native =
                super::program(&sources).unwrap_or_else(|d| panic!("{name}: {}", d.message));
            let ir = native
                .emit("main.accord")
                .unwrap_or_else(|d| panic!("{name}: {}", d.message));
            let exit = read(&Path::new(&name).join("exit")).trim().parse().ok();
            (name, ir, exit)
        })
        .collect()
}

/// The map each insertion gives is a balanced tree of the size expected with
/// its keys in order, whether the keys come in order, in reverse or
/// scattered. So is the one that replaces a key's value, wherever the key
/// sits. The map each is made from is let go at once, so a part shared but
/// not counted is freed while the new map holds it. The maps the three
/// orders give are equal, and one that differs in a single value isn't. No
/// program can tell a tree out of balance from one in balance except by the
/// time it takes.
#[test]
fn every_insertion_leaves_a_balanced_tree() {
    let Some(clang) = clang() else { return };
    let sources = Sources::files(vec![("main.accord".into(), "fn one() -> i64 { 1 }".into())]);
    let program = crate::package::program_of(&sources).expect("checks").0;
    let mut module = Module::new(&program);
    let i64 = Ty::Int(Width::I64);
    let ty = Ty::Map(Box::new(i64.clone()), Some(Box::new(i64)));
    let check = maps::check(&mut module, &ty);
    let [insert, release, compare] =
        [Helper::Insert, Helper::Release, Helper::Compare].map(|helper| module.helper(helper, &ty));
    let (shape, shape_length) = module.message("an insertion left a tree out of shape");
    let (equal, equal_length) = module.message("maps compare as they shouldn't");
    let mut functions = module.finish();
    functions.push_str(&check);
    // 919 shares no factor with 1000, so the last takes every key once.
    for (at, key) in [
        "%key = add i64 %j, 0",
        "%key = sub i64 999, %j",
        "%far = mul i64 %j, 919\n  %key = urem i64 %far, 1000",
    ]
    .iter()
    .enumerate()
    {
        functions.push_str(&format!(
            "
define internal ptr @accord.grown.{at}() {{
start:
  br label %head
head:
  %k = phi i64 [ 0, %start ], [ %next, %good ]
  %map = phi ptr [ null, %start ], [ %grown, %good ]
  %more = icmp ult i64 %k, 2000
  br i1 %more, label %body, label %done
body:
  %j = urem i64 %k, 1000
  {key}
  %value = mul i64 %key, 3
  %grown = call ptr {insert}(ptr %map, i64 %key, i64 %value)
  %size = call i64 @accord.check.{type_key}(ptr %grown)
  %next = add i64 %k, 1
  %growing = icmp ult i64 %next, 1000
  %expected = select i1 %growing, i64 %next, i64 1000
  %right = icmp eq i64 %size, %expected
  br i1 %right, label %good, label %bad
bad:
  call void @accord_stop(ptr {shape}, i64 {shape_length})
  ret ptr null
good:
  br label %head
done:
  ret ptr %map
}}
",
            type_key = ty.key()
        ));
    }
    functions.push_str(&format!(
        "
define internal i32 @accord.shapes(ptr %args) {{
start:
  call void @accord_free(ptr %args)
  %a = call ptr @accord.grown.0()
  %b = call ptr @accord.grown.1()
  %c = call ptr @accord.grown.2()
  call void @accord.retain(ptr %a)
  %d = call ptr {insert}(ptr %a, i64 500, i64 0)
  %ab = call i32 {compare}(ptr %a, ptr %b)
  %bc = call i32 {compare}(ptr %b, ptr %c)
  %ad = call i32 {compare}(ptr %a, ptr %d)
  %db = call i32 {compare}(ptr %d, ptr %b)
  call void {release}(ptr %a)
  call void {release}(ptr %b)
  call void {release}(ptr %c)
  call void {release}(ptr %d)
  %same = or i32 %ab, %bc
  %equal = icmp eq i32 %same, 0
  %differ = and i32 %ad, %db
  %other = icmp eq i32 %differ, 1
  %right = and i1 %equal, %other
  br i1 %right, label %good, label %bad
bad:
  call void @accord_stop(ptr {equal}, i64 {equal_length})
  ret i32 1
good:
  ret i32 0
}}
"
    ));
    let dir = scratch("shapes");
    let got = compile_and_run(
        &clang,
        &dir,
        &ir("main.accord", &functions, "@accord.shapes"),
    );
    assert_eq!(got, (Some(0), String::new(), String::new()));
    let _ = std::fs::remove_dir_all(&dir);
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
