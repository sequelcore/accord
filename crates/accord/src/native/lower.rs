//! A checked function lowered to the IR of [`super::flow`], for the
//! functions whose values are all scalars: `Bool`, integers and enums
//! without fields, built with `if`, `let`, `match`, decision tables, calls
//! to other Accord functions and calls a function makes to itself in tail
//! position. [`function`] declines any other function, with the first
//! reason it met, and the existing emitter writes it.
//!
//! The IR evaluates as the interpreter does: left to right, both operands
//! of `and` and `or` included. Arithmetic is checked and stops on overflow
//! with the interpreter's words; a call counts toward the calls running
//! inside one another and stops beyond [`MAX_DEPTH`]. Both checks are part
//! of their operation, which stops the run as `accord_stop` does. A call a
//! function makes to itself in tail position is a jump back to its start,
//! and counts nothing. `main`'s `requires` is checked first, in the entry
//! block, which the jump doesn't come back to; a decision table with no
//! row that holds, and a `match` with no arm that holds, stop with the
//! words the emitter uses.

use std::fmt;

use super::flow::{
    Block, BlockData, ENTRY, Function as Flow, Gives, Instruction, Operation, Signature,
    Terminator, Use, Value, ValueInfo, type_name,
};
use super::ir::{Code, Ty, counted, lower as lower_type, state_type};
use crate::syntax::{
    Arith, Arm, Body, ClauseKind, Expr, Function, MAX_DEPTH, Op as Operator, Program, Role, Site,
    Type, Width,
};

/// An operation of a lowered function.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Op {
    /// A `Bool`, an integer or an enum's place, as LLVM writes it.
    Constant(String),
    /// `not`.
    Not,
    And,
    Or,
    Implies,
    /// An integer comparison of the two operands, as LLVM's `icmp`
    /// predicate names it.
    Compare(&'static str),
    /// Arithmetic in `width` that stops the run with `message` when the
    /// result doesn't fit.
    Checked {
        arith: Arith,
        width: Width,
        message: String,
    },
    /// A call of an Accord function, which takes `arity` arguments and
    /// consumes them. It stops the run with `message` when it would run
    /// more than [`MAX_DEPTH`] calls inside one another.
    Call {
        code: Code,
        arity: usize,
        message: String,
    },
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Op::Constant(value) => write!(f, "constant {value}"),
            Op::Not => write!(f, "not"),
            Op::And => write!(f, "and"),
            Op::Or => write!(f, "or"),
            Op::Implies => write!(f, "implies"),
            Op::Compare(predicate) => write!(f, "icmp {predicate}"),
            Op::Checked { arith, width, .. } => {
                let op = match arith {
                    Arith::Add => "add",
                    Arith::Sub => "sub",
                    Arith::Mul => "mul",
                    Arith::Div => "div",
                };
                write!(f, "{op}.{}", width.name())
            }
            Op::Call { code, .. } => write!(f, "call {}", code.symbol()),
        }
    }
}

/// Primitive operations borrow their operands; a call of an Accord
/// function consumes its arguments. Every result is owned.
impl Operation for Op {
    fn signature(&self) -> Signature {
        let operands = match self {
            Op::Constant(_) => Vec::new(),
            Op::Not => vec![Use::Borrow],
            Op::And | Op::Or | Op::Implies | Op::Compare(_) | Op::Checked { .. } => {
                vec![Use::Borrow, Use::Borrow]
            }
            Op::Call { arity, .. } => vec![Use::Consume; *arity],
        };
        Signature {
            operands,
            result: Gives::Owned,
        }
    }
}

/// Why a function isn't lowered: it completes "the function holds …".
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Declined(pub(crate) String);

fn declined<T>(what: impl Into<String>) -> Result<T, Declined> {
    Err(Declined(what.into()))
}

/// `ty` if it is a scalar: a `Bool`, an integer or an enum without fields.
fn scalar(ty: Ty) -> Result<Ty, Declined> {
    match ty {
        Ty::Bool | Ty::Int(_) | Ty::Enum => Ok(ty),
        other => declined(format!("a value of type `{}`", type_name(&other))),
    }
}

