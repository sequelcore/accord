//! Exploring a machine's reachable states, breadth first from every init, so
//! that the traces it finds are the shortest.
//!
//! A trace is what refutes an invariant, or an arithmetic operation, in a
//! state the solvers only reach from outside the machine, and what shows an
//! event is allowed in a state the machine reaches. The explorer runs the
//! machine with the interpreter, in code, and every trace is run again from its
//! init before it is believed ([`replay`]).
//!
//! It explores only to answer [`Questions`]: which state allows each event,
//! and which run breaks each obligation the solvers refuted from a state, or,
//! cross-checking, each they proved. It stops once every question has its
//! run.
//!
//! A parameter is enumerated only when its values are finite and known:
//! `Bool`, an enum, or an integer whose `requires` lists its values or bounds
//! it by literals to at most [`MAX_DOMAIN`] values. A chunk of `Bytes` is
//! tried on a few samples. An init or event with any other parameter isn't
//! explored. Exploration is complete only when it visits every state with
//! every parameter enumerated, short of [`MAX_STATES`] states and
//! [`MAX_CALLS`] calls.
//!
//! A member whose parameters are all enumerated but have more than
//! [`MAX_CALLS`] combinations is *large*. It is tried only on proposals: a few
//! [`corners`], and arguments the solvers suggest. That can find a run, which
//! may not be the shortest, but never shows that there is none: with a large
//! init or event, exploration is never complete.

use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use crate::identity::Unit;
use crate::interpret::{self, Budget, Value};
use crate::obligation::{Claim, Obligation, Polarity};
use crate::solver::checkpoint;
use crate::syntax::{Clause, ClauseKind, Expr, Function, Op, Program, Role, Type, Width};
use crate::{Inputs, Stopped};

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tiers;

/// The most states the explorer keeps.
const MAX_STATES: usize = 100_000;
/// The most calls the runs of one exploration make between them.
const MAX_CALLS: usize = 2_000_000;
/// The most values it enumerates for one integer parameter.
const MAX_DOMAIN: i128 = 1024;
/// The most reached states one question to the solvers names.
const PINNED: usize = 256;

/// An init, event or observer, normalized, with its obligations.
pub(crate) struct Member<'a> {
    pub unit: &'a Unit<'a>,
    pub obligations: &'a [Obligation<'a>],
}

impl Member<'_> {
    /// The normalized function, the first of the unit's.
    pub fn function(&self) -> &Function {
        &self.unit.program.functions[0]
    }

    fn role(&self) -> Role {
        self.function()
            .machine
            .map_or(Role::Observer, |member| member.role)
    }

    /// The names and values of the member's own parameters.
    fn own(&self, args: &[Value]) -> Vec<(String, Value)> {
        let function = self.function();
        let skip = function.machine.map_or(0, |m| m.state);
        function.params[skip..]
            .iter()
            .map(|(name, _)| name.clone())
            .zip(args.iter().cloned())
            .collect()
    }

    /// The values the member runs on in `state`: its fields, then `args`.
    pub fn names(&self, state: Option<&[Value]>, args: &[Value]) -> Vec<(String, Value)> {
        let mut names = state.map_or_else(Vec::new, |s| interpret::fields(self.function(), s));
        names.extend(self.own(args));
        names
    }

    /// The state the member ends in, when it is run in code.
    pub fn run(
        &self,
        state: Option<&[Value]>,
        args: &[Value],
        budget: Option<&Budget>,
    ) -> Result<Vec<Value>, String> {
        let function = self.function();
        let skip = function.machine.map_or(0, |m| m.state);
        for ((name, ty), arg) in function.params[skip..].iter().zip(args) {
            if let (Type::Int(width), Value::Int(n)) = (ty, arg)
                && !(width.min()..=width.max()).contains(n)
            {
                return Err(format!("`{name}` is {n}, which is outside its type"));
            }
        }
        interpret::transition(
            self.function(),
            &self.names(state, args),
            &self.unit.program.functions,
            budget,
        )
    }
}

