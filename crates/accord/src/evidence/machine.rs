//! A machine's evidence. Its inits, events and observers are checked as
//! functions that read the machine's state, with its invariants assumed.
//! The solvers decide each obligation; where one is refuted from a state,
//! the explorer decides whether a run from an init reaches it. The machine
//! is proved only by the solvers, and refuted only by a replayed run.

use super::outcome_of;
use crate::explore::{self, Exploration as Explored, Member, Step, Trace};
use crate::interpret;
use crate::obligation::{self, Claim, Obligation};
use crate::syntax::{Machine, Program, Role};
use crate::{
    Definition, DefinitionKind, ExampleRun, Exploration, Inputs, ObligationKind, Outcome,
    Refutation, Run, Solvers, Standing, TraceStep, Verdict, identity,
};

/// What checking a machine established, short of its standing.
pub(super) struct Checked {
    pub verdicts: Vec<Verdict>,
    pub runs: Vec<ExampleRun>,
    pub definition: Definition,
    /// The functions of the program, not of the machine, that its members call.
    pub callees: Vec<String>,
}

/// The program as the machine's members see it: its functions, and the
/// machine's observers as functions known by their contracts, without the
/// invariants they assume.
fn callee_view(program: &Program, machine: &Machine) -> Program {
    Program {
        runtime_types: program.runtime_types.clone(),
        enums: program.enums.clone(),
        records: program.records.clone(),
        functions: machine.functions(&program.functions),
        machines: Vec::new(),
        examples: Vec::new(),
        machine_examples: Vec::new(),
    }
}

/// A run as steps in source terms: each call with its arguments, and the
/// state it leaves.
fn steps(units: &[identity::Unit], trace: &Trace, last: bool) -> Vec<TraceStep> {
    let step = |step: &Step| {
        let unit = &units[step.member];
        let function = unit.source;
        let state = function.machine.map_or(0, |m| m.state);
        let own = &function.params[state..];
        let args: Vec<String> = own
            .iter()
            .zip(&step.args)
            .map(|((name, _), value)| {
                if own.len() == 1 {
                    unit.source_of(value)
                } else {
                    format!("{name}: {}", unit.source_of(value))
                }
            })
            .collect();
        TraceStep {
            call: format!("{}({})", function.name, args.join(", ")),
            state: step.state.as_ref().map(|values| {
                function.params[..state]
                    .iter()
                    .zip(values)
                    .map(|((name, _), value)| (name.clone(), unit.source_of(value)))
                    .collect()
            }),
        }
    };
    trace
        .path
        .iter()
        .chain(last.then_some(&trace.last))
        .map(step)
        .collect()
}

/// The arguments of `step`, as inputs in source terms.
fn arguments(unit: &identity::Unit, step: &Step) -> Inputs {
    let function = unit.source;
    let state = function.machine.map_or(0, |m| m.state);
    function.params[state..]
        .iter()
        .zip(&step.args)
        .map(|((name, _), value)| (name.clone(), unit.source_of(value)))
        .collect()
}

/// The source names of the member's own parameters at `positions`.
fn own_names(unit: &identity::Unit, positions: &[usize]) -> Vec<String> {
    let state = unit.source.machine.map_or(0, |m| m.state);
    positions
        .iter()
        .map(|&position| unit.source.params[state + position].0.clone())
        .collect()
}

/// Without the placeholders an init has for the state it doesn't read.
fn own_only(unit: &identity::Unit, inputs: Inputs) -> Inputs {
    let state = unit.source.machine.map_or(0, |m| m.state);
    let fields: Vec<&String> = unit.source.params[..state].iter().map(|(n, _)| n).collect();
    inputs
        .into_iter()
        .filter(|(name, _)| !fields.contains(&name))
        .collect()
}

fn unreached(explored: &Explored) -> String {
    format!(
        "no run from an init was found to a state that allows it: {} explored, {}",
        crate::receipt::states(explored.states),
        if explored.complete {
            "every one of them"
        } else {
            "but not every state, or every way to move from one, could be"
        }
    )
}

/// What the solvers decided of an obligation, before the explorer: its
/// outcome, whether it came from the ledger, and for an init, the run of one
/// step that breaks it.
struct Solved {
    outcome: Outcome,
    reused: bool,
    started: Option<Step>,
}

/// What deciding a machine's obligations draws on.
struct Context<'a> {
    units: &'a [identity::Unit<'a>],
    members: &'a [Member<'a>],
    solvers: &'a Solvers,
}

