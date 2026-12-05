//! A program's functions as LLVM IR: `Bool`, `u8`, `i32`, `i64`, enums,
//! records, `if`, `let`, `match`, decision tables and calls.
//!
//! A record or an enum whose variants carry fields is a plain value, an
//! LLVM struct passed and returned by value, with no allocation: no type
//! contains itself, so each has a size the compiler knows. A record holds
//! its fields in their declared order. An enum with fields holds its
//! variant's place, then every variant's fields in turn, the fields of
//! the variants it isn't zero, so equality and the built-in order read
//! every field without asking which variant holds. This layout is native
//! code's own: no value crosses to code outside Accord yet.
//!
//! Every value is evaluated as the interpreter evaluates it, left to right,
//! both operands of `and` and `or` included. Each arithmetic operation is
//! checked with an `llvm.*.with.overflow` intrinsic, each call counts the
//! calls running inside one another, and a check that fails stops the run
//! through the runtime's `accord_stop` with the interpreter's words. A call
//! a function makes to itself in tail position is a jump back to its start.
//! `requires`, `ensures` and spec functions are erased: a function is
//! entered only from `main`, whose callers' `requires` are proved.
//!
//! Nothing here relies on a proof: no `nsw`, `nuw`, `!range` or
//! unreachable default.

use crate::syntax::{
    Arith, Arm, Body, Expr, Function, MAX_DEPTH, Op, Ordered, Owner, Program, Site, Type, Width,
};

/// A value native code holds, as LLVM holds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Ty {
    Bool,
    Int(Width),
    /// An enum without fields, as its variant's place among the variants.
    Enum,
    /// The record at this place in `program.records`.
    Record(usize),
    /// The enum with fields at this place in `program.enums`.
    Variant(usize),
}

impl Ty {
    pub(crate) fn llvm(self) -> String {
        match self {
            Ty::Bool => "i1".to_string(),
            Ty::Int(Width::U8) => "i8".to_string(),
            Ty::Int(Width::I32) | Ty::Enum => "i32".to_string(),
            Ty::Int(Width::I64) => "i64".to_string(),
            Ty::Record(index) => format!("%accord.record.{index}"),
            Ty::Variant(index) => format!("%accord.enum.{index}"),
        }
    }

    /// A value of the type, written where a stop leaves nothing to return,
    /// and the value of a variant's fields before they are set.
    pub(crate) fn zero(self) -> &'static str {
        match self {
            Ty::Bool => "false",
            Ty::Record(_) | Ty::Variant(_) => "zeroinitializer",
            _ => "0",
        }
    }

    /// Whether `<` compares it as unsigned: a `u8`, a `Bool` or a place.
    fn unsigned(self) -> bool {
        matches!(self, Ty::Bool | Ty::Enum | Ty::Int(Width::U8))
    }
}

/// The elements of a record or an enum with fields, in the order its
/// struct holds them; none for any other type.
pub(crate) fn elements(ty: Ty, program: &Program) -> Vec<Ty> {
    let lowered = |fields: &[(String, Type)]| {
        fields
            .iter()
            .map(|(_, ty)| lower(ty, program).expect("lowered with its type"))
            .collect::<Vec<_>>()
    };
    match ty {
        Ty::Record(index) => lowered(&program.records[index].fields),
        Ty::Variant(index) => std::iter::once(Ty::Int(Width::I32))
            .chain(program.enums[index].fields.iter().flat_map(|f| lowered(f)))
            .collect(),
        _ => Vec::new(),
    }
}

/// Where the named field of `variant` sits in its enum's struct.
fn offset(program: &Program, e: usize, variant: &str, field: &str) -> Option<usize> {
    let declared = &program.enums[e];
    let at = declared.variants.iter().position(|v| v == variant)?;
    let before: usize = declared.fields[..at].iter().map(Vec::len).sum();
    let within = declared.fields[at].iter().position(|(f, _)| f == field)?;
    Some(1 + before + within)
}

/// What native code doesn't build yet, and where.
#[derive(Debug, PartialEq)]
pub(crate) struct Unsupported {
    pub line: usize,
    pub file: usize,
    /// What it is, completing "native code doesn't build … yet".
    pub what: String,
}