/// One step of a run: an init or event, its arguments, and the state it
/// leaves, where it leaves one.
#[derive(Clone)]
pub(crate) struct Step {
    pub member: usize,
    pub args: Vec<Value>,
    pub state: Option<Vec<Value>>,
}

/// A run to a state, and what is done in that state: an event or observer,
/// with its arguments.
pub(crate) struct Trace {
    pub path: Vec<Step>,
    pub last: Step,
}

/// What exploring a machine found.
pub(crate) struct Exploration {
    /// The states reached.
    pub states: usize,
    /// Whether every state, and every way to move from it, was visited, with
    /// every parameter enumerated.
    pub complete: bool,
    /// Why the search ended.
    pub stopped: Stopped,
    /// The calls its runs made.
    pub calls: usize,
    /// Each init's or event's parameter tried only on samples, as
    /// `take(chunk)`.
    pub sampled: Vec<String>,
    /// For a member's obligation, by their positions, the shortest trace to a
    /// state where the obligation fails.
    pub failures: HashMap<(usize, usize), Trace>,
    /// For an event, by its position, the shortest trace to a state where its
    /// `requires` hold, with the arguments that make them.
    pub allowed: HashMap<usize, Trace>,
}

struct Node {
    state: Vec<Value>,
    via: (Option<usize>, usize, Vec<Value>),
}

fn path(nodes: &[Node], mut at: usize) -> Vec<Step> {
    let mut steps = Vec::new();
    loop {
        let node = &nodes[at];
        steps.push(Step {
            member: node.via.1,
            args: node.via.2.clone(),
            state: Some(node.state.clone()),
        });
        match node.via.0 {
            Some(parent) => at = parent,
            None => break,
        }
    }
    steps.reverse();
    steps
}

/// The literal an expression is, if it is one.
fn literal(expr: &Expr) -> Option<i128> {
    match expr {
        Expr::Int(n, _) => Some(*n),
        Expr::Neg(inner, _) => literal(inner).map(|n| -n),
        _ => None,
    }
}

fn is(expr: &Expr, name: &str) -> bool {
    matches!(expr, Expr::Name(n, _) if n == name)
}

/// The values a condition lists for `name`: equalities to literals, joined by
/// `or`, or membership in a list of literals.
fn listed(name: &str, condition: &Expr) -> Option<Vec<i128>> {
    match condition {
        Expr::Binary(Op::Or, left, right) => {
            let mut values = listed(name, left)?;
            values.extend(listed(name, right)?);
            Some(values)
        }
        Expr::Binary(Op::Eq, left, right) if is(left, name) => literal(right).map(|n| vec![n]),
        Expr::Binary(Op::Eq, left, right) if is(right, name) => literal(left).map(|n| vec![n]),
        Expr::Binary(Op::In, element, list) if is(element, name) => match &**list {
            Expr::List(items, ..) => items.iter().map(literal).collect(),
            _ => None,
        },
        _ => None,
    }
}

fn conjuncts<'a>(condition: &'a Expr, out: &mut Vec<&'a Expr>) {
    match condition {
        Expr::Binary(Op::And, left, right) => {
            conjuncts(left, out);
            conjuncts(right, out);
        }
        other => out.push(other),
    }
}

/// The operator that reads the same with its sides swapped.
fn flipped(op: Op) -> Option<Op> {
    Some(match op {
        Op::Lt => Op::Gt,
        Op::Le => Op::Ge,
        Op::Gt => Op::Lt,
        Op::Ge => Op::Le,
        _ => return None,
    })
}

