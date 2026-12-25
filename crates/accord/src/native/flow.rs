//! A function as native code will run it, with its control flow and its
//! reference counts written out: the form the ownership verifier checks
//! ([`super::ownership`]) before any LLVM is written.
//!
//! A function holds values, each of the backend's types ([`Ty`]) and each
//! defined once, either as a parameter of a block or by an instruction.
//! Its blocks take parameters where LLVM would take phi nodes. The first
//! block is the entry, and its parameters are the function's. A call a
//! function makes to itself in tail position is a jump back to it, or, in
//! a `main` whose `requires` the entry checks, to the block after the
//! check, which takes the same parameters.
//!
//! An instruction is an operation that defines a value from operands,
//! `retain v`, which makes one more owned reference to `v`, or `release v`,
//! which lets one go. Each operation states, for each operand, whether it
//! consumes one of the operand's owned references or only borrows the
//! operand while it runs, and whether the value it defines is owned or
//! borrowed from one of its operands, as a field read or an index load
//! borrows from its record or list. A block ends in exactly one
//! terminator: a jump, which consumes its arguments into the target's
//! parameters; a branch on a `Bool`; a return, which consumes its value;
//! a stop, which ends the run as `accord_stop` does, so no reference
//! needs letting go after it; or a refusal, which ends the run as a stop
//! does, naming what a `fold` read that its event or step doesn't admit.
//!
//! Whether a value holds a reference to count is decided once, when the
//! value is made, from its type and the program ([`super::ir::counted`]),
//! and kept with the value. The verifier ignores values that hold none.

use std::fmt;

use super::ir::Ty;

/// A value of a function, by its place in [`Function::values`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Value(pub(crate) usize);

/// A block of a function, by its place in [`Function::blocks`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Block(pub(crate) usize);

/// The entry block, whose parameters are the function's.
pub(crate) const ENTRY: Block = Block(0);

/// What a function knows of one of its values.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ValueInfo {
    pub(crate) ty: Ty,
    /// Whether it holds a reference to count: it lives on the heap or holds
    /// such a value among its fields.
    pub(crate) counted: bool,
}

/// How an operation uses one of its operands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Use {
    /// Takes one of the operand's owned references: the operation lets it
    /// go, or keeps it in the value it makes.
    Consume,
    /// Reads the operand while it runs; the caller keeps its reference.
    Borrow,
}

/// Whether the value an operation defines comes with its own reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gives {
    /// A new reference, which someone must consume.
    Owned,
    /// No reference of its own: the value lives inside the operand at this
    /// place, and is valid while that operand is.
    BorrowedFrom(usize),
}

/// What an operation does to the references of its operands and result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Signature {
    /// One use for each operand, in order.
    pub(crate) operands: Vec<Use>,
    pub(crate) result: Gives,
}

/// An operation of the IR: what it computes is its own; what it does to
/// references is its signature.
pub(crate) trait Operation: fmt::Display {
    fn signature(&self) -> Signature;
}

/// One step of a block.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Instruction<O> {
    /// `value = op(operands)`.
    Define {
        value: Value,
        op: O,
        operands: Vec<Value>,
    },
    /// One more owned reference to the value.
    Retain(Value),
    /// One owned reference to the value let go.
    Release(Value),
}

/// How a block ends.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Terminator {
    /// Continue at `target`, its parameters taking `args`' references.
    Jump { target: Block, args: Vec<Value> },
    /// Continue at `then` if `condition` holds, else at `otherwise`. Neither
    /// takes parameters: every reference held flows into both.
    Branch {
        condition: Value,
        then: Block,
        otherwise: Block,
    },
    /// Return the value, handing its reference to the caller.
    Return(Value),
    /// End the run with the message, as `accord_stop` does.
    Stop(String),
    /// End the run as `accord_refused` does: what the `fold` running this
    /// traversal read, its `noun` number `read`, breaks the `requires`
    /// `rest` names. Only a `fold`'s traversal, which is given the `fold`
    /// as written, ends a block this way.
    Refused {
        read: Value,
        noun: String,
        rest: String,
    },
}

