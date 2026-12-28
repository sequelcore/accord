//! What the differential tests share: the conformance programs that can be
//! proved, each checked once per test process, and the inputs every executor
//! is called with. `typescript::differential` compares the generated modules
//! with the interpreter on them, and `native::differential` native code.
//!
//! The inputs for each function called are every combination of its
//! parameters' values: both `Bool`s, every variant, each width's boundaries
//! and a seeded sample for integers, and for texts the empty text, every text
//! literal in the program and characters beyond ASCII. Each `example`'s call
//! and every input a solver gave are added. Past 4,096 combinations, a seeded
//! sample of them is taken. An input that needs more calls inside one another
//! than the interpreter runs isn't compared: the interpreter gives it no
//! result to compare with.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub(crate) mod inputs;

use crate::Solvers;
use crate::parallel::with_solver_pairs;
use crate::syntax::{Function, Program, Type};

pub(crate) fn conformance() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance")
}

/// Each case file alone, each folder of `programs`, each `src` folder of
/// `typescript` and the run cases that can only be built as libraries.
pub(crate) fn programs() -> Vec<(String, Vec<(String, String)>)> {
    let read = |path: &Path| std::fs::read_to_string(path).expect("readable");
    // A checked folder holds a ledger in `.accord`, which is no source.
    let entries = |dir: PathBuf, folders: bool| -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = std::fs::read_dir(dir)
            .expect("a conformance folder")
            .map(|e| e.expect("an entry").path())
            .filter(|p| {
                if folders {
                    p.is_dir() && !p.ends_with(".accord")
                } else {
                    p.is_file() && p.extension().is_some_and(|e| e == "accord")
                }
            })
            .collect();
        all.sort();
        all
    };
    let folder = |dir: &Path| -> Vec<(String, String)> {
        entries(dir.to_path_buf(), false)
            .into_iter()
            .map(|p| {
                (
                    p.file_name()
                        .expect("a name")
                        .to_string_lossy()
                        .into_owned(),
                    read(&p),
                )
            })
            .collect()
    };
    let mut found = Vec::new();
    for path in entries(conformance().join("cases"), false) {
        let name = path
            .file_name()
            .expect("a name")
            .to_string_lossy()
            .into_owned();
        found.push((name.clone(), vec![(name, read(&path))]));
    }
    for dir in entries(conformance().join("programs"), true) {
        found.push((dir.display().to_string(), folder(&dir)));
    }
    for dir in entries(conformance().join("typescript"), true) {
        found.push((dir.display().to_string(), folder(&dir.join("src"))));
    }
    // The executable tests check that these entry points are refused.
    // They still build as modules, and native code can call their functions.
    for case in ["no-main", "main-signature"] {
        let dir = conformance().join("run").join(case);
        found.push((dir.display().to_string(), folder(&dir)));
    }
    found
}

/// A conformance program as `accord build` checks it, with its check's
/// report: proved once, for both differential tests.
pub(crate) struct Checked {
    pub(crate) name: String,
    pub(crate) program: Program,
    pub(crate) names: Vec<String>,
    pub(crate) report: crate::Report,
}

impl Checked {
    pub(crate) fn builds_typescript(&self) -> bool {
        self.report.permits_execution()
            && crate::typescript::check_writable(&self.program, &self.names).is_ok()
    }

    /// Require full parity for the shared subset. The native test still
    /// compares every callable function in a mixed program.
    pub(crate) fn native_matches_typescript(&self) -> bool {
        self.builds_typescript() && !uses_non_native_values(&self.program)
    }
}

/// Keep this independent of the native writer's success or failure. Its
/// documented exclusions include Rat and list-building forms.
fn uses_non_native_values(program: &Program) -> bool {
    fn ty(t: &Type) -> bool {
        match t {
            Type::Rat => true,
            Type::List(element) | Type::Set(element) => ty(element),
            Type::Map(key, value) => ty(key) || ty(value),
            _ => false,
        }
    }
    fn expr(e: &crate::syntax::Expr) -> bool {
        use crate::syntax::Expr;
        matches!(e, Expr::Build(..) | Expr::Rational(..)) || e.children().into_iter().any(expr)
    }
    let types = program
        .records
        .iter()
        .flat_map(|r| r.fields.iter().map(|(_, t)| t))
        .chain(
            program
                .enums
                .iter()
                .flat_map(|e| e.fields.iter().flatten().map(|(_, t)| t)),
        )
        .chain(
            program
                .functions
                .iter()
                .flat_map(|f| f.params.iter().map(|(_, t)| t).chain([&f.ret])),
        );
    let bodies = program.functions.iter().flat_map(|f| {
        let body: Vec<&crate::syntax::Expr> = match &f.body {
            crate::syntax::Body::Expr(e) => vec![e],
            crate::syntax::Body::Decide(rows, _) => rows
                .iter()
                .flat_map(|r| r.condition.iter().chain([&r.result]))
                .collect(),
            crate::syntax::Body::Runtime | crate::syntax::Body::Fold(_) => Vec::new(),
        };
        body.into_iter().chain(f.clauses.iter().map(|c| &c.expr))
    });
    types.into_iter().any(ty) || bodies.into_iter().any(expr)
}