/// The values of an integer parameter that its `requires` pin down: those it
/// lists, or the range its literal bounds give, if that holds at most
/// [`MAX_DOMAIN`] values.
fn integers(name: &str, width: Width, requires: &[&Expr]) -> Option<Vec<Value>> {
    let (mut low, mut high): (Option<i128>, Option<i128>) = (None, None);
    let mut set: Option<Vec<i128>> = None;
    let mut conditions = Vec::new();
    requires.iter().for_each(|r| conjuncts(r, &mut conditions));
    for condition in conditions {
        if let Some(values) = listed(name, condition) {
            set = Some(match set {
                Some(old) => old.into_iter().filter(|v| values.contains(v)).collect(),
                None => values,
            });
            continue;
        }
        let Expr::Binary(op, left, right) = condition else {
            continue;
        };
        let bound = if is(left, name) {
            literal(right).map(|n| (*op, n))
        } else if is(right, name) {
            literal(left).and_then(|n| flipped(*op).map(|op| (op, n)))
        } else {
            None
        };
        match bound {
            Some((Op::Ge, n)) => low = Some(low.map_or(n, |l| l.max(n))),
            Some((Op::Gt, n)) => low = Some(low.map_or(n + 1, |l| l.max(n + 1))),
            Some((Op::Le, n)) => high = Some(high.map_or(n, |h| h.min(n))),
            Some((Op::Lt, n)) => high = Some(high.map_or(n - 1, |h| h.min(n - 1))),
            _ => {}
        }
    }
    let low = low.map_or(width.min(), |l| l.max(width.min()));
    let high = high.map_or(width.max(), |h| h.min(width.max()));
    let mut values: Vec<i128> = match (set, low > width.min() || high < width.max()) {
        (Some(set), _) => set
            .into_iter()
            .filter(|v| (low..=high).contains(v))
            .collect(),
        (None, true) if high.saturating_sub(low) < MAX_DOMAIN => (low..=high).collect(),
        _ => return None,
    };
    values.sort_unstable();
    values.dedup();
    Some(values.into_iter().map(Value::Int).collect())
}

/// The member's own parameters, each with the values it is explored with
/// when they are known.
fn domains<'a>(member: &'a Member) -> impl Iterator<Item = (&'a str, Option<Vec<Value>>)> + 'a {
    let function = member.function();
    let skip = function.machine.map_or(0, |m| m.state);
    let requires: Vec<&Expr> = function
        .clauses
        .iter()
        .filter(|c| c.kind == ClauseKind::Requires)
        .map(|c| &c.expr)
        .collect();
    function.params[skip..].iter().map(move |(name, ty)| {
        let domain = match ty {
            Type::Bool => Some(vec![Value::Bool(false), Value::Bool(true)]),
            Type::Enum(owner) => member
                .unit
                .program
                .enums
                .iter()
                .find(|e| e.name == *owner)
                .map(|e| {
                    e.variants
                        .iter()
                        .map(|v| Value::Variant(owner.clone(), v.clone(), Vec::new()))
                        .collect()
                }),
            Type::Int(width) => integers(name, *width, &requires),
            // A few chunks: none, a newline, and a byte at each end.
            Type::Bytes => Some(
                [&[][..], &[10], &[0], &[255]]
                    .iter()
                    .map(|bytes| Value::list(bytes.iter().map(|b| Value::Int(*b)).collect()))
                    .collect(),
            ),
            Type::Rat
            | Type::Text
            | Type::List(_)
            | Type::Map(..)
            | Type::Set(_)
            | Type::Record(_)
            | Type::Apply(..)
            | Type::Parameter(_)
            | Type::Runtime(_) => None,
        };
        (name.as_str(), domain)
    })
}

/// The source names of the member's own parameters tried only on samples.
fn sampled<'a>(member: &'a Member) -> impl Iterator<Item = &'a str> + 'a {
    let source = member.unit.source;
    let skip = source.machine.map_or(0, |m| m.state);
    source.params[skip..]
        .iter()
        .filter(|(_, ty)| *ty == Type::Bytes)
        .map(|(name, _)| name.as_str())
}

/// The positions, among the member's own parameters, of those whose values
/// the explorer can't enumerate, so it never runs the member.
pub(crate) fn unenumerated(member: &Member) -> Vec<usize> {
    domains(member)
        .enumerate()
        .filter(|(_, (_, domain))| domain.is_none())
        .map(|(position, _)| position)
        .collect()
}

/// Every combination of arguments the member is explored with, when the
/// values of each of its own parameters are known.
fn instances(domains: &[Vec<Value>]) -> Vec<Vec<Value>> {
    if domains.iter().any(Vec::is_empty) {
        return Vec::new();
    }
    let mut combinations: Vec<Vec<Value>> = vec![Vec::new()];
    for domain in domains {
        combinations = combinations
            .into_iter()
            .flat_map(|prefix| {
                domain.iter().map(move |value| {
                    let mut args = prefix.clone();
                    args.push(value.clone());
                    args
                })
            })
            .collect();
    }
    combinations
}

