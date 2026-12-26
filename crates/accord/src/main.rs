//! The `accord` command.

use std::process::ExitCode;

use std::path::Path;

use accord_runtime::net::{FLAGS, Options};

use accord::{
    Diagnostic, DiagnosticCode, Execution, Solvers, Sources, Standing, build, diff, load, native,
    receipt, verify, verify_program,
};

/// The usage of every command but `serve`, whose flags the runtime names.
const USAGE: &str = "usage: accord check <file or folder> [--json] [--cross-check]\n       accord diff <old> <new> [--json]    (either file may be `-` for stdin)\n       accord build <file or folder> --out <folder>\n       accord build <file or folder> --target native --out <folder> [--entry main|handle]\n       accord run <file or folder> [argument...]\n       accord --version";

/// How each command is used.
fn usage() -> String {
    let serve = FLAGS.map(|flags| format!("\n       accord serve <file or folder> {flags}"));
    USAGE.to_string() + &serve.concat()
}

/// `check`'s exit code follows the file's standing: 0 verified; 1 failed (an
/// obligation refuted or an example failed); 3 incomplete or unverified
/// (nothing failed, but something wasn't proved or nothing was checked).
/// `build`'s: 0 every module written; 1 failed and 3 not every obligation
/// proved, as for `check`, with nothing written.
/// `run`'s: the exit code `main` gives, once every obligation is proved and
/// every example passes; otherwise 1 and 3, as for `build`, with nothing
/// run, and 4 when `main` couldn't be run or gave no exit code.
/// `serve`'s: 0 once a server that takes one connection has closed it,
/// whatever the answer, or one that goes on was told to stop and did;
/// otherwise 1 and 3, as for `run`, and 4 when `handle` couldn't be served,
/// its database opened included, stopped the only request, or never ended
/// once the server was told to stop.
/// `diff`'s: 0 no contract got weaker; 1 one got weaker or incomparable, or a
/// function was removed; 3 nothing proved weaker, but something couldn't be
/// compared. For all, 2 is a usage error, a folder given to `diff` included,
/// and `serve`'s `--db` for a `handle` that takes no database, or its absence,
/// and 4 means a file was rejected or couldn't be read, or the solvers couldn't
/// be found.
fn main() -> ExitCode {
    let started = std::thread::Builder::new()
        .stack_size(accord::STACK)
        .spawn(run);
    match started {
        Ok(running) => running
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
        Err(error) => {
            eprintln!("accord: couldn't start: {error}");
            ExitCode::from(4)
        }
    }
}

fn run() -> ExitCode {
    let mut given = std::env::args_os().skip(1);
    if given.next().is_some_and(|command| command == "run") {
        return match given.next() {
            Some(path) => run_main(&path.to_string_lossy(), given),
            None => {
                eprintln!("{}", usage());
                ExitCode::from(2)
            }
        };
    }
    let Some(args) = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string().ok())
        .collect::<Option<Vec<String>>>()
    else {
        eprintln!("accord: an argument isn't valid Unicode\n{}", usage());
        return ExitCode::from(2);
    };
    match args.as_slice() {
        [flag] if flag == "--version" || flag == "-V" => {
            println!("accord {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        [command, path, flags @ ..] if command == "check" => match check_flags(flags) {
            Some((as_json, cross_check)) => check(path, as_json, cross_check),
            None => {
                eprintln!("{}", usage());
                ExitCode::from(2)
            }
        },
        [command, path, flags @ ..] if command == "build" => match build_flags(flags) {
            Ok((Target::TypeScript, out)) => build_modules(path, out),
            Ok((Target::Native(entry), out)) => build_native(path, out, entry),
            Err(problem) => {
                eprintln!("{problem}{}", usage());
                ExitCode::from(2)
            }
        },
        [command, path, flags @ ..] if command == "serve" => match Options::from_flags(flags) {
            Some(options) => serve(path, &options),
            None => {
                eprintln!("{}", usage());
                ExitCode::from(2)
            }
        },
        [command, old, new] if command == "diff" => compare(old, new, false),
        [command, old, new, flag] if command == "diff" && flag == "--json" => {
            compare(old, new, true)
        }
        _ => {
            eprintln!("{}", usage());
            ExitCode::from(2)
        }
    }
}

