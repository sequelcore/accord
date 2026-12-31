//! The type of each expression, given the type its context expects; it
//! resolves bare variants and the width of integer literals and arithmetic.

use super::Types;
use super::calls::Signature;
use super::type_name;
use crate::Diagnostic;
use crate::syntax::{Arith, Expr, Keyed, Op, Site, Type, Width};

pub(super) struct Scope<'a> {
    pub types: Types<'a>,
    pub params: &'a [(String, Type)],
    pub result: Option<&'a Type>,
    /// In `requires` and `ensures`, integers are mathematical: a literal
    /// needn't fit its type.
    pub spec: bool,
    /// The functions a call may name; `None` where no call is allowed.
    pub functions: Option<&'a [Signature]>,
    /// Whether a list may be indexed here.
    pub indexing: bool,
    /// Whether this is inside a quantifier's condition.
    pub bound: bool,
}

impl Scope<'_> {
    pub(super) fn param(&self, name: &str) -> Option<&Type> {
        self.params.iter().find(|(n, _)| n == name).map(|(_, t)| t)
    }

    /// Whether `name` is a function a call here may name.
    fn is_function(&self, name: &str) -> bool {
        self.functions
            .is_some_and(|functions| functions.iter().any(|f| f.name == name))
    }

    /// Whether `expr` takes its type from its context: a bare variant (a name
    /// that isn't `result` or a parameter, or a variant built like a call),
    /// an integer literal, an empty map or set, or arithmetic made only of
    /// those.
    pub(super) fn needs_context(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Name(name, _) => name != "result" && self.param(name).is_none(),
            Expr::Call(name, ..) => {
                !self.is_function(name)
                    && self.types.enums.iter().any(|e| e.variants.contains(name))
            }
            Expr::Int(..) => true,
            Expr::Variant(owner, name, _) => {
                matches!(owner.as_str(), "Map" | "Set") && name == "empty"
            }
            Expr::List(items, ..) => items.iter().all(|item| self.needs_context(item)),
            Expr::Neg(inner, _) => self.needs_context(inner),
            Expr::Arith(_, left, right, _) => self.needs_context(left) && self.needs_context(right),
            _ => false,
        }
    }

    /// The types of two operands that must agree, inferring the one that
    /// needs its context second.
    pub(super) fn pair(
        &self,
        left: &mut Expr,
        right: &mut Expr,
        expected: Option<&Type>,
    ) -> Result<(Type, Type), Diagnostic> {
        if self.needs_context(left) {
            let r = self.infer(right, expected)?;
            Ok((self.infer(left, Some(&r))?, r))
        } else {
            let l = self.infer(left, expected)?;
            let r = self.infer(right, Some(&l))?;
            Ok((l, r))
        }
    }

    /// The type of `expr`, given the type its context expects, if known.
    pub(super) fn infer(
        &self,
        expr: &mut Expr,
        expected: Option<&Type>,
    ) -> Result<Type, Diagnostic> {
        match (expected, &mut *expr) {
            (Some(Type::Record(target)), Expr::Record(owner, ..))
            | (Some(Type::Enum(target)), Expr::Variant(owner, ..) | Expr::Construct(owner, ..))
                if target
                    .split_once('<')
                    .is_some_and(|(base, _)| base == owner)
                    && self.param(owner).is_none() =>
            {
                owner.clone_from(target)
            }
            _ => {}
        }
        match expr {
            Expr::Bool(_) => Ok(Type::Bool),
            Expr::Text(..) => Ok(Type::Text),
            Expr::Let(name, ty, value, rest, line) => {
                if name == "result" || self.param(name).is_some() {
                    return Err(Diagnostic::new(
                        *line,
                        format!("`{name}` is already a name here"),
                    ));
                }
                let bound = self.infer(value, None)?;
                *ty = Some(bound.clone());
                let mut params = self.params.to_vec();
                params.push((name.clone(), bound));
                Scope {
                    params: &params,
                    ..*self
                }
                .infer(rest, expected)
            }
            Expr::List(items, element, line) => {
                let known = match expected {
                    Some(Type::List(t)) => Some((**t).clone()),
                    Some(Type::Bytes) => Some(Type::Int(Width::U8)),
                    _ => None,
                };
                let ty = match known {
                    Some(t) => t,
                    None => {
                        let Some(first) = items.iter_mut().find(|i| !self.needs_context(i)) else {
                            return Err(Diagnostic::new(
                                *line,
                                "the type of this list isn't known here",
                            ));
                        };
                        self.infer(first, None)?
                    }
                };
                for item in items.iter_mut() {
                    self.value(
                        item,
                        &ty,
                        &format!("each element must be a `{}`", type_name(&ty)),
                    )?;
                }
                *element = Some(ty.clone());
                // A list of bytes is `Bytes`: `List<u8>` isn't a type.
                Ok(if ty == Type::Int(Width::U8) {
                    Type::Bytes
                } else {
                    Type::List(Box::new(ty))
                })
            }
            Expr::Int(value, line) => match expected {
                Some(Type::Int(width)) if self.spec || *value <= width.max() => {
                    Ok(Type::Int(*width))
                }
                Some(Type::Int(width)) => Err(Diagnostic::new(
                    *line,
                    format!("`{value}` doesn't fit `{}`", width.name()),
                )),
                Some(other) => Err(Diagnostic::new(
                    *line,
                    format!(
                        "`{value}` is an integer, but a `{}` is needed here",
                        type_name(other)
                    ),
                )),
                None => Err(Diagnostic::new(
                    *line,
                    format!("the type of `{value}` isn't known here"),
                )),
            },
            Expr::Neg(inner, site) => {
                let ty = match (inner.as_mut(), expected) {
                    // The literal after `-` may be one past the largest value.
                    (Expr::Int(value, line), Some(Type::Int(width))) => {
                        if !self.spec && -*value < width.min() {
                            return Err(Diagnostic::new(
                                *line,
                                format!("`-{value}` doesn't fit `{}`", width.name()),
                            ));
                        }
                        Type::Int(*width)
                    }
                    (inner, _) => self.infer(inner, expected)?,
                };
                match ty {
                    Type::Rat => Ok(ty),
                    Type::Int(width) => {
                        site.width = Some(width);
                        Ok(ty)
                    }
                    other => Err(Diagnostic::new(
                        site.line,
                        format!("`-` needs an integer, not a `{}`", type_name(&other)),
                    )),
                }
            }
            Expr::Arith(arith, left, right, site) => match self.pair(left, right, expected)? {
                (Type::Rat, Type::Rat) if *arith == Arith::Div && self.spec && !self.indexing => {
                    Err(Diagnostic::new(
                        site.line,
                        "division needs a body or ensures clause",
                    ))
                }
                (Type::Rat, Type::Rat) => Ok(Type::Rat),
                (_, _) if *arith == Arith::Div => {
                    Err(Diagnostic::new(site.line, "division needs two Rat values"))
                }
                (Type::Int(l), Type::Int(r)) if l == r => {
                    site.width = Some(l);
                    Ok(Type::Int(l))
                }
                (Type::Text, Type::Text) if *arith == Arith::Add => {
                    let blank = || Box::new(Expr::Bool(false));
                    *expr = Expr::Concat(
                        std::mem::replace(left, blank()),
                        std::mem::replace(right, blank()),
                        site.clone(),
                    );
                    Ok(Type::Text)
                }
                (l, r) if *arith == Arith::Add && (l == Type::Text || r == Type::Text) => {
                    Err(Diagnostic::new(
                        site.line,
                        format!(
                            "`{}` mixes `{}` and `{}`: `+` joins two texts or adds two integers of one type",
                            site.text,
                            type_name(&l),
                            type_name(&r),
                        ),
                    ))
                }
                _ => Err(Diagnostic::new(
                    site.line,
                    format!("both sides of `{}` need the same numeric type", site.text),
                )),
            },
            Expr::Concat(left, right, site) => {
                for side in [left, right] {
                    self.value(
                        side,
                        &Type::Text,
                        &format!("both sides of `{}` need to be texts", site.text),
                    )?;
                }
                Ok(Type::Text)
            }
            Expr::Decimal(value, site) => {
                // A literal's type isn't known from `decimal`: it is an `i64`.
                let ty = if self.needs_context(value) {
                    self.infer(value, Some(&Type::Int(Width::I64)))?
                } else {
                    self.infer(value, None)?
                };
                match ty {
                    Type::Int(width) => {
                        site.width = Some(width);
                        Ok(Type::Text)
                    }
                    other => Err(Diagnostic::new(
                        site.line,
                        format!("`decimal` needs an integer, not a `{}`", type_name(&other)),
                    )),
                }
            }
            Expr::Name(name, line) => {
                if name == "result" {
                    return self.result.cloned().ok_or_else(|| {
                        Diagnostic::new(*line, "`result` is only available in `ensures`")
                    });
                }
                if let Some(ty) = self.param(name) {
                    return Ok(ty.clone());
                }
                if let Some(Type::Enum(expected)) = expected
                    && self.has_variant(expected, name)
                {
                    self.fieldless(expected, name, *line)?;
                    let ty = Type::Enum(expected.clone());
                    *expr = Expr::Variant(expected.clone(), name.clone(), *line);
                    return Ok(ty);
                }
                match self.types.enums.iter().find(|e| e.variants.contains(name)) {
                    Some(owner) => Err(Diagnostic::new(
                        *line,
                        format!(
                            "the type of `{name}` isn't known here: write `{}.{name}`",
                            owner.name
                        ),
                    )),
                    None => Err(Diagnostic::new(*line, format!("unknown name `{name}`"))),
                }
            }
            // `value.field`, which reads like a qualified variant.
            Expr::Variant(owner, name, line) if self.param(owner).is_some() => {
                let value = Expr::Name(std::mem::take(owner), *line);
                *expr = Expr::Field(Box::new(value), None, std::mem::take(name), *line);
                self.infer(expr, expected)
            }
            Expr::Variant(owner, name, line)
                if matches!(owner.as_str(), "Map" | "Set") && name == "empty" =>
            {
                let (keyed, ty) = self.empty(owner, expected, *line)?;
                *expr = keyed;
                Ok(ty)
            }
            Expr::Keyed(keyed, _, ordered, _) => Ok(Self::keyed_type(*keyed, ordered)),
            Expr::Variant(owner, name, line) => {
                if !self.types.enums.iter().any(|e| e.name == *owner) {
                    Err(Diagnostic::new(*line, format!("unknown type `{owner}`")))
                } else if self.has_variant(owner, name) {
                    self.fieldless(owner, name, *line)?;
                    Ok(Type::Enum(owner.clone()))
                } else {
                    Err(Diagnostic::new(
                        *line,
                        format!("`{owner}` has no variant `{name}`"),
                    ))
                }
            }
            Expr::Not(inner) => {
                self.condition(inner)?;
                Ok(Type::Bool)
            }
            Expr::Binary(op, left, right) => {
                let (ty, ordered) = self.binary(*op, left, right)?;
                let blank = || Box::new(Expr::Bool(false));
                // `binary` orders nothing for `in`: what it gives there is the
                // map or set the key is looked for in.
                if let (Op::In, Some(ordered)) = (*op, &ordered) {
                    let site = Site {
                        width: None,
                        text: String::new(),
                        line: left.line(),
                        call: None,
                        origin: 0,
                    };
                    let operands = vec![
                        *std::mem::replace(right, blank()),
                        *std::mem::replace(left, blank()),
                    ];
                    *expr = Expr::Keyed(Keyed::Has, operands, Box::new(ordered.clone()), site);
                } else if let Some(ordered) = ordered {
                    *expr = Expr::Order(
                        *op,
                        std::mem::replace(left, blank()),
                        std::mem::replace(right, blank()),
                        ordered,
                    );
                }
                Ok(ty)
            }
            Expr::Order(op, left, right, _) => self.binary(*op, left, right).map(|(ty, _)| ty),
            Expr::Rational(name, ..) => Ok(crate::rat::signature(name).1),
            Expr::Call(name, args, site) if crate::rat::BUILT_INS.contains(&name.as_str()) => {
                if self.spec && !self.indexing && matches!(name.as_str(), "ratio" | "format_rat") {
                    return Err(Diagnostic::new(
                        site.line,
                        "a partial operation needs a body or ensures clause",
                    ));
                }
                let (params, ret) = crate::rat::signature(name);
                if args.len() != params.len() {
                    return Err(Diagnostic::new(
                        site.line,
                        format!("{} takes {} arguments", name, params.len()),
                    ));
                }
                for ((label, arg), (param, ty)) in args.iter_mut().zip(params) {
                    if label.as_ref().is_some_and(|l| l != param) {
                        return Err(Diagnostic::new(
                            site.line,
                            format!("expected argument {param}"),
                        ));
                    }
                    self.value(arg, &ty, &format!("{} needs {}", name, ty.name()))?;
                }
                *expr = Expr::Rational(
                    name.clone(),
                    std::mem::take(args).into_iter().map(|(_, v)| v).collect(),
                    site.clone(),
                );
                Ok(ret)
            }
            Expr::Call(name, args, site) if super::keyed::BUILT_IN.contains(&name.as_str()) => {
                let (keyed, ty) = self.keyed_call(name, args, expected, site)?;
                *expr = keyed;
                Ok(ty)
            }
            Expr::Call(name, args, site) => {
                let line = site.line;
                if let Some(Type::Enum(owner)) = expected
                    && self.has_variant(owner, name)
                {
                    *expr = Expr::Construct(
                        owner.clone(),
                        std::mem::take(name),
                        std::mem::take(args),
                        crate::syntax::Site::at(line),
                    );
                    return self.infer(expr, expected);
                }
                if !self.is_function(name)
                    && let Some(owner) = self.types.enums.iter().find(|e| e.variants.contains(name))
                {
                    return Err(Diagnostic::new(
                        line,
                        format!(
                            "the type of `{name}` isn't known here: write `{}.{name}(…)`",
                            owner.name
                        ),
                    ));
                }
                self.specialize(name, args, expected, line)?;
                self.call(name, args, line)
            }
            Expr::Construct(owner, variant, args, site) => {
                self.construct(owner, variant, args, site.line)
            }
            Expr::Record(name, fields, line) => self.record_value(name, fields, *line),
            Expr::Field(value, owner, field, line) => self.field(value, owner, field, *line),
            // A `match` reads its value in each arm's test and fields, so a
            // value that may touch the world is named once, by a `let` no
            // source can write, and read through its name.
            Expr::Match(value, _, line) if self.effectful(value) => {
                let line = *line;
                let name = format!(
                    "match!{}",
                    self.params
                        .iter()
                        .filter(|(n, _)| n.starts_with("match!"))
                        .count()
                );
                let Expr::Match(value, arms, _) = std::mem::replace(expr, Expr::Bool(false)) else {
                    unreachable!("matched above")
                };
                let read = Expr::Name(name.clone(), line);
                *expr = Expr::Let(
                    name,
                    None,
                    value,
                    Box::new(Expr::Match(Box::new(read), arms, line)),
                    line,
                );
                self.infer(expr, expected)
            }
            Expr::Match(value, arms, line) => self.matched(value, arms, expected, *line),
            Expr::Is(..) => Ok(Type::Bool),
            Expr::Quantified(quantifier, name, range, condition, line) => {
                self.quantified(*quantifier, name, range, condition, *line)
            }
            Expr::Build(build) => self.build(build, expected),
            Expr::Length(list, line) => {
                let line = *line;
                let measured = self.length(list, line)?;
                let list = std::mem::replace(list, Box::new(Expr::Bool(false)));
                *expr = match measured {
                    Type::Text => Expr::TextLength(list, line),
                    ty @ (Type::Map(..) | Type::Set(_)) => {
                        let site = Site {
                            width: None,
                            text: String::new(),
                            line,
                            call: None,
                            origin: 0,
                        };
                        Expr::Keyed(Keyed::Size, vec![*list], Box::new(self.ordered(ty)), site)
                    }
                    _ => Expr::Length(list, line),
                };
                Ok(Type::Int(Width::I64))
            }
            Expr::TextLength(text, line) => {
                self.length(text, *line)?;
                Ok(Type::Int(Width::I64))
            }
            Expr::Next(_, line) => Err(Diagnostic::new(
                *line,
                "`next` can only end an init or an event",
            )),
            Expr::Index(list, index, site) => {
                let (element, indexed) = self.index(list, index, site.line)?;
                let taken = |e: &mut Box<Expr>| std::mem::replace(e, Box::new(Expr::Bool(false)));
                match indexed {
                    // A text's code point is the slice of one at the index.
                    Type::Text => {
                        *expr = Expr::Slice(taken(list), taken(index), None, site.clone());
                    }
                    ty @ Type::Map(..) => {
                        let operands = vec![*taken(list), *taken(index)];
                        *expr = Expr::Keyed(
                            Keyed::Get,
                            operands,
                            Box::new(self.ordered(ty)),
                            site.clone(),
                        );
                    }
                    _ => {}
                }
                Ok(element)
            }
            Expr::Slice(text, from, to, site) => {
                self.may_index(site.line)?;
                self.value(text, &Type::Text, "`slice` takes a text first")?;
                for bound in std::iter::once(from).chain(to.as_mut()) {
                    self.value(bound, &Type::Int(Width::I64), "a slice's bounds are `i64`s")?;
                }
                Ok(Type::Text)
            }
            Expr::StartsWith(text, prefix, _) => {
                self.value(text, &Type::Text, "`starts_with` takes a text first")?;
                self.value(prefix, &Type::Text, "`starts_with` takes a text prefix")?;
                Ok(Type::Bool)
            }
            Expr::Fold(fold) => self.fold(fold),
            Expr::If(condition, then, otherwise) => {
                self.condition(condition)?;
                let (a, b) = self.pair(then, otherwise, expected)?;
                if a == b {
                    Ok(a)
                } else {
                    Err(Diagnostic::new(
                        condition.line(),
                        "both branches of `if` need the same type",
                    ))
                }
            }
        }
    }

    /// Whether evaluating `expr` may touch the world: it holds a `fold`, or
    /// a call to a function with effects or that the runtime provides.
    pub(super) fn effectful(&self, expr: &Expr) -> bool {
        let here = match expr {
            Expr::Fold(_) => true,
            Expr::Call(name, ..) => self
                .functions
                .is_some_and(|functions| functions.iter().any(|f| f.name == *name && f.effectful)),
            _ => false,
        };
        here || expr.children().into_iter().any(|c| self.effectful(c))
    }

    pub(super) fn has_variant(&self, owner: &str, name: &str) -> bool {
        self.types
            .enums
            .iter()
            .any(|e| e.name == owner && e.variants.iter().any(|v| v == name))
    }

    pub(super) fn condition(&self, expr: &mut Expr) -> Result<(), Diagnostic> {
        match self.infer(expr, Some(&Type::Bool))? {
            Type::Bool => Ok(()),
            _ => Err(Diagnostic::new(expr.line(), "expected a `Bool` condition")),
        }
    }

    pub(super) fn value(
        &self,
        expr: &mut Expr,
        ty: &Type,
        message: &str,
    ) -> Result<(), Diagnostic> {
        if self.infer(expr, Some(ty))? == *ty {
            Ok(())
        } else {
            Err(Diagnostic::new(expr.line(), message))
        }
    }
}
