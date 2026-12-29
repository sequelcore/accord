//! Small inputs to try where the solvers settle nothing (decision 6 of the
//! 2026-11-13 second set, #83): every combination of a few values of each
//! parameter's type, in one fixed order, up to a cap. Each is replayed as a
//! solver's model would be, so an input found here settles an obligation
//! exactly as a model does. Finding none proves nothing.

use super::replay::{Replay, replay};
use super::value::Value;
use super::{Budget, Names, admits_within};
use crate::obligation::{Obligation, Polarity};
use std::sync::Arc;

use super::value::insert;
use crate::syntax::{Function, Ordered, Program, Type, Width};
use crate::{Inputs, Outcome, Refutation};

/// The most combinations of parameters tried for one obligation.
const MAX_INPUTS: usize = 20_000;
/// The longest list tried, and how many values of its element type it is
/// made of.
const MAX_LIST: usize = 3;
const LIST_ELEMENTS: usize = 4;
/// How many values of each field a record or a variant is made of.
const FIELD_VALUES: usize = 3;
/// The texts tried: the empty one, letters, digits, and both mixed.
const TEXTS: [&str; 8] = ["", "a", "b", "0", "1", "10", "A", "1a"];

/// What enumerating small inputs for one obligation found.
#[derive(Debug, PartialEq)]
pub(crate) struct Enumeration {
    /// The first input that replays doing what the obligation is about:
    /// breaking a universal one, or meeting an existential one.
    pub found: Option<Inputs>,
    /// How many inputs were tried.
    pub tried: usize,
    /// How many of them met every `requires`.
    pub admitted: usize,
}

impl Enumeration {
    /// The obligation's outcome, given why the solvers left it undecided.
    pub(crate) fn outcome(self, reason: &str, polarity: Polarity) -> Outcome {
        match (self.found, polarity) {
            (Some(inputs), Polarity::Universal) => Outcome::Refuted {
                evidence: Refutation::Counterexample(inputs),
            },
            (Some(inputs), Polarity::Existential) => Outcome::Proved {
                witness: Some(inputs),
            },
            (None, polarity) => Outcome::Undecided {
                reason: format!(
                    "{reason}; of {} small inputs tried, {} met `requires` and none {}",
                    self.tried,
                    self.admitted,
                    match polarity {
                        Polarity::Universal => "breaks it",
                        Polarity::Existential => "reaches it",
                    }
                ),
            },
        }
    }
}

/// Every list made of `values`, of each length up to `max`, shortest first.
fn lists(values: &[Value], max: usize) -> Vec<Value> {
    let mut out = vec![Value::list(Vec::new())];
    let mut last: Vec<Vec<Value>> = vec![Vec::new()];
    for _ in 0..max {
        let next: Vec<Vec<Value>> = last
            .iter()
            .flat_map(|prefix| {
                values.iter().map(move |v| {
                    let mut list = prefix.clone();
                    list.push(v.clone());
                    list
                })
            })
            .collect();
        out.extend(next.iter().cloned().map(Value::list));
        last = next;
    }
    out
}

/// Every combination of one value from each of `parts`, the last varying
/// fastest, at most `cap` of them.
fn product(parts: &[Vec<Value>], cap: usize) -> Vec<Vec<Value>> {
    let mut out = vec![Vec::new()];
    for part in parts {
        out = out
            .iter()
            .flat_map(|prefix| {
                part.iter().map(move |v| {
                    let mut combination = prefix.clone();
                    combination.push(v.clone());
                    combination
                })
            })
            .take(cap)
            .collect();
    }
    out
}

