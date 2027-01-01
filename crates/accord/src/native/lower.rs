//! A checked function lowered to the IR of [`super::flow`]: `Bool`,
//! integers, enums, records, `Text`, `Bytes`, lists, maps and sets, built
//! with `if`, `let`, `match`, decision tables, quantifiers, `in`, calls to other
//! Accord functions and calls a function makes to itself in tail position,
//! calls of the runtime's `write_stdout`, `write_stdout_bytes`, `write_stderr`, `environment`,
//! `stdin_chunks`, `items`, `open_file`, `file_size`, `open_database`, `apply`
//! and `select`, the files and databases a function opens, and both kinds of
//! `fold` with their traversals.
//! [`function`] declines any other function with the first reason it met,
//! a construct native code doesn't build, and the line it is on.
//!
//! The IR evaluates as the interpreter does: left to right, both operands
//! of `and` and `or` included. Arithmetic is checked and stops on overflow
//! with the interpreter's words; an index is checked against its list's
//! length, a lookup against its map's keys, a slice against its text's, a
//! join against the longest `Text` and an insertion against the largest map; a call counts toward the calls running inside one another and
//! stops beyond [`MAX_DEPTH`]. Each check is part of its operation, which
//! stops the run as `accord_stop` does. A call a function makes to itself
//! in tail position is a jump back to its start, and counts nothing.
//! `main`'s `requires` is checked first, in the entry block, which the jump
//! doesn't come back to; a decision table with no row that holds, and a
//! `match` with no arm that holds, stop with "no row matches" and "no arm
//! matches".
//!
//! A function that may open files takes where they start on entry and
//! closes those still open before it returns; one that calls `items` or
//! `open_database` does the same with the inputs it splits or the databases it
//! opens. A call it makes to itself in tail
//! position carries those marks on when a parameter can carry an open
//! input on, and otherwise closes them and marks afresh. A call of
//! the runtime borrows its arguments and counts no call. A `fold` is a
//! call of its traversal, which counts no call either and is given the
//! `fold` as written. A traversal is a loop: for a machine, the init on
//! its arguments, then each chunk the runtime reads checked against the
//! event's `requires` and given to the event, with the calls inside one
//! another counted from 0 and stops naming the `fold`; for a step, each
//! item or chunk checked against the step's `requires` and given to the step, a
//! call that counts, until `until` holds of the state it gave. Either ends
//! `Ended` at the input's end and `Interrupted` with the runtime's reason
//! when a read fails; an input its event or step doesn't admit ends the
//! run, naming what was read.
//!
//! What an operation does to references is its signature: a call consumes
//! its arguments, and a list, a record or a variant consumes the values it
//! is built from; an insertion consumes the key and the value and borrows
//! the map or set; every other operation borrows its operands. A field read,
//! an element read and a lookup borrow from the value they read, which stays alive
//! while they are used; every other result is owned. `all`, `any` and
//! `count` are a loop over the list's indices that evaluates the condition
//! for every element, as the interpreter does; `in` compares every element
//! within one operation. A `match` arm reads its variant's fields from the
//! value matched, as the checker writes them.

use std::fmt;

use super::flow::{
    Block, BlockData, ENTRY, Function as Flow, Gives, Instruction, Operation, Signature,
    Terminator, Use, Value, ValueInfo, type_name,
};
use super::ir::{Code, Ty, counted, elements, lower as lower_type, offset, state_type};
use super::ownership::{Fault, FaultKind};
use crate::check::{body_callees, holds_handle, owns_files};
use crate::syntax::{
    Arith, Arm, Body, Build, ClauseKind, ENDED, Expr, Feed, Form, Function, INTERRUPTED, ITEM,
    Keyed, MAX_DEPTH, Op as Operator, Owner, Program, Quantifier, Range, Role, STATE, Site,
    Stepped, Traversal, Type, Width,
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
        origin: usize,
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
    /// A `Text` literal: a constant on the heap whose count is 0, which
    /// counting leaves as it is.
    Text(String),
    /// The second `Text` after the first; stops with `message` when the
    /// result is longer than a `Text` holds.
    Concat {
        message: String,
    },
    /// An integer's decimal `Text`.
    Decimal,
    /// The code points of a `Text` from the second operand up to the
    /// third, or, without a third (`to` false), the one at the second;
    /// stops with `message` when a bound is out of range.
    Slice {
        message: String,
        to: bool,
    },
    /// Whether the first `Text` begins with the second.
    StartsWith,
    /// How many elements a `Text`, `Bytes` or list holds, or keys a map or
    /// set.
    Length,
    /// The element of a list or `Bytes` at the index, borrowed from it.
    /// With a `message`, the index is checked against the length first and
    /// the run stops when it is out of range; without one, the index is
    /// below the length by construction. Of a map, the value at the key,
    /// always with a `message`, which the run stops with when the map
    /// doesn't hold the key.
    Index {
        origin: usize,
        message: Option<String>,
    },
    /// The map or set, the first operand, with the key, and for a map the
    /// value (`value`), after it. The run stops with `message` when the
    /// result holds more than a map holds.
    Insert {
        message: String,
        value: bool,
    },
    /// The keys of a map or set in the built-in order, as a new list or
    /// `Bytes`.
    Keys,
    /// A new list or `Bytes` of its `arity` operands.
    List {
        arity: usize,
    },
    /// A record of its `arity` operands, its fields in order.
    Record {
        arity: usize,
    },
    /// A value of an enum with fields: the variant at `place`, each operand
    /// a field at its place in the enum's struct.
    Variant {
        place: usize,
        offsets: Vec<usize>,
    },
    /// The element at this place of a record's or an enum with fields'
    /// struct, borrowed from it: an enum's place 0 is its variant's place.
    Field(usize),
    /// Two values of a record, an enum with fields, a `Text`, `Bytes`, a
    /// list, a map or a set compared in the built-in order: `==`, `!=`, `<`,
    /// `<=`, `>` or `>=`.
    Order(Operator),
    /// Whether the list, `Bytes`, map or set (the second operand) holds the
    /// first, a map as a key.
    Member,
    /// An index plus one, below a length so it can't overflow.
    Next,
    /// A tally plus one if the condition, the second operand, holds.
    Tally,
    /// A call of one of the runtime's functions, which borrows its
    /// operands and runs no Accord code, so it doesn't count toward the
    /// calls inside one another.
    Runtime(Runtime),
    /// A call of a `fold`'s traversal, which takes `arity` arguments and
    /// consumes them, and the `fold` as written, which a stop inside it
    /// names. It runs the runtime's loop, which doesn't count toward the
    /// calls inside one another, as in the interpreter.
    Fold {
        code: Code,
        arity: usize,
        text: String,
    },
    /// A call of a machine's init or event from a traversal, which takes
    /// `arity` arguments and consumes them, and counts nothing: the
    /// traversal started its machine's count of calls at 0.
    Run {
        code: Code,
        arity: usize,
    },
    /// The start of a traversal's machine: stops from here on name the
    /// `fold`, and the calls inside one another count from 0. Gives the
    /// count it replaced.
    Enter,
    /// The end of a traversal's machine, given the count [`Op::Enter`]
    /// gave, which it puts back: stops no longer name the `fold`.
    Leave,
    /// The next chunk of the `Chunks`, new `Bytes`; null at the input's
    /// end, or when it can't be read, which [`Op::Failure`] then gives.
    Chunk,
    /// The next item of the `Items`, item number the second operand of the
    /// traversal's `fold`, a new `Text`; null at the input's end, or when
    /// it can't be read, which [`Op::Failure`] then gives. An item that
    /// isn't a `Text` stops the run, naming the `fold`.
    Item,
    /// Why the traversal's last read failed, a new `Text`, or null when it
    /// didn't.
    Failure,
    /// Whether a `Text` or `Bytes` a read gave is null.
    Null,
    /// Where the files or databases opened, or the inputs split, from now
    /// on start.
    Mark(Handles),
    /// Closes the files or databases opened since the mark that are still
    /// open, or lets go of the inputs split since.
    Close(Handles),
    /// Allocates an exact-size linear list builder for `length` elements.
    ListNewExact,
    /// Writes an element at index `k` of a linear exact-size list builder.
    ListSetExact,
    /// Consumes a linear exact-size list builder, freezing it into a `List<T>`.
    ListFreezeExact,
    /// Allocates a growable linear scratch builder for filtered `for`.
    VecNew,
    /// Appends one element to a growable linear builder.
    VecPush,
    /// Consumes a growable linear builder, freezing it into an exact `List<T>`.
    VecFreeze,
    /// Allocates a growable linear `(key, u32 index)` builder for `sort`/`group`.
    PairsNew,
    /// Appends `(key, index)` to a linear pair builder.
    PairsPush,
    /// Consumes a linear pair builder, stably sorting and gathering into `List<T>`.
    PairsSort {
        by_index: bool,
    },
    /// Consumes a linear pair builder, stably sorting and grouping into `Map<K, List<T>>`.
    PairsGroup {
        by_index: bool,
    },
    /// `rat(n: i64) -> Rat`.
    RatFromInt,
    /// `ratio(num: i64, den: i64) -> Rat`.
    RatRatio,
    /// `parse_rat(text: Text) -> List<Rat>`.
    RatParse,
    /// `format_rat(value: Rat, places: i64) -> Text`.
    RatFormat,
    /// Unary `-` on `Rat`.
    RatNeg,
    /// `+`, `-`, `*`, `/` on `Rat`.
    RatArith(Arith),
    /// Allocates a linear coalesced binary-splitting accumulator for `sum` over `Rat`.
    RatSumNew,
    /// Pushes one borrowed `Rat` into a linear `RatSum` accumulator.
    RatSumPush,
    /// Consumes a linear `RatSum` accumulator, producing the exact `Rat` total.
    RatSumFinish,
}

/// What the runtime holds for a function until it returns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Handles {
    /// The files `open_file` opened.
    Files,
    /// The inputs `items` split.
    Items,
    /// The databases `open_database` opened.
    Databases,
}

impl Handles {
    /// As the runtime's functions that mark and release them name them.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Handles::Files => "files",
            Handles::Items => "items",
            Handles::Databases => "databases",
        }
    }
}

/// A function of the runtime's that native code calls, with where its
/// result's variants and fields sit.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Runtime {
    /// `write_stdout` or `write_stderr`, its symbol's name: whether the
    /// text was written.
    Write(&'static str),
    /// `Set(value)` at `set`, the value at `value`, or `Unset`.
    Environment {
        set: usize,
        unset: usize,
        value: usize,
    },
    /// `File(chunks)` at `file`, or `Missing(message)` with the reason.
    OpenFile {
        file: usize,
        missing: usize,
        chunks: usize,
        message: usize,
    },
    /// `Regular(bytes)` for a size, `Other` for -1 and `Unknown` for -2.
    FileSize {
        regular: usize,
        other: usize,
        unknown: usize,
        bytes: usize,
    },
    StdinChunks,
    /// The items of a `Chunks`, split at a byte, each up to a limit.
    Items,
    /// `write_file(path, content)` or `write_stdout_bytes(bytes)`, its
    /// symbol's name -> `Written` | `WriteFailed(message)`.
    WriteBytes {
        name: &'static str,
        written: usize,
        failed: usize,
        message: usize,
    },
    /// `make_dir(path)` -> `Created` | `CreateFailed`.
    MakeDir {
        created: usize,
        failed: usize,
    },
    /// `remove_dir(path)` -> `Deleted` | `DeleteFailed`.
    RemoveDir {
        deleted: usize,
        failed: usize,
    },
    /// `temp_dir(prefix)` -> `Ready(path)` | `TempFailed`.
    TempDir {
        ready: usize,
        failed: usize,
        path: usize,
    },
    /// `list_dir(path)` -> `Entries(names)` | `Missing` | `ListFailed`.
    ListDir {
        entries: usize,
        missing: usize,
        failed: usize,
        names: usize,
    },
    /// `utf8(text)` -> `Bytes`.
    Utf8,
    /// `sha256(bytes)` -> `Text`.
    Sha256,
    /// `run_process(program, args, cwd, timeout_ms)` -> `ProcessResult`.
    RunProcess {
        exited: usize,
        launch_failed: usize,
        timed_out: usize,
        decode_failed: usize,
        capture_failed: usize,
        code: usize,
        output: usize,
        errors: usize,
    },
    /// `open_database(path)` -> `Connected(db)` | `NotOpened(error)`.
    OpenDatabase(Answer),
    /// `apply(db, statements)` -> `Committed(changes)` | `RolledBack(error)`.
    Apply(Answer),
    /// `select(db, query, limit)` -> `Rows(rows)` | `TooMany`, at `many` |
    /// `QueryFailed(error)`.
    Select {
        answer: Answer,
        many: usize,
    },
}

/// Where the variants a database's operation gives, and their one field
/// each, sit: the value it gives, or its `DatabaseError`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Answer {
    pub(crate) given: usize,
    pub(crate) value: usize,
    pub(crate) failed: usize,
    pub(crate) error: usize,
}

impl Runtime {
    fn name(&self) -> &'static str {
        match self {
            Runtime::Write(name) => name,
            Runtime::Environment { .. } => "environment",
            Runtime::OpenFile { .. } => "open_file",
            Runtime::FileSize { .. } => "file_size",
            Runtime::StdinChunks => "stdin_chunks",
            Runtime::Items => "items",
            Runtime::WriteBytes { name, .. } => name,
            Runtime::MakeDir { .. } => "make_dir",
            Runtime::RemoveDir { .. } => "remove_dir",
            Runtime::TempDir { .. } => "temp_dir",
            Runtime::ListDir { .. } => "list_dir",
            Runtime::Utf8 => "utf8",
            Runtime::Sha256 => "sha256",
            Runtime::RunProcess { .. } => "run_process",
            Runtime::OpenDatabase(_) => "open_database",
            Runtime::Apply(_) => "apply",
            Runtime::Select { .. } => "select",
        }
    }
}