impl Context<'_> {
    fn role(&self, m: usize) -> Role {
        self.units[m]
            .source
            .machine
            .map_or(Role::Observer, |x| x.role)
    }

    /// Whether the explorer, rather than the solvers, first decides `ob`:
    /// an event's `allowed`, which needs a state that allows it.
    fn explored_first(&self, m: usize, ob: &Obligation) -> bool {
        self.role(m) == Role::Event && matches!(ob.claim, Claim::Allowed)
    }

    /// The solvers' outcome of the obligation `ob` of member `m`.
    fn solve(&self, m: usize, ob: &Obligation) -> Solved {
        let unit = &self.units[m];
        let (outcome, reused) = super::decide_body(unit, || {
            self.solvers.decide_calls(
                &ob.script,
                &unit.callee_bodies,
                &ob.params,
                ob.polarity,
                |model| interpret::replay(ob, model),
            )
        });
        // An init that breaks an invariant is a run of one step.
        let started = match (&ob.claim, &outcome) {
            (
                Claim::Invariants,
                Outcome::Refuted {
                    evidence: Refutation::Counterexample(model),
                },
            ) if self.role(m) == Role::Init => explore::start(self.members, m, model),
            _ => None,
        };
        Solved {
            outcome: outcome_of(unit, ob, outcome),
            reused,
            started,
        }
    }

    /// Whether only a run from an init can settle `ob`, of member `m`: a
    /// claim about a state the solvers refuted from one no run may reach, or,
    /// cross-checking, any claim about a state.
    fn needs_run(&self, m: usize, ob: &Obligation, solved: &Solved) -> bool {
        self.role(m) != Role::Init
            && explore::searchable(ob)
            && solved.started.is_none()
            && (self.solvers.cross_checks()
                || matches!(
                    solved.outcome,
                    Outcome::Refuted {
                        evidence: Refutation::Counterexample(_)
                    }
                ))
    }
}

/// How an obligation is settled once the explorer has run.
struct Settle<'a> {
    context: &'a Context<'a>,
    explored: &'a Explored,
}

impl Settle<'_> {
    fn note(&self, trace: Option<Vec<TraceStep>>) -> Exploration {
        Exploration {
            states: self.explored.states,
            complete: self.explored.complete,
            stopped: self.explored.stopped,
            calls: self.explored.calls,
            sampled: self.explored.sampled.clone(),
            trace,
        }
    }

    /// The outcome of the obligation `ob`, the `o`th of member `m`, from
    /// what the solvers decided of it, whether it came from the ledger, and
    /// what exploring the states covered if it was consulted.
    fn decide(
        &self,
        m: usize,
        o: usize,
        ob: &Obligation,
        solved: Option<Solved>,
    ) -> (Outcome, bool, Option<Exploration>) {
        let Context { units, members, .. } = self.context;
        let unit = &units[m];
        let role = self.context.role(m);
        let allowed = matches!(ob.claim, Claim::Allowed);
        if self.context.explored_first(m, ob)
            && let Some(trace) = self
                .explored
                .allowed
                .get(&m)
                .filter(|trace| explore::confirms(members, m, None, trace))
        {
            let proved = Outcome::Proved {
                witness: Some(arguments(unit, &trace.last)),
            };
            return (
                proved,
                false,
                Some(self.note(Some(steps(units, trace, true)))),
            );
        }
        let Solved {
            outcome,
            reused,
            started,
        } = solved.unwrap_or_else(|| self.context.solve(m, ob));
        if let Some(last) = started {
            let trace = Trace {
                path: Vec::new(),
                last,
            };
            let refuted = Outcome::Refuted {
                evidence: Refutation::Trace(steps(units, &trace, true)),
            };
            return (refuted, false, None);
        }
        let from_state =
            role != Role::Init && !allowed && ob.polarity == obligation::Polarity::Universal;
        let failure = self
            .explored
            .failures
            .get(&(m, o))
            .filter(|trace| from_state && explore::confirms(members, m, Some(ob), trace));
        // A run that breaks it refutes it, whatever else the solvers say;
        // if they proved it, they proved it from the contract of a function
        // the run calls, or something is wrong.
        if let Some(trace) = failure {
            let outcome = match outcome {
                Outcome::Proved { .. } => Outcome::Undecided {
                    reason: "the solvers proved it, but a run from an init breaks it".to_string(),
                },
                _ => Outcome::Refuted {
                    evidence: Refutation::Trace(steps(units, trace, true)),
                },
            };
            return (outcome, false, Some(self.note(None)));
        }
        let outcome = match (role, outcome) {
            (Role::Event, Outcome::Proved { .. }) if allowed => Outcome::Undecided {
                reason: unreached(self.explored),
            },
            (Role::Init, Outcome::Proved { witness: Some(w) }) => Outcome::Proved {
                witness: Some(own_only(unit, w)),
            },
            (
                Role::Init,
                Outcome::Refuted {
                    evidence: Refutation::Counterexample(inputs),
                },
            ) => Outcome::Refuted {
                evidence: Refutation::Counterexample(own_only(unit, inputs)),
            },
            (
                _,
                Outcome::Refuted {
                    evidence: Refutation::Counterexample(inputs),
                },
            ) if from_state => Outcome::NotInductive {
                inputs,
                unenumerated: own_names(unit, &explore::unenumerated(&members[m])),
            },
            (_, other) => other,
        };
        let consulted =
            role == Role::Event && allowed || matches!(outcome, Outcome::NotInductive { .. });
        // What the explorer turned into another outcome isn't the ledger's.
        let reused = reused
            && !matches!(
                outcome,
                Outcome::NotInductive { .. } | Outcome::Undecided { .. }
            );
        (outcome, reused, consulted.then(|| self.note(None)))
    }
}

