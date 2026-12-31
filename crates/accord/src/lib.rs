//! Accord's compiler: it parses a source file, checks it, turns each
//! specification into proof obligations, has two SMT solvers decide them and
//! runs its examples.

mod check;
mod diagnostic;
pub mod diff;
#[cfg(test)]
mod differential;
mod evidence;
mod explore;
pub mod format;
mod identity;
mod interpret;
mod ledger;
#[cfg(not(target_arch = "wasm32"))]
mod local;
#[cfg(not(target_arch = "wasm32"))]
pub mod lsp;
mod mutation;
pub mod native;
mod obligation;
mod openness;
mod package;
mod parallel;
mod profile;
mod rat;
pub mod receipt;
mod run;
mod solver;
mod syntax;
mod typescript;

use evidence::report;

pub use diagnostic::DiagnosticCode;
pub use mutation::{Strength, Survivor};
pub use openness::{Determinacy, Openness};
pub use package::{
    FastCheck, Loaded, MANIFEST, Overlay, Package, Sources, fast_check, load, load_with_overlay,
};
pub use run::{Execution, run, serve};
pub use solver::{CancelToken, Cancelled, Solvers};
pub use syntax::{Binder, Bound, Type, Width};
pub use typescript::{Build, Module, build};

/// The stack a check or a build needs. Every pass recurses into each
/// expression, and an expression may nest 128 levels deep; a debug build
/// overflowed a 1 MiB stack at 48 levels, a release build at 211.
pub const STACK: usize = 64 << 20;

/// Parameter names with the values a solver gave them, in source terms.
pub type Inputs = Vec<(String, String)>;

/// A reason a file was rejected before any obligation was generated.
#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    /// The stable machine condition.
    pub code: DiagnosticCode,
    /// The file the problem is in, for a folder of files; `None` for one file.
    pub file: Option<String>,
    /// The 1-based line the problem is on.
    pub line: usize,
    /// What is wrong, for a person to read.
    pub message: String,
}

impl Diagnostic {
    pub(crate) fn new(line: usize, message: impl Into<String>) -> Diagnostic {
        Diagnostic {
            code: DiagnosticCode::SourceRejected,
            file: None,
            line,
            message: message.into(),
        }
    }

    /// The same diagnostic about `file`, unless it already names one or
    /// `file` is empty, as it is when a single file was checked.
    fn in_file(mut self, file: &str) -> Diagnostic {
        if !file.is_empty() {
            self.file.get_or_insert_with(|| file.to_string());
        }
        self
    }
}

/// What the solvers established about one obligation.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Both solvers proved it.
    Proved {
        /// For an obligation that some input exists, such as one reaching a
        /// decision table's row: one solver's input that does.
        witness: Option<Inputs>,
    },
    /// Both solvers established that it fails.
    Refuted {
        /// How it fails.
        evidence: Refutation,
    },
    /// No proof and no agreed counterexample.
    Undecided {
        /// Why: a time limit, an unknown answer, or the solvers disagreeing.
        reason: String,
    },
    /// It uses something the compiler can't check yet.
    Unsupported {
        /// What isn't supported.
        reason: String,
    },
    /// What the solvers alone concluded, a proof or a proof that no input
    /// exists, withheld because its definition reaches a spec function not
    /// proved defined for every input: one that isn't defined, or doesn't
    /// end, can make a contradiction follow. Every such conclusion of the
    /// definition is withheld, whether or not its script needs the spec
    /// function. The definition's `unverified_specs` names them.
    Blocked,
    /// Not proved from the contracts of the functions it calls, though the
    /// code may be right: the solvers' counterexample fails only when a call
    /// takes a result its callee's contract allows and its body never gives.
    /// Strengthening that contract can settle it.
    WeakCallee {
        /// The counterexample's inputs.
        inputs: Inputs,
        /// Each call as written, with the result the counterexample gives it.
        /// For a `fold`'s `until`, its step by name, with the state it gives.
        calls: Inputs,
    },
    /// Not proved from the invariants alone, though the machine may be right:
    /// the solvers' counterexample starts in a state that meets every
    /// invariant and helper invariant, and no run from an init was found to
    /// reach it. A helper invariant can settle it, unless the step has a
    /// parameter the explorer couldn't enumerate, so no run tried the step.
    NotInductive {
        /// The state the counterexample starts in, and the parameters of the
        /// step it takes.
        inputs: Inputs,
        /// The step's parameters whose values the explorer couldn't
        /// enumerate; a `requires` that bounds each lets it try them.
        unenumerated: Vec<String>,
    },
}

