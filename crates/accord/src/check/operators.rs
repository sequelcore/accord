//! Binary operators: membership, comparisons and connectives.

use super::expr::Scope;
use super::type_name;
use crate::Diagnostic;
use crate::syntax::{Expr, Op, Ordered, Type, Width};

impl Scope<'_> {
    /// The type of `left op right`, and what it orders when it orders values
    /// other than integers; for `in` on a map or a set, and for `==` or `!=`
    /// between maps or sets, the map or set.
    pub(super) fn binary(
        &self,
        op: Op,
        left: &mut Expr,
        right: &mut Expr,
    ) -> Result<(Type, Option<Ordered>), Diagnostic> {
        // A `true` or `false` carries no line; the other side does.
        let line = match left.line() {
            0 => right.line(),
            line => line,
        };
        match op {
            Op::In => {
                // The list that holds an element of this type: a list of
                // `u8` is `Bytes`.
                let holding = |element: &Type| {
                    if *element == Type::Int(Width::U8) {
                        Type::Bytes
                    } else {
                        Type::List(Box::new(element.clone()))
                    }
                };
                let (element, list) = if self.needs_context(right) {
                    let element = self.infer(left, None)?;
                    let list = holding(&element);
                    (element, self.infer(right, Some(&list))?)
                } else {
                    let list = self.infer(right, None)?;
                    if let Type::Map(key, _) | Type::Set(key) = &list {
                        self.value(left, key, "`in` on a map or a set needs its key type")?;
                        return Ok((Type::Bool, Some(self.ordered(list))));
                    }
                    let element = match &list {
                        Type::List(t) => Some((**t).clone()),
                        Type::Bytes => Some(Type::Int(Width::U8)),
                        _ => None,
                    };
                    (self.infer(left, element.as_ref())?, list)
                };
                if self.types.instances.is_some() {
                    super::generics::require(self.types, &element, crate::Bound::Eq, line)?;
                }
                if list == holding(&element) {
                    Ok((Type::Bool, None))
                } else {
                    Err(Diagnostic::new(
                        line,
                        format!(
                            "`in` needs a `{}` on its right",
                            type_name(&holding(&element))
                        ),
                    ))
                }
            }
            Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                let (l, r) = self.pair(left, right, None)?;
                let ordered = !matches!(op, Op::Eq | Op::Ne);
                if self.types.instances.is_some() {
                    super::generics::require(
                        self.types,
                        &l,
                        if ordered {
                            crate::Bound::Ord
                        } else {
                            crate::Bound::Eq
                        },
                        line,
                    )?;
                }
                if l != r {
                    Err(Diagnostic::new(
                        line,
                        "both sides of a comparison need the same type",
                    ))
                } else if let Type::Runtime(name) = &l {
                    Err(Diagnostic::new(
                        line,
                        format!("`{name}` is a runtime type, whose values Accord can't compare"),
                    ))
                } else if self.types.holds(&l, &|t| matches!(t, Type::Runtime(_))) {
                    // Comparing a record or a variant compares its fields,
                    // so one that holds a runtime type's value can't be
                    // compared either.
                    Err(Diagnostic::new(
                        line,
                        format!(
                            "`{}` can't be compared: it holds a runtime type's value",
                            type_name(&l)
                        ),
                    ))
                } else if !ordered && matches!(l, Type::Map(..) | Type::Set(_)) {
                    // Equal maps or sets hold the same contents, which a
                    // proof can only compare knowing their type.
                    Ok((Type::Bool, Some(self.ordered(l))))
                } else if !ordered || matches!(l, Type::Int(_)) {
                    Ok((Type::Bool, None))
                } else if self
                    .types
                    .holds(&l, &|t| matches!(t, Type::List(_) | Type::Bytes))
                {
                    Err(Diagnostic::new(
                        line,
                        format!(
                            "`{}` can't be ordered: lists have no order yet",
                            type_name(&l)
                        ),
                    ))
                } else if self
                    .types
                    .holds(&l, &|t| matches!(t, Type::Map(..) | Type::Set(_)))
                {
                    Err(Diagnostic::new(
                        line,
                        format!(
                            "`{}` can't be ordered: maps and sets have no order",
                            type_name(&l)
                        ),
                    ))
                } else {
                    Ok((Type::Bool, Some(self.ordered(l))))
                }
            }
            Op::And | Op::Or | Op::Implies => {
                self.condition(left)?;
                self.condition(right)?;
                Ok((Type::Bool, None))
            }
        }
    }
}