/// `ty` as native code holds it, or what it is when native code doesn't
/// hold it yet.
pub(crate) fn lower(ty: &Type, program: &Program) -> Result<Ty, String> {
    match ty {
        Type::Bool => Ok(Ty::Bool),
        Type::Int(width) => Ok(Ty::Int(*width)),
        Type::Enum(name) => {
            let Some(index) = program.enums.iter().position(|e| e.name == *name) else {
                return Err(format!("`{name}` here"));
            };
            let e = &program.enums[index];
            if !e.has_fields() {
                return Ok(Ty::Enum);
            }
            for (_, ty) in e.fields.iter().flatten() {
                lower(ty, program)?;
            }
            Ok(Ty::Variant(index))
        }
        Type::Text => Err("`Text`".to_string()),
        Type::List(_) => Err("lists".to_string()),
        Type::Bytes => Err("`Bytes`".to_string()),
        Type::Map(..) | Type::Set(_) => Err("maps and sets".to_string()),
        Type::Record(name) => {
            let Some(index) = program.records.iter().position(|r| r.name == *name) else {
                return Err(format!("`{name}` here"));
            };
            for (_, ty) in &program.records[index].fields {
                lower(ty, program)?;
            }
            Ok(Ty::Record(index))
        }
        Type::Runtime(name) => Err(format!("`{name}`, a runtime type")),
    }
}

/// `text` as the body of an LLVM `c"…"` string: printable ASCII but `"` and
/// `\` as it is, every other byte as `\XX`.
pub(crate) fn c_string(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if (0x20..0x7F).contains(&b) && b != b'"' && b != b'\\' {
                char::from(b).to_string()
            } else {
                format!("\\{b:02X}")
            }
        })
        .collect()
}

/// The functions written so far, the messages they stop with, and the
/// functions still to write.
pub(crate) struct Module<'a> {
    program: &'a Program,
    /// Each function's index in `program.functions`, in the order its
    /// definition is written; those after `written` are still to write.
    order: Vec<usize>,
    written: usize,
    messages: Vec<String>,
    definitions: Vec<String>,
}

