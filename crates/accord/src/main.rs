//! The `accord` command.

use std::collections::HashSet;
use std::io::Write as _;
use std::process::ExitCode;

use std::path::{Path, PathBuf};

use accord_runtime::net::{FLAGS, Options};

use accord::format::{FormatError, format_source};
use accord::{
    Diagnostic, DiagnosticCode, Execution, MANIFEST, Overlay, Package, Solvers, Sources, Standing,
    build, diff, fast_check, load, native, receipt, verify, verify_program,
};

/// The usage of every command but `serve`, whose flags the runtime names.
const USAGE: &str = "usage: accord init [folder]\n       accord check <file or folder> [--verbose | --json] [--cross-check] [--jobs N]\n       accord diff <old> <new> [--json]    (either file may be `-` for stdin)\n       accord fmt <file or folder>... [--check]\n       accord fmt - [--check]    (stdin to stdout)\n       accord lsp    (language server on stdin and stdout)\n       accord build <file or folder> --out <folder>\n       accord build <file or folder> --target native --out <folder> [--entry main|handle]\n       accord build <file or folder> --target c --out <folder>\n       accord run <file or folder> [argument...]\n       accord --version";

/// How each command is used.
fn usage() -> String {
    let serve = FLAGS.map(|flags| format!("\n       accord serve <file or folder> {flags}"));
    USAGE.to_string()
        + &serve.concat()
        + "\nIn a folder that holds an `accord.toml`, `check`, `fmt`, `build`, `run` and `serve` use `.` when no file or folder is given."
}

/// Says what is wrong with the command line, unless it is empty, and how each
/// command is used.
fn misused(problem: &str) -> ExitCode {
    if !problem.is_empty() {
        eprintln!("{problem}");
    }
    eprintln!("{}", usage());
    ExitCode::from(2)
}

/// `.` where the current folder itself holds an `accord.toml`, for a command
/// given no file or folder; otherwise what is wrong. The folders above aren't
/// searched.
fn current_package() -> Result<&'static str, String> {
    if Path::new(MANIFEST).is_file() {
        Ok(".")
    } else {
        Err(format!(
            "no file or folder is given, and the current folder has no `{MANIFEST}`"
        ))
    }
}

/// The file or folder a command was given and the flags after it.
fn target_and_flags(given: &[String]) -> Result<(&str, &[String]), String> {
    match given {
        [path, flags @ ..] if !path.starts_with('-') => Ok((path, flags)),
        flags => Ok((current_package()?, flags)),
    }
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
/// compared.
/// `fmt`'s: 0 every file is formatted; 1 `--check` found one that isn't; 3 the
/// folders hold no `.accord` file; 101 the formatter's own check of its output
/// failed, with nothing written. 4, for a file that couldn't be parsed, read or
/// written, comes before 1, and the other files are still formatted.
/// `init`'s: 0 once the package is written; 4 when its folder already holds an
/// `accord.toml` or a `main.accord`, can't name a package or can't be written.
/// `lsp`'s: 0 once the client asked it to shut down and exit, or its input
/// ended; 1 for an exit without a shutdown, or input that isn't the protocol.
/// For all, 2 is a usage error, a folder given to `diff` included,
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
            None => match current_package() {
                Ok(path) => run_main(path, given),
                Err(problem) => misused(&problem),
            },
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
        [command, given @ ..] if command == "check" => match target_and_flags(given) {
            Ok((path, flags)) => match check_flags(flags) {
                Some((output, cross_check, jobs)) => check(path, output, cross_check, jobs),
                None => misused(""),
            },
            Err(problem) => misused(&problem),
        },
        [command, given @ ..] if command == "build" => match target_and_flags(given) {
            Ok((path, flags)) => match build_flags(flags) {
                Ok((Target::TypeScript, out)) => build_modules(path, out),
                Ok((Target::Native(entry), out)) => build_native(path, out, entry),
                Ok((Target::C, out)) => build_c(path, out),
                Err(problem) => misused(problem.trim_end()),
            },
            Err(problem) => misused(&problem),
        },
        [command, given @ ..] if command == "serve" => match target_and_flags(given) {
            Ok((path, flags)) => match Options::from_flags(flags) {
                Some(options) => serve(path, &options),
                None => misused(""),
            },
            Err(problem) => misused(&problem),
        },
        [command] if command == "init" => init("."),
        [command, folder] if command == "init" && !folder.starts_with('-') => init(folder),
        [command, old, new] if command == "diff" => compare(old, new, false),
        [command, old, new, flag] if command == "diff" && flag == "--json" => {
            compare(old, new, true)
        }
        [command] if command == "lsp" => {
            ExitCode::from(u8::try_from(accord::lsp::run_stdio()).unwrap_or(1))
        }
        [command, given @ ..] if command == "fmt" => match fmt_arguments(given) {
            Ok((paths, only_check)) if paths == ["-"] => fmt_stdin(only_check),
            Ok((paths, only_check)) => fmt(&paths, only_check),
            Err(problem) => misused(&problem),
        },
        _ => misused(""),
    }
}

