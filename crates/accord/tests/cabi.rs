//! C libraries (`accord build --target c`, `accord::native::cabi`), called
//! from a Python process and a Rust one. `fixtures/cabi/refund.accord` has
//! numbers, texts and flat records, and its Rust host declares the library by
//! hand from the header; its measurements are recorded in
//! `docs/design/measurements/2026-12-30-cabi-outward-core-experiment`.
//! `fixtures/cabi/checkout.accord` has enums with fields and lists, and both
//! its hosts use the generated bindings.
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

/// What a library's tests share: its name, the folder it was built in, and
/// Python.
struct Built {
    name: &'static str,
    dir: PathBuf,
    python: String,
}

impl Built {
    fn library(&self) -> PathBuf {
        self.dir.join(cabi::file_name(self.name))
    }

    fn python(&self, args: &[&str]) -> String {
        self.python_with(&self.library(), args)
    }

    /// The Python host with `library`, whose binding is beside it.
    fn python_with(&self, library: &Path, args: &[&str]) -> String {
        let mut command = Command::new(&self.python);
        command
            .arg("-B")
            .arg(fixture(match self.name {
                "refund" => "host.py",
                _ => "checkout_host.py",
            }))
            .arg(library)
            .args(args);
        self.ran("Python", command)
    }

    /// Compiles the Rust host at `source`, linked to the library.
    fn compile(&self, source: &Path) {
        let mut rustc = Command::new("rustc");
        rustc
            .args(["--edition", "2024", "-O", "-D", "warnings", "-L"])
            .arg(&self.dir)
            .arg("-o")
            .arg(self.dir.join(format!("host{EXE}")))
            .arg(source);
        if cfg!(unix) {
            rustc.arg(format!("-Clink-arg=-Wl,-rpath,{}", self.dir.display()));
        }
        succeeded("rustc", &rustc.output().expect("rustc runs"));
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

/// Python, once clang is found too; otherwise says what is missing.
fn tools() -> Option<String> {
    if let Err(why) = Clang::from_env() {
        missing(&why);
        return None;
    }
    let python = python();
    if python.is_none() {
        missing("no Python 3");
    }
    python
}

/// A folder for the library `name`. `ACCORD_CABI_DIR` names what holds them,
/// for a look at them afterwards.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::var_os("ACCORD_CABI_DIR").map_or_else(
        || std::env::temp_dir().join(format!("accord-cabi-{}", std::process::id())),
        PathBuf::from,
    );
    let dir = dir.join(name);
    fs::create_dir_all(&dir).expect("a folder");
    dir
}

fn accord(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_accord"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("accord runs")
}

/// Checks that clang takes `source`, which includes a header in `dir`, as C
/// and as C++ with no warning.
fn compiles_alone(dir: &Path, source: &str) {
    let clang = std::env::var("ACCORD_CLANG").unwrap_or_else(|_| "clang".into());
    for (language, standard, assertion) in [
        ("c", "-std=c11", "_Static_assert"),
        ("c++", "-std=c++17", "static_assert"),
    ] {
        let file = dir.join(format!("uses-{standard}"));
        fs::write(&file, source.replace("ASSERT", assertion)).expect("written");
        let checked = Command::new(&clang)
            .args(["-x", language, standard, "-fsyntax-only"])
            .args(["-Wall", "-Wextra", "-Wpedantic", "-Werror"])
            .arg(&file)
            .output()
            .expect("clang runs");
        succeeded(standard, &checked);
    }
}