impl<'a> Module<'a> {
    pub(crate) fn new(program: &'a Program) -> Module<'a> {
        Module {
            program,
            order: Vec::new(),
            written: 0,
            messages: Vec::new(),
            definitions: Vec::new(),
        }
    }

    /// The symbol of `program.functions[index]`, which is written along
    /// with every function it calls. Symbols are numbered, so no name in
    /// the source can spell an LLVM keyword.
    pub(crate) fn function(&mut self, index: usize) -> Result<String, Unsupported> {
        if !self.order.contains(&index) {
            self.order.push(index);
        }
        while self.written < self.order.len() {
            let next = self.order[self.written];
            self.written += 1;
            let definition = Emitter::define(self, next)?;
            self.definitions.push(definition);
        }
        Ok(symbol(index))
    }

    /// A message `accord_stop` writes, as its constant and its length.
    pub(crate) fn message(&mut self, text: &str) -> (String, usize) {
        let index = match self.messages.iter().position(|m| m == text) {
            Some(index) => index,
            None => {
                self.messages.push(text.to_string());
                self.messages.len() - 1
            }
        };
        (format!("@accord.message.{index}"), text.len())
    }

    /// The module's globals, its definitions and its declarations, before
    /// the entry point the caller adds.
    pub(crate) fn finish(self) -> String {
        let mut out = String::new();
        let program = self.program;
        for record in &program.records {
            if let Ok(ty) = lower(&Type::Record(record.name.clone()), program) {
                out.push_str(&format!("{} = type {}\n", ty.llvm(), body(ty, program)));
            }
        }
        for e in &program.enums {
            if let Ok(ty @ Ty::Variant(_)) = lower(&Type::Enum(e.name.clone()), program) {
                out.push_str(&format!("{} = type {}\n", ty.llvm(), body(ty, program)));
            }
        }
        out.push_str("@accord.depth = internal global i64 0\n");
        for (index, text) in self.messages.iter().enumerate() {
            out.push_str(&format!(
                "@accord.message.{index} = private unnamed_addr constant [{} x i8] c\"{}\"\n",
                text.len(),
                c_string(text)
            ));
        }
        for definition in &self.definitions {
            out.push('\n');
            out.push_str(definition);
        }
        out.push_str("\ndeclare void @accord_stop(ptr, i64)\n");
        for width in ["i8", "i32", "i64"] {
            for op in ["sadd", "ssub", "smul", "uadd", "usub", "umul"] {
                out.push_str(&format!(
                    "declare {{{width}, i1}} @llvm.{op}.with.overflow.{width}({width}, {width})\n"
                ));
            }
        }
        out
    }
}

/// The struct a record or an enum with fields is: `{ i32, i64 }`.
fn body(ty: Ty, program: &Program) -> String {
    let elements: Vec<String> = elements(ty, program).into_iter().map(Ty::llvm).collect();
    format!("{{ {} }}", elements.join(", "))
}

fn symbol(index: usize) -> String {
    format!("@accord.fn.{index}")
}

/// A name in scope: its value, or the type native code can't hold yet.
type Bound = (String, Result<(String, Ty), String>);

/// Writes one function's definition.
struct Emitter<'m, 'a> {
    module: &'m mut Module<'a>,
    program: &'a Program,
    function: &'a Function,
    ret: Ty,
    lines: Vec<String>,
    names: Vec<Bound>,
    /// Each parameter's slot and type, which a tail call stores into.
    slots: Vec<Option<(String, Ty)>>,
    temps: usize,
    /// The block the next instruction lands in.
    block: String,
}

impl<'m, 'a> Emitter<'m, 'a> {
    fn define(module: &'m mut Module<'a>, index: usize) -> Result<String, Unsupported> {
        let program = module.program;
        let function = &program.functions[index];
        let here = |line: usize, what: String| Unsupported {
            line,
            file: function.file,
            what,
        };
        if function.is_runtime() {
            return Err(here(function.line, "the runtime's functions".to_string()));
        }
        let ret = lower(&function.ret, program).map_err(|what| here(function.line, what))?;
        let mut emitter = Emitter {
            module,
            program,
            function,
            ret,
            lines: Vec::new(),
            names: Vec::new(),
            slots: Vec::new(),
            temps: 0,
            block: "start".to_string(),
        };
        let mut params = Vec::new();
        let mut entry = Vec::new();
        let mut loads = Vec::new();
        for (position, (name, ty)) in function.params.iter().enumerate() {
            match lower(ty, program) {
                Ok(ty) => {
                    let t = ty.llvm();
                    params.push(format!("{t} %arg.{position}"));
                    entry.push(format!("  %slot.{position} = alloca {t}"));
                    entry.push(format!("  store {t} %arg.{position}, ptr %slot.{position}"));
                    loads.push(format!(
                        "  %param.{position} = load {t}, ptr %slot.{position}"
                    ));
                    emitter.slots.push(Some((format!("%slot.{position}"), ty)));
                    emitter
                        .names
                        .push((name.clone(), Ok((format!("%param.{position}"), ty))));
                }
                // `main`'s arguments: what reads them is refused.
                Err(what) => {
                    params.push(format!("ptr %arg.{position}"));
                    emitter.slots.push(None);
                    emitter.names.push((name.clone(), Err(what)));
                }
            }
        }
        emitter.lines.extend(loads);
        match &function.body {
            Body::Expr(body) => emitter.tail(body)?,
            Body::Decide(rows, _) => {
                for row in rows {
                    match &row.condition {
                        None => {
                            emitter.tail(&row.result)?;
                            break;
                        }
                        Some(condition) => {
                            let (holds, _) = emitter.value(condition, Some(Ty::Bool))?;
                            let (this, rest) = (emitter.label("row"), emitter.label("next"));
                            emitter.branch(&holds, &this, &rest);
                            emitter.start(&this);
                            emitter.tail(&row.result)?;
                            emitter.start(&rest);
                        }
                    }
                }
                if rows.last().is_none_or(|row| row.condition.is_some()) {
                    emitter.stop("no row matches");
                }
            }
            Body::Runtime | Body::Fold(_) => unreachable!("refused above"),
        }
        let mut out = format!(
            "; {}\ndefine internal {} {}({}) {{\nentry:\n",
            function.name.replace('\n', " "),
            ret.llvm(),
            symbol(index),
            params.join(", ")
        );
        for line in entry {
            out.push_str(&line);
            out.push('\n');
        }
        out.push_str("  br label %start\nstart:\n");
        for line in emitter.lines {
            out.push_str(&line);
            out.push('\n');
        }
        out.push_str("}\n");
        Ok(out)
    }

    fn unsupported(&self, line: usize, what: impl Into<String>) -> Unsupported {
        Unsupported {
            line: if line == 0 { self.function.line } else { line },
            file: self.function.file,
            what: what.into(),
        }
    }

    fn temp(&mut self) -> String {
        self.temps += 1;
        format!("%t.{}", self.temps)
    }

    fn label(&mut self, what: &str) -> String {
        self.temps += 1;
        format!("{what}.{}", self.temps)
    }

    fn emit(&mut self, line: String) {
        self.lines.push(format!("  {line}"));
    }

    fn start(&mut self, label: &str) {
        self.lines.push(format!("{label}:"));
        self.block = label.to_string();
    }

    fn branch(&mut self, condition: &str, then: &str, otherwise: &str) {
        self.emit(format!(
            "br i1 {condition}, label %{then}, label %{otherwise}"
        ));
    }

    /// Stops the run with `message`, then returns a placeholder the stop
    /// never lets anyone read.
    fn stop(&mut self, message: &str) {
        let (constant, length) = self.module.message(message);
        self.emit(format!(
            "call void @accord_stop(ptr {constant}, i64 {length})"
        ));
        let ret = self.ret;
        self.emit(format!("ret {} {}", ret.llvm(), ret.zero()));
    }

