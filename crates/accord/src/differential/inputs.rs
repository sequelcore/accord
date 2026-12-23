//! The inputs each exported function is called with.

use std::sync::Arc;

use crate::interpret::{self, Value};
use crate::syntax::{Body, Expr, Function, Keyed, Machine, Ordered, Program, Role, Type, Width};
use crate::{Outcome, Report};

pub(super) const LIMIT: usize = 4096;
pub(crate) const SAFE: i128 = 9_007_199_254_740_991;

/// A deterministic sequence, so a failure reproduces.
pub(crate) struct Seeded(u64);

impl Seeded {
    pub(crate) fn for_program(index: usize) -> Self {
        Self(3 + index as u64)
    }

    pub(super) fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn int(&mut self, low: i128, high: i128) -> i128 {
        let span = u64::try_from(high - low).unwrap_or(u64::MAX).max(1);
        low + i128::from(self.next() % span)
    }
}

fn texts(expr: &Expr, found: &mut Vec<String>) {
    match expr {
        Expr::Text(text, _) if !found.contains(text) => found.push(text.clone()),
        Expr::Rational(_, items, _) | Expr::List(items, ..) => {
            items.iter().for_each(|i| texts(i, found))
        }
        Expr::Not(inner)
        | Expr::Neg(inner, _)
        | Expr::TextLength(inner, _)
        | Expr::Decimal(inner, _) => texts(inner, found),
        Expr::Binary(_, l, r)
        | Expr::Order(_, l, r, _)
        | Expr::Arith(_, l, r, _)
        | Expr::Concat(l, r, _) => {
            texts(l, found);
            texts(r, found);
        }
        Expr::If(c, a, b) => [c, a, b].iter().for_each(|e| texts(e, found)),
        _ => {}
    }
}

fn literals(program: &Program) -> Vec<String> {
    // U+FF5A comes before U+1D11E by code point and after it by UTF-16 unit.
    let mut found = vec![
        String::new(),
        "é".to_string(),
        "\u{ff5a}".to_string(),
        "\u{1d11e}".to_string(),
    ];
    for function in &program.functions {
        function
            .clauses
            .iter()
            .for_each(|c| texts(&c.expr, &mut found));
        match &function.body {
            Body::Runtime | Body::Fold(_) => {}
            Body::Expr(e) => texts(e, &mut found),
            Body::Decide(rows, _) => {
                for row in rows {
                    row.condition.iter().for_each(|c| texts(c, &mut found));
                    texts(&row.result, &mut found);
                }
            }
        }
    }
    found
}