/// A block: its parameters, its instructions, and how it ends.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BlockData<O> {
    pub(crate) params: Vec<Value>,
    pub(crate) instructions: Vec<Instruction<O>>,
    pub(crate) end: Terminator,
}

/// A function: its values, and its blocks, the entry first.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Function<O> {
    pub(crate) name: String,
    pub(crate) result: Ty,
    pub(crate) values: Vec<ValueInfo>,
    pub(crate) blocks: Vec<BlockData<O>>,
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "%{}", self.0)
    }
}

impl fmt::Display for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "b{}", self.0)
    }
}

/// The type as the text form writes it.
pub(crate) fn type_name(ty: &Ty) -> String {
    match ty {
        Ty::Bool => "Bool".to_string(),
        Ty::Int(width) => width.name().to_string(),
        Ty::Enum => "enum".to_string(),
        Ty::Record(index) => format!("record.{index}"),
        Ty::Variant(index) => format!("variant.{index}"),
        Ty::Text => "Text".to_string(),
        Ty::Bytes => "Bytes".to_string(),
        Ty::List(element) => format!("List<{}>", type_name(element)),
        Ty::Map(key, None) => format!("Set<{}>", type_name(key)),
        Ty::Map(key, Some(value)) => format!("Map<{}, {}>", type_name(key), type_name(value)),
        Ty::Chunks => "chunks".to_string(),
        Ty::Items => "items".to_string(),
        Ty::Database => "database".to_string(),
        Ty::ListBuilder(element) => format!("ListBuilder<{}>", type_name(element)),
        Ty::VecBuilder(element) => format!("VecBuilder<{}>", type_name(element)),
        Ty::PairBuilder(key) => format!("PairBuilder<{}>", type_name(key)),
        Ty::Rat => "Rat".to_string(),
        Ty::RatSum => "RatSum".to_string(),
    }
}

impl<O: Operation> Function<O> {
    fn typed(&self, value: Value) -> String {
        match self.values.get(value.0) {
            Some(info) => format!("{value}: {}", type_name(&info.ty)),
            None => format!("{value}: ?"),
        }
    }

    fn list(values: &[Value]) -> String {
        values
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn write_define(
        &self,
        f: &mut fmt::Formatter<'_>,
        value: Value,
        op: &O,
        operands: &[Value],
    ) -> fmt::Result {
        let signature = op.signature();
        write!(f, "  {} = {op}", self.typed(value))?;
        for (at, operand) in operands.iter().enumerate() {
            let mark = match signature.operands.get(at) {
                Some(Use::Consume) => "",
                Some(Use::Borrow) => "&",
                None => "?",
            };
            let separator = if at == 0 { " " } else { ", " };
            write!(f, "{separator}{mark}{operand}")?;
        }
        if let Gives::BorrowedFrom(at) = signature.result {
            match operands.get(at) {
                Some(source) => write!(f, " (borrows {source})")?,
                None => write!(f, " (borrows operand {at})")?,
            }
        }
        writeln!(f)
    }
}

/// The text form, for diagnostics and tests: `&` marks an operand an
/// operation borrows; an operand without it is consumed.
impl<O: Operation> fmt::Display for Function<O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "fn {} -> {} {{", self.name, type_name(&self.result))?;
        for (at, block) in self.blocks.iter().enumerate() {
            write!(f, "{}", Block(at))?;
            if !block.params.is_empty() {
                let params: Vec<String> = block.params.iter().map(|p| self.typed(*p)).collect();
                write!(f, "({})", params.join(", "))?;
            }
            writeln!(f, ":")?;
            for instruction in &block.instructions {
                match instruction {
                    Instruction::Define {
                        value,
                        op,
                        operands,
                    } => self.write_define(f, *value, op, operands)?,
                    Instruction::Retain(value) => writeln!(f, "  retain {value}")?,
                    Instruction::Release(value) => writeln!(f, "  release {value}")?,
                }
            }
            match &block.end {
                Terminator::Jump { target, args } if args.is_empty() => {
                    writeln!(f, "  jump {target}")?;
                }
                Terminator::Jump { target, args } => {
                    writeln!(f, "  jump {target}({})", Self::list(args))?;
                }
                Terminator::Branch {
                    condition,
                    then,
                    otherwise,
                } => writeln!(f, "  branch {condition}, {then}, {otherwise}")?,
                Terminator::Return(value) => writeln!(f, "  return {value}")?,
                Terminator::Stop(message) => writeln!(f, "  stop {message:?}")?,
                Terminator::Refused { read, noun, rest } => {
                    writeln!(f, "  refused {noun} {read} {rest:?}")?;
                }
            }
        }
        write!(f, "}}")
    }
}