    /// Stops with `message` when `failed` holds, and goes on otherwise.
    fn check(&mut self, failed: &str, message: &str) {
        let (stop, go) = (self.label("stop"), self.label("go"));
        self.branch(failed, &stop, &go);
        self.start(&stop);
        self.stop(message);
        self.start(&go);
    }

    /// Writes `expr`, whose value is the function's: returned, or for a
    /// call the function makes to itself, a jump back to its start.
    fn tail(&mut self, expr: &Expr) -> Result<(), Unsupported> {
        match expr {
            Expr::If(condition, then, otherwise) => {
                let (holds, _) = self.value(condition, Some(Ty::Bool))?;
                let (a, b) = (self.label("then"), self.label("else"));
                self.branch(&holds, &a, &b);
                self.start(&a);
                self.tail(then)?;
                self.start(&b);
                self.tail(otherwise)
            }
            Expr::Let(name, ty, value, rest, line) => {
                self.bind(name, ty.as_ref(), value, *line)?;
                let done = self.tail(rest);
                self.names.pop();
                done
            }
            Expr::Match(_, arms, _) => {
                for arm in arms {
                    let next = self.arm(arm)?;
                    self.tail(&arm.result)?;
                    self.start(&next);
                }
                self.stop("no arm matches");
                Ok(())
            }
            Expr::Call(_, args, _) if self.function.is_tail_call(expr) => {
                let mut values = Vec::new();
                for (position, (_, arg)) in args.iter().enumerate() {
                    let want = self.slots[position].as_ref().map(|(_, ty)| *ty);
                    values.push(self.value(arg, want)?);
                }
                for (position, (value, ty)) in values.into_iter().enumerate() {
                    if let Some((slot, _)) = &self.slots[position] {
                        let slot = slot.clone();
                        self.emit(format!("store {} {value}, ptr {slot}", ty.llvm()));
                    }
                }
                self.emit("br label %start".to_string());
                Ok(())
            }
            _ => {
                let ret = self.ret;
                let (value, _) = self.value(expr, Some(ret))?;
                self.emit(format!("ret {} {value}", ret.llvm()));
                Ok(())
            }
        }
    }

    /// Branches to the code for `arm` when it holds, and gives the block
    /// that tries the next arm. Every arm's test is the checker's, and a
    /// `match` covers every variant, so one arm always holds; the stop after
    /// the last is there so no path through the code ends without one.
    fn arm(&mut self, arm: &Arm) -> Result<String, Unsupported> {
        let (this, next) = (self.label("arm"), self.label("next"));
        match &arm.test {
            Some(test) => {
                let (holds, _) = self.value(test, Some(Ty::Bool))?;
                self.branch(&holds, &this, &next);
            }
            None => self.emit(format!("br label %{this}")),
        }
        self.start(&this);
        Ok(next)
    }

    fn bind(
        &mut self,
        name: &str,
        ty: Option<&Type>,
        value: &Expr,
        line: usize,
    ) -> Result<(), Unsupported> {
        let want = match ty {
            Some(ty) => Some(lower(ty, self.program).map_err(|what| self.unsupported(line, what))?),
            None => None,
        };
        let bound = self.value(value, want)?;
        self.names.push((name.to_string(), Ok(bound)));
        Ok(())
    }

    fn callee(&self, name: &str) -> Option<(usize, &'a Function)> {
        let functions = &self.program.functions;
        functions
            .iter()
            .position(|f| f.name == name)
            .map(|i| (i, &functions[i]))
    }

    /// The type of `expr` where it has one of its own; an integer literal
    /// takes the type of what it meets.
    fn hint(&self, expr: &Expr, names: &[(String, Option<Ty>)]) -> Option<Ty> {
        match expr {
            Expr::Bool(_)
            | Expr::Not(_)
            | Expr::Binary(..)
            | Expr::Order(..)
            | Expr::Is(..)
            | Expr::StartsWith(..) => Some(Ty::Bool),
            Expr::Variant(owner, ..) | Expr::Construct(owner, ..) => {
                lower(&Type::Enum(owner.clone()), self.program).ok()
            }
            Expr::Record(name, ..) => lower(&Type::Record(name.clone()), self.program).ok(),
            Expr::Field(_, owner, field, _) => self.field(owner.as_ref(), field).map(|(_, ty)| ty),
            Expr::Match(_, arms, _) => arms.iter().find_map(|arm| self.hint(&arm.result, names)),
            Expr::Arith(.., site) | Expr::Neg(_, site) => site.width.map(Ty::Int),
            Expr::Name(name, _) => names
                .iter()
                .rev()
                .find(|(n, _)| n == name)
                .and_then(|(_, ty)| *ty)
                .or_else(|| self.named(name)),
            Expr::Call(name, ..) => self
                .callee(name)
                .and_then(|(_, f)| lower(&f.ret, self.program).ok()),
            Expr::If(_, then, otherwise) => self
                .hint(then, names)
                .or_else(|| self.hint(otherwise, names)),
            Expr::Let(name, ty, _, rest, _) => {
                let mut inner = names.to_vec();
                inner.push((
                    name.clone(),
                    ty.as_ref().and_then(|ty| lower(ty, self.program).ok()),
                ));
                self.hint(rest, &inner)
            }
            _ => None,
        }
    }