/// How many combinations of arguments the member has. `u128::MAX` stands
/// for any more than that.
fn combinations(domains: &[Vec<Value>]) -> u128 {
    domains.iter().fold(1_u128, |all, domain| {
        all.saturating_mul(domain.len() as u128)
    })
}

/// The combinations a large member is tried on before any other: of the
/// first, last and middle value of each parameter, the first values first.
/// Past three parameters, every third takes the same of the three.
fn corners(domains: &[Vec<Value>]) -> Vec<Vec<Value>> {
    let mut corners = Vec::new();
    for corner in 0..27 {
        let args: Vec<Value> = domains
            .iter()
            .zip([1, 3, 9].into_iter().cycle())
            .map(|(domain, place)| {
                let last = domain.len() - 1;
                domain[[0, last, last / 2][corner / place % 3]].clone()
            })
            .collect();
        if !corners.contains(&args) {
            corners.push(args);
        }
    }
    corners
}

/// Whether the member's `requires` hold on `names`.
fn admits(member: &Member, names: &[(String, Value)]) -> bool {
    matches!(
        interpret::broken_requires(member.function(), names, &[]),
        Ok(None)
    )
}

/// Whether a run from an init can break `obligation`: a universal claim
/// about one state, not about each element a quantifier binds.
pub(crate) fn searchable(obligation: &Obligation) -> bool {
    obligation.polarity == Polarity::Universal
        && obligation.bound.is_empty()
        && !matches!(obligation.claim, Claim::Allowed)
}

/// What a search must find: for each event in `allowed`, by position, a
/// state that allows it; for each obligation in `failures`, by member and
/// position, a state where it fails.
#[derive(Default)]
pub(crate) struct Questions {
    pub allowed: Vec<usize>,
    pub failures: Vec<(usize, usize)>,
}

impl Questions {
    fn answered(&self, found: &Exploration) -> bool {
        self.allowed.iter().all(|m| found.allowed.contains_key(m))
            && self
                .failures
                .iter()
                .all(|key| found.failures.contains_key(key))
    }
}

/// Explores the states `members` reach, its inits then its events and
/// observers, breadth first, until every question has a run, no state is
/// left, or a limit is reached. One budget of calls covers every run. Then,
/// if a question is open, it goes on with each large member's [`corners`]. It
/// unwinds once the check it is for is cancelled.
pub(crate) fn explore<'a, 'm>(
    members: &'a [Member<'m>],
    questions: &'a Questions,
) -> Search<'a, 'm> {
    // Count before expanding. Even a prefix of a large product can contain
    // a million argument lists that would immediately be discarded.
    let (instances, proposals): (Vec<_>, Vec<_>) = members
        .iter()
        .map(|member| {
            let Some(values) = domains(member).map(|(_, d)| d).collect::<Option<Vec<_>>>() else {
                return (None, None);
            };
            let count = combinations(&values);
            if count > MAX_CALLS as u128 {
                (
                    None,
                    Some(Proposals {
                        count,
                        args: corners(&values),
                    }),
                )
            } else {
                (Some(Rc::new(instances(&values))), None)
            }
        })
        .unzip();
    let enumerated = members
        .iter()
        .zip(&instances)
        .all(|(member, instances)| member.role() == Role::Observer || instances.is_some());
    let sampled = members
        .iter()
        .filter(|member| member.role() != Role::Observer)
        .flat_map(|member| {
            sampled(member).map(|param| format!("{}({param})", member.unit.source.name))
        })
        .collect();
    let mut search = Search {
        members,
        questions,
        instances,
        enumerated,
        tried: vec![0; members.len()],
        proposals,
        visited: 0,
        budget: Budget::new(MAX_CALLS),
        nodes: Vec::new(),
        seen: HashSet::new(),
        queue: VecDeque::new(),
        full: false,
        found: Exploration {
            states: 0,
            complete: false,
            stopped: Stopped::Answered,
            calls: 0,
            sampled,
            failures: HashMap::new(),
            allowed: HashMap::new(),
        },
    };
    let stopped = search.small();
    search.end(stopped);
    search.propose(Vec::new());
    search
}