/// `code` lowered, if every value it holds is a scalar and it uses only
/// the constructs this module lowers; otherwise why not.
pub(crate) fn function(program: &Program, code: Code) -> Result<Flow<Op>, Declined> {
    let (function, _) = code.of(program);
    let boundary = crate::run::is_main(function)
        && function
            .clauses
            .iter()
            .any(|c| c.kind == ClauseKind::Requires);
    lower(program, code, boundary)
}

/// [`function`], checking the function's `requires` on entry when
/// `boundary` holds.
fn lower(program: &Program, code: Code, boundary: bool) -> Result<Flow<Op>, Declined> {
    let (function, machine) = code.of(program);
    match &function.body {
        Body::Expr(_) | Body::Decide(..) => {}
        Body::Runtime => return declined("the runtime's body"),
        Body::Fold(_) => return declined("a `fold`'s traversal"),
    }
    if crate::check::owns_files(function) {
        return declined("files it opens");
    }
    // An init's or an event's value is its machine's state.
    let ret = match (machine, function.machine) {
        (Some(machine), Some(member)) if member.role != Role::Observer => {
            state_type(program, machine).map_err(Declined)?
        }
        _ => lower_type(&function.ret, program).map_err(Declined)?,
    };
    let mut lowering = Lowering {
        program,
        function,
        machine,
        ret: scalar(ret)?,
        values: Vec::new(),
        blocks: vec![Draft::default()],
        at: ENTRY,
        names: Vec::new(),
        head: ENTRY,
    };
    let mut params = Vec::new();
    for (name, ty) in &function.params {
        let ty = scalar(lower_type(ty, program).map_err(Declined)?)?;
        let value = lowering.fresh(ty);
        lowering.blocks[ENTRY.0].params.push(value);
        lowering.names.push((name.clone(), value));
        params.push(value);
    }
    if boundary {
        for clause in function
            .clauses
            .iter()
            .filter(|c| c.kind == ClauseKind::Requires)
        {
            let holds = lowering.value(&clause.expr, Some(Ty::Bool))?;
            let (go, stop) = (lowering.block(&[]), lowering.block(&[]));
            lowering.end(Terminator::Branch {
                condition: holds,
                then: go,
                otherwise: stop,
            });
            lowering.at = stop;
            lowering.end(Terminator::Stop(format!(
                "the arguments break `{}`",
                clause.text
            )));
            lowering.at = go;
        }
        let types: Vec<Ty> = params
            .iter()
            .map(|p| lowering.values[p.0].ty.clone())
            .collect();
        let head = lowering.block(&types);
        lowering.end(Terminator::Jump {
            target: head,
            args: params,
        });
        lowering.head = head;
        lowering.at = head;
        let fresh = lowering.blocks[head.0].params.clone();
        for ((_, value), param) in lowering.names.iter_mut().zip(fresh) {
            *value = param;
        }
    }
    match &function.body {
        Body::Expr(body) => lowering.tail(body)?,
        Body::Decide(rows, _) => {
            let mut closed = false;
            for row in rows {
                match &row.condition {
                    None => {
                        lowering.tail(&row.result)?;
                        closed = true;
                        break;
                    }
                    Some(condition) => {
                        let holds = lowering.value(condition, Some(Ty::Bool))?;
                        let (this, rest) = (lowering.block(&[]), lowering.block(&[]));
                        lowering.end(Terminator::Branch {
                            condition: holds,
                            then: this,
                            otherwise: rest,
                        });
                        lowering.at = this;
                        lowering.tail(&row.result)?;
                        lowering.at = rest;
                    }
                }
            }
            if !closed {
                lowering.end(Terminator::Stop("no row matches".to_string()));
            }
        }
        Body::Runtime | Body::Fold(_) => unreachable!("declined above"),
    }
    Ok(lowering.finish())
}