fn relation(op: Operator) -> &'static str {
    match op {
        Operator::Eq => "eq",
        Operator::Ne => "ne",
        Operator::Lt => "lt",
        Operator::Le => "le",
        Operator::Gt => "gt",
        Operator::Ge => "ge",
        Operator::And | Operator::Or | Operator::Implies | Operator::In => "?",
    }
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
            Op::Text(text) => write!(f, "text {text:?}"),
            Op::Concat { .. } => write!(f, "concat"),
            Op::Decimal => write!(f, "decimal"),
            Op::Slice { .. } => write!(f, "slice"),
            Op::StartsWith => write!(f, "starts_with"),
            Op::Length => write!(f, "length"),
            Op::Index {
                message: Some(_), ..
            } => write!(f, "index"),
            Op::Index { message: None, .. } => write!(f, "element"),
            Op::Insert { .. } => write!(f, "insert"),
            Op::Keys => write!(f, "keys"),
            Op::List { .. } => write!(f, "list"),
            Op::Record { .. } => write!(f, "record"),
            Op::Variant { place, .. } => write!(f, "variant.{place}"),
            Op::Field(at) => write!(f, "field.{at}"),
            Op::Order(op) => write!(f, "order.{}", relation(*op)),
            Op::Member => write!(f, "in"),
            Op::Next => write!(f, "next"),
            Op::Tally => write!(f, "tally"),
            Op::Runtime(runtime) => write!(f, "runtime {}", runtime.name()),
            Op::Fold { code, .. } => write!(f, "fold {}", code.symbol()),
            Op::Run { code, .. } => write!(f, "run {}", code.symbol()),
            Op::Enter => write!(f, "enter"),
            Op::Leave => write!(f, "leave"),
            Op::Chunk => write!(f, "chunk"),
            Op::Item => write!(f, "item"),
            Op::Failure => write!(f, "failure"),
            Op::Null => write!(f, "null"),
            Op::Mark(handles) => write!(f, "mark {}", handles.name()),
            Op::Close(handles) => write!(f, "close {}", handles.name()),
            Op::ListNewExact => write!(f, "list_new_exact"),
            Op::ListSetExact => write!(f, "list_set_exact"),
            Op::ListFreezeExact => write!(f, "list_freeze_exact"),
            Op::VecNew => write!(f, "vec_new"),
            Op::VecPush => write!(f, "vec_push"),
            Op::VecFreeze => write!(f, "vec_freeze"),
            Op::PairsNew => write!(f, "pairs_new"),
            Op::PairsPush => write!(f, "pairs_push"),
            Op::PairsSort { .. } => write!(f, "pairs_sort"),
            Op::PairsGroup { .. } => write!(f, "pairs_group"),
            Op::RatFromInt => write!(f, "rat"),
            Op::RatRatio => write!(f, "ratio"),
            Op::RatParse => write!(f, "parse_rat"),
            Op::RatFormat => write!(f, "format_rat"),
            Op::RatNeg => write!(f, "rat.neg"),
            Op::RatArith(arith) => {
                let op = match arith {
                    Arith::Add => "add",
                    Arith::Sub => "sub",
                    Arith::Mul => "mul",
                    Arith::Div => "div",
                };
                write!(f, "rat.{op}")
            }
            Op::RatSumNew => write!(f, "rat_sum_new"),
            Op::RatSumPush => write!(f, "rat_sum_push"),
            Op::RatSumFinish => write!(f, "rat_sum_finish"),
        }
    }
}

/// A call of an Accord function, a traversal, an init or an event consumes
/// its arguments, and a list, a record or a variant the values it is built
/// from; an insertion borrows the map or set and consumes the rest; every
/// other operation, the runtime's functions included, borrows its operands.
/// A field, an element or a value looked up borrows from what it is read from;
/// every other result is owned.
impl Operation for Op {
    fn signature(&self) -> Signature {
        let (operands, result) = match self {
            Op::Constant(_)
            | Op::Text(_)
            | Op::Enter
            | Op::Failure
            | Op::Mark(_)
            | Op::VecNew
            | Op::PairsNew
            | Op::RatSumNew
            | Op::Runtime(Runtime::StdinChunks) => (Vec::new(), Gives::Owned),
            Op::Not
            | Op::Decimal
            | Op::Length
            | Op::Keys
            | Op::Next
            | Op::Leave
            | Op::Chunk
            | Op::Null
            | Op::Close(_)
            | Op::ListNewExact
            | Op::RatFromInt
            | Op::RatParse
            | Op::RatNeg => (vec![Use::Borrow], Gives::Owned),
            Op::ListFreezeExact | Op::VecFreeze | Op::RatSumFinish => {
                (vec![Use::Consume], Gives::Owned)
            }
            Op::VecPush => (vec![Use::Consume, Use::Consume], Gives::Owned),
            Op::RatSumPush => (vec![Use::Consume, Use::Borrow], Gives::Owned),
            Op::RatRatio | Op::RatFormat | Op::RatArith(_) => {
                (vec![Use::Borrow, Use::Borrow], Gives::Owned)
            }
            Op::ListSetExact => (vec![Use::Consume, Use::Borrow, Use::Consume], Gives::Owned),
            Op::PairsPush => (vec![Use::Consume, Use::Consume, Use::Borrow], Gives::Owned),
            Op::PairsSort { by_index } | Op::PairsGroup { by_index } => {
                let operands = if *by_index {
                    vec![Use::Consume]
                } else {
                    vec![Use::Consume, Use::Borrow]
                };
                (operands, Gives::Owned)
            }
            Op::Runtime(Runtime::WriteBytes {
                name: "write_file", ..
            })
            | Op::Runtime(Runtime::Apply(_))
            | Op::Item => (vec![Use::Borrow, Use::Borrow], Gives::Owned),
            Op::Runtime(Runtime::Items | Runtime::Select { .. }) => {
                (vec![Use::Borrow; 3], Gives::Owned)
            }
            Op::Runtime(Runtime::RunProcess { .. }) => (vec![Use::Borrow; 4], Gives::Owned),
            Op::Runtime(_) => (vec![Use::Borrow], Gives::Owned),
            Op::Fold { arity, .. } | Op::Run { arity, .. } => {
                (vec![Use::Consume; *arity], Gives::Owned)
            }
            Op::And
            | Op::Or
            | Op::Implies
            | Op::Compare(_)
            | Op::Checked { .. }
            | Op::Concat { .. }
            | Op::StartsWith
            | Op::Order(_)
            | Op::Member
            | Op::Tally => (vec![Use::Borrow, Use::Borrow], Gives::Owned),
            Op::Slice { to, .. } => {
                let operands = if *to { 3 } else { 2 };
                (vec![Use::Borrow; operands], Gives::Owned)
            }
            Op::Index { .. } => (vec![Use::Borrow, Use::Borrow], Gives::BorrowedFrom(0)),
            Op::Insert { value, .. } => {
                let mut operands = vec![Use::Consume, Use::Consume];
                operands.extend(value.then_some(Use::Consume));
                (operands, Gives::Owned)
            }
            Op::Field(_) => (vec![Use::Borrow], Gives::BorrowedFrom(0)),
            Op::Call { arity, .. } | Op::List { arity } | Op::Record { arity } => {
                (vec![Use::Consume; *arity], Gives::Owned)
            }
            Op::Variant { offsets, .. } => (vec![Use::Consume; offsets.len()], Gives::Owned),
        };
        Signature { operands, result }
    }
}

/// Checks that each operation's result comes from where `signature` says,
/// against the types of its operands: a value read out of a record, a
/// variant, a list, `Bytes` or a map borrows from an operand that holds a value of
/// its type at the place read, and every other result is a new one.
pub(crate) fn origins(
    function: &Flow<Op>,
    program: &Program,
    signature: impl Fn(&Op) -> Signature,
) -> Result<(), Fault> {
    for (at, block) in function.blocks.iter().enumerate() {
        for instruction in &block.instructions {
            let Instruction::Define {
                value,
                op,
                operands,
            } = instruction
            else {
                continue;
            };
            let read = matches!(op, Op::Field(_) | Op::Index { .. });
            let kind = match signature(op).result {
                Gives::Owned if read => FaultKind::OwnsRead,
                Gives::Owned => continue,
                Gives::BorrowedFrom(source) => match operands.get(source) {
                    None => FaultKind::UnknownSource(source),
                    Some(from) => {
                        let held = op.reads(&function.values[from.0].ty, program);
                        if held.as_ref() == Some(&function.values[value.0].ty) {
                            continue;
                        }
                        FaultKind::BorrowsUnrelated(source)
                    }
                },
            };
            return Err(Fault {
                function: function.name.clone(),
                block: Block(at),
                value: Some(*value),
                kind,
            });
        }
    }
    Ok(())
}

impl Op {
    /// The type of what the operation reads out of a value of type `ty`, if
    /// it reads anything out of one.
    fn reads(&self, ty: &Ty, program: &Program) -> Option<Ty> {
        match (self, ty) {
            (Op::Field(at), Ty::Record(_) | Ty::Variant(_)) => {
                elements(ty, program).into_iter().nth(*at)
            }
            (Op::Index { .. }, Ty::Bytes | Ty::List(_)) => ty.items(),
            (Op::Index { .. }, Ty::Map(_, value)) => value.as_deref().cloned(),
            _ => None,
        }
    }
}

/// Why a function isn't lowered: a construct native code doesn't build,
/// and the line of the function's file it is on. `what` completes "native
/// code doesn't build … yet".
///
/// That is the function's own reason. `calls` are the functions it calls
/// before that construct, in evaluation order. A build reaches each of
/// them first and builds it, as a call does, so one of them that native
/// code doesn't build is what the build is refused for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Declined {
    pub(crate) line: usize,
    pub(crate) what: String,
    pub(crate) calls: Vec<Code>,
}

fn declined<T>(line: usize, what: impl Into<String>) -> Result<T, Declined> {
    Err(unlowered(line)(what.into()))
}

/// A decline on `line` for what [`lower_type`] or [`state_type`] says.
fn unlowered(line: usize) -> impl Fn(String) -> Declined {
    move |what| Declined {
        line,
        what,
        calls: Vec::new(),
    }
}

/// `ty` lowered, unless native code doesn't hold it, which is declined on
/// `line`.
fn typed(ty: &Type, program: &Program, line: usize) -> Result<Ty, Declined> {
    lower_type(ty, program).map_err(unlowered(line))
}

/// `code` lowered, if it uses only the constructs this module lowers;
/// otherwise the first construct it meets that native code doesn't build,
/// and where. Where an expression gives no line, the function's own line
/// is given.
///
/// Lowering checks what the checker has already settled: that operands
/// agree in type, that a call has its callee's arguments, that a record or
/// a variant has its fields. A checked program that breaks one is a fault
/// of the compiler, not a construct native code doesn't build: it panics,
/// naming the function, and the build stops with exit code 101 before it
/// writes anything.
pub(crate) fn function(program: &Program, code: Code) -> Result<Flow<Op>, Declined> {
    let (function, _) = code.of(program);
    let boundary = crate::run::is_main(function)
        && function
            .clauses
            .iter()
            .any(|c| c.kind == ClauseKind::Requires);
    lower(program, code, boundary).map_err(|declined| Declined {
        line: if declined.line == 0 {
            function.line
        } else {
            declined.line
        },
        ..declined
    })
}

/// [`function`], checking the function's `requires` on entry when
/// `boundary` holds.
fn lower(program: &Program, code: Code, boundary: bool) -> Result<Flow<Op>, Declined> {
    let (function, machine) = code.of(program);
    if matches!(function.body, Body::Runtime) {
        return declined(function.line, "the runtime's functions");
    }
    // An init's or an event's value is its machine's state.
    let ret = match (machine, function.machine) {
        (Some(machine), Some(member)) if member.role != Role::Observer => {
            state_type(program, machine).map_err(unlowered(function.line))?
        }
        _ => typed(&function.ret, program, function.line)?,
    };
    let mut lowering = Lowering {
        program,
        function,
        machine,
        ret,
        values: Vec::new(),
        blocks: vec![Draft::default()],
        at: ENTRY,
        names: Vec::new(),
        head: ENTRY,
        owned: None,
        calls: Vec::new(),
    };
    match build(&mut lowering, boundary) {
        Ok(()) => Ok(lowering.finish()),
        Err(declined) => Err(Declined {
            calls: lowering.calls,
            ..declined
        }),
    }
}

