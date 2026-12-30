//! Accord expressions as TypeScript expressions.
//!
//! In code that runs, `i32` is a `number` and `i64` a `bigint`; the proofs
//! that no operation overflows make `number` arithmetic exact for `i32`. In a
//! specification every integer is a `bigint`, since specification arithmetic
//! is mathematical, except one that is a value or part of one: a name, a
//! field or an element holds its integer as code does ([`Scope::held`]), so
//! what a `requires` builds is compared with what the caller gave.

use crate::syntax::{
    Arith, Body, Expr, Form, Function, Op, Owner, Program, Quantifier, Type, Width, quoted,
};

use super::inferred::Known;
use super::names::{body, checked, local};
use super::structured::{inner, less};

/// Where an expression is evaluated.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Context {
    /// The body: fixed-width integers.
    Code,
    /// A `requires`, checked at the boundary: mathematical integers.
    Spec,
}

/// What an expression's names mean.
pub(super) struct Scope<'a> {
    pub params: &'a [(String, Type)],
    pub context: Context,
    /// The functions a call may name.
    pub functions: &'a [Function],
    /// The program: the enums a variant may belong to and the records a
    /// value may be.
    pub program: &'a Program,
    /// The parameters a check copied, each read as its [`checked`] copy.
    pub renamed: &'a [String],
    /// The indices quantifiers range over here, each a `number`.
    pub indices: &'a [String],
    /// What the tests around an expression tell TypeScript.
    pub known: &'a Known,
}

/// The runtime functions that open a file or a database.
const OPENERS: [&str; 2] = ["open_file", "open_database"];

/// The files and databases the running call of a function that may open them
/// owns, a runtime `Files$`: [`owned`] makes it, and each `openFile$` and
/// `openDatabase$` is given it.
pub(super) const FILES: &str = "files$";

/// `statements`, the body of `function`'s core, indented two spaces: when
/// the function may open files, in a `try` that makes [`FILES`] first and
/// closes those still open however the body ends.
pub(super) fn owned(function: &Function, statements: &str) -> String {
    if !crate::check::owns_files(function) {
        return statements.to_string();
    }
    let indented: String = statements
        .lines()
        .map(|line| {
            if line.is_empty() {
                "\n".to_string()
            } else {
                format!("  {line}\n")
            }
        })
        .collect();
    format!(
        "  const {FILES} = new Files$();\n  try {{\n{indented}  }} finally {{\n    await {FILES}.close();\n  }}\n"
    )
}

/// Whether `function` waits on the world, so its TypeScript is `async`: it
/// declares effects, or the runtime provides it (a runtime function, or a
/// `fold`'s traversal). By the effect rule, every function that calls one
/// declares effects too.
pub(crate) fn suspends(function: &Function) -> bool {
    !function.effects.is_empty()
        || (function.is_runtime() && !matches!(function.name.as_str(), "sha256" | "utf8"))
}

/// `snake_case` as the `camelCase` a caller sees: an exported function, a
/// field, or what the runtime exports, before its `$`. Two names can become
/// one, so a module's own variables and bodies are named by
/// [`super::names`]. Each run of characters beyond ASCII is one `$`.
pub(super) fn camel(name: &str) -> String {
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        let mut out = String::new();
        for c in name.chars() {
            if c.is_ascii_alphanumeric() || c == '_' {
                out.push(c);
            } else if !out.ends_with('$') {
                out.push('$');
            }
        }
        return out.trim_end_matches('$').to_string();
    }
    let mut out = String::new();
    for (index, part) in name.split('_').enumerate() {
        let mut chars = part.chars();
        match chars.next() {
            Some(first) if index > 0 => {
                out.extend(first.to_uppercase());
                out.push_str(chars.as_str());
            }
            _ => out.push_str(part),
        }
    }
    out
}

/// A text as a TypeScript string literal. Each of Accord's escapes means
/// the same in TypeScript, so it is the text's Accord literal: a control
/// character, or one that changes the direction text is shown in, is
/// written as an escape, never raw.
pub(super) fn string(text: &str) -> String {
    quoted(text)
}