    fn named(&self, name: &str) -> Option<Ty> {
        self.names
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .and_then(|(_, bound)| bound.as_ref().ok().map(|(_, ty)| *ty))
    }

    /// Writes `expr` and gives its value, as an operand, with its type;
    /// `want` is the type an integer literal takes.
    fn value(&mut self, expr: &Expr, want: Option<Ty>) -> Result<(String, Ty), Unsupported> {
        match expr {
            Expr::Bool(b) => Ok((b.to_string(), Ty::Bool)),
            Expr::Int(n, line) => self.literal(*n, *line, want),
            Expr::Name(name, line) => match self.names.iter().rev().find(|(n, _)| n == name) {
                Some((_, Ok(bound))) => Ok(bound.clone()),
                Some((_, Err(what))) => Err(self.unsupported(*line, what.clone())),
                None => Err(self.unsupported(*line, format!("`{name}` here"))),
            },
            Expr::Variant(owner, variant, line) => self.construct(owner, variant, &[], *line),
            Expr::Construct(owner, variant, args, line) => {
                self.construct(owner, variant, args, *line)
            }
            Expr::Record(name, fields, line) => {
                let ty = lower(&Type::Record(name.clone()), self.program)
                    .map_err(|what| self.unsupported(*line, what))?;
                let types = elements(ty, self.program);
                let mut out = ty.zero().to_string();
                for (at, ((_, field), want)) in fields.iter().zip(types).enumerate() {
                    let (value, _) = self.value(field, Some(want))?;
                    let next = self.temp();
                    self.emit(format!(
                        "{next} = insertvalue {} {out}, {} {value}, {at}",
                        ty.llvm(),
                        want.llvm()
                    ));
                    out = next;
                }
                Ok((out, ty))
            }
            Expr::Field(value, owner, field, line) => {
                let Some((at, ty)) = self.field(owner.as_ref(), field) else {
                    return Err(self.unsupported(*line, format!("the field `{field}` here")));
                };
                let (whole, whole_ty) = self.value(value, None)?;
                let out = self.temp();
                self.emit(format!(
                    "{out} = extractvalue {} {whole}, {at}",
                    whole_ty.llvm()
                ));
                Ok((out, ty))
            }
            Expr::Is(value, owner, variant) => {
                let (whole, ty) = self.value(value, None)?;
                let tag = match ty {
                    Ty::Variant(_) => {
                        let tag = self.temp();
                        self.emit(format!("{tag} = extractvalue {} {whole}, 0", ty.llvm()));
                        tag
                    }
                    _ => whole,
                };
                let e = self.program.enums.iter().find(|e| e.name == *owner);
                let place = e.and_then(|e| e.variants.iter().position(|v| v == variant));
                let Some(place) = place else {
                    return Err(self.unsupported(value.line(), format!("`{owner}.{variant}`")));
                };
                let out = self.temp();
                self.emit(format!("{out} = icmp eq i32 {tag}, {place}"));
                Ok((out, Ty::Bool))
            }
            Expr::Match(_, arms, _) => {
                let ty = self.hint(expr, &[]).or(want);
                let end = self.label("end");
                let mut incoming = Vec::new();
                let mut result = ty;
                for arm in arms {
                    let next = self.arm(arm)?;
                    let (value, got) = self.value(&arm.result, result)?;
                    result = Some(got);
                    incoming.push((value, self.block.clone()));
                    self.emit(format!("br label %{end}"));
                    self.start(&next);
                }
                let Some(ty) = result else {
                    return Err(self.unsupported(expr.line(), "a `match` without arms"));
                };
                self.stop("no arm matches");
                self.start(&end);
                let out = self.temp();
                let incoming: Vec<String> = incoming
                    .iter()
                    .map(|(value, block)| format!("[ {value}, %{block} ]"))
                    .collect();
                self.emit(format!("{out} = phi {} {}", ty.llvm(), incoming.join(", ")));
                Ok((out, ty))
            }
            Expr::Not(inner) => {
                let (value, _) = self.value(inner, Some(Ty::Bool))?;
                let out = self.temp();
                self.emit(format!("{out} = xor i1 {value}, true"));
                Ok((out, Ty::Bool))
            }
            Expr::Binary(op, left, right) => self.binary(*op, left, right),
            Expr::Order(op, left, right, ordered) => self.order(*op, left, right, ordered),
            Expr::Arith(arith, left, right, site) => {
                let width = self.width(site)?;
                let (l, _) = self.value(left, Some(Ty::Int(width)))?;
                let (r, _) = self.value(right, Some(Ty::Int(width)))?;
                let op = match arith {
                    Arith::Add => "add",
                    Arith::Sub => "sub",
                    Arith::Mul => "mul",
                };
                Ok((self.checked(op, width, &l, &r, site), Ty::Int(width)))
            }
            // A literal's negation is a literal: `-9223372036854775808`
            // negates a value no `i64` holds.
            Expr::Neg(inner, site) if matches!(**inner, Expr::Int(..)) => {
                let Expr::Int(n, _) = **inner else {
                    unreachable!("matched above")
                };
                let width = self.width(site)?;
                if (width.min()..=width.max()).contains(&-n) {
                    return Ok(((-n).to_string(), Ty::Int(width)));
                }
                self.stop(&format!("`{}` overflows `{}`", site.text, width.name()));
                let after = self.label("after");
                self.start(&after);
                Ok(("0".to_string(), Ty::Int(width)))
            }
            Expr::Neg(inner, site) => {
                let width = self.width(site)?;
                let (value, _) = self.value(inner, Some(Ty::Int(width)))?;
                Ok((
                    self.checked("sub", width, "0", &value, site),
                    Ty::Int(width),
                ))
            }
            Expr::If(condition, then, otherwise) => {
                let ty = self.hint(expr, &[]).or(want);
                let (holds, _) = self.value(condition, Some(Ty::Bool))?;
                let (a, b, end) = (self.label("then"), self.label("else"), self.label("end"));
                self.branch(&holds, &a, &b);
                self.start(&a);
                let (x, tx) = self.value(then, ty)?;
                let from_a = self.block.clone();
                self.emit(format!("br label %{end}"));
                self.start(&b);
                let (y, _) = self.value(otherwise, Some(tx))?;
                let from_b = self.block.clone();
                self.emit(format!("br label %{end}"));
                self.start(&end);
                let out = self.temp();
                self.emit(format!(
                    "{out} = phi {} [ {x}, %{from_a} ], [ {y}, %{from_b} ]",
                    tx.llvm()
                ));
                Ok((out, tx))
            }
            Expr::Let(name, ty, value, rest, line) => {
                self.bind(name, ty.as_ref(), value, *line)?;
                let out = self.value(rest, want);
                self.names.pop();
                out
            }
            Expr::Call(name, args, site) => self.call(name, args, site),
            Expr::Text(_, line) | Expr::TextLength(_, line) | Expr::StartsWith(.., line) => {
                Err(self.unsupported(*line, "`Text`"))
            }
            Expr::Concat(.., site) | Expr::Decimal(_, site) | Expr::Slice(.., site) => {
                Err(self.unsupported(site.line, "`Text`"))
            }
            Expr::List(_, _, line) | Expr::Length(_, line) | Expr::Quantified(.., line) => {
                Err(self.unsupported(*line, "lists"))
            }
            Expr::Index(.., site) => Err(self.unsupported(site.line, "lists")),
            Expr::Keyed(.., site) => Err(self.unsupported(site.line, "maps and sets")),
            Expr::Next(_, line) => Err(self.unsupported(*line, "machines")),
            Expr::Fold(fold) => Err(self.unsupported(fold.site.line, "`fold`")),
        }
    }