#[derive(Clone)]
struct Proposals {
    count: u128,
    args: Vec<Vec<Value>>,
}

/// A search of a machine's states, which can go on with more arguments for
/// its large members.
pub(crate) struct Search<'a, 'm> {
    members: &'a [Member<'m>],
    questions: &'a Questions,
    /// Every combination of each member's arguments, unless it is large or
    /// has a parameter whose values aren't known.
    instances: Vec<Option<Rc<Vec<Vec<Value>>>>>,
    /// Whether every init and event has its instances.
    enumerated: bool,
    /// The combinations each large member is tried on, in every state.
    proposals: Vec<Option<Proposals>>,
    /// How many of a member's proposals the first `visited` states have had.
    tried: Vec<usize>,
    visited: usize,
    budget: Budget,
    nodes: Vec<Node>,
    seen: HashSet<Vec<Value>>,
    /// The states the members with instances have yet to run in.
    queue: VecDeque<usize>,
    /// Whether a state was left out, for want of room.
    full: bool,
    pub found: Exploration,
}

impl Search<'_, '_> {
    fn answered(&self) -> bool {
        self.questions.answered(&self.found)
    }

    /// Whether the obligation `o` of the member `m` is a question without a
    /// run: an event's `allowed`, or a claim that may fail.
    pub(crate) fn open(&self, m: usize, o: usize) -> bool {
        match self.members[m].obligations[o].claim {
            Claim::Allowed => {
                self.questions.allowed.contains(&m) && !self.found.allowed.contains_key(&m)
            }
            _ => {
                self.questions.failures.contains(&(m, o))
                    && !self.found.failures.contains_key(&(m, o))
            }
        }
    }

    /// The size of a large product and how many combinations were proposed.
    pub(crate) fn proposed(&self, m: usize) -> Option<(u128, usize)> {
        self.proposals[m].as_ref().map(|p| (p.count, p.args.len()))
    }

    fn add(&mut self, state: Vec<Value>, via: (Option<usize>, usize, Vec<Value>)) {
        if self.seen.contains(&state) {
            return;
        }
        if self.nodes.len() >= MAX_STATES {
            self.full = true;
            return;
        }
        self.seen.insert(state.clone());
        self.queue.push_back(self.nodes.len());
        self.nodes.push(Node { state, via });
    }

    fn end(&mut self, stopped: Stopped) {
        self.found.states = self.nodes.len();
        self.found.complete =
            stopped == Stopped::Exhausted && self.enumerated && self.found.sampled.is_empty();
        self.found.stopped = stopped;
        self.found.calls = self.budget.used();
    }

    /// Searches with the members that have their instances.
    fn small(&mut self) -> Stopped {
        if self.answered() {
            return Stopped::Answered;
        }
        for m in 0..self.members.len() {
            if self.members[m].role() == Role::Init
                && let Some(instances) = self.instances[m].clone()
                && let Some(stopped) = self.visit(None, m, &instances)
            {
                return stopped;
            }
        }
        self.follow()
    }

    /// Runs the members that have their instances in every state queued.
    fn follow(&mut self) -> Stopped {
        while let Some(at) = self.queue.pop_front() {
            for m in 0..self.members.len() {
                if self.members[m].role() != Role::Init
                    && let Some(instances) = self.instances[m].clone()
                    && let Some(stopped) = self.visit(Some(at), m, &instances)
                {
                    return stopped;
                }
            }
        }
        if self.full {
            Stopped::StateLimit
        } else {
            Stopped::Exhausted
        }
    }

    /// Goes on, while a question is open, with `proposed` arguments for its
    /// large members and those they had: each is tried in every state reached,
    /// and the members with instances follow the states that gives. A proposal
    /// may come from anywhere, since only running it counts. Once the calls
    /// are spent, it still looks for a state that allows an event.
    pub(crate) fn propose(&mut self, proposed: Vec<(usize, Vec<Value>)>) {
        for (m, args) in proposed {
            if let Some(known) = &mut self.proposals[m]
                && !known.args.contains(&args)
            {
                known.args.push(args);
            }
        }
        if self.answered() || self.proposals.iter().all(Option::is_none) {
            return;
        }
        let stopped = self.large();
        self.end(stopped);
    }