impl Scope<'_> {
    pub(super) fn param(&self, name: &str) -> Option<&Type> {
        self.params
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, ty)| ty)
    }

    /// The variable that holds the parameter or bound name `name`.
    fn name(&self, name: &str) -> String {
        if self.renamed.iter().any(|n| n == name) {
            checked(name)
        } else {
            local(name)
        }
    }

    /// The field `field` of `value`, as the value holds it.
    fn read(&self, value: &Expr, field: &str) -> String {
        format!("{}.{}", self.at_type(value), camel(field))
    }

    /// `expr` where a value holds it: an element, a field, a key or what a
    /// name is bound to. `width` is its width where it is an integer.
    pub(super) fn part(&self, expr: &Expr, width: Option<Width>) -> String {
        match width {
            Some(width) => self.held(expr, width),
            None => self.bare(expr, None),
        }
    }

    /// The integer `expr` as a value holds one of `width`: a `number` when
    /// it is narrow, even in a specification. An integer there may be past
    /// its type, and past what a `number` holds exactly, so one that isn't
    /// written or read as a `number` already goes through `value$held`.
    pub(super) fn held(&self, expr: &Expr, width: Width) -> String {
        const EXACT: i128 = 9_007_199_254_740_991;
        if self.context == Context::Code || width == Width::I64 {
            return self.bare(expr, Some(width));
        }
        let exact = |n: &i128| (1..=EXACT).contains(n);
        match expr {
            Expr::Int(n, _) if *n == 0 || exact(n) => n.to_string(),
            Expr::Neg(inner, _) if matches!(&**inner, Expr::Int(n, _) if exact(n)) => {
                self.code().bare(expr, Some(width))
            }
            Expr::Name(name, _) if !self.is_index(name) => self.name(name),
            Expr::Field(value, _, field, _) => self.read(value, field),
            _ => format!("value$held({})", self.bare(expr, Some(width))),
        }
    }

    /// This scope in code, where a narrow integer is a `number`.
    fn code(&self) -> Scope<'_> {
        Scope {
            context: Context::Code,
            ..*self
        }
    }

    /// Whether evaluating `expr` waits on the world: it calls a function
    /// that does.
    pub(super) fn suspending(&self, expr: &Expr) -> bool {
        let mut pending = vec![expr];
        while let Some(e) = pending.pop() {
            if let Expr::Call(name, ..) = e
                && self.callee(name).is_some_and(suspends)
            {
                return true;
            }
            pending.extend(e.children());
        }
        false
    }

    fn callee(&self, name: &str) -> Option<&Function> {
        self.functions.iter().find(|f| f.name == name)
    }

    /// The type of a field of a value that `owner` says it belongs to.
    fn field_type(&self, owner: Option<&Owner>, field: &str) -> Option<&Type> {
        let fields = match owner? {
            Owner::Record(name) => {
                &self
                    .program
                    .records
                    .iter()
                    .find(|r| r.name == *name)?
                    .fields
            }
            Owner::Variant(e, variant) => self
                .program
                .enums
                .iter()
                .find(|x| x.name == *e)?
                .fields_of(variant),
        };
        fields.iter().find(|(f, _)| f == field).map(|(_, t)| t)
    }

    /// The type of `expr`, where the writer needs it: to compare or test
    /// a record or a variant, or to read a list.
    pub(super) fn ty(&self, expr: &Expr) -> Option<Type> {
        match expr {
            Expr::Rational(name, ..) => Some(crate::rat::signature(name).1),
            Expr::Arith(.., site) | Expr::Neg(_, site) if site.width.is_none() => Some(Type::Rat),
            Expr::Name(name, _) => self.param(name).cloned(),
            Expr::Field(_, owner, field, _) => self.field_type(owner.as_ref(), field).cloned(),
            Expr::Index(list, ..) => match self.ty(list)? {
                Type::List(element) => Some(*element),
                Type::Bytes => Some(Type::Int(Width::U8)),
                _ => None,
            },
            Expr::Call(name, ..) => self.callee(name).map(|f| f.ret.clone()),
            Expr::Construct(owner, ..) | Expr::Variant(owner, ..) => {
                Some(Type::Enum(owner.clone()))
            }
            Expr::Record(name, ..) => Some(Type::Record(name.clone())),
            Expr::List(_, Some(Type::Int(Width::U8)), _) => Some(Type::Bytes),
            Expr::List(_, Some(element), _) => Some(Type::List(Box::new(element.clone()))),
            Expr::If(_, then, otherwise) => self.ty(then).or_else(|| self.ty(otherwise)),
            Expr::Let(name, ty, _, rest, _) => self
                .binding(name, ty.as_ref())
                .0
                .with(|scope| scope.ty(rest)),
            Expr::Match(_, arms, _) => arms.iter().find_map(|arm| self.ty(&arm.result)),
            Expr::Build(build) => build.built(),
            Expr::Keyed(op, _, ordered, _) => Scope::keyed_type(*op, ordered),
            _ => None,
        }
    }

    /// Whether `ty` is a record, a variant with fields, a map or a set, or a
    /// list of one or of lists: what `value$equal` compares by contents.
    fn structured(&self, ty: &Type) -> bool {
        match ty {
            Type::List(element) => {
                matches!(**element, Type::List(_) | Type::Bytes) || self.structured(element)
            }
            Type::Rat | Type::Record(_) | Type::Map(..) | Type::Set(_) => true,
            Type::Enum(name) => self
                .program
                .enums
                .iter()
                .any(|e| e.name == *name && e.has_fields()),
            _ => false,
        }
    }

    /// The integer width of `expr`, where it has one of its own.
    pub(super) fn width(&self, expr: &Expr) -> Option<Width> {
        match expr {
            Expr::Call(name, ..) => match self.callee(name).map(|f| &f.ret) {
                Some(Type::Int(width)) => Some(*width),
                _ => None,
            },
            Expr::Name(name, _) => match self.param(name) {
                Some(Type::Int(width)) => Some(*width),
                _ => None,
            },
            Expr::Arith(.., site) | Expr::Neg(_, site) => site.width,
            Expr::Field(_, owner, field, _) => match self.field_type(owner.as_ref(), field) {
                Some(Type::Int(width)) => Some(*width),
                _ => None,
            },
            Expr::Match(_, arms, _) => arms.iter().find_map(|arm| self.width(&arm.result)),
            Expr::Length(..) | Expr::TextLength(..) | Expr::Quantified(Quantifier::Count, ..) => {
                Some(Width::I64)
            }
            Expr::Build(build) if build.form == Form::Sum => build.site.width,
            Expr::Keyed(op, _, ordered, _) => match Scope::keyed_type(*op, ordered) {
                Some(Type::Int(width)) => Some(width),
                _ => None,
            },
            Expr::If(_, then, otherwise) => self.width(then).or_else(|| self.width(otherwise)),
            Expr::Let(name, ty, _, rest, _) => self
                .binding(name, ty.as_ref())
                .0
                .with(|scope| scope.width(rest)),
            _ => None,
        }
    }

    /// Whether `expr` is a list or `Bytes`, which compare element by element.
    fn is_list(&self, expr: &Expr) -> bool {
        matches!(expr, Expr::List(..)) || matches!(self.ty(expr), Some(Type::List(_) | Type::Bytes))
    }

    /// The parameters in scope after `let name`, whose value has type `ty`,
    /// and the integer width that value is written in.
    pub(super) fn binding(&self, name: &str, ty: Option<&Type>) -> (Bound<'_>, Option<Width>) {
        let mut params = self.params.to_vec();
        params.extend(ty.map(|ty| (name.to_string(), ty.clone())));
        let width = match ty {
            Some(Type::Int(width)) => Some(*width),
            _ => None,
        };
        (
            Bound {
                scope: self,
                params,
            },
            width,
        )
    }

    /// `expr`, parenthesized when it is an operator applied to operands.
    pub(super) fn wrapped(&self, expr: &Expr, want: Option<Width>) -> String {
        let operator = match expr {
            Expr::Binary(op, ..) => *op != Op::In,
            Expr::Order(..)
            | Expr::Arith(..)
            | Expr::Concat(..)
            | Expr::If(..)
            | Expr::Match(..)
            | Expr::Is(..) => true,
            _ => false,
        };
        let bare = self.bare(expr, want);
        if operator { format!("({bare})") } else { bare }
    }

    /// `expr` with no parentheses around it; integer literals take the
    /// representation of `want`.
    pub(super) fn bare(&self, expr: &Expr, want: Option<Width>) -> String {
        match expr {
            Expr::Fold(_) => unreachable!("`check` turns every `fold` into a call"),
            Expr::Keyed(op, operands, ordered, _) => self.keyed(*op, operands, ordered),
            Expr::Bool(b) => b.to_string(),
            Expr::Int(n, _) => match (self.context, want) {
                (Context::Spec, _) | (Context::Code, Some(Width::I64)) => format!("{n}n"),
                (Context::Code, _) => n.to_string(),
            },
            Expr::Text(text, _) => string(text),
            // A list of `u8`s is `Bytes`, and its bytes are numbers. In a
            // specification one may be past a byte, which a `Uint8Array`
            // would wrap.
            Expr::List(items, Some(Type::Int(Width::U8)), _) => {
                let bytes = self.context == Context::Code
                    || items
                        .iter()
                        .all(|i| matches!(i, Expr::Int(n, _) if (0..=255).contains(n)));
                let items: Vec<String> = items.iter().map(|i| self.held(i, Width::U8)).collect();
                let items = format!("[{}]", items.join(", "));
                if bytes {
                    format!("new Uint8Array({items})")
                } else {
                    format!("bytes$held({items})")
                }
            }
            Expr::List(items, element, _) => {
                let width = match element {
                    Some(Type::Int(width)) => Some(*width),
                    _ => None,
                };
                let items: Vec<String> = items.iter().map(|i| self.part(i, width)).collect();
                format!("[{}]", items.join(", "))
            }
            Expr::Name(name, _) if self.is_index(name) => format!("BigInt({})", local(name)),
            Expr::Name(name, _) => match (self.context, self.param(name)) {
                (Context::Spec, Some(Type::Int(_))) => format!("BigInt({})", self.name(name)),
                _ => self.name(name),
            },
            Expr::Variant(owner, variant, _) => {
                let e = self.program.enums.iter().find(|e| e.name == *owner);
                string(&e.expect("`check` resolves every variant").text(variant))
            }
            Expr::Not(inner) => format!("!{}", self.wrapped(inner, None)),
            Expr::Rational(name, args, _) => {
                let helper = match name.as_str() {
                    "rat" | "ratio" => "rat$",
                    "parse_rat" => "parseRat$",
                    "format_rat" => "formatRat$",
                    _ => unreachable!(),
                };
                let values = args
                    .iter()
                    .zip(crate::rat::signature(name).0)
                    .map(|(arg, (_, ty))| {
                        self.bare(arg, if let Type::Int(w) = ty { Some(w) } else { None })
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{helper}({values})")
            }
            Expr::Neg(inner, site) if site.width.is_none() => {
                format!("ratNeg$({})", self.bare(inner, None))
            }
            Expr::Arith(op, l, r, site) if site.width.is_none() => {
                format!("rat{op:?}$({}, {})", self.bare(l, None), self.bare(r, None))
            }
            Expr::Neg(inner, site) => {
                let value = self.wrapped(inner, site.width);
                if value.starts_with('-') {
                    format!("-({value})")
                } else {
                    format!("-{value}")
                }
            }
            Expr::Arith(arith, left, right, site) => {
                let symbol = match arith {
                    Arith::Add => "+",
                    Arith::Sub => "-",
                    Arith::Mul => "*",
                    Arith::Div => unreachable!(),
                };
                let (l, r) = (
                    self.wrapped(left, site.width),
                    self.wrapped(right, site.width),
                );
                format!("{l} {symbol} {r}")
            }
            Expr::If(condition, then, otherwise) => {
                // Widen a statically-constant boolean condition so TypeScript
                // doesn't mark the untaken branch unreachable and disable union
                // narrowing inside `match` expressions there.
                let cond = if is_const_bool(condition) {
                    format!("({} as boolean)", self.wrapped(condition, None))
                } else {
                    self.wrapped(condition, None)
                };
                format!(
                    "{cond} ? {} : {}",
                    self.assuming(condition, true, |scope| scope.wrapped(then, want)),
                    self.assuming(condition, false, |scope| scope.wrapped(otherwise, want))
                )
            }
            Expr::Let(name, ty, value, rest, _) => {
                let (inner, value_want) = self.binding(name, ty.as_ref());
                let body = arrow_body(inner.with(|scope| scope.bare(rest, want)));
                let suspending = inner.with(|scope| scope.suspending(rest));
                let ret = inner.with(|scope| arrow_return(scope, rest, suspending));
                let name = self.annotated(&local(name), value, ty.as_ref());
                let value = self.part(value, value_want);
                if suspending {
                    format!("(await (async ({name}){ret} => {body})({value}))")
                } else {
                    format!("(({name}){ret} => {body})({value})")
                }
            }
            Expr::Binary(op, left, right) => self.binary(*op, left, right),
            Expr::Call(name, args, _) => {
                let params = self.callee(name).map_or(&[][..], |f| &f.params);
                let args: Vec<String> = args
                    .iter()
                    .enumerate()
                    .map(|(index, (_, arg))| {
                        let want = match params.get(index) {
                            Some((_, Type::Int(width))) => Some(*width),
                            _ => None,
                        };
                        self.bare(arg, want)
                    })
                    .collect();
                let mut args = args;
                // The call that opens a file or a database owns it, and closes
                // it when it returns.
                if OPENERS.contains(&name.as_str())
                    && self.callee(name).is_some_and(Function::is_runtime)
                {
                    args.push(FILES.to_string());
                }
                // What the runtime provides is imported under its own name.
                let function = match self.callee(name).map(|f| &f.body) {
                    Some(Body::Runtime) => format!("{}$", camel(name)),
                    _ => body(name),
                };
                let call = format!("{function}({})", args.join(", "));
                if self.callee(name).is_some_and(suspends) {
                    format!("(await {call})")
                } else {
                    call
                }
            }
            Expr::Quantified(quantifier, name, range, condition, _) => {
                self.quantified(*quantifier, name, range, condition)
            }
            Expr::Build(build) => self.build(build),
            Expr::Length(list, _) => self.length(list),
            Expr::TextLength(text, _) => format!("text$length({})", self.bare(text, None)),
            Expr::Slice(text, from, to, _) => {
                let bound = |b: &Expr| self.bare(b, Some(Width::I64));
                match to {
                    Some(to) => format!(
                        "text$slice({}, {}, {})",
                        self.bare(text, None),
                        bound(from),
                        bound(to)
                    ),
                    None => format!("text$slice({}, {})", self.bare(text, None), bound(from)),
                }
            }
            // A text holds no lone surrogate, so one begins another in code
            // points exactly when it does in UTF-16 units.
            Expr::StartsWith(text, prefix, _) => format!(
                "{}.startsWith({})",
                self.wrapped(text, None),
                self.bare(prefix, None)
            ),
            Expr::Concat(left, right, _) => {
                format!(
                    "{} + {}",
                    self.wrapped(left, None),
                    self.wrapped(right, None)
                )
            }
            Expr::Decimal(value, _) => format!("String({})", self.bare(value, self.width(value))),
            // Two equal maps or sets hold the same keys in the same order,
            // so their arrays are equal by contents.
            Expr::Order(op @ (Op::Eq | Op::Ne), left, right, _) => {
                let equal = format!(
                    "value$equal({}, {})",
                    self.bare(left, None),
                    self.bare(right, None)
                );
                if *op == Op::Eq {
                    equal
                } else {
                    format!("!{equal}")
                }
            }
            Expr::Order(op, left, right, ordered) => {
                let ty = &ordered.ty;
                if self.suspending(left) || self.suspending(right) {
                    let written = inner(ty, self.program);
                    let (l, r) = (self.bare(left, None), self.bare(right, None));
                    return in_turn(&ordering(*op, ty, "l$", "r$"), Some(&written), &l, &r);
                }
                let operand = |e: &Expr| match ty {
                    Type::Bool => self.wrapped(e, None),
                    _ => self.bare(e, None),
                };
                ordering(*op, ty, &operand(left), &operand(right))
            }
            Expr::Index(list, index, _) => self.index(list, index),
            Expr::Next(..) => {
                unreachable!("a `next` is written by a machine's body, never as a value")
            }
            Expr::Construct(owner, variant, args, _) => {
                let e = self.program.enums.iter().find(|e| e.name == *owner);
                let e = e.expect("`check` resolves every variant");
                let fields: Vec<(String, Expr)> = args
                    .iter()
                    .map(|(label, value)| (label.clone().unwrap_or_default(), value.clone()))
                    .collect();
                let owner = Owner::Variant(owner.clone(), variant.clone());
                let tag = format!("$kind: {} as const, ", string(&e.text(variant)));
                self.object(&tag, &fields, &owner)
            }
            Expr::Record(name, fields, _) => self.object("", fields, &Owner::Record(name.clone())),
            Expr::Field(value, owner, field, _) => {
                let read = self.read(value, field);
                match (self.context, self.field_type(owner.as_ref(), field)) {
                    (Context::Spec, Some(Type::Int(Width::U8 | Width::I32))) => {
                        format!("BigInt({read})")
                    }
                    _ => read,
                }
            }
            Expr::Is(value, owner, variant) => self.is(value, owner, variant),
            // Bind the scrutinee once. A field loses its narrowing inside
            // a callback, such as the body of a list comprehension.
            Expr::Match(value, arms, line) if self.rebinds(value, arms) => {
                let name = format!("match${}$", self.params.len());
                let bound = Expr::Name(name.clone(), *line);
                let mut arms = arms.clone();
                for arm in &mut arms {
                    arm.test.iter_mut().for_each(|t| replace(t, value, &bound));
                    replace(&mut arm.result, value, &bound);
                }
                let mut params = self.params.to_vec();
                let ty = self.ty(value);
                let param = self.annotated(&name, value, ty.as_ref());
                params.extend(ty.map(|ty| (name, ty)));
                let inner = Scope {
                    params: &params,
                    ..*self
                };
                let matched = Expr::Match(Box::new(bound), arms, *line);
                let body = arrow_body(inner.bare(&matched, want));
                let suspending = inner.suspending(&matched);
                let ret = arrow_return(&inner, &matched, suspending);
                if suspending {
                    format!(
                        "(await (async ({param}){ret} => {body})({}))",
                        self.bare(value, None)
                    )
                } else {
                    format!("(({param}){ret} => {body})({})", self.bare(value, None))
                }
            }
            // The arms' tests cover every variant, so the last arm needs none.
            Expr::Match(_, arms, _) => {
                let Some((last, earlier)) = arms.split_last() else {
                    return String::new();
                };
                let mut known = self.known.to_vec();
                let mut tested = Vec::new();
                for arm in earlier {
                    let scope = Scope {
                        known: &known,
                        ..*self
                    };
                    let test = arm.test.as_ref();
                    let written = test.map_or("true".to_string(), |t| scope.wrapped(t, None));
                    let (yes, no) =
                        test.map_or_else(|| (known.clone(), known.clone()), |t| scope.outcomes(t));
                    let inside = Scope {
                        known: &yes,
                        ..*self
                    };
                    tested.push((written, inside.wrapped(&arm.result, want)));
                    known = no;
                }
                let rest = Scope {
                    known: &known,
                    ..*self
                };
                let mut out = rest.wrapped(&last.result, want);
                for (index, (test, result)) in tested.iter().rev().enumerate() {
                    let rest = if index == 0 { out } else { format!("({out})") };
                    out = format!("{test} ? {result} : {rest}");
                }
                out
            }
        }
    }

    /// An object literal of `fields`, after `prefix`, each value in the
    /// field's type.
    fn object(&self, prefix: &str, fields: &[(String, Expr)], owner: &Owner) -> String {
        let parts: Vec<String> = fields
            .iter()
            .map(|(field, value)| {
                let want = match self.field_type(Some(owner), field) {
                    Some(Type::Int(width)) => Some(*width),
                    _ => None,
                };
                let literal = if matches!(value, Expr::Variant(..)) {
                    " as const"
                } else {
                    ""
                };
                format!("{}: {}{literal}", camel(field), self.part(value, want))
            })
            .collect();
        format!("{{ {prefix}{} }}", parts.join(", "))
    }

    /// Whether `value` is the variant: its string, or an object whose
    /// `$kind` is its value.
    fn is(&self, value: &Expr, owner: &str, variant: &str) -> String {
        let e = self.program.enums.iter().find(|e| e.name == owner);
        let e = e.expect("`check` resolves every variant");
        let text = string(&e.text(variant));
        let v = self.wrapped(value, None);
        if e.fields_of(variant).is_empty() {
            format!("{v} === {text}")
        } else if e.fields.iter().any(Vec::is_empty) {
            format!("typeof {v} === \"object\" && {v}.$kind === {text}")
        } else {
            format!("{v}.$kind === {text}")
        }
    }

    /// Whether `left == right` is written as a `===`, which narrows what it
    /// compares, and not as a comparison of contents.
    pub(super) fn by_identity(&self, left: &Expr, right: &Expr) -> bool {
        [left, right]
            .iter()
            .all(|e| !self.is_list(e) && !self.ty(e).is_some_and(|t| self.structured(&t)))
    }

    fn binary(&self, op: Op, left: &Expr, right: &Expr) -> String {
        let structured = |e: &Expr| self.ty(e).is_some_and(|t| self.structured(&t));
        if op == Op::In {
            let element = match self.ty(right) {
                Some(Type::Bytes) => Some(Type::Int(Width::U8)),
                Some(Type::List(element)) => Some(*element),
                _ => self.ty(left),
            };
            let width = match element {
                Some(Type::Int(width)) => Some(width),
                _ => None,
            };
            let item = self.part(left, width);
            let by_contents = element.is_some_and(|ty| {
                matches!(ty, Type::List(_) | Type::Bytes) || self.structured(&ty)
            });
            let within = |list: &str, item: &str| {
                if by_contents {
                    format!("{list}.some((list$item) => value$equal(list$item, {item}))")
                } else {
                    format!("{list}.includes({item})")
                }
            };
            // The value is evaluated first, as it is written first; the
            // order shows only where the value waits on the world.
            return if self.suspending(left) {
                let list = self.bare(right, None);
                in_turn(&within("r$", "l$"), None, &item, &list)
            } else {
                within(&self.wrapped(right, None), &item)
            };
        }
        // Comparing in place reads each list more than once, which one that
        // waits on the world can't be.
        let once = (self.is_list(left) || self.is_list(right))
            && (self.suspending(left) || self.suspending(right));
        if matches!(op, Op::Eq | Op::Ne) && (structured(left) || structured(right) || once) {
            let equal = format!(
                "value$equal({}, {})",
                self.bare(left, None),
                self.bare(right, None)
            );
            return if op == Op::Eq {
                equal
            } else {
                format!("!{equal}")
            };
        }
        if matches!(op, Op::Eq | Op::Ne) && (self.is_list(left) || self.is_list(right)) {
            let (a, b) = (self.wrapped(left, None), self.wrapped(right, None));
            let equal = format!(
                "{a}.length === {b}.length && {a}.every((list$item, list$index) => list$item === {b}[list$index])"
            );
            return if op == Op::Eq {
                equal
            } else {
                format!("!({equal})")
            };
        }
        // Accord evaluates both operands of a connective, and `&&` and `||`
        // skip the second: where one waits on the world, both are evaluated,
        // in order, before they are combined.
        if matches!(op, Op::And | Op::Or | Op::Implies)
            && (self.suspending(left) || self.suspending(right))
        {
            let combined = match op {
                Op::And => "l$ && r$",
                Op::Or => "l$ || r$",
                _ => "!l$ || r$",
            };
            let (l, r) = (self.bare(left, None), self.bare(right, None));
            return in_turn(combined, Some("boolean"), &l, &r);
        }
        let width = self.width(left).or_else(|| self.width(right));
        let mut l = self.wrapped(left, width);
        let r = match op {
            // The right operand is read only where the left one leaves the
            // answer open.
            Op::And | Op::Implies => self.assuming(left, true, |scope| scope.wrapped(right, width)),
            Op::Or => self.assuming(left, false, |scope| scope.wrapped(right, width)),
            _ => self.wrapped(right, width),
        };
        if matches!(op, Op::Eq | Op::Ne) && self.disjoint(left, right) {
            l = self.widened(&l, left, right);
        }
        let symbol = match op {
            Op::And => "&&",
            Op::Or => "||",
            Op::Implies => return format!("!{l} || {r}"),
            Op::Eq => "===",
            Op::Ne => "!==",
            Op::Lt => "<",
            Op::Le => "<=",
            Op::Gt => ">",
            Op::Ge => ">=",
            Op::In => unreachable!("handled above"),
        };
        format!("{l} {symbol} {r}")
    }
}

/// `combined`, which reads `l$` and `r$`, given `left` and `right`, each
/// evaluated once and in that order: where one waits on the world, neither
/// may be skipped, repeated or swapped. `ty` is the operands' type, where
/// what they are written as doesn't say it.
fn in_turn(combined: &str, ty: Option<&str>, left: &str, right: &str) -> String {
    let ty = ty.map_or(String::new(), |ty| format!(": {ty}"));
    format!("((l${ty}, r${ty}) => {combined})({left}, {right})")
}

/// `a op b` in the built-in order on `ty`. The order is total, so `a <= b`
/// is `b < a` not holding. This reads `b` before `a` for `<=` and `>`, and
/// for a `Bool`, whose `false` comes first, `b` only where `a` doesn't
/// decide, so operands with effects go through [`in_turn`].
fn ordering(op: Op, ty: &Type, a: &str, b: &str) -> String {
    match (op, ty) {
        (Op::Le, Type::Bool) => format!("!{a} || {b}"),
        (Op::Gt, Type::Bool) => format!("{a} && !{b}"),
        (Op::Ge, Type::Bool) => format!("{a} || !{b}"),
        (Op::Lt, _) => less(ty, a, b),
        (Op::Le, _) => format!("!{}", less(ty, b, a)),
        (Op::Gt, _) => less(ty, b, a),
        (Op::Ge, _) => format!("!{}", less(ty, a, b)),
        _ => unreachable!("`check` writes only orderings as an `Order`"),
    }
}

/// `body` as an arrow function's body: an object literal in parentheses,
/// since a body that opens with `{` is a block.
fn arrow_body(body: String) -> String {
    if body.starts_with('{') {
        format!("({body})")
    } else {
        body
    }
}

/// `expr` with every occurrence of `target` replaced by `with`.
pub(super) fn replace(expr: &mut Expr, target: &Expr, with: &Expr) {
    if expr == target {
        *expr = with.clone();
        return;
    }
    for child in expr.children_mut() {
        replace(child, target, with);
    }
}

/// Whether TypeScript can statically narrow `expr` to literal `true` or `false`,
/// which would mark the untaken branch of `?:` unreachable and disable narrowing.
fn is_const_bool(expr: &Expr) -> bool {
    match expr {
        Expr::Bool(_) => true,
        Expr::Not(inner) => is_const_bool(inner),
        Expr::Binary(Op::And | Op::Or, l, r) => is_const_bool(l) || is_const_bool(r),
        _ => false,
    }
}

/// Return-type annotation for an IIFE arrow (`let` or rebinding `match`)
/// whose body can yield a bare enum variant literal that TypeScript would
/// otherwise widen to `string`.
fn arrow_return(scope: &Scope, expr: &Expr, suspending: bool) -> String {
    if !has_bare_variant(expr) {
        return String::new();
    }
    scope
        .ty(expr)
        .and_then(|ty| scope.missing(expr, Some(&ty)))
        .map_or(String::new(), |ty| {
            if suspending {
                format!(": Promise<{ty}>")
            } else {
                format!(": {ty}")
            }
        })
}

/// Whether `expr` can evaluate to a bare enum variant literal (a string
/// literal that TypeScript widens to `string` unless its arrow function is
/// return-typed).
fn has_bare_variant(expr: &Expr) -> bool {
    match expr {
        Expr::Variant(..) => true,
        Expr::If(_, then, otherwise) => has_bare_variant(then) || has_bare_variant(otherwise),
        Expr::Match(_, arms, _) => arms.iter().any(|arm| has_bare_variant(&arm.result)),
        Expr::Let(_, _, _, rest, _) => has_bare_variant(rest),
        _ => false,
    }
}

/// A scope with one more name: a `let`'s.
pub(super) struct Bound<'a> {
    scope: &'a Scope<'a>,
    params: Vec<(String, Type)>,
}

impl Bound<'_> {
    /// Runs `f` with the scope that holds the name.
    pub(super) fn with<T>(&self, f: impl FnOnce(&Scope) -> T) -> T {
        f(&Scope {
            params: &self.params,
            ..*self.scope
        })
    }
}

#[cfg(test)]
mod tests {
    use super::camel;

    #[test]
    fn names_follow_typescript_conventions() {
        assert_eq!(camel("timed_out"), "timedOut");
        assert_eq!(camel("proof_outcome"), "proofOutcome");
        assert_eq!(camel("n"), "n");
    }
}
