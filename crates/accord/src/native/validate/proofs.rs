//! Bind the live execution report to this compilation, including caller
//! preconditions. A script key alone does not identify a source occurrence.
use super::{Code, Function, Kind, Op, Program, Query, Solvers, Source, Trace, graph, source};
use crate::{
    ObligationKind, Outcome, Report, Standing, Verdict, evidence, identity,
    obligation::{self, Claim},
    syntax::{ClauseKind, Expr, Type},
};
use std::collections::{HashMap, HashSet};

type Sites = HashMap<(usize, String), usize>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::native) enum ProofOpt {
    Off,
    Scalar,
    All,
}

impl ProofOpt {
    pub(in crate::native) fn parse(value: Option<&std::ffi::OsStr>) -> Result<Self, String> {
        match value.map(std::ffi::OsStr::to_str) {
            None => Ok(Self::All),
            Some(Some("0")) => Ok(Self::Off),
            Some(Some("scalar")) => Ok(Self::Scalar),
            Some(Some(other)) => Err(format!(
                "unknown `ACCORD_OPT_PROOFS` value `{other}`; expected `0`, `scalar`, or unset"
            )),
            Some(None) => {
                Err("invalid `ACCORD_OPT_PROOFS` value; expected `0`, `scalar`, or unset".into())
            }
        }
    }

    pub(in crate::native) fn from_env() -> Result<Self, String> {
        Self::parse(std::env::var_os("ACCORD_OPT_PROOFS").as_deref())
    }
}

#[derive(Default)]
pub(in crate::native) struct Proofs {
    pub(super) sites: HashMap<String, Sites>,
    allow_fold: bool,
}

#[derive(Default)]
pub(in crate::native) struct Plan {
    pub(in crate::native) sites: HashSet<(usize, String)>,
    pub(in crate::native) fold: bool,
}

fn matches_claim(v: &Verdict, name: &str, hash: &str, o: &obligation::Obligation<'_>) -> bool {
    let expected = match o.claim {
        Claim::Requires { .. } => Some(ObligationKind::Precondition),
        Claim::InRange { .. } => Some(ObligationKind::Overflow),
        Claim::InBounds { .. } => Some(ObligationKind::Bounds),
        _ => None,
    };
    v.function == name
        && v.definition == hash
        && v.key == identity::hash(&o.script)
        && v.line == o.line
        && v.clause == o.clause
        && expected.is_none_or(|kind| {
            v.kind == kind && matches!(v.outcome, Outcome::Proved { witness: None })
        })
}