/// The program `accord init` writes, whose contract the solvers prove.
const MAIN: &str = "/// The program's exit code: 0 says it succeeded.
fn main(args: List<Text>) -> i32
    ensures result == 0
{
    0
}
";

/// Writes a new package in `folder`, created if it is missing: its
/// `accord.toml`, named after the folder, and a `main.accord`. The folder's
/// `.gitignore` leaves out the evidence that checks keep.
fn init(folder: &str) -> ExitCode {
    match new_package(Path::new(folder)) {
        Ok(written) => {
            for file in written {
                println!("{}", file.display());
            }
            ExitCode::SUCCESS
        }
        Err((place, reason)) => check_error(&place.to_string_lossy(), false, unavailable(&reason)),
    }
}

/// The files [`init`] wrote, or the path that stopped it and why. Everything
/// that can be refused is, before anything is written.
fn new_package(folder: &Path) -> Result<Vec<PathBuf>, (PathBuf, String)> {
    let at = |path: &Path| {
        let path = path.to_path_buf();
        move |error: std::io::Error| (path, error.to_string())
    };
    // `.` and `..` have no name of their own.
    let own = match folder.file_name() {
        Some(name) => Some(name.to_os_string()),
        None => std::fs::canonicalize(folder)
            .map_err(at(folder))?
            .file_name()
            .map(std::ffi::OsStr::to_os_string),
    };
    let own = own.unwrap_or_default().to_string_lossy().into_owned();
    let name = Package::name_for(&own).map_err(|_| {
        let reason = format!(
            "the folder's name, `{own}`, can't be made a package's: that is lowercase letters, digits and `_`, starting with a letter, and not a keyword or `std`"
        );
        (folder.to_path_buf(), reason)
    })?;
    let (manifest, main) = (folder.join(MANIFEST), folder.join("main.accord"));
    for path in [&manifest, &main] {
        if std::fs::symlink_metadata(path).is_ok() {
            let reason = "already exists, and `accord init` overwrites nothing";
            return Err((path.clone(), reason.to_string()));
        }
    }
    let gitignore = folder.join(".gitignore");
    let ignored = match std::fs::read(&gitignore) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(at(&gitignore)(error)),
    };

    std::fs::create_dir_all(folder).map_err(at(folder))?;
    let mut written = vec![manifest.clone(), main.clone()];
    if let Some(line) = ledger_ignored(&ignored) {
        std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&gitignore)
            .and_then(|mut file| file.write_all(line.as_bytes()))
            .map_err(at(&gitignore))?;
        written.push(gitignore);
    }
    // Fails for a file that appeared since it was looked for.
    let create = |path: &Path, content: &str| {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .and_then(|mut file| file.write_all(content.as_bytes()))
            .map_err(at(path))
    };
    create(&main, MAIN)?;
    create(&manifest, &format!("[package]\nname = \"{name}\"\n"))?;
    Ok(written)
}

/// What to append to a `.gitignore` so that it lists `.accord/`; None when it
/// does already.
fn ledger_ignored(content: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(content);
    let listed = |line: &str| line.trim().trim_matches('/') == ".accord";
    if text.lines().any(listed) {
        return None;
    }
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let before = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        end
    };
    Some(format!("{before}.accord/{end}"))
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
    let source = std::fs::read_to_string(target).map_err(|error| unavailable(&error))?;
    Ok(Sources::files(vec![(name, source)]))
}