/// A block being written.
#[derive(Default)]
struct Draft {
    params: Vec<Value>,
    instructions: Vec<Instruction<Op>>,
    end: Option<Terminator>,
}

struct Lowering<'a> {
    program: &'a Program,
    function: &'a Function,
    machine: Option<usize>,
    ret: Ty,
    values: Vec<ValueInfo>,
    blocks: Vec<Draft>,
    /// The block the next instruction lands in.
    at: Block,
    /// The names in scope, the innermost last.
    names: Vec<(String, Value)>,
    /// Where a call the function makes to itself in tail position jumps.
    head: Block,
}

impl<'a> Lowering<'a> {
    fn finish(self) -> Flow<Op> {
        Flow {
            name: self.function.name.clone(),
            result: self.ret,
            values: self.values,
            blocks: self
                .blocks
                .into_iter()
                .map(|draft| BlockData {
                    params: draft.params,
                    instructions: draft.instructions,
                    end: draft.end.expect("lowering ends every block"),
                })
                .collect(),
        }
    }

    fn fresh(&mut self, ty: Ty) -> Value {
        let counted = counted(&ty, self.program);
        self.values.push(ValueInfo { ty, counted });
        Value(self.values.len() - 1)
    }

    fn ty(&self, value: Value) -> &Ty {
        &self.values[value.0].ty
    }

    /// A new block taking parameters of these types.
    fn block(&mut self, params: &[Ty]) -> Block {
        let params = params.iter().map(|ty| self.fresh(ty.clone())).collect();
        self.blocks.push(Draft {
            params,
            ..Draft::default()
        });
        Block(self.blocks.len() - 1)
    }

    fn define(&mut self, op: Op, operands: Vec<Value>, ty: Ty) -> Value {
        let value = self.fresh(ty);
        self.blocks[self.at.0]
            .instructions
            .push(Instruction::Define {
                value,
                op,
                operands,
            });
        value
    }

    fn constant(&mut self, text: String, ty: Ty) -> Value {
        self.define(Op::Constant(text), Vec::new(), ty)
    }

    fn end(&mut self, end: Terminator) {
        self.blocks[self.at.0].end = Some(end);
    }

    /// Jumps to `target`, whose parameters take `args`, when their types
    /// agree.
    fn jump(&mut self, target: Block, args: Vec<Value>) -> Result<(), Declined> {
        let params = &self.blocks[target.0].params;
        let agree = params.len() == args.len()
            && params
                .iter()
                .zip(&args)
                .all(|(p, a)| self.values[p.0].ty == self.values[a.0].ty);
        if !agree {
            return declined("values of different types joined");
        }
        self.end(Terminator::Jump { target, args });
        Ok(())
    }

