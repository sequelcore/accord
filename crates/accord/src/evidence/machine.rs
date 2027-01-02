//! A machine's evidence. Its inits, events and observers are checked as
//! functions that read the machine's state, with its invariants assumed.
//! The solvers decide each obligation; where one is refuted from a state,
//! the explorer decides whether a run from an init reaches it. The machine
//! is proved only by the solvers, and refuted only by a replayed run.

use super::outcome_of;
use crate::explore::{self, Member, Search, Step, Trace};
use crate::interpret::{self, Value};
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
pub(crate) fn callee_view(program: &Program, machine: &Machine) -> Program {
    Program {
        runtime_types: program.runtime_types.clone(),
        enums: program.enums.clone(),
        records: program.records.clone(),
        functions: machine.functions(&program.functions),
        machines: Vec::new(),
        examples: Vec::new(),
        machine_examples: Vec::new(),
        ..Default::default()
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

/// Names as prose: "`a`", "`a` and `b`", "`a`, `b` and `c`".
fn prose(names: &[String]) -> String {
    let quoted: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    match quoted.as_slice() {
        [rest @ .., last] if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => quoted.concat(),
    }
}

/// Why no run shows that the event `m` is allowed, with what of a large one
/// was tried.
fn unreached(unit: &identity::Unit, m: usize, search: &Search) -> String {
    let covered = format!(
        "no run from an init was found to a state that allows it: {} explored, {}",
        crate::receipt::states(search.found.states),
        if search.found.complete {
            "every one of them"
        } else {
            "but not every state, or every way to move from one, could be"
        }
    );
    let Some((combinations, tried)) = search.proposed(m) else {
        return covered;
    };
    let state = unit.source.machine.map_or(0, |m| m.state);
    let own: Vec<usize> = (0..unit.source.params.len() - state).collect();
    format!(
        "{covered}; {} have {}{combinations} combinations, too many to try each, \
         and `{}` was tried on {} of them in each state",
        prose(&own_names(unit, &own)),
        if combinations == u128::MAX {
            "at least "
        } else {
            ""
        },
        unit.source.name,
        tried,
    )
}

/// What the solvers decided of an obligation, before the explorer: its
/// outcome, whether it came from the ledger, the arguments of the state it
/// gave, if any, and for an init, the run of one step that breaks it.
struct Solved {
    outcome: Outcome,
    reused: bool,
    args: Option<Vec<Value>>,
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

    /// Solve a batch in member and obligation order.
    fn solve(&self, jobs: &[(usize, usize)]) -> Vec<Solved> {
        let obligation = |&(m, o): &(usize, usize)| &self.members[m].obligations[o];
        self.solvers.decide_batch(
            jobs,
            |job| {
                let ob = obligation(job);
                (ob.polarity, &ob.script)
            },
            |job, script| {
                let (m, _) = *job;
                let ob = obligation(job);
                let unit = &self.units[m];
                let (outcome, reused) = super::decide_body(unit, || {
                    self.solvers.decide_enumerating(
                        script,
                        &unit.callee_bodies,
                        &ob.params,
                        ob.polarity,
                        |model| interpret::replay(ob, model),
                        None,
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
                    args: self.arguments(m, &outcome),
                    outcome: outcome_of(unit, ob, outcome),
                    reused,
                    started,
                }
            },
        )
    }

    /// The arguments of the input the solvers gave member `m`, if any.
    fn arguments(&self, m: usize, outcome: &Outcome) -> Option<Vec<Value>> {
        match outcome {
            Outcome::Proved {
                witness: Some(model),
            }
            | Outcome::Refuted {
                evidence: Refutation::Counterexample(model),
            } => explore::arguments(&self.members[m], model),
            _ => None,
        }
    }

    /// Arguments for the large member `m` that answer its obligation `o` in a
    /// state `search` reached, if the solvers find any. Finding none shows
    /// nothing: they are asked about some of the states only.
    fn suggest(&self, search: &Search, m: usize, o: usize) -> Option<Vec<Value>> {
        let program = search.pinned(m)?;
        let obligations = obligation::unit_obligations(&program);
        let ob = obligations
            .get(o)
            .filter(|ob| ob.clause == self.members[m].obligations[o].clause)?;
        let unit = &self.units[m];
        let (outcome, _) = super::decide_body(unit, || {
            self.solvers.decide_calls(
                &ob.script,
                &unit.callee_bodies,
                &ob.params,
                ob.polarity,
                |model| interpret::replay(ob, model),
            )
        });
        self.arguments(m, &outcome)
    }

    /// Goes on with `search` on the arguments the solvers gave in `solved`,
    /// then, while that leaves one of `questions` open, on those they give for
    /// the states it reached.
    fn guide(
        &self,
        search: &mut Search,
        solved: &[Vec<Option<Solved>>],
        questions: &[(usize, usize)],
    ) {
        let given = |m: usize, o: usize| solved[m][o].as_ref().and_then(|s| s.args.as_ref());
        let models = (0..solved.len())
            .filter(|&m| search.proposed(m).is_some())
            .flat_map(|m| {
                (0..solved[m].len()).filter_map(move |o| Some((m, given(m, o)?.clone())))
            });
        search.propose(models.collect());
        // Without new states, the next round would ask the same queries.
        for _ in questions {
            let suggested: Vec<_> = questions
                .iter()
                .filter(|&&(m, o)| search.open(m, o) && given(m, o).is_some())
                .filter_map(|&(m, o)| Some((m, self.suggest(search, m, o)?)))
                .collect();
            if suggested.is_empty() {
                break;
            }
            let previous = search.found.states;
            search.propose(suggested);
            if search.found.states == previous {
                break;
            }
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
struct Settle<'a, 's> {
    context: &'a Context<'a>,
    search: &'s Search<'s, 'a>,
}

impl Settle<'_, '_> {
    fn note(&self, trace: Option<Vec<TraceStep>>) -> Exploration {
        Exploration {
            states: self.search.found.states,
            complete: self.search.found.complete,
            stopped: self.search.found.stopped,
            calls: self.search.found.calls,
            sampled: self.search.found.sampled.clone(),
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
        let Some(Solved {
            outcome,
            reused,
            started,
            ..
        }) = solved
        else {
            // Only an event with a confirmed run skips the solvers.
            let trace = &self.search.found.allowed[&m];
            let proved = Outcome::Proved {
                witness: Some(arguments(unit, &trace.last)),
            };
            return (
                proved,
                false,
                Some(self.note(Some(steps(units, trace, true)))),
            );
        };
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
            .search
            .found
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
                reason: unreached(unit, m, self.search),
            },
            (Role::Event, Outcome::Refuted { .. })
                if allowed && self.search.found.allowed.contains_key(&m) =>
            {
                Outcome::Undecided {
                    reason: "the solvers found no state that allows it, but a run from an init \
                             reaches one"
                        .to_string(),
                }
            }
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

pub(crate) fn member_hash(units: &[identity::Unit<'_>]) -> String {
    identity::hash(
        &units
            .iter()
            .map(|unit| unit.hash.as_str())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// Checks `machine`: every obligation of its members and each of its
/// examples.
pub(super) fn check(program: &Program, machine: &Machine, solvers: &Solvers) -> Checked {
    let view = callee_view(program, machine);
    let units = identity::members(&view, machine);
    let obligations: Vec<Vec<Obligation>> = units
        .iter()
        .map(|unit| obligation::unit_obligations(&unit.program))
        .collect();
    let members: Vec<Member> = units
        .iter()
        .zip(&obligations)
        .map(|(unit, obligations)| Member { unit, obligations })
        .collect();
    let hash = member_hash(&units);
    let context = Context {
        units: &units,
        members: &members,
        solvers,
    };
    // The solvers go first; the explorer then answers only what they leave
    // to a run from an init.
    let mut solved: Vec<Vec<Option<Solved>>> = obligations
        .iter()
        .map(|row| row.iter().map(|_| None).collect())
        .collect();
    let mut questions = explore::Questions::default();
    let mut jobs = Vec::new();
    let mut events = Vec::new();
    for (m, row) in obligations.iter().enumerate() {
        for (o, ob) in row.iter().enumerate() {
            if context.explored_first(m, ob) {
                questions.allowed.push(m);
                events.push((m, o));
            } else {
                jobs.push((m, o));
            }
        }
    }
    for (&(m, o), decided) in jobs.iter().zip(context.solve(&jobs)) {
        if context.needs_run(m, &obligations[m][o], &decided) {
            questions.failures.push((m, o));
        }
        solved[m][o] = Some(decided);
    }
    let mut search = explore::explore(&members, &questions);
    let confirmed = |search: &Search, m: usize| {
        let trace = search.found.allowed.get(&m);
        trace.is_some_and(|trace| explore::confirms(&members, m, None, trace))
    };
    // Only ask about events the explorer couldn't confirm. These queries
    // may reuse the first batch's evidence, and precede the next machine.
    events.retain(|&(m, _)| !confirmed(&search, m));
    for (&(m, o), decided) in events.iter().zip(context.solve(&events)) {
        solved[m][o] = Some(decided);
    }
    let asked: Vec<(usize, usize)> = events.iter().chain(&questions.failures).copied().collect();
    context.guide(&mut search, &solved, &asked);
    // A run settles an event the solvers only said some state allows.
    for &(m, o) in &events {
        let possible = |s: &Solved| matches!(s.outcome, Outcome::Proved { .. });
        if solved[m][o].as_ref().is_some_and(possible) && confirmed(&search, m) {
            solved[m][o] = None;
        }
    }
    let settle = Settle {
        context: &context,
        search: &search,
    };
    let mut verdicts = Vec::new();
    for (m, (obligations, row)) in obligations.iter().zip(solved).enumerate() {
        for (o, (ob, decided)) in obligations.iter().zip(row).enumerate() {
            let (outcome, reused, exploration) = settle.decide(m, o, ob, decided);
            let mut parameters = super::named_types(&units[m], ob, &outcome);
            if parameters.is_empty() {
                parameters.clone_from(&units[m].source.params);
            }
            verdicts.push(Verdict {
                stand_in: Vec::new(),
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
                parameters,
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
    let mut written_values: Vec<(String, String)> = Vec::new();
    for unit in &units {
        for e in unit.source_enums() {
            if !enums.contains(&e) {
                enums.push(e);
            }
        }
        for value in unit.written_values() {
            if !written_values.contains(&value) {
                written_values.push(value);
            }
        }
    }
    let definition = Definition {
        type_parameters: Vec::new(),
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
        written_values,
        file: None,
        hash,
        standing: Standing::Unverified,
        unverified_callees: Vec::new(),
        unverified_specs: Vec::new(),
        runtime_callees: Vec::new(),
        runtime_dependencies: Vec::new(),
        measures_text: units.iter().any(|unit| unit.measures_text),
        assumes_decimal_length: units.iter().any(|unit| unit.assumes_decimal_length),
    };
    Checked {
        verdicts,
        runs,
        definition,
        callees,
    }
}