/// A file or folder that couldn't be read or written, and why.
fn unavailable(reason: &impl ToString) -> Diagnostic {
    Diagnostic {
        code: DiagnosticCode::InputUnavailable,
        file: None,
        line: 0,
        message: reason.to_string(),
    }
}

fn unwritable(path: &str, error: &std::io::Error) -> ExitCode {
    check_error(path, false, unavailable(error))
}

/// What `accord build` writes.
enum Target {
    TypeScript,
    Native(Entry),
    /// A shared library with a C interface.
    C,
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
/// `--target typescript|native|c`, `typescript` when not given, and, for an
/// executable alone, `--entry main|handle`, `main` when not given. Gives what is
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
        None | Some("typescript" | "c") if entry.is_some() => {
            return Err("`--entry` needs `--target native`\n".to_string());
        }
        None | Some("typescript") => Target::TypeScript,
        Some("native") => Target::Native(native),
        Some("c") => Target::C,
        Some(other) => {
            return Err(format!(
                "`--target` takes typescript, native or c, not `{other}`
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
    let built = match build(&sources, &solvers.with_shared_ledger()) {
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

/// The clang native code is compiled with, or the exit code once standard
/// error says why there is none.
fn clang(path: &str) -> Result<native::Clang, ExitCode> {
    native::Clang::from_env().map_err(|message| {
        let missing = Diagnostic {
            code: DiagnosticCode::ToolchainUnavailable,
            file: None,
            line: 0,
            message,
        };
        check_error(path, false, missing)
    })
}

/// Writes a file, or a folder as one program, as a shared library in `out`,
/// with its C header, its Python and Rust bindings, its LLVM IR and its
/// receipt, once every obligation is proved and every example passes. Nothing
/// is written when clang can't be found or a `pub fn` can't be exported.
fn build_c(path: &str, out: &str) -> ExitCode {
    let sources = match sources(Path::new(path), true) {
        Ok(sources) => sources,
        Err(diagnostic) => return check_error(path, false, diagnostic),
    };
    let solvers = match solvers(path, false) {
        Ok(solvers) => solvers,
        Err(code) => return code,
    };
    let clang = match clang(path) {
        Ok(clang) => clang,
        Err(code) => return code,
    };
    let full = program_name(path);
    let name = full.strip_suffix(".accord").unwrap_or(&full);
    let built = match native::cabi::build(&sources, &solvers.with_shared_ledger(), name) {
        Ok(built) => built,
        Err(diagnostic) => return check_error(path, false, diagnostic),
    };
    let Some(files) = built.files else {
        eprintln!(
            "{path}: nothing written: an obligation isn't proved or an example didn't pass; `accord check {path}` shows which"
        );
        return match built.report.standing {
            Standing::Failed => ExitCode::from(1),
            _ => ExitCode::from(3),
        };
    };
    let folder = Path::new(out);
    let ll = folder.join(format!("{name}.ll"));
    let library = folder.join(native::cabi::file_name(name));
    if let Err(error) =
        std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&ll, &files.ir))
    {
        return unwritable(out, &error);
    }
    if let Err(words) = native::cabi::link(&clang, &ll, &library) {
        eprintln!(
            "{path}: clang {} couldn't build {}, which is kept: {words}",
            clang.version(),
            ll.display()
        );
        return ExitCode::from(4);
    }
    println!("{}", library.display());
    if cfg!(windows) {
        // The linker wrote it: what a program links to use the library.
        println!("{}", folder.join(format!("{name}.lib")).display());
    }
    println!("{}", ll.display());
    for (extension, content) in [
        ("h", files.header),
        ("py", files.python),
        ("rs", files.rust),
        ("receipt.json", receipt::json(&built.report, path)),
    ] {
        let file = folder.join(format!("{name}.{extension}"));
        if let Err(error) = std::fs::write(&file, content) {
            return unwritable(out, &error);
        }
        println!("{}", file.display());
    }
    ExitCode::SUCCESS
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
    let name = program_name(path);
    if std::env::var_os("ACCORD_BACKEND").as_deref() == Some("fast_x64".as_ref()) {
        #[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
        {
            let stem = name.strip_suffix(".accord").unwrap_or(&name);
            let folder = Path::new(out);
            let obj = folder.join(format!("{stem}.obj"));
            let exe = folder.join(format!("{stem}.exe"));
            let receipt_path = folder.join(format!("{stem}.receipt.json"));
            let report = match native::direct(
                &program,
                &solvers.with_shared_ledger(),
                &name,
                &obj,
                &exe,
            ) {
                Ok((report, true)) => report,
                Ok((report, false)) => {
                    eprintln!(
                        "{path}: nothing written: an obligation isn't proved or an example didn't pass; `accord check {path}` shows which"
                    );
                    return ExitCode::from(if matches!(report.standing, Standing::Failed) {
                        1
                    } else {
                        3
                    });
                }
                Err(e) => {
                    eprintln!("{path}: fast_x64: {e}");
                    return ExitCode::from(4);
                }
            };
            if let Err(e) = std::fs::write(&receipt_path, receipt::json(&report, path)) {
                return unwritable(out, &e);
            }
            for file in [exe.clone(), obj, receipt_path] {
                println!("{}", file.display());
            }
            if std::env::var_os("ACCORD_DEV_DLL").as_deref() != Some("0".as_ref())
                && !native::shared::NAME.is_empty()
            {
                println!("{}", exe.with_file_name(native::shared::NAME).display());
            }
            return ExitCode::SUCCESS;
        }
        #[cfg(not(all(windows, target_arch = "x86_64", target_env = "msvc")))]
        {
            eprintln!("fast_x64 requires Windows x86-64 MSVC");
            return ExitCode::from(4);
        }
    }
    let clang = match clang(path) {
        Ok(clang) => clang,
        Err(code) => return code,
    };
    let built = match native::build(&program, &solvers.with_shared_ledger(), &name) {
        Ok(built) => built,
        Err(diagnostic) => return check_error(path, false, diagnostic),
    };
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
        Ok(solvers)
            if std::env::var_os("ACCORD_BACKEND").as_deref() == Some("fast_x64_ram".as_ref()) =>
        {
            solvers
        }
        Ok(solvers) => solvers.with_shared_ledger(),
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
    let solvers = || Ok(found_solvers()?.with_shared_ledger());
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

#[derive(PartialEq)]
enum CheckOutput {
    Concise,
    Verbose,
    Json,
}

/// Each check flag may appear once, with at most one output format.
fn check_flags(flags: &[String]) -> Option<(CheckOutput, bool, Option<std::num::NonZeroUsize>)> {
    let mut jobs = None;
    let mut flags = flags.iter();
    let mut output = CheckOutput::Concise;
    let mut cross_check = false;
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--jobs" if jobs.is_none() => jobs = Some(flags.next()?.parse().ok()?),
            "--json" if output == CheckOutput::Concise => output = CheckOutput::Json,
            "--verbose" if output == CheckOutput::Concise => output = CheckOutput::Verbose,
            "--cross-check" if !cross_check => cross_check = true,
            _ => return None,
        }
    }
    Some((output, cross_check, jobs))
}

/// Checks a file on its own, or a folder as one program.
fn check(
    path: &str,
    output: CheckOutput,
    cross_check: bool,
    jobs: Option<std::num::NonZeroUsize>,
) -> ExitCode {
    let as_json = output == CheckOutput::Json;
    if jobs.is_none()
        && std::env::var_os("ACCORD_JOBS").is_some_and(|v| {
            v.to_str()
                .and_then(|s| s.parse::<std::num::NonZeroUsize>().ok())
                .is_none()
        })
    {
        return misused("ACCORD_JOBS must be a positive integer");
    }
    let target = Path::new(path);
    let sources = match sources(target, false) {
        Ok(sources) => sources,
        Err(diagnostic) => return check_error(path, as_json, diagnostic),
    };
    let solvers = match Solvers::from_env_with_jobs(jobs)
        .map_err(|e| check_error(path, as_json, solver_error(e)))
    {
        Ok(solvers) => {
            let solvers = solvers.with_shared_ledger().with_mutation();
            if cross_check {
                solvers.with_cross_check()
            } else {
                solvers
            }
        }
        Err(code) => return code,
    };
    let standalone = (!target.is_dir()).then(|| sources.packages[0].files[0].1.as_str());
    let checked = if !as_json {
        accord::check_text(&sources, standalone, &solvers)
    } else {
        match standalone {
            Some(source) => verify(source, &solvers),
            None => verify_program(&sources, None, &solvers),
        }
        .map(|report| (report, Ok((Vec::new(), Vec::new()))))
    };
    let (report, warnings) = match checked {
        Ok(result) => result,
        Err(diagnostic) => {
            return check_error(path, as_json, diagnostic);
        }
    };
    if as_json {
        println!("{}", receipt::json(&report, path));
    } else {
        // A function is named only when both solvers found no input.
        let mut messages = Vec::new();
        match warnings {
            Ok((names, idle)) => {
                for name in names {
                    messages.push(format!(
                        "warning      {name}: no input satisfies all its `requires` clauses\n             \
                         The proof covers no calls. Check the requirements."
                    ));
                }
                for idle in idle {
                    messages.push(format!(
                        "warning      {}: no input satisfies the left side of an `implies`\n             \
                         line {}: {}\n             \
                         That part of the clause claims nothing. Check its condition.",
                        idle.function, idle.line, idle.clause
                    ));
                }
            }
            Err(diagnostic) => {
                eprintln!(
                    "{path}: couldn't check whether any input satisfies the `requires` clauses: {}",
                    diagnostic.message
                );
                eprintln!(
                    "{path}: couldn't check whether any input satisfies the left side of each `implies`: {}",
                    diagnostic.message
                );
            }
        }
        let verbose = output == CheckOutput::Verbose;
        println!("{}", receipt::check_output(&report, verbose, messages));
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
    Solvers::from_env().map_err(solver_error)
}

fn solver_error(message: String) -> Diagnostic {
    Diagnostic {
        code: DiagnosticCode::SolverUnavailable,
        file: None,
        line: 0,
        message,
    }
}

/// Where an imported package's file is, which a diagnostic of the program in
/// `folder` names after its package, as `lib/lib.accord`. None for a file of
/// the folder itself.
fn imported_file(folder: &Path, file: &str) -> Option<String> {
    if !file.contains('/') {
        return None;
    }
    let mut paths = fast_check(folder, &Overlay::new()).paths;
    Some(paths.remove(file)?.display().to_string())
}

fn check_error(path: &str, as_json: bool, mut diagnostic: Diagnostic) -> ExitCode {
    if let Some(file) = &mut diagnostic.file
        && let Some(place) = imported_file(Path::new(path), file)
    {
        *file = place;
    }
    if as_json {
        println!("{}", receipt::rejection(&diagnostic, path));
    } else {
        // A folder's diagnostic names its file within the folder, or by its
        // whole path; a file's own path already names it.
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

/// `fmt`'s paths, or `-` alone, and whether `--check`, given at most once and
/// anywhere, asks only whether they are formatted. Gives what is wrong, as a
/// line to print before the usage, when they don't parse.
fn fmt_arguments(given: &[String]) -> Result<(Vec<&str>, bool), String> {
    let (mut paths, mut only_check) = (Vec::new(), false);
    for argument in given {
        match argument.as_str() {
            "--check" if only_check => return Err("`--check` is given twice".to_string()),
            "--check" => only_check = true,
            flag if flag.starts_with('-') && flag != "-" => {
                return Err(format!("`accord fmt` has no flag `{flag}`"));
            }
            path => paths.push(path),
        }
    }
    if paths.is_empty() {
        paths.push(current_package()?);
    }
    if paths.len() > 1 && paths.contains(&"-") {
        return Err("`-` can't be combined with other paths".to_string());
    }
    Ok((paths, only_check))
}

/// Reports why `path` wasn't formatted, and gives the exit code for it.
fn unformatted(path: &str, error: FormatError) -> ExitCode {
    match error {
        FormatError::Parse(diagnostic) => check_error(path, false, diagnostic),
        FormatError::Fault(message) => {
            eprintln!("{path}: compiler fault, nothing written: {message}");
            ExitCode::from(101)
        }
    }
}

/// Formats stdin to stdout, or only says through the exit code whether it is
/// formatted.
fn fmt_stdin(only_check: bool) -> ExitCode {
    let source = match std::io::read_to_string(std::io::stdin()) {
        Ok(source) => source,
        Err(error) => return check_error("-", false, unavailable(&error)),
    };
    let formatted = match format_source(&source) {
        Ok(formatted) => formatted,
        Err(error) => return unformatted("-", error),
    };
    if only_check {
        return ExitCode::from(u8::from(formatted != source));
    }
    let mut stdout = std::io::stdout().lock();
    match stdout
        .write_all(formatted.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => unwritable("-", &error),
    }
}

/// Formats files, and every `.accord` file in folders, in place, or only
/// lists those that aren't formatted. Every file is formatted in memory
/// before the first is written, so a compiler fault leaves all as they were.
fn fmt(paths: &[&str], only_check: bool) -> ExitCode {
    let (mut files, mut failed) = (Vec::new(), false);
    for path in paths {
        if Path::new(path).is_dir() {
            failed |= !accord_files(Path::new(path), &mut files);
        } else {
            files.push(PathBuf::from(path));
        }
    }
    if files.is_empty() && !failed {
        eprintln!("{}: no `.accord` file found", paths.join(", "));
        return ExitCode::from(3);
    }

    let (mut changed, mut fault, mut seen) = (Vec::new(), None, HashSet::new());
    for file in files {
        // A file given twice, or inside a folder also given, is one file.
        if std::fs::canonicalize(&file).is_ok_and(|full| !seen.insert(full)) {
            continue;
        }
        let shown = file.display().to_string();
        let source = match std::fs::read_to_string(&file) {
            Ok(source) => source,
            Err(error) => {
                check_error(&shown, false, unavailable(&error));
                failed = true;
                continue;
            }
        };
        match format_source(&source) {
            Ok(formatted) if formatted == source => {}
            Ok(formatted) => changed.push((file, formatted)),
            Err(error @ FormatError::Fault(_)) => fault = Some(unformatted(&shown, error)),
            Err(error) => {
                unformatted(&shown, error);
                failed = true;
            }
        }
    }
    if let Some(code) = fault {
        return code;
    }

    for (file, formatted) in &changed {
        let shown = file.display();
        if !only_check && let Err(reason) = replace(file, formatted) {
            check_error(&shown.to_string(), false, unavailable(&reason));
            failed = true;
            continue;
        }
        println!("{shown}");
    }
    if failed {
        ExitCode::from(4)
    } else {
        ExitCode::from(u8::from(only_check && !changed.is_empty()))
    }
}

/// Adds the `.accord` files in `folder` and its subfolders to `files`, sorted,
/// without hidden folders, `target`, `node_modules` and symlinks. Reports what
/// can't be read, and gives whether everything could.
fn accord_files(folder: &Path, files: &mut Vec<PathBuf>) -> bool {
    let (mut found, mut pending, mut complete) = (Vec::new(), vec![folder.to_path_buf()], true);
    while let Some(folder) = pending.pop() {
        let read = std::fs::read_dir(&folder).and_then(|entries| {
            for entry in entries {
                let entry = entry?;
                // The entry's own type: a symlink is neither file nor folder.
                let (kind, path) = (entry.file_type()?, entry.path());
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if kind.is_dir() {
                    if !name.starts_with('.') && name != "target" && name != "node_modules" {
                        pending.push(path);
                    }
                } else if kind.is_file() && path.extension().is_some_and(|e| e == "accord") {
                    found.push(path);
                }
            }
            Ok(())
        });
        if let Err(error) = read {
            check_error(&folder.display().to_string(), false, unavailable(&error));
            complete = false;
        }
    }
    found.sort();
    files.append(&mut found);
    complete
}

/// Atomically replaces the content of `file`, or of the file it links to,
/// unless that file can't be written: a rename alone would replace it.
fn replace(file: &Path, content: &str) -> Result<(), String> {
    let target = std::fs::canonicalize(file).map_err(|error| error.to_string())?;
    let permissions = std::fs::metadata(&target)
        .map_err(|error| error.to_string())?
        .permissions();
    if permissions.readonly() {
        return Err("the file is read-only".to_string());
    }
    std::fs::OpenOptions::new()
        .write(true)
        .open(&target)
        .map_err(|error| error.to_string())?;
    let target = target
        .to_str()
        .ok_or("the file's path isn't valid Unicode")?;
    accord_runtime::os::write_file(target, content.as_bytes())
}
