//! A checked program as a native executable: LLVM IR written as text,
//! compiled and linked by clang with the native runtime, which `accord`
//! embeds (`crates/accord-runtime`, built by `build.rs`).
//!
//! Only sites authorized by the proof cone and translation validator may
//! lose their checks. No proof-dependent LLVM flags are emitted. Native code
//! is tested against the interpreter, not proved equivalent to it.
//!
//! So far it builds `Bool`, `u8`, `i32`, `i64`, enums, records, `Text`,
//! `Bytes`, lists, `if`, `let`, `match`, decision tables, calls, the
//! runtime's `write_stdout`, `write_stderr`, `environment`, `stdin_chunks`,
//! `items`, `open_file`, `file_size`, `open_database`, `apply` and `select`,
//! and both kinds of `fold` ([`ir`]).
//! Every function goes through the IR with explicit ownership (`flow`):
//! lowered (`lower`), its reference counts inserted (`counts`) and checked
//! (`ownership`) on every build, then written as LLVM (`emit`); no other
//! code writes LLVM. A program is refused for the first construct lowering
//! declines that evaluation reaches from `main`, a call reaching its callee
//! first, with the line it names; from `handle` when the executable serves
//! requests ([`handler`]). A failed ownership check returns a compiler
//! fault naming the function before the build writes anything.

pub mod cabi;
mod counts;
#[cfg(test)]
mod differential;
mod emit;
#[cfg(all(target_arch = "x86_64", any(test, all(windows, target_env = "msvc"))))]
pub(crate) mod fast_x64;
mod flow;
mod ir;
mod lower;
mod maps;
mod ownership;
mod validate;

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::syntax::Program;
use crate::{Diagnostic, DiagnosticCode, Report, Solvers, Sources};

/// The LLVM majors whose clang Accord is tested with, lowest and highest. A
/// clang outside them is refused: textual IR has no compatibility promise.
pub const LLVM_MAJORS: (u32, u32) = (20, 23);

/// The native runtime, as a static library, and the system libraries it
/// needs, as rustc lists them.
const RUNTIME: &[u8] = include_bytes!(env!("ACCORD_RUNTIME_LIBRARY"));
const RUNTIME_LINK: &str = env!("ACCORD_RUNTIME_LINK");

/// The library's file name, as the linker expects it.
const RUNTIME_NAME: &str = if cfg!(target_env = "msvc") {
    "accord_runtime.lib"
} else {
    "libaccord_runtime.a"
};

/// A clang within [`LLVM_MAJORS`].
#[derive(Clone, Debug)]
pub struct Clang {
    path: PathBuf,
    version: String,
}

impl Clang {
    /// The clang `ACCORD_CLANG` names, or the one on the `PATH`, once its
    /// version is read and found within [`LLVM_MAJORS`]; otherwise why not.
    pub fn from_env() -> Result<Clang, String> {
        let (low, high) = LLVM_MAJORS;
        let needs = format!("native code needs clang for LLVM {low} to {high}");
        let path = crate::solver::locate("ACCORD_CLANG", "clang")
            .map_err(|message| format!("{message}; {needs}"))?;
        let shown = path.display();
        let answer = Command::new(&path)
            .arg("--version")
            .output()
            .map_err(|error| format!("`{shown}` doesn't run: {error}; {needs}"))?;
        let answer = String::from_utf8_lossy(&answer.stdout);
        let first = answer.lines().next().unwrap_or("");
        let Some(version) = version_of(first) else {
            return Err(format!(
                "`{shown}` doesn't answer `--version` as clang does; {needs}: set ACCORD_CLANG to one"
            ));
        };
        if first.starts_with("Apple clang") {
            return Err(format!(
                "`{shown}` is Apple clang {version}, whose version names no LLVM release; {needs}: set ACCORD_CLANG to one, such as Homebrew's llvm@{low}"
            ));
        }
        let major: u32 = version
            .split('.')
            .next()
            .and_then(|major| major.parse().ok())
            .unwrap_or(0);
        if !(low..=high).contains(&major) {
            return Err(format!(
                "`{shown}` is clang {version}, outside LLVM {low} to {high}, the versions Accord is tested with: set ACCORD_CLANG to one in range"
            ));
        }
        Ok(Clang { path, version })
    }

