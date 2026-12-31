//! Stable condition identifiers. Numbers are never reassigned to new meanings.

/// A condition an agent can route without interpreting human wording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticCode {
    /// The source was rejected before proof obligations were generated.
    SourceRejected,
    /// A proof obligation was refuted.
    ObligationRefuted,
    /// A proof obligation did not settle, for any solver or replay reason.
    ObligationUndecided,
    /// An obligation cannot be checked by this compiler.
    ObligationUnsupported,
    /// A declared example failed.
    ExampleFailed,
    /// The contract admits two results outside declared freedoms.
    OpenCase,
    /// A behavior-changing mutant meets the contract.
    SurvivingMutant,
    /// Some mutants were undecided or untried.
    MutationIncomplete,
    /// The required solvers could not be located.
    SolverUnavailable,
    /// The open-case search did not settle.
    OpennessUndecided,
    /// The input could not be read.
    InputUnavailable,
    /// A function has no checked obligation or example.
    NoEvidence,
    /// An obligation wasn't proved from a callee's contract, which allows a
    /// result its body never gives.
    WeakCalleeContract,
    /// A function calls one that isn't verified, whose contract its proofs
    /// assume.
    UnverifiedCallee,
    /// A machine's obligation fails from a state that meets every invariant
    /// and helper invariant, and no run from an init was found to reach it.
    NotInductive,
    /// A machine's obligation isn't proved, and no run tried its step,
    /// because the step has a parameter the explorer can't enumerate.
    UnenumeratedParameter,
    /// No clang was found, or the one found is outside the LLVM versions
    /// native code is tested with.
    ToolchainUnavailable,
    /// The target doesn't build a construct the program uses yet.
    TargetUnsupported,
    /// No input satisfies all requirements.
    EmptyDomain,
    /// No admitted input satisfies an implication premise.
    IdleEnsures,
}

impl DiagnosticCode {
    /// The entire allocated catalog, including conditions with no current source producer.
    pub const ALL: [Self; 20] = [
        Self::SourceRejected,
        Self::ObligationRefuted,
        Self::ObligationUndecided,
        Self::ObligationUnsupported,
        Self::ExampleFailed,
        Self::OpenCase,
        Self::SurvivingMutant,
        Self::MutationIncomplete,
        Self::SolverUnavailable,
        Self::OpennessUndecided,
        Self::InputUnavailable,
        Self::NoEvidence,
        Self::WeakCalleeContract,
        Self::UnverifiedCallee,
        Self::NotInductive,
        Self::UnenumeratedParameter,
        Self::ToolchainUnavailable,
        Self::TargetUnsupported,
        Self::EmptyDomain,
        Self::IdleEnsures,
    ];

    /// The permanent machine identifier, independent of severity and wording.
    pub fn name(self) -> &'static str {
        match self {
            Self::SourceRejected => "ACC0001",
            Self::ObligationRefuted => "ACC0002",
            Self::ObligationUndecided => "ACC0003",
            Self::ObligationUnsupported => "ACC0004",
            Self::ExampleFailed => "ACC0005",
            Self::OpenCase => "ACC0006",
            Self::SurvivingMutant => "ACC0007",
            Self::MutationIncomplete => "ACC0008",
            Self::SolverUnavailable => "ACC0009",
            Self::OpennessUndecided => "ACC0010",
            Self::InputUnavailable => "ACC0011",
            Self::NoEvidence => "ACC0012",
            Self::WeakCalleeContract => "ACC0013",
            Self::UnverifiedCallee => "ACC0014",
            Self::NotInductive => "ACC0015",
            Self::UnenumeratedParameter => "ACC0016",
            Self::ToolchainUnavailable => "ACC0017",
            Self::TargetUnsupported => "ACC0018",
            Self::EmptyDomain => "ACC0019",
            Self::IdleEnsures => "ACC0020",
        }
    }

    /// A routing hint, never authority to approve or weaken a specification.
    pub fn action(self) -> &'static str {
        match self {
            Self::SourceRejected => "repair_source",
            Self::ObligationRefuted => "inspect_counterexample",
            Self::ObligationUndecided | Self::OpennessUndecided => "inspect_solver",
            Self::ObligationUnsupported | Self::TargetUnsupported => "report_unsupported",
            Self::ExampleFailed => "inspect_example",
            Self::OpenCase | Self::SurvivingMutant | Self::EmptyDomain | Self::IdleEnsures => {
                "review_specification"
            }
            Self::MutationIncomplete => "inspect_strength_limits",
            Self::SolverUnavailable | Self::InputUnavailable | Self::ToolchainUnavailable => {
                "repair_environment"
            }
            Self::NoEvidence => "add_checks",
            Self::WeakCalleeContract => "strengthen_callee_contract",
            Self::UnverifiedCallee => "verify_callee",
            Self::NotInductive => "add_helper_invariant",
            Self::UnenumeratedParameter => "bound_parameter",
        }
    }
}