fn domain(ty: &Type, program: &Program, words: &[String], seeded: &mut Seeded) -> Vec<Value> {
    let variants = |owner: &str| -> Vec<Value> {
        let e = program
            .enums
            .iter()
            .find(|e| e.name == owner)
            .expect("a checked enum");
        e.variants
            .iter()
            .map(|v| Value::Variant(owner.to_string(), v.clone(), Vec::new()))
            .collect()
    };
    match ty {
        Type::Apply(..) | Type::Parameter(_) => {
            unreachable!("only concrete types reach TypeScript")
        }
        Type::Runtime(_) => unreachable!("`accord build` refuses a runtime declaration"),
        // The empty map, one key with each of a few values, and a few keys
        // inserted against their order, so a key is given twice too.
        Type::Map(key, value) => {
            let ordered = order_of(ty, program);
            let keys: Vec<Value> = domain(key, program, words, seeded)
                .into_iter()
                .take(3)
                .collect();
            let values: Vec<Value> = domain(value, program, words, seeded)
                .into_iter()
                .take(2)
                .collect();
            let empty = Value::Map(Arc::new(Vec::new()));
            let mut maps = vec![empty.clone()];
            if let Some(first) = keys.first() {
                for v in &values {
                    maps.push(interpret::insert(
                        &empty,
                        first.clone(),
                        Some(v.clone()),
                        &ordered,
                    ));
                }
            }
            let mut many = empty;
            for (index, k) in keys.iter().enumerate().rev() {
                let v = values[index % values.len()].clone();
                many = interpret::insert(&many, k.clone(), Some(v), &ordered);
            }
            if let (Some(first), Some(last)) = (keys.first(), values.last()) {
                many = interpret::insert(&many, first.clone(), Some(last.clone()), &ordered);
            }
            maps.push(many);
            maps
        }
        // The empty set, each of a few values alone, and all of them.
        Type::Set(element) => {
            let ordered = order_of(ty, program);
            let items: Vec<Value> = domain(element, program, words, seeded)
                .into_iter()
                .take(3)
                .collect();
            let empty = Value::Set(Arc::new(Vec::new()));
            let mut sets = vec![empty.clone()];
            let mut all = empty.clone();
            for item in items.iter().rev() {
                sets.push(interpret::insert(&empty, item.clone(), None, &ordered));
                all = interpret::insert(&all, item.clone(), None, &ordered);
            }
            sets.push(all);
            sets
        }
        Type::Bool => vec![Value::Bool(true), Value::Bool(false)],
        Type::Int(width) => {
            let (low, high) = match width {
                Width::U8 | Width::I32 => (width.min(), width.max()),
                Width::I64 => (-SAFE, SAFE),
            };
            let mut ints = vec![low, low + 1, -1, 0, 1, high - 1, high];
            ints.extend((0..3).map(|_| seeded.int(-1000, 1000)));
            ints.extend((0..2).map(|_| seeded.int(low, high)));
            // A `u8` the boundary refuses never reaches the body.
            ints.retain(|n| (low..=high).contains(n));
            ints.into_iter().map(Value::Int).collect()
        }
        Type::Rat => ["0", "-1/2", "3/8", "1/100000000000000000000"]
            .into_iter()
            .filter_map(crate::rat::Rat::parse)
            .map(Value::Rat)
            .collect(),
        Type::Text => words.iter().cloned().map(Value::Text).collect(),
        // The empty input, a line, each end of the byte range and a seeded
        // sample of bytes.
        Type::Bytes => {
            let mut sample: Vec<i128> = (0..6).map(|_| seeded.int(0, 256)).collect();
            sample.push(10);
            [
                vec![],
                vec![10],
                vec![0, 255],
                vec![104, 10, 105, 13, 10],
                sample,
            ]
            .into_iter()
            .map(|bytes| Value::list(bytes.into_iter().map(Value::Int).collect()))
            .collect()
        }
        Type::Enum(owner) => {
            let e = program
                .enums
                .iter()
                .find(|e| e.name == *owner)
                .expect("a checked enum");
            if !e.has_fields() {
                return variants(owner);
            }
            e.variants
                .iter()
                .zip(&e.fields)
                .flat_map(|(variant, fields)| {
                    structured(fields, program, words, seeded)
                        .into_iter()
                        .map(|f| Value::Variant(owner.clone(), variant.clone(), f))
                        .collect::<Vec<_>>()
                })
                .collect()
        }
        Type::Record(name) => {
            let r = program
                .records
                .iter()
                .find(|r| r.name == *name)
                .expect("a checked record");
            structured(&r.fields, program, words, seeded)
                .into_iter()
                .map(|f| Value::Record(name.clone(), f))
                .collect()
        }
        Type::List(element) => {
            let items = domain(element, program, words, seeded);
            let mut lists = vec![Value::list(Vec::new()), Value::list(items.clone())];
            lists.extend(items.into_iter().map(|item| Value::list(vec![item])));
            lists
        }
    }
}

/// What the interpreter needs to keep the keys of a map or set `ty` in the
/// built-in order: the variants of every enum, in declared order.
fn order_of(ty: &Type, program: &Program) -> Ordered {
    Ordered {
        ty: ty.clone(),
        ranks: program
            .enums
            .iter()
            .map(|e| (e.name.clone(), e.variants.clone()))
            .collect(),
    }
}