    /// The value bound to `name`.
    fn named(&self, name: &str) -> Option<Value> {
        self.names
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, v)| *v)
    }

    /// The function a call names: one of the program's, or an observer of
    /// the machine this function belongs to.
    fn callee(&self, name: &str) -> Option<(Code, &'a Function)> {
        let program = self.program;
        if let Some(index) = program.functions.iter().position(|f| f.name == name) {
            return Some((Code::Function(index), &program.functions[index]));
        }
        let machine = self.machine?;
        program.machines[machine]
            .members()
            .enumerate()
            .find(|(_, f)| f.name == name && f.machine.is_some_and(|m| m.role == Role::Observer))
            .map(|(member, f)| (Code::Member { machine, member }, f))
    }

    /// The type of `expr` where it has one of its own, as the emitter
    /// reads it, for the expressions this module lowers; an integer literal
    /// takes the type of what it meets.
    fn hint(&self, expr: &Expr, names: &[(String, Option<Ty>)]) -> Option<Ty> {
        match expr {
            Expr::Bool(_) | Expr::Not(_) | Expr::Binary(..) | Expr::Order(..) | Expr::Is(..) => {
                Some(Ty::Bool)
            }
            Expr::Variant(owner, ..) => lower_type(&Type::Enum(owner.clone()), self.program).ok(),
            Expr::Match(_, arms, _) => arms.iter().find_map(|arm| self.hint(&arm.result, names)),
            Expr::Arith(.., site) | Expr::Neg(_, site) => site.width.map(Ty::Int),
            Expr::Name(name, _) => names
                .iter()
                .rev()
                .find(|(n, _)| n == name)
                .and_then(|(_, ty)| ty.clone())
                .or_else(|| self.named(name).map(|v| self.ty(v).clone())),
            Expr::Call(name, ..) => self
                .callee(name)
                .and_then(|(_, f)| lower_type(&f.ret, self.program).ok()),
            Expr::If(_, then, otherwise) => self
                .hint(then, names)
                .or_else(|| self.hint(otherwise, names)),
            Expr::Let(name, ty, _, rest, _) => {
                let mut inner = names.to_vec();
                inner.push((
                    name.clone(),
                    ty.as_ref().and_then(|ty| lower_type(ty, self.program).ok()),
                ));
                self.hint(rest, &inner)
            }
            _ => None,
        }
    }

    /// Lowers `expr`, whose value is the function's: returned, or for a
    /// call the function makes to itself, a jump back to its start.
    fn tail(&mut self, expr: &Expr) -> Result<(), Declined> {
        match expr {
            Expr::If(condition, then, otherwise) => {
                let holds = self.value(condition, Some(Ty::Bool))?;
                let (a, b) = (self.block(&[]), self.block(&[]));
                self.end(Terminator::Branch {
                    condition: holds,
                    then: a,
                    otherwise: b,
                });
                self.at = a;
                self.tail(then)?;
                self.at = b;
                self.tail(otherwise)
            }
            Expr::Let(name, ty, value, rest, _) => {
                self.bind(name, ty.as_ref(), value)?;
                let done = self.tail(rest);
                self.names.pop();
                done
            }
            Expr::Match(_, arms, _) => {
                for arm in arms {
                    let next = self.arm(arm)?;
                    self.tail(&arm.result)?;
                    self.at = next;
                }
                self.end(Terminator::Stop("no arm matches".to_string()));
                Ok(())
            }
            Expr::Call(_, args, _) if self.function.is_tail_call(expr) => {
                let types: Vec<Ty> = self.blocks[self.head.0]
                    .params
                    .iter()
                    .map(|p| self.ty(*p).clone())
                    .collect();
                if types.len() != args.len() {
                    return declined("a call with a different number of arguments");
                }
                let mut values = Vec::new();
                for ((_, arg), want) in args.iter().zip(types) {
                    values.push(self.value(arg, Some(want))?);
                }
                self.jump(self.head, values)
            }
            _ => {
                let value = self.value(expr, Some(self.ret.clone()))?;
                if *self.ty(value) != self.ret {
                    return declined("a result of another type");
                }
                self.end(Terminator::Return(value));
                Ok(())
            }
        }
    }

    /// Branches to a new block for `arm` when it holds, and gives the block
    /// that tries the next arm.
    fn arm(&mut self, arm: &Arm) -> Result<Block, Declined> {
        if !arm.bindings.is_empty() {
            return declined("a variant's fields");
        }
        let (this, next) = (self.block(&[]), self.block(&[]));
        match &arm.test {
            Some(test) => {
                let holds = self.value(test, Some(Ty::Bool))?;
                self.end(Terminator::Branch {
                    condition: holds,
                    then: this,
                    otherwise: next,
                });
            }
            None => self.jump(this, Vec::new())?,
        }
        self.at = this;
        Ok(next)
    }

    fn bind(&mut self, name: &str, ty: Option<&Type>, value: &Expr) -> Result<(), Declined> {
        let want = match ty {
            Some(ty) => Some(scalar(lower_type(ty, self.program).map_err(Declined)?)?),
            None => None,
        };
        let bound = self.value(value, want)?;
        self.names.push((name.to_string(), bound));
        Ok(())
    }

    /// Lowers `expr` and gives its value; `want` is the type an integer
    /// literal takes.
    fn value(&mut self, expr: &Expr, want: Option<Ty>) -> Result<Value, Declined> {
        match expr {
            Expr::Bool(b) => Ok(self.constant(b.to_string(), Ty::Bool)),
            Expr::Int(n, _) => {
                let width = match want {
                    Some(Ty::Int(width)) => width,
                    _ => Width::I64,
                };
                if !(width.min()..=width.max()).contains(n) {
                    return declined(format!("`{n}` as a `{}`", width.name()));
                }
                Ok(self.constant(n.to_string(), Ty::Int(width)))
            }
            Expr::Name(name, _) => match self.named(name) {
                Some(value) => Ok(value),
                None => declined(format!("`{name}` here")),
            },
            Expr::Variant(owner, variant, _) => {
                let ty = scalar(
                    lower_type(&Type::Enum(owner.clone()), self.program).map_err(Declined)?,
                )?;
                let place = self.place(owner, variant)?;
                Ok(self.constant(place.to_string(), ty))
            }
            Expr::Is(value, owner, variant) => {
                let whole = self.value(value, None)?;
                if *self.ty(whole) != Ty::Enum {
                    return declined("a variant's fields");
                }
                let place = self.place(owner, variant)?;
                let place = self.constant(place.to_string(), Ty::Enum);
                Ok(self.define(Op::Compare("eq"), vec![whole, place], Ty::Bool))
            }
            Expr::Not(inner) => {
                let value = self.value(inner, Some(Ty::Bool))?;
                self.boolean(value)?;
                Ok(self.define(Op::Not, vec![value], Ty::Bool))
            }
            Expr::Binary(op, left, right)
            | Expr::Order(op @ (Operator::Eq | Operator::Ne), left, right, _) => {
                self.binary(*op, left, right)
            }
            Expr::Order(op, left, right, ordered) => {
                let ty = scalar(lower_type(&ordered.ty, self.program).map_err(Declined)?)?;
                let (l, r) = self.operands(left, right, &ty)?;
                let unsigned = matches!(ty, Ty::Bool | Ty::Enum | Ty::Int(Width::U8));
                let predicate = predicate(*op, unsigned)?;
                Ok(self.define(Op::Compare(predicate), vec![l, r], Ty::Bool))
            }
            Expr::Arith(arith, left, right, site) => {
                let width = width(site)?;
                if *arith == Arith::Div {
                    return declined("Rat");
                }
                let (l, r) = self.operands(left, right, &Ty::Int(width))?;
                Ok(self.checked(*arith, width, l, r, site))
            }
            // A literal's negation is a literal: `-9223372036854775808`
            // negates a value no `i64` holds.
            Expr::Neg(inner, site) if matches!(**inner, Expr::Int(..)) => {
                let Expr::Int(n, _) = **inner else {
                    unreachable!("matched above")
                };
                let width = width(site)?;
                if (width.min()..=width.max()).contains(&-n) {
                    return Ok(self.constant((-n).to_string(), Ty::Int(width)));
                }
                self.end(Terminator::Stop(format!(
                    "`{}` overflows `{}`",
                    site.text,
                    width.name()
                )));
                // Nothing reaches what follows; it is written all the same.
                self.at = self.block(&[]);
                Ok(self.constant("0".to_string(), Ty::Int(width)))
            }
            Expr::Neg(inner, site) => {
                let width = width(site)?;
                let value = self.value(inner, Some(Ty::Int(width)))?;
                if *self.ty(value) != Ty::Int(width) {
                    return declined("operands of different types");
                }
                let zero = self.constant("0".to_string(), Ty::Int(width));
                Ok(self.checked(Arith::Sub, width, zero, value, site))
            }
            Expr::If(condition, then, otherwise) => {
                let ty = self.hint(expr, &[]).or(want);
                let holds = self.value(condition, Some(Ty::Bool))?;
                let (a, b) = (self.block(&[]), self.block(&[]));
                self.end(Terminator::Branch {
                    condition: holds,
                    then: a,
                    otherwise: b,
                });
                self.at = a;
                let x = self.value(then, ty)?;
                let tx = self.ty(x).clone();
                let end = self.block(std::slice::from_ref(&tx));
                self.jump(end, vec![x])?;
                self.at = b;
                let y = self.value(otherwise, Some(tx))?;
                self.jump(end, vec![y])?;
                self.at = end;
                Ok(self.blocks[end.0].params[0])
            }
            Expr::Let(name, ty, value, rest, _) => {
                self.bind(name, ty.as_ref(), value)?;
                let out = self.value(rest, want);
                self.names.pop();
                out
            }
            Expr::Match(_, arms, _) => {
                let mut result = self.hint(expr, &[]).or(want);
                let mut end = None;
                for arm in arms {
                    let next = self.arm(arm)?;
                    let value = self.value(&arm.result, result)?;
                    let got = self.ty(value).clone();
                    let target = match end {
                        Some(end) => end,
                        None => *end.insert(self.block(std::slice::from_ref(&got))),
                    };
                    result = Some(got);
                    self.jump(target, vec![value])?;
                    self.at = next;
                }
                let Some(end) = end else {
                    return declined("a `match` without arms");
                };
                self.end(Terminator::Stop("no arm matches".to_string()));
                self.at = end;
                Ok(self.blocks[end.0].params[0])
            }
            Expr::Call(name, args, site) => self.call(name, args, site),
            other => declined(format!("{} here", what(other))),
        }
    }

    /// Fails unless `value` is a `Bool`.
    fn boolean(&self, value: Value) -> Result<(), Declined> {
        if *self.ty(value) == Ty::Bool {
            Ok(())
        } else {
            declined("operands of different types")
        }
    }

    /// Both operands, each lowered with `want`, when their types agree.
    fn operands(
        &mut self,
        left: &Expr,
        right: &Expr,
        want: &Ty,
    ) -> Result<(Value, Value), Declined> {
        let l = self.value(left, Some(want.clone()))?;
        let r = self.value(right, Some(want.clone()))?;
        if self.ty(l) != self.ty(r) {
            return declined("operands of different types");
        }
        Ok((l, r))
    }

    /// The place of `variant` among `owner`'s variants.
    fn place(&self, owner: &str, variant: &str) -> Result<usize, Declined> {
        self.program
            .enums
            .iter()
            .find(|e| e.name == owner)
            .and_then(|e| e.variants.iter().position(|v| v == variant))
            .ok_or_else(|| Declined(format!("`{owner}.{variant}`")))
    }

    fn checked(&mut self, arith: Arith, width: Width, l: Value, r: Value, site: &Site) -> Value {
        let message = format!("`{}` overflows `{}`", site.text, width.name());
        let op = Op::Checked {
            arith,
            width,
            message,
        };
        self.define(op, vec![l, r], Ty::Int(width))
    }

    fn binary(&mut self, op: Operator, left: &Expr, right: &Expr) -> Result<Value, Declined> {
        if op == Operator::In {
            return declined("`in` over a list");
        }
        let ty = self
            .hint(left, &[])
            .or_else(|| self.hint(right, &[]))
            .unwrap_or(Ty::Int(Width::I64));
        let (l, r) = self.operands(left, right, &ty)?;
        let operation = match op {
            Operator::And | Operator::Or | Operator::Implies => {
                self.boolean(l)?;
                match op {
                    Operator::And => Op::And,
                    Operator::Or => Op::Or,
                    _ => Op::Implies,
                }
            }
            Operator::Eq => Op::Compare("eq"),
            Operator::Ne => Op::Compare("ne"),
            _ => {
                scalar(self.ty(l).clone())?;
                Op::Compare(predicate(op, *self.ty(l) == Ty::Int(Width::U8))?)
            }
        };
        scalar(self.ty(l).clone())?;
        Ok(self.define(operation, vec![l, r], Ty::Bool))
    }

    /// A call that isn't a jump: it consumes its arguments and counts
    /// toward the calls running inside one another.
    fn call(
        &mut self,
        name: &str,
        args: &[(Option<String>, Expr)],
        site: &Site,
    ) -> Result<Value, Declined> {
        let Some((code, callee)) = self.callee(name) else {
            return declined(format!("`{name}` here"));
        };
        match callee.body {
            Body::Runtime => return declined(format!("a call of the runtime's `{name}`")),
            Body::Fold(_) => return declined("a `fold`"),
            Body::Expr(_) | Body::Decide(..) => {}
        }
        if args.len() != callee.params.len() {
            return declined("a call with a different number of arguments");
        }
        let mut values = Vec::new();
        for ((_, arg), (_, ty)) in args.iter().zip(&callee.params) {
            let want = scalar(lower_type(ty, self.program).map_err(Declined)?)?;
            let value = self.value(arg, Some(want.clone()))?;
            if *self.ty(value) != want {
                return declined("an argument of another type");
            }
            values.push(value);
        }
        let ret = scalar(lower_type(&callee.ret, self.program).map_err(Declined)?)?;
        let message = format!(
            "`{}` runs more than {MAX_DEPTH} calls inside one another",
            site.text
        );
        let op = Op::Call {
            code,
            arity: values.len(),
            message,
        };
        Ok(self.define(op, values, ret))
    }
}

