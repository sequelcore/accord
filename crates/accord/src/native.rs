//! A checked program as a native executable: LLVM IR written as text,
//! compiled and linked by clang with the native runtime, which `accord`
//! embeds (`crates/accord-runtime`, built by `build.rs`).
//!
//! The IR relies on no proof: it holds no `nsw`, `nuw`, `!range` or
//! unreachable default, so a wrong proof can't become undefined behavior
//! (condition 6 of the native code constraints). Native code is tested
//! against the interpreter, not proved equivalent to it.
//!
//! So far it builds `Bool`, `u8`, `i32`, `i64`, enums, records, `Text`,
//! `Bytes`, lists, `if`, `let`, `match`, decision tables, calls, the
//! runtime's `write_stdout`, `write_stderr`, `environment`, `stdin_chunks`,
//! `items`, `open_file` and `file_size`, and both kinds of `fold` ([`ir`]).
//! Every function goes through the IR with explicit ownership (`flow`):
//! lowered (`lower`), its reference counts inserted (`counts`) and checked
//! (`ownership`) on every build, then written as LLVM (`emit`); no other
//! code writes LLVM. A program is refused for the first construct lowering
//! declines that evaluation reaches from `main`, a call reaching its callee
//! first, with the line it names. A check that fails, or a checked program
//! that lowering finds ill-typed, is a fault of the compiler: the build
//! stops with exit code 101 and writes nothing.

mod counts;
#[cfg(test)]
mod differential;
mod emit;
mod flow;
mod ir;
mod lower;
mod maps;
mod ownership;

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

/// A program that native code can build, checked for what native code
/// supports but not yet proved.
pub struct Native {
    program: Program,
    names: Vec<String>,
    /// `main` and every function it calls, as LLVM IR, without the entry
    /// point.
    functions: String,
    /// The symbol of `main`.
    main: String,
}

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

/// Reads a program and refuses one native code can't build: one without
/// `fn main(args: List<Text>) -> i32`, or that reaches from `main` what
/// native code doesn't build yet.
pub fn program(sources: &Sources) -> Result<Native, Diagnostic> {
    let (program, names) = crate::package::program_of(sources)?;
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
    let mut module = ir::Module::new(&program);
    let main = module.function(index).map_err(|refused| {
        unsupported(
            refused.line,
            refused.file,
            &names,
            &format!("native code doesn't build {} yet", refused.what),
        )
    })?;
    let functions = module.finish();
    Ok(Native {
        program,
        names,
        functions,
        main,
    })
}

/// Checks `native` and writes it as LLVM IR when every obligation is proved
/// and every example passes. `name` is what the executable calls the
/// program when it stops: the Accord file's or folder's name.
pub fn build(native: &Native, solvers: &Solvers, name: &str) -> NativeBuild {
    let report = crate::report(&native.program, None, &native.names, solvers);
    let ir = report
        .permits_execution()
        .then(|| ir(name, &native.functions, &native.main));
    NativeBuild { report, ir }
}