/// Functions called by the Node runner. Native-only calls must not advance
/// the sequence of inputs shared with these functions.
pub(crate) fn sampled_in_node(function: &Function) -> bool {
    crate::typescript::exported(function)
        && function.public
        && !crate::typescript::expr::suspends(function)
}

/// The outcomes a case's first line expects, if it has one.
fn declared(source: &str) -> Option<impl Iterator<Item = &str>> {
    let list = source.lines().next()?.strip_prefix("// expect:")?;
    Some(list.split(',').map(str::trim))
}

/// Whether a file of a program declares an outcome that `is` holds for.
fn declares(files: &[(String, String)], is: impl Fn(&str) -> bool) -> bool {
    files
        .iter()
        .any(|(_, source)| declared(source).is_some_and(|mut list| list.any(&is)))
}

/// Whether a program declares an outcome that keeps it from running, so no
/// executor is called on it.
fn expects_refusal(files: &[(String, String)]) -> bool {
    declares(files, |item| !matches!(item, "" | "proved" | "passed"))
}

/// The sources of a program `programs` finds, with those of the packages it
/// depends on when it has a manifest.
fn sources(name: &str, files: &[(String, String)]) -> crate::Sources {
    let root = Path::new(name);
    if root.is_absolute() && root.join(crate::MANIFEST).is_file() {
        crate::load(root).expect("load program and its dependencies")
    } else {
        crate::Sources::files(files.to_vec())
    }
}

/// Each program `programs` finds, checked, or its name when it doesn't
/// check or declares a refusal. Proving those that declare one took most of
/// this time, for programs no executor is called on. The conformance tests
/// check their outcomes, and [`assert_refused_never_run`] that no solver
/// lets one run whose refusal is certain. Each keeps its place, which seeds
/// its inputs. The checks run once per test process.
pub(crate) fn checked() -> &'static [Result<Checked, String>] {
    static CHECKED: OnceLock<Vec<Result<Checked, String>>> = OnceLock::new();
    CHECKED.get_or_init(|| {
        let solvers =
            Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
        with_solver_pairs(&programs(), |(name, files)| {
            let has_output = Path::new(name).is_absolute() && Path::new(name).join("out").is_dir();
            if expects_refusal(files) {
                assert!(!has_output, "{name}: expects both a refusal and output");
                return Err(name.clone());
            }
            // A solver timeout must not quietly remove a positive case
            // from both backends. Use the fixture's independent expectation.
            let expected = has_output
                || files.iter().all(|(_, source)| declared(source).is_some());
            let sources = sources(name, files);
            let (program, names) = crate::package::program_of(&sources).map_err(|diagnostic| {
                assert!(!expected, "{name}: {}", diagnostic.message);
                name.clone()
            })?;
            let report = crate::report(&program, None, &names, &solvers);
            assert!(
                !expected || report.permits_execution(),
                "{name}: expected every obligation proved and every example passed, first unproved outcome: {:?}",
                report.verdicts.iter().map(|v| &v.outcome).find(|o| !matches!(o, crate::Outcome::Proved { .. }))
            );
            Ok(Checked {
                name: name.clone(),
                program,
                names,
                report,
            })
        })
    })
}

/// Each program in `conformance/packages` whose root package is `main`, with
/// every package it imports, the standard library included, checked; or its
/// name when it doesn't load or check, as some are written not to.
pub(crate) fn package_programs() -> Vec<Result<Checked, String>> {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let mut roots: Vec<PathBuf> = std::fs::read_dir(conformance().join("packages"))
        .expect("conformance/packages")
        .map(|e| e.expect("an entry").path().join("main"))
        .filter(|p| p.is_dir())
        .collect();
    roots.sort();
    with_solver_pairs(&roots, |root| {
        let name = root.display().to_string();
        let sources = crate::package::load(root).map_err(|_| name.clone())?;
        let (program, names) = crate::package::program_of(&sources).map_err(|_| name.clone())?;
        let report = crate::report(&program, None, &names, &solvers);
        Ok(Checked {
            name,
            program,
            names,
            report,
        })
    })
}

/// The differential tests skip the programs that declare a refusal, so one
/// that could run after all must not hide there. The TypeScript test calls
/// this, rather than it being a test of its own: solvers share one place per
/// thread of the machine, and beside the tests that wait for a place with a
/// time limit, it left them none on three threads. An obligation declared
/// `undecided` may hold, and a solver may settle it one day, with those it
/// blocks; any other refusal has a reason that no solver can lift.
pub(crate) fn assert_refused_never_run() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let refused = |item: &str| !matches!(item, "" | "proved" | "passed" | "undecided" | "blocked");
    let cases: Vec<_> = programs()
        .into_iter()
        .filter(|(_, files)| declares(files, refused))
        .collect();
    assert!(!cases.is_empty(), "no program declares a refusal");
    let runs: Vec<String> = with_solver_pairs(&cases, |(name, files)| {
        let (program, names) = crate::package::program_of(&sources(name, files)).ok()?;
        let report = crate::report(&program, None, &names, &solvers);
        report.permits_execution().then(|| name.clone())
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(runs.is_empty(), "declared refused, but can run: {runs:?}");
}