/// A folder's package and every package it imports, or one file with its
/// name, or with no name when `named` is false.
fn sources(target: &Path, named: bool) -> Result<Sources, Diagnostic> {
    if target.is_dir() {
        return load(target);
    }
    let name = match target.file_name() {
        Some(name) if named => name.to_string_lossy().into_owned(),
        _ => String::new(),
    };
    let source = std::fs::read_to_string(target).map_err(|error| Diagnostic {
        code: DiagnosticCode::InputUnavailable,
        file: None,
        line: 0,
        message: error.to_string(),
    })?;
    Ok(Sources::files(vec![(name, source)]))
}

fn unwritable(path: &str, error: &std::io::Error) -> ExitCode {
    check_error(
        path,
        false,
        Diagnostic {
            code: DiagnosticCode::InputUnavailable,
            file: None,
            line: 0,
            message: error.to_string(),
        },
    )
}

/// What `accord build` writes.
enum Target {
    TypeScript,
    Native(Entry),
}

/// What a native executable runs.
#[derive(Clone, Copy)]
enum Entry {
    /// `main`, on its arguments.
    Main,
    /// `handle`, on requests.
    Handle,
}

/// `build`'s flags, each once and in any order: `--out <folder>`, required,
/// `--target typescript|native`, `typescript` when not given, and, for native
/// code alone, `--entry main|handle`, `main` when not given. Gives what is
/// wrong, as a line to print before the usage, when they don't parse.
fn build_flags(flags: &[String]) -> Result<(Target, &str), String> {
    let (mut target, mut out, mut entry) = (None, None, None);
    let mut given = flags.iter();
    while let Some(flag) = given.next() {
        let slot = match flag.as_str() {
            "--target" => &mut target,
            "--out" => &mut out,
            "--entry" => &mut entry,
            _ => return Err(String::new()),
        };
        match given.next() {
            Some(value) if slot.is_none() => *slot = Some(value.as_str()),
            _ => return Err(String::new()),
        }
    }
    let native = match entry {
        None | Some("main") => Entry::Main,
        Some("handle") => Entry::Handle,
        Some(other) => {
            return Err(format!(
                "`--entry` takes main or handle, not `{other}`
"
            ));
        }
    };
    let target = match target {
        None | Some("typescript") if entry.is_some() => {
            return Err("`--entry` needs `--target native`\n".to_string());
        }
        None | Some("typescript") => Target::TypeScript,
        Some("native") => Target::Native(native),
        Some(other) => {
            return Err(format!(
                "`--target` takes typescript or native, not `{other}`
"
            ));
        }
    };
    out.map(|out| (target, out)).ok_or_else(String::new)
}

/// Writes a file, or a folder as one program, as TypeScript modules in
/// `out`, once every obligation is proved and every example passes.
fn build_modules(path: &str, out: &str) -> ExitCode {
    let sources = match sources(Path::new(path), true) {
        Ok(sources) => sources,
        Err(diagnostic) => return check_error(path, false, diagnostic),
    };
    let solvers = match solvers(path, false) {
        Ok(solvers) => solvers,
        Err(code) => return code,
    };
    let built = match build(&sources, &solvers) {
        Ok(built) => built,
        Err(diagnostic) => return check_error(path, false, diagnostic),
    };
    let Some(modules) = built.modules else {
        eprintln!(
            "{path}: nothing written: an obligation isn't proved or an example didn't pass; `accord check {path}` shows which"
        );
        return match built.report.standing {
            Standing::Failed => ExitCode::from(1),
            _ => ExitCode::from(3),
        };
    };
    let written = std::fs::create_dir_all(out).and_then(|()| {
        modules.iter().try_for_each(|module| {
            let file = Path::new(out).join(&module.name);
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&file, &module.source)?;
            println!("{}", file.display());
            Ok(())
        })
    });
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => unwritable(out, &error),
    }
}