/// What shows that an obligation fails.
#[derive(Clone, Debug, PartialEq)]
pub enum Refutation {
    /// Inputs on which it fails, from one solver.
    Counterexample(Inputs),
    /// It needs some input, and both solvers proved that none exists.
    NoSuchInput,
    /// A run of a machine from an init that the interpreter replays, ending
    /// at the step that fails.
    Trace(Vec<TraceStep>),
}

/// One step of a run of a machine.
#[derive(Clone, Debug, PartialEq)]
pub struct TraceStep {
    /// The init or event as called, such as `start()` or `set(level: 3)`.
    pub call: String,
    /// The fields after the step; `None` for a step that doesn't end in a
    /// state, such as one whose arithmetic overflows.
    pub state: Option<Inputs>,
}

/// What exploring a machine's reachable states covered. It is trusted, not
/// proved, and never an outcome.
#[derive(Clone, Debug, PartialEq)]
pub struct Exploration {
    /// How many states were reached.
    pub states: usize,
    /// Whether every state, and every way to move from it, was visited, with
    /// every parameter enumerated.
    pub complete: bool,
    /// Why the search ended.
    pub stopped: Stopped,
    /// The calls the search's runs made.
    pub calls: usize,
    /// Each init's or event's parameter tried only on samples, as
    /// `take(chunk)`.
    pub sampled: Vec<String>,
    /// For an event proved allowed: a run to a state where it is, ending at
    /// the event.
    pub trace: Option<Vec<TraceStep>>,
}

/// Why exploring a machine ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// Every question the solvers left open had its run.
    Answered,
    /// No state was left to visit.
    Exhausted,
    /// It kept as many states as it may.
    StateLimit,
    /// Its runs made as many calls as they may.
    CallLimit,
}

/// The property an obligation checks, independent of its wording.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ObligationKind {
    /// The implementation meets an ensures clause.
    Postcondition,
    /// Every admitted input reaches a decision row.
    Coverage,
    /// Some admitted input reaches this row first.
    RowReachability,
    /// An executable arithmetic operation stays within its type, or a join
    /// of texts within the most code points a `Text` holds.
    Overflow,
    /// A call meets its callee's `requires`.
    Precondition,
    /// An index is within its list.
    Bounds,
    /// A call a function makes to itself makes its `decreases` measure
    /// smaller and keeps it non-negative.
    Termination,
    /// A function whose calls to itself nest, because one isn't in tail
    /// position, keeps its `decreases` measure below the deepest calls may
    /// nest, so they never nest deeper.
    StackDepth,
    /// A machine's init or event leaves it in a state that meets every
    /// invariant and helper invariant.
    Invariant,
    /// A machine's init has an input its `requires` admits, or its event is
    /// allowed in a state the machine reaches.
    Allowed,
}

impl ObligationKind {
    /// Stable machine name of the property.
    pub fn name(self) -> &'static str {
        match self {
            Self::Postcondition => "postcondition",
            Self::Coverage => "coverage",
            Self::RowReachability => "row_reachability",
            Self::Overflow => "overflow",
            Self::Precondition => "precondition",
            Self::Bounds => "bounds",
            Self::Termination => "termination",
            Self::StackDepth => "stack_depth",
            Self::Invariant => "invariant",
            Self::Allowed => "allowed",
        }
    }
}

/// The outcome of one obligation, with where it comes from.
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    /// Concrete substitution used only for a replayed generic refutation.
    pub stand_in: Vec<(String, Type)>,
    /// What was checked; row reachability is existential, all others universal.
    pub kind: ObligationKind,
    /// The function the obligation belongs to.
    pub function: String,
    /// The clause as written in the source.
    pub clause: String,
    /// The clause's 1-based line.
    pub line: usize,
    /// What the solvers established.
    pub outcome: Outcome,
    /// The hash of exactly what was checked: the obligation's script, written
    /// from the normalized function, so no rename changes it.
    pub key: String,
    /// The hash of the normalized function the obligation belongs to.
    pub definition: String,
    /// Whether the outcome came from the ledger rather than the solvers.
    pub reused: bool,
    /// For an obligation about a machine's reachable states: what exploring
    /// them covered.
    pub exploration: Option<Exploration>,
    /// The parameters the inputs of its outcome name, for an obligation of a
    /// machine's init, event or observer; empty for a function's, whose
    /// parameters are the definition's.
    pub parameters: Vec<(String, Type)>,
}

