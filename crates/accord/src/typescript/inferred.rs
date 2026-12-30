//! Where TypeScript would infer another type than Accord's.
//!
//! What a `match` reads, a `let`, an element or a field of a value written
//! in place has only that value to take its type from, and TypeScript infers
//! two that lose the enum: a variant without fields widens to `string`, and
//! a name bound to some of the variants has only those. So a binding says
//! its type ([`Scope::annotated`]), and a value read where no binding or
//! parameter gives it one is written at its type ([`Scope::at_type`]).
//!
//! A test narrows the place it reads: where `s === "red"` holds, `s` is
//! `"red"`, and TypeScript rejects asking again whether it is `"blue"`, or
//! reading a field of the variant it can't be. Accord allows both, so a
//! [`Scope`] keeps what TypeScript knows of each place ([`Known`]) and such
//! a test reads the place at its declared type.
//!
//! `(value satisfies T as T)` is how a value is written at its type:
//! `satisfies` makes TypeScript check it and the `as` after it can then only
//! widen, so a wrong type is still an error.

use super::expr::{Context, Scope, camel, string};
use super::structured::{Structured, inner};
use crate::syntax::{Arm, Expr, Op, Type, Width};

/// The places tests have narrowed, each with the literals TypeScript still
/// takes it to be. A place that isn't here can be any value of its type.
pub(super) type Known = Vec<(String, Vec<String>)>;

/// What is known where either of `a` and `b` is.
fn either(a: &Known, b: &Known) -> Known {
    let mut out = Known::new();
    for (place, values) in a {
        if let Some((_, others)) = b.iter().find(|(p, _)| p == place) {
            let mut values = values.clone();
            for other in others {
                if !values.contains(other) {
                    values.push(other.clone());
                }
            }
            out.push((place.clone(), values));
        }
    }
    out
}