/// The name a native build gives the program: its file's or folder's.
fn program_name(path: &str) -> String {
    let given = Path::new(path);
    given
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .or_else(|| {
            std::fs::canonicalize(given)
                .ok()
                .and_then(|full| full.file_name().map(std::ffi::OsStr::to_os_string))
        })
        .map_or_else(
            || "program".to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
}

/// Writes a file, or a folder as one program, as a native executable in
/// `out`, with its LLVM IR and its receipt beside it, once every obligation
/// is proved and every example passes. Nothing is written when clang can't
/// be found or the program uses what native code doesn't build yet.
fn build_native(path: &str, out: &str, entry: Entry) -> ExitCode {
    let target = Path::new(path);
    let sources = match sources(target, true) {
        Ok(sources) => sources,
        Err(diagnostic) => return check_error(path, false, diagnostic),
    };
    let solvers = match solvers(path, false) {
        Ok(solvers) => solvers,
        Err(code) => return code,
    };
    let lowered = match entry {
        Entry::Main => native::program(&sources),
        Entry::Handle => native::handler(&sources),
    };
    let program = match lowered {
        Ok(program) => program,
        Err(diagnostic) => return check_error(path, false, diagnostic),
    };
    let clang = match native::Clang::from_env() {
        Ok(clang) => clang,
        Err(message) => {
            return check_error(
                path,
                false,
                Diagnostic {
                    code: DiagnosticCode::ToolchainUnavailable,
                    file: None,
                    line: 0,
                    message,
                },
            );
        }
    };
    let name = program_name(path);
    let built = native::build(&program, &solvers, &name);
    let Some(ir) = built.ir else {
        eprintln!(
            "{path}: nothing written: an obligation isn't proved or an example didn't pass; `accord check {path}` shows which"
        );
        return match built.report.standing {
            Standing::Failed => ExitCode::from(1),
            _ => ExitCode::from(3),
        };
    };
    let stem = name.strip_suffix(".accord").unwrap_or(&name);
    let executable = format!("{stem}{}", std::env::consts::EXE_SUFFIX);
    let ll = format!("{stem}.ll");
    let receipt_name = format!("{stem}.receipt.json");
    let folder = Path::new(out);
    if let Err(error) =
        std::fs::create_dir_all(folder).and_then(|()| std::fs::write(folder.join(&ll), &ir))
    {
        return unwritable(out, &error);
    }
    if let Err(words) = native::link(&clang, &folder.join(&ll), &folder.join(&executable)) {
        eprintln!(
            "{path}: clang {} couldn't build {}, which is kept: {words}",
            clang.version(),
            folder.join(&ll).display()
        );
        return ExitCode::from(4);
    }
    let receipt = receipt::native_json(
        &built.report,
        path,
        &receipt::NativeOutput {
            executable: &executable,
            ir: &ll,
            clang: clang.version(),
        },
    );
    if let Err(error) = std::fs::write(folder.join(&receipt_name), receipt) {
        return unwritable(out, &error);
    }
    for file in [&executable, &ll, &receipt_name] {
        println!("{}", folder.join(file).display());
    }
    ExitCode::SUCCESS
}

/// Where the ledger for `target` sits: beside it, as a cache nobody commits.
fn ledger(target: &Path) -> std::path::PathBuf {
    if target.is_dir() {
        target.to_path_buf()
    } else {
        target.parent().unwrap_or(Path::new("")).to_path_buf()
    }
    .join(".accord")
}

/// Runs a file, or a folder as one program: its `main`, on `args`, once
/// every obligation is proved and every example passes.
fn run_main(path: &str, args: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let mut texts = Vec::new();
    for (index, arg) in args.enumerate() {
        match accord_runtime::decoded(index, arg) {
            Ok(text) => texts.push(text),
            Err(reason) => {
                eprintln!("{path}: {reason}");
                return ExitCode::from(4);
            }
        }
    }
    let target = Path::new(path);
    let sources = match sources(target, true) {
        Ok(sources) => sources,
        Err(diagnostic) => return check_error(path, false, diagnostic),
    };
    let solvers = match solvers(path, false) {
        Ok(solvers) => solvers.with_ledger(&ledger(target)),
        Err(code) => return code,
    };
    finished(path, accord::run(&sources, &texts, &solvers))
}

/// Serves requests with a file's, or a folder's as one program, `handle`,
/// once every obligation is proved and every example passes.
fn serve(path: &str, options: &Options) -> ExitCode {
    let target = Path::new(path);
    let sources = match sources(target, true) {
        Ok(sources) => sources,
        Err(diagnostic) => return check_error(path, false, diagnostic),
    };
    let solvers = || Ok(found_solvers()?.with_ledger(&ledger(target)));
    finished(path, accord::serve(&sources, options, path, solvers))
}

/// The exit code of a run of `path` that ended so, once standard error says
/// why it didn't finish.
fn finished(path: &str, ended: Result<Execution, Diagnostic>) -> ExitCode {
    match ended {
        Err(diagnostic) => check_error(path, false, diagnostic),
        Ok(Execution::NotRun(report)) => {
            eprintln!(
                "{path}: not run: an obligation isn't proved or an example didn't pass; `accord check {path}` shows which"
            );
            match report.standing {
                Standing::Failed => ExitCode::from(1),
                _ => ExitCode::from(3),
            }
        }
        Ok(Execution::Exited(code)) => ExitCode::from(code),
        Ok(Execution::Stopped(reason)) => {
            eprintln!("{path}: {reason}");
            ExitCode::from(4)
        }
        Ok(Execution::Misused(reason)) => {
            eprintln!("{path}: {reason}\n{}", usage());
            ExitCode::from(2)
        }
    }
}

/// Checks a file on its own, or a folder as one program: every `.accord` file
/// in it sees the others' declarations.
/// `check`'s flags, each at most once and in any order: whether to write
/// JSON, and whether to cross-check what the solvers proved of each machine.
fn check_flags(flags: &[String]) -> Option<(bool, bool)> {
    let (mut as_json, mut cross_check) = (false, false);
    for flag in flags {
        let seen = match flag.as_str() {
            "--json" => &mut as_json,
            "--cross-check" => &mut cross_check,
            _ => return None,
        };
        if *seen {
            return None;
        }
        *seen = true;
    }
    Some((as_json, cross_check))
}

fn check(path: &str, as_json: bool, cross_check: bool) -> ExitCode {
    let target = Path::new(path);
    let sources = match sources(target, false) {
        Ok(sources) => sources,
        Err(diagnostic) => return check_error(path, as_json, diagnostic),
    };
    let solvers = match solvers(path, as_json) {
        Ok(solvers) => {
            let solvers = solvers.with_ledger(&ledger(target)).with_mutation();
            if cross_check {
                solvers.with_cross_check()
            } else {
                solvers
            }
        }
        Err(code) => return code,
    };
    let checked = if target.is_dir() {
        verify_program(&sources, None, &solvers)
    } else {
        verify(&sources.packages[0].files[0].1, &solvers)
    };
    let report = match checked {
        Ok(report) => report,
        Err(diagnostic) => {
            return check_error(path, as_json, diagnostic);
        }
    };
    if as_json {
        println!("{}", receipt::json(&report, path));
    } else {
        // A function is named only when both solvers found no input.
        match accord::empty_domains(&sources, None, &report, &solvers) {
            Ok(names) => {
                for name in names {
                    println!(
                        "warning      {name}: no input satisfies all its `requires` clauses\n             \
                         The proof covers no calls. Check the requirements."
                    );
                }
            }
            Err(diagnostic) => eprintln!(
                "{path}: couldn't check whether any input satisfies the `requires` clauses: {}",
                diagnostic.message
            ),
        }
        match accord::idle_ensures(&sources, None, &report, &solvers) {
            Ok(idle) => {
                for idle in idle {
                    println!(
                        "warning      {}: no input satisfies the left side of an `implies`\n             \
                         line {}: {}\n             \
                         That part of the clause claims nothing. Check its condition.",
                        idle.function, idle.line, idle.clause
                    );
                }
            }
            Err(diagnostic) => eprintln!(
                "{path}: couldn't check whether any input satisfies the left side of each `implies`: {}",
                diagnostic.message
            ),
        }
        println!("{}", receipt::text(&report));
    }
    match report.standing {
        Standing::Verified => ExitCode::SUCCESS,
        Standing::Failed => ExitCode::from(1),
        Standing::Incomplete | Standing::Unverified => ExitCode::from(3),
    }
}

/// The solvers the environment names, or, once their absence is reported
/// as a rejection of `path`, the exit code that ends the command.
fn solvers(path: &str, as_json: bool) -> Result<Solvers, ExitCode> {
    found_solvers().map_err(|diagnostic| check_error(path, as_json, diagnostic))
}

/// The solvers the environment names.
fn found_solvers() -> Result<Solvers, Diagnostic> {
    Solvers::from_env().map_err(|message| Diagnostic {
        code: DiagnosticCode::SolverUnavailable,
        file: None,
        line: 0,
        message,
    })
}

fn check_error(path: &str, as_json: bool, diagnostic: Diagnostic) -> ExitCode {
    if as_json {
        println!("{}", receipt::rejection(&diagnostic, path));
    } else {
        // A folder's diagnostic names its file within the folder; a file's
        // own path already names it.
        let place = match &diagnostic.file {
            Some(file) if Path::new(path).is_dir() => {
                Path::new(path).join(file).display().to_string()
            }
            _ => path.to_string(),
        };
        if diagnostic.line == 0 {
            eprintln!(
                "{place}: {} [{}]",
                diagnostic.message,
                diagnostic.code.name()
            );
        } else {
            eprintln!(
                "{place}:{}: {} [{}]",
                diagnostic.line,
                diagnostic.message,
                diagnostic.code.name()
            );
        }
    }
    ExitCode::from(4)
}

/// A file's text, or stdin's for `-`.
fn read(path: &str) -> Result<String, ExitCode> {
    if Path::new(path).is_dir() {
        eprintln!(
            "{path}: is a folder; `accord diff` compares two files\n{}",
            usage()
        );
        return Err(ExitCode::from(2));
    }
    let read = if path == "-" {
        std::io::read_to_string(std::io::stdin())
    } else {
        std::fs::read_to_string(path)
    };
    read.map_err(|error| {
        eprintln!("{path}: {error}");
        ExitCode::from(4)
    })
}

fn compare(old_path: &str, new_path: &str, as_json: bool) -> ExitCode {
    if old_path == "-" && new_path == "-" {
        eprintln!("only one side can be read from stdin\n{}", usage());
        return ExitCode::from(2);
    }
    let (old, new) = match read(old_path).and_then(|old| Ok((old, read(new_path)?))) {
        Ok(sides) => sides,
        Err(code) => return code,
    };
    let solvers = match Solvers::from_env() {
        Ok(solvers) => solvers,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(4);
        }
    };
    let comparison = match diff::diff(&old, &new, &solvers) {
        Ok(comparison) => comparison,
        Err((side, diagnostic)) => {
            let path = match side {
                diff::Side::Old => old_path,
                diff::Side::New => new_path,
            };
            eprintln!("{path}:{}: {}", diagnostic.line, diagnostic.message);
            return ExitCode::from(4);
        }
    };
    if as_json {
        println!("{}", diff::json(&comparison, old_path, new_path));
    } else {
        println!("{}", diff::text(&comparison));
    }
    match comparison.verdict {
        diff::Verdict::Kept => ExitCode::SUCCESS,
        diff::Verdict::Weakened => ExitCode::from(1),
        diff::Verdict::Undecided => ExitCode::from(3),
    }
}