/// Checks `machine`: every obligation of its members and each of its
/// examples.
pub(super) fn check(program: &Program, machine: &Machine, solvers: &Solvers) -> Checked {
    let view = callee_view(program, machine);
    let units: Vec<identity::Unit> = machine
        .members()
        .map(|member| identity::unit(&view, member))
        .collect();
    let obligations: Vec<Vec<Obligation>> = units
        .iter()
        .map(|unit| obligation::unit_obligations(&unit.program))
        .collect();
    let members: Vec<Member> = units
        .iter()
        .zip(&obligations)
        .map(|(unit, obligations)| Member { unit, obligations })
        .collect();
    let hash = identity::hash(
        &units
            .iter()
            .map(|unit| unit.hash.as_str())
            .collect::<Vec<_>>()
            .join(" "),
    );
    let context = Context {
        units: &units,
        members: &members,
        solvers,
    };
    // The solvers go first; the explorer then answers only what they leave
    // to a run from an init.
    let mut solved: Vec<Vec<Option<Solved>>> = Vec::new();
    let mut questions = explore::Questions::default();
    for (m, obligations) in obligations.iter().enumerate() {
        let mut row = Vec::new();
        for (o, ob) in obligations.iter().enumerate() {
            if context.explored_first(m, ob) {
                questions.allowed.push(m);
                row.push(None);
                continue;
            }
            let decided = context.solve(m, ob);
            if context.needs_run(m, ob, &decided) {
                questions.failures.push((m, o));
            }
            row.push(Some(decided));
        }
        solved.push(row);
    }
    let explored = explore::explore(&members, &questions);
    let settle = Settle {
        context: &context,
        explored: &explored,
    };
    let mut verdicts = Vec::new();
    for (m, (obligations, row)) in obligations.iter().zip(solved).enumerate() {
        for (o, (ob, decided)) in obligations.iter().zip(row).enumerate() {
            let (outcome, reused, exploration) = settle.decide(m, o, ob, decided);
            verdicts.push(Verdict {
                kind: match ob.claim {
                    Claim::Ensures(_) => ObligationKind::Postcondition,
                    Claim::Covered => ObligationKind::Coverage,
                    Claim::Reaches(_) => ObligationKind::RowReachability,
                    Claim::InRange { .. } | Claim::Fits { .. } => ObligationKind::Overflow,
                    Claim::Requires { .. } => ObligationKind::Precondition,
                    Claim::InBounds { .. } => ObligationKind::Bounds,
                    Claim::Decreases { .. } => ObligationKind::Termination,
                    Claim::Depth { .. } => ObligationKind::StackDepth,
                    Claim::Invariants => ObligationKind::Invariant,
                    Claim::Allowed => ObligationKind::Allowed,
                },
                outcome,
                function: machine.name.clone(),
                key: identity::hash(&ob.script),
                definition: hash.clone(),
                reused,
                clause: ob.clause.clone(),
                line: ob.line,
                exploration,
                parameters: units[m].source.params.clone(),
            });
        }
    }
    let functions: Vec<&str> = machine.observers.iter().map(|f| f.name.as_str()).collect();
    let mut callees: Vec<String> = Vec::new();
    for name in units.iter().flat_map(|unit| unit.callees.iter()) {
        if !functions.contains(&name.as_str()) && !callees.contains(name) {
            callees.push(name.clone());
        }
    }
    let runs = program
        .machine_examples
        .iter()
        .filter(|example| example.machine == machine.name)
        .map(|example| ExampleRun {
            function: machine.name.clone(),
            text: example.text.clone(),
            line: example.line,
            run: match interpret::run_machine(example, machine, &view.functions) {
                Ok(()) => Run::Passed,
                Err(reason) => Run::Failed { reason },
            },
        })
        .collect();
    let mut enums: Vec<(String, Vec<String>)> = Vec::new();
    for unit in &units {
        for e in unit.source_enums() {
            if !enums.contains(&e) {
                enums.push(e);
            }
        }
    }
    let definition = Definition {
        kind: DefinitionKind::Machine,
        name: machine.name.clone(),
        intent: machine.intent.clone(),
        line: machine.line,
        params: machine.state.clone(),
        result_type: None,
        effects: Vec::new(),
        specification: machine
            .invariants
            .iter()
            .filter(|c| !c.helper)
            .map(|c| (c.line, c.text.clone()))
            .collect(),
        support: machine
            .invariants
            .iter()
            .filter(|c| c.helper)
            .map(|c| (c.line, c.text.clone()))
            .collect(),
        enums,
        file: None,
        hash,
        standing: Standing::Unverified,
        unverified_callees: Vec::new(),
        unverified_specs: Vec::new(),
        runtime_callees: Vec::new(),
        measures_text: units
            .iter()
            .any(|unit| obligation::takes_text_length(&unit.program)),
        assumes_decimal_length: units
            .iter()
            .any(|unit| obligation::takes_decimal(&unit.program)),
    };
    Checked {
        verdicts,
        runs,
        definition,
        callees,
    }
}
