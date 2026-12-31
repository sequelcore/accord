//! The experimental C library (`accord::native::cabi`): one proved module,
//! `fixtures/cabi/refund.accord`, built as a shared library and called from a
//! Python process and a Rust one. The record of what this measures is
//! `docs/design/measurements/2026-12-30-cabi-outward-core-experiment`.
//!
//! Needs both solvers, clang, rustc, Node and Python 3 (`ACCORD_PYTHON`, or
//! `python3` or `python` on the `PATH`). Without clang or Python these say so
//! and pass, except in CI, where they fail.

use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

use accord::native::{Clang, cabi};
use accord::{Solvers, Sources};

const CORE: &str = include_str!("fixtures/cabi/refund.accord");
const EXPORTS: [&str; 4] = ["quote", "spend", "classify", "plan_for"];

/// A valid call: the export and its arguments. A text is written as itself.
type Vector = (&'static str, &'static [&'static str]);

const VECTORS: [Vector; 34] = [
    ("quote", &["0", "0", "0"]),
    ("quote", &["1", "1", "0"]),
    ("quote", &["12999", "14", "2"]),
    ("quote", &["12999", "15", "2"]),
    ("quote", &["12999", "15", "3"]),
    ("quote", &["900719925474", "14", "0"]),
    ("quote", &["100", "2147483647", "0"]),
    ("quote", &["100", "2147483647", "255"]),
    ("quote", &["900000000000000", "0", "0"]),
    ("quote", &["900000000000000", "2147483647", "2"]),
    ("spend", &["0", "0", "0"]),
    ("spend", &["100", "30", "70"]),
    ("spend", &["-5", "0", "-5"]),
    ("spend", &["9007199254740991", "1", "0"]),
    (
        "spend",
        &["9223372036854775807", "0", "9223372036854775807"],
    ),
    (
        "spend",
        &["9223372036854775807", "9223372036854775807", "0"],
    ),
    (
        "spend",
        &["-1", "9223372036854775807", "-9223372036854775808"],
    ),
    (
        "spend",
        &["-9223372036854775808", "0", "-9223372036854775808"],
    ),
    ("classify", &["0", "", "0", "0", "0"]),
    ("classify", &["0", "late", "5000", "199", "0"]),
    ("classify", &["0", "late", "5001", "199", "0"]),
    ("classify", &["1", "late", "50000", "0", "0"]),
    (
        "classify",
        &["1", "legal: mañana, 日本語 😀", "1", "0", "0"],
    ),
    (
        "classify",
        &["2", "Ünïcödé e\u{301} \u{2FFFF}", "1", "0", "1"],
    ),
    (
        "classify",
        &["2", "\u{0}zero|bar\u{7F}\u{FFFF}", "1", "0", "1"],
    ),
    ("classify", &["2", "👩‍👩‍👧‍👦 עברית", "1000001", "7", "0"]),
    ("classify", &["2", "x", "9223372036854775807", "0", "0"]),
    ("classify", &["0", "legal", "0", "200", "1"]),
    ("classify", &["1", "legal", "0", "255", "0"]),
    ("plan_for", &["5000"]),
    ("plan_for", &["5001"]),
    ("plan_for", &["50001"]),
    ("plan_for", &["-9223372036854775808"]),
    ("plan_for", &["9223372036854775807"]),
];

/// The vectors as the hosts read them: a row each, a text as hexadecimal.
fn rows() -> String {
    let mut out = String::new();
    for (export, args) in VECTORS {
        out.push_str(export);
        for (at, arg) in args.iter().enumerate() {
            out.push('\t');
            if (export, at) == ("classify", 1) {
                for byte in arg.bytes() {
                    let _ = write!(out, "{byte:02x}");
                }
            } else {
                out.push_str(arg);
            }
        }
        out.push('\n');
    }
    out
}

/// The core with a `main` that makes every call and writes the line the
/// hosts do, for `accord run`, the generated TypeScript and the executable.
/// It writes each cell by itself: the solvers can't bound a joined line.
fn driver() -> String {
    let mut out = format!(
        "{CORE}
runtime fn write_stdout(text: Text) -> Bool / {{ stdout }}

fn bit(b: Bool) -> Text {{ if b {{ \"1\" }} else {{ \"0\" }} }}

fn plan_text(plan: Plan) -> Text {{
    match plan {{ | Free => \"0\" | Pro => \"1\" | Enterprise => \"2\" }}
}}

fn verdict_text(verdict: Verdict) -> Text {{
    match verdict {{ | Approve => \"0\" | Review => \"1\" | Deny => \"2\" }}
}}

fn quote_line(q: Quote) -> Bool / {{ stdout }} {{
    let cell_0 = write_stdout(text: \"quote\")
    let cell_1 = write_stdout(text: \"|\")
    let cell_2 = write_stdout(text: decimal(q.refund))
    let cell_3 = write_stdout(text: \"|\")
    let cell_4 = write_stdout(text: decimal(q.fee))
    let cell_5 = write_stdout(text: \"|\")
    let cell_6 = write_stdout(text: decimal(q.days))
    let cell_7 = write_stdout(text: \"|\")
    let cell_8 = write_stdout(text: decimal(q.failures))
    let cell_9 = write_stdout(text: \"|\")
    let cell_10 = write_stdout(text: bit(b: q.waived))
    let cell_11 = write_stdout(text: \"\\n\")
    cell_11
}}

fn spend_line(n: i64) -> Bool / {{ stdout }} {{
    let cell_0 = write_stdout(text: \"spend\")
    let cell_1 = write_stdout(text: \"|\")
    let cell_2 = write_stdout(text: decimal(n))
    let cell_3 = write_stdout(text: \"\\n\")
    cell_3
}}

fn classify_line(r: Ruling) -> Bool / {{ stdout }} {{
    let cell_0 = write_stdout(text: \"classify\")
    let cell_1 = write_stdout(text: \"|\")
    let cell_2 = write_stdout(text: verdict_text(verdict: r.verdict))
    let cell_3 = write_stdout(text: \"|\")
    let cell_4 = write_stdout(text: r.reason)
    let cell_5 = write_stdout(text: \"|\")
    let cell_6 = write_stdout(text: decimal(r.limit))
    let cell_7 = write_stdout(text: \"\\n\")
    cell_7
}}

fn plan_for_line(plan: Plan) -> Bool / {{ stdout }} {{
    let cell_0 = write_stdout(text: \"plan_for\")
    let cell_1 = write_stdout(text: \"|\")
    let cell_2 = write_stdout(text: plan_text(plan: plan))
    let cell_3 = write_stdout(text: \"\\n\")
    cell_3
}}

"
    );
    let mut main = String::new();
    for (n, (export, args)) in VECTORS.iter().enumerate() {
        let plan = |n: &str| {
            ["Plan.Free", "Plan.Pro", "Plan.Enterprise"][usize::from(n.as_bytes()[0] - b'0')]
        };
        let (given, call) = match *export {
            "quote" => (
                "q",
                format!(
                    "amount: {}, days: {}, failures: {}",
                    args[0], args[1], args[2]
                ),
            ),
            "spend" => (
                "n",
                format!(
                    "balance: {}, cost: {}, reserve: {}",
                    args[0], args[1], args[2]
                ),
            ),
            "classify" => {
                let note: String = args[1]
                    .chars()
                    .map(|c| format!("\\u{{{:X}}}", u32::from(c)))
                    .collect();
                (
                    "r",
                    format!(
                        "plan: {}, note: \"{note}\", amount: {}, risk: {}, repeat: {}",
                        plan(args[0]),
                        args[2],
                        args[3],
                        args[4] == "1"
                    ),
                )
            }
            _ => ("plan", format!("limit: {}", args[0])),
        };
        let _ = writeln!(
            main,
            "fn call_{n}() -> Bool / {{ stdout }} {{ {export}_line({given}: {export}({call})) }}\n"
        );
    }
    out.push_str(&main);
    out.push_str("fn main(args: List<Text>) -> i32 / { stdout }\n{\n");
    for n in 0..VECTORS.len() {
        let _ = writeln!(out, "    let done_{n} = call_{n}()");
    }
    out.push_str("    if done_0 { 0 } else { 1 }\n}\n");
    out
}

/// What the library's tests share: the folder it was built in, and Python.
struct Built {
    dir: PathBuf,
    python: String,
}

impl Built {
    fn library(&self) -> PathBuf {
        self.dir.join(cabi::file_name("refund"))
    }

    fn python(&self, args: &[&str]) -> String {
        self.python_with(&self.library(), args)
    }

    /// The Python host with `library`, whose binding is beside it.
    fn python_with(&self, library: &Path, args: &[&str]) -> String {
        let mut command = Command::new(&self.python);
        command
            .arg("-B")
            .arg(fixture("host.py"))
            .arg(library)
            .args(args);
        self.ran("Python", command)
    }

    fn rust(&self, args: &[&str]) -> String {
        let mut command = Command::new(self.dir.join(format!("host{EXE}")));
        command.args(args);
        self.ran("Rust", command)
    }

    /// What `command` writes; it must end well and write no error, which a
    /// stop inside the library would.
    fn ran(&self, what: &str, mut command: Command) -> String {
        let output = command.current_dir(&self.dir).output().expect("it starts");
        succeeded(what, &output);
        assert_eq!(String::from_utf8_lossy(&output.stderr), "", "{what}");
        String::from_utf8(output.stdout).expect("UTF-8")
    }
}

const EXE: &str = std::env::consts::EXE_SUFFIX;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/cabi")
        .join(name)
}

fn succeeded(what: &str, output: &Output) {
    assert!(
        output.status.success(),
        "{what}: {}\n{}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn missing(why: &str) {
    assert!(std::env::var_os("CI").is_none(), "CI must have it: {why}");
    eprintln!("C library tests skipped: {why}");
}

fn python() -> Option<String> {
    let named = std::env::var("ACCORD_PYTHON").ok();
    let names = named.map_or_else(|| vec!["python3".into(), "python".into()], |n| vec![n]);
    names.into_iter().find(|name| {
        Command::new(name)
            .args(["-c", "import sys; sys.exit(sys.version_info < (3, 8))"])
            .output()
            .is_ok_and(|ran| ran.status.success())
    })
}

/// The library, its header and binding, and the Rust host linked to it, built
/// once. `ACCORD_CABI_DIR` names where, for a look at them afterwards.
fn built() -> Option<&'static Built> {
    static BUILT: OnceLock<Option<Built>> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            let clang = match Clang::from_env() {
                Ok(clang) => clang,
                Err(why) => {
                    missing(&why);
                    return None;
                }
            };
            let Some(python) = python() else {
                missing("no Python 3");
                return None;
            };
            let dir = std::env::var_os("ACCORD_CABI_DIR").map_or_else(
                || std::env::temp_dir().join(format!("accord-cabi-{}", std::process::id())),
                PathBuf::from,
            );
            fs::create_dir_all(&dir).expect("a folder");
            let solvers = Solvers::from_env().expect("Z3 and cvc5").with_cross_check();
            let library = cabi::build(&sources(CORE), &solvers, "refund", &EXPORTS)
                .unwrap_or_else(|refused| panic!("{refused:?}"));
            let files = library.files.expect("every obligation is proved");
            fs::write(dir.join("refund.ll"), files.ir).expect("written");
            fs::write(dir.join("refund.h"), files.header).expect("written");
            fs::write(dir.join("refund.py"), files.python).expect("written");
            fs::write(dir.join("vectors.tsv"), rows()).expect("written");
            let built = Built { dir, python };
            cabi::link(&clang, &built.dir.join("refund.ll"), &built.library())
                .unwrap_or_else(|words| panic!("{words}"));
            let mut rustc = Command::new("rustc");
            rustc
                .args(["--edition", "2024", "-O", "-L"])
                .arg(&built.dir)
                .arg("-o")
                .arg(built.dir.join(format!("host{EXE}")))
                .arg(fixture("host.rs"));
            if cfg!(unix) {
                rustc.arg(format!("-Clink-arg=-Wl,-rpath,{}", built.dir.display()));
            }
            succeeded("rustc", &rustc.output().expect("rustc runs"));
            Some(built)
        })
        .as_ref()
}

fn sources(source: &str) -> Sources {
    Sources::files(vec![("refund.accord".into(), source.into())])
}

#[test]
fn every_caller_gives_what_the_interpreter_does() {
    let Some(built) = built() else { return };
    let dir = built.dir.join("driver");
    fs::create_dir_all(&dir).expect("a folder");
    fs::write(dir.join("driver.accord"), driver()).expect("written");
    let accord = |args: &[&str]| {
        let ran = Command::new(env!("CARGO_BIN_EXE_accord"))
            .current_dir(&dir)
            .args(args)
            .output()
            .expect("accord runs");
        succeeded(args[0], &ran);
        String::from_utf8(ran.stdout).expect("UTF-8")
    };
    let node = |script: &str, args: &[&str]| {
        let mut command =
            Command::new(std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".into()));
        command
            .args([
                "--experimental-strip-types",
                "--disable-warning=ExperimentalWarning",
            ])
            .arg(script)
            .args(args);
        built.ran("Node", command)
    };
    let interpreted = accord(&["run", "driver.accord"]);
    assert_eq!(interpreted.lines().count(), VECTORS.len());
    accord(&[
        "build",
        "driver.accord",
        "--target",
        "native",
        "--out",
        "bin",
    ]);
    let native = built.ran(
        "the executable",
        Command::new(dir.join("bin").join(format!("driver{EXE}"))),
    );
    accord(&["build", "driver.accord", "--out", "ts"]);
    let typescript = node("driver/ts/accord-main.ts", &[]);
    let python = built.python(&["vectors", "vectors.tsv"]);
    let rust = built.rust(&["vectors", "vectors.tsv"]);
    for (caller, wrote) in [
        ("native", native),
        ("TypeScript", typescript),
        ("Python", python),
        ("Rust", rust),
    ] {
        assert_eq!(wrote, interpreted, "{caller}");
    }
    // The generated TypeScript's own exports take an `i64` as a `number`.
    fs::copy(fixture("host.mjs"), dir.join("ts/host.mjs")).expect("copied");
    fs::write(dir.join("ts/refund.ts"), exported()).expect("written");
    let direct = node("driver/ts/host.mjs", &["vectors.tsv"]);
    let mut held = 0;
    for (wrote, expected) in direct.lines().zip(interpreted.lines()) {
        if wrote != "beyond" {
            assert_eq!(wrote, expected, "TypeScript's exports");
            held += 1;
        }
    }
    assert_eq!(direct.lines().count(), VECTORS.len());
    assert!(held >= 20, "only {held} vectors fit a `number`");
    println!("vectors {} ({held} fit a number)", VECTORS.len());
}

/// The core as a TypeScript module.
fn exported() -> String {
    let solvers = Solvers::from_env().expect("Z3 and cvc5");
    let built = accord::build(&sources(CORE), &solvers).expect("it checks");
    let modules = built.modules.expect("it is proved");
    modules.into_iter().next().expect("one module").source
}

#[test]
fn a_broken_call_gives_a_status_and_the_host_goes_on() {
    let Some(built) = built() else { return };
    for (host, wrote) in [
        ("Python", built.python(&["guards"])),
        ("Rust", built.rust(&["guards"])),
    ] {
        assert!(wrote.starts_with("refused "), "{host}: {wrote}");
        println!("{host}: {wrote}");
    }
}

#[test]
fn a_host_that_frees_its_texts_leaves_nothing_held() {
    let Some(built) = built() else { return };
    for (calls, wrote) in [
        (10000, built.python(&["memory"])),
        (50000, built.rust(&["memory"])),
    ] {
        assert_eq!(
            wrote.trim_end(),
            format!("calls {calls} live 0 control 1 after 0")
        );
    }
}

/// A compiler fault planted in the library: `classify` never releases its
/// result. The call has already copied the text for the host by the time the
/// runtime sees the value left, and the host must get neither.
#[test]
fn a_result_not_released_gives_a_fault_and_nothing_else() {
    let Some(built) = built() else { return };
    let ir = fs::read_to_string(built.dir.join("refund.ll")).expect("the IR");
    let released = |line: &&str| line.contains("call void") && line.ends_with(" %result)");
    assert_eq!(ir.lines().filter(released).count(), 1, "{ir}");
    let kept: Vec<&str> = ir.lines().filter(|line| !released(line)).collect();
    let dir = built.dir.join("fault");
    fs::create_dir_all(&dir).expect("a folder");
    fs::write(dir.join("refund.ll"), kept.join("\n") + "\n").expect("written");
    fs::copy(built.dir.join("refund.py"), dir.join("refund.py")).expect("copied");
    let library = dir.join(cabi::file_name("refund"));
    let clang = Clang::from_env().expect("it built the library");
    cabi::link(&clang, &dir.join("refund.ll"), &library).unwrap_or_else(|words| panic!("{words}"));
    let wrote = built.python_with(&library, &["fault"]);
    let lines: Vec<&str> = wrote.lines().collect();
    assert_eq!(lines, ["status 8 zeroed True live 0"; 3]);
}

/// The header stands alone in C and C++, and says nothing of how a value is
/// laid out inside.
#[test]
fn the_header_compiles_alone_and_shows_no_layout() {
    let Some(built) = built() else { return };
    let header = fs::read_to_string(built.dir.join("refund.h")).expect("a header");
    let lower = header.to_lowercase();
    for word in [
        "accord_", "refcount", "count", "header", "llvm", "%", "void *",
    ] {
        assert!(!lower.contains(word), "`{word}` in {header}");
    }
    let clang = std::env::var("ACCORD_CLANG").unwrap_or_else(|_| "clang".into());
    for (language, standard, assertion) in [
        ("c", "-std=c11", "_Static_assert"),
        ("c++", "-std=c++17", "static_assert"),
    ] {
        let source = built.dir.join(format!("uses-{standard}"));
        let uses = format!(
            "#include \"refund.h\"
{assertion}(sizeof(refund_quote_t) == 24, \"quote\");
{assertion}(sizeof(refund_ruling_t) == 32, \"ruling\");
{assertion}(REFUND_PLAN_ENTERPRISE == 2, \"plan\");
int main(void) {{
    refund_ruling_t out;
    if (refund_classify(REFUND_PLAN_PRO, 0, 0, 0, 0, 0, &out) != REFUND_STATUS_POINTER) return 1;
    return (int)refund_free(out.reason.data);
}}
"
        );
        fs::write(&source, uses).expect("written");
        let checked = Command::new(&clang)
            .args(["-x", language, standard, "-fsyntax-only"])
            .args(["-Wall", "-Wextra", "-Wpedantic", "-Werror"])
            .arg(&source)
            .output()
            .expect("clang runs");
        succeeded(standard, &checked);
    }
}

#[test]
fn what_a_c_library_cannot_give_is_refused() {
    let solvers = Solvers::from_env().expect("Z3 and cvc5");
    let refusal = |source: &str, export: &str| match cabi::build(
        &sources(source),
        &solvers,
        "refund",
        &[export],
    ) {
        Err(refused) => refused.message,
        Ok(_) => panic!("`{export}` of {source} is built"),
    };
    for (source, export, why) in [
        ("fn f(n: i64) -> i64 { n }", "g", "no `fn g`"),
        ("spec fn f(n: i64) -> i64 { n }", "f", "no code of its own"),
        ("fn f(xs: List<i64>) -> i64 { 0 }", "f", "parameter `xs`"),
        ("fn f(n: i64) -> List<i64> { [n] }", "f", "result of `f`"),
        (
            "record R { m: Map<i64, i64> }\nfn f(n: i64) -> R { R { m: Map.empty } }",
            "f",
            "field `m`",
        ),
        ("fn f(lambda: i64) -> i64 { lambda }", "f", "`lambda`"),
        (
            "fn f(t: Text, t_length: i64) -> i64 { t_length }",
            "f",
            "both named `t_length`",
        ),
        ("fn free(n: i64) -> i64 { n }", "free", "both `refund_free`"),
        (
            "fn f(n: i64) -> i64 requires n < 99999999999999999999 { 0 }",
            "f",
            "99999999999999999999",
        ),
        (
            "runtime fn write_stdout(text: Text) -> Bool / { stdout }\nfn f(t: Text) -> Bool / { stdout } { write_stdout(text: t) }",
            "f",
            "has effects",
        ),
    ] {
        let words = refusal(source, export);
        assert!(words.contains(why), "{source}: {words}");
    }
    // A module that isn't proved writes nothing.
    let unproved = "fn f(n: i64) -> i64 { n + 1 }";
    let library = cabi::build(&sources(unproved), &solvers, "refund", &["f"]).expect("it checks");
    assert!(library.files.is_none());
}

/// Not a check: the times the record reports. Run it alone, with
/// `--ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn latency() {
    let Some(built) = built() else { return };
    println!("workload\tmedian ns\tp95\tmin\tmax");
    println!("Rust\n{}", built.rust(&["latency"]));
    println!("Python\n{}", built.python(&["latency"]));
}