    /// Its version, as `clang --version` gives it: `20.1.8`.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Ask clang to search its installation directory and executable path.
    fn has_lld(&self) -> bool {
        let linker = if cfg!(target_env = "msvc") {
            "lld-link"
        } else if cfg!(target_os = "macos") {
            "ld64.lld"
        } else {
            "ld.lld"
        };
        let query = format!("--print-prog-name={linker}{}", std::env::consts::EXE_SUFFIX);
        Command::new(&self.path)
            .arg(query)
            .output()
            .is_ok_and(|output| {
                let answer = String::from_utf8_lossy(&output.stdout);
                let path = Path::new(answer.trim());
                output.status.success() && path.is_absolute() && path.is_file()
            })
    }
}

/// The version in the first line `clang --version` writes, such as `20.1.8`
/// in `Ubuntu clang version 20.1.8 (…)`.
fn version_of(line: &str) -> Option<String> {
    let (_, after) = line.split_once("clang version ")?;
    let version = after.split_whitespace().next()?;
    let well_formed = version.split('.').count() >= 2
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
    well_formed.then(|| version.to_string())
}

/// A checked program with a native entry point, before proof and lowering.
pub struct Native {
    program: Program,
    names: Vec<String>,
    index: usize,
    handler: Option<crate::run::HandlerSpec>,
}

/// The runtime's function that runs a program's `main`.
const START: &str = "accord_start";
/// The runtime's function that serves requests with a program's `handle`.
const SERVE: &str = "accord_serve";

/// What [`build`] established, and the IR when every obligation is proved
/// and every example passed.
pub struct NativeBuild {
    /// The check of the whole program.
    pub report: Report,
    /// The program as LLVM IR, `None` when nothing may be written.
    pub ir: Option<String>,
}

/// A refusal of what native code doesn't build yet.
fn unsupported(line: usize, file: usize, names: &[String], message: &str) -> Diagnostic {
    Diagnostic {
        code: DiagnosticCode::TargetUnsupported,
        ..Diagnostic::new(
            line,
            format!("{message}; `--target typescript` builds this program"),
        )
        .in_file(names.get(file).map_or("", String::as_str))
    }
}

/// Reads a program and requires `fn main(args: List<Text>) -> i32`.
pub fn program(sources: &Sources) -> Result<Native, Diagnostic> {
    let (program, names) =
        crate::profile::timed("frontend", || crate::package::program_of(sources))?;
    crate::run::check_provided(&program, &names, "accord build")?;
    let Some(index) = program.functions.iter().position(|f| f.name == "main") else {
        return Err(Diagnostic::new(
            0,
            "no `fn main(args: List<Text>) -> i32` to build",
        ));
    };
    let main = &program.functions[index];
    if !crate::run::is_main(main) {
        return Err(Diagnostic::new(
            main.line,
            "native code builds `fn main(args: List<Text>) -> i32`, with any effects",
        )
        .in_file(names.get(main.file).map_or("", String::as_str)));
    }
    Ok(Native {
        program,
        names,
        index,
        handler: None,
    })
}

/// [`program`], for an executable that serves requests with the program's
/// `handle` ([`crate::run::handler`]) as `accord serve` does.
pub fn handler(sources: &Sources) -> Result<Native, Diagnostic> {
    let (program, names) =
        crate::profile::timed("frontend", || crate::package::program_of(sources))?;
    crate::run::check_provided(&program, &names, "accord build")?;
    let spec = crate::run::handler(&program, &names, "accord build")?;
    Ok(Native {
        program,
        names,
        index: spec.index,
        handler: Some(spec),
    })
}

impl Native {
    /// Keep the entry point attached to the exact program checked for
    /// LLVM, direct builds and in-memory execution.
    fn checked(&self, solvers: &Solvers) -> (Report, Option<&Self>) {
        let (report, checked) =
            crate::evidence::CheckedProgram::for_build(&self.program, &self.names, solvers);
        (report, checked.map(|_| self))
    }

    #[cfg(test)]
    fn emit(&self, name: &str) -> Result<String, Diagnostic> {
        self.emit_with(name, None, None)
    }

    fn emit_with(
        &self,
        name: &str,
        solvers: Option<&Solvers>,
        proofs: Option<validate::proofs::Proofs>,
    ) -> Result<String, Diagnostic> {
        let (functions, entry) = written(&self.program, &self.names, self.index, solvers, proofs)?;
        let Some(spec) = &self.handler else {
            return Ok(module(name, &functions, START, &entry, &[]));
        };
        let reply = ir::lower(&self.program.functions[self.index].ret, &self.program)
            .expect("lowered with `handle`")
            .llvm();
        Ok(handler_module(name, functions, &entry, &reply, spec))
    }
}