/// The function's parameters, its `requires` when `boundary` holds, the
/// files and items it owns and its body, lowered into `lowering`'s blocks.
fn build(lowering: &mut Lowering, boundary: bool) -> Result<(), Declined> {
    let (program, function) = (lowering.program, lowering.function);
    let mut params = Vec::new();
    for (name, ty) in &function.params {
        let ty = typed(ty, program, function.line)?;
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
            lowering.boolean(holds);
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
    }
    // A function that may open files owns them: it takes where they start
    // on entry, and closes those still open when it returns. A call it
    // makes to itself in tail position carries the mark on, after closing
    // them and marking afresh when no parameter can carry one of them on.
    // A function that calls `items` owns the inputs it splits alike, and one
    // that calls `open_database` the databases it opens.
    let mut owned = Vec::new();
    if owns_files(function) {
        owned.push(Handles::Files);
    }
    if calls_runtime(program, function, "items") {
        owned.push(Handles::Items);
    }
    if calls_runtime(program, function, "open_database") {
        owned.push(Handles::Databases);
    }
    if boundary || !owned.is_empty() {
        let mut types: Vec<Ty> = params
            .iter()
            .map(|p| lowering.values[p.0].ty.clone())
            .collect();
        for handles in &owned {
            params.push(lowering.mark(*handles));
            types.push(Ty::Int(Width::I64));
        }
        let head = lowering.block(&types);
        lowering.end(Terminator::Jump {
            target: head,
            args: params,
        });
        lowering.head = head;
        lowering.at = head;
        let fresh = lowering.blocks[head.0].params.clone();
        for ((_, value), param) in lowering.names.iter_mut().zip(&fresh) {
            *value = *param;
        }
        if !owned.is_empty() {
            let carries = function
                .params
                .iter()
                .any(|(_, ty)| holds_handle(ty, &program.enums, &program.records));
            let marks = fresh[function.params.len()..].iter().copied();
            lowering.owned = Some(Owned {
                marks: owned.into_iter().zip(marks).collect(),
                closes: !carries,
            });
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
                        lowering.boolean(holds);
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
        Body::Fold(traversal) => match &**traversal {
            Traversal::Machine(feed) => lowering.traverse(feed)?,
            Traversal::State(stepped) => lowering.thread(stepped)?,
        },
        Body::Runtime => unreachable!("declined above"),
    }
    Ok(())
}

/// Whether `function`'s body calls the runtime's function `name`.
fn calls_runtime(program: &Program, function: &Function, name: &str) -> bool {
    program
        .functions
        .iter()
        .any(|f| f.name == name && matches!(f.body, Body::Runtime))
        && body_callees(function).iter().any(|callee| callee == name)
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
    /// For a function that may open files or a database or splits an input,
    /// where they start.
    owned: Option<Owned>,
    /// The functions it calls, each once, in the order evaluation reaches
    /// them: [`Declined::calls`].
    calls: Vec<Code>,
}

/// Where the files a function may open and the inputs it splits start, the
/// value of each `mark`, in the order the head takes them after the
/// parameters, and whether a call it makes to itself in tail position
/// closes them, since no parameter can carry one of them on.
#[derive(Clone)]
struct Owned {
    marks: Vec<(Handles, Value)>,
    closes: bool,
}

/// Where the variants a traversal gives, and their fields, sit: `Ended`
/// with its state, or `Interrupted` with its state and message.
struct Outcomes {
    ended: usize,
    ended_state: usize,
    interrupted: usize,
    interrupted_state: usize,
    message: usize,
}

impl<'a> Lowering<'a> {
    /// Where the `handles` the runtime gives from now on start.
    fn mark(&mut self, handles: Handles) -> Value {
        self.define(Op::Mark(handles), Vec::new(), Ty::Int(Width::I64))
    }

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

    /// Notes that evaluation reaches a call of `code` here.
    fn reach(&mut self, code: Code) {
        if !self.calls.contains(&code) {
            self.calls.push(code);
        }
    }

    fn constant(&mut self, text: String, ty: Ty) -> Value {
        self.define(Op::Constant(text), Vec::new(), ty)
    }

    fn end(&mut self, end: Terminator) {
        self.blocks[self.at.0].end = Some(end);
    }

    /// Jumps to `target`, whose parameters take `args`, when their types
    /// agree.
    fn jump(&mut self, target: Block, args: Vec<Value>) {
        let params = &self.blocks[target.0].params;
        let agree = params.len() == args.len()
            && params
                .iter()
                .zip(&args)
                .all(|(p, a)| self.values[p.0].ty == self.values[a.0].ty);
        if !agree {
            self.fault("values of different types joined");
        }
        self.end(Terminator::Jump { target, args });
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

    /// The type of a list of `element`, `Bytes` for `u8`, written on
    /// `line`.
    fn list_type(&self, element: &Type, line: usize) -> Result<Ty, Declined> {
        match typed(element, self.program, line)? {
            Ty::Int(Width::U8) => Ok(Ty::Bytes),
            element => Ok(Ty::List(Box::new(element))),
        }
    }

    /// Where the field a [`Expr::Field`] reads sits in its struct, and its
    /// type.
    fn field(&self, owner: Option<&Owner>, field: &str) -> Option<(usize, Ty)> {
        let program = self.program;
        match owner? {
            Owner::Record(name) => {
                let record = program.records.iter().find(|r| r.name == *name)?;
                let at = record.fields.iter().position(|(f, _)| f == field)?;
                Some((at, lower_type(&record.fields[at].1, program).ok()?))
            }
            Owner::Variant(owner, variant) => {
                let e = program.enums.iter().position(|e| e.name == *owner)?;
                let at = offset(program, e, variant, field)?;
                let ty = program.enums[e]
                    .fields_of(variant)
                    .iter()
                    .find(|(f, _)| f == field)?;
                Some((at, lower_type(&ty.1, program).ok()?))
            }
        }
    }

    /// The type of `expr` where it has one of its own; an integer literal
    /// takes the type of what it meets.
    fn hint(&self, expr: &Expr, names: &[(String, Option<Ty>)]) -> Option<Ty> {
        let program = self.program;
        match expr {
            Expr::Bool(_)
            | Expr::Not(_)
            | Expr::Binary(..)
            | Expr::Order(..)
            | Expr::Is(..)
            | Expr::StartsWith(..)
            | Expr::Quantified(Quantifier::All | Quantifier::Any, ..) => Some(Ty::Bool),
            Expr::Quantified(Quantifier::Count, ..) | Expr::Length(..) | Expr::TextLength(..) => {
                Some(Ty::Int(Width::I64))
            }
            Expr::Text(..) | Expr::Concat(..) | Expr::Decimal(..) | Expr::Slice(..) => {
                Some(Ty::Text)
            }
            Expr::List(_, Some(element), line) => self.list_type(element, *line).ok(),
            Expr::Index(list, ..) => self.hint(list, names).and_then(|list| list.items()),
            Expr::Keyed(keyed, _, ordered, site) => {
                self.keyed_type(*keyed, &ordered.ty, site.line).ok()
            }
            Expr::Build(build) => build.built().and_then(|ty| lower_type(&ty, program).ok()),
            Expr::Variant(owner, ..) | Expr::Construct(owner, ..) => {
                lower_type(&Type::Enum(owner.clone()), program).ok()
            }
            Expr::Record(name, ..) => lower_type(&Type::Record(name.clone()), program).ok(),
            Expr::Next(..) => self
                .machine
                .and_then(|machine| state_type(program, machine).ok()),
            Expr::Field(_, owner, field, _) => self.field(owner.as_ref(), field).map(|(_, ty)| ty),
            Expr::Match(_, arms, _) => arms.iter().find_map(|arm| self.hint(&arm.result, names)),
            Expr::Arith(.., site) | Expr::Neg(_, site) => Some(site.width.map_or(Ty::Rat, Ty::Int)),
            Expr::Rational(name, ..) => Some(match name.as_str() {
                "rat" | "ratio" => Ty::Rat,
                "parse_rat" => Ty::List(Box::new(Ty::Rat)),
                "format_rat" => Ty::Text,
                _ => return None,
            }),
            Expr::Name(name, _) => names
                .iter()
                .rev()
                .find(|(n, _)| n == name)
                .and_then(|(_, ty)| ty.clone())
                .or_else(|| self.named(name).map(|v| self.ty(v).clone())),
            Expr::Call(name, ..) => self
                .callee(name)
                .and_then(|(_, f)| lower_type(&f.ret, program).ok()),
            Expr::If(_, then, otherwise) => self
                .hint(then, names)
                .or_else(|| self.hint(otherwise, names)),
            Expr::Let(name, ty, _, rest, _) => {
                let mut inner = names.to_vec();
                inner.push((
                    name.clone(),
                    ty.as_ref().and_then(|ty| lower_type(ty, program).ok()),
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
                self.boolean(holds);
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
                    self.at = next;
                }
                self.end(Terminator::Stop("no arm matches".to_string()));
                Ok(())
            }
            Expr::Call(_, args, _) if self.function.is_tail_call(expr) => {
                let mut types: Vec<Ty> = self.blocks[self.head.0]
                    .params
                    .iter()
                    .map(|p| self.ty(*p).clone())
                    .collect();
                // The marks the call carries on, or takes afresh.
                let owned = self.owned.clone();
                if let Some(owned) = &owned {
                    types.truncate(types.len() - owned.marks.len());
                }
                if types.len() != args.len() {
                    self.fault("a call with a different number of arguments");
                }
                let mut values = Vec::new();
                for ((_, arg), want) in args.iter().zip(types) {
                    values.push(self.value(arg, Some(want))?);
                }
                if let Some(owned) = owned {
                    for (handles, mark) in owned.marks {
                        values.push(if owned.closes {
                            self.define(Op::Close(handles), vec![mark], Ty::Bool);
                            self.mark(handles)
                        } else {
                            mark
                        });
                    }
                }
                self.jump(self.head, values);
                Ok(())
            }
            _ => {
                let value = self.value(expr, Some(self.ret.clone()))?;
                if *self.ty(value) != self.ret {
                    self.fault("a result of another type");
                }
                if let Some(owned) = self.owned.clone() {
                    for (handles, mark) in owned.marks {
                        self.define(Op::Close(handles), vec![mark], Ty::Bool);
                    }
                }
                self.end(Terminator::Return(value));
                Ok(())
            }
        }
    }

    /// Branches to a new block for `arm` when it holds, and gives the block
    /// that tries the next arm. The checker gives every arm its test and
    /// writes the names an arm binds as reads of the value matched.
    fn arm(&mut self, arm: &Arm) -> Result<Block, Declined> {
        let (this, next) = (self.block(&[]), self.block(&[]));
        match &arm.test {
            Some(test) => {
                let holds = self.value(test, Some(Ty::Bool))?;
                self.boolean(holds);
                self.end(Terminator::Branch {
                    condition: holds,
                    then: this,
                    otherwise: next,
                });
            }
            None => self.jump(this, Vec::new()),
        }
        self.at = this;
        Ok(next)
    }

    fn bind(
        &mut self,
        name: &str,
        ty: Option<&Type>,
        value: &Expr,
        line: usize,
    ) -> Result<(), Declined> {
        let want = match ty {
            Some(ty) => Some(typed(ty, self.program, line)?),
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
            Expr::Int(n, line) => {
                let width = match want {
                    Some(Ty::Int(width)) => width,
                    _ => Width::I64,
                };
                if !(width.min()..=width.max()).contains(n) {
                    return declined(*line, format!("`{n}` as a `{}`", width.name()));
                }
                Ok(self.constant(n.to_string(), Ty::Int(width)))
            }
            Expr::Name(name, line) => match self.named(name) {
                Some(value) => Ok(value),
                None => declined(*line, format!("`{name}` here")),
            },
            Expr::Variant(owner, variant, line) => self.construct(owner, variant, &[], *line),
            Expr::Construct(owner, variant, args, site) => {
                self.construct(owner, variant, args, site.line)
            }
            Expr::Record(name, fields, line) => {
                let ty = typed(&Type::Record(name.clone()), self.program, *line)?;
                self.record(ty, fields)
            }
            // A machine's next state, its fields in their declared order.
            Expr::Next(fields, line) => {
                let Some(machine) = self.machine else {
                    return declined(*line, "`next` here");
                };
                let ty = state_type(self.program, machine).map_err(unlowered(*line))?;
                self.record(ty, fields)
            }
            Expr::Field(value, owner, field, line) => {
                let Some((at, ty)) = self.field(owner.as_ref(), field) else {
                    return declined(*line, format!("the field `{field}` here"));
                };
                let whole = self.value(value, None)?;
                if !matches!(self.ty(whole), Ty::Record(_) | Ty::Variant(_)) {
                    self.fault(&format!("the field `{field}` of a value with no fields"));
                }
                Ok(self.define(Op::Field(at), vec![whole], ty))
            }
            Expr::Is(value, owner, variant) => {
                let whole = self.value(value, None)?;
                let place = self.place(owner, variant, value.line())?;
                let tag = match self.ty(whole) {
                    Ty::Enum => whole,
                    Ty::Variant(_) => self.define(Op::Field(0), vec![whole], Ty::Int(Width::I32)),
                    _ => self.fault(&format!(
                        "`{owner}.{variant}` tested of a value no enum holds"
                    )),
                };
                let ty = self.ty(tag).clone();
                let place = self.constant(place.to_string(), ty);
                Ok(self.define(Op::Compare("eq"), vec![tag, place], Ty::Bool))
            }
            Expr::Not(inner) => {
                let value = self.value(inner, Some(Ty::Bool))?;
                self.boolean(value);
                Ok(self.define(Op::Not, vec![value], Ty::Bool))
            }
            Expr::Binary(Operator::In, left, right) => self.member(left, right),
            Expr::Binary(op, left, right)
            | Expr::Order(op @ (Operator::Eq | Operator::Ne), left, right, _) => {
                self.binary(*op, left, right)
            }
            Expr::Order(op, left, right, ordered) => {
                let ty = typed(&ordered.ty, self.program, left.line())?;
                let (l, r) = self.operands(left, right, &ty)?;
                if ty.compound() {
                    return Ok(self.define(Op::Order(*op), vec![l, r], Ty::Bool));
                }
                let unsigned = matches!(ty, Ty::Bool | Ty::Enum | Ty::Int(Width::U8));
                let predicate = predicate(*op, unsigned)
                    .unwrap_or_else(|| self.fault("an ordering by another operator"));
                Ok(self.define(Op::Compare(predicate), vec![l, r], Ty::Bool))
            }
            Expr::Arith(arith, left, right, site) if site.width.is_none() => {
                let (l, r) = self.operands(left, right, &Ty::Rat)?;
                Ok(self.define(Op::RatArith(*arith), vec![l, r], Ty::Rat))
            }
            Expr::Arith(arith, left, right, site) => {
                let width = width(site)?;
                // Both operands come first, so a construct either holds is
                // the one named.
                let (l, r) = self.operands(left, right, &Ty::Int(width))?;
                if *arith == Arith::Div {
                    return declined(site.line, "Rat");
                }
                Ok(self.checked(*arith, width, l, r, site))
            }
            Expr::Neg(inner, site) if site.width.is_none() => {
                let value = self.value(inner, Some(Ty::Rat))?;
                Ok(self.define(Op::RatNeg, vec![value], Ty::Rat))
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
                    self.fault("operands of different types");
                }
                let zero = self.constant("0".to_string(), Ty::Int(width));
                Ok(self.checked(Arith::Sub, width, zero, value, site))
            }
            Expr::If(condition, then, otherwise) => {
                let ty = self.hint(expr, &[]).or(want);
                let holds = self.value(condition, Some(Ty::Bool))?;
                self.boolean(holds);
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
                self.jump(end, vec![x]);
                self.at = b;
                let y = self.value(otherwise, Some(tx))?;
                self.jump(end, vec![y]);
                self.at = end;
                Ok(self.blocks[end.0].params[0])
            }
            Expr::Let(name, ty, value, rest, line) => {
                self.bind(name, ty.as_ref(), value, *line)?;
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
                    self.jump(target, vec![value]);
                    self.at = next;
                }
                let Some(end) = end else {
                    return declined(expr.line(), "a `match` without arms");
                };
                self.end(Terminator::Stop("no arm matches".to_string()));
                self.at = end;
                Ok(self.blocks[end.0].params[0])
            }
            Expr::Call(name, args, site) => self.call(name, args, site),
            Expr::Text(text, _) => Ok(self.define(Op::Text(text.clone()), Vec::new(), Ty::Text)),
            Expr::List(items, element, line) => {
                let Some(element) = element else {
                    return declined(*line, "a list whose type isn't known");
                };
                let ty = self.list_type(element, *line)?;
                let of = ty.items().expect("a list holds items");
                let mut values = Vec::new();
                for item in items {
                    let value = self.value(item, Some(of.clone()))?;
                    if *self.ty(value) != of {
                        self.fault("an element of another type");
                    }
                    values.push(value);
                }
                let op = Op::List {
                    arity: values.len(),
                };
                Ok(self.define(op, values, ty))
            }
            Expr::Length(list, _) | Expr::TextLength(list, _) => {
                let value = self.value(list, None)?;
                if self.ty(value).items().is_none() {
                    self.fault("the length of a value with no elements");
                }
                Ok(self.define(Op::Length, vec![value], Ty::Int(Width::I64)))
            }
            Expr::Index(list, index, site) => {
                let value = self.value(list, None)?;
                let of = self.collection(value);
                if *self.ty(value) == Ty::Text {
                    self.fault("a `Text` indexed as a list");
                }
                let k = self.integer(index)?;
                let op = Op::Index {
                    origin: site.origin,
                    message: Some(format!("`{}` is out of range", site.text)),
                };
                Ok(self.define(op, vec![value, k], of))
            }
            Expr::Quantified(quantifier, name, range, condition, _) => {
                self.quantified(*quantifier, name, range, condition)
            }
            Expr::Concat(left, right, site) => {
                let (l, r) = self.operands(left, right, &Ty::Text)?;
                self.text(l);
                let op = Op::Concat {
                    message: format!("`{}` is longer than a `Text` holds", site.text),
                };
                Ok(self.define(op, vec![l, r], Ty::Text))
            }
            Expr::Decimal(value, site) => {
                let width = width(site)?;
                let n = self.value(value, Some(Ty::Int(width)))?;
                if !matches!(self.ty(n), Ty::Int(_)) {
                    self.fault("operands of different types");
                }
                Ok(self.define(Op::Decimal, vec![n], Ty::Text))
            }
            Expr::Slice(text, from, to, site) => {
                let t = self.value(text, Some(Ty::Text))?;
                self.text(t);
                let mut operands = vec![t, self.integer(from)?];
                if let Some(to) = to {
                    operands.push(self.integer(to)?);
                }
                let op = Op::Slice {
                    message: format!("`{}` is out of range", site.text),
                    to: to.is_some(),
                };
                Ok(self.define(op, operands, Ty::Text))
            }
            Expr::StartsWith(text, prefix, _) => {
                let (t, p) = self.operands(text, prefix, &Ty::Text)?;
                self.text(t);
                Ok(self.define(Op::StartsWith, vec![t, p], Ty::Bool))
            }
            Expr::Rational(name, args, _) => match name.as_str() {
                "rat" => {
                    let n = self.value(&args[0], Some(Ty::Int(Width::I64)))?;
                    Ok(self.define(Op::RatFromInt, vec![n], Ty::Rat))
                }
                "ratio" => {
                    let (num, den) = self.operands(&args[0], &args[1], &Ty::Int(Width::I64))?;
                    Ok(self.define(Op::RatRatio, vec![num, den], Ty::Rat))
                }
                "parse_rat" => {
                    let text = self.value(&args[0], Some(Ty::Text))?;
                    self.text(text);
                    Ok(self.define(Op::RatParse, vec![text], Ty::List(Box::new(Ty::Rat))))
                }
                "format_rat" => {
                    let val = self.value(&args[0], Some(Ty::Rat))?;
                    let places = self.value(&args[1], Some(Ty::Int(Width::I64)))?;
                    Ok(self.define(Op::RatFormat, vec![val, places], Ty::Text))
                }
                _ => self.fault("an unknown rational operation"),
            },
            Expr::Keyed(keyed, operands, ordered, site) => {
                self.keyed(*keyed, operands, &ordered.ty, site)
            }
            Expr::Build(build) => self.build_form(build),
            Expr::Fold(fold) => declined(fold.site.line, "`fold`"),
        }
    }

    /// A fault of the compiler: lowering met `what`, which a checked
    /// program never holds ([`function`]).
    fn fault(&self, what: &str) -> ! {
        panic!(
            "compiler fault: {}: lowering met {what}; this is a bug in Accord, please report it",
            self.function.name
        )
    }

    /// A fault unless `value` is a `Bool`.
    fn boolean(&self, value: Value) {
        if *self.ty(value) != Ty::Bool {
            self.fault("operands of different types");
        }
    }

    /// A fault unless `value` is a `Text`.
    fn text(&self, value: Value) {
        if *self.ty(value) != Ty::Text {
            self.fault("operands of different types");
        }
    }

    /// What `value`, a `Text`, `Bytes` or a list, holds after its header;
    /// anything else is a fault.
    fn collection(&self, value: Value) -> Ty {
        self.ty(value)
            .items()
            .unwrap_or_else(|| self.fault("a value with no elements read as a list"))
    }

    /// The type of what `keyed` gives on a map or set of type `of`, declined
    /// on `line` when native code doesn't hold it.
    fn keyed_type(&self, keyed: Keyed, of: &Type, line: usize) -> Result<Ty, Declined> {
        match (keyed, of) {
            (Keyed::Empty | Keyed::Insert, _) => typed(of, self.program, line),
            (Keyed::Get, Type::Map(_, value)) => typed(value, self.program, line),
            (Keyed::Keys, Type::Map(key, _) | Type::Set(key)) => self.list_type(key, line),
            (Keyed::Has, _) => Ok(Ty::Bool),
            (Keyed::Size, _) => Ok(Ty::Int(Width::I64)),
            _ => self.fault("a map's operation on another type"),
        }
    }

    /// An operation on a map or a set of type `of`, its operands evaluated in
    /// the order the source writes them.
    fn keyed(
        &mut self,
        keyed: Keyed,
        operands: &[Expr],
        of: &Type,
        site: &Site,
    ) -> Result<Value, Declined> {
        let map = typed(of, self.program, site.line)?;
        let Ty::Map(key, value) = &map else {
            self.fault("a map's operation on another type")
        };
        // What each operand is, as `operands` lists them, then as they are
        // evaluated.
        let mut wanted = vec![map.clone(), (**key).clone()];
        wanted.extend(value.as_deref().cloned());
        wanted.truncate(operands.len());
        if keyed == Keyed::Has {
            wanted.reverse();
        }
        let mut values = Vec::new();
        for (operand, want) in keyed.evaluated(operands).into_iter().zip(wanted) {
            let value = self.value(operand, Some(want.clone()))?;
            if *self.ty(value) != want {
                self.fault("operands of different types");
            }
            values.push(value);
        }
        let ty = self.keyed_type(keyed, of, site.line)?;
        let op = match keyed {
            Keyed::Empty => Op::Constant(super::maps::EMPTY.to_string()),
            Keyed::Insert => Op::Insert {
                message: format!("`{}` holds more entries than a map holds", site.text),
                value: value.is_some(),
            },
            Keyed::Get => Op::Index {
                origin: site.origin,
                message: Some(format!(
                    "`{}` looks up a key the map doesn't hold",
                    site.text
                )),
            },
            Keyed::Has => Op::Member,
            Keyed::Keys => Op::Keys,
            Keyed::Size => Op::Length,
        };
        Ok(self.define(op, values, ty))
    }

    /// An integer operand: an index or a bound, `i64` where it is a literal.
    fn integer(&mut self, expr: &Expr) -> Result<Value, Declined> {
        let value = self.value(expr, Some(Ty::Int(Width::I64)))?;
        if !matches!(self.ty(value), Ty::Int(_)) {
            self.fault("operands of different types");
        }
        Ok(value)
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
            self.fault("operands of different types");
        }
        Ok((l, r))
    }

    /// The place of `variant` among `owner`'s variants; a variant `owner`
    /// doesn't declare is declined on `line`.
    fn place(&self, owner: &str, variant: &str, line: usize) -> Result<usize, Declined> {
        self.program
            .enums
            .iter()
            .find(|e| e.name == owner)
            .and_then(|e| e.variants.iter().position(|v| v == variant))
            .ok_or_else(|| unlowered(line)(format!("`{owner}.{variant}`")))
    }

    fn checked(&mut self, arith: Arith, width: Width, l: Value, r: Value, site: &Site) -> Value {
        let message = format!("`{}` overflows `{}`", site.text, width.name());
        let op = Op::Checked {
            origin: site.origin,
            arith,
            width,
            message,
        };
        self.define(op, vec![l, r], Ty::Int(width))
    }

    fn binary(&mut self, op: Operator, left: &Expr, right: &Expr) -> Result<Value, Declined> {
        let ty = self
            .hint(left, &[])
            .or_else(|| self.hint(right, &[]))
            .unwrap_or(Ty::Int(Width::I64));
        let (l, r) = self.operands(left, right, &ty)?;
        let ty = self.ty(l).clone();
        let operation = match op {
            Operator::And | Operator::Or | Operator::Implies => {
                self.boolean(l);
                match op {
                    Operator::And => Op::And,
                    Operator::Or => Op::Or,
                    _ => Op::Implies,
                }
            }
            Operator::Eq | Operator::Ne if ty.compound() => Op::Order(op),
            Operator::Eq => Op::Compare("eq"),
            Operator::Ne => Op::Compare("ne"),
            _ => {
                if !matches!(ty, Ty::Int(_)) {
                    self.fault(&format!("an ordering of `{}`", type_name(&ty)));
                }
                Op::Compare(
                    predicate(op, ty == Ty::Int(Width::U8))
                        .unwrap_or_else(|| self.fault("an ordering by another operator")),
                )
            }
        };
        Ok(self.define(operation, vec![l, r], Ty::Bool))
    }

    /// Whether `right`, a list or `Bytes`, holds `left`, each evaluated in
    /// turn; every element is compared, as the interpreter compares them.
    fn member(&mut self, left: &Expr, right: &Expr) -> Result<Value, Declined> {
        let of = match self.hint(right, &[]) {
            Some(Ty::List(element)) => *element,
            Some(Ty::Bytes) => Ty::Int(Width::U8),
            _ => return declined(right.line(), "`in` here"),
        };
        let item = self.value(left, Some(of.clone()))?;
        let list = self.value(right, None)?;
        if *self.ty(item) != of || self.ty(list).items() != Some(of) {
            self.fault("operands of different types");
        }
        Ok(self.define(Op::Member, vec![item, list], Ty::Bool))
    }

    /// Shared loop skeleton over `0..length(range.list())`, binding `name` to
    /// each element or index and threading one accumulator `acc` across
    /// iterations. Used by quantifiers (`all`, `any`, `count`) and collection
    /// transformations (`for`, `sum`, `group`, `sort`).
    fn each_in_range<Init, Step>(
        &mut self,
        name: &str,
        range: &Range,
        filter: Option<&Expr>,
        acc_ty: Ty,
        init: Init,
        step: Step,
    ) -> Result<(Value, Value, Value, Ty), Declined>
    where
        Init: FnOnce(&mut Self, Value) -> Value,
        Step: FnOnce(&mut Self, Value, Value) -> Result<Value, Declined>,
    {
        let list = self.value(range.list(), None)?;
        let of = self.collection(list);
        if *self.ty(list) == Ty::Text {
            self.fault("a loop over a `Text`");
        }
        let i64 = Ty::Int(Width::I64);
        let length = self.define(Op::Length, vec![list], i64.clone());
        let zero = self.constant("0".to_string(), i64.clone());
        let start_acc = init(self, length);
        let head = self.block(&[i64.clone(), acc_ty.clone()]);
        self.jump(head, vec![zero, start_acc]);
        self.at = head;
        let (k, acc) = (self.blocks[head.0].params[0], self.blocks[head.0].params[1]);
        let more = self.define(Op::Compare("slt"), vec![k, length], Ty::Bool);
        let (body, done) = (self.block(&[]), self.block(&[]));
        self.end(Terminator::Branch {
            condition: more,
            then: body,
            otherwise: done,
        });
        self.at = body;
        let bound = match range {
            Range::Elements(_) => self.define(
                Op::Index {
                    message: None,
                    origin: 0,
                },
                vec![list, k],
                of.clone(),
            ),
            Range::Indices(_) => k,
        };
        self.names.push((name.to_string(), bound));
        let next_acc = match filter {
            None => step(self, k, acc),
            Some(predicate) => match self.value(predicate, Some(Ty::Bool)) {
                Err(declined) => Err(declined),
                Ok(keep) => {
                    self.boolean(keep);
                    let (then_block, else_block) = (self.block(&[]), self.block(&[]));
                    let join = self.block(&[acc_ty]);
                    self.end(Terminator::Branch {
                        condition: keep,
                        then: then_block,
                        otherwise: else_block,
                    });
                    self.at = then_block;
                    let updated = step(self, k, acc);
                    match updated {
                        Err(declined) => Err(declined),
                        Ok(updated) => {
                            self.jump(join, vec![updated]);
                            self.at = else_block;
                            self.jump(join, vec![acc]);
                            self.at = join;
                            Ok(self.blocks[join.0].params[0])
                        }
                    }
                }
            },
        };
        self.names.pop();
        let next_acc = next_acc?;
        let next = self.define(Op::Next, vec![k], i64);
        self.jump(head, vec![next, next_acc]);
        self.at = done;
        Ok((list, length, acc, of))
    }

    /// `all`, `any` or `count` over a list's elements or its indices: a
    /// loop over the indices that evaluates the condition for every
    /// element, as the interpreter does, and counts the times it holds.
    fn quantified(
        &mut self,
        quantifier: Quantifier,
        name: &str,
        range: &Range,
        condition: &Expr,
    ) -> Result<Value, Declined> {
        let i64 = Ty::Int(Width::I64);
        let zero = self.constant("0".to_string(), i64.clone());
        let (_, length, holds, _) = self.each_in_range(
            name,
            range,
            None,
            i64.clone(),
            |_, _| zero,
            |this, _, acc| {
                let holds_here = this.value(condition, Some(Ty::Bool))?;
                this.boolean(holds_here);
                Ok(this.define(Op::Tally, vec![acc, holds_here], i64.clone()))
            },
        )?;
        Ok(match quantifier {
            Quantifier::All => self.define(Op::Compare("eq"), vec![holds, length], Ty::Bool),
            Quantifier::Any => self.define(Op::Compare("ne"), vec![holds, zero], Ty::Bool),
            Quantifier::Count => holds,
        })
    }

    /// `for`, `sum`, `group` or `sort` over a list or `Bytes`, or its indices.
    fn build_form(&mut self, build: &Build) -> Result<Value, Declined> {
        let line = build.site.line;
        let body_type = build
            .body_type
            .as_ref()
            .unwrap_or_else(|| self.fault("an unchecked build form"));
        let body_ty = typed(body_type, self.program, line)?;
        let filter = build.filter.as_ref();
        match build.form {
            Form::For if filter.is_none() => {
                let builder_ty = Ty::ListBuilder(Box::new(body_ty.clone()));
                let (_, _, final_builder, _) = self.each_in_range(
                    &build.name,
                    &build.range,
                    None,
                    builder_ty.clone(),
                    |this, length| this.define(Op::ListNewExact, vec![length], builder_ty.clone()),
                    |this, k, acc| {
                        let val = this.value(&build.body, Some(body_ty.clone()))?;
                        Ok(this.define(Op::ListSetExact, vec![acc, k, val], builder_ty.clone()))
                    },
                )?;
                Ok(self.define(
                    Op::ListFreezeExact,
                    vec![final_builder],
                    Ty::List(Box::new(body_ty)),
                ))
            }
            Form::For => {
                let builder_ty = Ty::VecBuilder(Box::new(body_ty.clone()));
                let (_, _, final_builder, _) = self.each_in_range(
                    &build.name,
                    &build.range,
                    filter,
                    builder_ty.clone(),
                    |this, _| this.define(Op::VecNew, vec![], builder_ty.clone()),
                    |this, _, acc| {
                        let val = this.value(&build.body, Some(body_ty.clone()))?;
                        Ok(this.define(Op::VecPush, vec![acc, val], builder_ty.clone()))
                    },
                )?;
                Ok(self.define(
                    Op::VecFreeze,
                    vec![final_builder],
                    Ty::List(Box::new(body_ty)),
                ))
            }
            Form::Sum if body_ty == Ty::Rat => {
                let (_, _, final_acc, _) = self.each_in_range(
                    &build.name,
                    &build.range,
                    filter,
                    Ty::RatSum,
                    |this, _| this.define(Op::RatSumNew, vec![], Ty::RatSum),
                    |this, _, acc| {
                        let val = this.value(&build.body, Some(Ty::Rat))?;
                        Ok(this.define(Op::RatSumPush, vec![acc, val], Ty::RatSum))
                    },
                )?;
                Ok(self.define(Op::RatSumFinish, vec![final_acc], Ty::Rat))
            }
            Form::Sum => {
                let Ty::Int(width) = body_ty else {
                    self.fault("`sum` of a non-integer");
                };
                let acc_ty = Ty::Int(width);
                let message = format!("`{}` overflows `{}`", build.site.text, width.name());
                let (_, _, total, _) = self.each_in_range(
                    &build.name,
                    &build.range,
                    filter,
                    acc_ty.clone(),
                    |this, _| this.constant("0".to_string(), acc_ty.clone()),
                    |this, _, acc| {
                        let val = this.value(&build.body, Some(acc_ty.clone()))?;
                        let op = Op::Checked {
                            origin: 0,
                            arith: Arith::Add,
                            width,
                            message: message.clone(),
                        };
                        Ok(this.define(op, vec![acc, val], acc_ty.clone()))
                    },
                )?;
                Ok(total)
            }
            Form::Sort | Form::Group => {
                let by_index = matches!(build.range, Range::Indices(_));
                let builder_ty = Ty::PairBuilder(Box::new(body_ty.clone()));
                let (list, _, pairs, of) = self.each_in_range(
                    &build.name,
                    &build.range,
                    filter,
                    builder_ty.clone(),
                    |this, _| this.define(Op::PairsNew, vec![], builder_ty.clone()),
                    |this, k, acc| {
                        let key = this.value(&build.body, Some(body_ty.clone()))?;
                        Ok(this.define(Op::PairsPush, vec![acc, key, k], builder_ty.clone()))
                    },
                )?;
                let elem_ty = if by_index { Ty::Int(Width::I64) } else { of };
                let operands = if by_index {
                    vec![pairs]
                } else {
                    vec![pairs, list]
                };
                match build.form {
                    Form::Sort => Ok(self.define(
                        Op::PairsSort { by_index },
                        operands,
                        Ty::List(Box::new(elem_ty)),
                    )),
                    Form::Group => Ok(self.define(
                        Op::PairsGroup { by_index },
                        operands,
                        Ty::Map(
                            Box::new(body_ty),
                            Some(Box::new(Ty::List(Box::new(elem_ty)))),
                        ),
                    )),
                    Form::For | Form::Sum => unreachable!(),
                }
            }
        }
    }

    /// A record of type `ty`, its fields in the order its struct holds them.
    fn record(&mut self, ty: Ty, fields: &[(String, Expr)]) -> Result<Value, Declined> {
        let types = elements(&ty, self.program);
        if types.len() != fields.len() {
            self.fault("a record with other fields");
        }
        let mut values = Vec::new();
        for ((_, field), want) in fields.iter().zip(types) {
            let value = self.value(field, Some(want.clone()))?;
            if *self.ty(value) != want {
                self.fault("a field of another type");
            }
            values.push(value);
        }
        let op = Op::Record {
            arity: values.len(),
        };
        Ok(self.define(op, values, ty))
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
    ) -> Result<Value, Declined> {
        let ty = typed(&Type::Enum(owner.to_string()), self.program, line)?;
        let place = self.place(owner, variant, line)?;
        if ty == Ty::Enum {
            if !args.is_empty() {
                self.fault(&format!("fields of `{owner}.{variant}`"));
            }
            return Ok(self.constant(place.to_string(), ty));
        }
        let e = self
            .program
            .enums
            .iter()
            .position(|e| e.name == owner)
            .expect("placed above");
        let fields = &self.program.enums[e].fields[place];
        if fields.len() != args.len() {
            self.fault(&format!("fields of `{owner}.{variant}`"));
        }
        let (mut values, mut offsets) = (Vec::new(), Vec::new());
        for ((_, arg), (field, field_ty)) in args.iter().zip(fields) {
            let want = typed(field_ty, self.program, line)?;
            let value = self.value(arg, Some(want.clone()))?;
            if *self.ty(value) != want {
                self.fault("a field of another type");
            }
            values.push(value);
            offsets.push(offset(self.program, e, variant, field).expect("a declared field"));
        }
        Ok(self.define(Op::Variant { place, offsets }, values, ty))
    }

    /// The arguments of a call of `callee` on `line`, each lowered with
    /// its parameter's type, in order.
    fn arguments(
        &mut self,
        callee: &Function,
        args: &[(Option<String>, Expr)],
        line: usize,
    ) -> Result<Vec<Value>, Declined> {
        if args.len() != callee.params.len() {
            self.fault("a call with a different number of arguments");
        }
        let mut values = Vec::new();
        for ((_, arg), (_, ty)) in args.iter().zip(&callee.params) {
            let want = typed(ty, self.program, line)?;
            let value = self.value(arg, Some(want.clone()))?;
            if *self.ty(value) != want {
                self.fault("an argument of another type");
            }
            values.push(value);
        }
        Ok(values)
    }

    /// A call that isn't a jump. A call of an Accord function consumes its
    /// arguments and counts toward the calls running inside one another; a
    /// call of the runtime's function or of a `fold`'s traversal counts
    /// nothing, as in the interpreter.
    fn call(
        &mut self,
        name: &str,
        args: &[(Option<String>, Expr)],
        site: &Site,
    ) -> Result<Value, Declined> {
        let Some((code, callee)) = self.callee(name) else {
            return declined(site.line, format!("`{name}` here"));
        };
        match callee.body {
            Body::Runtime => return self.runtime(name, callee, args, site.line),
            Body::Fold(_) => {
                let values = self.arguments(callee, args, site.line)?;
                let ret = typed(&callee.ret, self.program, site.line)?;
                self.reach(code);
                let op = Op::Fold {
                    code,
                    arity: values.len(),
                    text: site.text.clone(),
                };
                return Ok(self.define(op, values, ret));
            }
            Body::Expr(_) | Body::Decide(..) => {}
        }
        let values = self.arguments(callee, args, site.line)?;
        let ret = typed(&callee.ret, self.program, site.line)?;
        self.reach(code);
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

    /// A call of the runtime's function `name` on `line`: `items`,
    /// `stdin_chunks`, or one of a `Text`. Each borrows its arguments.
    fn runtime(
        &mut self,
        name: &str,
        callee: &Function,
        args: &[(Option<String>, Expr)],
        line: usize,
    ) -> Result<Value, Declined> {
        let here = || declined(line, format!("`{name}` here"));
        match name {
            "items" => {
                let [(_, chunks), (_, separator), (_, limit)] = args else {
                    return here();
                };
                let chunks = self.value(chunks, Some(Ty::Chunks))?;
                let separator = self.value(separator, Some(Ty::Int(Width::U8)))?;
                let limit = self.value(limit, Some(Ty::Int(Width::I64)))?;
                if *self.ty(chunks) != Ty::Chunks
                    || *self.ty(separator) != Ty::Int(Width::U8)
                    || *self.ty(limit) != Ty::Int(Width::I64)
                {
                    self.fault("an argument of another type");
                }
                let op = Op::Runtime(Runtime::Items);
                return Ok(self.define(op, vec![chunks, separator, limit], Ty::Items));
            }
            "stdin_chunks" => {
                let op = Op::Runtime(Runtime::StdinChunks);
                return Ok(self.define(op, Vec::new(), Ty::Chunks));
            }
            "write_file" | "write_stdout_bytes" => {
                let mut given = Vec::new();
                let (name, bytes) = match args {
                    [(_, path), (_, content)] if name == "write_file" => {
                        let path = self.value(path, Some(Ty::Text))?;
                        self.text(path);
                        given.push(path);
                        ("write_file", content)
                    }
                    [(_, bytes)] if name == "write_stdout_bytes" => ("write_stdout_bytes", bytes),
                    _ => return here(),
                };
                let bytes = self.value(bytes, Some(Ty::Bytes))?;
                if *self.ty(bytes) != Ty::Bytes {
                    self.fault("an argument of another type");
                }
                given.push(bytes);
                let ty = typed(&callee.ret, self.program, line)?;
                let Ty::Variant(e) = ty else {
                    return here();
                };
                let program = self.program;
                let place =
                    |variant: &str| program.enums[e].variants.iter().position(|v| v == variant);
                let (Some(written), Some(failed), Some(message)) = (
                    place("Written"),
                    place("WriteFailed"),
                    offset(program, e, "WriteFailed", "message"),
                ) else {
                    return here();
                };
                let op = Op::Runtime(Runtime::WriteBytes {
                    name,
                    written,
                    failed,
                    message,
                });
                return Ok(self.define(op, given, ty));
            }
            "sha256" => {
                let [(_, data)] = args else {
                    return here();
                };
                let data = self.value(data, Some(Ty::Bytes))?;
                if *self.ty(data) != Ty::Bytes {
                    self.fault("an argument of another type");
                }
                return Ok(self.define(Op::Runtime(Runtime::Sha256), vec![data], Ty::Text));
            }
            "run_process" => {
                let [
                    (_, program_arg),
                    (_, args_arg),
                    (_, cwd_arg),
                    (_, timeout_arg),
                ] = args
                else {
                    return here();
                };
                let program_val = self.value(program_arg, Some(Ty::Text))?;
                self.text(program_val);
                let args_val = self.value(args_arg, Some(Ty::List(Box::new(Ty::Text))))?;
                let cwd_val = self.value(cwd_arg, Some(Ty::Text))?;
                self.text(cwd_val);
                let timeout_val = self.value(timeout_arg, Some(Ty::Int(Width::I64)))?;
                let ty = typed(&callee.ret, self.program, line)?;
                let Ty::Variant(e) = ty else {
                    return here();
                };
                let prog = self.program;
                let at = |variant: &str, field: &str| offset(prog, e, variant, field);
                let place =
                    |variant: &str| prog.enums[e].variants.iter().position(|v| v == variant);
                let (
                    Some(exited),
                    Some(launch_failed),
                    Some(timed_out),
                    Some(decode_failed),
                    Some(capture_failed),
                    Some(code),
                    Some(output),
                    Some(errors),
                ) = (
                    place("Exited"),
                    place("LaunchFailed"),
                    place("TimedOut"),
                    place("DecodeFailed"),
                    place("CaptureFailed"),
                    at("Exited", "code"),
                    at("Exited", "output"),
                    at("Exited", "errors"),
                )
                else {
                    return here();
                };
                let op = Op::Runtime(Runtime::RunProcess {
                    exited,
                    launch_failed,
                    timed_out,
                    decode_failed,
                    capture_failed,
                    code,
                    output,
                    errors,
                });
                return Ok(self.define(op, vec![program_val, args_val, cwd_val, timeout_val], ty));
            }
            "open_database" | "apply" | "select" => {
                return self.database(name, callee, args, line);
            }
            "write_stdout" | "write_stderr" | "environment" | "open_file" | "file_size"
            | "make_dir" | "remove_dir" | "temp_dir" | "list_dir" | "utf8" => {}
            _ => return declined(line, format!("the runtime's `{name}`")),
        }
        let [(_, arg)] = args else {
            return here();
        };
        let text = self.value(arg, Some(Ty::Text))?;
        self.text(text);
        let (runtime, ty) = match name {
            "write_stdout" => (Runtime::Write("write_stdout"), Ty::Bool),
            "write_stderr" => (Runtime::Write("write_stderr"), Ty::Bool),
            "utf8" => (Runtime::Utf8, Ty::Bytes),
            "make_dir" | "remove_dir" => {
                let ty = typed(&callee.ret, self.program, line)?;
                if ty != Ty::Enum {
                    return here();
                }
                let Type::Enum(enum_name) = &callee.ret else {
                    return here();
                };
                let Some(e) = self.program.enums.iter().find(|e| e.name == *enum_name) else {
                    return here();
                };
                let place = |v: &str| e.variants.iter().position(|n| n == v);
                let runtime = if name == "make_dir" {
                    let (Some(created), Some(failed)) = (place("Created"), place("CreateFailed"))
                    else {
                        return here();
                    };
                    Runtime::MakeDir { created, failed }
                } else {
                    let (Some(deleted), Some(failed)) = (place("Deleted"), place("DeleteFailed"))
                    else {
                        return here();
                    };
                    Runtime::RemoveDir { deleted, failed }
                };
                (runtime, Ty::Enum)
            }
            _ => {
                let ty = typed(&callee.ret, self.program, line)?;
                let Ty::Variant(e) = ty else {
                    return here();
                };
                let program = self.program;
                let at = |variant: &str, field: &str| offset(program, e, variant, field);
                let place =
                    |variant: &str| program.enums[e].variants.iter().position(|v| v == variant);
                let runtime = match name {
                    "environment" => {
                        let (Some(set), Some(unset), Some(value)) =
                            (place("Set"), place("Unset"), at("Set", "value"))
                        else {
                            return here();
                        };
                        Runtime::Environment { set, unset, value }
                    }
                    "temp_dir" => {
                        let (Some(ready), Some(failed), Some(path)) =
                            (place("Ready"), place("TempFailed"), at("Ready", "path"))
                        else {
                            return here();
                        };
                        Runtime::TempDir {
                            ready,
                            failed,
                            path,
                        }
                    }
                    "list_dir" => {
                        let (Some(entries), Some(missing), Some(failed), Some(names)) = (
                            place("Entries"),
                            place("Missing"),
                            place("ListFailed"),
                            at("Entries", "names"),
                        ) else {
                            return here();
                        };
                        Runtime::ListDir {
                            entries,
                            missing,
                            failed,
                            names,
                        }
                    }
                    "open_file" => {
                        let (Some(file), Some(missing), Some(chunks), Some(message)) = (
                            place("File"),
                            place("Missing"),
                            at("File", "chunks"),
                            at("Missing", "message"),
                        ) else {
                            return here();
                        };
                        Runtime::OpenFile {
                            file,
                            missing,
                            chunks,
                            message,
                        }
                    }
                    _ => {
                        let (Some(regular), Some(other), Some(unknown), Some(bytes)) = (
                            place("Regular"),
                            place("Other"),
                            place("Unknown"),
                            at("Regular", "bytes"),
                        ) else {
                            return here();
                        };
                        Runtime::FileSize {
                            regular,
                            other,
                            unknown,
                            bytes,
                        }
                    }
                };
                (runtime, ty)
            }
        };
        Ok(self.define(Op::Runtime(runtime), vec![text], ty))
    }

    /// A call on `line` of the runtime's `open_database`, `apply` or
    /// `select`, whose declarations were checked against the runtime's.
    fn database(
        &mut self,
        name: &str,
        callee: &Function,
        args: &[(Option<String>, Expr)],
        line: usize,
    ) -> Result<Value, Declined> {
        let here = || declined(line, format!("`{name}` here"));
        let values = self.arguments(callee, args, line)?;
        let ty = typed(&callee.ret, self.program, line)?;
        let Ty::Variant(e) = ty else {
            return here();
        };
        let program = self.program;
        let place = |variant: &str| program.enums[e].variants.iter().position(|v| v == variant);
        let (given, field, failed) = match name {
            "open_database" => ("Connected", "db", "NotOpened"),
            "apply" => ("Committed", "changes", "RolledBack"),
            _ => ("Rows", "rows", "QueryFailed"),
        };
        let (Some(at_given), Some(value), Some(at_failed), Some(error)) = (
            place(given),
            offset(program, e, given, field),
            place(failed),
            offset(program, e, failed, "error"),
        ) else {
            return here();
        };
        let answer = Answer {
            given: at_given,
            value,
            failed: at_failed,
            error,
        };
        let runtime = match name {
            "open_database" => Runtime::OpenDatabase(answer),
            "apply" => Runtime::Apply(answer),
            _ => match place("TooMany") {
                Some(many) => Runtime::Select { answer, many },
                None => return here(),
            },
        };
        Ok(self.define(Op::Runtime(runtime), values, ty))
    }

    /// Where the variants this traversal gives sit, or a decline naming
    /// `what` when its result isn't such an enum.
    fn outcomes(&self, what: &str) -> Result<Outcomes, Declined> {
        let refuse = || unlowered(self.function.line)(format!("`{what}` here"));
        let Ty::Variant(e) = self.ret else {
            return Err(refuse());
        };
        let program = self.program;
        let place = |variant: &str| program.enums[e].variants.iter().position(|v| v == variant);
        let (
            Some(ended),
            Some(interrupted),
            Some(ended_state),
            Some(interrupted_state),
            Some(message),
        ) = (
            place(ENDED),
            place(INTERRUPTED),
            offset(program, e, ENDED, "state"),
            offset(program, e, INTERRUPTED, "state"),
            offset(program, e, INTERRUPTED, "message"),
        )
        else {
            return Err(refuse());
        };
        Ok(Outcomes {
            ended,
            ended_state,
            interrupted,
            interrupted_state,
            message,
        })
    }

    /// Ends a traversal with the state `last` it reached: `Interrupted`
    /// with why its last read failed, or `Ended` when none did.
    fn outcome(&mut self, last: Value, outcomes: &Outcomes) {
        let message = self.define(Op::Failure, Vec::new(), Ty::Text);
        let none = self.define(Op::Null, vec![message], Ty::Bool);
        let (ended, interrupted) = (self.block(&[]), self.block(&[]));
        self.end(Terminator::Branch {
            condition: none,
            then: ended,
            otherwise: interrupted,
        });
        let ret = self.ret.clone();
        self.at = ended;
        let op = Op::Variant {
            place: outcomes.ended,
            offsets: vec![outcomes.ended_state],
        };
        let value = self.define(op, vec![last], ret.clone());
        self.end(Terminator::Return(value));
        self.at = interrupted;
        let op = Op::Variant {
            place: outcomes.interrupted,
            offsets: vec![outcomes.interrupted_state, outcomes.message],
        };
        let value = self.define(op, vec![last, message], ret);
        self.end(Terminator::Return(value));
    }

    /// Checks each `requires` of `taker` of the names in scope, and ends
    /// the run when one breaks, as the interpreter does: what the `fold`
    /// read, its `noun` number `read`, breaks it.
    fn admitted(&mut self, taker: &Function, noun: &str, read: Value) -> Result<(), Declined> {
        for clause in taker
            .clauses
            .iter()
            .filter(|c| c.kind == ClauseKind::Requires)
        {
            let holds = self.value(&clause.expr, Some(Ty::Bool))?;
            self.boolean(holds);
            let (go, refused) = (self.block(&[]), self.block(&[]));
            self.end(Terminator::Branch {
                condition: holds,
                then: go,
                otherwise: refused,
            });
            self.at = refused;
            self.end(Terminator::Refused {
                read,
                noun: noun.to_string(),
                rest: format!(" breaks `{}` of `{}`", clause.text, taker.name),
            });
            self.at = go;
        }
        Ok(())
    }

    /// A traversal's body: the init on its arguments, then, for each chunk
    /// the runtime reads, the event's `requires` checked of the state's
    /// fields and the chunk and the event applied to them, until the input
    /// ends, giving `Ended`, or a read fails, giving `Interrupted` with the
    /// reason. The init and the events run as the interpreter runs them:
    /// none of the calls around the `fold` counts toward the calls inside
    /// one another, and a stop inside them names the `fold`.
    fn traverse(&mut self, feed: &Feed) -> Result<(), Declined> {
        let program = self.program;
        let line = self.function.line;
        let refuse = || declined(line, format!("`{}` here", feed.machine.name));
        let Some(machine) = program
            .machines
            .iter()
            .position(|m| m.name == feed.machine.name)
        else {
            return refuse();
        };
        let declared = &program.machines[machine];
        let place = |name: &str| declared.members().position(|f| f.name == name);
        let (Some(init), Some(event)) = (place(&feed.init), place(&feed.event)) else {
            return refuse();
        };
        let event_fn = declared.members().nth(event).expect("placed above");
        let state = state_type(program, machine).map_err(unlowered(line))?;
        let outcomes = self.outcomes(&feed.machine.name)?;
        // The traversal's parameters: the init's own, then the chunks.
        let params = self.blocks[ENTRY.0].params.clone();
        let Some((&chunks, given)) = params.split_last() else {
            return refuse();
        };
        let Some((chunk_name, _)) = event_fn.params.get(declared.state.len()) else {
            return refuse();
        };
        if event_fn.params.len() != declared.state.len() + 1 {
            return refuse();
        }
        // The init and the event are reached before the loop that calls
        // them, the event's `requires` included.
        let (init, event) = (
            Code::Member {
                machine,
                member: init,
            },
            Code::Member {
                machine,
                member: event,
            },
        );
        self.reach(init);
        self.reach(event);
        let i64 = Ty::Int(Width::I64);
        let saved = self.define(Op::Enter, Vec::new(), i64.clone());
        // An init doesn't read the fields it is given.
        let fields = elements(&state, program);
        let mut args: Vec<Value> = fields
            .iter()
            .map(|ty| self.constant(ty.zero().to_string(), ty.clone()))
            .collect();
        args.extend(given);
        let op = Op::Run {
            code: init,
            arity: args.len(),
        };
        let first = self.define(op, args, state.clone());
        let zero = self.constant("0".to_string(), i64.clone());
        let read = self.block(&[state.clone(), i64.clone()]);
        self.jump(read, vec![first, zero]);
        self.at = read;
        let (now, before) = (self.blocks[read.0].params[0], self.blocks[read.0].params[1]);
        let chunk = self.define(Op::Chunk, vec![chunks], Ty::Bytes);
        let end = self.define(Op::Null, vec![chunk], Ty::Bool);
        let (take, ended) = (self.block(&[]), self.block(&[]));
        self.end(Terminator::Branch {
            condition: end,
            then: ended,
            otherwise: take,
        });
        let over = self.block(std::slice::from_ref(&state));
        self.at = ended;
        self.jump(over, vec![now]);
        self.at = take;
        let count = self.define(Op::Next, vec![before], i64);
        let outside = std::mem::take(&mut self.names);
        let mut args = Vec::new();
        for (at, ((name, _), ty)) in declared.state.iter().zip(&fields).enumerate() {
            let field = self.define(Op::Field(at), vec![now], ty.clone());
            self.names.push((name.clone(), field));
            args.push(field);
        }
        self.names.push((chunk_name.clone(), chunk));
        args.push(chunk);
        let admitted = self.admitted(event_fn, "chunk", count);
        self.names = outside;
        admitted?;
        let op = Op::Run {
            code: event,
            arity: args.len(),
        };
        let next = self.define(op, args, state);
        self.jump(read, vec![next, count]);
        self.at = over;
        let last = self.blocks[over.0].params[0];
        self.define(Op::Leave, vec![saved], Ty::Bool);
        self.outcome(last, &outcomes);
        Ok(())
    }

    /// A traversal that threads a state through a step: for each item, or
    /// each chunk of a `Chunks`, the runtime gives, the step's `requires` checked of its arguments and
    /// the step called on them, until the input ends, a read fails, or
    /// `until` holds of the state the step gave. The step is called from
    /// here as from the function holding the `fold`, as in the
    /// interpreter.
    fn thread(&mut self, stepped: &Stepped) -> Result<(), Declined> {
        let line = self.function.line;
        let refuse = || declined(line, format!("`{}` here", stepped.step));
        let (Some((_, step)), Expr::Call(_, step_args, _)) =
            (self.callee(&stepped.step), &stepped.call)
        else {
            return refuse();
        };
        let outcomes = self.outcomes(&stepped.step)?;
        // The traversal's parameters: the first state, the items, then the
        // step's other arguments, each named as the step's parameter.
        let params = self.blocks[ENTRY.0].params.clone();
        let [first, items, ..] = params[..] else {
            return refuse();
        };
        let outside = self.names.clone();
        let others = outside[2..].to_vec();
        let state = self.ty(first).clone();
        let i64 = Ty::Int(Width::I64);
        let zero = self.constant("0".to_string(), i64.clone());
        let read = self.block(&[state.clone(), i64.clone()]);
        self.jump(read, vec![first, zero]);
        self.at = read;
        let (now, before) = (self.blocks[read.0].params[0], self.blocks[read.0].params[1]);
        let count = self.define(Op::Next, vec![before], i64);
        let (noun, item) = if *self.ty(items) == Ty::Chunks {
            ("chunk", self.define(Op::Chunk, vec![items], Ty::Bytes))
        } else {
            ("item", self.define(Op::Item, vec![items, count], Ty::Text))
        };
        let end = self.define(Op::Null, vec![item], Ty::Bool);
        let (take, ended) = (self.block(&[]), self.block(&[]));
        self.end(Terminator::Branch {
            condition: end,
            then: ended,
            otherwise: take,
        });
        let over = self.block(std::slice::from_ref(&state));
        self.at = ended;
        self.jump(over, vec![now]);
        self.at = take;
        let mut bound = vec![(STATE.to_string(), now), (ITEM.to_string(), item)];
        bound.extend(others);
        // The step's `requires`, of its parameters bound to its arguments.
        self.names = step
            .params
            .iter()
            .zip(step_args)
            .filter_map(|((param, _), (_, arg))| match arg {
                Expr::Name(name, _) => bound
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, value)| (param.clone(), *value)),
                _ => None,
            })
            .collect();
        let done = self
            .admitted(step, noun, count)
            .and_then(|()| self.threaded(stepped, bound, &state, (read, over, count)));
        self.names = outside;
        done?;
        self.at = over;
        let last = self.blocks[over.0].params[0];
        self.outcome(last, &outcomes);
        Ok(())
    }

    /// One step of [`Lowering::thread`], once the step's `requires` hold: the
    /// step called with `bound` in scope, and
    /// `until`, with only the state it gave, deciding whether the next
    /// item is read, at `read`, or the traversal ends, at `over`.
    fn threaded(
        &mut self,
        stepped: &Stepped,
        bound: Vec<(String, Value)>,
        state: &Ty,
        (read, over, count): (Block, Block, Value),
    ) -> Result<(), Declined> {
        self.names = bound;
        let next = self.value(&stepped.call, Some(state.clone()))?;
        if self.ty(next) != state {
            self.fault("a result of another type");
        }
        match &stepped.until {
            Some(until) => {
                self.names = vec![(STATE.to_string(), next)];
                let stops = self.value(until, Some(Ty::Bool))?;
                self.boolean(stops);
                let (done, again) = (self.block(&[]), self.block(&[]));
                self.end(Terminator::Branch {
                    condition: stops,
                    then: done,
                    otherwise: again,
                });
                self.at = again;
                self.jump(read, vec![next, count]);
                self.at = done;
                self.jump(over, vec![next]);
            }
            None => self.jump(read, vec![next, count]),
        }
        Ok(())
    }
}