/// The module: the program's functions, and a C `main` that hands the
/// program's `main`, whose symbol is `main`, to the runtime's
/// `accord_start` with the program's name.
fn ir(name: &str, functions: &str, main: &str) -> String {
    let length = name.len() + 1;
    let name = ir::c_string(name);
    format!(
        "; Every obligation of this program is proved. This IR is not proved
; equivalent to it: Accord tests its native code against its interpreter.
; It relies on no proof: no flag or metadata in it assumes one.

@accord.program = private unnamed_addr constant [{length} x i8] c\"{name}\\00\"
{functions}
declare i32 @accord_start(ptr, ptr)

define i32 @main(i32 %argc, ptr %argv) {{
  %code = call i32 @accord_start(ptr {main}, ptr @accord.program)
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
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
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
        .map(|library| match library {
            "/defaultlib:msvcrt" => "-fms-runtime-lib=dll".to_string(),
            other if other.starts_with('/') => format!("-Wl,{other}"),
            other => match other.strip_suffix(".lib") {
                Some(name) => format!("-l{name}"),
                None => other.to_string(),
            },
        })
        .collect()
}

/// Compiles the IR at `ir` with `clang` and links it with the native
/// runtime into `executable`; otherwise gives clang's own words.
pub fn link(clang: &Clang, ir: &Path, executable: &Path) -> Result<(), String> {
    compile(clang, ir, executable, &[])
}

/// [`link`], passing clang `flags` as well.
fn compile(clang: &Clang, ir: &Path, executable: &Path, flags: &[&str]) -> Result<(), String> {
    let path = std::env::temp_dir().join(format!(
        "accord-runtime-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let scratch = Scratch::create(path).map_err(|error| error.to_string())?;
    let runtime = scratch.0.join(RUNTIME_NAME);
    std::fs::write(&runtime, RUNTIME).map_err(|error| error.to_string())?;
    let compiled = Command::new(&clang.path)
        .arg("-O2")
        .arg("-Wno-override-module")
        .args(flags)
        .arg(ir)
        .arg(&runtime)
        .args(link_arguments())
        .arg("-o")
        .arg(executable)
        .output()
        .map_err(|error| error.to_string())?;
    if compiled.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&compiled.stderr).trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::ir::c_string;
    use super::{ir, version_of};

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
        let (_, lines) = native.functions.split_once("; lines\n").expect("lines");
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
        let ir = super::program(&sources).expect("builds").functions;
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
    fn native_refuses_rational_expressions() {
        let sources = crate::Sources::files(vec![(
            "main.accord".into(),
            "fn main(args: List<Text>) -> i32 { if rat(1) == rat(1) { 0 } else { 1 } }".into(),
        )]);
        let Err(d) = super::program(&sources) else {
            panic!("native accepted a rational")
        };
        assert_eq!(d.code, crate::DiagnosticCode::TargetUnsupported);
        assert!(d.message.contains("Rat"), "{d:?}");
    }

    /// What `accord build` refuses a program of `files` for, as
    /// `file:line: what`.
    fn refusal(files: &[(&str, &str)]) -> String {
        let sources = crate::Sources::files(
            files
                .iter()
                .map(|(name, text)| (name.to_string(), text.to_string()))
                .collect(),
        );
        let Err(d) = super::program(&sources) else {
            panic!("native built {files:?}")
        };
        assert_eq!(d.code, crate::DiagnosticCode::TargetUnsupported, "{d:?}");
        format!("{}:{}: {}", d.file.unwrap_or_default(), d.line, d.message)
    }

    /// A build is refused for the first construct native code doesn't
    /// build that evaluation reaches from `main`: a call builds its callee
    /// first, in whichever file it is, and a construct before the call
    /// comes first. A function reached again, by recursion or by another
    /// call, is built once.
    #[test]
    fn a_build_is_refused_for_the_first_construct_evaluation_reaches() {
        const SUFFIX: &str = " yet; `--target typescript` builds this program";
        let far = (
            "far.accord",
            "runtime fn utf8(text: Text) -> Bytes\n\
             fn far(n: i64) -> i64\n\
             {\n    length(utf8(text: \"x\")) + n\n}\n",
        );
        let main = |body: &str| format!("fn main(args: List<Text>) -> i32\n{{\n    {body}\n}}\n");
        let first = main("if far(n: 1) == 2 and rat(1) == rat(1) { 0 } else { 1 }");
        assert_eq!(
            refusal(&[("main.accord", &first), far]),
            format!("far.accord:4: native code doesn't build the runtime's `utf8`{SUFFIX}")
        );
        let after = main("if rat(1) == rat(1) and far(n: 1) == 2 { 0 } else { 1 }");
        assert_eq!(
            refusal(&[("main.accord", &after), far]),
            format!("main.accord:3: native code doesn't build Rat{SUFFIX}")
        );
        // `down` calls itself before its own `Rat`; `main` calls `far`
        // after it.
        let recursive = "fn down(n: i64) -> i64\n    requires n >= 0 and n < 100\n    decreases n\n\
                         {\n    if n == 0 { 0 } else if down(n: n - 1) == 0 and rat(1) == rat(1) { 1 } else { 2 }\n}\n";
        let body = main("if down(n: 3) == 1 and far(n: 1) == 2 { 0 } else { 1 }");
        assert_eq!(
            refusal(&[("main.accord", &format!("{body}{recursive}")), far]),
            format!("main.accord:9: native code doesn't build Rat{SUFFIX}")
        );
        let machine = "runtime type Chunks\n\
                       runtime fn stdin_chunks() -> Chunks / { stdin }\n\
                       machine Seen {\n\
                       \x20   state { bytes: i64 }\n\
                       \x20   init start() { next { bytes: 0 } }\n\
                       \x20   event take(chunk: Bytes)\n\
                       \x20       requires bytes < 1000\n\
                       \x20   {\n\
                       \x20       next { bytes: if bytes < 999 and far(n: 1) == 2 { bytes + 1 } else { bytes } }\n\
                       \x20   }\n\
                       \x20   invariant small: 0 <= bytes and bytes <= 1000\n\
                       }\n\
                       fn main(args: List<Text>) -> i32 / { stdin }\n\
                       {\n\
                       \x20   match fold chunk in stdin_chunks() from Seen.start(): take(chunk: chunk) {\n\
                       \x20       | Ended(s) => if rat(1) == rat(1) { 0 } else { 1 }\n\
                       \x20       | Interrupted(state: s, message: m) => 2\n\
                       \x20   }\n\
                       }\n";
        assert_eq!(
            refusal(&[("main.accord", machine), far]),
            format!("far.accord:4: native code doesn't build the runtime's `utf8`{SUFFIX}")
        );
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
}
