//! Several events of a machine in one script, for the tiered experiment in
//! `docs/design/measurements/2026-12-30-tiered-machine-experiment`.
//!
//! An obligation of a machine reads one state. Here each init and event
//! becomes a few named definitions over a state and its own parameters: when
//! it is allowed, when it runs without failing, and each field it leaves. A
//! run is those definitions applied to one state after another.
//!
//! Step 0 of a run is its init; step `i` is an event that takes state `i` to
//! state `i + 1`. A state is bad when it breaks an invariant or allows an
//! event that then fails: its arithmetic leaves its type or no row of its
//! table holds.

use super::calls::apply;
use super::operations::{body_operations, range_assumption};
use super::smt::{all, data_definitions, ending, fits, next_terms, sort, term, value};
use crate::syntax::{Body, ClauseKind, Expr, Function, Program, Role, Type};

/// An init or event, as the scripts know it.
struct Member {
    init: bool,
    /// The sorts of its own parameters, by position.
    own: Vec<String>,
}

/// A machine whose runs can be written as scripts.
pub(crate) struct Unrolled {
    definitions: String,
    /// Each field's sort, and what its type assumes of it, if anything.
    fields: Vec<(String, Type)>,
    ranges: Vec<Option<String>>,
    /// By the member's place in the machine; `None` for an observer.
    members: Vec<Option<Member>>,
}

/// The constant that says which member takes a run's step.
pub(crate) fn choice(step: usize) -> String {
    format!("u!c{step}")
}

/// The constant for a member's own parameter at a run's step.
pub(crate) fn argument(step: usize, member: usize, own: usize) -> String {
    format!("u!x{step}!{member}!{own}")
}

fn field(state: usize, index: usize) -> String {
    format!("u!s{state}!{index}")
}

/// Whether the scripts model every part of `expr`. A list of what they do
/// model, so that a new expression is refused until it is considered.
fn models(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Bool(_)
            | Expr::Int(..)
            | Expr::Name(..)
            | Expr::Variant(..)
            | Expr::Not(_)
            | Expr::Binary(..)
            | Expr::If(..)
            | Expr::Let(..)
            | Expr::Arith(..)
            | Expr::Neg(..)
            | Expr::Next(..)
    ) && expr.children().into_iter().all(models)
}

fn plain(ty: &Type, program: &Program) -> bool {
    match ty {
        Type::Bool | Type::Int(_) => true,
        Type::Enum(name) => program
            .enums
            .iter()
            .any(|e| e.name == *name && !e.has_fields()),
        _ => false,
    }
}

/// Adds the lines of `declared` that `out` lacks. Each member numbers the
/// enums it uses on its own, so one name can stand for two enums.
fn merge(out: &mut Vec<String>, declared: &str) -> Result<(), String> {
    let name = |line: &str| line.split_whitespace().nth(1).map(str::to_string);
    for line in declared.lines() {
        if out.iter().any(|known| known == line) {
            continue;
        }
        if out.iter().any(|known| name(known) == name(line)) {
            return Err("two events number their enums differently".to_string());
        }
        out.push(line.to_string());
    }
    Ok(())
}