/// The width of an integer operation; a rational one is declined on its
/// line.
fn width(site: &Site) -> Result<Width, Declined> {
    site.width
        .ok_or_else(|| unlowered(site.line)("Rat".to_string()))
}

/// The `icmp` predicate of an ordering or an equality, if `op` is one.
fn predicate(op: Operator, unsigned: bool) -> Option<&'static str> {
    Some(match (op, unsigned) {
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
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{Declined, Op, function, lower, origins};
    use crate::native::counts::insert;
    use crate::native::flow::{Gives, Instruction, Operation, Signature, Terminator, Value};
    use crate::native::ir::Code;
    use crate::native::ownership::{FaultKind, verify};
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

    /// `name` of `source` lowered, its counts inserted and verified, as
    /// text.
    fn counted(source: &str, name: &str) -> String {
        let p = program(source);
        let flow = function(&p, Code::Function(index(&p, name))).expect("lowered");
        let flow = insert(flow);
        verify(&flow).unwrap_or_else(|fault| panic!("{fault}\n{flow}"));
        flow.to_string()
    }

    fn declined(source: &str, name: &str) -> Declined {
        let p = program(source);
        match function(&p, Code::Function(index(&p, name))) {
            Ok(flow) => panic!("lowered:\n{flow}"),
            Err(why) => why,
        }
    }

    const READS: &str = "record Tag { size: i64, name: Text }
fn word(xs: List<Text>, k: i64) -> Text requires k >= 0 and k < length(xs) { xs[k] }
fn number(xs: List<i64>, k: i64) -> i64 requires k >= 0 and k < length(xs) { xs[k] }
fn byte(xs: Bytes, k: i64) -> u8 requires k >= 0 and k < length(xs) { xs[k] }
fn name(tag: Tag) -> Text { tag.name }
fn size(tag: Tag) -> i64 { tag.size }
fn joined(a: Text, b: Text) -> Text { a + b }
fn titled(m: Map<i64, Text>, k: i64) -> Text requires k in m { m[k] }
fn renamed(m: Map<Text, Text>, k: Text) -> Text requires k in m { m[k] }
fn tallied(m: Map<i64, i64>, k: i64) -> i64 requires k in m { m[k] }
fn named(m: Map<i64, Text>) -> List<i64> { keys(m) }
fn added(m: Map<Text, Text>, k: Text) -> Map<Text, Text> { insert(m, k, k) }
";

    /// What [`origins`] finds in `name` of [`READS`] when `op` is declared
    /// to give `gives`.
    fn declared(name: &str, op: &str, gives: Gives) -> Option<FaultKind> {
        let p = program(READS);
        let flow = function(&p, Code::Function(index(&p, name))).expect("lowered");
        let mut met = false;
        for block in &flow.blocks {
            for instruction in &block.instructions {
                if let Instruction::Define { op: found, .. } = instruction {
                    met |= found.to_string() == op;
                }
            }
        }
        assert!(met, "no {op}:\n{flow}");
        let tampered = |found: &Op| {
            let signature = found.signature();
            if found.to_string() == op {
                Signature {
                    result: gives,
                    ..signature
                }
            } else {
                signature
            }
        };
        origins(&flow, &p, tampered).err().map(|fault| fault.kind)
    }

    #[test]
    fn a_read_borrows_from_the_operand_that_holds_what_it_reads() {
        for (name, op) in [
            ("word", "index"),
            ("number", "index"),
            ("byte", "index"),
            ("name", "field.1"),
            ("size", "field.0"),
            ("titled", "index"),
            ("renamed", "index"),
            ("tallied", "index"),
        ] {
            assert_eq!(declared(name, op, Gives::BorrowedFrom(0)), None, "{name}");
            // The result as a new reference: its owner would let go of what
            // the operand still holds.
            assert_eq!(
                declared(name, op, Gives::Owned),
                Some(FaultKind::OwnsRead),
                "{name}"
            );
        }
        // The index for the list or the key for the map, whether what is
        // read is counted or not, and whether the key is of its type or not.
        for name in ["word", "number", "byte", "titled", "renamed", "tallied"] {
            assert_eq!(
                declared(name, "index", Gives::BorrowedFrom(1)),
                Some(FaultKind::BorrowsUnrelated(1)),
                "{name}"
            );
        }
        assert_eq!(
            declared("name", "field.1", Gives::BorrowedFrom(1)),
            Some(FaultKind::UnknownSource(1))
        );
    }

    #[test]
    fn a_new_value_borrows_from_no_operand() {
        assert_eq!(declared("joined", "concat", Gives::Owned), None);
        assert_eq!(
            declared("joined", "concat", Gives::BorrowedFrom(0)),
            Some(FaultKind::BorrowsUnrelated(0))
        );
        // The keys are a new list, and a map with an entry a new map, though
        // both hold what the map given holds.
        for (name, op) in [("named", "keys"), ("added", "insert")] {
            assert_eq!(declared(name, op, Gives::Owned), None, "{name}");
            assert_eq!(
                declared(name, op, Gives::BorrowedFrom(0)),
                Some(FaultKind::BorrowsUnrelated(0)),
                "{name}"
            );
        }
    }

    #[test]
    fn an_insertion_consumes_the_entry_and_a_lookup_borrows_from_the_map() {
        assert_eq!(
            counted(READS, "added"),
            "fn added -> Map<Text, Text> {\nb0(%0: Map<Text, Text>, %1: Text):\n  retain %1\n  \
             %2: Map<Text, Text> = insert %0, %1, %1\n  return %2\n}"
        );
        assert_eq!(
            counted(READS, "renamed"),
            "fn renamed -> Text {\nb0(%0: Map<Text, Text>, %1: Text):\n  \
             %2: Text = index &%0, &%1 (borrows %0)\n  release %1\n  retain %2\n  \
             release %0\n  return %2\n}"
        );
    }

    #[test]
    fn a_read_of_another_place_or_operand_is_rejected() {
        let p = program(READS);
        let flow = |name: &str| function(&p, Code::Function(index(&p, name))).expect("lowered");
        let read = |instruction: &mut Instruction<Op>| {
            matches!(
                instruction,
                Instruction::Define {
                    op: Op::Field(_) | Op::Index { .. },
                    ..
                }
            )
        };
        // The integer's place, read as the text.
        let mut moved = flow("name");
        for instruction in moved.blocks.iter_mut().flat_map(|b| &mut b.instructions) {
            if let Instruction::Define { op, .. } = instruction
                && *op == Op::Field(1)
            {
                *op = Op::Field(0);
            }
        }
        let found = origins(&moved, &p, Op::signature).map_err(|fault| fault.kind);
        assert_eq!(found, Err(FaultKind::BorrowsUnrelated(0)));
        // The list and its index, or the map and its key, the other way round.
        for name in ["word", "number", "titled", "renamed", "tallied"] {
            let mut swapped = flow(name);
            for instruction in swapped.blocks.iter_mut().flat_map(|b| &mut b.instructions) {
                if read(instruction)
                    && let Instruction::Define { operands, .. } = instruction
                {
                    operands.reverse();
                }
            }
            let found = origins(&swapped, &p, Op::signature).map_err(|fault| fault.kind);
            assert_eq!(found, Err(FaultKind::BorrowsUnrelated(0)), "{name}");
        }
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

    /// Each function of `conformance/native/<case>`: lowered, or why and
    /// where lowering declined it.
    fn paths(case: &str) -> Vec<String> {
        let path = format!(
            "{}/../../conformance/native/{case}/main.accord",
            env!("CARGO_MANIFEST_DIR")
        );
        let p = program(&std::fs::read_to_string(path).expect("the case"));
        (0..p.functions.len())
            .filter(|&at| {
                let f = &p.functions[at];
                !f.spec && !matches!(f.body, crate::syntax::Body::Runtime)
            })
            .map(|at| {
                let name = &p.functions[at].name;
                match function(&p, Code::Function(at)) {
                    Ok(_) => format!("{name}: flow"),
                    Err(Declined { line, what, .. }) => {
                        format!("{name}: refused on line {line}, {what}")
                    }
                }
            })
            .collect()
    }

    #[test]
    fn functions_that_need_no_runtime_are_lowered() {
        let all = |names: &[&str]| -> Vec<String> {
            names.iter().map(|name| format!("{name}: flow")).collect()
        };
        let cases: [(&str, Vec<String>); 15] = [
            ("scalars", all(&["next", "wait", "cycle", "spread", "main"])),
            (
                "variants",
                all(&["area", "same", "before", "widest", "run", "main"]),
            ),
            ("tail-million", all(&["tally", "main"])),
            (
                "text",
                all(&[
                    "joined",
                    "measured",
                    "first",
                    "inner",
                    "same",
                    "before",
                    "prefixed",
                    "shown",
                    "shown_byte",
                    "main",
                ]),
            ),
            (
                "bytes",
                all(&[
                    "lines", "ascii", "has_nul", "last", "same", "empty", "sample", "short", "main",
                ]),
            ),
            (
                "lists",
                all(&[
                    "total",
                    "longest",
                    "sized",
                    "named",
                    "missing",
                    "same",
                    "same_entry",
                    "same_named",
                    "earlier",
                    "fresh",
                    "selected",
                    "main",
                ]),
            ),
            (
                "records",
                all(&["shifted", "area", "same", "earlier", "main"]),
            ),
            ("text-loop", all(&["spin", "main"])),
            (
                "ownership-nested",
                all(&["parts_of", "taken", "label_of", "swapped", "fresh", "main"]),
            ),
            ("ownership-match", all(&["chosen", "both", "main"])),
            ("ownership-tail", all(&["walk", "main"])),
            ("ownership-tail-drop", all(&["spin", "main"])),
            ("ownership-stop", all(&["at", "main"])),
            ("ownership-stop-tail", all(&["walk", "main"])),
            ("helpers", all(&["twice", "main"])),
        ];
        for (case, expected) in cases {
            assert_eq!(paths(case), expected, "{case}");
        }
        for case in ["ownership-nested-deep", "ownership-match-arms"] {
            let found = paths(case);
            assert!(
                found.len() > 1 && found.iter().all(|p| p.ends_with(": flow")),
                "{case}: {found:?}"
            );
        }
    }

    #[test]
    fn functions_that_call_the_runtime_are_lowered_and_others_are_refused() {
        // A `fold`'s traversal, a call of the runtime, files, rationals, and
        // maps of rationals are lowered; a runtime function native code
        // doesn't provide is refused.
        let fold = paths("ownership-fold");
        assert!(
            fold.len() == 3 && fold.iter().all(|p| p.ends_with(": flow")),
            "{fold:?}"
        );
        for case in [
            "ownership-fold-until",
            "ownership-fold-machine",
            "ownership-fold-refused",
            "fold-event-too-deep",
        ] {
            let found = paths(case);
            assert!(
                found.len() > 2 && found.iter().all(|p| p.ends_with(": flow")),
                "{case}: {found:?}"
            );
        }
        assert_eq!(paths("refused-maps"), ["seen: flow", "main: flow"]);
        let write = "runtime fn write_stdout(text: Text) -> Bool / { stdout }\n\
                     fn say(t: Text) -> Bool / { stdout } { write_stdout(text: t) }";
        let said = counted(write, "say");
        assert!(
            said.contains("= runtime write_stdout &%0\n  release %0\n"),
            "{said}"
        );
        let unknown = "runtime fn custom_host() -> Bool / { stdout }\n\
                       fn ask() -> Bool / { stdout } { custom_host() }";
        assert_eq!(
            declined(unknown, "ask"),
            Declined {
                line: 2,
                what: "the runtime's `custom_host`".to_string(),
                calls: Vec::new(),
            }
        );
    }

    #[test]
    fn a_decline_names_the_calls_evaluation_reaches_before_it() {
        let source = "runtime fn custom_host() -> Bool / { stdout }\n\
                      fn one() -> i64 { 1 }\n\
                      fn two() -> i64 { 2 }\n\
                      fn wide(n: i64) -> i64 { n }\n\
                      fn mixed() -> Bool / { stdout } {\n\
                        one() + wide(n: two()) + one() == 4 and custom_host() and two() == 2\n\
                      }\n\
                      fn first() -> Bool / { stdout } { custom_host() and one() == 1 }";
        let p = program(source);
        let code = |name: &str| Code::Function(index(&p, name));
        // Each call is named once, a call's arguments before it, and none
        // past the construct declined.
        let mixed = function(&p, code("mixed")).expect_err("declined");
        assert_eq!(
            (mixed.line, mixed.what.as_str()),
            (6, "the runtime's `custom_host`")
        );
        assert_eq!(mixed.calls, vec![code("one"), code("two"), code("wide")]);
        let first = function(&p, code("first")).expect_err("declined");
        assert_eq!(first.calls, Vec::new());
    }

    #[test]
    fn a_value_only_read_is_let_go_after_its_last_read() {
        assert_eq!(
            counted("fn size(t: Text) -> i64 { length(t) }", "size"),
            "fn size -> i64 {\nb0(%0: Text):\n  %1: i64 = length &%0\n  release %0\n  return %1\n}"
        );
    }

    #[test]
    fn a_field_read_borrows_and_is_retained_only_when_it_escapes() {
        let source = "record Tag { label: Text, size: i64 }\n\
                      fn label(t: Tag) -> Text { t.label }\n\
                      fn size(t: Tag) -> i64 { t.size }";
        assert_eq!(
            counted(source, "label"),
            "fn label -> Text {\nb0(%0: record.0):\n  %1: Text = field.0 &%0 (borrows %0)\n  \
             retain %1\n  release %0\n  return %1\n}"
        );
        assert_eq!(
            counted(source, "size"),
            "fn size -> i64 {\nb0(%0: record.0):\n  %1: i64 = field.1 &%0 (borrows %0)\n  \
             release %0\n  return %1\n}"
        );
    }

    #[test]
    fn an_element_compared_is_not_counted_and_its_index_is_checked() {
        let text = counted(
            "fn first(xs: List<Text>) -> Bool requires length(xs) > 0 { xs[0] == \"a\" }",
            "first",
        );
        assert!(
            text.contains("= index &%0, &%") && text.contains("(borrows %0)"),
            "{text}"
        );
        assert!(!text.contains("retain"), "{text}");
        assert!(text.contains("order.eq &%"), "{text}");
    }

    #[test]
    fn values_built_into_a_list_a_record_or_a_variant_are_consumed() {
        let source = "record Tag { label: Text }\n\
                      enum Held { Empty, Kept(tag: Tag) }\n\
                      fn build(t: Text) -> Held { Held.Kept(tag: Tag { label: t }) }\n\
                      fn twice(t: Text) -> List<Text> { [t, t] }";
        let build = counted(source, "build");
        assert!(build.contains("= record %0\n"), "{build}");
        assert!(build.contains("= variant.1 %1\n"), "{build}");
        assert!(
            !build.contains("retain") && !build.contains("release"),
            "{build}"
        );
        let twice = counted(source, "twice");
        assert!(
            twice.contains("retain %0\n  %1: List<Text> = list %0, %0\n"),
            "{twice}"
        );
    }

    #[test]
    fn a_quantifier_is_a_loop_that_keeps_its_list_until_it_ends() {
        let p = program("fn some(xs: List<Text>) -> i64 { count x in xs: x == \"a\" }");
        let flow = insert(function(&p, Code::Function(index(&p, "some"))).expect("lowered"));
        verify(&flow).unwrap_or_else(|fault| panic!("{fault}\n{flow}"));
        let text = flow.to_string();
        // The loop's head takes the index and the tally; the jump before
        // the loop and the body's enter it.
        let head = flow
            .blocks
            .iter()
            .position(|b| b.params.len() == 2)
            .expect("a head");
        let entered = flow
            .blocks
            .iter()
            .filter(|b| matches!(&b.end, Terminator::Jump { target, .. } if target.0 == head))
            .count();
        assert_eq!(entered, 2, "{text}");
        assert!(text.contains("= element &%0, &%"), "{text}");
        assert!(
            text.contains("= tally &%") && text.contains("= next &%"),
            "{text}"
        );
        // The list is let go once, where the loop ends, and never inside it.
        let releases: Vec<usize> = flow
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.instructions.contains(&Instruction::Release(Value(0))))
            .map(|(at, _)| at)
            .collect();
        assert_eq!(releases.len(), 1, "{text}");
        assert!(
            matches!(flow.blocks[releases[0]].end, Terminator::Return(_)),
            "{text}"
        );
    }

    #[test]
    fn a_match_reads_its_arm_s_fields_from_the_value_matched() {
        let source = "enum Pick { Same, Joined(suffix: Text) }\n\
                      fn chosen(pick: Pick, base: Text) -> Text requires length(base) < 10 { match pick { | Same => base | Joined(suffix) => if length(suffix) < 10 { base + suffix } else { base } } }";
        let text = counted(source, "chosen");
        assert!(text.contains("= field.0 &%0 (borrows %0)"), "{text}");
        assert!(text.contains("= field.1 &%0 (borrows %0)"), "{text}");
        assert!(text.contains("= concat &%1, &%"), "{text}");
        assert!(text.contains("stop \"no arm matches\""), "{text}");
    }

    /// The program of `conformance/native/<case>`.
    fn case(case: &str) -> Program {
        let path = format!(
            "{}/../../conformance/native/{case}/main.accord",
            env!("CARGO_MANIFEST_DIR")
        );
        program(&std::fs::read_to_string(path).expect("the case"))
    }

    /// The first function of `p` with a body of the kind `fold` makes,
    /// lowered with its counts inserted and verified.
    fn traversal(p: &Program) -> crate::native::flow::Function<super::Op> {
        let at = (0..p.functions.len())
            .find(|&at| matches!(p.functions[at].body, crate::syntax::Body::Fold(_)))
            .expect("a traversal");
        let flow = insert(function(p, Code::Function(at)).expect("lowered"));
        verify(&flow).unwrap_or_else(|fault| panic!("{fault}\n{flow}"));
        flow
    }

    /// The blocks of `flow` that end by jumping to `target`.
    fn entering(flow: &crate::native::flow::Function<super::Op>, target: usize) -> Vec<usize> {
        flow.blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| matches!(&b.end, Terminator::Jump { target: t, .. } if t.0 == target))
            .map(|(at, _)| at)
            .collect()
    }

    fn defines(block: &crate::native::flow::BlockData<super::Op>, op: &super::Op) -> bool {
        block
            .instructions
            .iter()
            .any(|i| matches!(i, Instruction::Define { op: o, .. } if o == op))
    }

    const OPENED: &str = "runtime type Chunks\n\
        enum Opened { File(chunks: Chunks), Missing(message: Text) }\n\
        runtime fn open_file(path: Text) -> Opened / { files_read }\n";

    #[test]
    fn a_function_that_opens_files_closes_them_wherever_it_returns() {
        let source = format!(
            "{OPENED}fn opened(path: Text) -> Bool / {{ files_read }} {{ match open_file(path: path) {{ | File(chunks) => true | Missing(message) => length(message) < 0 }} }}"
        );
        let p = program(&source);
        let flow = insert(function(&p, Code::Function(index(&p, "opened"))).expect("lowered"));
        verify(&flow).unwrap_or_else(|fault| panic!("{fault}\n{flow}"));
        let text = flow.to_string();
        assert_eq!(text.matches("= mark files\n").count(), 1, "{text}");
        assert!(text.contains("= runtime open_file &%"), "{text}");
        let returns: Vec<_> = flow
            .blocks
            .iter()
            .filter(|b| matches!(b.end, Terminator::Return(_)))
            .collect();
        assert_eq!(returns.len(), 2, "{text}");
        for block in returns {
            assert!(
                defines(block, &super::Op::Close(super::Handles::Files)),
                "{text}"
            );
        }
    }

    #[test]
    fn a_tail_call_carries_the_mark_on_or_closes_and_marks_afresh() {
        let source = format!(
            "{OPENED}fn walk(chunks: Chunks, n: i64, path: Text) -> i64 / {{ files_read }} requires n >= 0 decreases n {{ if n == 0 {{ 0 }} else {{ match open_file(path: path) {{ | File(next) => walk(chunks: next, n: n - 1, path: path) | Missing(message: _) => 1 }} }} }}\n\
             fn again(n: i64, path: Text) -> i64 / {{ files_read }} requires n >= 0 decreases n {{ if n == 0 {{ 0 }} else {{ match open_file(path: path) {{ | File(next) => again(n: n - 1, path: path) | Missing(message: _) => 1 }} }} }}"
        );
        let p = program(&source);
        for (name, closes) in [("walk", false), ("again", true)] {
            let flow = insert(function(&p, Code::Function(index(&p, name))).expect("lowered"));
            verify(&flow).unwrap_or_else(|fault| panic!("{fault}\n{flow}"));
            let text = flow.to_string();
            // The head takes the parameters and the mark; the entry and
            // the tail call jump to it.
            let head = flow
                .blocks
                .iter()
                .position(|b| b.params.len() == p.functions[index(&p, name)].params.len() + 1)
                .expect("a head");
            let jumps = entering(&flow, head);
            assert_eq!(jumps.len(), 2, "{name}: {text}");
            let tail = flow.blocks[jumps[1]].clone();
            for op in [super::Op::Close, super::Op::Mark] {
                let op = op(super::Handles::Files);
                assert_eq!(defines(&tail, &op), closes, "{name}: {text}");
            }
        }
    }

    #[test]
    fn a_function_that_splits_an_input_lets_go_of_it_whatever_its_effects() {
        let p = program(
            "runtime type Chunks\n\
             runtime type Items\n\
             runtime fn items(chunks: Chunks, separator: u8, limit: i64) -> Items\n\
             fn tally(reader: Items) -> i64 { 0 }\n\
             fn split(chunks: Chunks, n: i64) -> i64 { if n == 0 { 0 } else { tally(reader: items(chunks: chunks, separator: 10, limit: 64)) } }",
        );
        for (name, marks, returns) in [("tally", 0, 0), ("split", 1, 2)] {
            let flow = insert(function(&p, Code::Function(index(&p, name))).expect("lowered"));
            verify(&flow).unwrap_or_else(|fault| panic!("{fault}\n{flow}"));
            let text = flow.to_string();
            let marked = text.matches("= mark items\n").count();
            assert_eq!(marked, marks, "{name}: {text}");
            let close = super::Op::Close(super::Handles::Items);
            let closing = flow
                .blocks
                .iter()
                .filter(|b| matches!(b.end, Terminator::Return(_)) && defines(b, &close))
                .count();
            assert_eq!(closing, returns, "{name}: {text}");
            assert!(!text.contains("mark files"), "{name}: {text}");
        }
    }

    #[test]
    fn a_function_that_opens_databases_closes_them_wherever_it_returns() {
        let p = program(
            "runtime type Database\n\
             enum DatabaseError { Duplicate, Constraint, Busy, Unavailable, Corrupt, Full, Mismatch, Failed }\n\
             enum OpenedDatabase { Connected(db: Database), NotOpened(error: DatabaseError) }\n\
             runtime fn open_database(path: Text) -> OpenedDatabase / { files_read, files_write }\n\
             fn used(db: Database) -> Bool { true }\n\
             fn opened(path: Text) -> Bool / { files_read, files_write } { match open_database(path: path) { | Connected(db) => used(db: db) | NotOpened(error) => error == Busy } }",
        );
        for (name, marks, returns) in [("used", 0, 0), ("opened", 1, 2)] {
            let flow = insert(function(&p, Code::Function(index(&p, name))).expect("lowered"));
            verify(&flow).unwrap_or_else(|fault| panic!("{fault}\n{flow}"));
            let text = flow.to_string();
            let marked = text.matches("= mark databases\n").count();
            assert_eq!(marked, marks, "{name}: {text}");
            let close = super::Op::Close(super::Handles::Databases);
            let closing = flow
                .blocks
                .iter()
                .filter(|b| matches!(b.end, Terminator::Return(_)) && defines(b, &close))
                .count();
            assert_eq!(closing, returns, "{name}: {text}");
        }
    }

    #[test]
    fn a_traversal_threads_its_state_and_holds_the_step_s_arguments_across_steps() {
        let p = case("ownership-fold-until");
        let flow = traversal(&p);
        let text = flow.to_string();
        assert!(text.contains("= item &%"), "{text}");
        assert!(text.contains("refused item %"), "{text}");
        assert!(text.contains("= failure\n"), "{text}");
        // The loop's head takes the state and the count of items read;
        // the entry, a step `until` doesn't stop and nothing else jump to
        // it.
        let read = flow
            .blocks
            .iter()
            .position(|b| b.params.len() == 2)
            .expect("the loop's head");
        let back = entering(&flow, read);
        assert_eq!(back.len(), 2, "{text}");
        // `wanted`, the step's third argument, is a parameter of the
        // traversal: retained for each step, and let go only where the
        // traversal ends, never on the way back to read the next item.
        let wanted = flow.blocks[0].params[2];
        assert!(
            !flow.blocks[back[1]]
                .instructions
                .contains(&Instruction::Release(wanted)),
            "{text}"
        );
        let releases = flow
            .blocks
            .iter()
            .filter(|b| !matches!(b.end, Terminator::Refused { .. }))
            .filter(|b| b.instructions.contains(&Instruction::Release(wanted)))
            .count();
        assert_eq!(releases, 2, "the end of the input and `until`: {text}");
        assert!(text.contains(&format!("retain {wanted}")), "{text}");
    }

    #[test]
    fn a_machine_s_traversal_counts_its_calls_from_zero_and_names_its_fold() {
        let p = case("ownership-fold-machine");
        let flow = traversal(&p);
        let text = flow.to_string();
        for op in [
            "= enter\n",
            "= leave &%",
            "= run @accord.machine.",
            "= chunk &%",
        ] {
            assert!(text.contains(op), "{op}: {text}");
        }
        assert!(text.contains("refused chunk %"), "{text}");
        assert!(!text.contains(" call "), "{text}");
        // The caller calls the traversal without counting it.
        let folded = function(&p, Code::Function(index(&p, "folded"))).expect("lowered");
        let caller = folded.to_string();
        assert!(caller.contains("= fold @accord.fn."), "{caller}");
        assert!(!caller.contains(" call "), "{caller}");
    }
}