/// Hand-built functions for the tests of this IR and its verifier.
#[cfg(test)]
pub(crate) mod testing {
    use std::fmt;

    use super::{
        BlockData, ENTRY, Function, Gives, Instruction, Operation, Signature, Terminator, Use,
        Value, ValueInfo,
    };
    use crate::native::ir::Ty;
    use crate::syntax::Width;

    /// Operations with the signatures the tests need.
    #[derive(Clone, Debug, PartialEq)]
    pub(crate) enum Op {
        /// A new `Text`, from nothing.
        Text,
        /// A `Bool` or an integer, from nothing.
        Constant,
        /// Joins two values, consuming both.
        Concat,
        /// The length of a value, borrowed.
        Length,
        /// A field of a record, borrowed from it.
        Field(usize),
        /// A call: consumes each of its arguments.
        Call(&'static str),
        /// A malformed operation, for the verifier's tests: it borrows its
        /// first operand and consumes its second, and its result claims to
        /// borrow from the second.
        Swallow,
        /// Creates a linear list builder.
        NewBuilder,
        /// Consumes a linear builder and an element, returning the next builder.
        PushBuilder,
        /// Consumes a linear builder, returning an owned list.
        FreezeBuilder,
    }

    impl fmt::Display for Op {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Op::Text => write!(f, "text"),
                Op::Constant => write!(f, "constant"),
                Op::Concat => write!(f, "concat"),
                Op::Length => write!(f, "length"),
                Op::Field(at) => write!(f, "field.{at}"),
                Op::Call(callee) => write!(f, "call {callee}"),
                Op::Swallow => write!(f, "swallow"),
                Op::NewBuilder => write!(f, "new_builder"),
                Op::PushBuilder => write!(f, "push_builder"),
                Op::FreezeBuilder => write!(f, "freeze_builder"),
            }
        }
    }

    impl Operation for Op {
        fn signature(&self) -> Signature {
            let (operands, result) = match self {
                Op::Text | Op::Constant => (vec![], Gives::Owned),
                Op::Concat => (vec![Use::Consume, Use::Consume], Gives::Owned),
                Op::Length => (vec![Use::Borrow], Gives::Owned),
                Op::Field(_) => (vec![Use::Borrow], Gives::BorrowedFrom(0)),
                // The tests' calls take two arguments.
                Op::Call(_) => (vec![Use::Consume, Use::Consume], Gives::Owned),
                Op::Swallow => (vec![Use::Borrow, Use::Consume], Gives::BorrowedFrom(1)),
                Op::NewBuilder => (vec![], Gives::Owned),
                Op::PushBuilder => (vec![Use::Consume, Use::Consume], Gives::Owned),
                Op::FreezeBuilder => (vec![Use::Consume], Gives::Owned),
            };
            Signature { operands, result }
        }
    }

    pub(crate) fn text() -> ValueInfo {
        ValueInfo {
            ty: Ty::Text,
            counted: true,
        }
    }

    pub(crate) fn int() -> ValueInfo {
        ValueInfo {
            ty: Ty::Int(Width::I64),
            counted: false,
        }
    }

    pub(crate) fn boolean() -> ValueInfo {
        ValueInfo {
            ty: Ty::Bool,
            counted: false,
        }
    }

    /// A record that holds a `Text`.
    pub(crate) fn record() -> ValueInfo {
        ValueInfo {
            ty: Ty::Record(0),
            counted: true,
        }
    }

    /// Builds a function a block at a time, starting in the entry.
    pub(crate) struct Builder {
        name: String,
        result: Ty,
        values: Vec<ValueInfo>,
        blocks: Vec<(Vec<Value>, Vec<Instruction<Op>>)>,
        ends: Vec<Option<Terminator>>,
        at: usize,
    }

    impl Builder {
        pub(crate) fn new(name: &str, result: ValueInfo) -> Self {
            Builder {
                name: name.to_string(),
                result: result.ty,
                values: Vec::new(),
                blocks: vec![(Vec::new(), Vec::new())],
                ends: vec![None],
                at: ENTRY.0,
            }
        }

        fn fresh(&mut self, info: ValueInfo) -> Value {
            self.values.push(info);
            Value(self.values.len() - 1)
        }

        /// A parameter of the function: one of the entry's.
        pub(crate) fn param(&mut self, info: ValueInfo) -> Value {
            let value = self.fresh(info);
            self.blocks[ENTRY.0].0.push(value);
            value
        }

        /// A new block with parameters of these types.
        pub(crate) fn block(&mut self, params: &[ValueInfo]) -> (super::Block, Vec<Value>) {
            let values: Vec<Value> = params.iter().map(|p| self.fresh(p.clone())).collect();
            self.blocks.push((values.clone(), Vec::new()));
            self.ends.push(None);
            (super::Block(self.blocks.len() - 1), values)
        }

        /// Writes the following instructions into `block`.
        pub(crate) fn at(&mut self, block: super::Block) {
            self.at = block.0;
        }

        pub(crate) fn op(&mut self, op: Op, operands: &[Value], info: ValueInfo) -> Value {
            let value = self.fresh(info);
            self.blocks[self.at].1.push(Instruction::Define {
                value,
                op,
                operands: operands.to_vec(),
            });
            value
        }

        pub(crate) fn retain(&mut self, value: Value) {
            self.blocks[self.at].1.push(Instruction::Retain(value));
        }

        pub(crate) fn release(&mut self, value: Value) {
            self.blocks[self.at].1.push(Instruction::Release(value));
        }

        pub(crate) fn end(&mut self, end: Terminator) {
            self.ends[self.at] = Some(end);
        }

        pub(crate) fn finish(self) -> Function<Op> {
            Function {
                name: self.name,
                result: self.result,
                values: self.values,
                blocks: self
                    .blocks
                    .into_iter()
                    .zip(self.ends)
                    .map(|((params, instructions), end)| BlockData {
                        params,
                        instructions,
                        end: end.expect("every block ends"),
                    })
                    .collect(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Terminator;
    use super::testing::{Builder, Op, boolean, int, record, text};

    #[test]
    fn the_text_form_marks_borrows_and_block_parameters() {
        let mut b = Builder::new("walk", int());
        let r = b.param(record());
        let n = b.param(int());
        let field = b.op(Op::Field(0), &[r], text());
        let length = b.op(Op::Length, &[field], int());
        let done = b.op(Op::Constant, &[], boolean());
        let (exit, _) = b.block(&[]);
        let (again, _) = b.block(&[]);
        b.end(Terminator::Branch {
            condition: done,
            then: exit,
            otherwise: again,
        });
        b.at(exit);
        b.release(r);
        b.end(Terminator::Return(length));
        b.at(again);
        b.end(Terminator::Jump {
            target: super::ENTRY,
            args: vec![r, n],
        });
        assert_eq!(
            b.finish().to_string(),
            "fn walk -> i64 {\n\
             b0(%0: record.0, %1: i64):\n  \
             %2: Text = field.0 &%0 (borrows %0)\n  \
             %3: i64 = length &%2\n  \
             %4: Bool = constant\n  \
             branch %4, b1, b2\n\
             b1:\n  \
             release %0\n  \
             return %3\n\
             b2:\n  \
             jump b0(%0, %1)\n\
             }"
        );
    }
}
