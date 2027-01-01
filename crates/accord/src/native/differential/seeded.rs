//! Seeded random programs compared across an independent Rust oracle, the
//! interpreter, TypeScript (Node + optional `tsc`) and native code (`clang`).
//!
//! Each seed produces a well-typed Accord program exercising integers (`u8`,
//! `i32`, `i64`), lists (`for`, `sum`, `count`, `all`, `any`, `sort`,
//! indexing, `length`, `in`), text (Unicode code points, concatenation,
//! `slice`, `starts_with`, `decimal`, `<`), plain and payload enums, records,
//! `match`, and stepped `fold` over `stdin_chunks()`.
//!
//! An independent Rust evaluator computes the expected answer directly from
//! the generated model without invoking Accord's parser, checker, interpreter
//! or code generators, so faults in shared compiler decisions are caught even
//! when all three backends agree. Any failure is shrunk to a small program
//! that still reproduces the mismatch.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value as Json;

use super::{Streamed, call, clang, harness, mismatch, run, scratch};
use crate::Sources;
use crate::differential::inputs::Seeded;
use crate::interpret::{self, Budget, MAX_STEPS, Value};
use crate::native::compile;
use crate::native::ir as native_ir;
use crate::native::ir::{Module, Ty, lower};
use crate::parallel::{case_workers, in_parallel};
use crate::run::{Scripted, Std};
use crate::syntax::{Arith, Body, Expr, Op, Program, Range, Traversal, Width};
use crate::typescript::differential::{emit as emit_ts, to_json, try_typecheck};

static SCRATCH_ID: AtomicUsize = AtomicUsize::new(0);

/// RAII temporary folder with a per-call unique ID so concurrent tests never
/// collide and panics never leak directories.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let id = SCRATCH_ID.fetch_add(1, Ordering::Relaxed);
        Self(scratch(&format!("{tag}-{id}")))
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Fixed seeds run in CI. Covers every feature family and catches all six
/// planted faults well within [`CI_BUDGET`].
const CI_SEEDS: std::ops::Range<u64> = 1..25;

/// Stated time budget for the fixed CI seed set.
const CI_BUDGET: Duration = Duration::from_secs(120);

/// Longer fuzz run count when the `#[ignore]`d test is invoked directly.
const LONG_RUN_SEEDS: u64 = 120;

/// Types in the generated model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GenTy {
    Bool,
    U8,
    I32,
    I64,
    Text,
    Tone,
    Token,
    Card,
    ListI32,
    ListText,
    ListCard,
}