fn width(site: &Site) -> Result<Width, Declined> {
    site.width.ok_or_else(|| Declined("Rat".to_string()))
}

/// The `icmp` predicate of an ordering.
fn predicate(op: Operator, unsigned: bool) -> Result<&'static str, Declined> {
    Ok(match (op, unsigned) {
        (Operator::Lt, false) => "slt",
        (Operator::Lt, true) => "ult",
        (Operator::Le, false) => "sle",
        (Operator::Le, true) => "ule",
        (Operator::Gt, false) => "sgt",
        (Operator::Gt, true) => "ugt",
        (Operator::Ge, false) => "sge",
        (Operator::Ge, true) => "uge",
        (Operator::Eq, _) => "eq",
        (Operator::Ne, _) => "ne",
        _ => return declined("an operator here"),
    })
}

/// What an expression this module doesn't lower is.
fn what(expr: &Expr) -> &'static str {
    match expr {
        Expr::Text(..) | Expr::Concat(..) | Expr::Decimal(..) | Expr::Slice(..) => "`Text`",
        Expr::StartsWith(..) | Expr::TextLength(..) => "`Text`",
        Expr::List(..) | Expr::Length(..) | Expr::Index(..) | Expr::Quantified(..) => "a list",
        Expr::Record(..) | Expr::Next(..) => "a record",
        Expr::Field(..) => "a field",
        Expr::Construct(..) => "a variant's fields",
        Expr::Rational(..) => "Rat",
        Expr::Keyed(..) => "maps and sets",
        Expr::Build(..) => "a value built from a list",
        Expr::Fold(..) => "a `fold`",
        _ => "an expression",
    }
}