/// Whether an example gave its result when run.
#[derive(Clone, Debug, PartialEq)]
pub enum Run {
    /// The call gave the expected result.
    Passed,
    /// It didn't, broke a `requires`, overflowed or reached no row.
    Failed {
        /// What went wrong, for a person to read.
        reason: String,
    },
}

/// The run of one `example`, with where it is.
#[derive(Clone, Debug, PartialEq)]
pub struct ExampleRun {
    /// The function the example calls.
    pub function: String,
    /// The example's first line as written.
    pub text: String,
    /// The example's 1-based line.
    pub line: usize,
    /// How the run went.
    pub run: Run,
}

/// What a definition's evidence, or a file's, adds up to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Standing {
    /// Every obligation proved and every example passed; for a spec
    /// function, which claims only that it is defined for every input, every
    /// obligation it has proved, if it has any.
    Verified,
    /// Nothing failed, but something keeps it from verified: an undecided or
    /// unsupported obligation, an open case, a callee or spec function that
    /// isn't verified, or, for a file, a definition with no evidence.
    Incomplete,
    /// An obligation was refuted or an example failed.
    Failed,
    /// There is no evidence: nothing was checked. Never a spec function's.
    Unverified,
}

/// What a definition is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DefinitionKind {
    /// A function.
    Function,
    /// A spec function: a definition that specifications call, with no
    /// contract of its own. All it claims is that its body is defined for
    /// every input.
    SpecFunction,
    /// A machine.
    Machine,
}

impl DefinitionKind {
    /// The kind's name, as the receipt writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::SpecFunction => "spec_function",
            Self::Machine => "machine",
        }
    }
}

/// A runtime operation a definition calls, directly or not, as the program
/// declares it. Nothing about it is proved: a caller's proofs trust that it
/// returns, touches only its declared effects and gives a valid value of its
/// result type. A capability's operation, as `Crypto.sha256`, is one too: its
/// one effect is the capability, and a caller's proofs also assume its
/// `ensures`, which each provider written in Accord proves.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeDependency {
    /// The operation's name.
    pub name: String,
    /// Whether the definition's own code calls it, rather than only a
    /// function it calls.
    pub direct: bool,
    /// Its declared result type.
    pub result_type: Type,
    /// Its declared effects, as written.
    pub effects: Vec<String>,
}

impl RuntimeDependency {
    /// Whether it is a capability's operation, named after its capability.
    pub(crate) fn is_operation(&self) -> bool {
        self.effects
            .first()
            .and_then(|capability| self.name.strip_prefix(capability.as_str()))
            .is_some_and(|rest| rest.starts_with('.'))
    }
}

/// One function's or machine's identity, unchecked intent, and standing.
#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    /// Empty for a concrete definition, otherwise the scope of its proof.
    pub type_parameters: Vec<Binder>,
    /// Whether it is a function or a machine.
    pub kind: DefinitionKind,
    /// The function's or machine's name.
    pub name: String,
    /// Its declared purpose in unchecked natural language, when present.
    pub intent: Option<String>,
    /// The declaration's 1-based line.
    pub line: usize,
    /// Parameter names and types, in declaration order; for a machine, its
    /// state's fields.
    pub params: Vec<(String, Type)>,
    /// The result's type; a machine has none.
    pub result_type: Option<Type>,
    /// The effects it may have, as written; none for a pure function or a
    /// machine.
    pub effects: Vec<String>,
    /// Source lines and text of every specification clause, including
    /// requires; for a machine, its invariants and helper invariants.
    pub specification: Vec<(usize, String)>,
    /// Whether it has a `requires`.
    pub(crate) requires: bool,
    /// Whether it has an `ensures`.
    pub(crate) ensures: bool,
    /// Enums used by this function, with their source variants.
    pub enums: Vec<(String, Vec<String>)>,
    /// Each variant of those enums, as `Enum.Variant`, whose value outside
    /// Accord isn't its name in `snake_case`, with that value.
    pub written_values: Vec<(String, String)>,
    /// For a machine, its helper invariants: support for proving its
    /// invariants, not claims. Empty for a function.
    pub support: Vec<(usize, String)>,
    /// The file it's declared in, when a folder was checked.
    pub file: Option<String>,
    /// The hash of the normalized function.
    pub hash: String,
    /// What its obligations and examples add up to, and those of every
    /// function it calls: it is verified only when they all are.
    pub standing: Standing,
    /// The functions it calls, directly or not, that aren't verified; its
    /// own proofs assume their contracts.
    pub unverified_callees: Vec<String>,
    /// The spec functions it calls, directly or not, that aren't proved
    /// defined for every input; its own proofs rest on their definitions.
    pub unverified_specs: Vec<String>,
    /// The runtime's functions it calls, directly or not, which are trusted:
    /// its proofs know only their results' types.
    pub runtime_callees: Vec<String>,
    /// The runtime operations among `runtime_callees`, with what each is
    /// declared to give and touch; direct ones first.
    pub runtime_dependencies: Vec<RuntimeDependency>,
    /// Whether its proofs can assume the most code points a text holds:
    /// it, or a contract it calls, takes a text's length.
    pub measures_text: bool,
    /// Whether its proofs assume a `decimal`'s length, which is trusted:
    /// its own code has a `decimal`.
    pub assumes_decimal_length: bool,
}

