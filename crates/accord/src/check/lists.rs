//! Quantifiers over lists, `length` and indexing.

use super::expr::Scope;
use super::type_name;
use crate::Diagnostic;
use crate::syntax::{Expr, Quantifier, Range, Type, Width};

impl Scope<'_> {
    /// The type of `quantifier name in range: condition`: `Bool` for `all`
    /// and `any`, `i64` for `count`.
    pub(super) fn quantified(
        &self,
        quantifier: Quantifier,
        name: &str,
        range: &mut Range,
        condition: &mut Expr,
        line: usize,
    ) -> Result<Type, Diagnostic> {
        if quantifier == Quantifier::Count && self.bound {
            return Err(Diagnostic::new(
                line,
                "`count` can't be inside another quantifier yet",
            ));
        }
        if name == "result" || self.params.iter().any(|(n, _)| n == name) {
            return Err(Diagnostic::new(
                line,
                format!("`{name}` is already a name here"),
            ));
        }
        let element = match self.infer(range.list_mut(), None)? {
            Type::List(element) => *element,
            Type::Bytes => Type::Int(Width::U8),
            other => {
                return Err(Diagnostic::new(
                    line,
                    format!(
                        "`{}` ranges over a list or `Bytes`, not a `{}`",
                        quantifier.name(),
                        type_name(&other)
                    ),
                ));
            }
        };
        let bound = match range {
            Range::Elements(_) => element,
            Range::Indices(_) => Type::Int(Width::I64),
        };
        let mut params = self.params.to_vec();
        params.push((name.to_string(), bound));
        let inner = Scope {
            params: &params,
            bound: true,
            ..*self
        };
        inner.condition(condition)?;
        Ok(match quantifier {
            Quantifier::Count => Type::Int(Width::I64),
            Quantifier::All | Quantifier::Any => Type::Bool,
        })
    }

    /// Checks `length(value)`, an `i64`, and says whether it measures a text
    /// rather than a list.
    pub(super) fn length(&self, value: &mut Expr, line: usize) -> Result<bool, Diagnostic> {
        match self.infer(value, None)? {
            Type::List(_) | Type::Bytes => Ok(false),
            Type::Text => Ok(true),
            other => Err(Diagnostic::new(
                line,
                format!(
                    "`length` needs a list, `Bytes` or a text, not a `{}`",
                    type_name(&other)
                ),
            )),
        }
    }

    /// Whether `list[index]`, or a `slice`, may be written here, which
    /// carries the obligation that it is in range.
    pub(super) fn may_index(&self, line: usize) -> Result<(), Diagnostic> {
        if self.indexing {
            return Ok(());
        }
        Err(Diagnostic::new(
            line,
            if self.spec {
                "a `requires` or `open when` can't index a list or a text yet"
            } else {
                "an example's arguments can't index a list or a text"
            },
        ))
    }

    /// The type of `list[index]`: the list's element type, or `Text` for
    /// a text's code point; and whether `list` is a text.
    pub(super) fn index(
        &self,
        list: &mut Expr,
        index: &mut Expr,
        line: usize,
    ) -> Result<(Type, bool), Diagnostic> {
        self.may_index(line)?;
        let (element, text) = match self.infer(list, None)? {
            Type::List(element) => (*element, false),
            Type::Bytes => (Type::Int(Width::U8), false),
            Type::Text => (Type::Text, true),
            other => {
                return Err(Diagnostic::new(
                    list.line(),
                    format!(
                        "only a list, `Bytes` or a text can be indexed, not a `{}`",
                        type_name(&other)
                    ),
                ));
            }
        };
        self.value(index, &Type::Int(Width::I64), "an index must be an `i64`")?;
        Ok((element, text))
    }
}