    fn large(&mut self) -> Stopped {
        let proposals = self.proposals.clone();
        let tried = proposals
            .iter()
            .map(|p| p.as_ref().map_or(0, |p| p.args.len()))
            .collect();
        let before = std::mem::replace(&mut self.tried, tried);
        let visited = self.visited;
        for (m, all) in proposals.iter().enumerate() {
            if let Some(all) = all
                && self.members[m].role() == Role::Init
            {
                self.visit(None, m, &all.args[before[m]..]);
            }
        }
        let mut at = 0;
        loop {
            if !self.budget.exhausted() && self.follow() == Stopped::Answered {
                return Stopped::Answered;
            }
            if at == self.nodes.len() {
                break;
            }
            for (m, all) in proposals.iter().enumerate() {
                let Some(all) = all else { continue };
                if self.members[m].role() == Role::Init {
                    continue;
                }
                let first = if at < visited { before[m] } else { 0 };
                if all.args.len() == first {
                    continue;
                }
                self.visit(Some(at), m, &all.args[first..]);
                if self.answered() {
                    return Stopped::Answered;
                }
            }
            at += 1;
        }
        self.visited = at;
        if self.budget.exhausted() {
            Stopped::CallLimit
        } else if self.full {
            Stopped::StateLimit
        } else {
            Stopped::Exhausted
        }
    }

    /// Runs the member `m` on each of `instances` in the state `from`, an
    /// init in none, or says why the search ends there.
    fn visit(
        &mut self,
        from: Option<usize>,
        m: usize,
        instances: &[Vec<Value>],
    ) -> Option<Stopped> {
        let member = &self.members[m];
        let Some(at) = from else {
            for args in instances {
                checkpoint();
                if let Ok(state) = member.run(None, args, Some(&self.budget)) {
                    self.add(state, (None, m, args.clone()));
                }
                if self.budget.exhausted() {
                    return Some(Stopped::CallLimit);
                }
            }
            return None;
        };
        let role = member.role();
        let state = self.nodes[at].state.clone();
        let open: Vec<usize> = self
            .questions
            .failures
            .iter()
            .filter(|&&(of, _)| of == m)
            .map(|&(_, o)| o)
            .collect();
        let meets = !open.is_empty()
            && matches!(
                interpret::broken_invariant(member.function(), &state),
                Ok(None)
            );
        for args in instances {
            checkpoint();
            let names = member.names(Some(&state), args);
            if !admits(member, &names) {
                continue;
            }
            let next = (role == Role::Event)
                .then(|| member.run(Some(&state), args, Some(&self.budget)).ok())
                .flatten();
            let here = Step {
                member: m,
                args: args.clone(),
                state: next.clone(),
            };
            if self.questions.allowed.contains(&m) {
                self.found.allowed.entry(m).or_insert_with(|| Trace {
                    path: path(&self.nodes, at),
                    last: here.clone(),
                });
            }
            for &o in open.iter().filter(|_| meets) {
                if self.found.failures.contains_key(&(m, o)) {
                    continue;
                }
                let obligation = &member.obligations[o];
                // The event's run already gives the state an invariant is
                // judged on.
                let fails = match (&obligation.claim, role) {
                    (Claim::Invariants, Role::Event) => next.as_ref().is_some_and(|next| {
                        matches!(
                            interpret::broken_invariant(member.function(), next),
                            Ok(Some(_))
                        )
                    }),
                    _ => matches!(interpret::fails(obligation, &names, &self.budget), Ok(true)),
                };
                if fails {
                    self.found.failures.insert(
                        (m, o),
                        Trace {
                            path: path(&self.nodes, at),
                            last: here.clone(),
                        },
                    );
                }
            }
            if self.budget.exhausted() {
                return Some(Stopped::CallLimit);
            }
            if self.answered() {
                return Some(Stopped::Answered);
            }
            if let Some(next) = next {
                self.add(next, (Some(at), m, args.clone()));
            }
        }
        None
    }