/// The library, its header and binding, and the Rust host linked to it, built
/// once.
fn built() -> Option<&'static Built> {
    static BUILT: OnceLock<Option<Built>> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            let python = tools()?;
            let clang = Clang::from_env().expect("found just now");
            let dir = scratch("refund");
            let solvers = Solvers::from_env().expect("Z3 and cvc5").with_cross_check();
            let library = cabi::build(&sources(CORE), &solvers, "refund")
                .unwrap_or_else(|refused| panic!("{refused:?}"));
            let files = library.files.expect("every obligation is proved");
            fs::write(dir.join("refund.ll"), files.ir).expect("written");
            fs::write(dir.join("refund.h"), files.header).expect("written");
            fs::write(dir.join("refund.py"), files.python).expect("written");
            fs::write(dir.join("vectors.tsv"), rows()).expect("written");
            let built = Built {
                name: "refund",
                dir,
                python,
            };
            cabi::link(&clang, &built.dir.join("refund.ll"), &built.library())
                .unwrap_or_else(|words| panic!("{words}"));
            built.compile(&fixture("host.rs"));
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
        let ran = accord(&dir, args);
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
    for word in ["accord_", "refcount", "count", "header", "llvm", "%"] {
        assert!(!lower.contains(word), "`{word}` in {header}");
    }
    // Only what frees a buffer takes one of any type.
    assert_eq!(lower.matches("void *").count(), 1, "{header}");
    compiles_alone(
        &built.dir,
        "#include \"refund.h\"
ASSERT(sizeof(refund_quote_t) == 24, \"quote\");
ASSERT(sizeof(refund_ruling_t) == 32, \"ruling\");
ASSERT(REFUND_PLAN_ENTERPRISE == 2, \"plan\");
int main(void) {
    refund_ruling_t out;
    if (refund_classify(REFUND_PLAN_PRO, 0, 0, 0, 0, 0, &out) != REFUND_STATUS_POINTER) return 1;
    return (int)refund_free(out.reason.data);
}
",
    );
    let Some(built) = checkout() else { return };
    compiles_alone(
        &built.dir,
        "#include \"checkout.h\"
ASSERT(sizeof(checkout_payment_in_t) == 56, \"payment given\");
ASSERT(sizeof(checkout_payment_t) == 56, \"payment\");
ASSERT(sizeof(checkout_line_t) == 32, \"line\");
int main(void) {
    const int64_t prices[2] = {1, 2};
    checkout_payment_in_t payment = {CHECKOUT_PAYMENT_CARD, {42, {0, 0}}, {0, 0, 0}};
    checkout_outcome_t outcome;
    checkout_list_i64_t raised;
    if (checkout_settle(&payment, 1, &outcome) != CHECKOUT_STATUS_POINTER) return 1;
    if (checkout_raised(prices, 2, 1, &raised) != CHECKOUT_STATUS_OK) return 1;
    return (int)checkout_free(raised.data);
}
",
    );
}

/// `checkout.accord`, whose values are lists, enums with fields and records
/// that hold both, built by the command, and a Rust host compiled with the
/// binding it wrote.
fn checkout() -> Option<&'static Built> {
    static BUILT: OnceLock<Option<Built>> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            let python = tools()?;
            let dir = scratch("checkout");
            let source = fixture("checkout.accord").display().to_string();
            let ran = accord(&dir, &["build", &source, "--target", "c", "--out", "."]);
            succeeded("accord build", &ran);
            let mut listed = vec![cabi::file_name("checkout")];
            if cfg!(windows) {
                listed.push("checkout.lib".into());
            }
            for extension in ["ll", "h", "py", "rs", "receipt.json"] {
                listed.push(format!("checkout.{extension}"));
            }
            let wrote = String::from_utf8(ran.stdout).expect("UTF-8");
            let wrote: Vec<&Path> = wrote.lines().map(Path::new).collect();
            let expected: Vec<PathBuf> = listed.iter().map(|f| Path::new(".").join(f)).collect();
            assert_eq!(wrote, expected);
            for file in wrote {
                assert!(dir.join(file).is_file(), "{} isn't there", file.display());
            }
            fs::copy(fixture("checkout_host.rs"), dir.join("host.rs")).expect("copied");
            let built = Built {
                name: "checkout",
                dir,
                python,
            };
            built.compile(&built.dir.join("host.rs"));
            Some(built)
        })
        .as_ref()
}

#[test]
fn payloads_and_lists_cross_as_the_interpreter_holds_them() {
    let Some(built) = checkout() else { return };
    let dir = built.dir.join("driver");
    fs::create_dir_all(&dir).expect("a folder");
    let read = |name| fs::read_to_string(fixture(name)).expect("a fixture");
    let driver = read("checkout.accord") + &read("checkout-driver.accord");
    fs::write(dir.join("driver.accord"), driver).expect("written");
    let ran = accord(&dir, &["run", "driver.accord"]);
    succeeded("accord run", &ran);
    let interpreted = String::from_utf8(ran.stdout).expect("UTF-8");
    assert_eq!(interpreted.lines().count(), 11);
    assert_eq!(built.python(&["vectors"]), interpreted, "Python");
    assert_eq!(built.rust(&["vectors"]), interpreted, "Rust");
}

#[test]
fn a_broken_payload_or_list_gives_a_status_and_the_host_goes_on() {
    let Some(built) = checkout() else { return };
    assert_eq!(built.python(&["guards"]).trim_end(), "refused 62");
    assert_eq!(built.rust(&["guards"]).trim_end(), "refused 25");
}

#[test]
fn a_list_freed_once_leaves_nothing_inside_it_held() {
    let Some(built) = checkout() else { return };
    for (calls, wrote) in [
        (4000, built.python(&["memory"])),
        (15000, built.rust(&["memory"])),
    ] {
        assert_eq!(
            wrote.trim_end(),
            format!("calls {calls} live 0 control 1 after 0")
        );
    }
}

/// The checks notice a fault: each guard taken out of the library's IR by
/// itself makes the Python host fail.
#[test]
fn a_payload_or_list_check_left_out_is_noticed() {
    let Some(built) = checkout() else { return };
    let ir = fs::read_to_string(built.dir.join("checkout.ll")).expect("the IR");
    let clang = Clang::from_env().expect("it built the library");
    let planted = [
        // An unknown tag reads as the first variant.
        ("tag", "label %unknown [", "label %variant.0 ["),
        // Any list passes.
        ("list", "icmp eq i32 %usable, 0", "icmp eq i32 0, 0"),
        // An element's status is ignored.
        ("element", "icmp eq i32 %read, 0", "icmp eq i32 0, 0"),
        // An inner buffer is the host's to free, which it doesn't.
        (
            "owner",
            "select i1 %alone, ptr %row, ptr %owner",
            "select i1 %alone, ptr null, ptr null",
        ),
    ];
    std::thread::scope(|scope| {
        for (name, from, to) in planted {
            let (ir, clang) = (&ir, &clang);
            scope.spawn(move || {
                assert!(ir.contains(from), "{name}");
                let dir = built.dir.join(format!("fault-{name}"));
                fs::create_dir_all(&dir).expect("a folder");
                fs::write(dir.join("checkout.ll"), ir.replace(from, to)).expect("written");
                fs::copy(built.dir.join("checkout.py"), dir.join("checkout.py")).expect("copied");
                let library = dir.join(cabi::file_name("checkout"));
                cabi::link(clang, &dir.join("checkout.ll"), &library)
                    .unwrap_or_else(|words| panic!("{words}"));
                let mut host = Command::new(&built.python);
                host.arg("-B").arg(fixture("checkout_host.py"));
                let ran = host.arg(&library).arg("guards").output().expect("it runs");
                assert!(!ran.status.success(), "the host didn't notice `{name}`");
            });
        }
    });
}

/// Names one language keeps, or that a binding could use itself.
#[test]
fn a_program_s_names_don_t_clash_with_a_binding_s() {
    let Some(python) = tools() else { return };
    let source = r#"
pub enum Option<T> { None, Some(value: T) }
pub enum Result { Ok(string: Text), Err(type: i32) }
pub record String { impl: Text, move: List<Vec> }
pub record Vec { len: i64, tag: Bool }
pub enum Box { Default, Null }
pub fn text(len: Text, list: List<Bool>, tuple: Vec, keep: i64) -> Option<i64> { Some(value: keep) }
pub fn type(value: String, ctypes: Result) -> String { value }
pub fn row(data: Option<i64>, range: Box, status: List<List<i64>>) -> List<Box> { [range] }
pub fn yes(tag: Option<List<Text>>) -> Bool { tag != None }
pub fn near(names_near: i64, names_box: i64, bool_t: i64, names_bool_t: Text) -> Text { names_bool_t }
"#;
    let solvers = Solvers::from_env().expect("Z3 and cvc5");
    let library = cabi::build(&sources(source), &solvers, "names")
        .unwrap_or_else(|refused| panic!("{refused:?}"));
    let files = library.files.expect("nothing to prove");
    let built = Built {
        name: "names",
        dir: scratch("names"),
        python,
    };
    let at = |file: &str| built.dir.join(file);
    fs::write(at("names.ll"), files.ir).expect("written");
    fs::write(at("names.h"), files.header).expect("written");
    fs::write(at("names.py"), files.python).expect("written");
    fs::write(at("names.rs"), files.rust).expect("written");
    let clang = Clang::from_env().expect("it is here");
    cabi::link(&clang, &at("names.ll"), &built.library()).unwrap_or_else(|words| panic!("{words}"));
    let host = r#"
mod names;
use names::{Box, OptionI64, OptionListText, Result, String, Vec};
fn main() {
    let vec = Vec { len: 1, tag: true };
    assert_eq!(names::text("a", &[true], &vec, 7), Ok(OptionI64::Some { value: 7 }));
    let string = String { r#impl: "é".into(), r#move: vec![vec] };
    let result = Result::Err { r#type: 3 };
    assert_eq!(names::r#type(&string, &result), Ok(string.clone()));
    assert_eq!(names::row(&OptionI64::None, Box::Null, &[vec![1], vec![]]), Ok(vec![Box::Null]));
    assert_eq!(names::yes(&OptionListText::Some { value: vec![] }), Ok(true));
    assert_eq!(names::near(1, 2, 3, "é"), Ok("é".into()));
    assert_eq!(names::live(), 0);
}
"#;
    fs::write(at("host.rs"), host).expect("written");
    built.compile(&at("host.rs"));
    assert_eq!(built.rust(&[]), "");
    let script = "
import os, sys
sys.path.insert(0, '.')
import names as n
lib = n.Library(os.path.abspath(sys.argv[1]))
vec = (1, True)
assert lib.text('a', [True], vec, 7) == (0, (n.OPTION_I64_SOME, 7))
string = ('é', [vec])
assert lib.type(string, (n.RESULT_ERR, 3)) == (0, string)
assert lib.row((n.OPTION_I64_NONE,), n.BOX_NULL, [[1], []]) == (0, [n.BOX_NULL])
assert lib.yes((n.OPTION_LIST_TEXT_SOME, [])) == (0, True)
assert lib.near(1, 2, 3, 'é') == (0, 'é')
assert lib.live() == 0
";
    fs::write(at("host.py"), script).expect("written");
    let mut command = Command::new(&built.python);
    command.args(["-B", "host.py"]).arg(built.library());
    assert_eq!(built.ran("Python", command), "");
    compiles_alone(&built.dir, "#include \"names.h\"\n");
}

/// A host can ask for the result where an argument is: each is read before
/// anything is written, and a refusal still zeroes that place.
#[test]
fn a_result_can_be_written_over_an_argument() {
    let Some(python) = tools() else { return };
    let source = "
pub record Pair { a: i64, b: i64 }
pub fn head(xs: List<i64>) -> i64 requires length(xs) > 0 { xs[0] }
pub fn above(xs: List<i64>, least: i64) -> i64
    requires length(xs) > 0
    requires least > length(xs)
{ xs[0] }
pub fn swap(pair: Pair) -> Pair { Pair { a: pair.b, b: pair.a } }
pub fn known(text: Text, n: i64) -> i64 { if text == \"12345678\" { n } else { 0 } }
";
    let solvers = Solvers::from_env().expect("Z3 and cvc5");
    let library = cabi::build(&sources(source), &solvers, "alias")
        .unwrap_or_else(|refused| panic!("{refused:?}"));
    let files = library.files.expect("every obligation is proved");
    let built = Built {
        name: "alias",
        dir: scratch("alias"),
        python,
    };
    let at = |file: &str| built.dir.join(file);
    fs::write(at("alias.ll"), files.ir).expect("written");
    fs::write(at("alias.py"), files.python).expect("written");
    let clang = Clang::from_env().expect("it is here");
    cabi::link(&clang, &at("alias.ll"), &built.library()).unwrap_or_else(|words| panic!("{words}"));
    let script = "
import ctypes, os, sys
sys.path.insert(0, '.')
import alias as a
lib = a.Library(os.path.abspath(sys.argv[1]))
i64 = ctypes.c_int64
def at(kind, value, offset=0):
    return ctypes.cast(ctypes.addressof(value) + offset, ctypes.POINTER(kind))
xs = (i64 * 2)(42, 7)
print(lib._head(xs, 2, at(i64, xs)), list(xs))
xs = (i64 * 2)(42, 7)
print(lib._head(xs, 2, at(i64, xs, 8)), list(xs))
xs = (i64 * 2)(42, 7)
print(lib._above(xs, 2, 2, at(i64, xs)), list(xs))
pair = a.pair_in_t(1, 2)
print(lib._swap(ctypes.byref(pair), at(a.pair_t, pair)), pair.a, pair.b)
text = (i64 * 1)(int.from_bytes(b'12345678', sys.byteorder))
print(lib._known(ctypes.cast(text, ctypes.c_char_p), 8, 9, at(i64, text)), text[0])
print(lib._head(xs, 2, None), lib._head(xs, 2, at(i64, xs, 1)), list(xs))
print(lib.live())
";
    fs::write(at("host.py"), script).expect("written");
    let mut command = Command::new(&built.python);
    command.args(["-B", "host.py"]).arg(built.library());
    let wrote = built.ran("Python", command);
    let lines: Vec<&str> = wrote.lines().collect();
    assert_eq!(
        lines,
        [
            "0 [42, 7]",
            "0 [42, 42]",
            "6 [0, 7]",
            "0 2 1",
            "0 9",
            // A bad pointer for the result is left alone.
            "1 1 [0, 7]",
            "0",
        ]
    );
}

/// The native guide's library, whose Python calls give what the comment
/// beside each says.
#[test]
fn the_guide_s_library_answers_as_its_comments_say() {
    let Some(python) = tools() else { return };
    let guide = include_str!("../../../docs/native.md");
    let after = |text: &'static str, fence: &str| {
        let (_, after) = text.split_once(fence).expect("a fence");
        after
    };
    let within = |text: &'static str| text.split_once("```").expect("its end").0;
    let section = after(guide, "## Build a C library");
    let calls = within(after(section, "```python\n"));
    let dir = scratch("guide");
    fs::write(
        dir.join("parcel.accord"),
        within(after(section, "```accord\n")),
    )
    .expect("written");
    let ran = accord(
        &dir,
        &["build", "parcel.accord", "--target", "c", "--out", "build"],
    );
    succeeded("accord build", &ran);
    let calls = calls.replace("parcel.dll", &cabi::file_name("parcel"));
    fs::write(dir.join("calls.py"), &calls).expect("written");
    let built = Built {
        name: "parcel",
        dir,
        python,
    };
    let mut command = Command::new(&built.python);
    command.args(["-B", "calls.py"]);
    let printed = built.ran("Python", command);
    let said: Vec<&str> = calls
        .lines()
        .filter_map(|line| line.strip_prefix("print("))
        .map(|line| line.split_once("# ").expect("a comment").1)
        .map(|said| said.split(": ").next().expect("the answer"))
        .collect();
    assert_eq!(said.len(), 2);
    assert_eq!(printed.lines().collect::<Vec<_>>(), said);
}

#[test]
fn a_c_host_can_branch_and_release_machine_states() {
    let Some(python) = tools() else { return };
    let dir = scratch("arena");
    let program = include_str!("fixtures/cabi/arena.accord");
    for name in ["arena", "other"] {
        let file = format!("{name}.accord");
        fs::write(dir.join(&file), program).unwrap();
        // Building runs the examples, which assert the same transitions as C.
        let built = accord(&dir, &["build", &file, "--target", "c", "--out", "build"]);
        succeeded("build the machine library", &built);
    }
    let build = dir.join("build");
    fs::write(build.join("host.c"), include_str!("fixtures/cabi/arena.c")).unwrap();
    let host = build.join(format!("c_host{EXE}"));
    let mut cc = Command::new(std::env::var_os("ACCORD_CLANG").unwrap_or_else(|| "clang".into()));
    cc.current_dir(&build)
        .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "host.c"]);
    if cfg!(windows) {
        cc.args(["arena.lib", "other.lib"]);
    } else {
        cc.args(["-L.", "-larena", "-lother"])
            .arg(format!("-Wl,-rpath,{}", build.display()));
    }
    succeeded(
        "compile the C host",
        &cc.arg("-o").arg(&host).output().unwrap(),
    );
    succeeded("step the machines", &Command::new(host).output().unwrap());

    let built = Built {
        name: "arena",
        dir: build,
        python,
    };
    for source in ["arena_host.rs", "arena_host.py"] {
        fs::copy(fixture(source), built.dir.join(source)).unwrap();
    }
    built.compile(&built.dir.join("arena_host.rs"));
    built.rust(&[]);
    let mut command = Command::new(&built.python);
    command.args(["-B", "arena_host.py"]).arg(built.library());
    built.ran("Python", command);
}

#[test]
fn what_a_c_library_cannot_give_is_refused() {
    let solvers = Solvers::from_env().expect("Z3 and cvc5");
    let refusal = |source: &str, name: &str| match cabi::build(&sources(source), &solvers, name) {
        Err(refused) => refused.message,
        Ok(_) => panic!("{source} is built"),
    };
    for (source, why) in [
        ("fn f(n: i64) -> i64 { n }", "no `pub fn`"),
        ("pub spec fn f(n: i64) -> i64 { n }", "no `pub fn`"),
        ("pub fn f(x: Rat) -> i64 { 0 }", "`Rat` can't cross"),
        ("pub fn f(b: Bytes) -> i64 { 0 }", "in the parameter `b`"),
        (
            "pub fn f(n: i64) -> Map<i64, i64> { Map.empty }",
            "in the result, a value of type `Map<i64, i64>`",
        ),
        (
            "pub record R { m: Map<i64, i64> }\npub fn f(n: i64) -> R { R { m: Map.empty } }",
            "in the field `m` of `R`",
        ),
        (
            "pub enum E { A(s: Set<i64>), B }\npub fn f(xs: List<E>) -> i64 { 0 }",
            "in the field `s` of `A`",
        ),
        ("pub fn f(lambda: i64) -> i64 { lambda }", "`lambda`"),
        (
            "pub record R { class: i64 }\npub fn f(r: R) -> i64 { 0 }",
            "`class` of `R`",
        ),
        (
            "pub enum E { Tag(n: i64), B }\npub fn f(e: E) -> i64 { 0 }",
            "the variant `Tag` of `E`",
        ),
        (
            "pub fn f(t: Text, t_length: i64) -> i64 { t_length }",
            "both named `t_length`",
        ),
        (
            "pub fn f(xs: List<i64>, xs_length: i64) -> i64 { xs_length }",
            "both named `xs_length`",
        ),
        (
            "pub record ListI64 { n: i64 }\npub fn f(r: ListI64) -> List<i64> { [] }",
            "both `list_i64`",
        ),
        // The Rust binding alone declares the struct of a text given by itself.
        (
            "pub record TextIn { n: i64 }\npub fn f(t: Text) -> TextIn { TextIn { n: 0 } }",
            "both `refund_text_in_t`",
        ),
        (
            "pub record TextIn { n: i64 }\npub fn f(ts: List<Text>) -> List<TextIn> { [] }",
            "both `refund_text_in_t`",
        ),
        (
            "pub record R { n: i64 }\npub record RIn { n: i64 }\npub fn f(r: R) -> RIn { RIn { n: r.n } }",
            "both `refund_r_in_t`",
        ),
        (
            "pub fn f(refund_text_t: i64) -> Text { \"\" }",
            "the parameter `refund_text_t` of `f` has the name of a type",
        ),
        (
            "pub record R { n: i64 }\npub fn f(refund_r_in_t: R, r: R) -> i64 { r.n }",
            "the parameter `refund_r_in_t` of `f` has the name of a type",
        ),
        // Python's types have no prefix.
        (
            "pub fn f(text_t: i64) -> Text { \"\" }",
            "the parameter `text_t` of `f` has the name of a type",
        ),
        (
            "pub record R { refund_text_t: Text, b: Text }\npub fn f(n: i64) -> R { R { refund_text_t: \"\", b: \"\" } }",
            "the field `refund_text_t` of `R` has the name of a type",
        ),
        (
            "pub enum E { Refund_text_t(b: Text), B(t: Text) }\npub fn f(n: i64) -> E { B(t: \"\") }",
            "the variant `Refund_text_t` of `E` has the name of a type",
        ),
        ("pub fn free(n: i64) -> i64 { n }", "both `refund_free`"),
        ("pub fn f<T>(x: T) -> i64 { 0 }", "no code of its own"),
        (
            "pub fn f(n: i64) -> i64 requires n < 99999999999999999999 { 0 }",
            "99999999999999999999",
        ),
        (
            "runtime fn write_stdout(text: Text) -> Bool / { stdout }\npub fn f(t: Text) -> Bool / { stdout } { write_stdout(text: t) }",
            "has effects",
        ),
        // One that can't cross refuses the others with it.
        (
            "pub fn g(n: i64) -> i64 { n }\npub fn f(x: Rat) -> i64 { 0 }",
            "doesn't export `f`",
        ),
    ] {
        let words = refusal(source, "refund");
        assert!(words.contains(why), "{source}: {words}");
    }
    for name in ["Refund", "my-lib", "2nd", "class", "accord", "accord_x", ""] {
        let words = refusal("pub fn f(n: i64) -> i64 { n }", name);
        assert!(words.contains(&format!("`{name}`, from")), "{words}");
    }
    // A module that isn't proved writes nothing.
    let unproved = "pub fn f(n: i64) -> i64 { n + 1 }";
    let library = cabi::build(&sources(unproved), &solvers, "refund").expect("it checks");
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