fn handler_module(
    name: &str,
    mut functions: String,
    handle: &str,
    reply: &str,
    spec: &crate::run::HandlerSpec,
) -> String {
    // The names of the headers the runtime reads for `handle`, and each value
    // it then gives, whose reference `handle` takes over.
    let count = spec.headers.len();
    let (mut names_of, mut loads, mut args) = (Vec::new(), String::new(), String::new());
    for (at, header) in spec.headers.iter().enumerate() {
        functions.push_str(&format!(
            "\n@accord.header.{at} = private unnamed_addr constant [{} x i8] c\"{}\\00\"",
            header.len() + 1,
            ir::c_string(header)
        ));
        names_of.push(format!("ptr @accord.header.{at}"));
        loads.push_str(&format!(
            "  %at.{at} = getelementptr ptr, ptr %headers, i64 {at}
  %header.{at} = load ptr, ptr %at.{at}
"
        ));
        args.push_str(&format!("ptr %header.{at}, "));
    }
    functions.push_str(&format!(
        "\n@accord.headers = private unnamed_addr constant [{count} x ptr] [{}]\n",
        names_of.join(", ")
    ));
    args.push_str(if spec.has_db {
        "i64 %body, i64 %db"
    } else {
        "i64 %body"
    });
    // The runtime takes no struct: the variant's place is returned, and the
    // text it holds, its first field after the place or its second, stored.
    // A request that stopped leaves its thread's count of calls as it was.
    functions.push_str(&format!(
        "
define internal i32 @accord.handle(ptr %headers, i64 %body, i64 %db, ptr %text) {{
  store i64 0, ptr @accord.depth
{loads}  %reply = call {reply} {handle}({args})
  %place = extractvalue {reply} %reply, 0
  %answered = extractvalue {reply} %reply, 1
  %refused = extractvalue {reply} %reply, 2
  %answers = icmp eq i32 %place, 0
  %said = select i1 %answers, ptr %answered, ptr %refused
  store ptr %said, ptr %text
  ret i32 %place
}}
"
    ));
    module(
        name,
        &functions,
        SERVE,
        "@accord.handle",
        &[
            ("ptr", "@accord.headers".to_string()),
            ("i64", count.to_string()),
            ("i32", i32::from(spec.has_db).to_string()),
        ],
    )
}

/// `program.functions[index]` and every function it calls as LLVM IR, and
/// its symbol; or a refusal of what native code doesn't build yet.
fn written(
    program: &Program,
    names: &[String],
    index: usize,
    solvers: Option<&Solvers>,
    proofs: Option<validate::proofs::Proofs>,
) -> Result<(String, String), Diagnostic> {
    let mut module = ir::Module::new(program);
    module.solvers = solvers;
    module.proofs = proofs;
    let symbol = symbol(&mut module, index, names)?;
    Ok((module.finish(), symbol))
}

/// The symbol of `program.functions[index]`, which `module` writes along with
/// every function it calls, or a refusal of what native code doesn't build
/// yet.
fn symbol(module: &mut ir::Module, index: usize, names: &[String]) -> Result<String, Diagnostic> {
    module
        .function(index)
        .map_err(|refused| match refused.reason {
            ir::Reason::Unsupported(what) => unsupported(
                refused.line,
                refused.file,
                names,
                &format!("native code doesn't build {what} yet"),
            ),
            ir::Reason::Ownership(message) => Diagnostic::new(refused.line, message)
                .in_file(names.get(refused.file).map_or("", String::as_str)),
            ir::Reason::Undecided(reason) => Diagnostic {
                code: DiagnosticCode::ObligationUndecided,
                ..Diagnostic::new(refused.line, reason)
                    .in_file(names.get(refused.file).map_or("", String::as_str))
            },
        })
}

/// Checks `native` and writes it as LLVM IR when every obligation is proved
/// and every example passes. `name` is what the executable calls the
/// program when it stops: the Accord file's or folder's name.
pub fn build(native: &Native, solvers: &Solvers, name: &str) -> Result<NativeBuild, Diagnostic> {
    let mode = validate::proofs::ProofOpt::from_env().map_err(|msg| Diagnostic::new(0, msg))?;
    let (report, checked) = native.checked(solvers);
    let ir = checked
        .map(|native| {
            crate::profile::timed("lower_emit", || {
                let proofs = match mode {
                    validate::proofs::ProofOpt::Off => None,
                    validate::proofs::ProofOpt::Scalar => Some(validate::proofs::Proofs::new(
                        &native.program,
                        &report,
                        native.index,
                        false,
                    )),
                    validate::proofs::ProofOpt::All => Some(validate::proofs::Proofs::new(
                        &native.program,
                        &report,
                        native.index,
                        true,
                    )),
                };
                native.emit_with(name, Some(solvers), proofs)
            })
        })
        .transpose()?;
    Ok(NativeBuild { report, ir })
}