impl Unrolled {
    /// The machine whose inits, events and observers are `members`, each
    /// normalized, with the program it is normalized in; or what of it the
    /// scripts don't model.
    pub fn new(members: &[(&Function, &Program)]) -> Result<Unrolled, String> {
        let mut declarations = Vec::new();
        let mut definitions = String::new();
        let mut state: Option<(Vec<(String, Type)>, String)> = None;
        let mut out = Vec::new();
        for (m, (function, program)) in members.iter().enumerate() {
            let Some(member) = function.machine.filter(|x| x.role != Role::Observer) else {
                out.push(None);
                continue;
            };
            let unsupported = |what: &str| Err(format!("`{}` {what}", function.name));
            if member.state == 0 {
                return Err("the state has no fields".to_string());
            }
            if !program.records.is_empty() || !program.runtime_types.is_empty() {
                return unsupported("uses a type the prototype doesn't model");
            }
            if !function.params.iter().all(|(_, ty)| plain(ty, program)) {
                return unsupported("takes a value the prototype doesn't model");
            }
            let body = match &function.body {
                Body::Expr(body) => models(body),
                Body::Decide(rows, _) => rows
                    .iter()
                    .all(|row| row.condition.as_ref().is_none_or(models) && models(&row.result)),
                Body::Runtime | Body::Fold(_) => false,
            };
            if !body || !function.clauses.iter().all(|c| models(&c.expr)) {
                return unsupported("uses an expression the prototype doesn't model");
            }
            merge(&mut declarations, &data_definitions(program))?;

            let (fields, own) = function.params.split_at(member.state);
            let clauses = |kind| {
                all(
                    "and",
                    function
                        .clauses
                        .iter()
                        .filter(|c| c.kind == kind)
                        .map(|c| term(&c.expr))
                        .collect(),
                    "true",
                )
            };
            let formals = |params: &[(String, Type)]| {
                params
                    .iter()
                    .map(|(name, ty)| format!("({name} {})", sort(ty)))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let this = (fields.to_vec(), clauses(ClauseKind::Invariant));
            match &state {
                Some(known) if *known != this => {
                    return Err("two events read the state differently".to_string());
                }
                Some(_) => {}
                None => {
                    definitions += &format!(
                        "(define-fun u!good ({}) Bool {})\n",
                        formals(fields),
                        this.1
                    );
                    state = Some(this);
                }
            }

            let init = member.role == Role::Init;
            let params = formals(if init { own } else { &function.params });
            let mut allowed: Vec<String> = own
                .iter()
                .filter_map(|(name, ty)| fits(name, ty, program))
                .collect();
            allowed.push(clauses(ClauseKind::Requires));
            let mut runs = Vec::new();
            for operation in &body_operations(function) {
                match range_assumption(operation) {
                    Some(fact) => runs.push(fact),
                    None => return unsupported("runs an operation the prototype doesn't model"),
                }
            }
            runs.extend(value(function).1);
            definitions += &format!(
                "(define-fun u!on{m} ({params}) Bool {})\n(define-fun u!ok{m} ({params}) Bool {})\n",
                all("and", allowed, "true"),
                all("and", runs, "true"),
            );
            for (index, next) in next_terms(function).into_iter().enumerate() {
                definitions += &format!(
                    "(define-fun u!next{m}!{index} ({params}) {} {next})\n",
                    sort(&fields[index].1)
                );
            }
            out.push(Some(Member {
                init,
                own: own.iter().map(|(_, ty)| sort(ty)).collect(),
            }));
        }
        let Some((fields, _)) = state else {
            return Err("the machine has no init".to_string());
        };
        let program = members[0].1;
        Ok(Unrolled {
            definitions: format!(
                "(set-option :produce-models true)\n(set-logic ALL)\n{}\n{definitions}",
                declarations.join("\n")
            ),
            ranges: fields
                .iter()
                .enumerate()
                .map(|(index, (_, ty))| fits(&field(1, index), ty, program))
                .collect(),
            fields,
            members: out,
        })
    }

    fn state(&self, at: usize) -> Vec<String> {
        (0..self.fields.len())
            .map(|index| field(at, index))
            .collect()
    }

    /// The members that can take `step`, with the constants each reads.
    fn takers(&self, step: usize) -> impl Iterator<Item = (usize, Vec<String>)> + '_ {
        self.members.iter().enumerate().filter_map(move |(m, x)| {
            let member = x.as_ref().filter(|member| member.init == (step == 0))?;
            let mut reads = if step == 0 {
                Vec::new()
            } else {
                self.state(step)
            };
            reads.extend((0..member.own.len()).map(|own| argument(step, m, own)));
            Some((m, reads))
        })
    }

    /// The constants that say how `step` is taken, each with its sort.
    fn taken(&self, step: usize) -> Vec<(String, String)> {
        let mut out = vec![(choice(step), "Int".to_string())];
        for (m, member) in self.members.iter().enumerate() {
            if let Some(member) = member.as_ref().filter(|x| x.init == (step == 0)) {
                out.extend(
                    member
                        .own
                        .iter()
                        .enumerate()
                        .map(|(own, sort)| (argument(step, m, own), sort.clone())),
                );
            }
        }
        out
    }