impl GenTy {
    fn accord(self) -> &'static str {
        match self {
            Self::Bool => "Bool",
            Self::U8 => "u8",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::Text => "Text",
            Self::Tone => "Tone",
            Self::Token => "Token",
            Self::Card => "Card",
            Self::ListI32 => "List<i32>",
            Self::ListText => "List<Text>",
            Self::ListCard => "List<Card>",
        }
    }

    fn elem(self) -> Option<Self> {
        match self {
            Self::ListI32 => Some(Self::I32),
            Self::ListText => Some(Self::Text),
            Self::ListCard => Some(Self::Card),
            _ => None,
        }
    }

    fn is_int(self) -> Option<Width> {
        match self {
            Self::U8 => Some(Width::U8),
            Self::I32 => Some(Width::I32),
            Self::I64 => Some(Width::I64),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ToneVal {
    Low = 0,
    Mid = 1,
    High = 2,
}

impl ToneVal {
    const ALL: [Self; 3] = [Self::Low, Self::Mid, Self::High];

    fn name(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Mid => "Mid",
            Self::High => "High",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BinArith {
    Add,
    Sub,
    Mul,
}

impl BinArith {
    fn sym(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CmpOp {
    Lt,
    Le,
    Gt,
    Ge,
}

impl CmpOp {
    fn sym(self) -> &'static str {
        match self {
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum GenExpr {
    Bool(bool),
    Int(Width, i128),
    Text(String),
    Tone(ToneVal),
    TokenBlank,
    TokenNum(Box<GenExpr>),
    TokenNote(Box<GenExpr>, Box<GenExpr>),
    Card(Box<GenExpr>, Box<GenExpr>, Box<GenExpr>),
    List(GenTy, Vec<GenExpr>),
    Var(String, GenTy),
    Arith(Width, BinArith, Box<GenExpr>, Box<GenExpr>),
    Neg(Width, Box<GenExpr>),
    Not(Box<GenExpr>),
    And(Box<GenExpr>, Box<GenExpr>),
    Or(Box<GenExpr>, Box<GenExpr>),
    Eq(Box<GenExpr>, Box<GenExpr>),
    Ne(Box<GenExpr>, Box<GenExpr>),
    Order(CmpOp, Box<GenExpr>, Box<GenExpr>),
    If(Box<GenExpr>, Box<GenExpr>, Box<GenExpr>),
    Let(String, Box<GenExpr>, Box<GenExpr>),
    Concat(Box<GenExpr>, Box<GenExpr>),
    TextLen(Box<GenExpr>),
    StartsWith(Box<GenExpr>, Box<GenExpr>),
    Slice(Box<GenExpr>, usize, usize),
    Decimal(Box<GenExpr>),
    CardTone(Box<GenExpr>),
    CardScore(Box<GenExpr>),
    CardTag(Box<GenExpr>),
    MatchTone {
        scrutinee: Box<GenExpr>,
        low: Box<GenExpr>,
        mid: Box<GenExpr>,
        high: Box<GenExpr>,
    },
    MatchToken {
        scrutinee: Box<GenExpr>,
        blank: Box<GenExpr>,
        num_var: String,
        num_body: Box<GenExpr>,
        note_label: String,
        note_weight: String,
        note_body: Box<GenExpr>,
    },
    ListLen(Box<GenExpr>),
    ListIndex(Box<GenExpr>, usize),
    ListIn(Box<GenExpr>, Box<GenExpr>),
    ListCount {
        var: String,
        list: Box<GenExpr>,
        pred: Box<GenExpr>,
    },
    ListAll {
        var: String,
        list: Box<GenExpr>,
        pred: Box<GenExpr>,
    },
    ListAny {
        var: String,
        list: Box<GenExpr>,
        pred: Box<GenExpr>,
    },
    ListFor {
        var: String,
        out_ty: GenTy,
        list: Box<GenExpr>,
        filter: Option<Box<GenExpr>>,
        body: Box<GenExpr>,
    },
    ListSum {
        width: Width,
        var: String,
        list: Box<GenExpr>,
        filter: Option<Box<GenExpr>>,
        body: Box<GenExpr>,
    },
    ListSort {
        var: String,
        list: Box<GenExpr>,
        key: Box<GenExpr>,
    },
}

/// A stepped `fold` over newline-delimited `stdin` items.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FoldPart {
    lines: Vec<String>,
    init_total: i64,
    weight_per_char: i64,
    bonus_prefix: String,
    bonus: i64,
    stop_after: Option<i64>,
}

/// One generated Accord program, self-contained and reproducible from `seed`.
#[derive(Clone, Debug, PartialEq)]
struct Case {
    seed: u64,
    ret: GenTy,
    body: GenExpr,
    fold: Option<FoldPart>,
}

/// Value computed by the independent Rust oracle (no Accord code involved).
#[derive(Clone, Debug, PartialEq)]
enum OracleVal {
    Bool(bool),
    Int(Width, i128),
    Text(String),
    Tone(ToneVal),
    TokenBlank,
    TokenNum(i32),
    TokenNote(String, i64),
    Card {
        tone: ToneVal,
        score: i32,
        tag: String,
    },
    List(Vec<OracleVal>),
}

impl OracleVal {
    fn cmp_accord(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (Self::Bool(a), Self::Bool(b)) => a.cmp(b),
            (Self::Int(_, a), Self::Int(_, b)) => a.cmp(b),
            // Accord orders Text by Unicode scalar value (Rust's `str::cmp`),
            // never by UTF-16 code unit.
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Tone(a), Self::Tone(b)) => a.cmp(b),
            (
                Self::Card {
                    tone: t1,
                    score: s1,
                    tag: g1,
                },
                Self::Card {
                    tone: t2,
                    score: s2,
                    tag: g2,
                },
            ) => t1.cmp(t2).then_with(|| s1.cmp(s2)).then_with(|| g1.cmp(g2)),
            _ => unreachable!("only ordered types are compared with `<`/`<=`/`>`/`>=`"),
        }
    }

    fn to_interpret(&self) -> Value {
        match self {
            Self::Bool(b) => Value::Bool(*b),
            Self::Int(_, n) => Value::Int(*n),
            Self::Text(s) => Value::Text(s.clone()),
            Self::Tone(t) => Value::Variant("Tone".into(), t.name().into(), Vec::new()),
            Self::TokenBlank => Value::Variant("Token".into(), "Blank".into(), Vec::new()),
            Self::TokenNum(n) => Value::Variant(
                "Token".into(),
                "Num".into(),
                vec![("n".into(), Value::Int(i128::from(*n)))],
            ),
            Self::TokenNote(label, weight) => Value::Variant(
                "Token".into(),
                "Note".into(),
                vec![
                    ("label".into(), Value::Text(label.clone())),
                    ("weight".into(), Value::Int(i128::from(*weight))),
                ],
            ),
            Self::Card { tone, score, tag } => Value::Record(
                "Card".into(),
                vec![
                    (
                        "tone".into(),
                        Value::Variant("Tone".into(), tone.name().into(), Vec::new()),
                    ),
                    ("score".into(), Value::Int(i128::from(*score))),
                    ("tag".into(), Value::Text(tag.clone())),
                ],
            ),
            Self::List(items) => Value::list(items.iter().map(Self::to_interpret).collect()),
        }
    }
}

fn checked_arith(width: Width, op: BinArith, a: i128, b: i128) -> Option<i128> {
    let raw = match op {
        BinArith::Add => a.checked_add(b)?,
        BinArith::Sub => a.checked_sub(b)?,
        BinArith::Mul => a.checked_mul(b)?,
    };
    (width.min()..=width.max()).contains(&raw).then_some(raw)
}

fn checked_neg(width: Width, a: i128) -> Option<i128> {
    let raw = a.checked_neg()?;
    (width.min()..=width.max()).contains(&raw).then_some(raw)
}

/// Evaluates `expr` directly in Rust without touching Accord's compiler or runtime.
fn eval_oracle(expr: &GenExpr, env: &BTreeMap<String, OracleVal>) -> Option<OracleVal> {
    match expr {
        GenExpr::Bool(b) => Some(OracleVal::Bool(*b)),
        GenExpr::Int(w, n) => Some(OracleVal::Int(*w, *n)),
        GenExpr::Text(s) => Some(OracleVal::Text(s.clone())),
        GenExpr::Tone(t) => Some(OracleVal::Tone(*t)),
        GenExpr::TokenBlank => Some(OracleVal::TokenBlank),
        GenExpr::TokenNum(n) => {
            let OracleVal::Int(_, v) = eval_oracle(n, env)? else {
                return None;
            };
            Some(OracleVal::TokenNum(i32::try_from(v).ok()?))
        }
        GenExpr::TokenNote(label, weight) => {
            let OracleVal::Text(l) = eval_oracle(label, env)? else {
                return None;
            };
            let OracleVal::Int(_, w) = eval_oracle(weight, env)? else {
                return None;
            };
            Some(OracleVal::TokenNote(l, i64::try_from(w).ok()?))
        }
        GenExpr::Card(tone, score, tag) => {
            let OracleVal::Tone(t) = eval_oracle(tone, env)? else {
                return None;
            };
            let OracleVal::Int(_, s) = eval_oracle(score, env)? else {
                return None;
            };
            let OracleVal::Text(g) = eval_oracle(tag, env)? else {
                return None;
            };
            Some(OracleVal::Card {
                tone: t,
                score: i32::try_from(s).ok()?,
                tag: g,
            })
        }
        GenExpr::List(_, items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(eval_oracle(item, env)?);
            }
            Some(OracleVal::List(out))
        }
        GenExpr::Var(name, _) => env.get(name).cloned(),
        GenExpr::Arith(w, op, l, r) => {
            let OracleVal::Int(_, a) = eval_oracle(l, env)? else {
                return None;
            };
            let OracleVal::Int(_, b) = eval_oracle(r, env)? else {
                return None;
            };
            Some(OracleVal::Int(*w, checked_arith(*w, *op, a, b)?))
        }
        GenExpr::Neg(w, inner) => {
            let OracleVal::Int(_, a) = eval_oracle(inner, env)? else {
                return None;
            };
            Some(OracleVal::Int(*w, checked_neg(*w, a)?))
        }
        GenExpr::Not(inner) => {
            let OracleVal::Bool(b) = eval_oracle(inner, env)? else {
                return None;
            };
            Some(OracleVal::Bool(!b))
        }
        GenExpr::And(l, r) => {
            let OracleVal::Bool(a) = eval_oracle(l, env)? else {
                return None;
            };
            let OracleVal::Bool(b) = eval_oracle(r, env)? else {
                return None;
            };
            Some(OracleVal::Bool(a && b))
        }
        GenExpr::Or(l, r) => {
            let OracleVal::Bool(a) = eval_oracle(l, env)? else {
                return None;
            };
            let OracleVal::Bool(b) = eval_oracle(r, env)? else {
                return None;
            };
            Some(OracleVal::Bool(a || b))
        }
        GenExpr::Eq(l, r) => Some(OracleVal::Bool(
            eval_oracle(l, env)? == eval_oracle(r, env)?,
        )),
        GenExpr::Ne(l, r) => Some(OracleVal::Bool(
            eval_oracle(l, env)? != eval_oracle(r, env)?,
        )),
        GenExpr::Order(op, l, r) => {
            let ord = eval_oracle(l, env)?.cmp_accord(&eval_oracle(r, env)?);
            let res = match op {
                CmpOp::Lt => ord.is_lt(),
                CmpOp::Le => ord.is_le(),
                CmpOp::Gt => ord.is_gt(),
                CmpOp::Ge => ord.is_ge(),
            };
            Some(OracleVal::Bool(res))
        }
        GenExpr::If(c, a, b) => {
            let OracleVal::Bool(cond) = eval_oracle(c, env)? else {
                return None;
            };
            if cond {
                eval_oracle(a, env)
            } else {
                eval_oracle(b, env)
            }
        }
        GenExpr::Let(name, val, body) => {
            let v = eval_oracle(val, env)?;
            let mut next = env.clone();
            next.insert(name.clone(), v);
            eval_oracle(body, &next)
        }
        GenExpr::Concat(l, r) => {
            let OracleVal::Text(a) = eval_oracle(l, env)? else {
                return None;
            };
            let OracleVal::Text(b) = eval_oracle(r, env)? else {
                return None;
            };
            Some(OracleVal::Text(format!("{a}{b}")))
        }
        GenExpr::TextLen(inner) => {
            let OracleVal::Text(s) = eval_oracle(inner, env)? else {
                return None;
            };
            Some(OracleVal::Int(Width::I64, s.chars().count() as i128))
        }
        GenExpr::StartsWith(text, prefix) => {
            let OracleVal::Text(t) = eval_oracle(text, env)? else {
                return None;
            };
            let OracleVal::Text(p) = eval_oracle(prefix, env)? else {
                return None;
            };
            Some(OracleVal::Bool(t.starts_with(&p)))
        }
        GenExpr::Slice(text, from, to) => {
            let OracleVal::Text(t) = eval_oracle(text, env)? else {
                return None;
            };
            let chars: Vec<char> = t.chars().collect();
            if *from > *to || *to > chars.len() {
                return None;
            }
            Some(OracleVal::Text(chars[*from..*to].iter().collect()))
        }
        GenExpr::Decimal(inner) => {
            let OracleVal::Int(_, n) = eval_oracle(inner, env)? else {
                return None;
            };
            Some(OracleVal::Text(n.to_string()))
        }
        GenExpr::CardTone(c) => match eval_oracle(c, env)? {
            OracleVal::Card { tone, .. } => Some(OracleVal::Tone(tone)),
            _ => None,
        },
        GenExpr::CardScore(c) => match eval_oracle(c, env)? {
            OracleVal::Card { score, .. } => Some(OracleVal::Int(Width::I32, i128::from(score))),
            _ => None,
        },
        GenExpr::CardTag(c) => match eval_oracle(c, env)? {
            OracleVal::Card { tag, .. } => Some(OracleVal::Text(tag)),
            _ => None,
        },
        GenExpr::MatchTone {
            scrutinee,
            low,
            mid,
            high,
        } => match eval_oracle(scrutinee, env)? {
            OracleVal::Tone(ToneVal::Low) => eval_oracle(low, env),
            OracleVal::Tone(ToneVal::Mid) => eval_oracle(mid, env),
            OracleVal::Tone(ToneVal::High) => eval_oracle(high, env),
            _ => None,
        },
        GenExpr::MatchToken {
            scrutinee,
            blank,
            num_var,
            num_body,
            note_label,
            note_weight,
            note_body,
        } => match eval_oracle(scrutinee, env)? {
            OracleVal::TokenBlank => eval_oracle(blank, env),
            OracleVal::TokenNum(n) => {
                let mut next = env.clone();
                next.insert(num_var.clone(), OracleVal::Int(Width::I32, i128::from(n)));
                eval_oracle(num_body, &next)
            }
            OracleVal::TokenNote(label, weight) => {
                let mut next = env.clone();
                next.insert(note_label.clone(), OracleVal::Text(label));
                next.insert(
                    note_weight.clone(),
                    OracleVal::Int(Width::I64, i128::from(weight)),
                );
                eval_oracle(note_body, &next)
            }
            _ => None,
        },
        GenExpr::ListLen(list) => match eval_oracle(list, env)? {
            OracleVal::List(items) => Some(OracleVal::Int(Width::I64, items.len() as i128)),
            _ => None,
        },
        GenExpr::ListIndex(list, idx) => match eval_oracle(list, env)? {
            OracleVal::List(items) => items.get(*idx).cloned(),
            _ => None,
        },
        GenExpr::ListIn(item, list) => {
            let needle = eval_oracle(item, env)?;
            let OracleVal::List(items) = eval_oracle(list, env)? else {
                return None;
            };
            Some(OracleVal::Bool(items.contains(&needle)))
        }
        GenExpr::ListCount { var, list, pred } => {
            let OracleVal::List(items) = eval_oracle(list, env)? else {
                return None;
            };
            let mut total = 0i128;
            for item in items {
                let mut next = env.clone();
                next.insert(var.clone(), item);
                let OracleVal::Bool(ok) = eval_oracle(pred, &next)? else {
                    return None;
                };
                if ok {
                    total += 1;
                }
            }
            Some(OracleVal::Int(Width::I64, total))
        }
        GenExpr::ListAll { var, list, pred } => {
            let OracleVal::List(items) = eval_oracle(list, env)? else {
                return None;
            };
            let mut all = true;
            for item in items {
                let mut next = env.clone();
                next.insert(var.clone(), item);
                let OracleVal::Bool(ok) = eval_oracle(pred, &next)? else {
                    return None;
                };
                if !ok {
                    all = false;
                }
            }
            Some(OracleVal::Bool(all))
        }
        GenExpr::ListAny { var, list, pred } => {
            let OracleVal::List(items) = eval_oracle(list, env)? else {
                return None;
            };
            let mut any = false;
            for item in items {
                let mut next = env.clone();
                next.insert(var.clone(), item);
                let OracleVal::Bool(ok) = eval_oracle(pred, &next)? else {
                    return None;
                };
                if ok {
                    any = true;
                }
            }
            Some(OracleVal::Bool(any))
        }
        GenExpr::ListFor {
            var,
            list,
            filter,
            body,
            ..
        } => {
            let OracleVal::List(items) = eval_oracle(list, env)? else {
                return None;
            };
            let mut out = Vec::new();
            for item in items {
                let mut next = env.clone();
                next.insert(var.clone(), item);
                if let Some(f) = filter {
                    let OracleVal::Bool(keep) = eval_oracle(f, &next)? else {
                        return None;
                    };
                    if !keep {
                        continue;
                    }
                }
                out.push(eval_oracle(body, &next)?);
            }
            Some(OracleVal::List(out))
        }
        GenExpr::ListSum {
            width,
            var,
            list,
            filter,
            body,
        } => {
            let OracleVal::List(items) = eval_oracle(list, env)? else {
                return None;
            };
            let mut total = 0i128;
            for item in items {
                let mut next = env.clone();
                next.insert(var.clone(), item);
                if let Some(f) = filter {
                    let OracleVal::Bool(keep) = eval_oracle(f, &next)? else {
                        return None;
                    };
                    if !keep {
                        continue;
                    }
                }
                let OracleVal::Int(_, v) = eval_oracle(body, &next)? else {
                    return None;
                };
                total = checked_arith(*width, BinArith::Add, total, v)?;
            }
            Some(OracleVal::Int(*width, total))
        }
        GenExpr::ListSort { var, list, key } => {
            let OracleVal::List(items) = eval_oracle(list, env)? else {
                return None;
            };
            let mut keyed: Vec<(OracleVal, OracleVal)> = Vec::with_capacity(items.len());
            for item in items {
                let mut next = env.clone();
                next.insert(var.clone(), item.clone());
                let k = eval_oracle(key, &next)?;
                keyed.push((k, item));
            }
            // Stable sort by Accord's built-in order.
            keyed.sort_by(|(a, _), (b, _)| a.cmp_accord(b));
            Some(OracleVal::List(keyed.into_iter().map(|(_, v)| v).collect()))
        }
    }
}

/// Evaluates `case` in Rust without invoking any Accord code.
fn eval_case(case: &Case) -> Option<OracleVal> {
    let mut env = BTreeMap::new();
    if let Some(fold) = &case.fold {
        let mut total = i128::from(fold.init_total);
        let mut seen = 0i128;
        let mut stopped = false;
        for line in &fold.lines {
            if let Some(limit) = fold.stop_after
                && (stopped || seen >= i128::from(limit))
            {
                break;
            }
            let len = line.chars().count() as i128;
            let extra = if !fold.bonus_prefix.is_empty() && line.starts_with(&fold.bonus_prefix) {
                i128::from(fold.bonus)
            } else {
                0
            };
            let delta = checked_arith(
                Width::I64,
                BinArith::Mul,
                len,
                i128::from(fold.weight_per_char),
            )?;
            let delta = checked_arith(Width::I64, BinArith::Add, delta, extra)?;
            total = checked_arith(Width::I64, BinArith::Add, total, delta)?;
            seen = checked_arith(Width::I64, BinArith::Add, seen, 1)?;
            if let Some(limit) = fold.stop_after
                && seen >= i128::from(limit)
            {
                stopped = true;
            }
        }
        env.insert("fold_total".into(), OracleVal::Int(Width::I64, total));
        env.insert("fold_seen".into(), OracleVal::Int(Width::I64, seen));
    }
    eval_oracle(&case.body, &env)
}

fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn render_expr(expr: &GenExpr) -> String {
    match expr {
        GenExpr::Bool(b) => b.to_string(),
        GenExpr::Int(Width::U8, n) => format!("u8_val({n})"),
        GenExpr::Int(Width::I32, n) => format!("i32_val({n})"),
        GenExpr::Int(Width::I64, n) => format!("i64_val({n})"),
        GenExpr::Text(s) => escape_text(s),
        GenExpr::Tone(t) => format!("Tone.{}", t.name()),
        GenExpr::TokenBlank => "Token.Blank".to_string(),
        GenExpr::TokenNum(n) => format!("Token.Num(n: {})", render_expr(n)),
        GenExpr::TokenNote(l, w) => {
            format!(
                "Token.Note(label: {}, weight: {})",
                render_expr(l),
                render_expr(w)
            )
        }
        GenExpr::Card(t, s, g) => format!(
            "Card {{ tone: {}, score: {}, tag: {} }}",
            render_expr(t),
            render_expr(s),
            render_expr(g)
        ),
        GenExpr::List(ty, items) => {
            let inner: Vec<String> = items.iter().map(render_expr).collect();
            let helper = match ty {
                GenTy::ListI32 => "list_i32",
                GenTy::ListText => "list_text",
                GenTy::ListCard => "list_card",
                _ => unreachable!("list type"),
            };
            format!("{helper}([{}])", inner.join(", "))
        }
        GenExpr::Var(name, _) => name.clone(),
        GenExpr::Arith(_, op, l, r) => {
            format!("({} {} {})", render_expr(l), op.sym(), render_expr(r))
        }
        GenExpr::Neg(_, inner) => format!("(-({}))", render_expr(inner)),
        GenExpr::Not(inner) => format!("(not ({}))", render_expr(inner)),
        GenExpr::And(l, r) => format!("(({}) and ({}))", render_expr(l), render_expr(r)),
        GenExpr::Or(l, r) => format!("(({}) or ({}))", render_expr(l), render_expr(r)),
        GenExpr::Eq(l, r) => format!("(({}) == ({}))", render_expr(l), render_expr(r)),
        GenExpr::Ne(l, r) => format!("(({}) != ({}))", render_expr(l), render_expr(r)),
        GenExpr::Order(op, l, r) => {
            format!("(({}) {} ({}))", render_expr(l), op.sym(), render_expr(r))
        }
        GenExpr::If(c, a, b) => render_if(c, a, b),
        GenExpr::Let(name, val, body) => {
            format!(
                "{{\n    let {name} = ({})\n    {}\n}}",
                render_expr(val),
                render_expr(body)
            )
        }
        GenExpr::Concat(l, r) => format!("(({}) + ({}))", render_expr(l), render_expr(r)),
        GenExpr::TextLen(inner) => format!("length({})", render_expr(inner)),
        GenExpr::StartsWith(t, p) => {
            format!("starts_with({}, {})", render_expr(t), render_expr(p))
        }
        GenExpr::Slice(t, from, to) => format!("slice({}, {from}, {to})", render_expr(t)),
        GenExpr::Decimal(inner) => format!("decimal({})", render_expr(inner)),
        GenExpr::CardTone(c) => format!("({}).tone", render_expr(c)),
        GenExpr::CardScore(c) => format!("({}).score", render_expr(c)),
        GenExpr::CardTag(c) => format!("({}).tag", render_expr(c)),
        GenExpr::MatchTone {
            scrutinee,
            low,
            mid,
            high,
        } => format!(
            "match {} {{\n    | Low => {}\n    | Mid => {}\n    | High => {}\n}}",
            render_expr(scrutinee),
            render_expr(low),
            render_expr(mid),
            render_expr(high),
        ),
        GenExpr::MatchToken {
            scrutinee,
            blank,
            num_var,
            num_body,
            note_label,
            note_weight,
            note_body,
        } => format!(
            "match {} {{\n    | Blank => {}\n    | Num(n: {num_var}) => {}\n    | Note(label: {note_label}, weight: {note_weight}) => {}\n}}",
            render_expr(scrutinee),
            render_expr(blank),
            render_expr(num_body),
            render_expr(note_body),
        ),
        GenExpr::ListLen(list) => format!("length({})", render_expr(list)),
        GenExpr::ListIndex(list, idx) => format!("({})[{idx}]", render_expr(list)),
        GenExpr::ListIn(item, list) => {
            format!("(({}) in ({}))", render_expr(item), render_expr(list))
        }
        GenExpr::ListCount { var, list, pred } => {
            format!(
                "(count {var} in ({}): {})",
                render_expr(list),
                render_expr(pred)
            )
        }
        GenExpr::ListAll { var, list, pred } => {
            format!(
                "(all {var} in ({}): {})",
                render_expr(list),
                render_expr(pred)
            )
        }
        GenExpr::ListAny { var, list, pred } => {
            format!(
                "(any {var} in ({}): {})",
                render_expr(list),
                render_expr(pred)
            )
        }
        GenExpr::ListFor {
            var,
            list,
            filter,
            body,
            ..
        } => match filter {
            Some(f) => format!(
                "(for {var} in ({}) where {}: {})",
                render_expr(list),
                render_expr(f),
                render_expr(body)
            ),
            None => format!(
                "(for {var} in ({}): {})",
                render_expr(list),
                render_expr(body)
            ),
        },
        GenExpr::ListSum {
            var,
            list,
            filter,
            body,
            ..
        } => match filter {
            Some(f) => format!(
                "(sum {var} in ({}) where {}: {})",
                render_expr(list),
                render_expr(f),
                render_expr(body)
            ),
            None => format!(
                "(sum {var} in ({}): {})",
                render_expr(list),
                render_expr(body)
            ),
        },
        GenExpr::ListSort { var, list, key } => {
            format!(
                "(sort {var} in ({}) by {})",
                render_expr(list),
                render_expr(key)
            )
        }
    }
}

fn render_if(c: &GenExpr, a: &GenExpr, b: &GenExpr) -> String {
    let tail = match b {
        GenExpr::If(c2, a2, b2) => format!("else {}", render_if(c2, a2, b2)),
        other => format!("else {{ {} }}", render_expr(other)),
    };
    format!("if {} {{ {} }} {tail}", render_expr(c), render_expr(a))
}

fn render_case(case: &Case) -> String {
    let mut out = String::new();
    out.push_str(
        "pub enum Tone { Low, Mid, High }\n\
         pub enum Token { Blank, Num(n: i32), Note(label: Text, weight: i64) }\n\
         pub record Card { tone: Tone, score: i32, tag: Text }\n\
         \n\
         fn u8_val(x: u8) -> u8 { x }\n\
         fn i32_val(x: i32) -> i32 { x }\n\
         fn i64_val(x: i64) -> i64 { x }\n\
         fn list_i32(xs: List<i32>) -> List<i32> { xs }\n\
         fn list_text(xs: List<Text>) -> List<Text> { xs }\n\
         fn list_card(xs: List<Card>) -> List<Card> { xs }\n\n",
    );
    if let Some(fold) = &case.fold {
        out.push_str(
            "runtime type Chunks\n\
             runtime type Items\n\
             runtime fn stdin_chunks() -> Chunks / { stdin }\n\
             runtime fn items(chunks: Chunks, separator: u8, limit: i64) -> Items\n\
             \n\
             record FoldState { total: i64, seen: i64, stopped: Bool }\n\n",
        );
        let bonus_expr = if fold.bonus_prefix.is_empty() {
            "i64_val(0)".to_string()
        } else {
            format!(
                "if starts_with(item, {}) {{ i64_val({}) }} else {{ i64_val(0) }}",
                escape_text(&fold.bonus_prefix),
                fold.bonus
            )
        };
        let stopped_expr = match fold.stop_after {
            Some(limit) => format!("(r.seen + i64_val(1)) >= i64_val({limit})"),
            None => "false".to_string(),
        };
        let until_clause = if fold.stop_after.is_some() {
            " until r.stopped"
        } else {
            ""
        };
        out.push_str(&format!(
            "fn step(r: FoldState, item: Text) -> FoldState {{\n\
             \x20   let extra = {bonus_expr}\n\
             \x20   let delta = (length(item) * i64_val({})) + extra\n\
             \x20   FoldState {{ total: r.total + delta, seen: r.seen + i64_val(1), stopped: {stopped_expr} }}\n\
             }}\n\n\
             pub fn entry() -> {} / {{ stdin }} {{\n\
             \x20   let first = FoldState {{ total: i64_val({}), seen: i64_val(0), stopped: false }}\n\
             \x20   let fed = fold item in items(chunks: stdin_chunks(), separator: 10, limit: 4096) from r = first: step(r: r, item: item){until_clause}\n\
             \x20   let final_state = match fed {{\n\
             \x20       | Ended(last) => last\n\
             \x20       | Interrupted(state: last, message: _) => last\n\
             \x20   }}\n\
             \x20   let fold_total = (final_state.total)\n\
             \x20   let fold_seen = (final_state.seen)\n\
             \x20   {}\n\
             }}\n",
            fold.weight_per_char,
            case.ret.accord(),
            fold.init_total,
            render_expr(&case.body),
        ));
    } else {
        out.push_str(&format!(
            "pub fn entry() -> {} {{\n    {}\n}}\n",
            case.ret.accord(),
            render_expr(&case.body),
        ));
    }
    out
}

fn stdin_bytes(case: &Case) -> Vec<u8> {
    let Some(fold) = &case.fold else {
        return Vec::new();
    };
    let mut bytes = Vec::new();
    for line in &fold.lines {
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
    }
    bytes
}

struct Generator {
    rng: Seeded,
    next_var: usize,
}

/// Text corpus including empty, ASCII, multi-byte UTF-8 and a pair where
/// code-point order differs from UTF-16 code-unit order (`\u{ff5a}` < `\u{1d11e}`
/// by code point, `>` by UTF-16).
const TEXT_POOL: &[&str] = &[
    "",
    "a",
    "ab",
    "alpha",
    "beta",
    "é",
    "éa",
    "\u{ff5a}",
    "\u{1d11e}",
    "ok:1",
    "hi!",
];

impl Generator {
    fn new(seed: u64) -> Self {
        Self {
            rng: Seeded::for_program(seed as usize),
            next_var: 0,
        }
    }

    fn pick(&mut self, upper: usize) -> usize {
        (self.rng.next() as usize) % upper.max(1)
    }

    fn fresh(&mut self, prefix: &str) -> String {
        let id = self.next_var;
        self.next_var += 1;
        format!("{prefix}{id}")
    }

    fn text_lit(&mut self) -> String {
        TEXT_POOL[self.pick(TEXT_POOL.len())].to_string()
    }

    fn gen_case(&mut self, seed: u64) -> Case {
        let ret_choices = [
            GenTy::I64,
            GenTy::I32,
            GenTy::U8,
            GenTy::Bool,
            GenTy::Text,
            GenTy::Tone,
            GenTy::Token,
            GenTy::Card,
            GenTy::ListI32,
            GenTy::ListText,
            GenTy::ListCard,
        ];
        let ret = ret_choices[(seed as usize) % ret_choices.len()];
        let use_fold = seed.is_multiple_of(3);
        let fold = use_fold.then(|| {
            let line_count = 1 + self.pick(5);
            let lines: Vec<String> = (0..line_count).map(|_| self.text_lit()).collect();
            let init_total = (self.pick(21) as i64) - 10;
            let weight_per_char = 1 + (self.pick(5) as i64);
            let bonus_prefix = if self.pick(2) == 0 {
                "a".to_string()
            } else {
                "é".to_string()
            };
            let bonus = (self.pick(7) as i64) - 2;
            let stop_after = if line_count >= 2 && self.pick(2) == 0 {
                Some(1 + (self.pick(line_count - 1) as i64))
            } else {
                None
            };
            FoldPart {
                lines,
                init_total,
                weight_per_char,
                bonus_prefix,
                bonus,
                stop_after,
            }
        });

        let mut env = Vec::new();
        if fold.is_some() {
            env.push(("fold_total".to_string(), GenTy::I64));
            env.push(("fold_seen".to_string(), GenTy::I64));
        }

        // Regenerate if a random arithmetic combination overflows or slices out of bounds.
        for _ in 0..32 {
            let mut body = self.gen_expr(ret, 3, false, &env);
            // Ensure fold cases actually observe `fold_total` / `fold_seen` so
            // fold execution is always live in the output.
            if fold.is_some()
                && !expr_uses_var(&body, "fold_total")
                && !expr_uses_var(&body, "fold_seen")
            {
                let fold_obs = GenExpr::Arith(
                    Width::I64,
                    BinArith::Add,
                    Box::new(GenExpr::Var("fold_total".into(), GenTy::I64)),
                    Box::new(GenExpr::Var("fold_seen".into(), GenTy::I64)),
                );
                body = match ret {
                    GenTy::I64 => GenExpr::Arith(
                        Width::I64,
                        BinArith::Add,
                        Box::new(body),
                        Box::new(fold_obs),
                    ),
                    GenTy::Text => GenExpr::Concat(
                        Box::new(body),
                        Box::new(GenExpr::Decimal(Box::new(fold_obs))),
                    ),
                    GenTy::Bool => GenExpr::Eq(
                        Box::new(body),
                        Box::new(GenExpr::Eq(
                            Box::new(GenExpr::Var("fold_seen".into(), GenTy::I64)),
                            Box::new(GenExpr::Int(
                                Width::I64,
                                i128::from(fold.as_ref().and_then(|f| f.stop_after).unwrap_or(1)),
                            )),
                        )),
                    ),
                    _ => GenExpr::If(
                        Box::new(GenExpr::Eq(
                            Box::new(GenExpr::Var("fold_seen".into(), GenTy::I64)),
                            Box::new(GenExpr::Int(
                                Width::I64,
                                i128::from(fold.as_ref().and_then(|f| f.stop_after).unwrap_or(1)),
                            )),
                        )),
                        Box::new(body),
                        Box::new(self.gen_leaf(ret, &env)),
                    ),
                };
            }
            let candidate = Case {
                seed,
                ret,
                body,
                fold: fold.clone(),
            };
            if eval_case(&candidate).is_some() {
                return candidate;
            }
        }
        // Fallback: depth-1 expression always evaluates cleanly.
        let body = self.gen_leaf(ret, &env);
        Case {
            seed,
            ret,
            body,
            fold,
        }
    }

    fn gen_leaf(&mut self, ty: GenTy, env: &[(String, GenTy)]) -> GenExpr {
        let matching: Vec<&(String, GenTy)> = env.iter().filter(|(_, t)| *t == ty).collect();
        if !matching.is_empty() && self.pick(3) == 0 {
            let (name, t) = matching[self.pick(matching.len())];
            return GenExpr::Var(name.clone(), *t);
        }
        match ty {
            GenTy::Bool => GenExpr::Bool(self.pick(2) == 0),
            GenTy::U8 => GenExpr::Int(Width::U8, self.pick(30) as i128),
            GenTy::I32 => GenExpr::Int(Width::I32, (self.pick(81) as i128) - 40),
            GenTy::I64 => GenExpr::Int(Width::I64, (self.pick(201) as i128) - 100),
            GenTy::Text => GenExpr::Text(self.text_lit()),
            GenTy::Tone => GenExpr::Tone(ToneVal::ALL[self.pick(3)]),
            GenTy::Token => match self.pick(3) {
                0 => GenExpr::TokenBlank,
                1 => GenExpr::TokenNum(Box::new(self.gen_leaf(GenTy::I32, env))),
                _ => GenExpr::TokenNote(
                    Box::new(self.gen_leaf(GenTy::Text, env)),
                    Box::new(self.gen_leaf(GenTy::I64, env)),
                ),
            },
            GenTy::Card => GenExpr::Card(
                Box::new(self.gen_leaf(GenTy::Tone, env)),
                Box::new(self.gen_leaf(GenTy::I32, env)),
                Box::new(self.gen_leaf(GenTy::Text, env)),
            ),
            GenTy::ListI32 | GenTy::ListText | GenTy::ListCard => {
                let elem = ty.elem().expect("list elem");
                let len = self.pick(4);
                let items = (0..len).map(|_| self.gen_leaf(elem, env)).collect();
                GenExpr::List(ty, items)
            }
        }
    }

    fn gen_expr(
        &mut self,
        ty: GenTy,
        depth: usize,
        in_comp: bool,
        env: &[(String, GenTy)],
    ) -> GenExpr {
        if depth == 0 {
            return self.gen_leaf(ty, env);
        }

        // Control flow & binding shared across all types.
        match self.pick(12) {
            0 => {
                let c = self.gen_expr(GenTy::Bool, depth - 1, in_comp, env);
                let a = self.gen_expr(ty, depth - 1, in_comp, env);
                let b = self.gen_expr(ty, depth - 1, in_comp, env);
                return GenExpr::If(Box::new(c), Box::new(a), Box::new(b));
            }
            1 => {
                let bind_choices = [
                    GenTy::I32,
                    GenTy::I64,
                    GenTy::U8,
                    GenTy::Text,
                    GenTy::Tone,
                    GenTy::Token,
                    GenTy::Card,
                    GenTy::ListI32,
                ];
                let bind_ty = bind_choices[self.pick(bind_choices.len())];
                let val = self.gen_expr(bind_ty, depth - 1, in_comp, env);
                let name = self.fresh("v");
                let mut next = env.to_vec();
                next.push((name.clone(), bind_ty));
                let body = self.gen_expr(ty, depth - 1, in_comp, &next);
                return GenExpr::Let(name, Box::new(val), Box::new(body));
            }
            2 => {
                let scrutinee = self.gen_expr(GenTy::Tone, depth - 1, in_comp, env);
                let low = self.gen_expr(ty, depth - 1, in_comp, env);
                let mid = self.gen_expr(ty, depth - 1, in_comp, env);
                let high = self.gen_expr(ty, depth - 1, in_comp, env);
                return GenExpr::MatchTone {
                    scrutinee: Box::new(scrutinee),
                    low: Box::new(low),
                    mid: Box::new(mid),
                    high: Box::new(high),
                };
            }
            3 => {
                let scrutinee = self.gen_expr(GenTy::Token, depth - 1, in_comp, env);
                let blank = self.gen_expr(ty, depth - 1, in_comp, env);
                let num_var = self.fresh("n");
                let mut num_env = env.to_vec();
                num_env.push((num_var.clone(), GenTy::I32));
                let num_body = self.gen_expr(ty, depth - 1, in_comp, &num_env);
                let note_label = self.fresh("s");
                let note_weight = self.fresh("w");
                let mut note_env = env.to_vec();
                note_env.push((note_label.clone(), GenTy::Text));
                note_env.push((note_weight.clone(), GenTy::I64));
                let note_body = self.gen_expr(ty, depth - 1, in_comp, &note_env);
                return GenExpr::MatchToken {
                    scrutinee: Box::new(scrutinee),
                    blank: Box::new(blank),
                    num_var,
                    num_body: Box::new(num_body),
                    note_label,
                    note_weight,
                    note_body: Box::new(note_body),
                };
            }
            _ => {}
        }

        match ty {
            GenTy::Bool => self.gen_bool(depth, in_comp, env),
            GenTy::U8 | GenTy::I32 | GenTy::I64 => self.gen_int(ty, depth, in_comp, env),
            GenTy::Text => self.gen_text(depth, in_comp, env),
            GenTy::Tone => match self.pick(3) {
                0 => GenExpr::CardTone(Box::new(self.gen_expr(
                    GenTy::Card,
                    depth - 1,
                    in_comp,
                    env,
                ))),
                _ => self.gen_leaf(GenTy::Tone, env),
            },
            GenTy::Token => match self.pick(3) {
                0 => GenExpr::TokenBlank,
                1 => {
                    GenExpr::TokenNum(Box::new(self.gen_expr(GenTy::I32, depth - 1, in_comp, env)))
                }
                _ => GenExpr::TokenNote(
                    Box::new(self.gen_expr(GenTy::Text, depth - 1, in_comp, env)),
                    Box::new(self.gen_expr(GenTy::I64, depth - 1, in_comp, env)),
                ),
            },
            GenTy::Card => match self.pick(3) {
                0 => {
                    let list = self.gen_nonempty_list(GenTy::ListCard, depth - 1, in_comp, env);
                    GenExpr::ListIndex(Box::new(list), 0)
                }
                _ => GenExpr::Card(
                    Box::new(self.gen_expr(GenTy::Tone, depth - 1, in_comp, env)),
                    Box::new(self.gen_expr(GenTy::I32, depth - 1, in_comp, env)),
                    Box::new(self.gen_expr(GenTy::Text, depth - 1, in_comp, env)),
                ),
            },
            GenTy::ListI32 | GenTy::ListText | GenTy::ListCard => {
                self.gen_list(ty, depth, in_comp, env)
            }
        }
    }

    fn gen_bool(&mut self, depth: usize, in_comp: bool, env: &[(String, GenTy)]) -> GenExpr {
        let choices = if in_comp { 6 } else { 8 };
        match self.pick(choices) {
            0 => GenExpr::Not(Box::new(self.gen_expr(
                GenTy::Bool,
                depth - 1,
                in_comp,
                env,
            ))),
            1 => {
                let l = self.gen_expr(GenTy::Bool, depth - 1, in_comp, env);
                let r = self.gen_expr(GenTy::Bool, depth - 1, in_comp, env);
                if self.pick(2) == 0 {
                    GenExpr::And(Box::new(l), Box::new(r))
                } else {
                    GenExpr::Or(Box::new(l), Box::new(r))
                }
            }
            2 => {
                let eq_types = [
                    GenTy::U8,
                    GenTy::I32,
                    GenTy::I64,
                    GenTy::Text,
                    GenTy::Tone,
                    GenTy::Token,
                    GenTy::Card,
                ];
                let t = eq_types[self.pick(eq_types.len())];
                let l = self.gen_expr(t, depth - 1, in_comp, env);
                let r = self.gen_expr(t, depth - 1, in_comp, env);
                if self.pick(2) == 0 {
                    GenExpr::Eq(Box::new(l), Box::new(r))
                } else {
                    GenExpr::Ne(Box::new(l), Box::new(r))
                }
            }
            3 => {
                // Include boundary cases: equal operands (catches `<` vs `<=`)
                // and UTF-16 vs code-point order (`\u{ff5a}` vs `\u{1d11e}`).
                match self.pick(4) {
                    0 => {
                        let t = [GenTy::U8, GenTy::I32, GenTy::I64, GenTy::Tone][self.pick(4)];
                        let v = self.gen_expr(t, depth - 1, in_comp, env);
                        GenExpr::Order(CmpOp::Lt, Box::new(v.clone()), Box::new(v))
                    }
                    1 => GenExpr::Order(
                        CmpOp::Lt,
                        Box::new(GenExpr::Text("\u{ff5a}".to_string())),
                        Box::new(GenExpr::Text("\u{1d11e}".to_string())),
                    ),
                    _ => {
                        let ord_types = [
                            GenTy::U8,
                            GenTy::I32,
                            GenTy::I64,
                            GenTy::Text,
                            GenTy::Tone,
                            GenTy::Card,
                        ];
                        let t = ord_types[self.pick(ord_types.len())];
                        let l = self.gen_expr(t, depth - 1, in_comp, env);
                        let r = self.gen_expr(t, depth - 1, in_comp, env);
                        let ops = [CmpOp::Lt, CmpOp::Le, CmpOp::Gt, CmpOp::Ge];
                        GenExpr::Order(ops[self.pick(ops.len())], Box::new(l), Box::new(r))
                    }
                }
            }
            4 => GenExpr::StartsWith(
                Box::new(self.gen_expr(GenTy::Text, depth - 1, in_comp, env)),
                Box::new(self.gen_expr(GenTy::Text, depth - 1, in_comp, env)),
            ),
            5 => {
                let list_ty = if self.pick(2) == 0 {
                    GenTy::ListI32
                } else {
                    GenTy::ListText
                };
                let elem = list_ty.elem().expect("elem");
                GenExpr::ListIn(
                    Box::new(self.gen_expr(elem, depth - 1, in_comp, env)),
                    Box::new(self.gen_expr(list_ty, depth - 1, in_comp, env)),
                )
            }
            6 => {
                let list_ty = if self.pick(2) == 0 {
                    GenTy::ListI32
                } else {
                    GenTy::ListCard
                };
                let elem = list_ty.elem().expect("elem");
                let list = self.gen_expr(list_ty, depth - 1, true, env);
                let var = self.fresh("x");
                let mut next = env.to_vec();
                next.push((var.clone(), elem));
                let pred = self.gen_expr(GenTy::Bool, depth - 1, true, &next);
                GenExpr::ListAll {
                    var,
                    list: Box::new(list),
                    pred: Box::new(pred),
                }
            }
            _ => {
                let list_ty = if self.pick(2) == 0 {
                    GenTy::ListI32
                } else {
                    GenTy::ListText
                };
                let elem = list_ty.elem().expect("elem");
                let list = self.gen_expr(list_ty, depth - 1, true, env);
                let var = self.fresh("x");
                let mut next = env.to_vec();
                next.push((var.clone(), elem));
                let pred = self.gen_expr(GenTy::Bool, depth - 1, true, &next);
                GenExpr::ListAny {
                    var,
                    list: Box::new(list),
                    pred: Box::new(pred),
                }
            }
        }
    }

    fn gen_int(
        &mut self,
        ty: GenTy,
        depth: usize,
        in_comp: bool,
        env: &[(String, GenTy)],
    ) -> GenExpr {
        let width = ty.is_int().expect("int width");
        let max_choice = match ty {
            GenTy::U8 => 3,
            GenTy::I32 => {
                if in_comp {
                    5
                } else {
                    6
                }
            }
            GenTy::I64 => {
                if in_comp {
                    4
                } else {
                    7
                }
            }
            _ => unreachable!(),
        };
        match self.pick(max_choice) {
            0 => {
                let ops = match width {
                    Width::U8 => [BinArith::Add, BinArith::Add, BinArith::Mul],
                    Width::I32 | Width::I64 => [BinArith::Add, BinArith::Sub, BinArith::Mul],
                };
                let op = ops[self.pick(ops.len())];
                let l = self.gen_expr(ty, depth - 1, in_comp, env);
                let r = self.gen_expr(ty, depth - 1, in_comp, env);
                GenExpr::Arith(width, op, Box::new(l), Box::new(r))
            }
            1 if width != Width::U8 => {
                GenExpr::Neg(width, Box::new(self.gen_expr(ty, depth - 1, in_comp, env)))
            }
            2 if ty == GenTy::I32 => GenExpr::CardScore(Box::new(self.gen_expr(
                GenTy::Card,
                depth - 1,
                in_comp,
                env,
            ))),
            3 if ty == GenTy::I32 => {
                let list = self.gen_nonempty_list(GenTy::ListI32, depth - 1, in_comp, env);
                GenExpr::ListIndex(Box::new(list), 0)
            }
            2 if ty == GenTy::I64 => GenExpr::TextLen(Box::new(self.gen_expr(
                GenTy::Text,
                depth - 1,
                in_comp,
                env,
            ))),
            3 if ty == GenTy::I64 => {
                let list_ty = [GenTy::ListI32, GenTy::ListText, GenTy::ListCard][self.pick(3)];
                GenExpr::ListLen(Box::new(self.gen_expr(list_ty, depth - 1, in_comp, env)))
            }
            4 if ty == GenTy::I64 && !in_comp => {
                let list_ty = if self.pick(2) == 0 {
                    GenTy::ListI32
                } else {
                    GenTy::ListCard
                };
                let elem = list_ty.elem().expect("elem");
                let list = self.gen_expr(list_ty, depth - 1, true, env);
                let var = self.fresh("c");
                let mut next = env.to_vec();
                next.push((var.clone(), elem));
                let pred = self.gen_expr(GenTy::Bool, depth - 1, true, &next);
                GenExpr::ListCount {
                    var,
                    list: Box::new(list),
                    pred: Box::new(pred),
                }
            }
            _ if !in_comp && width != Width::U8 => {
                let list_ty = if self.pick(2) == 0 {
                    GenTy::ListI32
                } else {
                    GenTy::ListCard
                };
                let elem = list_ty.elem().expect("elem");
                let list = self.gen_expr(list_ty, depth - 1, true, env);
                let var = self.fresh("m");
                let mut next = env.to_vec();
                next.push((var.clone(), elem));
                let filter = (self.pick(2) == 0)
                    .then(|| Box::new(self.gen_expr(GenTy::Bool, depth - 1, true, &next)));
                let body = self.gen_expr(ty, depth - 1, true, &next);
                GenExpr::ListSum {
                    width,
                    var,
                    list: Box::new(list),
                    filter,
                    body: Box::new(body),
                }
            }
            _ => self.gen_leaf(ty, env),
        }
    }

    fn gen_text(&mut self, depth: usize, in_comp: bool, env: &[(String, GenTy)]) -> GenExpr {
        match self.pick(6) {
            0 => GenExpr::Concat(
                Box::new(self.gen_expr(GenTy::Text, depth - 1, in_comp, env)),
                Box::new(self.gen_expr(GenTy::Text, depth - 1, in_comp, env)),
            ),
            1 => {
                let int_ty = [GenTy::U8, GenTy::I32, GenTy::I64][self.pick(3)];
                GenExpr::Decimal(Box::new(self.gen_expr(int_ty, depth - 1, in_comp, env)))
            }
            2 => GenExpr::CardTag(Box::new(self.gen_expr(
                GenTy::Card,
                depth - 1,
                in_comp,
                env,
            ))),
            3 => {
                // Non-empty text with safe code-point slice bounds.
                let base = ["alpha", "éa\u{1d11e}", "\u{ff5a}\u{1d11e}z", "ok:12"][self.pick(4)];
                let chars = base.chars().count();
                let from = self.pick(chars);
                let to = from + self.pick(chars - from + 1);
                GenExpr::Slice(Box::new(GenExpr::Text(base.to_string())), from, to)
            }
            4 => {
                let list = self.gen_nonempty_list(GenTy::ListText, depth - 1, in_comp, env);
                GenExpr::ListIndex(Box::new(list), 0)
            }
            _ => self.gen_leaf(GenTy::Text, env),
        }
    }

    fn gen_nonempty_list(
        &mut self,
        ty: GenTy,
        depth: usize,
        in_comp: bool,
        env: &[(String, GenTy)],
    ) -> GenExpr {
        let elem = ty.elem().expect("elem");
        let len = 1 + self.pick(3);
        let items = (0..len)
            .map(|_| self.gen_expr(elem, depth, in_comp, env))
            .collect();
        GenExpr::List(ty, items)
    }

    fn gen_list(
        &mut self,
        ty: GenTy,
        depth: usize,
        in_comp: bool,
        env: &[(String, GenTy)],
    ) -> GenExpr {
        let elem = ty.elem().expect("elem");
        let choice = if in_comp { 0 } else { self.pick(3) };
        match choice {
            0 => {
                let len = self.pick(4);
                let items = (0..len)
                    .map(|_| self.gen_expr(elem, depth - 1, in_comp, env))
                    .collect();
                GenExpr::List(ty, items)
            }
            1 => {
                let src_ty = [GenTy::ListI32, GenTy::ListText, GenTy::ListCard][self.pick(3)];
                let src_elem = src_ty.elem().expect("src elem");
                let list = self.gen_expr(src_ty, depth - 1, true, env);
                let var = self.fresh("e");
                let mut next = env.to_vec();
                next.push((var.clone(), src_elem));
                let filter = (self.pick(2) == 0)
                    .then(|| Box::new(self.gen_expr(GenTy::Bool, depth - 1, true, &next)));
                let body = self.gen_expr(elem, depth - 1, true, &next);
                GenExpr::ListFor {
                    var,
                    out_ty: ty,
                    list: Box::new(list),
                    filter,
                    body: Box::new(body),
                }
            }
            _ => {
                let list = self.gen_expr(ty, depth - 1, true, env);
                let var = self.fresh("k");
                let mut next = env.to_vec();
                next.push((var.clone(), elem));
                let key_ty = [GenTy::I32, GenTy::Text, GenTy::Tone][self.pick(3)];
                let key = self.gen_expr(key_ty, depth - 1, true, &next);
                GenExpr::ListSort {
                    var,
                    list: Box::new(list),
                    key: Box::new(key),
                }
            }
        }
    }
}

/// Keep reducing while a smaller candidate still exhibits the same failure.
fn shrink<T: Clone>(original: &T, smaller: impl Fn(&T) -> Vec<T>, fails: impl Fn(&T) -> bool) -> T {
    let mut current = original.clone();
    while let Some(next) = smaller(&current).into_iter().find(&fails) {
        current = next;
    }
    current
}

fn default_literal(ty: GenTy) -> GenExpr {
    match ty {
        GenTy::Bool => GenExpr::Bool(false),
        GenTy::U8 => GenExpr::Int(Width::U8, 0),
        GenTy::I32 => GenExpr::Int(Width::I32, 0),
        GenTy::I64 => GenExpr::Int(Width::I64, 0),
        GenTy::Text => GenExpr::Text(String::new()),
        GenTy::Tone => GenExpr::Tone(ToneVal::Low),
        GenTy::Token => GenExpr::TokenBlank,
        GenTy::Card => GenExpr::Card(
            Box::new(GenExpr::Tone(ToneVal::Low)),
            Box::new(GenExpr::Int(Width::I32, 0)),
            Box::new(GenExpr::Text(String::new())),
        ),
        GenTy::ListI32 | GenTy::ListText | GenTy::ListCard => GenExpr::List(ty, Vec::new()),
    }
}

fn expr_uses_var(expr: &GenExpr, name: &str) -> bool {
    match expr {
        GenExpr::Var(n, _) => n == name,
        GenExpr::Bool(_)
        | GenExpr::Int(..)
        | GenExpr::Text(_)
        | GenExpr::Tone(_)
        | GenExpr::TokenBlank => false,
        GenExpr::TokenNum(a)
        | GenExpr::Neg(_, a)
        | GenExpr::Not(a)
        | GenExpr::TextLen(a)
        | GenExpr::Slice(a, ..)
        | GenExpr::Decimal(a)
        | GenExpr::CardTone(a)
        | GenExpr::CardScore(a)
        | GenExpr::CardTag(a)
        | GenExpr::ListLen(a)
        | GenExpr::ListIndex(a, _) => expr_uses_var(a, name),
        GenExpr::TokenNote(a, b)
        | GenExpr::Arith(_, _, a, b)
        | GenExpr::And(a, b)
        | GenExpr::Or(a, b)
        | GenExpr::Eq(a, b)
        | GenExpr::Ne(a, b)
        | GenExpr::Order(_, a, b)
        | GenExpr::Concat(a, b)
        | GenExpr::StartsWith(a, b)
        | GenExpr::ListIn(a, b) => expr_uses_var(a, name) || expr_uses_var(b, name),
        GenExpr::Card(a, b, c) | GenExpr::If(a, b, c) => {
            expr_uses_var(a, name) || expr_uses_var(b, name) || expr_uses_var(c, name)
        }
        GenExpr::List(_, items) => items.iter().any(|i| expr_uses_var(i, name)),
        GenExpr::Let(v, val, body) => {
            expr_uses_var(val, name) || (v != name && expr_uses_var(body, name))
        }
        GenExpr::MatchTone {
            scrutinee,
            low,
            mid,
            high,
        } => {
            expr_uses_var(scrutinee, name)
                || expr_uses_var(low, name)
                || expr_uses_var(mid, name)
                || expr_uses_var(high, name)
        }
        GenExpr::MatchToken {
            scrutinee,
            blank,
            num_var,
            num_body,
            note_label,
            note_weight,
            note_body,
        } => {
            expr_uses_var(scrutinee, name)
                || expr_uses_var(blank, name)
                || (num_var != name && expr_uses_var(num_body, name))
                || (note_label != name && note_weight != name && expr_uses_var(note_body, name))
        }
        GenExpr::ListCount { var, list, pred }
        | GenExpr::ListAll { var, list, pred }
        | GenExpr::ListAny { var, list, pred } => {
            expr_uses_var(list, name) || (var != name && expr_uses_var(pred, name))
        }
        GenExpr::ListFor {
            var,
            list,
            filter,
            body,
            ..
        }
        | GenExpr::ListSum {
            var,
            list,
            filter,
            body,
            ..
        } => {
            expr_uses_var(list, name)
                || (var != name
                    && (filter.as_deref().is_some_and(|f| expr_uses_var(f, name))
                        || expr_uses_var(body, name)))
        }
        GenExpr::ListSort { var, list, key } => {
            expr_uses_var(list, name) || (var != name && expr_uses_var(key, name))
        }
    }
}

fn expr_ty(expr: &GenExpr) -> GenTy {
    match expr {
        GenExpr::Bool(_)
        | GenExpr::Not(_)
        | GenExpr::And(..)
        | GenExpr::Or(..)
        | GenExpr::Eq(..)
        | GenExpr::Ne(..)
        | GenExpr::Order(..)
        | GenExpr::StartsWith(..)
        | GenExpr::ListIn(..)
        | GenExpr::ListAll { .. }
        | GenExpr::ListAny { .. } => GenTy::Bool,
        GenExpr::Int(Width::U8, _)
        | GenExpr::Arith(Width::U8, ..)
        | GenExpr::Neg(Width::U8, _)
        | GenExpr::ListSum {
            width: Width::U8, ..
        } => GenTy::U8,
        GenExpr::Int(Width::I32, _)
        | GenExpr::Arith(Width::I32, ..)
        | GenExpr::Neg(Width::I32, _)
        | GenExpr::CardScore(_)
        | GenExpr::ListSum {
            width: Width::I32, ..
        } => GenTy::I32,
        GenExpr::Int(Width::I64, _)
        | GenExpr::Arith(Width::I64, ..)
        | GenExpr::Neg(Width::I64, _)
        | GenExpr::TextLen(_)
        | GenExpr::ListLen(_)
        | GenExpr::ListCount { .. }
        | GenExpr::ListSum {
            width: Width::I64, ..
        } => GenTy::I64,
        GenExpr::Text(_)
        | GenExpr::Concat(..)
        | GenExpr::Slice(..)
        | GenExpr::Decimal(_)
        | GenExpr::CardTag(_) => GenTy::Text,
        GenExpr::Tone(_) | GenExpr::CardTone(_) => GenTy::Tone,
        GenExpr::TokenBlank | GenExpr::TokenNum(_) | GenExpr::TokenNote(..) => GenTy::Token,
        GenExpr::Card(..) => GenTy::Card,
        GenExpr::List(ty, _) | GenExpr::ListFor { out_ty: ty, .. } => *ty,
        GenExpr::Var(_, ty) => *ty,
        GenExpr::If(_, a, _) | GenExpr::Let(_, _, a) => expr_ty(a),
        GenExpr::MatchTone { low, .. } => expr_ty(low),
        GenExpr::MatchToken { blank, .. } => expr_ty(blank),
        GenExpr::ListIndex(list, _) => expr_ty(list).elem().expect("list elem"),
        GenExpr::ListSort { list, .. } => expr_ty(list),
    }
}

/// Structurally smaller well-typed candidates for `expr` of type `ty`.
fn smaller_expr(expr: &GenExpr, ty: GenTy) -> Vec<GenExpr> {
    let mut out = Vec::new();
    let lit = default_literal(ty);
    if *expr != lit {
        out.push(lit);
    }
    match expr {
        GenExpr::If(c, a, b) => {
            out.push((**a).clone());
            out.push((**b).clone());
            for c2 in smaller_expr(c, GenTy::Bool) {
                out.push(GenExpr::If(Box::new(c2), a.clone(), b.clone()));
            }
            for a2 in smaller_expr(a, ty) {
                out.push(GenExpr::If(c.clone(), Box::new(a2), b.clone()));
            }
            for b2 in smaller_expr(b, ty) {
                out.push(GenExpr::If(c.clone(), a.clone(), Box::new(b2)));
            }
        }
        GenExpr::Let(name, val, body) => {
            if !expr_uses_var(body, name) {
                out.push((**body).clone());
            }
            for val2 in smaller_expr(val, expr_ty(val)) {
                out.push(GenExpr::Let(name.clone(), Box::new(val2), body.clone()));
            }
            for body2 in smaller_expr(body, ty) {
                out.push(GenExpr::Let(name.clone(), val.clone(), Box::new(body2)));
            }
        }
        GenExpr::MatchTone {
            scrutinee,
            low,
            mid,
            high,
        } => {
            out.push((**low).clone());
            out.push((**mid).clone());
            out.push((**high).clone());
            for s2 in smaller_expr(scrutinee, GenTy::Tone) {
                out.push(GenExpr::MatchTone {
                    scrutinee: Box::new(s2),
                    low: low.clone(),
                    mid: mid.clone(),
                    high: high.clone(),
                });
            }
            for low2 in smaller_expr(low, ty) {
                out.push(GenExpr::MatchTone {
                    scrutinee: scrutinee.clone(),
                    low: Box::new(low2),
                    mid: mid.clone(),
                    high: high.clone(),
                });
            }
            for mid2 in smaller_expr(mid, ty) {
                out.push(GenExpr::MatchTone {
                    scrutinee: scrutinee.clone(),
                    low: low.clone(),
                    mid: Box::new(mid2),
                    high: high.clone(),
                });
            }
            for high2 in smaller_expr(high, ty) {
                out.push(GenExpr::MatchTone {
                    scrutinee: scrutinee.clone(),
                    low: low.clone(),
                    mid: mid.clone(),
                    high: Box::new(high2),
                });
            }
        }
        GenExpr::MatchToken {
            scrutinee,
            blank,
            num_var,
            num_body,
            note_label,
            note_weight,
            note_body,
        } => {
            out.push((**blank).clone());
            if !expr_uses_var(num_body, num_var) {
                out.push((**num_body).clone());
            }
            if !expr_uses_var(note_body, note_label) && !expr_uses_var(note_body, note_weight) {
                out.push((**note_body).clone());
            }
            for s2 in smaller_expr(scrutinee, GenTy::Token) {
                out.push(GenExpr::MatchToken {
                    scrutinee: Box::new(s2),
                    blank: blank.clone(),
                    num_var: num_var.clone(),
                    num_body: num_body.clone(),
                    note_label: note_label.clone(),
                    note_weight: note_weight.clone(),
                    note_body: note_body.clone(),
                });
            }
            for b2 in smaller_expr(blank, ty) {
                out.push(GenExpr::MatchToken {
                    scrutinee: scrutinee.clone(),
                    blank: Box::new(b2),
                    num_var: num_var.clone(),
                    num_body: num_body.clone(),
                    note_label: note_label.clone(),
                    note_weight: note_weight.clone(),
                    note_body: note_body.clone(),
                });
            }
            for n2 in smaller_expr(num_body, ty) {
                out.push(GenExpr::MatchToken {
                    scrutinee: scrutinee.clone(),
                    blank: blank.clone(),
                    num_var: num_var.clone(),
                    num_body: Box::new(n2),
                    note_label: note_label.clone(),
                    note_weight: note_weight.clone(),
                    note_body: note_body.clone(),
                });
            }
            for nb2 in smaller_expr(note_body, ty) {
                out.push(GenExpr::MatchToken {
                    scrutinee: scrutinee.clone(),
                    blank: blank.clone(),
                    num_var: num_var.clone(),
                    num_body: num_body.clone(),
                    note_label: note_label.clone(),
                    note_weight: note_weight.clone(),
                    note_body: Box::new(nb2),
                });
            }
        }
        GenExpr::Arith(w, op, l, r) => {
            out.push((**l).clone());
            out.push((**r).clone());
            for l2 in smaller_expr(l, ty) {
                out.push(GenExpr::Arith(*w, *op, Box::new(l2), r.clone()));
            }
            for r2 in smaller_expr(r, ty) {
                out.push(GenExpr::Arith(*w, *op, l.clone(), Box::new(r2)));
            }
        }
        GenExpr::Neg(w, inner) => {
            out.push((**inner).clone());
            for i2 in smaller_expr(inner, ty) {
                out.push(GenExpr::Neg(*w, Box::new(i2)));
            }
        }
        GenExpr::Not(inner) => {
            out.push((**inner).clone());
            for i2 in smaller_expr(inner, GenTy::Bool) {
                out.push(GenExpr::Not(Box::new(i2)));
            }
        }
        GenExpr::And(l, r) => {
            out.push((**l).clone());
            out.push((**r).clone());
            for l2 in smaller_expr(l, GenTy::Bool) {
                out.push(GenExpr::And(Box::new(l2), r.clone()));
            }
            for r2 in smaller_expr(r, GenTy::Bool) {
                out.push(GenExpr::And(l.clone(), Box::new(r2)));
            }
        }
        GenExpr::Or(l, r) => {
            out.push((**l).clone());
            out.push((**r).clone());
            for l2 in smaller_expr(l, GenTy::Bool) {
                out.push(GenExpr::Or(Box::new(l2), r.clone()));
            }
            for r2 in smaller_expr(r, GenTy::Bool) {
                out.push(GenExpr::Or(l.clone(), Box::new(r2)));
            }
        }
        GenExpr::Concat(l, r) => {
            out.push((**l).clone());
            out.push((**r).clone());
            for l2 in smaller_expr(l, GenTy::Text) {
                out.push(GenExpr::Concat(Box::new(l2), r.clone()));
            }
            for r2 in smaller_expr(r, GenTy::Text) {
                out.push(GenExpr::Concat(l.clone(), Box::new(r2)));
            }
        }
        GenExpr::Eq(l, r) => {
            let child_ty = expr_ty(l);
            for l2 in smaller_expr(l, child_ty) {
                out.push(GenExpr::Eq(Box::new(l2), r.clone()));
            }
            for r2 in smaller_expr(r, child_ty) {
                out.push(GenExpr::Eq(l.clone(), Box::new(r2)));
            }
        }
        GenExpr::Ne(l, r) => {
            let child_ty = expr_ty(l);
            for l2 in smaller_expr(l, child_ty) {
                out.push(GenExpr::Ne(Box::new(l2), r.clone()));
            }
            for r2 in smaller_expr(r, child_ty) {
                out.push(GenExpr::Ne(l.clone(), Box::new(r2)));
            }
        }
        GenExpr::Order(op, l, r) => {
            let child_ty = expr_ty(l);
            for l2 in smaller_expr(l, child_ty) {
                out.push(GenExpr::Order(*op, Box::new(l2), r.clone()));
            }
            for r2 in smaller_expr(r, child_ty) {
                out.push(GenExpr::Order(*op, l.clone(), Box::new(r2)));
            }
        }
        GenExpr::StartsWith(t, p) => {
            for t2 in smaller_expr(t, GenTy::Text) {
                out.push(GenExpr::StartsWith(Box::new(t2), p.clone()));
            }
            for p2 in smaller_expr(p, GenTy::Text) {
                out.push(GenExpr::StartsWith(t.clone(), Box::new(p2)));
            }
        }
        GenExpr::TextLen(t) => {
            for t2 in smaller_expr(t, GenTy::Text) {
                out.push(GenExpr::TextLen(Box::new(t2)));
            }
        }
        GenExpr::Decimal(i) => {
            let child_ty = expr_ty(i);
            for i2 in smaller_expr(i, child_ty) {
                out.push(GenExpr::Decimal(Box::new(i2)));
            }
        }
        GenExpr::CardTone(c) => {
            for c2 in smaller_expr(c, GenTy::Card) {
                out.push(GenExpr::CardTone(Box::new(c2)));
            }
        }
        GenExpr::CardScore(c) => {
            for c2 in smaller_expr(c, GenTy::Card) {
                out.push(GenExpr::CardScore(Box::new(c2)));
            }
        }
        GenExpr::CardTag(c) => {
            for c2 in smaller_expr(c, GenTy::Card) {
                out.push(GenExpr::CardTag(Box::new(c2)));
            }
        }
        GenExpr::TokenNum(n) => {
            for n2 in smaller_expr(n, GenTy::I32) {
                out.push(GenExpr::TokenNum(Box::new(n2)));
            }
        }
        GenExpr::TokenNote(l, w) => {
            for l2 in smaller_expr(l, GenTy::Text) {
                out.push(GenExpr::TokenNote(Box::new(l2), w.clone()));
            }
            for w2 in smaller_expr(w, GenTy::I64) {
                out.push(GenExpr::TokenNote(l.clone(), Box::new(w2)));
            }
        }
        GenExpr::Card(t, s, g) => {
            for t2 in smaller_expr(t, GenTy::Tone) {
                out.push(GenExpr::Card(Box::new(t2), s.clone(), g.clone()));
            }
            for s2 in smaller_expr(s, GenTy::I32) {
                out.push(GenExpr::Card(t.clone(), Box::new(s2), g.clone()));
            }
            for g2 in smaller_expr(g, GenTy::Text) {
                out.push(GenExpr::Card(t.clone(), s.clone(), Box::new(g2)));
            }
        }
        GenExpr::List(lty, items) => {
            let elem_ty = lty.elem().expect("list elem");
            for i in 0..items.len() {
                let mut next = items.clone();
                next.remove(i);
                out.push(GenExpr::List(*lty, next));
            }
            for (i, item) in items.iter().enumerate() {
                for item2 in smaller_expr(item, elem_ty) {
                    let mut next = items.clone();
                    next[i] = item2;
                    out.push(GenExpr::List(*lty, next));
                }
            }
        }
        GenExpr::ListLen(list) => {
            let lty = expr_ty(list);
            for l2 in smaller_expr(list, lty) {
                out.push(GenExpr::ListLen(Box::new(l2)));
            }
        }
        GenExpr::ListIndex(list, idx) => {
            let lty = expr_ty(list);
            for l2 in smaller_expr(list, lty) {
                out.push(GenExpr::ListIndex(Box::new(l2), *idx));
            }
        }
        GenExpr::ListIn(item, list) => {
            let item_ty = expr_ty(item);
            let lty = expr_ty(list);
            for i2 in smaller_expr(item, item_ty) {
                out.push(GenExpr::ListIn(Box::new(i2), list.clone()));
            }
            for l2 in smaller_expr(list, lty) {
                out.push(GenExpr::ListIn(item.clone(), Box::new(l2)));
            }
        }
        GenExpr::ListCount { var, list, pred } => {
            let lty = expr_ty(list);
            for l2 in smaller_expr(list, lty) {
                out.push(GenExpr::ListCount {
                    var: var.clone(),
                    list: Box::new(l2),
                    pred: pred.clone(),
                });
            }
            for p2 in smaller_expr(pred, GenTy::Bool) {
                out.push(GenExpr::ListCount {
                    var: var.clone(),
                    list: list.clone(),
                    pred: Box::new(p2),
                });
            }
        }
        GenExpr::ListAll { var, list, pred } => {
            let lty = expr_ty(list);
            for l2 in smaller_expr(list, lty) {
                out.push(GenExpr::ListAll {
                    var: var.clone(),
                    list: Box::new(l2),
                    pred: pred.clone(),
                });
            }
            for p2 in smaller_expr(pred, GenTy::Bool) {
                out.push(GenExpr::ListAll {
                    var: var.clone(),
                    list: list.clone(),
                    pred: Box::new(p2),
                });
            }
        }
        GenExpr::ListAny { var, list, pred } => {
            let lty = expr_ty(list);
            for l2 in smaller_expr(list, lty) {
                out.push(GenExpr::ListAny {
                    var: var.clone(),
                    list: Box::new(l2),
                    pred: pred.clone(),
                });
            }
            for p2 in smaller_expr(pred, GenTy::Bool) {
                out.push(GenExpr::ListAny {
                    var: var.clone(),
                    list: list.clone(),
                    pred: Box::new(p2),
                });
            }
        }
        GenExpr::Slice(t, from, to) => {
            for t2 in smaller_expr(t, GenTy::Text) {
                out.push(GenExpr::Slice(Box::new(t2), *from, *to));
            }
        }
        GenExpr::ListFor {
            var,
            out_ty,
            list,
            filter,
            body,
        } => {
            let lty = expr_ty(list);
            let elem_ty = out_ty.elem().expect("out elem");
            if let Some(f) = filter {
                out.push(GenExpr::ListFor {
                    var: var.clone(),
                    out_ty: *out_ty,
                    list: list.clone(),
                    filter: None,
                    body: body.clone(),
                });
                for f2 in smaller_expr(f, GenTy::Bool) {
                    out.push(GenExpr::ListFor {
                        var: var.clone(),
                        out_ty: *out_ty,
                        list: list.clone(),
                        filter: Some(Box::new(f2)),
                        body: body.clone(),
                    });
                }
            }
            for l2 in smaller_expr(list, lty) {
                out.push(GenExpr::ListFor {
                    var: var.clone(),
                    out_ty: *out_ty,
                    list: Box::new(l2),
                    filter: filter.clone(),
                    body: body.clone(),
                });
            }
            for b2 in smaller_expr(body, elem_ty) {
                out.push(GenExpr::ListFor {
                    var: var.clone(),
                    out_ty: *out_ty,
                    list: list.clone(),
                    filter: filter.clone(),
                    body: Box::new(b2),
                });
            }
        }
        GenExpr::ListSum {
            width,
            var,
            list,
            filter,
            body,
        } => {
            let lty = expr_ty(list);
            if let Some(f) = filter {
                out.push(GenExpr::ListSum {
                    width: *width,
                    var: var.clone(),
                    list: list.clone(),
                    filter: None,
                    body: body.clone(),
                });
                for f2 in smaller_expr(f, GenTy::Bool) {
                    out.push(GenExpr::ListSum {
                        width: *width,
                        var: var.clone(),
                        list: list.clone(),
                        filter: Some(Box::new(f2)),
                        body: body.clone(),
                    });
                }
            }
            for l2 in smaller_expr(list, lty) {
                out.push(GenExpr::ListSum {
                    width: *width,
                    var: var.clone(),
                    list: Box::new(l2),
                    filter: filter.clone(),
                    body: body.clone(),
                });
            }
            for b2 in smaller_expr(body, ty) {
                out.push(GenExpr::ListSum {
                    width: *width,
                    var: var.clone(),
                    list: list.clone(),
                    filter: filter.clone(),
                    body: Box::new(b2),
                });
            }
        }
        GenExpr::ListSort { var, list, key } => {
            out.push((**list).clone());
            let lty = expr_ty(list);
            let kty = expr_ty(key);
            for l2 in smaller_expr(list, lty) {
                out.push(GenExpr::ListSort {
                    var: var.clone(),
                    list: Box::new(l2),
                    key: key.clone(),
                });
            }
            for k2 in smaller_expr(key, kty) {
                out.push(GenExpr::ListSort {
                    var: var.clone(),
                    list: list.clone(),
                    key: Box::new(k2),
                });
            }
        }
        _ => {}
    }
    out
}

fn smaller_case(case: &Case) -> Vec<Case> {
    let mut out = Vec::new();
    if let Some(fold) = &case.fold {
        if !expr_uses_var(&case.body, "fold_total") && !expr_uses_var(&case.body, "fold_seen") {
            let mut next = case.clone();
            next.fold = None;
            out.push(next);
        }
        for i in 0..fold.lines.len() {
            let mut next_fold = fold.clone();
            next_fold.lines.remove(i);
            let mut next = case.clone();
            next.fold = Some(next_fold);
            if eval_case(&next).is_some() {
                out.push(next);
            }
        }
    }
    for body in smaller_expr(&case.body, case.ret) {
        let mut next = case.clone();
        next.body = body;
        if eval_case(&next).is_some() {
            out.push(next);
        }
    }
    out
}

/// Six planted faults spanning shared compiler decisions and all three backends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// Shared decision: swap two arms of a `match` in the checked `Program`
    /// before all three backends run (all three agree; caught by the oracle).
    SharedMatchArmSwap,
    /// Shared decision: drop `until` on a `Body::Fold` traversal in the checked
    /// `Program` before all three backends run (all three agree; caught by the oracle).
    SharedFoldDropUntil,
    /// Shared decision: replace `<` with `<=` in the checked `Program` before
    /// all three backends run (all three agree; caught by the oracle).
    SharedOrderLtToLe,
    /// Interpreter-only: flip `+` to `-` in the interpreter's copy of `Program`.
    InterpreterAddToSub,
    /// TypeScript-only: corrupt emitted TypeScript code before running Node.
    TypeScriptCorruptCodePointOrder,
    /// Native-only: corrupt emitted LLVM IR before compiling with `clang`.
    NativeFlipAddToSub,
}

impl Fault {
    const ALL: [Self; 6] = [
        Self::SharedMatchArmSwap,
        Self::SharedFoldDropUntil,
        Self::SharedOrderLtToLe,
        Self::InterpreterAddToSub,
        Self::TypeScriptCorruptCodePointOrder,
        Self::NativeFlipAddToSub,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::SharedMatchArmSwap => "shared-match-arm-swap",
            Self::SharedFoldDropUntil => "shared-fold-drop-until",
            Self::SharedOrderLtToLe => "shared-order-lt-to-le",
            Self::InterpreterAddToSub => "interpreter-add-to-sub",
            Self::TypeScriptCorruptCodePointOrder => "typescript-corrupt-text-or-op",
            Self::NativeFlipAddToSub => "native-flip-add-to-sub",
        }
    }
}

fn mutate_expr(expr: &mut Expr, fault: Fault) -> bool {
    match (fault, expr) {
        // Swap the results of two `match` arms while keeping their guards intact
        // (simulating a miscompiled arm dispatch in shared `match` lowering).
        (Fault::SharedMatchArmSwap, Expr::Match(_, arms, _)) if arms.len() >= 2 => {
            let (first, rest) = arms.split_at_mut(1);
            if first[0].bindings.is_empty() && rest[0].bindings.is_empty() {
                std::mem::swap(&mut first[0].result, &mut rest[0].result);
                return true;
            }
            false
        }
        (Fault::SharedOrderLtToLe, Expr::Order(op, ..) | Expr::Binary(op, ..)) if *op == Op::Lt => {
            *op = Op::Le;
            true
        }
        (Fault::InterpreterAddToSub, Expr::Arith(op, _, _, _)) if *op == Arith::Add => {
            *op = Arith::Sub;
            true
        }
        (_, other) => {
            let mut hit = false;
            match other {
                Expr::Not(e)
                | Expr::Neg(e, _)
                | Expr::Field(e, _, _, _)
                | Expr::Length(e, _)
                | Expr::TextLength(e, _)
                | Expr::Decimal(e, _) => hit |= mutate_expr(e, fault),
                Expr::Binary(_, a, b)
                | Expr::Order(_, a, b, _)
                | Expr::Arith(_, a, b, _)
                | Expr::Concat(a, b, _)
                | Expr::Index(a, b, _)
                | Expr::StartsWith(a, b, _) => {
                    hit |= mutate_expr(a, fault);
                    hit |= mutate_expr(b, fault);
                }
                Expr::If(a, b, c) => {
                    hit |= mutate_expr(a, fault);
                    hit |= mutate_expr(b, fault);
                    hit |= mutate_expr(c, fault);
                }
                Expr::Slice(a, b, c, _) => {
                    hit |= mutate_expr(a, fault);
                    hit |= mutate_expr(b, fault);
                    if let Some(c) = c {
                        hit |= mutate_expr(c, fault);
                    }
                }
                Expr::Let(_, _, val, body, _) => {
                    hit |= mutate_expr(val, fault);
                    hit |= mutate_expr(body, fault);
                }
                Expr::Match(s, arms, _) => {
                    hit |= mutate_expr(s, fault);
                    for arm in arms {
                        hit |= mutate_expr(&mut arm.result, fault);
                    }
                }
                Expr::Record(_, fields, _) => {
                    for (_, e) in fields {
                        hit |= mutate_expr(e, fault);
                    }
                }
                Expr::Construct(_, _, args, _) | Expr::Call(_, args, _) => {
                    for (_, e) in args {
                        hit |= mutate_expr(e, fault);
                    }
                }
                Expr::List(items, ..) => {
                    for e in items {
                        hit |= mutate_expr(e, fault);
                    }
                }
                Expr::Quantified(_, _, range, body, _) => {
                    match range {
                        Range::Elements(e) | Range::Indices(e) => hit |= mutate_expr(e, fault),
                    }
                    hit |= mutate_expr(body, fault);
                }
                Expr::Build(b) => {
                    match &mut b.range {
                        Range::Elements(e) | Range::Indices(e) => hit |= mutate_expr(e, fault),
                    }
                    if let Some(f) = &mut b.filter {
                        hit |= mutate_expr(f, fault);
                    }
                    hit |= mutate_expr(&mut b.body, fault);
                }
                _ => {}
            }
            hit
        }
    }
}

fn mutate_program(program: &mut Program, fault: Fault) {
    match fault {
        Fault::SharedFoldDropUntil => {
            for f in &mut program.functions {
                if let Body::Fold(traversal) = &mut f.body
                    && let Traversal::State(stepped) = traversal.as_mut()
                {
                    stepped.until = None;
                }
            }
        }
        Fault::SharedMatchArmSwap | Fault::SharedOrderLtToLe | Fault::InterpreterAddToSub => {
            for f in &mut program.functions {
                if let Body::Expr(e) = &mut f.body {
                    let _ = mutate_expr(e, fault);
                }
            }
        }
        Fault::TypeScriptCorruptCodePointOrder | Fault::NativeFlipAddToSub => {}
    }
}

fn mutate_typescript(source: &str, fault: Fault) -> String {
    if fault != Fault::TypeScriptCorruptCodePointOrder {
        return source.to_string();
    }
    // Simulate a real JS/TS codegen bug: replace Accord's code-point `text$less`
    // helper with raw UTF-16 `<` comparison (disagrees on `\u{ff5a}` vs `\u{1d11e}`).
    if source.contains("text$less(") {
        source.replacen("text$less(", "((a: string, b: string) => a < b)(", 1)
    } else {
        source.to_string()
    }
}

fn mutate_native_ir(ir_text: &str, symbol: &str, fault: Fault) -> String {
    if fault != Fault::NativeFlipAddToSub {
        return ir_text.to_string();
    }
    let header = format!("{symbol}(");
    if let Some(entry_pos) = ir_text.find(&header) {
        let (head, rest) = ir_text.split_at(entry_pos);
        let body_end = rest.find("\n}\n").map_or(rest.len(), |i| i + 3);
        let (body, tail) = rest.split_at(body_end);
        for (from, to) in [
            ("@llvm.sadd.with.overflow", "@llvm.ssub.with.overflow"),
            ("@llvm.uadd.with.overflow", "@llvm.usub.with.overflow"),
            ("icmp slt ", "icmp sgt "),
            ("icmp eq ", "icmp ne "),
        ] {
            if body.contains(from) {
                return format!("{head}{}{tail}", body.replacen(from, to, 1));
            }
        }
    }
    ir_text.to_string()
}

const SEEDED_NODE_RUNNER: &str = r#"import { pathToFileURL } from "node:url";

const encode = (_key, value) =>
  typeof value === "bigint"
    ? { $bigint: String(value) }
    : value instanceof Uint8Array
      ? { $bytes: Array.from(value) }
      : value;

const mod = await import(pathToFileURL(process.argv[2]).href);
try {
  const value = await mod.entry();
  process.stdout.write(JSON.stringify({ ok: value }, encode));
} catch (error) {
  process.stdout.write(JSON.stringify({ error: error.constructor.name }));
}
"#;

#[derive(Debug)]
enum CheckError {
    /// The generated program itself failed parsing/checking or lowering.
    /// Never counts as catching a planted fault.
    Invalid(String),
    /// A real semantic discrepancy between the oracle and one of the backends.
    Mismatch(String),
}

impl CheckError {
    fn message(&self) -> &str {
        match self {
            Self::Invalid(s) | Self::Mismatch(s) => s,
        }
    }
}

/// Runs `case` across the independent Rust oracle, interpreter, TypeScript
/// (Node + optional `ACCORD_TSC`) and native code (`clang`). Returns `Ok(())`
/// when all four agree, or a [`CheckError`].
fn check_case(
    clang: &crate::native::Clang,
    case: &Case,
    fault: Option<Fault>,
) -> Result<(), CheckError> {
    let want_oracle = eval_case(case).ok_or_else(|| {
        CheckError::Invalid(format!(
            "seed {}: oracle could not evaluate generated case",
            case.seed
        ))
    })?;
    let want_value = want_oracle.to_interpret();

    let source = render_case(case);
    let sources = Sources::files(vec![("main.accord".to_string(), source.clone())]);
    let (mut program, names) = crate::package::program_of(&sources).map_err(|d| {
        CheckError::Invalid(format!(
            "seed {}: generated program failed check: {}\n{source}",
            case.seed, d.message
        ))
    })?;

    // Apply shared-decision faults to the checked `Program` seen by all three backends.
    if let Some(
        f @ (Fault::SharedMatchArmSwap | Fault::SharedFoldDropUntil | Fault::SharedOrderLtToLe),
    ) = fault
    {
        mutate_program(&mut program, f);
    }

    let stdin = stdin_bytes(case);

    // 1. Interpreter
    let mut interp_program = program.clone();
    if fault == Some(Fault::InterpreterAddToSub) {
        mutate_program(&mut interp_program, Fault::InterpreterAddToSub);
    }
    let entry_fn = interp_program
        .functions
        .iter()
        .find(|f| f.name == "entry")
        .ok_or_else(|| CheckError::Invalid(format!("seed {}: missing entry", case.seed)))?;
    let budget = Budget::new(MAX_STEPS);
    let host = Std::new(Scripted::new(stdin.clone()), &interp_program);
    let interp_val = interpret::launch(
        entry_fn,
        &[],
        &interp_program.functions,
        Some(&budget),
        &host,
    )
    .map_err(|e| CheckError::Mismatch(format!("seed {}: interpreter stopped: {e}", case.seed)))?;
    if interp_val != want_value {
        return Err(CheckError::Mismatch(format!(
            "seed {}: oracle vs interpreter mismatch: oracle={}, interpreter={}",
            case.seed,
            want_value.source(),
            interp_val.source()
        )));
    }

    // 2. TypeScript (Node + optional tsc)
    let ts_dir = TempDir::new(&format!(
        "seeded-ts-{}-{}",
        case.seed,
        fault.map_or("clean", Fault::name)
    ));
    std::fs::write(
        ts_dir.path().join("package.json"),
        "{\"type\":\"module\"}\n",
    )
    .expect("written");
    for (file, content) in emit_ts(&program, &names) {
        let content = match fault {
            Some(f) => mutate_typescript(&content, f),
            None => content,
        };
        let path = ts_dir.path().join(&file);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("dir");
        }
        std::fs::write(path, content).expect("written");
    }
    if fault.is_none()
        && let Err(err) = try_typecheck(ts_dir.path())
    {
        return Err(CheckError::Mismatch(format!("seed {}: {err}", case.seed)));
    }
    let runner = ts_dir.path().join("runner.mjs");
    std::fs::write(&runner, SEEDED_NODE_RUNNER).expect("written");
    let node = std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".to_string());
    let mut child = Command::new(&node)
        .arg("--experimental-strip-types")
        .arg(&runner)
        .arg(ts_dir.path().join("main.ts"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("`{node}` runs: {e}"));
    if let Some(mut child_stdin) = child.stdin.take() {
        child_stdin.write_all(&stdin).expect("write stdin");
    }
    let output = child.wait_with_output().expect("node exits");
    if !output.status.success() {
        return Err(CheckError::Mismatch(format!(
            "seed {}: TypeScript failed: {}",
            case.seed,
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    let ts_got: Json = serde_json::from_slice(&output.stdout)
        .map_err(|e| CheckError::Mismatch(format!("seed {}: invalid Node JSON: {e}", case.seed)))?;
    let want_json = serde_json::json!({ "ok": to_json(&want_value, &entry_fn.ret, &program) });
    if ts_got != want_json {
        return Err(CheckError::Mismatch(format!(
            "seed {}: oracle/interpreter vs TypeScript mismatch: want={want_json}, got={ts_got}",
            case.seed
        )));
    }

    // 3. Native (LLVM IR + clang)
    let entry_idx = program
        .functions
        .iter()
        .position(|f| f.name == "entry")
        .ok_or_else(|| CheckError::Invalid(format!("seed {}: missing entry", case.seed)))?;
    let mut module = Module::new(&program);
    let symbol = module.function(entry_idx).map_err(|e| {
        CheckError::Invalid(format!(
            "seed {}: native lowering refused entry: {:?}",
            case.seed, e.reason
        ))
    })?;
    let ret_ty: Ty = lower(&program.functions[entry_idx].ret, &program).map_err(|e| {
        CheckError::Invalid(format!(
            "seed {}: native type lowering failed: {e}",
            case.seed
        ))
    })?;
    let words = format!("`entry()` doesn't give {}", want_value.source());
    let made = call(
        &mut module,
        &program,
        &symbol,
        &[],
        &ret_ty,
        &want_value,
        words,
    );
    let (calls, streamed) = if case.fold.is_some() {
        (
            Vec::new(),
            vec![Streamed {
                call: made,
                stdin: stdin.clone(),
                stdout: String::new(),
                stderr: String::new(),
            }],
        )
    } else {
        (vec![made], Vec::new())
    };
    let functions = harness(module, &program, &calls, &streamed);
    let mut llvm = native_ir("main.accord", &functions, "@accord.differential");
    if let Some(f) = fault {
        llvm = mutate_native_ir(&llvm, &symbol, f);
    }
    let native_dir = TempDir::new(&format!(
        "seeded-native-{}-{}",
        case.seed,
        fault.map_or("clean", Fault::name)
    ));
    let ll_path = native_dir.path().join("main.ll");
    let executable = native_dir
        .path()
        .join(format!("main{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&ll_path, &llvm).expect("written");
    if let Err(words) = compile(clang, &ll_path, &executable, &[]) {
        return Err(CheckError::Mismatch(format!(
            "seed {}: clang failed to build native IR: {words}",
            case.seed
        )));
    }
    let got = if case.fold.is_some() {
        run(&executable, native_dir.path(), &["x"], &stdin)
    } else {
        run(&executable, native_dir.path(), &[], b"")
    };
    if got != (Some(0), String::new(), String::new()) {
        let detail = mismatch(&calls, &got.2)
            .or_else(|| (!got.2.is_empty()).then_some(got.2.as_str()))
            .unwrap_or("native run failed");
        return Err(CheckError::Mismatch(format!(
            "seed {}: oracle/interpreter vs native mismatch (exit {:?}): {detail}",
            case.seed, got.0
        )));
    }

    Ok(())
}

fn format_failure_report(case: &Case, err: &str) -> String {
    let stdin_note = match &case.fold {
        Some(f) => format!("\nShrunk stdin lines: {:?}", f.lines),
        None => String::new(),
    };
    format!(
        "seeded differential failure on seed {}:\n{err}{stdin_note}\n\nShrunk program:\n{}",
        case.seed,
        render_case(case)
    )
}

fn run_seed_batch(seeds: Vec<u64>) {
    let Some(clang) = clang() else { return };
    let cases: Vec<Case> = seeds
        .into_iter()
        .map(|seed| Generator::new(seed).gen_case(seed))
        .collect();
    let results = in_parallel(&cases, case_workers(), |case| {
        check_case(&clang, case, None)
    });
    for (case, result) in cases.iter().zip(results) {
        match result {
            Ok(()) => {}
            Err(CheckError::Invalid(msg)) => {
                panic!(
                    "generated case {} is invalid:\n{msg}\n\nProgram:\n{}",
                    case.seed,
                    render_case(case)
                );
            }
            Err(CheckError::Mismatch(orig_err)) => {
                let shrunk = shrink(case, smaller_case, |c| {
                    matches!(check_case(&clang, c, None), Err(CheckError::Mismatch(_)))
                });
                let shrunk_err = match check_case(&clang, &shrunk, None) {
                    Err(err) => err.message().to_string(),
                    Ok(()) => orig_err,
                };
                panic!("{}", format_failure_report(&shrunk, &shrunk_err));
            }
        }
    }
}

#[test]
fn shrinking_keeps_interacting_causes_and_reaches_a_fixed_point() {
    let smaller = |xs: &Vec<u8>| {
        (0..xs.len())
            .map(|i| {
                let mut next = xs.clone();
                next.remove(i);
                next
            })
            .collect()
    };
    let fails = |xs: &Vec<u8>| xs.contains(&2) && xs.contains(&5);
    assert_eq!(shrink(&vec![1, 2, 3, 4, 5, 6], smaller, fails), [2, 5]);
}

#[test]
fn seeded_programs_agree_across_oracle_interpreter_typescript_and_native() {
    let start = Instant::now();
    let seeds: Vec<u64> = CI_SEEDS.collect();
    run_seed_batch(seeds);
    let elapsed = start.elapsed();
    eprintln!(
        "seeded 3-backend differential: {} seeds passed in {:.2}s (budget {}s)",
        CI_SEEDS.end - CI_SEEDS.start,
        elapsed.as_secs_f64(),
        CI_BUDGET.as_secs()
    );
    assert!(
        elapsed <= CI_BUDGET,
        "fixed CI seed set exceeded {}s budget: {:.2}s",
        CI_BUDGET.as_secs(),
        elapsed.as_secs_f64()
    );
}

#[test]
fn seeded_generator_finds_at_least_five_of_six_planted_faults() {
    let Some(clang) = clang() else { return };
    let cases: Vec<Case> = CI_SEEDS
        .map(|seed| Generator::new(seed).gen_case(seed))
        .collect();
    let mut caught = Vec::new();
    let mut shared_caught = false;
    let mut shrunk_example: Option<(usize, usize)> = None;

    let outcomes = in_parallel(&Fault::ALL, case_workers(), |&fault| {
        for case in &cases {
            match check_case(&clang, case, Some(fault)) {
                Ok(()) => {}
                Err(CheckError::Invalid(msg)) => {
                    panic!(
                        "generated case {} invalid under fault `{}`: {msg}",
                        case.seed,
                        fault.name()
                    );
                }
                Err(CheckError::Mismatch(err)) => {
                    return Some((fault, case, err));
                }
            }
        }
        None
    });

    for (fault, case, err) in outcomes.into_iter().flatten() {
        if matches!(
            fault,
            Fault::SharedMatchArmSwap | Fault::SharedFoldDropUntil | Fault::SharedOrderLtToLe
        ) {
            shared_caught = true;
        }
        if shrunk_example.is_none() {
            let before = render_case(case).len();
            let shrunk = shrink(case, smaller_case, |c| {
                matches!(
                    check_case(&clang, c, Some(fault)),
                    Err(CheckError::Mismatch(_))
                )
            });
            let after = render_case(&shrunk).len();
            shrunk_example = Some((before, after));
        }
        eprintln!(
            "planted fault `{}` caught by seed {}: {err}",
            fault.name(),
            case.seed
        );
        caught.push(fault);
    }

    assert!(
        shared_caught,
        "generator must catch at least one planted fault in a shared decision"
    );
    assert!(
        caught.len() >= 5,
        "expected at least 5 of 6 planted faults caught, got {}/6: {:?}",
        caught.len(),
        caught
    );
    assert!(
        shrunk_example.is_some(),
        "expected at least one shrunk planted-fault case"
    );
    if let Some((before, after)) = shrunk_example {
        assert!(
            after < before,
            "shrinker must strictly reduce a failing case ({before} -> {after} bytes)"
        );
    }
}

#[test]
fn double_negation_agrees_across_oracle_interpreter_typescript_and_native() {
    let Some(clang) = clang() else { return };
    // Regression found by seed 11: `-(-(x))` previously emitted `--x` in
    // TypeScript, which Node rejected as a pre-decrement syntax error.
    let case = Case {
        seed: 0,
        ret: GenTy::I64,
        body: GenExpr::Neg(
            Width::I64,
            Box::new(GenExpr::Neg(
                Width::I64,
                Box::new(GenExpr::Int(Width::I64, 47)),
            )),
        ),
        fold: None,
    };
    check_case(&clang, &case, None).expect("double negation agrees across all backends");
}

#[test]
fn constant_bool_if_with_payload_match_typechecks_and_agrees() {
    let Some(clang) = clang() else { return };
    // Regression found by seeds 44 and 106 with `ACCORD_TSC`: `if false or true`
    // caused TypeScript to mark the `else` branch unreachable and stop narrowing
    // payload-enum `match` expressions (`typeof m === "object"` / `m.$kind`).
    let case = Case {
        seed: 44,
        ret: GenTy::I32,
        body: GenExpr::If(
            Box::new(GenExpr::Or(
                Box::new(GenExpr::Bool(false)),
                Box::new(GenExpr::Bool(true)),
            )),
            Box::new(GenExpr::Int(Width::I32, 0)),
            Box::new(GenExpr::MatchToken {
                scrutinee: Box::new(GenExpr::TokenBlank),
                blank: Box::new(GenExpr::Int(Width::I32, 1)),
                num_var: "n0".into(),
                num_body: Box::new(GenExpr::Var("n0".into(), GenTy::I32)),
                note_label: "s1".into(),
                note_weight: "w2".into(),
                note_body: Box::new(GenExpr::Int(Width::I32, 2)),
            }),
        ),
        fold: None,
    };
    check_case(&clang, &case, None)
        .expect("payload match in constant-bool if branch typechecks and agrees");
}

#[test]
fn rebinding_match_returning_bare_variant_typechecks_and_agrees() {
    let Some(clang) = clang() else { return };
    // Regression for rebinding `match` IIFE arrow functions: when every arm
    // returns a bare enum variant, TypeScript widens the arrow return type to
    // `string` unless `arrow_return` annotates it.
    let case = Case {
        seed: 0,
        ret: GenTy::Tone,
        body: GenExpr::MatchTone {
            scrutinee: Box::new(GenExpr::CardTone(Box::new(GenExpr::Card(
                Box::new(GenExpr::Tone(ToneVal::Low)),
                Box::new(GenExpr::Int(Width::I32, 1)),
                Box::new(GenExpr::Text("a".into())),
            )))),
            low: Box::new(GenExpr::Tone(ToneVal::Low)),
            mid: Box::new(GenExpr::Tone(ToneVal::Low)),
            high: Box::new(GenExpr::Tone(ToneVal::Low)),
        },
        fold: None,
    };
    check_case(&clang, &case, None)
        .expect("rebinding match returning bare variant typechecks and agrees");
}

#[test]
#[ignore = "longer seeded fuzz run; invoke explicitly with -- --ignored"]
fn longer_seeded_run_agrees_across_all_three_backends() {
    let count: u64 = std::env::var("ACCORD_SEED_COUNT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(LONG_RUN_SEEDS);
    run_seed_batch((1..=count).collect());
}