    /// An integer literal, in the type it meets, or `i64` where it meets
    /// none; one its type can't hold is refused rather than wrapped.
    fn literal(&self, n: i128, line: usize, want: Option<Ty>) -> Result<(String, Ty), Unsupported> {
        let width = match want {
            Some(Ty::Int(width)) => width,
            _ => Width::I64,
        };
        if !(width.min()..=width.max()).contains(&n) {
            return Err(self.unsupported(line, format!("`{n}` as a `{}`", width.name())));
        }
        Ok((n.to_string(), Ty::Int(width)))
    }

    /// A variant, with its fields where it has any: an enum without fields
    /// is its place; one with fields, a struct of its place and its fields,
    /// every other variant's fields zero.
    fn construct(
        &mut self,
        owner: &str,
        variant: &str,
        args: &[(Option<String>, Expr)],
        line: usize,
    ) -> Result<(String, Ty), Unsupported> {
        let ty = lower(&Type::Enum(owner.to_string()), self.program)
            .map_err(|what| self.unsupported(line, what))?;
        let e = self.program.enums.iter().position(|e| e.name == owner);
        let place = e.and_then(|e| {
            let declared = &self.program.enums[e];
            declared.variants.iter().position(|v| v == variant)
        });
        let (Some(e), Some(place)) = (e, place) else {
            return Err(self.unsupported(line, format!("`{owner}.{variant}`")));
        };
        if ty == Ty::Enum {
            return Ok((place.to_string(), ty));
        }
        let mut out = self.temp();
        self.emit(format!(
            "{out} = insertvalue {} zeroinitializer, i32 {place}, 0",
            ty.llvm()
        ));
        let fields = &self.program.enums[e].fields[place];
        for ((_, arg), (field, field_ty)) in args.iter().zip(fields) {
            let want =
                lower(field_ty, self.program).map_err(|what| self.unsupported(line, what))?;
            let at = offset(self.program, e, variant, field).expect("a declared field");
            let (value, _) = self.value(arg, Some(want))?;
            let next = self.temp();
            self.emit(format!(
                "{next} = insertvalue {} {out}, {} {value}, {at}",
                ty.llvm(),
                want.llvm()
            ));
            out = next;
        }
        Ok((out, ty))
    }