    /// That some member is allowed at `step`, runs, and leaves the next state.
    fn moves(&self, step: usize) -> String {
        let ways = self
            .takers(step)
            .map(|(m, reads)| {
                let mut parts = vec![
                    format!("(= {} {m})", choice(step)),
                    apply(&format!("u!on{m}"), reads.clone()),
                    apply(&format!("u!ok{m}"), reads.clone()),
                ];
                parts.extend((0..self.fields.len()).map(|index| {
                    format!(
                        "(= {} {})",
                        field(step + 1, index),
                        apply(&format!("u!next{m}!{index}"), reads.clone())
                    )
                }));
                all("and", parts, "true")
            })
            .collect();
        all("or", ways, "false")
    }

    /// That some member is allowed at `step` and fails when it runs.
    fn fails(&self, step: usize) -> String {
        let ways = self
            .takers(step)
            .map(|(m, reads)| {
                format!(
                    "(and (= {} {m}) {} (not {}))",
                    choice(step),
                    apply(&format!("u!on{m}"), reads.clone()),
                    apply(&format!("u!ok{m}"), reads)
                )
            })
            .collect();
        all("or", ways, "false")
    }

    fn good(&self, at: usize) -> String {
        apply("u!good", self.state(at))
    }

    fn bad(&self, at: usize) -> String {
        format!("(or (not {}) {})", self.good(at), self.fails(at))
    }

    fn declare_states(&self, states: std::ops::RangeInclusive<usize>) -> String {
        states
            .flat_map(|at| {
                self.fields.iter().enumerate().map(move |(index, (_, ty))| {
                    format!("(declare-const {} {})\n", field(at, index), sort(ty))
                })
            })
            .collect()
    }

    fn declare_steps(&self, steps: std::ops::RangeInclusive<usize>) -> String {
        steps
            .flat_map(|step| self.taken(step))
            .map(|(name, sort)| format!("(declare-const {name} {sort})\n"))
            .collect()
    }

    /// Asks for a run of exactly `events` events after its init that ends in
    /// a bad state, or for `events` 0, an init that fails too; with the names
    /// that give the run.
    pub fn base(&self, events: usize) -> (String, Vec<String>) {
        let last = events + 1;
        let mut run: Vec<String> = (0..=events).map(|step| self.moves(step)).collect();
        run.push(self.bad(last));
        let mut claim = all("and", run, "true");
        if events == 0 {
            claim = format!("(or {} {claim})", self.fails(0));
        }
        let names: Vec<String> = (0..=last)
            .flat_map(|step| self.taken(step))
            .map(|(name, _)| name)
            .collect();
        let script = format!(
            "{}{}{}(assert {claim})\n{}",
            self.definitions,
            self.declare_states(1..=last),
            self.declare_steps(0..=last),
            ending(&names)
        );
        (script, names)
    }

    /// Asks for `k` good states, each an event after the one before, then an
    /// event to a bad one, from anywhere. The states differ pairwise: the
    /// shortest run to a bad state never repeats one.
    pub fn step(&self, k: usize) -> String {
        let mut claims: Vec<String> = self.ranges.iter().flatten().cloned().collect();
        for at in 1..=k {
            claims.push(self.good(at));
            claims.push(self.moves(at));
        }
        for left in 1..=k + 1 {
            for right in left + 1..=k + 1 {
                let same = (0..self.fields.len())
                    .map(|index| format!("(= {} {})", field(left, index), field(right, index)))
                    .collect();
                claims.push(format!("(not {})", all("and", same, "true")));
            }
        }
        claims.push(self.bad(k + 1));
        format!(
            "{}{}{}(assert {})\n(check-sat)\n",
            self.definitions,
            self.declare_states(1..=k + 1),
            self.declare_steps(1..=k + 1),
            all("and", claims, "true"),
        )
    }

    /// Asks for an init that is allowed and runs, with the names that give it.
    pub fn starts(&self) -> (String, Vec<String>) {
        let names: Vec<String> = self.taken(0).into_iter().map(|(name, _)| name).collect();
        let script = format!(
            "{}{}{}(assert {})\n{}",
            self.definitions,
            self.declare_states(1..=1),
            self.declare_steps(0..=0),
            self.moves(0),
            ending(&names)
        );
        (script, names)
    }
}
