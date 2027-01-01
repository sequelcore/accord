//! Reading what the solvers say about a normalized function back in
//! source terms, for people.

use super::Unit;
use crate::interpret::{self, Value};
use crate::syntax::{Enum, Type, default_text};
use crate::{Inputs, Outcome, Refutation};

impl Unit<'_> {
    fn receipt_enums(&self) -> &[&Enum] {
        if self.source.machine.is_some() {
            &self.enums
        } else {
            &self.inventory().enums
        }
    }

    /// Source names and variants of the enums this unit uses.
    pub fn source_enums(&self) -> Vec<(String, Vec<String>)> {
        self.receipt_enums()
            .iter()
            .map(|e| (Type::Enum(e.name.clone()).name(), e.variants.clone()))
            .collect()
    }

    /// Each variant of the function's enums whose value outside Accord isn't
    /// the one its name gives, with that value.
    pub fn written_values(&self) -> Vec<(String, String)> {
        let written = |e: &Enum| -> Vec<(String, String)> {
            let owner = Type::Enum(e.name.clone()).name();
            e.variants
                .iter()
                .map(|v| (v, e.text(v)))
                .filter(|(v, text)| *text != default_text(v))
                .map(|(v, text)| (format!("{owner}.{v}"), text))
                .collect()
        };
        self.receipt_enums()
            .iter()
            .flat_map(|e| written(e))
            .collect()
    }

    /// A solver's inputs for the normalized function, in source terms.
    pub fn source_inputs(&self, inputs: &Inputs) -> Inputs {
        self.inputs_at(inputs, &self.program.functions[0].params)
    }

    pub(crate) fn inputs_at(&self, inputs: &Inputs, params: &[(String, Type)]) -> Inputs {
        inputs
            .iter()
            .map(|(name, value)| {
                let index = name.strip_prefix('p').and_then(|i| i.parse::<usize>().ok());
                let source_name = index
                    .and_then(|i| self.source.params.get(i))
                    .map_or(name.clone(), |(source, _)| source.clone());
                let source_value = index.and_then(|i| params.get(i)).map_or_else(
                    || value.clone(),
                    |(_, ty)| self.source_typed_value(value, ty),
                );
                (source_name, source_value)
            })
            .collect()
    }

    /// The actual argument types of a generic record or enum, including
    /// nested applications and parameters that do not occur in a field.
    pub(crate) fn instantiated(&self, ty: &Type, args: &[Type]) -> Type {
        let named = |g: &crate::syntax::Generics| {
            g.instance.as_ref().map(|(name, inner)| {
                Type::Apply(
                    name.clone(),
                    inner.iter().map(|t| self.instantiated(t, args)).collect(),
                )
                .name()
            })
        };
        match ty {
            Type::Parameter(b) => args[b.index].clone(),
            Type::Map(k, v) => Type::Map(
                Box::new(self.instantiated(k, args)),
                Box::new(self.instantiated(v, args)),
            ),
            Type::List(t) => Type::List(Box::new(self.instantiated(t, args))),
            Type::Set(t) => Type::Set(Box::new(self.instantiated(t, args))),
            Type::Enum(n) => Type::Enum(
                self.enums
                    .iter()
                    .find(|e| e.name == *n)
                    .and_then(|e| named(&e.generic))
                    .unwrap_or_else(|| n.clone()),
            ),
            Type::Record(n) => Type::Record(
                self.records
                    .iter()
                    .find(|r| r.name == *n)
                    .and_then(|r| named(&r.generic))
                    .unwrap_or_else(|| n.clone()),
            ),
            _ => ty.clone(),
        }
    }

    /// A value of the normalized function in source terms.
    pub fn source_of(&self, value: &Value) -> String {
        self.source_value_tree(value.clone()).source()
    }

    /// A normalized value, such as `E0.v1`, in source terms.
    pub fn source_value(&self, value: &str) -> String {
        self.program.functions.first().map_or_else(
            || value.to_string(),
            |f| self.source_typed_value(value, &f.ret),
        )
    }

    /// A normalized type, such as `E0`, in source terms.
    pub fn source_type(&self, ty: &Type) -> Type {
        match ty {
            Type::Enum(n) => Type::Enum(
                position(n, 'E')
                    .and_then(|index| self.enums.get(index))
                    .map_or_else(|| n.clone(), |e| e.name.clone()),
            ),
            Type::Record(n) => Type::Record(
                position(n, 'R')
                    .and_then(|index| self.records.get(index))
                    .map_or_else(|| n.clone(), |r| r.name.clone()),
            ),
            Type::List(t) => Type::List(Box::new(self.source_type(t))),
            Type::Set(t) => Type::Set(Box::new(self.source_type(t))),
            Type::Map(k, v) => {
                Type::Map(Box::new(self.source_type(k)), Box::new(self.source_type(v)))
            }
            _ => ty.clone(),
        }
    }

    /// A normalized value of type `ty`, in source terms.
    pub fn source_typed_value(&self, value: &str, ty: &Type) -> String {
        interpret::read(value, ty)
            .map_or_else(|| value.to_string(), |v| self.source_value_tree(v).source())
    }

    fn source_value_tree(&self, value: Value) -> Value {
        match value {
            Value::List(items) => Value::list(
                items
                    .iter()
                    .cloned()
                    .map(|v| self.source_value_tree(v))
                    .collect(),
            ),
            Value::Map(entries) => Value::Map(std::sync::Arc::new(
                entries
                    .iter()
                    .cloned()
                    .map(|(k, v)| (self.source_value_tree(k), self.source_value_tree(v)))
                    .collect(),
            )),
            Value::Set(items) => Value::Set(std::sync::Arc::new(
                items
                    .iter()
                    .cloned()
                    .map(|v| self.source_value_tree(v))
                    .collect(),
            )),
            Value::Variant(owner, variant, fields) => {
                let fields = self.source_fields(fields);
                let source = (|| {
                    let e = self.enums.get(position(&owner, 'E')?)?;
                    let index = position(&variant, 'v')?;
                    let name = e.variants.get(index)?;
                    let labels = relabel(&fields, &e.fields[index])?;
                    Some(Value::Variant(
                        e.generic
                            .instance
                            .as_ref()
                            .map_or(&e.name, |(n, _)| n)
                            .clone(),
                        name.clone(),
                        labels,
                    ))
                })();
                source.unwrap_or(Value::Variant(owner, variant, fields))
            }
            Value::Record(name, fields) => {
                let fields = self.source_fields(fields);
                let source = (|| {
                    let r = self.records.get(position(&name, 'R')?)?;
                    Some(Value::Record(
                        r.generic
                            .instance
                            .as_ref()
                            .map_or(&r.name, |(n, _)| n)
                            .clone(),
                        relabel(&fields, &r.fields)?,
                    ))
                })();
                source.unwrap_or(Value::Record(name, fields))
            }
            other => other,
        }
    }

    fn source_fields(&self, fields: Vec<(String, Value)>) -> Vec<(String, Value)> {
        fields
            .into_iter()
            .map(|(name, value)| (name, self.source_value_tree(value)))
            .collect()
    }
}

