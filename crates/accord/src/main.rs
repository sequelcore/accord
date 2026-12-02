//! The `accord` command.

use std::process::ExitCode;

use std::path::Path;

use accord::{
    Diagnostic, DiagnosticCode, Execution, Solvers, Standing, build, diff, receipt, verify,
    verify_folder,
};

const USAGE: &str = "usage: accord check <file or folder> [--json] [--cross-check]\n       accord diff <old> <new> [--json]    (either file may be `-` for stdin)\n       accord build <file or folder> --out <folder>\n       accord run <file or folder> [argument...]\n       accord --version";

/// `check`'s exit code follows the file's standing: 0 verified; 1 failed (an
/// obligation refuted or an example failed); 3 incomplete or unverified
/// (nothing failed, but something wasn't proved or nothing was checked).
/// `build`'s: 0 every module written; 1 failed and 3 not every obligation
/// proved, as for `check`, with nothing written.
/// `run`'s: the exit code `main` gives, once every obligation is proved and
/// every example passes; otherwise 1 and 3, as for `build`, with nothing
/// run, and 4 when `main` couldn't be run or gave no exit code.
/// `diff`'s: 0 no contract got weaker; 1 one got weaker or incomparable, or a
/// function was removed; 3 nothing proved weaker, but something couldn't be
/// compared. For both, 2 is a usage error, a folder given to `diff` included,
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
                eprintln!("{USAGE}");
                ExitCode::from(2)
            }
        };
    }
    let Some(args) = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string().ok())
        .collect::<Option<Vec<String>>>()
    else {
        eprintln!("accord: an argument isn't valid Unicode\n{USAGE}");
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
                eprintln!("{USAGE}");
                ExitCode::from(2)
            }
        },
        [command, path, flag, out] if command == "build" && flag == "--out" => {
            build_modules(path, out)
        }
        [command, old, new] if command == "diff" => compare(old, new, false),
        [command, old, new, flag] if command == "diff" && flag == "--json" => {
            compare(old, new, true)
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// A folder's `.accord` files, not its subfolders', in name order, each with
/// its source.
fn folder(dir: &Path) -> std::io::Result<Vec<(String, String)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_file() && path.extension().is_some_and(|e| e == "accord") {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            files.push((name.unwrap_or_default(), std::fs::read_to_string(&path)?));
        }
    }
    files.sort();
    Ok(files)
}

/// A folder's files, or one file with its name, or with no name when
/// `named` is false.
fn sources(target: &Path, named: bool) -> std::io::Result<Vec<(String, String)>> {
    if target.is_dir() {
        return folder(target);
    }
    let name = match target.file_name() {
        Some(name) if named => name.to_string_lossy().into_owned(),
        _ => String::new(),
    };
    Ok(vec![(name, std::fs::read_to_string(target)?)])
}

fn unreadable(path: &str, error: &std::io::Error) -> ExitCode {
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

/// Writes a file, or a folder as one program, as TypeScript modules in
/// `out`, once every obligation is proved and every example passes.
fn build_modules(path: &str, out: &str) -> ExitCode {
    let sources = match sources(Path::new(path), true) {
        Ok(sources) => sources,
        Err(error) => return unreadable(path, &error),
    };
    let solvers = match Solvers::from_env() {
        Ok(solvers) => solvers,
        Err(message) => {
            return check_error(
                path,
                false,
                Diagnostic {
                    code: DiagnosticCode::SolverUnavailable,
                    file: None,
                    line: 0,
                    message,
                },
            );
        }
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
            std::fs::write(&file, &module.source)?;
            println!("{}", file.display());
            Ok(())
        })
    });
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => unreadable(out, &error),
    }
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
        match arg.into_string() {
            Ok(text) => texts.push(text),
            Err(_) => {
                eprintln!("{path}: argument {} isn't valid Unicode", index + 1);
                return ExitCode::from(4);
            }
        }
    }
    let target = Path::new(path);
    let sources = match sources(target, true) {
        Ok(sources) => sources,
        Err(error) => return unreadable(path, &error),
    };
    let solvers = match Solvers::from_env() {
        Ok(solvers) => solvers.with_ledger(&ledger(target)),
        Err(message) => {
            return check_error(
                path,
                false,
                Diagnostic {
                    code: DiagnosticCode::SolverUnavailable,
                    file: None,
                    line: 0,
                    message,
                },
            );
        }
    };
    match accord::run(&sources, &texts, &solvers) {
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
        Err(error) => {
            return check_error(
                path,
                as_json,
                Diagnostic {
                    code: DiagnosticCode::InputUnavailable,
                    file: None,
                    line: 0,
                    message: error.to_string(),
                },
            );
        }
    };
    let solvers = match Solvers::from_env() {
        Ok(solvers) => {
            let solvers = solvers.with_ledger(&ledger(target)).with_mutation();
            if cross_check {
                solvers.with_cross_check()
            } else {
                solvers
            }
        }
        Err(message) => {
            return check_error(
                path,
                as_json,
                Diagnostic {
                    code: DiagnosticCode::SolverUnavailable,
                    file: None,
                    line: 0,
                    message,
                },
            );
        }
    };
    let checked = if target.is_dir() {
        verify_folder(&sources, None, &solvers)
    } else {
        verify(&sources[0].1, &solvers)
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
        println!("{}", receipt::text(&report));
    }
    match report.standing {
        Standing::Verified => ExitCode::SUCCESS,
        Standing::Failed => ExitCode::from(1),
        Standing::Incomplete | Standing::Unverified => ExitCode::from(3),
    }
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
        eprintln!("{path}: is a folder; `accord diff` compares two files\n{USAGE}");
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
        eprintln!("only one side can be read from stdin\n{USAGE}");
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