/// [`module`] for a program's `main`, whose symbol is `main`.
#[cfg(test)]
fn ir(name: &str, functions: &str, main: &str) -> String {
    module(name, functions, START, main, &[])
}

/// The module: the program's functions, and a C `main` that hands the
/// program's entry, whose symbol is `entry`, to `start`, a function of the
/// runtime, with what it is `given` and the program's name.
fn module(
    name: &str,
    functions: &str,
    start: &str,
    entry: &str,
    given: &[(&str, String)],
) -> String {
    let length = name.len() + 1;
    let types: String = given.iter().map(|(ty, _)| format!("{ty}, ")).collect();
    let values: String = given
        .iter()
        .map(|(ty, value)| format!("{ty} {value}, "))
        .collect();
    let name = ir::c_string(name);
    format!(
        "; Every obligation of this program is proved. This IR is not proved
; equivalent to it: Accord tests its native code against its interpreter.
; No LLVM flag or metadata assumes a proof.

@accord.program = private unnamed_addr constant [{length} x i8] c\"{name}\\00\"
{functions}
declare i32 @{start}(ptr, {types}ptr)

define i32 @main(i32 %argc, ptr %argv) {{
  %code = call i32 @{start}(ptr {entry}, {values}ptr @accord.program)
  ret i32 %code
}}
"
    )
}

/// A temporary folder, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn create(mut path: PathBuf) -> std::io::Result<Self> {
        let builder = &mut std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        // Only a successful exclusive create gives us a directory to
        // remove. A concurrent link may still be using the first name.
        let mut retries = 0;
        loop {
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && retries < 128 => {
                    retries += 1;
                    path.set_extension(retries.to_string());
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn runtime(parent: &Path) -> std::io::Result<Self> {
        Self::create(parent.join(format!(
            "accord-runtime-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        )))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn publish(mut self, path: &Path) -> std::io::Result<()> {
        std::fs::rename(&self.0, path)?;
        self.0.clear();
        Ok(())
    }
}

/// Write `bytes` privately (mode `0600` on Unix) and flush to disk before
/// publishing so a crash or permissive umask cannot leave a damaged or
/// group-writable cached archive.
#[cfg(not(target_arch = "wasm32"))]
fn write_private_archive(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Remove older cached runtime directories beyond `keep`, ignoring entries
/// that another process is currently linking against.
#[cfg(not(target_arch = "wasm32"))]
fn trim_runtime_cache(root: &Path, current: &str, keep: usize) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut others: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            if name == current || name.starts_with("accord-runtime-") {
                return None;
            }
            let modified = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            Some((modified, entry.path()))
        })
        .collect();
    if others.len() <= keep {
        return;
    }
    others.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, old) in others.into_iter().skip(keep) {
        let _ = std::fs::remove_dir_all(old);
    }
}

/// Publish a complete archive directory on the same filesystem. Renaming
/// the directory cannot replace another writer's nonempty directory. Every
/// hit verifies that the cached bytes match the embedded [`RUNTIME`].
#[cfg(not(target_arch = "wasm32"))]
fn cached_runtime(root: &Path) -> std::io::Result<PathBuf> {
    use crate::local::{check, directory};

    directory(root)?;
    let current = env!("ACCORD_RUNTIME_HASH");
    let shard = root.join(current);
    let runtime = shard.join(RUNTIME_NAME);
    let valid = || {
        check(&shard, true)?;
        check(&runtime, false)?;
        if std::fs::read(&runtime)? != RUNTIME {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "cached runtime archive does not match embedded runtime",
            ));
        }
        Ok(())
    };
    match valid() {
        Ok(()) => {}
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData
            ) =>
        {
            if error.kind() == std::io::ErrorKind::InvalidData {
                let _ = std::fs::remove_dir_all(&shard);
            }
            let staged = Scratch::runtime(root)?;
            write_private_archive(&staged.0.join(RUNTIME_NAME), RUNTIME)?;
            if let Err(publish_error) = staged.publish(&shard) {
                valid().map_err(|_| publish_error)?;
            }
            trim_runtime_cache(root, current, 2);
        }
        Err(error) => return Err(error),
    }
    Ok(runtime)
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// clang's arguments for each system library rustc lists. On Windows rustc
/// names each as `kernel32.lib`, which clang would take for a file in the
/// current folder, so it becomes `-lkernel32`; and it asks for the C runtime
/// as a DLL (`/defaultlib:msvcrt`), which clang chooses with a flag of its
/// own.
fn link_arguments() -> Vec<String> {
    RUNTIME_LINK
        .split_whitespace()
        .flat_map(|library| match library {
            "/defaultlib:msvcrt" => vec![
                "-fms-runtime-lib=dll".to_string(),
                "-Wl,/nodefaultlib:libcmt".to_string(),
                "-Wl,/nodefaultlib:libucrt".to_string(),
                "-Wl,/nodefaultlib:libvcruntime".to_string(),
                "-lmsvcrt".to_string(),
                "-lucrt".to_string(),
                "-lvcruntime".to_string(),
            ],
            other if other.starts_with('/') => vec![format!("-Wl,{other}")],
            other => vec![match other.strip_suffix(".lib") {
                Some(name) => format!("-l{name}"),
                None => other.to_string(),
            }],
        })
        .collect()
}