/// A few values of `fields` together: every combination of the first
/// `FIELD_VALUES` values of each field's domain, as named fields, or a
/// seeded sample of `LIMIT` of them, since a record of many fields has more
/// combinations than memory holds.
fn structured(
    fields: &[(String, Type)],
    program: &Program,
    words: &[String],
    seeded: &mut Seeded,
) -> Vec<Vec<(String, Value)>> {
    const FIELD_VALUES: usize = 3;
    let domains: Vec<Vec<Value>> = fields
        .iter()
        .map(|(_, ty)| {
            let values = domain(ty, program, words, seeded);
            values.into_iter().take(FIELD_VALUES).collect()
        })
        .collect();
    let named = |values: Vec<Value>| -> Vec<(String, Value)> {
        fields.iter().map(|(f, _)| f.clone()).zip(values).collect()
    };
    let total = domains
        .iter()
        .map(Vec::len)
        .try_fold(1usize, usize::checked_mul);
    if total.is_none_or(|n| n > LIMIT) {
        return (0..LIMIT)
            .map(|_| {
                let values = domains
                    .iter()
                    .map(|d| d[usize::try_from(seeded.next()).unwrap_or(0) % d.len()].clone());
                named(values.collect())
            })
            .collect();
    }
    let mut out: Vec<Vec<Value>> = vec![Vec::new()];
    for values in &domains {
        out = out
            .iter()
            .flat_map(|prefix| {
                values.iter().map(move |v| {
                    let mut next = prefix.clone();
                    next.push(v.clone());
                    next
                })
            })
            .collect();
    }
    out.into_iter().map(named).collect()
}

/// Every combination of `domains`, or a seeded sample of `LIMIT` of them.
fn combinations(domains: &[Vec<Value>], seeded: &mut Seeded) -> Vec<Vec<Value>> {
    let total = domains
        .iter()
        .map(Vec::len)
        .try_fold(1usize, usize::checked_mul);
    let pick = |index: usize| -> Vec<Value> {
        let mut rest = index;
        domains
            .iter()
            .map(|d| {
                let v = d[rest % d.len()].clone();
                rest /= d.len();
                v
            })
            .collect()
    };
    match total {
        Some(n) if n <= LIMIT => (0..n).map(pick).collect(),
        _ => (0..LIMIT)
            .map(|_| {
                domains
                    .iter()
                    .map(|d| d[usize::try_from(seeded.next()).unwrap_or(0) % d.len()].clone())
                    .collect()
            })
            .collect(),
    }
}

/// The integer literals in `expr`.
fn integers(expr: &Expr, found: &mut Vec<i128>) {
    match expr {
        Expr::Int(n, _) if !found.contains(n) => found.push(*n),
        Expr::Not(inner)
        | Expr::Neg(inner, _)
        | Expr::TextLength(inner, _)
        | Expr::Decimal(inner, _) => integers(inner, found),
        Expr::Binary(_, l, r) | Expr::Arith(_, l, r, _) => {
            integers(l, found);
            integers(r, found);
        }
        Expr::If(c, a, b) => [c, a, b].iter().for_each(|e| integers(e, found)),
        _ => {}
    }
}

/// Every state, with every set of arguments, that `member` of `machine` is
/// called with: the combinations of its fields' and parameters' values, which
/// include each integer the machine's clauses name and its neighbours, so that
/// some states meet its invariants and others break them. An init takes no
/// state, so its states are empty.
pub(crate) fn member_inputs(
    program: &Program,
    machine: &Machine,
    member: &Function,
    seeded: &mut Seeded,
) -> Vec<(Vec<Value>, Vec<Value>)> {
    let words = literals(program);
    let mut named = Vec::new();
    for clause in machine
        .members()
        .flat_map(|m| m.clauses.iter())
        .chain(&machine.invariants)
    {
        integers(&clause.expr, &mut named);
    }
    let fields = member.machine.map_or(0, |m| m.state);
    let reads = member.machine.is_some_and(|m| m.role != Role::Init);
    let types: Vec<&Type> = member.params[if reads { 0 } else { fields }..]
        .iter()
        .map(|(_, ty)| ty)
        .collect();
    let domains: Vec<Vec<Value>> = types
        .iter()
        .map(|ty| {
            let mut values = domain(ty, program, &words, seeded);
            if let Type::Int(width) = ty {
                for n in named.iter().flat_map(|n| [n - 1, *n, n + 1]) {
                    let value = Value::Int(n);
                    if (width.min()..=width.max()).contains(&n) && !values.contains(&value) {
                        values.push(value);
                    }
                }
            }
            values
        })
        .collect();
    let split = if reads { fields } else { 0 };
    combinations(&domains, seeded)
        .into_iter()
        .map(|mut all| {
            let args = all.split_off(split);
            (all, args)
        })
        .collect()
}