    /// The large member `m`'s program with one more `requires`: that the state
    /// is one of the first [`PINNED`] reached. `None` if it isn't large or no
    /// state can be written so.
    pub(crate) fn pinned(&self, m: usize) -> Option<Program> {
        self.proposals[m].as_ref()?;
        let member = &self.members[m];
        let line = member.function().line;
        let both = |op| move |a, b| Expr::Binary(op, Box::new(a), Box::new(b));
        let expr = self
            .nodes
            .iter()
            .filter_map(|node| {
                interpret::fields(member.function(), &node.state)
                    .iter()
                    .map(|(name, value)| {
                        let field = Expr::Name(name.clone(), line);
                        Some(both(Op::Eq)(field, written(value, line)?))
                    })
                    .collect::<Option<Vec<Expr>>>()?
                    .into_iter()
                    .reduce(both(Op::And))
            })
            .take(PINNED)
            .reduce(both(Op::Or))?;
        let mut program = member.unit.program.clone();
        program.functions[0].clauses.push(Clause {
            kind: ClauseKind::Requires,
            helper: false,
            expr,
            text: "the state is one the search reached".to_string(),
            line,
        });
        Some(program)
    }
}

/// `value` as a literal, if a field's type has literals the scripts compare.
fn written(value: &Value, line: usize) -> Option<Expr> {
    match value {
        Value::Bool(b) => Some(Expr::Bool(*b)),
        Value::Int(n) => Some(Expr::Int(*n, line)),
        Value::Variant(owner, name, fields) if fields.is_empty() => {
            Some(Expr::Variant(owner.clone(), name.clone(), line))
        }
        _ => None,
    }
}

/// The arguments a solver's `model` gives `member`, provided the model admits
/// them.
pub(crate) fn arguments(member: &Member, model: &Inputs) -> Option<Vec<Value>> {
    let function = member.function();
    let names = interpret::admitted(function, model, &member.unit.program).ok()?;
    let own = names.into_iter().skip(function.machine?.state);
    Some(own.map(|(_, value)| value).collect())
}

/// The run that is only the init `m` called with the arguments a solver's
/// `model` gives it, provided the model admits them.
pub(crate) fn start(members: &[Member], m: usize, model: &Inputs) -> Option<Step> {
    let member = &members[m];
    let args = arguments(member, model)?;
    let state = Some(member.run(None, &args, None).ok()?);
    Some(Step {
        member: m,
        args,
        state,
    })
}

/// Whether `trace`, run again from its init, reaches a state where the
/// member `m`'s `requires` hold on the trace's arguments and, for
/// `obligation`, where the state meets the invariants and the obligation
/// fails.
pub(crate) fn confirms(
    members: &[Member],
    m: usize,
    obligation: Option<&Obligation>,
    trace: &Trace,
) -> bool {
    let Ok(state) = replay(members, &trace.path) else {
        return false;
    };
    let member = &members[m];
    let names = member.names(Some(&state), &trace.last.args);
    admits(member, &names)
        && obligation.is_none_or(|obligation| {
            matches!(
                interpret::broken_invariant(member.function(), &state),
                Ok(None)
            ) && matches!(
                interpret::fails(obligation, &names, &Budget::new(interpret::MAX_STEPS)),
                Ok(true)
            )
        })
}

/// Runs `path` again from its init, and gives the state it ends in, or why it
/// doesn't end in the states it claims.
pub(crate) fn replay(members: &[Member], path: &[Step]) -> Result<Vec<Value>, String> {
    let mut state: Option<Vec<Value>> = None;
    for step in path {
        let member = &members[step.member];
        if (member.role() == Role::Init) != state.is_none() {
            return Err("a run starts with an init and goes on with events".to_string());
        }
        let next = member.run(state.as_deref(), &step.args, None)?;
        if step.state.as_ref() != Some(&next) {
            return Err("the run doesn't reach the state it claims".to_string());
        }
        state = Some(next);
    }
    state.ok_or_else(|| "the run is empty".to_string())
}