/// Compiles the IR at `ir` with `clang` and links it with the native
/// runtime into `executable`; otherwise gives clang's own words.
pub fn link(clang: &Clang, ir: &Path, executable: &Path) -> Result<(), String> {
    crate::profile::timed("clang_link", || compile(clang, ir, executable, &[]))
}

/// [`link`], passing clang `flags` as well.
fn compile(clang: &Clang, ir: &Path, executable: &Path, flags: &[&str]) -> Result<(), String> {
    let fast = std::env::var_os("ACCORD_DEV_FAST").as_deref() == Some("1".as_ref());
    let mut command = Command::new(&clang.path);
    command.arg(if fast { "-O0" } else { "-O2" });
    if fast && clang.has_lld() {
        command.arg("-fuse-ld=lld");
    }
    command.arg("-Wno-override-module").args(flags).arg(ir);
    #[cfg(all(target_os = "windows", target_env = "msvc"))]
    if fast && flags.is_empty() && std::env::var("ACCORD_DEV_DLL").as_deref() == Ok("1") {
        command
            .args([
                "-fms-runtime-lib=dll",
                "-lmsvcrt",
                "-lucrt",
                "-lvcruntime",
                "-o",
            ])
            .arg(executable);
        return shared::link(command, executable);
    }
    with_runtime(command, Some(executable))
}

/// Experimental direct build. Preserve the verification gate and keep
/// the object beside the executable for inspection.
#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
pub fn direct(
    native: &Native,
    solvers: &Solvers,
    name: &str,
    object: &Path,
    exe: &Path,
) -> Result<(Report, bool), String> {
    let (report, checked) = native.checked(solvers);
    if let Some(native) = checked {
        direct_link(
            native,
            solvers,
            name,
            object,
            exe,
            std::env::var("ACCORD_DEV_DLL").as_deref() != Ok("0"),
        )?;
    }
    Ok((report, checked.is_some()))
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
fn direct_link(
    native: &Native,
    solvers: &Solvers,
    name: &str,
    object: &Path,
    exe: &Path,
    shared: bool,
) -> Result<(), String> {
    let bytes = fast_x64::object(native, solvers, name)?;
    if let Some(folder) = object.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    std::fs::write(object, bytes).map_err(|e| e.to_string())?;
    let mut command = Command::new("lld-link");
    let mut output = std::ffi::OsString::from("/out:");
    output.push(exe);
    command.arg(object).arg(output).args([
        "/machine:x64",
        "/stack:67108864",
        "/subsystem:console",
        "/nodefaultlib:libcmt",
        "/nodefaultlib:libucrt",
        "/nodefaultlib:libvcruntime",
        "msvcrt.lib",
        "ucrt.lib",
        "vcruntime.lib",
    ]);
    if shared {
        return shared::link(command, exe);
    }
    command.args(RUNTIME_LINK.split_whitespace());
    with_runtime(command, None).map_err(|e| format!("lld-link: {e}"))
}

fn with_runtime(mut command: Command, clang_output: Option<&Path>) -> Result<(), String> {
    #[cfg(not(target_arch = "wasm32"))]
    let cached = crate::local::home().and_then(|home| {
        crate::local::directory(&home).ok()?;
        cached_runtime(&home.join("runtime")).ok()
    });
    #[cfg(target_arch = "wasm32")]
    let cached = None;
    let scratch;
    let runtime = match cached {
        Some(path) => path,
        None => {
            scratch = Scratch::runtime(&std::env::temp_dir()).map_err(|error| error.to_string())?;
            let path = scratch.0.join(RUNTIME_NAME);
            std::fs::write(&path, RUNTIME).map_err(|error| error.to_string())?;
            path
        }
    };
    command.arg(runtime);
    if let Some(executable) = clang_output {
        command.args(link_arguments()).arg("-o").arg(executable);
    }
    finish(command)
}

fn finish(mut command: Command) -> Result<(), String> {
    let compiled = command.output().map_err(|error| error.to_string())?;
    if compiled.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&compiled.stderr);
        let stdout = String::from_utf8_lossy(&compiled.stdout);
        let mut combined = String::new();
        if !stdout.trim().is_empty() {
            combined.push_str(stdout.trim());
        }
        if !stderr.trim().is_empty() {
            if !combined.is_empty() {
                combined.push('\n');
            }
            combined.push_str(stderr.trim());
        }
        Err(combined)
    }
}