/// The index in a normalized name such as `E2`, after its `prefix`.
fn position(name: &str, prefix: char) -> Option<usize> {
    name.strip_prefix(prefix)?.parse().ok()
}

/// Normalized fields, `x0`, `x1`, ..., under their source names.
fn relabel(
    fields: &[(String, Value)],
    declared: &[(String, Type)],
) -> Option<Vec<(String, Value)>> {
    fields
        .iter()
        .map(|(name, value)| {
            let (source, _) = declared.get(position(name, 'x')?)?;
            Some((source.clone(), value.clone()))
        })
        .collect()
}

impl Unit<'_> {
    /// An outcome about the normalized function, in source terms.
    pub fn source_outcome(&self, outcome: Outcome) -> Outcome {
        match outcome {
            Outcome::Proved {
                witness: Some(inputs),
            } => Outcome::Proved {
                witness: Some(self.source_inputs(&inputs)),
            },
            Outcome::Refuted {
                evidence: Refutation::Counterexample(inputs),
            } => Outcome::Refuted {
                evidence: Refutation::Counterexample(self.source_inputs(&inputs)),
            },
            Outcome::WeakCallee { inputs, calls } => Outcome::WeakCallee {
                inputs: self.source_inputs(&inputs),
                calls,
            },
            other => other,
        }
    }
}
