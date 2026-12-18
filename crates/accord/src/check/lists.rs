//! Quantifiers over lists, `length` and indexing.

use super::expr::Scope;
use super::{check_type, generics, type_name};
use crate::syntax::{Build, Expr, Form, Quantifier, Range, Type, Width};
use crate::{Bound, Diagnostic};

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

    /// The type of a value-building form: `List<U>` for `for`, the value's
    /// integer type for `sum`, `Map<K, List<T>>` for `group` and `List<T>`
    /// for `sort`. Its filter and body are pure, and a key has the built-in
    /// order.
    pub(super) fn build(
        &self,
        build: &mut Build,
        expected: Option<&Type>,
    ) -> Result<Type, Diagnostic> {
        let (form, line) = (build.form, build.site.line);
        let refuse = |message: String| Err(Diagnostic::new(line, message));
        if self.spec {
            return refuse(format!("a specification can't hold `{}` yet", form.name()));
        }
        if self.bound {
            return refuse(format!(
                "`{}` can't be inside a quantifier or another `for`, `sum`, `group` or `sort` yet: call a function that builds the inner value",
                form.name()
            ));
        }
        let name = &build.name;
        if name == "result" || self.params.iter().any(|(n, _)| n == name) {
            return refuse(format!("`{name}` is already a name here"));
        }
        let element = match self.infer(build.range.list_mut(), None)? {
            Type::List(element) => *element,
            Type::Bytes => Type::Int(Width::U8),
            other => {
                return refuse(format!(
                    "`{}` ranges over a list or `Bytes`, not a `{}`",
                    form.name(),
                    type_name(&other)
                ));
            }
        };
        let bound = match build.range {
            Range::Elements(_) => element,
            Range::Indices(_) => Type::Int(Width::I64),
        };
        let mut params = self.params.to_vec();
        params.push((name.clone(), bound.clone()));
        let inner = Scope {
            params: &params,
            bound: true,
            ..*self
        };
        if let Some(filter) = &mut build.filter {
            inner.condition(filter)?;
        }
        let hint = match (form, expected) {
            (Form::For, Some(Type::List(element))) => Some((**element).clone()),
            (Form::Sum, Some(ty @ (Type::Int(_) | Type::Rat))) => Some(ty.clone()),
            _ => None,
        };
        let body = inner.infer(&mut build.body, hint.as_ref())?;
        let pure = build.filter.iter().chain([&build.body]);
        if pure.into_iter().any(|e| inner.effectful(e)) {
            return refuse(format!(
                "`{}` builds a value, so its condition and body can't have effects: call the effectful function outside it",
                form.name()
            ));
        }
        let built = match form {
            Form::For => {
                if body == Type::Int(Width::U8) {
                    return refuse("`for` can't build `Bytes` yet".to_string());
                }
                Type::List(Box::new(body.clone()))
            }
            Form::Sum => match body {
                Type::Rat => Type::Rat,
                Type::Int(width) => {
                    build.site.width = Some(width);
                    body.clone()
                }
                ref other => {
                    return refuse(format!(
                        "`sum` adds integers or rationals, not a `{}`",
                        type_name(other)
                    ));
                }
            },
            Form::Group | Form::Sort => {
                generics::require(self.types, &body, Bound::Ord, line).map_err(|d| {
                    Diagnostic::new(
                        line,
                        format!(
                            "`{}` needs a key with the built-in order: {}",
                            form.name(),
                            d.message
                        ),
                    )
                })?;
                build.order = Some(self.ordered(body.clone()));
                let elements = Type::List(Box::new(bound.clone()));
                match form {
                    Form::Group => Type::Map(Box::new(body.clone()), Box::new(elements)),
                    _ => elements,
                }
            }
        };
        if !matches!(built, Type::Int(_)) {
            check_type(self.types, &built, line)?;
        }
        build.element = Some(bound);
        build.body_type = Some(body);
        Ok(built)
    }

    /// Checks `length(value)`, an `i64`, and gives the type it measures.
    pub(super) fn length(&self, value: &mut Expr, line: usize) -> Result<Type, Diagnostic> {
        match self.infer(value, None)? {
            ty @ (Type::List(_) | Type::Bytes | Type::Text | Type::Map(..) | Type::Set(_)) => {
                Ok(ty)
            }
            other => Err(Diagnostic::new(
                line,
                format!(
                    "`length` needs a list, `Bytes`, a text, a map or a set, not a `{}`",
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

    /// The type of `list[index]`: the list's element type, `Text` for a
    /// text's code point, or a map's value type; and the type indexed.
    pub(super) fn index(
        &self,
        list: &mut Expr,
        index: &mut Expr,
        line: usize,
    ) -> Result<(Type, Type), Diagnostic> {
        self.may_index(line)?;
        let indexed = self.infer(list, None)?;
        let element = match &indexed {
            Type::List(element) => (**element).clone(),
            Type::Bytes => Type::Int(Width::U8),
            Type::Text => Type::Text,
            Type::Map(key, value) => {
                self.value(index, key, "a map is looked up by its key type")?;
                return Ok(((**value).clone(), indexed));
            }
            other => {
                return Err(Diagnostic::new(
                    list.line(),
                    format!(
                        "only a list, `Bytes`, a text or a map can be indexed, not a `{}`",
                        type_name(other)
                    ),
                ));
            }
        };
        self.value(index, &Type::Int(Width::I64), "an index must be an `i64`")?;
        Ok((element, indexed))
    }
}