#[cfg(test)]
mod tests {
    use super::ir::c_string;
    use super::{ir, version_of};

    #[test]
    fn concurrent_links_share_a_complete_cached_runtime() {
        let scratch = super::Scratch::runtime(&std::env::temp_dir()).unwrap();
        let root = scratch.0.join("runtime");
        let workers = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            let results: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        workers.wait();
                        super::cached_runtime(&root).unwrap()
                    })
                })
                .collect();
            for result in results {
                let archive = result.join().unwrap();
                assert_eq!(std::fs::read(archive).unwrap(), super::RUNTIME);
            }
        });
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
    }

    #[test]
    fn simultaneous_links_keep_their_own_runtime() {
        // Two workers in the same process can read the same clock tick.
        let path = std::env::temp_dir().join(format!("accord-link-test-{}", std::process::id()));
        let first = super::Scratch::create(path.clone()).unwrap();
        let library = first.0.join(super::RUNTIME_NAME);
        std::fs::write(&library, b"first").unwrap();
        let second = super::Scratch::create(path).unwrap();
        std::fs::write(second.0.join(super::RUNTIME_NAME), b"second").unwrap();
        drop(second);
        assert_eq!(std::fs::read(library).unwrap(), b"first");
    }

    #[test]
    fn indexing_a_named_chunk_borrows_it_and_checks_the_index() {
        let sources = crate::Sources::files(vec![(
            "main.accord".into(),
            include_str!("../../../conformance/native/bytes/main.accord").into(),
        )]);
        let native = super::program(&sources).expect("the bytes case builds");
        let ir = native.emit("bytes").expect("emits IR");
        let (_, lines) = ir.split_once("; lines\n").expect("lines");
        let (body, _) = lines.split_once("\n}").expect("end of lines");
        // The range keeps the chunk for the whole traversal. Indexing it
        // inside the predicate must not count it again for every byte. An
        // iteration runs from the loop's head, the block whose phis take
        // the index and the tally, to the jump back to it.
        let lines: Vec<&str> = body.lines().collect();
        let phi = lines
            .iter()
            .position(|line| line.contains(" = phi i64 "))
            .expect("the count loop");
        let head = lines[phi - 1].strip_suffix(':').expect("the loop's head");
        let back = format!("  br label %{head}");
        let end = (phi..lines.len())
            .find(|&at| lines[at] == back)
            .expect("the jump back");
        let iteration = lines[phi - 1..=end].join("\n");
        assert!(iteration.contains("icmp uge i64"), "{iteration}");
        assert!(iteration.contains("call void @accord_stop("), "{iteration}");
        assert!(iteration.contains("load i8,"), "{iteration}");
        assert!(!iteration.contains("@accord.retain("), "{iteration}");
        assert!(!iteration.contains("@accord.release."), "{iteration}");
    }

    /// No test can hold a map this large, so the stop is read from the IR.
    #[test]
    fn an_insertion_past_the_largest_map_stops_the_run() {
        let sources = crate::Sources::files(vec![(
            "main.accord".into(),
            "fn put(s: Set<i64>) -> Set<i64> { insert(s, 1) }\n\
             fn main(args: List<Text>) -> i32 { if 1 in put(s: Set.empty) { 0 } else { 1 } }"
                .into(),
        )]);
        let ir = super::program(&sources)
            .expect("checks")
            .emit("set")
            .expect("builds");
        let (_, put) = ir.split_once("; put\n").expect("put");
        let (put, _) = put.split_once("\n}").expect("end of put");
        let (_, checked) = put.split_once("@accord.insert.").expect("the insertion");
        let (_, over) = checked
            .split_once(" = icmp ugt i64 ")
            .expect("the size compared");
        assert!(over.contains(", 4294967295\n"), "{put}");
        assert!(over.contains("call void @accord_stop("), "{put}");
        assert!(ir.contains("`insert(s, 1)` holds more entries than a map holds"));
    }

    #[test]
    fn native_builds_rational_expressions() {
        let sources = crate::Sources::files(vec![(
            "main.accord".into(),
            "fn main(args: List<Text>) -> i32 { if rat(1) == rat(1) { 0 } else { 1 } }".into(),
        )]);
        assert!(
            super::program(&sources)
                .and_then(|native| native.emit("rat"))
                .is_ok()
        );
    }

    #[test]
    fn a_handler_takes_a_body_and_may_only_use_input() {
        let handler = |reply: &str, signature: &str| {
            let source = format!(
                "runtime type Chunks\nruntime type Database\nenum Reply {{ {reply} }}\n\
                 fn handle({signature}\n{{ Answered(text: \"\") }}\n"
            );
            super::handler(&crate::Sources::files(vec![("main.accord".into(), source)]))
                .and_then(|native| native.emit("handle"))
                .map_err(|refused| refused.message)
        };
        const HANDLE: &str =
            "define internal i32 @accord.handle(ptr %headers, i64 %body, i64 %db, ptr %text) {\n";
        let reply = "Answered(text: Text), Refused(reason: Text)";
        for signature in [
            "body: Chunks) -> Reply / { input }",
            "body: Chunks) -> Reply",
        ] {
            let ir = handler(reply, signature).expect("builds");
            let (_, handle) = ir.split_once(HANDLE).expect("what the runtime calls");
            assert!(handle.starts_with("  store i64 0, ptr @accord.depth\n"));
            assert!(ir.contains("@accord.depth = internal thread_local global i64 0\n"));
            assert!(!ir.contains("nounwind"), "a stop unwinds through any of it");
            assert!(ir.contains("@accord.headers = private unnamed_addr constant [0 x ptr] []\n"));
        }
        let storing = "job_key: Text, name: Text, body: Chunks, db: Database) -> Reply / { input, database_write }";
        let ir = handler(reply, storing).expect("builds");
        let (_, handle) = ir.split_once(HANDLE).expect("what the runtime calls");
        assert!(ir.contains("[17 x i8] c\"x-accord-job-key\\00\"\n"), "{ir}");
        assert!(ir.contains("[2 x ptr] [ptr @accord.header.0, ptr @accord.header.1]\n"));
        assert!(handle.contains("(ptr %header.0, ptr %header.1, i64 %body, i64 %db)\n"));
        for (reply, signature, why) in [
            (reply, "n: i64) -> Reply", "serves `fn handle("),
            (
                reply,
                "body: Chunks) -> Reply / { input, stdout }",
                "not `stdout`",
            ),
            (
                reply,
                "body: Chunks) -> Reply\n    requires true",
                "a `requires`",
            ),
            (
                "Answered(text: Text)",
                "body: Chunks) -> Reply",
                "`enum Reply {",
            ),
        ] {
            let refused = handler(reply, signature).expect_err(signature);
            assert!(refused.contains(why), "{refused}");
        }
    }

    #[test]
    fn the_version_is_read_from_each_distribution_s_first_line() {
        for (line, version) in [
            ("clang version 20.1.8", Some("20.1.8")),
            (
                "Ubuntu clang version 22.1.2 (++20260301-1~exp1)",
                Some("22.1.2"),
            ),
            ("Homebrew clang version 20.1.8", Some("20.1.8")),
            (
                "clang version 23.1.3 (https://github.com/llvm/llvm-project 0d261d1)",
                Some("23.1.3"),
            ),
            (
                "Apple clang version 17.0.0 (clang-1700.0.13.5)",
                Some("17.0.0"),
            ),
            ("accord 0.0.0", None),
            ("clang version x.y", None),
            ("", None),
        ] {
            assert_eq!(version_of(line).as_deref(), version, "{line}");
        }
    }

    #[test]
    fn the_program_s_name_is_escaped_in_the_ir() {
        assert_eq!(c_string("main.accord"), "main.accord");
        assert_eq!(c_string("a\"b\\c"), "a\\22b\\5Cc");
        assert_eq!(c_string("ñ"), "\\C3\\B1");
        assert!(ir("ñ", "", "@accord.fn.0").contains("[3 x i8] c\"\\C3\\B1\\00\""));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn cached_runtime_rejects_and_repairs_truncated_or_altered_archive() {
        let scratch = super::Scratch::runtime(&std::env::temp_dir()).expect("temp folder");
        let root = scratch.0.join("cache");
        let first = super::cached_runtime(&root).expect("initial publish");
        assert_eq!(std::fs::read(&first).expect("readable"), super::RUNTIME);

        // Truncated archive is replaced on the next lookup.
        std::fs::write(&first, &super::RUNTIME[..super::RUNTIME.len().min(16)]).expect("truncate");
        let repaired = super::cached_runtime(&root).expect("repairs truncated archive");
        assert_eq!(std::fs::read(&repaired).expect("readable"), super::RUNTIME);

        // Same-length altered archive is also rejected and repaired.
        let mut altered = super::RUNTIME.to_vec();
        altered[0] ^= 0xff;
        std::fs::write(&repaired, &altered).expect("alter");
        let verified = super::cached_runtime(&root).expect("repairs altered archive");
        assert_eq!(std::fs::read(&verified).expect("readable"), super::RUNTIME);
    }
}

