//! Maps and sets: `Map.empty`, `Set.empty`, `insert` and `keys`. A lookup,
//! `in` and `length` on a map or a set are checked where their list forms
//! are, and written as an [`Expr::Keyed`] there too.

use super::expr::Scope;
use super::{check_type, type_name};
use crate::Diagnostic;
use crate::syntax::{Expr, Keyed, Ordered, Site, Type, Width};

/// The names of the built-in functions on maps and sets, which a program
/// can't declare.
pub(super) const BUILT_IN: [&str; 2] = ["insert", "keys"];

impl Scope<'_> {
    /// What the built-in order needs to compare values of `ty`, or the keys
    /// of a map or set `ty`: the variants of each enum they hold.
    pub(super) fn ordered(&self, ty: Type) -> Ordered {
        let ranks = self
            .types
            .enums
            .iter()
            .filter(|e| self.types.holds(&ty, &|t| *t == Type::Enum(e.name.clone())))
            .map(|e| (e.name.clone(), e.variants.clone()))
            .collect();
        Ordered { ty, ranks }
    }

    /// `Map.empty` or `Set.empty` as an [`Expr::Keyed`], of the type
    /// expected where it is written.
    pub(super) fn empty(
        &self,
        owner: &str,
        expected: Option<&Type>,
        line: usize,
    ) -> Result<(Expr, Type), Diagnostic> {
        let ty = match expected {
            Some(ty @ Type::Map(..)) if owner == "Map" => ty.clone(),
            Some(ty @ Type::Set(_)) if owner == "Set" => ty.clone(),
            _ => {
                return Err(Diagnostic::new(
                    line,
                    format!("the type of `{owner}.empty` isn't known here"),
                ));
            }
        };
        let site = Site {
            width: None,
            text: format!("{owner}.empty"),
            line,
            call: None,
            origin: 0,
        };
        Ok((
            Expr::Keyed(
                Keyed::Empty,
                Vec::new(),
                Box::new(self.ordered(ty.clone())),
                site,
            ),
            ty,
        ))
    }

    /// `insert(…)` or `keys(…)` as an [`Expr::Keyed`], and its type.
    pub(super) fn keyed_call(
        &self,
        name: &str,
        args: &mut Vec<(Option<String>, Expr)>,
        expected: Option<&Type>,
        site: &Site,
    ) -> Result<(Expr, Type), Diagnostic> {
        let line = site.line;
        if args.iter().any(|(label, _)| label.is_some()) {
            return Err(Diagnostic::new(
                line,
                format!("`{name}` takes its arguments without labels"),
            ));
        }
        let mut operands: Vec<Expr> = std::mem::take(args).into_iter().map(|(_, a)| a).collect();
        let (keyed, ty, result) = if name == "keys" {
            let [collection] = operands.as_mut_slice() else {
                return Err(Diagnostic::new(line, "`keys` takes a map or a set"));
            };
            let ty = self.infer(collection, None)?;
            let key = match &ty {
                Type::Map(key, _) | Type::Set(key) => (**key).clone(),
                other => {
                    return Err(Diagnostic::new(
                        line,
                        format!("`keys` takes a map or a set, not a `{}`", type_name(other)),
                    ));
                }
            };
            // A list of `u8` is `Bytes`.
            let list = if key == Type::Int(Width::U8) {
                Type::Bytes
            } else {
                Type::List(Box::new(key))
            };
            (Keyed::Keys, ty, list)
        } else {
            let ty = self.insert(&mut operands, expected, line)?;
            (Keyed::Insert, ty.clone(), ty)
        };
        Ok((
            Expr::Keyed(keyed, operands, Box::new(self.ordered(ty)), site.clone()),
            result,
        ))
    }

    /// The map or set `insert` gives, its operands checked: a map, a key and
    /// a value, or a set and a value. An empty map or set takes its type from
    /// the context, or else from the key and value.
    fn insert(
        &self,
        operands: &mut [Expr],
        expected: Option<&Type>,
        line: usize,
    ) -> Result<Type, Diagnostic> {
        let shape = "`insert` takes a map, a key and a value, or a set and a value";
        let Some((collection, rest)) = operands.split_first_mut() else {
            return Err(Diagnostic::new(line, shape));
        };
        let expected = expected.filter(|t| matches!(t, Type::Map(..) | Type::Set(_)));
        let ty = if expected.is_none() && self.needs_context(collection) {
            let ty = match rest {
                [key, value] => Type::Map(
                    Box::new(self.infer(key, None)?),
                    Box::new(self.infer(value, None)?),
                ),
                [value] => Type::Set(Box::new(self.infer(value, None)?)),
                _ => return Err(Diagnostic::new(line, shape)),
            };
            check_type(self.types, &ty, line)?;
            self.infer(collection, Some(&ty))?
        } else {
            self.infer(collection, expected)?
        };
        match (&ty, rest) {
            (Type::Map(key_type, value_type), [key, value]) => {
                self.value(key, key_type, "a map's key must have the map's key type")?;
                self.value(
                    value,
                    value_type,
                    "a map's value must have the map's value type",
                )?;
            }
            (Type::Set(element), [value]) => {
                self.value(value, element, "a set's value must have the set's type")?;
            }
            _ => return Err(Diagnostic::new(line, shape)),
        }
        Ok(ty)
    }

    /// The type of an [`Expr::Keyed`] the checker already wrote.
    pub(super) fn keyed_type(keyed: Keyed, ordered: &Ordered) -> Type {
        let key = match &ordered.ty {
            Type::Map(key, _) | Type::Set(key) => (**key).clone(),
            _ => unreachable!("`check` writes an `Expr::Keyed` only for a map or a set"),
        };
        match keyed {
            Keyed::Empty | Keyed::Insert => ordered.ty.clone(),
            Keyed::Get => match &ordered.ty {
                Type::Map(_, value) => (**value).clone(),
                _ => unreachable!("`check` looks up only a map"),
            },
            Keyed::Has => Type::Bool,
            Keyed::Keys if key == Type::Int(Width::U8) => Type::Bytes,
            Keyed::Keys => Type::List(Box::new(key)),
            Keyed::Size => Type::Int(Width::I64),
        }
    }
}