impl Scope<'_> {
    /// Whether TypeScript can lose `ty` when it infers it: it holds an enum,
    /// or is a list, which an empty literal gives no element type.
    fn loses(&self, ty: &Type) -> bool {
        match ty {
            Type::Enum(_) | Type::List(_) => true,
            other => Structured::of(other, self.program)
                .is_some_and(|s| s.field_types().iter().any(|t| self.loses(t))),
        }
    }

    /// Whether TypeScript already gives `expr` its whole type: a parameter's,
    /// a function's result or a field's, not what a literal shows.
    fn typed(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Variant(..) | Expr::Construct(..) | Expr::Record(..) | Expr::List(..) => false,
            Expr::If(_, then, otherwise) => self.typed(then) && self.typed(otherwise),
            Expr::Match(_, arms, _) => arms.iter().all(|arm| self.typed(&arm.result)),
            Expr::Let(name, ty, _, rest, _) => self
                .binding(name, ty.as_ref())
                .0
                .with(|scope| scope.typed(rest)),
            Expr::Name(..) | Expr::Field(..) => self
                .place(expr)
                .is_none_or(|place| !self.known.iter().any(|(p, _)| *p == place)),
            _ => true,
        }
    }

    /// The type to write for `expr`, of `ty`, where TypeScript would infer
    /// another.
    pub(super) fn missing(&self, expr: &Expr, ty: Option<&Type>) -> Option<String> {
        let ty = ty.filter(|ty| self.loses(ty))?;
        (!self.typed(expr)).then(|| inner(ty, self.program))
    }

    /// `name` as an arrow function's parameter that is given `value`.
    pub(super) fn annotated(&self, name: &str, value: &Expr, ty: Option<&Type>) -> String {
        match self.missing(value, ty) {
            Some(ty) => format!("{name}: {ty}"),
            None => name.to_string(),
        }
    }

    /// The result type an arrow function that gives a list's `body`, of
    /// `ty`, needs, as `: T`.
    pub(super) fn result(&self, body: &Expr, ty: &Type) -> String {
        self.missing(body, Some(ty))
            .map_or(String::new(), |ty| format!(": {ty}"))
    }

    /// `written`, which is `expr`, at its type `ty` where TypeScript would
    /// infer another.
    fn stated(&self, expr: &Expr, ty: Option<&Type>, written: String) -> String {
        match self.missing(expr, ty) {
            Some(ty) => at(&written, &ty),
            None => written,
        }
    }

    /// `expr` where a field or an element of it is read.
    pub(super) fn at_type(&self, expr: &Expr) -> String {
        let written = self.wrapped(expr, None);
        // A field is read where a test shows the value has it.
        if self.place(expr).is_some() {
            return written;
        }
        self.stated(expr, self.ty(expr).as_ref(), written)
    }

    /// What a `const` that holds `value`, of `ty`, is given: a `const` keeps
    /// what its value shows even where it says its type.
    pub(super) fn constant(&self, value: &Expr, ty: Option<&Type>, want: Option<Width>) -> String {
        if self.missing(value, ty).is_none() {
            return self.bare(value, want);
        }
        self.stated(value, ty, self.wrapped(value, want))
    }

    /// What `expr` reads, where a test of it narrows it: a name or a field of
    /// one. In a specification an integer is read through `BigInt`, which
    /// nothing narrows.
    fn place(&self, expr: &Expr) -> Option<String> {
        if self.context == Context::Spec && matches!(self.ty(expr), Some(Type::Int(_))) {
            return None;
        }
        match expr {
            Expr::Name(name, _) if !self.is_index(name) => Some(name.clone()),
            Expr::Field(value, _, field, _) => {
                Some(format!("{}.{}", self.place(value)?, camel(field)))
            }
            _ => None,
        }
    }

    /// Every literal of `ty`, when TypeScript tells its values apart by them.
    fn all(&self, ty: &Type) -> Option<Vec<String>> {
        match ty {
            Type::Bool => Some(vec!["true".into(), "false".into()]),
            Type::Enum(name) => {
                let e = self.program.enums.iter().find(|e| e.name == *name)?;
                Some(e.variants.iter().map(|v| string(&e.text(v))).collect())
            }
            _ => None,
        }
    }

    /// The literals TypeScript takes `expr` to be one of, where it does.
    fn literals(&self, expr: &Expr) -> Option<Vec<String>> {
        match expr {
            Expr::Bool(b) => Some(vec![b.to_string()]),
            Expr::Int(n, _) => Some(vec![n.to_string()]),
            Expr::Neg(value, _) => match &**value {
                Expr::Int(n, _) => Some(vec![format!("-{n}")]),
                _ => None,
            },
            Expr::Text(text, _) => Some(vec![string(text)]),
            Expr::Variant(owner, variant, _) => {
                let e = self.program.enums.iter().find(|e| e.name == *owner)?;
                Some(vec![string(&e.text(variant))])
            }
            Expr::If(_, then, otherwise) => {
                let mut values = self.literals(then)?;
                values.extend(self.literals(otherwise)?);
                Some(values)
            }
            Expr::Match(_, arms, _) => {
                let values: Option<Vec<Vec<String>>> =
                    arms.iter().map(|arm| self.literals(&arm.result)).collect();
                Some(values?.concat())
            }
            Expr::Let(name, ty, _, rest, _) => self
                .binding(name, ty.as_ref())
                .0
                .with(|scope| scope.literals(rest)),
            _ => {
                let place = self.place(expr)?;
                let known = self.known.iter().find(|(p, _)| *p == place);
                known.map(|(_, values)| values.clone())
            }
        }
    }

    /// Whether TypeScript takes `left` and `right` never to be equal, and so
    /// rejects comparing them.
    pub(super) fn disjoint(&self, left: &Expr, right: &Expr) -> bool {
        match (self.literals(left), self.literals(right)) {
            (Some(left), Some(right)) => !left.iter().any(|value| right.contains(value)),
            _ => false,
        }
    }

    /// `written`, which is `expr` or what it is compared with, at the type
    /// the two share.
    pub(super) fn widened(&self, written: &str, left: &Expr, right: &Expr) -> String {
        let ty = self.ty(left).or_else(|| self.ty(right));
        let ty = match (ty, left, right) {
            (Some(Type::Int(_)) | None, ..) if self.context == Context::Spec => {
                self.primitive(left, right, "bigint")
            }
            (Some(ty), ..) => inner(&ty, self.program),
            (None, ..) => {
                let wide = self.width(left).or_else(|| self.width(right)) == Some(Width::I64);
                self.primitive(left, right, if wide { "bigint" } else { "number" })
            }
        };
        at(written, &ty)
    }

    /// The type of two literals, `integer` when they are integers.
    fn primitive(&self, left: &Expr, right: &Expr, integer: &str) -> String {
        let values = self.literals(left).or_else(|| self.literals(right));
        match values.as_deref().and_then(|v| v.first()) {
            Some(value) if value.starts_with('"') => "string",
            Some(value) if value == "true" || value == "false" => "boolean",
            _ => integer,
        }
        .to_string()
    }

    /// Whether a `match` on `value` binds it to a name first: only a name
    /// keeps its narrowing when a callback captures it, and one that a test
    /// has narrowed can't be asked whether it is a variant it lost.
    pub(super) fn rebinds(&self, value: &Expr, arms: &[Arm]) -> bool {
        if !matches!(value, Expr::Name(..)) {
            return true;
        }
        let Some(values) = self.literals(value) else {
            return false;
        };
        let variants = arms.iter().filter_map(|arm| match &arm.test {
            Some(Expr::Is(_, owner, variant)) => {
                self.literals(&Expr::Variant(owner.clone(), variant.clone(), 0))
            }
            _ => None,
        });
        variants.flatten().any(|variant| !values.contains(&variant))
    }

    /// Runs `f` with the scope where `condition` is known to be `holds`.
    pub(super) fn assuming<T>(
        &self,
        condition: &Expr,
        holds: bool,
        f: impl FnOnce(&Scope) -> T,
    ) -> T {
        let (yes, no) = self.outcomes(condition);
        f(&Scope {
            known: if holds { &yes } else { &no },
            ..*self
        })
    }

    /// What is known where `condition` holds, and where it doesn't.
    pub(super) fn outcomes(&self, condition: &Expr) -> (Known, Known) {
        match condition {
            Expr::Not(inner) => {
                let (yes, no) = self.outcomes(inner);
                (no, yes)
            }
            Expr::Binary(op @ (Op::And | Op::Or | Op::Implies), left, right) => {
                let (mut yes, mut no) = self.outcomes(left);
                if *op == Op::Implies {
                    std::mem::swap(&mut yes, &mut no);
                }
                // The right operand is read only where the left one leaves
                // the answer open.
                let open = if *op == Op::And { &yes } else { &no };
                let (right_yes, right_no) = Scope {
                    known: open,
                    ..*self
                }
                .outcomes(right);
                if *op == Op::And {
                    (right_yes, either(&no, &right_no))
                } else {
                    (either(&yes, &right_yes), right_no)
                }
            }
            Expr::Binary(op @ (Op::Eq | Op::Ne), left, right) if self.by_identity(left, right) => {
                let (yes, no) = self.compared(left, right);
                if *op == Op::Eq { (yes, no) } else { (no, yes) }
            }
            Expr::Is(value, owner, variant) => {
                self.compared(value, &Expr::Variant(owner.clone(), variant.clone(), 0))
            }
            Expr::Name(..) | Expr::Field(..) => self.compared(condition, &Expr::Bool(true)),
            _ => (self.known.to_vec(), self.known.to_vec()),
        }
    }

    /// What is known where `left` and `right` are equal, and where they
    /// aren't.
    fn compared(&self, left: &Expr, right: &Expr) -> (Known, Known) {
        let (mut yes, mut no) = (self.known.to_vec(), self.known.to_vec());
        for (one, other) in [(left, right), (right, left)] {
            let (Some(place), Some(values)) = (self.place(one), self.literals(other)) else {
                continue;
            };
            let before = self.literals(one).or_else(|| self.all(&self.ty(one)?));
            let kept = |keep: &dyn Fn(&String) -> bool| -> Option<Vec<String>> {
                let before = before.as_ref()?;
                Some(before.iter().filter(|v| keep(v)).cloned().collect())
            };
            let equal = kept(&|v| values.contains(v)).unwrap_or_else(|| values.clone());
            learn(&mut yes, &place, equal);
            // A value that isn't one of several can still be each of them.
            if let ([value], Some(rest)) = (&values[..], kept(&|v| !values.contains(v))) {
                debug_assert!(!rest.contains(value));
                learn(&mut no, &place, rest);
            }
        }
        (yes, no)
    }
}

/// Records that `place` is one of `values`.
fn learn(known: &mut Known, place: &str, values: Vec<String>) {
    known.retain(|(p, _)| p != place);
    known.push((place.to_string(), values));
}

/// `written` at the type `ty`, which TypeScript checks it has.
fn at(written: &str, ty: &str) -> String {
    format!("({written} satisfies {ty} as {ty})")
}