#[cfg(test)]
mod tests {
    use super::{Declined, function, lower};
    use crate::native::counts::insert;
    use crate::native::flow::Terminator;
    use crate::native::ir::{Code, Route, route};
    use crate::native::ownership::verify;
    use crate::syntax::Program;

    fn program(source: &str) -> Program {
        let sources = crate::Sources::files(vec![("main.accord".into(), source.into())]);
        crate::package::program_of(&sources).expect("checks").0
    }

    fn index(program: &Program, name: &str) -> usize {
        program
            .functions
            .iter()
            .position(|f| f.name == name)
            .expect("declared")
    }

    #[test]
    fn a_self_tail_call_jumps_back_to_the_start() {
        let p = program(
            "fn tally(n: i64, acc: i64) -> i64 requires n >= 0 and acc >= 0 and n + acc <= 100 decreases n { if n == 0 { acc } else { tally(n: n - 1, acc: acc + 1) } }",
        );
        let flow = function(&p, Code::Function(index(&p, "tally"))).expect("lowered");
        let jumps: Vec<_> = flow
            .blocks
            .iter()
            .filter_map(|b| match &b.end {
                Terminator::Jump { target, args } => Some((*target, args.len())),
                _ => None,
            })
            .collect();
        assert_eq!(jumps, vec![(crate::native::flow::ENTRY, 2)], "{flow}");
        assert!(!flow.to_string().contains("call"), "{flow}");
        verify(&insert(flow)).expect("balanced");
    }