/// An `example` argument's value: examples are written with literals.
fn literal(expr: &Expr) -> Option<Value> {
    match expr {
        Expr::Bool(b) => Some(Value::Bool(*b)),
        Expr::Int(n, _) => Some(Value::Int(*n)),
        Expr::Neg(inner, _) => match literal(inner)? {
            Value::Int(n) => Some(Value::Int(-n)),
            Value::Rat(r) => Some(Value::Rat(r.neg())),
            _ => None,
        },
        Expr::Text(text, _) => Some(Value::Text(text.clone())),
        Expr::Rational(name, args, _) if name == "rat" || name == "ratio" => {
            let Value::Int(n) = literal(&args[0])? else {
                return None;
            };
            let mut x = crate::rat::Rat::integer(n);
            if name == "ratio" {
                let Value::Int(d) = literal(&args[1])? else {
                    return None;
                };
                x = x
                    .calc(crate::syntax::Arith::Div, &crate::rat::Rat::integer(d))
                    .ok()?;
            }
            Some(Value::Rat(x))
        }
        Expr::List(items, ..) => items
            .iter()
            .map(literal)
            .collect::<Option<Vec<_>>>()
            .map(Value::list),
        Expr::Variant(owner, variant, _) => {
            Some(Value::Variant(owner.clone(), variant.clone(), Vec::new()))
        }
        Expr::Construct(owner, variant, args, _) => args
            .iter()
            .map(|(label, value)| Some((label.clone()?, literal(value)?)))
            .collect::<Option<_>>()
            .map(|fields| Value::Variant(owner.clone(), variant.clone(), fields)),
        Expr::Record(name, fields, _) => fields
            .iter()
            .map(|(field, value)| Some((field.clone(), literal(value)?)))
            .collect::<Option<_>>()
            .map(|fields| Value::Record(name.clone(), fields)),
        // An example writes a map or a set as insertions into an empty one.
        Expr::Keyed(Keyed::Empty, _, ordered, _) => match ordered.ty {
            Type::Map(..) => Some(Value::Map(Arc::new(Vec::new()))),
            _ => Some(Value::Set(Arc::new(Vec::new()))),
        },
        Expr::Keyed(Keyed::Insert, operands, ordered, _) => {
            let collection = literal(operands.first()?)?;
            let key = literal(operands.get(1)?)?;
            let value = operands.get(2).map(literal);
            Some(interpret::insert(
                &collection,
                key,
                value.flatten(),
                ordered,
            ))
        }
        _ => None,
    }
}

/// Every input `function` is called with: the combinations of its
/// parameters' values, each input a solver gave for it, and each of its
/// `example`s' calls.
pub(crate) fn inputs(
    program: &Program,
    report: &Report,
    function: &Function,
    seeded: &mut Seeded,
) -> Vec<Vec<Value>> {
    let words = literals(program);
    let domains: Vec<Vec<Value>> = function
        .params
        .iter()
        .map(|(_, ty)| domain(ty, program, &words, seeded))
        .collect();
    let mut all = combinations(&domains, seeded);
    for verdict in report
        .verdicts
        .iter()
        .filter(|v| v.function == function.name)
    {
        if let Outcome::Proved {
            witness: Some(witness),
        } = &verdict.outcome
        {
            let read: Option<Vec<Value>> = function
                .params
                .iter()
                .map(|(n, ty)| {
                    let (_, raw) = witness.iter().find(|(w, _)| w == n)?;
                    interpret::read(raw, ty)
                })
                .collect();
            all.extend(read);
        }
    }
    for example in program
        .examples
        .iter()
        .filter(|e| e.function == function.name)
    {
        let args: Option<Vec<Value>> = function
            .params
            .iter()
            .enumerate()
            .map(|(index, (name, _))| {
                let labelled = example
                    .args
                    .iter()
                    .find(|(label, _)| label.as_ref() == Some(name));
                let (_, expr) = labelled.or_else(|| example.args.get(index))?;
                literal(expr)
            })
            .collect();
        if let Some(args) = args {
            all.push(args);
        }
    }
    all
}