    /// Where the field a [`Expr::Field`] reads sits in its struct, and its
    /// type.
    fn field(&self, owner: Option<&Owner>, field: &str) -> Option<(usize, Ty)> {
        let program = self.program;
        match owner? {
            Owner::Record(name) => {
                let record = program.records.iter().find(|r| r.name == *name)?;
                let at = record.fields.iter().position(|(f, _)| f == field)?;
                Some((at, lower(&record.fields[at].1, program).ok()?))
            }
            Owner::Variant(owner, variant) => {
                let e = program.enums.iter().position(|e| e.name == *owner)?;
                let at = offset(program, e, variant, field)?;
                let ty = program.enums[e]
                    .fields_of(variant)
                    .iter()
                    .find(|(f, _)| f == field)?;
                Some((at, lower(&ty.1, program).ok()?))
            }
        }
    }

    /// Whether `l` comes before `r` and whether they are equal, both of
    /// type `ty`, in the built-in order: a struct's elements are compared
    /// in turn, the first that differ deciding.
    fn compare(&mut self, l: &str, r: &str, ty: Ty) -> (String, String) {
        let parts = elements(ty, self.program);
        if parts.is_empty() {
            let t = ty.llvm();
            let before = self.temp();
            let predicate = if ty.unsigned() { "ult" } else { "slt" };
            self.emit(format!("{before} = icmp {predicate} {t} {l}, {r}"));
            let equal = self.temp();
            self.emit(format!("{equal} = icmp eq {t} {l}, {r}"));
            return (before, equal);
        }
        let (mut before, mut equal) = ("false".to_string(), "true".to_string());
        for (at, part) in parts.into_iter().enumerate() {
            let (x, y) = (self.temp(), self.temp());
            self.emit(format!("{x} = extractvalue {} {l}, {at}", ty.llvm()));
            self.emit(format!("{y} = extractvalue {} {r}, {at}", ty.llvm()));
            let (b, e) = self.compare(&x, &y, part);
            let decided = self.temp();
            self.emit(format!("{decided} = and i1 {equal}, {b}"));
            let earlier = self.temp();
            self.emit(format!("{earlier} = or i1 {before}, {decided}"));
            let still = self.temp();
            self.emit(format!("{still} = and i1 {equal}, {e}"));
            (before, equal) = (earlier, still);
        }
        (before, equal)
    }

    fn width(&self, site: &Site) -> Result<Width, Unsupported> {
        site.width
            .ok_or_else(|| self.unsupported(site.line, format!("`{}` without a width", site.text)))
    }

    /// `l op r` in `width`, stopping the run when it overflows.
    fn checked(&mut self, op: &str, width: Width, l: &str, r: &str, site: &Site) -> String {
        let signed = if width == Width::U8 { "u" } else { "s" };
        let t = Ty::Int(width).llvm();
        let pair = self.temp();
        self.emit(format!(
            "{pair} = call {{{t}, i1}} @llvm.{signed}{op}.with.overflow.{t}({t} {l}, {t} {r})"
        ));
        let overflowed = self.temp();
        self.emit(format!("{overflowed} = extractvalue {{{t}, i1}} {pair}, 1"));
        self.check(
            &overflowed,
            &format!("`{}` overflows `{}`", site.text, width.name()),
        );
        let out = self.temp();
        self.emit(format!("{out} = extractvalue {{{t}, i1}} {pair}, 0"));
        out
    }