    #[test]
    fn a_checked_boundary_is_not_where_the_tail_call_jumps() {
        let p = program(
            "fn spread(a: i32, b: i32) -> i32 requires a > -10 and a < 10 decreases a + 10 { if a > 0 { spread(a: a - 1, b: b) } else { b } }",
        );
        let flow = lower(&p, Code::Function(index(&p, "spread")), true).expect("lowered");
        let text = flow.to_string();
        assert!(
            text.contains("stop \"the arguments break `requires a > -10 and a < 10`\""),
            "{text}"
        );
        let head = flow
            .blocks
            .iter()
            .find_map(|b| match &b.end {
                Terminator::Jump { target, args } if args.len() == 2 => Some(*target),
                _ => None,
            })
            .expect("a jump");
        assert_ne!(head, crate::native::flow::ENTRY, "{text}");
        let self_jumps = flow
            .blocks
            .iter()
            .filter(|b| matches!(&b.end, Terminator::Jump { target, .. } if *target == head))
            .count();
        assert_eq!(
            self_jumps, 2,
            "the boundary's jump and the tail call's: {text}"
        );
        verify(&insert(flow)).expect("balanced");
    }

    /// Each function of `conformance/native/<case>`, with the path that
    /// writes it and, for the emitter, why lowering declined it.
    fn paths(case: &str) -> Vec<String> {
        let path = format!(
            "{}/../../conformance/native/{case}/main.accord",
            env!("CARGO_MANIFEST_DIR")
        );
        let p = program(&std::fs::read_to_string(path).expect("the case"));
        (0..p.functions.len())
            .filter(|&at| !p.functions[at].spec)
            .map(|at| {
                let name = &p.functions[at].name;
                match (
                    route(&p, Code::Function(at)),
                    function(&p, Code::Function(at)),
                ) {
                    (Route::Flow(_), _) => format!("{name}: flow"),
                    (Route::Emitter, Err(Declined(why))) => format!("{name}: emitter, {why}"),
                    (Route::Emitter, Ok(_)) => panic!("{name}: lowered but not routed"),
                }
            })
            .collect()
    }