/// A few values of `ty`, the simplest first.
pub(super) fn values(ty: &Type, program: &Program) -> Vec<Value> {
    let fields = |fields: &[(String, Type)]| {
        let parts: Vec<Vec<Value>> = fields
            .iter()
            .map(|(_, t)| values(t, program).into_iter().take(FIELD_VALUES).collect())
            .collect();
        product(&parts, FIELD_VALUES * FIELD_VALUES * FIELD_VALUES)
            .into_iter()
            .map(|combination| {
                fields
                    .iter()
                    .map(|(name, _)| name.clone())
                    .zip(combination)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    match ty {
        // Only the runtime makes one.
        Type::Apply(..) | Type::Parameter(_) | Type::Runtime(_) => Vec::new(),
        Type::Bool => vec![Value::Bool(false), Value::Bool(true)],
        Type::Int(width) => [0, 1, -1, 2, -2, 3, width.max(), width.min()]
            .into_iter()
            .filter(|n| (width.min()..=width.max()).contains(n))
            .map(Value::Int)
            .collect(),
        Type::Bytes => {
            let elements: Vec<Value> = values(&Type::Int(Width::U8), program)
                .into_iter()
                .take(LIST_ELEMENTS)
                .collect();
            lists(&elements, MAX_LIST)
        }
        Type::Rat => ["0", "-1", "1/2", "2"]
            .into_iter()
            .filter_map(crate::rat::Rat::parse)
            .map(Value::Rat)
            .collect(),
        Type::Text => TEXTS
            .iter()
            .map(|t| Value::Text((*t).to_string()))
            .collect(),
        Type::List(element) => {
            let elements: Vec<Value> = values(element, program)
                .into_iter()
                .take(LIST_ELEMENTS)
                .collect();
            lists(&elements, MAX_LIST)
        }
        // An empty one, one of each of a few keys, and two of them, holding
        // one value or, in a map, two different ones.
        Type::Map(..) | Type::Set(_) => {
            let ordered = Ordered {
                ty: ty.clone(),
                ranks: program
                    .enums
                    .iter()
                    .map(|e| (e.name.clone(), e.variants.clone()))
                    .collect(),
            };
            let (key, stored) = match ty {
                Type::Map(key, value) => (&**key, values(value, program)),
                Type::Set(element) => (&**element, Vec::new()),
                _ => unreachable!("matched above"),
            };
            let value = stored.first().cloned();
            // A second value, so that two keys can hold different ones.
            let other = stored.get(1).cloned();
            let (empty, absent) = match ty {
                Type::Map(..) => (Value::Map(Arc::new(Vec::new())), value.is_none()),
                _ => (Value::Set(Arc::new(Vec::new())), false),
            };
            if absent {
                return vec![empty];
            }
            let keys: Vec<Value> = values(key, program)
                .into_iter()
                .take(FIELD_VALUES)
                .collect();
            let one = |from: &Value, k: &Value| insert(from, k.clone(), value.clone(), &ordered);
            let mut out = vec![empty.clone()];
            out.extend(keys.iter().map(|k| one(&empty, k)));
            out.extend(
                keys.windows(2)
                    .map(|pair| one(&one(&empty, &pair[0]), &pair[1])),
            );
            // The same two keys holding different values: a read of the wrong
            // key gives a different result only in such a map.
            if let Some(other) = &other {
                out.extend(keys.windows(2).map(|pair| {
                    insert(
                        &one(&empty, &pair[0]),
                        pair[1].clone(),
                        Some(other.clone()),
                        &ordered,
                    )
                }));
            }
            out
        }
        Type::Enum(name) => {
            let Some(e) = program.enums.iter().find(|e| e.name == *name) else {
                return Vec::new();
            };
            e.variants
                .iter()
                .zip(&e.fields)
                .flat_map(|(variant, declared)| {
                    fields(declared)
                        .into_iter()
                        .map(|f| Value::Variant(name.clone(), variant.clone(), f))
                        .collect::<Vec<_>>()
                })
                .collect()
        }
        Type::Record(name) => program
            .records
            .iter()
            .find(|r| r.name == *name)
            .map(|r| {
                fields(&r.fields)
                    .into_iter()
                    .map(|f| Value::Record(name.clone(), f))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// Each way to choose an index for every quantifier `count` deep, each below
/// the longest list tried.
pub(super) fn indices(count: usize) -> Vec<Vec<usize>> {
    let mut out = vec![Vec::new()];
    for _ in 0..count {
        out = out
            .iter()
            .flat_map(|prefix| {
                (0..=MAX_LIST).map(move |i| {
                    let mut chosen = prefix.clone();
                    chosen.push(i);
                    chosen
                })
            })
            .collect();
    }
    out
}

/// The most combinations [`has_admitted_input`] tries, and the total
/// interpreter call budget shared across the search.
const SMALL_TRIED: usize = 256;
const SMALL_CALL_BUDGET: usize = 2_000;
/// The largest integer it gives a parameter, either way from zero: a
/// recursion that counts down from a width's end takes too long to run.
const SMALL_INTEGER: i128 = 3;

/// Whether any small input is admitted by `function`'s contract within a
/// bounded call budget. Stops on the first admitted input; a budget stop
/// returns `false` so the caller falls through to the solvers.
pub(crate) fn has_admitted_input(function: &Function, program: &Program) -> bool {
    let parts: Vec<Vec<Value>> = function
        .params
        .iter()
        .map(|(_, ty)| {
            let mut tried = values(ty, program);
            tried.retain(|v| !matches!(v, Value::Int(n) if n.abs() > SMALL_INTEGER));
            tried
        })
        .collect();
    if parts.iter().any(Vec::is_empty) {
        return false;
    }
    let all = parts
        .iter()
        .fold(1usize, |all, part| all.saturating_mul(part.len()));
    let combinations = if all <= SMALL_TRIED {
        product(&parts, SMALL_TRIED)
    } else {
        // A step of SplitMix64 seeded by the combination and the parameter.
        let pick = |seed: usize| {
            let mut z = (seed as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        };
        (0..SMALL_TRIED)
            .map(|n| {
                let seeds = n * parts.len() + 1..;
                let chosen = |(part, seed): (&Vec<Value>, usize)| {
                    part[(pick(seed) % part.len() as u64) as usize].clone()
                };
                parts.iter().zip(seeds).map(chosen).collect()
            })
            .collect()
    };
    let budget = Budget::new(SMALL_CALL_BUDGET);
    for values in combinations {
        let names: Names = function
            .params
            .iter()
            .map(|(name, _)| name.clone())
            .zip(values)
            .collect();
        if admits_within(function, &names, &program.functions, Some(&budget)).is_ok() {
            return true;
        }
    }
    false
}

/// Tries small inputs for `obligation`, whose function `program` declares
/// with the types it uses, replaying each as a solver's model.
pub(crate) fn enumerate(obligation: &Obligation, program: &Program) -> Enumeration {
    let function = obligation.function;
    // An `until`'s claim is also about the states and the item of a step.
    let params: Vec<&(String, Type)> = function
        .params
        .iter()
        .chain(obligation.stop.iter().flat_map(|stop| &stop.until.params))
        .collect();
    let parts: Vec<Vec<Value>> = params.iter().map(|(_, ty)| values(ty, program)).collect();
    let bound: Vec<&String> = obligation.bound.iter().map(|(index, _)| index).collect();
    let mut enumeration = Enumeration {
        found: None,
        tried: 0,
        admitted: 0,
    };
    for combination in product(&parts, MAX_INPUTS) {
        enumeration.tried += 1;
        let inputs: Inputs = params
            .iter()
            .map(|(name, _)| name.clone())
            .zip(combination.iter().map(Value::source))
            .collect();
        if super::admitted(function, &inputs, program).is_err() {
            continue;
        }
        enumeration.admitted += 1;
        for chosen in indices(bound.len()) {
            let mut with_indices = inputs.clone();
            with_indices.extend(
                bound
                    .iter()
                    .map(|index| (*index).clone())
                    .zip(chosen.iter().map(usize::to_string)),
            );
            if replay(obligation, &with_indices) == Ok(Replay::Runs) {
                enumeration.found = Some(with_indices);
                return enumeration;
            }
        }
    }
    enumeration
}

#[cfg(test)]
mod tests {
    use super::{enumerate, lists, values};
    use crate::interpret::Value;
    use crate::obligation::obligations;
    use crate::syntax::{Program, Type};
    use crate::{check, syntax};

    fn checked(source: &str) -> Program {
        let mut program = syntax::parse(source).expect("parses");
        check::check(&mut program, &[]).expect("checks");
        program
    }

    #[test]
    fn lists_come_shortest_first() {
        let tried = lists(&[Value::Bool(false), Value::Bool(true)], 2);
        assert_eq!(tried.len(), 1 + 2 + 4);
        assert_eq!(tried[0], Value::list(Vec::new()));
        assert_eq!(tried[1], Value::list(vec![Value::Bool(false)]));
    }

    #[test]
    fn integers_include_both_ends_of_their_width() {
        let program = checked("");
        let tried = values(&Type::Int(syntax::Width::I32), &program);
        assert!(tried.contains(&Value::Int(i128::from(i32::MAX))));
        assert!(tried.contains(&Value::Int(i128::from(i32::MIN))));
    }

    #[test]
    fn a_small_input_refutes_what_it_breaks_and_only_that() {
        let program = checked(
            "fn all_a(xs: List<Text>) -> Bool
    ensures result
{
    all w in xs: w == \"a\"
}

fn first(xs: List<Text>) -> Bool
    requires length(xs) > 0
    ensures result == (xs[0] == \"a\")
{
    xs[0] == \"a\"
}
",
        );
        let all = obligations(&program);
        let false_one = all.iter().find(|o| o.clause == "ensures result").unwrap();
        let found = enumerate(false_one, &program);
        // `[]` holds; `[""]` is the first list that breaks it.
        assert_eq!(
            found.found,
            Some(vec![("xs".to_string(), "[\"\"]".to_string())])
        );
        let true_one = all
            .iter()
            .find(|o| o.clause.starts_with("ensures result =="))
            .unwrap();
        let none = enumerate(true_one, &program);
        assert_eq!(none.found, None);
        // Every list but the empty one meets `requires`.
        assert_eq!(none.admitted + 1, none.tried);
        assert!(matches!(
            none.outcome("Z3: ran out of time", crate::obligation::Polarity::Universal),
            crate::Outcome::Undecided { reason } if reason.contains("met `requires` and none breaks it")
        ));
    }

    #[test]
    fn a_map_holds_two_keys_with_different_values() {
        let program = checked("");
        let ty = Type::Map(
            Box::new(Type::Int(syntax::Width::I64)),
            Box::new(Type::Bool),
        );
        let tried = values(&ty, &program);
        let differing = tried.iter().any(|m| {
            let Value::Map(entries) = m else { return false };
            entries.len() == 2 && entries[0].1 != entries[1].1
        });
        assert!(differing, "{tried:?}");
        // A set has no values to vary.
        let set = Type::Set(Box::new(Type::Int(syntax::Width::I64)));
        assert_eq!(values(&set, &program).len(), 1 + 3 + 2);
    }

    #[test]
    fn a_small_input_reaches_a_row() {
        let program = checked(
            "fn sign(n: i32) -> i32
decide {
    | n * n == 4 and n < 0 => -1
    | otherwise            => 0
}
",
        );
        let all = obligations(&program);
        let row = all
            .iter()
            .find(|o| o.clause.contains("n * n == 4"))
            .unwrap();
        assert_eq!(
            enumerate(row, &program).found,
            Some(vec![("n".to_string(), "-2".to_string())])
        );
    }
}