impl Proofs {
    pub(in crate::native) fn new(p: &Program, r: &Report, entry: usize, allow_fold: bool) -> Self {
        if !r.permits_execution() {
            return Self::default();
        }
        let mut out = Self {
            sites: HashMap::new(),
            allow_fold,
        };
        let mut verdicts = r.verdicts.iter();
        // Report order is stable display order. Recover the structural ID
        // before matching the original token span (preserved through let
        // substitution). Recheck multiplicity even for identical scripts.
        let units = identity::units(p);
        let specs: HashSet<_> = units
            .iter()
            .filter(|u| u.source.spec)
            .map(|u| u.source.name.as_str())
            .collect();
        for unit in &units {
            let name = &unit.source.name;
            let Some(d) = r
                .definitions
                .iter()
                .find(|d| d.name == *name && d.hash == unit.hash)
            else {
                return Self::default();
            };
            let eligible = p.functions.get(entry).is_none_or(|f| f.name != *name)
                && !unit.source.spec
                && unit.source.effects.is_empty()
                && unit.source.generic.params.is_empty()
                && d.unverified_specs.is_empty()
                && unit
                    .inventory()
                    .callees
                    .iter()
                    .filter(|c| specs.contains(c.as_str()))
                    .all(|c| {
                        r.definitions
                            .iter()
                            .any(|s| s.name == *c && s.standing == Standing::Verified)
                    });
            for o in obligation::unit_obligations(&unit.program) {
                let Some(v) = verdicts.next() else {
                    return Self::default();
                };
                if !matches_claim(v, name, &unit.hash, &o) {
                    return Self::default();
                }
                if !eligible || !matches!(v.outcome, Outcome::Proved { witness: None }) {
                    continue;
                }
                let (site, msg) = match o.claim {
                    Claim::InRange {
                        expr: Expr::Arith(_, _, _, s) | Expr::Neg(_, s),
                        width,
                        ..
                    } if s.width == Some(width) => {
                        (s, format!("`{}` overflows `{}`", s.text, width.name()))
                    }
                    Claim::InBounds {
                        index: Expr::Index(_, _, s),
                        ensures: false,
                        ..
                    } => (s, format!("`{}` is out of range", s.text)),
                    _ => continue,
                };
                if site.origin != 0
                    && o.site != 0
                    && out
                        .sites
                        .entry(name.clone())
                        .or_default()
                        .insert((site.origin, msg), o.site)
                        .is_some()
                {
                    return Self::default();
                }
            }
        }
        // A machine event can be the only caller of a byte scan. Include
        // those preconditions even though we never optimize machine members.
        for machine in &p.machines {
            let view = evidence::callee_view(p, machine);
            let members = identity::members(&view, machine);
            let hash = evidence::member_hash(&members);
            if !r
                .definitions
                .iter()
                .any(|d| d.name == machine.name && d.hash == hash && d.unverified_specs.is_empty())
            {
                return Self::default();
            }
            for m in &members {
                for o in obligation::unit_obligations(&m.program) {
                    let Some(v) = verdicts.next() else {
                        return Self::default();
                    };
                    if !matches_claim(v, &machine.name, &hash, &o) {
                        return Self::default();
                    }
                }
            }
        }
        if verdicts.next().is_some() {
            return Self::default();
        }
        out
    }

    // A second, independent reachability query over the validated graph
    // strips *all* postconditions. Every call can return any typed value.
    // Only the entry requires and execution guards remain.
    pub(in crate::native) fn plan(
        &self,
        p: &Program,
        code: Code,
        f: &Function<Op>,
        solvers: &Solvers,
    ) -> Option<Plan> {
        let Code::Function(_) = code else { return None };
        let candidates = self.sites.get(&f.name)?;
        let mut q = Query {
            script: "(set-logic QF_UFNIA)\n".into(),
            extended: true,
            ..Default::default()
        };
        let (_, params, _, count) = source(p, code, &mut q)?;
        let actual = graph::simulate(p, f, &params, count, &mut q)?;
        let fun = code.of(p).0;
        let mut src = Source {
            p,
            code,
            names: fun
                .params
                .iter()
                .enumerate()
                .map(|(i, (n, _))| (n.clone(), format!("p{i}")))
                .collect(),
            trace: Trace::default(),
            bytes: fun
                .params
                .iter()
                .position(|(_, t)| *t == Type::Bytes)
                .map(|i| format!("p{i}")),
            counted: false,
            branched: false,
            inline: None,
        };
        q.math = true;
        for clause in fun
            .clauses
            .iter()
            .filter(|c| c.kind == ClauseKind::Requires)
        {
            let term = src.value(&mut q, &clause.expr, false)?;
            q.script += &format!("(assert (= {term} 1))\n");
        }
        let mut sites = HashSet::new();
        for event in actual.exits {
            if let Kind::Stop(msg, origin) = event.kind
                && candidates.contains_key(&(origin, msg.clone()))
            {
                q.differences.push(event.guard);
                sites.insert((origin, msg));
            }
        }
        if sites.is_empty() || !q.proved(solvers) {
            return None;
        }
        let fold =
            self.allow_fold && super::fold::recognize(p, code, &sites, self, solvers).is_some();
        Some(Plan { sites, fold })
    }
}
impl Query {
    pub(super) fn proved(&self, solvers: &Solvers) -> bool {
        let script = format!(
            "{}(assert (or {}))\n(check-sat)\n",
            self.script,
            self.differences.join(" ")
        );
        matches!(solvers.validates_translation(&script), Ok(true))
    }
}