    #[test]
    fn functions_whose_values_are_all_scalars_take_the_new_path() {
        let main = "main: emitter, a value of type `List<Text>`";
        let cases: [(&str, &[&str]); 4] = [
            (
                "scalars",
                &[
                    "next: flow",
                    "wait: flow",
                    "cycle: flow",
                    "spread: flow",
                    main,
                ],
            ),
            (
                "operators",
                &[
                    "compare_u8: flow",
                    "compare_i32: flow",
                    "compare_i64: flow",
                    "compare_light: flow",
                    "connect: flow",
                    "arithmetic_u8: flow",
                    "arithmetic_i32: flow",
                    "arithmetic_i64: flow",
                    main,
                ],
            ),
            (
                "variants",
                &[
                    "area: emitter, a value of type `variant.0`",
                    "same: emitter, a value of type `variant.0`",
                    "before: emitter, a value of type `variant.0`",
                    "widest: emitter, a value of type `variant.0`",
                    "run: emitter, a value of type `variant.1`",
                    main,
                ],
            ),
            ("tail-million", &["tally: flow", main]),
        ];
        for (case, expected) in cases {
            assert_eq!(paths(case), expected, "{case}");
        }
    }

    #[test]
    fn a_function_holding_a_value_on_the_heap_is_declined() {
        let p = program("fn size(t: Text) -> i64 { 3 }");
        let refused = function(&p, Code::Function(index(&p, "size")));
        assert_eq!(refused, Err(Declined("a value of type `Text`".to_string())));
    }
}
