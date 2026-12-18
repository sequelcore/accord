//! Quantifiers, `length` and indexing as TypeScript: `every`, `some` and
//! `filter` over an array. An index a quantifier ranges over is a `number`
//! there, though an `i64` in Accord, so it is read as a `bigint` except to
//! index an array.

use super::expr::Scope;
use super::structured::less;
use crate::syntax::{Build, Expr, Form, Quantifier, Range, Type, Width};

impl Scope<'_> {
    /// The type of a list's elements, where it is known.
    fn element(&self, list: &Expr) -> Type {
        let known = match self.ty(list) {
            Some(Type::List(element)) => Some(*element),
            Some(Type::Bytes) => Some(Type::Int(Width::U8)),
            _ => None,
        };
        // Only a width matters here, and no list holds integers: only
        // `Bytes` does.
        known.unwrap_or(Type::Bool)
    }

    pub(super) fn quantified(
        &self,
        quantifier: Quantifier,
        name: &str,
        range: &Range,
        condition: &Expr,
    ) -> String {
        let list = self.wrapped(range.list(), None);
        let mut params = self.params.to_vec();
        let mut indices = self.indices.to_vec();
        let binding = match range {
            Range::Elements(items) => {
                params.push((name.to_string(), self.element(items)));
                format!("({})", super::camel(name))
            }
            Range::Indices(_) => {
                params.push((name.to_string(), Type::Int(Width::I64)));
                indices.push(name.to_string());
                format!("(_, {})", super::camel(name))
            }
        };
        let inner = Scope {
            params: &params,
            indices: &indices,
            ..*self
        };
        let condition = inner.bare(condition, None);
        match quantifier {
            Quantifier::All => format!("{list}.every({binding} => {condition})"),
            Quantifier::Any => format!("{list}.some({binding} => {condition})"),
            Quantifier::Count => format!("BigInt({list}.filter({binding} => {condition}).length)"),
        }
    }

    /// `for` as `map`, or `flatMap` when it has a `where`, so an index keeps
    /// its element's place; `sum` as `reduce`; `sort` as the stable
    /// `sortBy$`. `group` builds a map, with stable buckets.
    pub(super) fn build(&self, build: &Build) -> String {
        let (Some(element), Some(body_type)) = (&build.element, &build.body_type) else {
            unreachable!("`check` types every value-building form")
        };
        let mut list = self.wrapped(build.range.list(), None);
        let mut params = self.params.to_vec();
        let mut indices = self.indices.to_vec();
        let name = super::camel(&build.name);
        params.push((build.name.clone(), element.clone()));
        let by_index = matches!(build.range, Range::Indices(_));
        // `sort` gives its indices back, so they are `bigint`s from the start.
        if by_index && matches!(build.form, Form::Sort | Form::Group) {
            list = format!("{list}.map((_, {name}) => BigInt({name}))");
        } else if by_index {
            indices.push(build.name.clone());
        }
        let binding = if by_index && !matches!(build.form, Form::Sort | Form::Group) {
            format!("_, {name}")
        } else {
            name
        };
        let inner = Scope {
            params: &params,
            indices: &indices,
            ..*self
        };
        let width = match body_type {
            Type::Int(width) => Some(*width),
            _ => None,
        };
        let filter = build.filter.as_ref().map(|f| inner.wrapped(f, None));
        match build.form {
            Form::For => {
                let value = inner.bare(&build.body, width);
                match filter {
                    None => format!("{list}.map(({binding}) => {})", arrow_body(value)),
                    Some(kept) => format!("{list}.flatMap(({binding}) => {kept} ? [{value}] : [])"),
                }
            }
            Form::Sum if build.body_type == Some(Type::Rat) => {
                let value = inner.bare(&build.body, None);
                let added = format!("ratAdd$(sum$, {value})");
                let body = match filter {
                    None => added,
                    Some(kept) => format!("{kept} ? {added} : sum$"),
                };
                format!("{list}.reduce((sum$, {binding}) => {body}, rat$(0n))")
            }
            Form::Sum => {
                let value = inner.wrapped(&build.body, width);
                let zero = match width {
                    Some(Width::I64) => "0n",
                    _ => "0",
                };
                let added = match filter {
                    None => format!("sum$ + {value}"),
                    Some(kept) => format!("{kept} ? sum$ + {value} : sum$"),
                };
                format!("{list}.reduce((sum$, {binding}) => {added}, {zero})")
            }
            Form::Sort | Form::Group => {
                let key = arrow_body(inner.bare(&build.body, width));
                let kept = match filter {
                    None => list,
                    Some(kept) => format!("{list}.filter(({binding}) => {kept})"),
                };
                format!(
                    "{}({kept}, ({binding}) => {key}, (a$, b$) => {})",
                    if build.form == Form::Sort {
                        "sortBy$"
                    } else {
                        "groupBy$"
                    },
                    less(body_type, "a$", "b$")
                )
            }
        }
    }

    pub(super) fn length(&self, list: &Expr) -> String {
        format!("BigInt({}.length)", self.wrapped(list, None))
    }

    /// An element, asserted present: every index is proved within its list,
    /// so the module typechecks under `noUncheckedIndexedAccess`.
    pub(super) fn index(&self, list: &Expr, index: &Expr) -> String {
        let at = match index {
            Expr::Name(name, _) if self.indices.contains(name) => super::camel(name),
            _ => format!("Number({})", self.bare(index, Some(Width::I64))),
        };
        format!("{}[{at}]!", self.wrapped(list, None))
    }

    /// Whether `name` is an index a quantifier ranges over.
    pub(super) fn is_index(&self, name: &str) -> bool {
        self.indices.iter().any(|n| n == name)
    }
}

/// An arrow function's body: an object literal is parenthesized, so it isn't
/// read as a block.
fn arrow_body(value: String) -> String {
    if value.starts_with('{') {
        format!("({value})")
    } else {
        value
    }
}