#[cfg(all(target_os = "windows", target_env = "msvc", accord_shared_runtime))]
pub mod shared {
    use super::*;
    use std::{fs, io};
    const DLL: &[u8] = include_bytes!(env!("ACCORD_RUNTIME_DLL"));
    const IMPORT: &[u8] = include_bytes!(env!("ACCORD_RUNTIME_IMPORT_LIB"));
    pub const NAME: &str = env!("ACCORD_RUNTIME_DLL_NAME");
    const HASH: &str = env!("ACCORD_RUNTIME_DLL_HASH");

    // Publish complete files without replacing another writer's file.
    // When `repair` is set (for our private cache), a damaged file is removed
    // and republished cleanly.
    fn install(path: &Path, bytes: &[u8], repair: bool) -> io::Result<()> {
        let publish = || -> io::Result<()> {
            let staging = Scratch::runtime(path.parent().unwrap())?;
            let file = staging.0.join("runtime");
            fs::write(&file, bytes)?;
            if let Err(e) = fs::hard_link(&file, path) {
                crate::local::check(path, false).map_err(|_| e)?;
            }
            Ok(())
        };
        match crate::local::check(path, false) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => publish()?,
            Err(e) => return Err(e),
        }
        if fs::read(path)? != bytes {
            if repair {
                let _ = fs::remove_file(path);
                publish()?;
                if fs::read(path)? == bytes {
                    return Ok(());
                }
            }
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("runtime bytes differ at {}", path.display()),
            ));
        }
        Ok(())
    }
    fn prepare(exe: &Path) -> io::Result<PathBuf> {
        let home = crate::local::home().ok_or(io::ErrorKind::NotFound)?;
        crate::local::directory(&home)?;
        let root = home.join("runtime");
        crate::local::directory(&root)?;
        let dir = root.join(HASH);
        crate::local::directory(&dir)?;
        let import = dir.join(format!("{NAME}.lib"));
        install(&import, IMPORT, true)?;
        install(&exe.with_file_name(NAME), DLL, false)?;
        Ok(import)
    }
    pub(super) fn link(mut command: Command, exe: &Path) -> Result<(), String> {
        command.arg(prepare(exe).map_err(|e| e.to_string())?);
        finish(command)
    }

    #[test]
    fn fast_x64_verified_files() {
        let dir = Scratch::runtime(&std::env::temp_dir()).unwrap();
        let file = dir.0.join("runtime.bin");
        install(&file, b"good", false).unwrap();
        install(&file, b"good", false).unwrap();
        let bad = install(&file, b"other", false).unwrap_err();
        assert_eq!(bad.kind(), io::ErrorKind::InvalidData);
        install(&file, b"other", true).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"other");
    }
}

#[cfg(all(target_os = "windows", target_env = "msvc", not(accord_shared_runtime)))]
pub mod shared {
    use super::*;
    pub const NAME: &str = "";
    pub(super) fn link(_command: Command, _exe: &Path) -> Result<(), String> {
        Err("dev shared runtime DLL is unavailable under +crt-static; set ACCORD_DEV_DLL=0".into())
    }
}