/// Everything one check of a file established.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    /// One verdict per obligation, in source order.
    pub verdicts: Vec<Verdict>,
    /// One run per `example`, in source order.
    pub examples: Vec<ExampleRun>,
    /// Every function, in source order.
    pub definitions: Vec<Definition>,
    /// The file's standing.
    pub standing: Standing,
    /// Each contract's strength against mutants, when the solvers were asked
    /// for it; it doesn't change standing.
    pub strength: Vec<Strength>,
    /// Whether each contract with an `ensures` determines its result.
    pub openness: Vec<Determinacy>,
}

impl Report {
    /// Runs and builds require every obligation to be proved and every
    /// example to pass. Open specifications affect review standing only.
    pub(crate) fn permits_execution(&self) -> bool {
        permits_execution(self.verdicts.iter(), self.examples.iter())
    }
}

fn permits_execution<'a>(
    mut verdicts: impl Iterator<Item = &'a Verdict>,
    mut examples: impl Iterator<Item = &'a ExampleRun>,
) -> bool {
    verdicts.all(|v| matches!(v.outcome, Outcome::Proved { .. }))
        && examples.all(|e| e.run == Run::Passed)
}

/// Parses and checks `source`, decides every obligation in it and runs every
/// example.
///
/// Verdicts are in source order: per function, each `ensures`, a decision
/// table's coverage and each row's reachability, and each arithmetic
/// operation's range. Or the diagnostic that rejected the file.
pub fn verify(source: &str, solvers: &Solvers) -> Result<Report, Diagnostic> {
    let (report, ()) = checked(
        || {
            let mut program = syntax::parse(source)?;
            check::check(&mut program, &[])?;
            Ok((program, Vec::new(), ()))
        },
        None,
        solvers,
        |_, _, _| (),
    )?;
    Ok(report)
}

/// Parses and checks a program, its root package and every package it
/// imports, and decides what the file `only` declares, or every file's when
/// it's `None`; a root file is named as it is, an imported package's file
/// after its package, as `review/review.accord`. Every file of a package has
/// its package's declarations in view, and a name declared twice is an
/// error. Or the diagnostic that rejected a file, naming it.
pub fn verify_program(
    sources: &Sources,
    only: Option<&str>,
    solvers: &Solvers,
) -> Result<Report, Diagnostic> {
    let (report, ()) = checked(
        || package::program_of(sources).map(|(program, names)| (program, names, ())),
        only,
        solvers,
        |_, _, _| (),
    )?;
    Ok(report)
}

/// The text command's receipt and its warnings, computed from the same check.
/// With `standalone`, the file is checked under standalone rules.
#[doc(hidden)]
pub fn check_text(
    sources: &Sources,
    standalone: Option<&str>,
    solvers: &Solvers,
) -> Result<(Report, TextWarnings), Diagnostic> {
    checked(
        || match standalone {
            Some(source) => {
                let mut program = syntax::parse(source)?;
                // Standalone verification permits private types in public
                // signatures. Warnings historically used the package rules.
                let warning_error = package::public_types(&program).err().map(|(d, _)| d);
                check::check(&mut program, &[])?;
                Ok((program, Vec::new(), warning_error))
            }
            None => package::program_of(sources).map(|(program, names)| (program, names, None)),
        },
        None,
        solvers,
        |units, report, warning_error| {
            profile::timed("warnings", || match warning_error {
                Some(diagnostic) => Err(diagnostic),
                None => {
                    let empty = profile::timed("empty_domains", || {
                        evidence::empty_domains(units, None, &report.definitions, solvers)
                    });
                    let idle = profile::timed("idle_ensures", || {
                        evidence::idle_ensures(units, None, &report.definitions, solvers, &empty)
                    });
                    Ok((empty, idle))
                }
            })
        },
    )
}