    fn binary(&mut self, op: Op, left: &Expr, right: &Expr) -> Result<(String, Ty), Unsupported> {
        if op == Op::In {
            return Err(self.unsupported(left.line(), "lists"));
        }
        let ty = self
            .hint(left, &[])
            .or_else(|| self.hint(right, &[]))
            .unwrap_or(Ty::Int(Width::I64));
        let (l, _) = self.value(left, Some(ty))?;
        let (r, _) = self.value(right, Some(ty))?;
        let out = self.temp();
        let t = ty.llvm();
        if matches!(ty, Ty::Record(_) | Ty::Variant(_)) && matches!(op, Op::Eq | Op::Ne) {
            let (_, equal) = self.compare(&l, &r, ty);
            if op == Op::Eq {
                return Ok((equal, Ty::Bool));
            }
            self.emit(format!("{out} = xor i1 {equal}, true"));
            return Ok((out, Ty::Bool));
        }
        let unsigned = matches!(ty, Ty::Int(Width::U8));
        let compare = |signed: &str, unsigned_form: &str| {
            if unsigned {
                unsigned_form.to_string()
            } else {
                signed.to_string()
            }
        };
        let line = match op {
            Op::And => format!("{out} = and i1 {l}, {r}"),
            Op::Or => format!("{out} = or i1 {l}, {r}"),
            Op::Implies => {
                let not = self.temp();
                self.emit(format!("{not} = xor i1 {l}, true"));
                format!("{out} = or i1 {not}, {r}")
            }
            Op::Eq => format!("{out} = icmp eq {t} {l}, {r}"),
            Op::Ne => format!("{out} = icmp ne {t} {l}, {r}"),
            Op::Lt => format!("{out} = icmp {} {t} {l}, {r}", compare("slt", "ult")),
            Op::Le => format!("{out} = icmp {} {t} {l}, {r}", compare("sle", "ule")),
            Op::Gt => format!("{out} = icmp {} {t} {l}, {r}", compare("sgt", "ugt")),
            Op::Ge => format!("{out} = icmp {} {t} {l}, {r}", compare("sge", "uge")),
            Op::In => unreachable!("refused above"),
        };
        self.emit(line);
        Ok((out, Ty::Bool))
    }

    /// An ordering in the built-in order: `false` first, an enum's variants
    /// as declared and then by their fields, a record by its fields in turn.
    fn order(
        &mut self,
        op: Op,
        left: &Expr,
        right: &Expr,
        ordered: &Ordered,
    ) -> Result<(String, Ty), Unsupported> {
        let ty =
            lower(&ordered.ty, self.program).map_err(|what| self.unsupported(left.line(), what))?;
        let (l, _) = self.value(left, Some(ty))?;
        let (r, _) = self.value(right, Some(ty))?;
        let (before, equal) = self.compare(&l, &r, ty);
        let out = self.temp();
        match op {
            Op::Lt => return Ok((before, Ty::Bool)),
            Op::Le => self.emit(format!("{out} = or i1 {before}, {equal}")),
            Op::Gt => {
                let not_after = self.temp();
                self.emit(format!("{not_after} = or i1 {before}, {equal}"));
                self.emit(format!("{out} = xor i1 {not_after}, true"));
            }
            Op::Ge => self.emit(format!("{out} = xor i1 {before}, true")),
            _ => unreachable!("`check` writes only orderings as an `Order`"),
        }
        Ok((out, Ty::Bool))
    }

    /// A call that isn't a jump: it runs inside this one, so it counts
    /// toward the calls a run may hold inside one another.
    fn call(
        &mut self,
        name: &str,
        args: &[(Option<String>, Expr)],
        site: &Site,
    ) -> Result<(String, Ty), Unsupported> {
        let Some((index, callee)) = self.callee(name) else {
            return Err(self.unsupported(site.line, format!("`{name}` here")));
        };
        let mut values = Vec::new();
        for ((_, arg), (_, ty)) in args.iter().zip(&callee.params) {
            let want = lower(ty, self.program).map_err(|what| self.unsupported(site.line, what))?;
            let (value, _) = self.value(arg, Some(want))?;
            values.push(format!("{} {value}", want.llvm()));
        }
        let ret =
            lower(&callee.ret, self.program).map_err(|what| self.unsupported(site.line, what))?;
        let symbol = self.module.function(index)?;
        let depth = self.temp();
        self.emit(format!("{depth} = load i64, ptr @accord.depth"));
        let deeper = self.temp();
        self.emit(format!("{deeper} = add i64 {depth}, 1"));
        let too_deep = self.temp();
        self.emit(format!("{too_deep} = icmp uge i64 {deeper}, {MAX_DEPTH}"));
        self.check(
            &too_deep,
            &format!(
                "`{}` runs more than {MAX_DEPTH} calls inside one another",
                site.text
            ),
        );
        self.emit(format!("store i64 {deeper}, ptr @accord.depth"));
        let out = self.temp();
        self.emit(format!(
            "{out} = call {} {symbol}({})",
            ret.llvm(),
            values.join(", ")
        ));
        self.emit(format!("store i64 {depth}, ptr @accord.depth"));
        Ok((out, ret))
    }
}