type TextWarnings = Result<(Vec<String>, Vec<IdleEnsures>), Diagnostic>;

fn checked<T, W>(
    frontend: impl FnOnce() -> Result<(syntax::Program, Vec<String>, T), Diagnostic>,
    only: Option<&str>,
    solvers: &Solvers,
    warnings: impl FnOnce(&[identity::Unit<'_>], &Report, T) -> W,
) -> Result<(Report, W), Diagnostic> {
    let (program, names, context) = profile::timed("frontend", frontend)?;
    let target = only.and_then(|name| names.iter().position(|n| n == name));
    if only.is_some() && target.is_none() {
        return Err(Diagnostic::new(0, "the file isn't in its folder's program"));
    }
    let (report, units) = profile::timed("verify", || {
        let units = profile::timed("normalize", || identity::units(&program));
        let report = evidence::report_with_units(&program, &units, target, &names, solvers);
        (report, units)
    });
    let warnings = warnings(&units, &report, context);
    Ok((report, warnings))
}

/// As [`verify_program`], until `cancel` is cancelled from another thread:
/// then it ends with [`Cancelled`] rather than a report, its solver processes
/// killed. What it left unsettled is neither reported nor stored as evidence,
/// and other checks that share `solvers` aren't disturbed.
pub fn verify_program_cancellable(
    sources: &Sources,
    only: Option<&str>,
    solvers: &Solvers,
    cancel: &CancelToken,
) -> Result<Result<Report, Diagnostic>, Cancelled> {
    solver::cancellable(solvers, cancel, |solvers| {
        verify_program(sources, only, solvers)
    })
}

/// The functions among those [`verify_program`] decides whose `requires`,
/// taken together, no input meets: a proof about one covers no call. A
/// function is named only when both solvers find no input; an unknown, a
/// disagreement or a solver that didn't answer names none, nor does a
/// function whose definition in `report`, the check of the same `sources`,
/// rests on a spec function not proved defined: its finding is withheld, as
/// the report's are. A concrete input meeting every `requires` rules out
/// an empty domain. Otherwise both solvers must find no input. It changes
/// no report.
pub fn empty_domains(
    sources: &Sources,
    only: Option<&str>,
    report: &Report,
    solvers: &Solvers,
) -> Result<Vec<String>, Diagnostic> {
    let (program, names) = package::program_of(sources)?;
    let target = only.and_then(|name| names.iter().position(|n| n == name));
    if only.is_some() && target.is_none() {
        return Err(Diagnostic::new(0, "the file isn't in its folder's program"));
    }
    Ok(evidence::empty_domains(
        &identity::units(&program),
        target,
        &report.definitions,
        solvers,
    ))
}

/// An `ensures` with an `implies` whose left side no admitted input meets,
/// so that part of it claims nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct IdleEnsures {
    /// The function.
    pub function: String,
    /// The clause as written.
    pub clause: String,
    /// The clause's line, in the file that declares the function.
    pub line: usize,
}

/// The `ensures` that hold an `implies` whose left side no admitted input
/// meets, in source order, among the functions [`verify_program`] decides.
/// One is named only when both solvers find no such input within a small part
/// of their usual limits, so a hard question names none. A function that
/// [`empty_domains`] names is left out, and so is one whose definition in
/// `report`, the check of the same `sources`, rests on a spec function not
/// proved defined. It changes no report.
pub fn idle_ensures(
    sources: &Sources,
    only: Option<&str>,
    report: &Report,
    solvers: &Solvers,
) -> Result<Vec<IdleEnsures>, Diagnostic> {
    let (program, names) = package::program_of(sources)?;
    let target = only.and_then(|name| names.iter().position(|n| n == name));
    if only.is_some() && target.is_none() {
        return Err(Diagnostic::new(0, "the file isn't in its folder's program"));
    }
    Ok(evidence::idle_ensures(
        &identity::units(&program),
        target,
        &report.definitions,
        solvers,
        &[],
    ))
}
