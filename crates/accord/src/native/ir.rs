//! A program's functions as an LLVM module: the types native code holds
//! and how they are laid out, the symbol of each function, and the
//! [`Module`] that collects the functions' definitions with the constants,
//! stop messages and helpers they use. Every function is lowered to the IR
//! with explicit ownership ([`super::lower`]), has its reference counts
//! inserted ([`super::counts`]) and verified ([`super::ownership`]), and
//! is written from that IR ([`super::emit`]); nothing else writes one
//! ([`Module::code`]). A function lowering declines is refused with the
//! construct and the line lowering names, unless a function it calls
//! before that construct is refused first ([`super::lower::Declined`]).
//!
//! Native code builds `Bool`, `u8`, `i32`, `i64`, enums, records, `Text`,
//! `Bytes`, lists, maps, sets, `if`, `let`, `match`, decision tables, calls, calls to
//! the runtime's `write_stdout`, `write_stdout_bytes`, `write_stderr`, `environment`,
//! `stdin_chunks`, `items`, `open_file`, `file_size`, `open_database`, `apply`
//! and `select`, and both kinds of `fold`. A machine's init and events are functions that give its state,
//! the record `check` declares for it; its observers are functions its
//! members call. A `fold` is a call of its traversal, a function of its
//! own.
//!
//! A record or an enum whose variants carry fields is a plain value, an
//! LLVM struct passed and returned by value, with no allocation: no type
//! contains itself, so each has a size the compiler knows. A record holds
//! its fields in their declared order. An enum with fields holds its
//! variant's place, then every variant's fields in turn, the fields of
//! the variants it isn't zero (a null pointer for a value on the heap), so
//! equality and the built-in order read every field without asking which
//! variant holds. This layout is native code's own: a C library copies
//! what crosses to code outside Accord ([`super::cabi`]).
//!
//! A `Text`, `Bytes` or a list is a pointer to the heap: a header of two
//! `i64`, the count of references and the number of elements, then the
//! elements, a `Text`'s code points as `i32`, `Bytes` as `i8`, a list's as
//! their own type. A count of 0 marks a literal, a constant never counted
//! or freed. Where a reference is counted or let go is the IR's, as
//! [`super::counts`] inserts it. The last reference to go frees the value,
//! and its elements' references with it, through the helpers here. The
//! runtime allocates and frees, and stops a run that ends with a value
//! still allocated. A map or a set is a pointer too, to nodes with the same
//! header, counted the same way; [`super::maps`] alone knows the rest of
//! their layout.
//!
//! Every value is evaluated as the interpreter evaluates it, left to right,
//! both operands of `and` and `or` included. Except at validated sites,
//! arithmetic uses overflow intrinsics and indices are checked against
//! collection lengths. Each call counts the calls running inside one
//! another, and a check that fails stops the run through the runtime's
//! `accord_stop` with the interpreter's words. A call a function makes to
//! itself in tail position is a jump back to its start. `requires`,
//! `ensures` and spec functions are erased, except `main`'s `requires`:
//! `main` is entered from the runtime with the arguments, which no proof
//! covers, so it checks them first; every other function is entered only
//! from `main`, and its callers' `requires` are proved.
//!
//! No proof-dependent flags or metadata: `nsw`, `nuw`, `!range` or
//! unreachable default. `accord_stop` is declared `cold noreturn`, a fact
//! about the runtime that its Rust type (`-> !`) guarantees, so LLVM moves
//! each stop out of the way of the code that runs. It isn't `nounwind`, nor
//! is any other function of the runtime declared so: a stop in a service
//! unwinds through the compiled code to the worker that called it, and LLVM
//! writes the tables that takes only for code that may unwind.
//!
//! A service runs the compiled code on several threads at once, so the
//! count of calls running, `@accord.depth`, is each thread's own. Everything
//! else the code writes is on the stack or the heap.

use std::collections::HashMap;
use std::hash::Hash;

use super::flow::Function as Flow;
use super::ownership::VerifiedFlow;
use crate::syntax::{Function, Program, Record, Type, Width};

/// A value native code holds, as LLVM holds it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Ty {
    Bool,
    Int(Width),
    /// An enum without fields, as its variant's place among the variants.
    Enum,
    /// The record at this place in `program.records`.
    Record(usize),
    /// The enum with fields at this place in `program.enums`.
    Variant(usize),
    /// Code points on the heap.
    Text,
    /// Bytes on the heap.
    Bytes,
    /// Elements of the type on the heap.
    List(Box<Ty>),
    /// Values of the second type by keys of the first, on the heap; without
    /// a second type, a set.
    Map(Box<Ty>, Option<Box<Ty>>),
    /// An input a `fold` reads, as the runtime numbers it: 0 for standard
    /// input, then each file `open_file` opened.
    Chunks,
    /// An input split into items, as the runtime numbers it.
    Items,
    /// An open database, as the runtime numbers it.
    Database,
    /// A linear exact-size list buffer being initialized before freezing.
    ListBuilder(Box<Ty>),
    /// A linear growable scratch buffer being populated before freezing.
    VecBuilder(Box<Ty>),
    /// A linear growable `(key, u32 index)` buffer for `sort` and `group`.
    PairBuilder(Box<Ty>),
    /// An exact rational: 16-byte tagged `{ i64 a, u64 b }`, `b == 0` -> RC `BigRat` ptr.
    Rat,
    /// A linear coalesced binary-splitting accumulator for `sum` over `Rat`.
    RatSum,
}

impl Ty {
    pub(crate) fn llvm(&self) -> String {
        match self {
            Ty::Bool => "i1".to_string(),
            Ty::Int(Width::U8) => "i8".to_string(),
            Ty::Int(Width::I32) | Ty::Enum => "i32".to_string(),
            Ty::Int(Width::I64) | Ty::Chunks | Ty::Items | Ty::Database => "i64".to_string(),
            Ty::Record(index) => format!("%accord.record.{index}"),
            Ty::Variant(index) => format!("%accord.enum.{index}"),
            Ty::Text
            | Ty::Bytes
            | Ty::List(_)
            | Ty::Map(..)
            | Ty::ListBuilder(_)
            | Ty::VecBuilder(_)
            | Ty::PairBuilder(_)
            | Ty::RatSum => "ptr".to_string(),
            Ty::Rat => "{ i64, i64 }".to_string(),
        }
    }

    /// A value of the type, written where a stop leaves nothing to return,
    /// and the value of a variant's fields before they are set.
    pub(crate) fn zero(&self) -> &'static str {
        match self {
            Ty::Bool => "false",
            Ty::Record(_) | Ty::Variant(_) | Ty::Rat => "zeroinitializer",
            Ty::Text
            | Ty::Bytes
            | Ty::List(_)
            | Ty::Map(..)
            | Ty::ListBuilder(_)
            | Ty::VecBuilder(_)
            | Ty::PairBuilder(_)
            | Ty::RatSum => "null",
            _ => "0",
        }
    }

    /// Whether `<` compares it as unsigned: a `u8`, a `Bool` or a place.
    fn unsigned(&self) -> bool {
        matches!(self, Ty::Bool | Ty::Enum | Ty::Int(Width::U8))
    }

    /// What a value on the heap holds after its header, as LLVM holds each:
    /// a `Text`'s code points, `Bytes`' bytes or a list's elements. None for
    /// a map or a set, whose entries aren't in one row.
    pub(crate) fn items(&self) -> Option<Ty> {
        match self {
            Ty::Text => Some(Ty::Int(Width::I32)),
            Ty::Bytes => Some(Ty::Int(Width::U8)),
            Ty::List(element) => Some((**element).clone()),
            _ => None,
        }
    }

    /// The type's part of a helper's symbol, unique to it.
    pub(super) fn key(&self) -> String {
        match self {
            Ty::Bool => "bool".to_string(),
            Ty::Int(width) => width.name().to_string(),
            Ty::Enum => "enum".to_string(),
            Ty::Record(index) => format!("record.{index}"),
            Ty::Variant(index) => format!("variant.{index}"),
            Ty::Text => "text".to_string(),
            Ty::Bytes => "bytes".to_string(),
            Ty::List(element) => format!("list.{}", element.key()),
            Ty::Map(key, None) => format!("set.{}", key.key()),
            Ty::Map(key, Some(value)) => format!("map.{}.{}", key.key(), value.key()),
            Ty::Chunks => "chunks".to_string(),
            Ty::Items => "items".to_string(),
            Ty::Database => "database".to_string(),
            Ty::ListBuilder(element) => format!("list-builder.{}", element.key()),
            Ty::VecBuilder(element) => format!("vec-builder.{}", element.key()),
            Ty::PairBuilder(key) => format!("pair-builder.{}", key.key()),
            Ty::Rat => "rat".to_string(),
            Ty::RatSum => "rat-sum".to_string(),
        }
    }

    /// Whether it is a linear mutable builder token: non-duplicable,
    /// non-borrowable, and consumed exactly once before returning.
    pub(crate) fn linear(&self) -> bool {
        matches!(
            self,
            Ty::ListBuilder(_) | Ty::VecBuilder(_) | Ty::PairBuilder(_) | Ty::RatSum
        )
    }

    /// Whether it is a value with a header, rather than one held inline.
    fn heap(&self) -> bool {
        self.items().is_some() || matches!(self, Ty::Map(..))
    }

    /// Whether `<` and `==` read it through a helper rather than inline.
    pub(crate) fn compound(&self) -> bool {
        self.heap() || matches!(self, Ty::Record(_) | Ty::Variant(_) | Ty::Rat)
    }
}

/// Whether a value of type `ty` holds a reference to count: it is on the
/// heap, or holds such a value among its fields.
pub(crate) fn counted(ty: &Ty, program: &Program) -> bool {
    ty.heap()
        || ty.linear()
        || matches!(ty, Ty::Rat)
        || elements(ty, program).iter().any(|e| counted(e, program))
}

/// The elements of a record or an enum with fields, in the order its
/// struct holds them; none for any other type.
pub(crate) fn elements(ty: &Ty, program: &Program) -> Vec<Ty> {
    let lowered = |fields: &[(String, Type)]| {
        fields
            .iter()
            .map(|(_, ty)| lower(ty, program).expect("lowered with its type"))
            .collect::<Vec<_>>()
    };
    match ty {
        Ty::Record(index) => lowered(&program.records[*index].fields),
        Ty::Variant(index) => std::iter::once(Ty::Int(Width::I32))
            .chain(program.enums[*index].fields.iter().flat_map(|f| lowered(f)))
            .collect(),
        _ => Vec::new(),
    }
}

/// Where the named field of `variant` sits in its enum's struct.
pub(super) fn offset(program: &Program, e: usize, variant: &str, field: &str) -> Option<usize> {
    let declared = &program.enums[e];
    let at = declared.variants.iter().position(|v| v == variant)?;
    let before: usize = declared.fields[..at].iter().map(Vec::len).sum();
    let within = declared.fields[at].iter().position(|(f, _)| f == field)?;
    Some(1 + before + within)
}

/// The record a machine's state is, which `check` or [`declare_state`]
/// declares for it.
pub(crate) fn state_type(program: &Program, machine: usize) -> Result<Ty, String> {
    lower(
        &Type::Record(program.machines[machine].name.clone()),
        program,
    )
}

/// Declares the record of `program.machines[machine]`'s state, where `check`
/// hasn't: it does only for a machine a `fold` feeds.
pub(super) fn declare_state(program: &mut Program, machine: usize) {
    let machine = &program.machines[machine];
    if program.records.iter().any(|r| r.name == machine.name) {
        return;
    }
    program.records.push(Record {
        generic: Default::default(),
        name: machine.name.clone(),
        public: machine.public,
        fields: machine.state.clone(),
        line: machine.line,
        file: machine.file,
    });
}

/// Why native emission stopped, and where.
#[derive(Debug, PartialEq)]
pub(crate) struct Refusal {
    pub line: usize,
    pub file: usize,
    pub reason: Reason,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Reason {
    Unsupported(String),
    Undecided(String),
    Ownership(String),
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
        Type::Rat => Ok(Ty::Rat),
        Type::Text => Ok(Ty::Text),
        Type::List(element) => Ok(Ty::List(Box::new(lower(element, program)?))),
        Type::Bytes => Ok(Ty::Bytes),
        Type::Map(key, value) => Ok(Ty::Map(
            Box::new(lower(key, program)?),
            Some(Box::new(lower(value, program)?)),
        )),
        Type::Set(key) => Ok(Ty::Map(Box::new(lower(key, program)?), None)),
        Type::Record(name) => {
            let Some(index) = program.records.iter().position(|r| r.name == *name) else {
                return Err(format!("`{name}` here"));
            };
            for (_, ty) in &program.records[index].fields {
                lower(ty, program)?;
            }
            Ok(Ty::Record(index))
        }
        Type::Apply(..) | Type::Parameter(_) => Err("an unspecialized type".into()),
        Type::Runtime(name) if name == "Chunks" => Ok(Ty::Chunks),
        Type::Runtime(name) if name == "Items" => Ok(Ty::Items),
        Type::Runtime(name) if name == "Database" => Ok(Ty::Database),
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

/// The struct LLVM reads a value on the heap through, its elements of
/// type `items`: `{ i64, i64, [0 x i32] }`.
fn heap_type(items: &Ty) -> String {
    format!("{{ i64, i64, [0 x {}] }}", items.llvm())
}

/// What a helper does for a type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Helper {
    /// Counts one more reference to every value on the heap it holds.
    Retain,
    /// Lets go of one reference to every value on the heap it holds,
    /// freeing each whose last reference it was.
    Release,
    /// Where one value comes against another in the built-in order: -1,
    /// 0 or 1. A `Text`, `Bytes` or a list compares element by element,
    /// then shorter first; the language orders only `Text` among them, and
    /// reads the others' only to tell whether they are equal. A map or a
    /// set has no order: 0 when equal, 1 otherwise.
    Compare,
    /// A map or a set with an entry inserted.
    Insert,
    /// Where a map or a set holds a key, or null.
    Find,
    /// The keys of a map or a set, as a list.
    Keys,
    /// Retains a value stored at a pointer, for the runtime's [`TypeDesc`].
    RetainPtr,
    /// Releases a value stored at a pointer, for the runtime's [`TypeDesc`].
    ReleasePtr,
    /// Compares two values stored at pointers, for the runtime's stable sort.
    ComparePtr,
    /// Allocates one map node from a key pointer, value list and children.
    MakeNode,
}

impl Helper {
    fn name(self) -> &'static str {
        match self {
            Helper::Retain => "retain",
            Helper::Release => "release",
            Helper::Compare => "compare",
            Helper::Insert => "insert",
            Helper::Find => "find",
            Helper::Keys => "keys",
            Helper::RetainPtr => "retain_ptr",
            Helper::ReleasePtr => "release_ptr",
            Helper::ComparePtr => "compare_ptr",
            Helper::MakeNode => "make_node",
        }
    }
}

/// A function native code writes: one of `program.functions`, by its
/// index, or a member of the machine at `program.machines[machine]`, by
/// its place among the machine's inits, events and observers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Code {
    Function(usize),
    Member { machine: usize, member: usize },
}

impl Code {
    /// The function's symbol. Symbols are numbered, so no name in the
    /// source can spell an LLVM keyword.
    pub(super) fn symbol(self) -> String {
        match self {
            Code::Function(index) => format!("@accord.fn.{index}"),
            Code::Member { machine, member } => format!("@accord.machine.{machine}.{member}"),
        }
    }

    /// The function it is, and the machine it belongs to, if any.
    pub(super) fn of(self, program: &Program) -> (&Function, Option<usize>) {
        match self {
            Code::Function(index) => (&program.functions[index], None),
            Code::Member { machine, member } => (
                program.machines[machine]
                    .members()
                    .nth(member)
                    .expect("a member of its machine"),
                Some(machine),
            ),
        }
    }
}

/// `function` with its reference counts inserted, once the verifier has
/// accepted them. A rejection names the function and the compiler fault.
pub(super) fn settled(
    function: Flow<super::lower::Op>,
    program: &Program,
) -> Result<VerifiedFlow, String> {
    VerifiedFlow::check(super::counts::insert(function), program)
        .map_err(|fault| fault_message(&fault))
}

/// How a function the verifier rejects is reported.
fn fault_message(fault: &super::ownership::Fault) -> String {
    format!(
        "compiler fault: {}: {}; this is a bug in Accord, please report it",
        fault.function,
        fault.finding()
    )
}

/// Values each kept once, numbered in the order they are first met.
struct Numbered<T>(HashMap<T, usize>);

impl<T: Eq + Hash> Numbered<T> {
    fn new() -> Numbered<T> {
        Numbered(HashMap::new())
    }

    /// The number of `value`, the next one if it is new.
    fn number(&mut self, value: T) -> usize {
        let next = self.0.len();
        *self.0.entry(value).or_insert(next)
    }

    /// The values, each at its number.
    fn in_order(&self) -> Vec<&T> {
        let mut all: Vec<(&T, usize)> = self.0.iter().map(|(value, at)| (value, *at)).collect();
        all.sort_unstable_by_key(|&(_, at)| at);
        all.into_iter().map(|(value, _)| value).collect()
    }
}

/// The functions written so far, the messages they stop with, and the
/// functions still to write.
pub(crate) struct Module<'a> {
    pub(super) proofs: Option<super::validate::proofs::Proofs>,
    pub(super) solvers: Option<&'a crate::Solvers>,
    program: &'a Program,
    /// Each function, in the order its definition is written; those after
    /// `written` are still to write.
    order: Vec<Code>,
    written: usize,
    messages: Numbered<String>,
    definitions: Vec<String>,
    /// Constants: each one's type and value.
    globals: Numbered<(String, String)>,
    /// The helpers asked for, each once.
    helpers: Vec<(Helper, Ty)>,
}

impl<'a> Module<'a> {
    pub(crate) fn new(program: &'a Program) -> Module<'a> {
        Module {
            solvers: None,
            proofs: None,
            program,
            order: Vec::new(),
            written: 0,
            messages: Numbered::new(),
            definitions: Vec::new(),
            globals: Numbered::new(),
            helpers: Vec::new(),
        }
    }

    /// The program whose functions it writes.
    pub(super) fn program(&self) -> &'a Program {
        self.program
    }

    /// The symbol of `program.functions[index]`, which is written along
    /// with every function it calls.
    #[cfg(test)]
    pub(crate) fn function(&mut self, index: usize) -> Result<String, Refusal> {
        self.code(Code::Function(index))
    }

    /// The symbol of the member at `member` among the inits, events and
    /// observers of `program.machines[machine]`, written along with every
    /// function it calls. It takes the machine's fields, which an init
    /// doesn't read, then its own parameters; an init or event gives the
    /// state.
    #[cfg(test)]
    pub(crate) fn member(&mut self, machine: usize, member: usize) -> Result<String, Refusal> {
        self.code(Code::Member { machine, member })
    }

    /// The symbol of `code`, which is written along with every function it
    /// calls.
    pub(super) fn code(&mut self, code: Code) -> Result<String, Refusal> {
        if !self.order.contains(&code) {
            self.order.push(code);
        }
        while self.written < self.order.len() {
            let next = self.order[self.written];
            self.written += 1;
            let lowered = match super::lower::function(self.program, next) {
                Ok(lowered) => lowered,
                Err(declined) => {
                    // Evaluation reaches what the function calls before the
                    // construct lowering declined, and a call builds its
                    // callee first: a callee native code doesn't build is
                    // refused before it.
                    for callee in declined.calls {
                        self.code(callee)?;
                    }
                    let (function, _) = next.of(self.program);
                    return Err(Refusal {
                        line: declined.line,
                        file: function.file,
                        reason: Reason::Unsupported(declined.what),
                    });
                }
            };
            let flow = settled(lowered, self.program).map_err(|message| {
                let (f, _) = next.of(self.program);
                Refusal {
                    line: f.line,
                    file: f.file,
                    reason: Reason::Ownership(message),
                }
            })?;
            let mut plan = None;
            if let Some(solvers) = self.solvers {
                let validated = super::validate::gate(self.program, next, &flow, solvers).map_err(
                    |reason| {
                        let (f, _) = next.of(self.program);
                        Refusal {
                            line: f.line,
                            file: f.file,
                            reason: Reason::Undecided(reason),
                        }
                    },
                )?;
                if validated && let Some(proofs) = &self.proofs {
                    plan = proofs.plan(self.program, next, &flow, solvers);
                }
            }
            let definition = super::emit::define(self, next, &flow, &plan.unwrap_or_default())?;
            self.definitions.push(definition);
        }
        Ok(code.symbol())
    }

    /// A message `accord_stop` writes, as its constant and its length.
    pub(crate) fn message(&mut self, text: &str) -> (String, usize) {
        let index = self.messages.number(text.to_string());
        (format!("@accord.message.{index}"), text.len())
    }

    /// A constant of LLVM type `ty` with value `value`, as a pointer to it.
    /// Equal constants are one, which no code can tell from two: nothing
    /// writes to a constant, and each is `unnamed_addr`.
    pub(crate) fn global(&mut self, ty: String, value: String) -> String {
        format!("@accord.constant.{}", self.globals.number((ty, value)))
    }

    /// A literal on the heap, its count 0, holding `items` of type `of`,
    /// each an LLVM constant.
    pub(crate) fn literal(&mut self, of: &Ty, items: &[String]) -> String {
        let t = of.llvm();
        let array = if items.is_empty() {
            "zeroinitializer".to_string()
        } else {
            let typed: Vec<String> = items.iter().map(|item| format!("{t} {item}")).collect();
            format!("[{}]", typed.join(", "))
        };
        let n = items.len();
        self.global(
            format!("{{ i64, i64, [{n} x {t}] }}"),
            format!("{{ i64 0, i64 {n}, [{n} x {t}] {array} }}"),
        )
    }

    /// `text` as a literal `Text`.
    pub(crate) fn text(&mut self, text: &str) -> String {
        let code_points: Vec<String> = text.chars().map(|c| u32::from(c).to_string()).collect();
        self.literal(&Ty::Int(Width::I32), &code_points)
    }

    /// The symbol of the helper that does `helper` for `ty`, written with
    /// the module.
    pub(crate) fn helper(&mut self, helper: Helper, ty: &Ty) -> String {
        let entry = (helper, ty.clone());
        if !self.helpers.contains(&entry) {
            self.helpers.push(entry);
        }
        format!("@accord.{}.{}", helper.name(), ty.key())
    }

    /// A static `TypeDesc` constant (`{ size, align, retain, release }`) for `ty`.
    pub(crate) fn type_desc(&mut self, ty: &Ty) -> String {
        let t = ty.llvm();
        let (retain, release) = if counted(ty, self.program) {
            (
                self.helper(Helper::RetainPtr, ty),
                self.helper(Helper::ReleasePtr, ty),
            )
        } else {
            ("null".to_string(), "null".to_string())
        };
        self.global(
            "{ i64, i64, ptr, ptr }".to_string(),
            format!(
                "{{ i64 ptrtoint (ptr getelementptr ({t}, ptr null, i32 1) to i64), i64 8, ptr {retain}, ptr {release} }}"
            ),
        )
    }

    /// The module's globals, its definitions and its declarations, before
    /// the entry point the caller adds.
    pub(crate) fn finish(mut self) -> String {
        let mut helpers = Vec::new();
        let mut done = 0;
        while done < self.helpers.len() {
            let (helper, ty) = self.helpers[done].clone();
            done += 1;
            helpers.push(define_helper(&mut self, helper, &ty));
        }
        let mut out = String::new();
        let program = self.program;
        for record in &program.records {
            if let Ok(ty) = lower(&Type::Record(record.name.clone()), program) {
                out.push_str(&format!("{} = type {}\n", ty.llvm(), body(&ty, program)));
            }
        }
        for e in &program.enums {
            if let Ok(ty @ Ty::Variant(_)) = lower(&Type::Enum(e.name.clone()), program) {
                out.push_str(&format!("{} = type {}\n", ty.llvm(), body(&ty, program)));
            }
        }
        out.push_str("@accord.depth = internal thread_local global i64 0\n");
        for (index, text) in self.messages.in_order().into_iter().enumerate() {
            out.push_str(&format!(
                "@accord.message.{index} = private unnamed_addr constant [{} x i8] c\"{}\"\n",
                text.len(),
                c_string(text)
            ));
        }
        for (index, (ty, value)) in self.globals.in_order().into_iter().enumerate() {
            out.push_str(&format!(
                "@accord.constant.{index} = private unnamed_addr constant {ty} {value}\n"
            ));
        }
        for definition in self.definitions.iter().chain(&helpers) {
            out.push('\n');
            out.push_str(definition);
        }
        out.push_str(COUNTS);
        out.push_str(super::maps::SIZE);
        out.push_str(
            "\ndeclare void @accord_stop(ptr, i64) cold noreturn
declare i16 @llvm.ctpop.i16(i16)
declare ptr @accord_alloc(i64, i64)
declare void @accord_free(ptr)
declare ptr @accord_text_concat(ptr, ptr, ptr, i64)
declare ptr @accord_text_slice(ptr, i64, i64, i64, ptr, i64)
declare i8 @accord_text_starts_with(ptr, ptr)
declare ptr @accord_decimal(i64)
declare i8 @accord_write_stdout(ptr)
declare i8 @accord_write_stdout_bytes(ptr, ptr)
declare i8 @accord_write_stderr(ptr)
declare ptr @accord_environment(ptr)
declare i64 @accord_stdin_chunks()
declare i64 @accord_open_file(ptr, ptr)
declare i64 @accord_files_mark()
declare void @accord_files_release(i64)
declare i64 @accord_file_size(ptr)
declare ptr @accord_chunk(i64, ptr)
declare void @accord_within(ptr, i64)
declare void @accord_refused(ptr, i64, ptr, i64, i64, ptr, i64)
declare ptr @accord_vec_new(i64)
declare ptr @accord_vec_push(ptr, ptr)
declare ptr @accord_vec_freeze(ptr)
declare ptr @accord_pairs_new(i64)
declare ptr @accord_pairs_push(ptr, ptr, i64)
declare ptr @accord_pairs_sort_gather(ptr, ptr, ptr, ptr, ptr)
declare ptr @accord_pairs_group(ptr, ptr, ptr, ptr, ptr, ptr)
declare void @accord_rat_from_i64(i64, ptr)
declare void @accord_rat_ratio(i64, i64, ptr)
declare ptr @accord_rat_parse(ptr)
declare ptr @accord_rat_format(i64, i64, i64)
declare void @accord_rat_neg(i64, i64, ptr)
declare void @accord_rat_add(i64, i64, i64, i64, ptr)
declare void @accord_rat_sub(i64, i64, i64, i64, ptr)
declare void @accord_rat_mul(i64, i64, i64, i64, ptr)
declare void @accord_rat_div(i64, i64, i64, i64, ptr)
declare i32 @accord_rat_cmp(i64, i64, i64, i64)
declare ptr @accord_rat_sum_new()
declare ptr @accord_rat_sum_push(ptr, i64, i64)
declare void @accord_rat_sum_finish(ptr, ptr)
declare i8 @accord_write_file(ptr, ptr, ptr)
declare i8 @accord_make_dir(ptr)
declare i8 @accord_remove_dir(ptr)
declare ptr @accord_temp_dir(ptr)
declare i32 @accord_list_dir(ptr, ptr)
declare ptr @accord_utf8(ptr)
declare ptr @accord_sha256(ptr)
declare i32 @accord_run_process(ptr, ptr, ptr, i64, ptr, ptr, ptr)
declare i64 @accord_items(i64, i8, i64)
declare i64 @accord_items_mark()
declare void @accord_items_release(i64)
declare ptr @accord_item(i64, i64, ptr, i64, ptr)
declare i32 @accord_open_database(ptr, ptr)
declare i64 @accord_databases_mark()
declare void @accord_databases_release(i64)
declare i32 @accord_apply(i64, ptr, ptr)
declare i32 @accord_select(i64, ptr, ptr, i64, ptr)
",
        );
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

/// Counting one more reference to a value on the heap, and one fewer,
/// which gives whether it was the last. A null pointer, an unset field of
/// a variant, and a literal, whose count is 0, are left as they are.
const COUNTS: &str = "
define internal void @accord.retain(ptr %value) {
start:
  %null = icmp eq ptr %value, null
  br i1 %null, label %done, label %held
held:
  %count = load i64, ptr %value
  %literal = icmp eq i64 %count, 0
  br i1 %literal, label %done, label %counted
counted:
  %more = add i64 %count, 1
  store i64 %more, ptr %value
  br label %done
done:
  ret void
}

define internal i1 @accord.drop(ptr %value) {
start:
  %null = icmp eq ptr %value, null
  br i1 %null, label %kept, label %held
held:
  %count = load i64, ptr %value
  %literal = icmp eq i64 %count, 0
  br i1 %literal, label %kept, label %counted
counted:
  %less = sub i64 %count, 1
  store i64 %less, ptr %value
  %last = icmp eq i64 %less, 0
  ret i1 %last
kept:
  ret i1 false
}
";

/// The struct a record or an enum with fields is: `{ i32, i64 }`.
fn body(ty: &Ty, program: &Program) -> String {
    let elements: Vec<String> = elements(ty, program).iter().map(Ty::llvm).collect();
    format!("{{ {} }}", elements.join(", "))
}

/// Lines of IR in one function, numbering its temporaries.
pub(super) struct Lines {
    pub(super) lines: Vec<String>,
    temps: usize,
}

impl Lines {
    pub(super) fn new() -> Lines {
        Lines {
            lines: Vec::new(),
            temps: 0,
        }
    }

    pub(super) fn temp(&mut self) -> String {
        self.temps += 1;
        format!("%t.{}", self.temps)
    }

    pub(super) fn label(&mut self, what: &str) -> String {
        self.temps += 1;
        format!("{what}.{}", self.temps)
    }

    pub(super) fn emit(&mut self, line: String) {
        self.lines.push(format!("  {line}"));
    }

    pub(super) fn start(&mut self, label: &str) {
        self.lines.push(format!("{label}:"));
    }

    /// Whether `l` comes before `r` and whether they are equal, both of
    /// type `ty`, in the built-in order. Neither is let go.
    pub(super) fn compare(
        &mut self,
        module: &mut Module,
        l: &str,
        r: &str,
        ty: &Ty,
    ) -> (String, String) {
        let t = ty.llvm();
        if ty.compound() {
            let helper = module.helper(Helper::Compare, ty);
            let order = self.temp();
            self.emit(format!("{order} = call i32 {helper}({t} {l}, {t} {r})"));
            let (before, equal) = (self.temp(), self.temp());
            self.emit(format!("{before} = icmp slt i32 {order}, 0"));
            self.emit(format!("{equal} = icmp eq i32 {order}, 0"));
            return (before, equal);
        }
        let before = self.temp();
        let predicate = if ty.unsigned() { "ult" } else { "slt" };
        self.emit(format!("{before} = icmp {predicate} {t} {l}, {r}"));
        let equal = self.temp();
        self.emit(format!("{equal} = icmp eq {t} {l}, {r}"));
        (before, equal)
    }

    /// Counts one more reference, or one fewer when `helper` is
    /// [`Helper::Release`], to every value on the heap `value` holds.
    pub(super) fn count(&mut self, module: &mut Module, helper: Helper, value: &str, ty: &Ty) {
        if !counted(ty, module.program) {
            return;
        }
        let symbol = if ty.heap() && helper == Helper::Retain {
            "@accord.retain".to_string()
        } else {
            module.helper(helper, ty)
        };
        self.emit(format!("call void {symbol}({} {value})", ty.llvm()));
    }

    /// A pointer to element `k` of `value`, of type `items`.
    pub(super) fn element(&mut self, value: &str, k: &str, items: &Ty) -> String {
        let at = self.temp();
        self.emit(format!(
            "{at} = getelementptr {}, ptr {value}, i64 0, i32 2, i64 {k}",
            heap_type(items)
        ));
        at
    }

    /// How many elements `value` holds.
    pub(super) fn length(&mut self, value: &str) -> String {
        let at = self.temp();
        self.emit(format!(
            "{at} = getelementptr {{ i64, i64 }}, ptr {value}, i64 0, i32 1"
        ));
        let length = self.temp();
        self.emit(format!("{length} = load i64, ptr {at}"));
        length
    }
}

/// The definition of `helper` for `ty`.
fn define_helper(module: &mut Module, helper: Helper, ty: &Ty) -> String {
    if matches!(ty, Ty::Map(..))
        && !matches!(
            helper,
            Helper::Retain | Helper::RetainPtr | Helper::ReleasePtr | Helper::ComparePtr
        )
    {
        return super::maps::define(module, helper, ty);
    }
    let t = ty.llvm();
    let symbol = format!("@accord.{}.{}", helper.name(), ty.key());
    let mut f = Lines {
        lines: Vec::new(),
        temps: 0,
    };
    let parts = elements(ty, module.program);
    let (ret, params) = match helper {
        Helper::Compare => ("i32", format!("{t} %a, {t} %b")),
        Helper::Retain | Helper::Release => ("void", format!("{t} %a")),
        Helper::RetainPtr | Helper::ReleasePtr => ("void", "ptr %p".to_string()),
        Helper::ComparePtr => ("i32", "ptr %a, ptr %b".to_string()),
        Helper::Insert | Helper::Find | Helper::Keys | Helper::MakeNode => {
            unreachable!("only a map or a set is asked for it")
        }
    };
    match (helper, ty.items()) {
        (Helper::RetainPtr, _) => {
            let x = f.temp();
            f.emit(format!("{x} = load {t}, ptr %p"));
            f.count(module, Helper::Retain, &x, ty);
            f.emit("ret void".to_string());
        }
        (Helper::ReleasePtr, _) => {
            let x = f.temp();
            f.emit(format!("{x} = load {t}, ptr %p"));
            f.count(module, Helper::Release, &x, ty);
            f.emit("ret void".to_string());
        }
        (Helper::ComparePtr, _) => {
            let (x, y) = (f.temp(), f.temp());
            f.emit(format!("{x} = load {t}, ptr %a"));
            f.emit(format!("{y} = load {t}, ptr %b"));
            let (before, equal) = f.compare(module, &x, &y, ty);
            let diff = f.temp();
            f.emit(format!("{diff} = select i1 {before}, i32 -1, i32 1"));
            let order = f.temp();
            f.emit(format!("{order} = select i1 {equal}, i32 0, i32 {diff}"));
            f.emit(format!("ret i32 {order}"));
        }
        (Helper::Retain, None) if *ty == Ty::Rat => {
            f.emit("%b = extractvalue { i64, i64 } %a, 1".to_string());
            f.emit("%is_big = icmp eq i64 %b, 0".to_string());
            f.emit("br i1 %is_big, label %big, label %done".to_string());
            f.start("big");
            f.emit("%raw = extractvalue { i64, i64 } %a, 0".to_string());
            f.emit("%ptr = inttoptr i64 %raw to ptr".to_string());
            f.emit("call void @accord.retain(ptr %ptr)".to_string());
            f.emit("br label %done".to_string());
            f.start("done");
            f.emit("ret void".to_string());
        }
        (Helper::Release, None) if *ty == Ty::Rat => {
            f.emit("%b = extractvalue { i64, i64 } %a, 1".to_string());
            f.emit("%is_big = icmp eq i64 %b, 0".to_string());
            f.emit("br i1 %is_big, label %big, label %done".to_string());
            f.start("big");
            f.emit("%raw = extractvalue { i64, i64 } %a, 0".to_string());
            f.emit("%ptr = inttoptr i64 %raw to ptr".to_string());
            f.emit("%last = call i1 @accord.drop(ptr %ptr)".to_string());
            f.emit("br i1 %last, label %free, label %done".to_string());
            f.start("free");
            f.emit("call void @accord_free(ptr %ptr)".to_string());
            f.emit("br label %done".to_string());
            f.start("done");
            f.emit("ret void".to_string());
        }
        (Helper::Compare, None) if *ty == Ty::Rat => {
            f.emit("%a1 = extractvalue { i64, i64 } %a, 0".to_string());
            f.emit("%b1 = extractvalue { i64, i64 } %a, 1".to_string());
            f.emit("%a2 = extractvalue { i64, i64 } %b, 0".to_string());
            f.emit("%b2 = extractvalue { i64, i64 } %b, 1".to_string());
            f.emit("%s1 = icmp ne i64 %b1, 0".to_string());
            f.emit("%s2 = icmp ne i64 %b2, 0".to_string());
            f.emit("%both = and i1 %s1, %s2".to_string());
            f.emit("br i1 %both, label %small, label %slow".to_string());
            f.start("small");
            f.emit("%sa1 = sext i64 %a1 to i128".to_string());
            f.emit("%sb2 = zext i64 %b2 to i128".to_string());
            f.emit("%lhs = mul i128 %sa1, %sb2".to_string());
            f.emit("%sa2 = sext i64 %a2 to i128".to_string());
            f.emit("%sb1 = zext i64 %b1 to i128".to_string());
            f.emit("%rhs = mul i128 %sa2, %sb1".to_string());
            f.emit("%lt = icmp slt i128 %lhs, %rhs".to_string());
            f.emit("%gt = icmp sgt i128 %lhs, %rhs".to_string());
            f.emit("%gt.i = select i1 %gt, i32 1, i32 0".to_string());
            f.emit("%res = select i1 %lt, i32 -1, i32 %gt.i".to_string());
            f.emit("ret i32 %res".to_string());
            f.start("slow");
            f.emit(
                "%slow_res = call i32 @accord_rat_cmp(i64 %a1, i64 %b1, i64 %a2, i64 %b2)"
                    .to_string(),
            );
            f.emit("ret i32 %slow_res".to_string());
        }
        (Helper::Retain | Helper::Release, None) => {
            for (at, part) in parts.iter().enumerate() {
                if counted(part, module.program) {
                    let x = f.temp();
                    f.emit(format!("{x} = extractvalue {t} %a, {at}"));
                    f.count(module, helper, &x, part);
                }
            }
            f.emit("ret void".to_string());
        }
        (Helper::Retain, Some(_)) => {
            f.emit("call void @accord.retain(ptr %a)".to_string());
            f.emit("ret void".to_string());
        }
        (Helper::Release, Some(items)) => {
            let last = f.temp();
            f.emit(format!("{last} = call i1 @accord.drop(ptr %a)"));
            f.emit(format!("br i1 {last}, label %free, label %done"));
            f.start("free");
            if counted(&items, module.program) {
                let length = f.length("%a");
                f.emit("br label %head".to_string());
                f.start("head");
                f.emit("%k = phi i64 [ 0, %free ], [ %next, %body ]".to_string());
                let more = f.temp();
                f.emit(format!("{more} = icmp slt i64 %k, {length}"));
                f.emit(format!("br i1 {more}, label %body, label %freed"));
                f.start("body");
                let at = f.element("%a", "%k", &items);
                let x = f.temp();
                f.emit(format!("{x} = load {}, ptr {at}", items.llvm()));
                f.count(module, Helper::Release, &x, &items);
                f.emit("%next = add i64 %k, 1".to_string());
                f.emit("br label %head".to_string());
                f.start("freed");
            }
            f.emit("call void @accord_free(ptr %a)".to_string());
            f.emit("br label %done".to_string());
            f.start("done");
            f.emit("ret void".to_string());
        }
        (Helper::Compare, None) => {
            for (at, part) in parts.iter().enumerate() {
                let (x, y) = (f.temp(), f.temp());
                f.emit(format!("{x} = extractvalue {t} %a, {at}"));
                f.emit(format!("{y} = extractvalue {t} %b, {at}"));
                let (before, equal) = f.compare(module, &x, &y, part);
                let order = f.temp();
                f.emit(format!("{order} = select i1 {before}, i32 -1, i32 1"));
                let (differ, same) = (f.label("differ"), f.label("same"));
                f.emit(format!("br i1 {equal}, label %{same}, label %{differ}"));
                f.start(&differ);
                f.emit(format!("ret i32 {order}"));
                f.start(&same);
            }
            f.emit("ret i32 0".to_string());
        }
        (Helper::Compare, Some(items)) => {
            // The same value is equal to itself: this also answers for two
            // unset fields of a variant, both null, which hold no header.
            let identical = f.temp();
            f.emit(format!("{identical} = icmp eq ptr %a, %b"));
            f.emit(format!("br i1 {identical}, label %identical, label %read"));
            f.start("identical");
            f.emit("ret i32 0".to_string());
            f.start("read");
            let (la, lb) = (f.length("%a"), f.length("%b"));
            let shorter = f.temp();
            f.emit(format!("{shorter} = icmp slt i64 {la}, {lb}"));
            let common = f.temp();
            f.emit(format!(
                "{common} = select i1 {shorter}, i64 {la}, i64 {lb}"
            ));
            f.emit("br label %head".to_string());
            f.start("head");
            f.emit("%k = phi i64 [ 0, %read ], [ %next, %same ]".to_string());
            let more = f.temp();
            f.emit(format!("{more} = icmp slt i64 %k, {common}"));
            f.emit(format!("br i1 {more}, label %body, label %end"));
            f.start("body");
            let (pa, pb) = (f.element("%a", "%k", &items), f.element("%b", "%k", &items));
            let (x, y) = (f.temp(), f.temp());
            f.emit(format!("{x} = load {}, ptr {pa}", items.llvm()));
            f.emit(format!("{y} = load {}, ptr {pb}", items.llvm()));
            let (before, equal) = f.compare(module, &x, &y, &items);
            let order = f.temp();
            f.emit(format!("{order} = select i1 {before}, i32 -1, i32 1"));
            f.emit(format!("br i1 {equal}, label %same, label %differ"));
            f.start("differ");
            f.emit(format!("ret i32 {order}"));
            f.start("same");
            f.emit("%next = add i64 %k, 1".to_string());
            f.emit("br label %head".to_string());
            f.start("end");
            let longer = f.temp();
            f.emit(format!("{longer} = icmp sgt i64 {la}, {lb}"));
            let first = f.temp();
            f.emit(format!("{first} = select i1 {shorter}, i32 -1, i32 0"));
            let order = f.temp();
            f.emit(format!("{order} = select i1 {longer}, i32 1, i32 {first}"));
            f.emit(format!("ret i32 {order}"));
        }
        (Helper::Insert | Helper::Find | Helper::Keys | Helper::MakeNode, _) => {
            unreachable!("only a map or a set is asked for it")
        }
    }
    let mut out = format!("define internal {ret} {symbol}({params}) {{\nstart:\n");
    for line in f.lines {
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::{Code, Program, Ty, settled};
    use crate::native::flow::{BlockData, Function, Terminator, Value, ValueInfo};
    use crate::native::lower::{Declined, function};
    use crate::syntax::Body;

    fn sized() -> Program {
        let sources = crate::Sources::files(vec![(
            "main.accord".into(),
            "fn size(t: Text) -> i64 { length(t) }".into(),
        )]);
        crate::package::program_of(&sources).expect("checks").0
    }

    #[test]
    fn equal_constants_and_messages_are_written_once() {
        let program = sized();
        let mut module = super::Module::new(&program);
        let words = Ty::List(Box::new(Ty::Text));
        let of = words.items().expect("a list holds items");
        let mut list = |text: &str| {
            let item = module.text(text);
            module.literal(&of, &[item])
        };
        let (one, same, other) = (list("a"), list("a"), list("b"));
        assert_eq!(one, same);
        assert_ne!(one, other);
        assert_eq!(module.message("m"), module.message("m"));
        assert_ne!(module.message("m"), module.message("n"));
        let written = module.finish();
        assert_eq!(written.matches("\n@accord.constant.").count(), 4);
        assert_eq!(written.matches("\n@accord.message.").count(), 2);
        // Each is written under the number it was given.
        assert!(
            written.contains("@accord.message.1 = private unnamed_addr constant [1 x i8] c\"n\"")
        );
    }

    #[test]
    fn a_function_the_verifier_rejects_stops_the_build() {
        // A value on the heap returned as a `Bool`: no counts can make
        // that balance.
        let function = Function {
            name: "held".to_string(),
            result: Ty::Bool,
            values: vec![ValueInfo {
                ty: Ty::Text,
                counted: true,
            }],
            blocks: vec![BlockData {
                params: vec![Value(0)],
                instructions: Vec::new(),
                end: Terminator::Return(Value(0)),
            }],
        };
        let error = settled(function, &sized()).unwrap_err();
        assert_eq!(
            error,
            "compiler fault: held: b0: %0 is a `Text` taken as a `Bool`; this is a bug in Accord, please report it"
        );
    }

    #[test]
    #[should_panic(
        expected = "compiler fault: size: lowering met a result of another type; this is a bug in Accord, please report it"
    )]
    fn a_checked_program_lowering_finds_ill_typed_stops_the_build() {
        // The checker never gives lowering a body of another type than
        // its function's: one that does is a fault, not a refusal.
        let mut program = sized();
        program.functions[0].ret = crate::syntax::Type::Bool;
        let _ = function(&program, Code::Function(0));
    }

    /// Each conformance program as `accord build` reads it, named by its
    /// path under `conformance`.
    fn conformance_sources() -> Vec<(String, crate::Sources)> {
        let root = crate::differential::conformance();
        let relative = |path: &std::path::Path| {
            let path = path.strip_prefix(&root).unwrap_or(path);
            path.display().to_string().replace('\\', "/")
        };
        let mut sources: Vec<(String, crate::Sources)> = crate::differential::programs()
            .into_iter()
            .map(|(name, files)| {
                let path = std::path::Path::new(&name);
                let sources = if path.is_absolute() && path.join(crate::MANIFEST).is_file() {
                    crate::load(path).expect("load program and its dependencies")
                } else {
                    crate::Sources::files(files)
                };
                (relative(path), sources)
            })
            .collect();
        for entry in std::fs::read_dir(root.join("native")).expect("conformance/native") {
            let case = entry.expect("a case").path();
            let source = std::fs::read_to_string(case.join("main.accord")).expect("the case");
            let files = vec![("main.accord".to_string(), source)];
            sources.push((relative(&case), crate::Sources::files(files)));
        }
        sources.sort_by(|a, b| a.0.cmp(&b.0));
        sources
    }

    /// A conformance program that checks, with its files' names and the
    /// record each machine's state is declared for every machine, as the
    /// differential test gives it, so that every member is lowered.
    fn conformance_programs(
        sources: Vec<(String, crate::Sources)>,
    ) -> Vec<(String, Program, Vec<String>)> {
        sources
            .into_iter()
            .filter_map(|(name, sources)| {
                let (mut program, names) = crate::package::program_of(&sources).ok()?;
                for machine in 0..program.machines.len() {
                    super::declare_state(&mut program, machine);
                }
                Some((name, program, names))
            })
            .collect()
    }

    fn definitions(p: &Program) -> impl Iterator<Item = Code> + '_ {
        let functions = (0..p.functions.len()).map(Code::Function);
        let members = p.machines.iter().enumerate().flat_map(|(machine, m)| {
            (0..m.members().count()).map(move |member| Code::Member { machine, member })
        });
        functions.chain(members).filter(|code| {
            let (f, _) = code.of(p);
            !f.spec && !matches!(f.body, Body::Runtime)
        })
    }

    #[test]
    fn validate_every_lowered_conformance_definition() {
        use crate::native::validate::{Verdict, check};
        // The pinned lowering corpus includes only two run cases and
        // packages imported by programs. Also check the other roots here.
        let mut sources = conformance_sources();
        let root = crate::differential::conformance();
        let mut pending = vec![root.join("run"), root.join("packages")];
        while let Some(dir) = pending.pop() {
            let mut has_source = false;
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() && !path.ends_with(".accord") {
                    pending.push(path);
                } else if path.extension().is_some_and(|ext| ext == "accord") {
                    has_source = true;
                }
            }
            let name = dir
                .strip_prefix(&root)
                .unwrap()
                .display()
                .to_string()
                .replace('\\', "/");
            // Some fixtures deliberately have invalid manifests or imports.
            if has_source
                && !sources.iter().any(|(n, _)| n == &name)
                && let Ok(files) = crate::load(&dir)
            {
                sources.push((name, files));
            }
        }
        sources.sort_by(|a, b| a.0.cmp(&b.0));
        let solvers = crate::Solvers::from_env().unwrap();
        let (mut validated, mut unsupported) = (0, 0);
        let mut failures = vec![];
        for (name, p, _) in conformance_programs(sources) {
            for code in definitions(&p) {
                let (f, _) = code.of(&p);
                let Ok(lowered) = function(&p, code) else {
                    continue;
                };
                match check(&p, code, &settled(lowered, &p).unwrap(), &solvers) {
                    Verdict::Validated => validated += 1,
                    Verdict::Unsupported => unsupported += 1,
                    other => failures.push(format!("{name} {}: {other:?}", f.name)),
                }
            }
        }
        eprintln!(
            "validated {validated}, unsupported {unsupported}, failed {}",
            failures.len()
        );
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        assert!(validated > 0 && validated + unsupported > 1400);
    }

    /// What native code does with every conformance program and function,
    /// as `refusals.txt` pins it: each program `accord build` reads, built
    /// or refused with its diagnostic, then each function and machine
    /// member that lowering declines, with the file, line and construct
    /// it names. The functions it doesn't name are lowered.
    fn coverage() -> (String, [usize; 4]) {
        use std::fmt::Write;
        let mut out = String::new();
        for (name, sources) in conformance_sources() {
            match crate::native::program(&sources).and_then(|native| native.emit(&name)) {
                Ok(_) => writeln!(out, "build {name}: built").expect("written"),
                Err(d) if d.code == crate::DiagnosticCode::TargetUnsupported => {
                    let file = d.file.as_deref().unwrap_or("");
                    writeln!(out, "build {name}: {file}:{}: {}", d.line, d.message)
                        .expect("written");
                }
                Err(_) => {}
            }
        }
        // How many functions were lowered, how many of those hold values on
        // the heap, how many call the runtime, open files or are a
        // traversal, and how many were refused, so the sweep is known to
        // reach each.
        let (mut flow, mut heap, mut runtime, mut refusals) = (0, 0, 0, 0);
        for (name, program, names) in conformance_programs(conformance_sources()) {
            for code in definitions(&program) {
                let (f, machine) = code.of(&program);
                match function(&program, code) {
                    Ok(lowered) => {
                        flow += 1;
                        heap += usize::from(lowered.values.iter().any(|v| v.counted));
                        let text = lowered.to_string();
                        let reaches = [" runtime ", " fold ", " = mark", " = chunk", " = item"];
                        runtime += usize::from(reaches.iter().any(|op| text.contains(op)));
                        settled(lowered, &program).unwrap();
                    }
                    Err(Declined { line, what, .. }) => {
                        refusals += 1;
                        let owner = machine
                            .map(|m| format!("{}.", program.machines[m].name))
                            .unwrap_or_default();
                        let file = names.get(f.file).map_or("", String::as_str);
                        writeln!(out, "{name} {owner}{}: {file}:{line}: {what}", f.name)
                            .expect("written");
                    }
                }
            }
        }
        (out, [flow, heap, runtime, refusals])
    }

    /// Every function and machine member of every conformance program that
    /// checks is lowered, its counts inserted and verified, those that call
    /// the runtime, open files or are a `fold`'s traversal included, unless
    /// it holds a construct native code doesn't build. Which functions are
    /// refused, and with what diagnostic, is pinned in `refusals.txt`, so a
    /// function lowering stops building, or a diagnostic that names another
    /// construct or line, fails here. A change that builds more removes
    /// its lines from the file.
    #[test]
    fn every_function_is_lowered_or_refused_as_pinned() {
        let (found, [flow, heap, runtime, refusals]) = coverage();
        eprintln!(
            "lowered {flow}, holding values on the heap {heap}, reaching the runtime {runtime}; refused {refusals}"
        );
        assert!(
            flow > 1400 && heap > 900 && runtime > 90 && refusals > 15,
            "lowered {flow}, holding values on the heap {heap}, reaching the runtime {runtime}, refused {refusals}"
        );
        let pinned = include_str!("refusals.txt");
        if found != pinned {
            let path = std::env::temp_dir().join("accord-native-refusals.txt");
            std::fs::write(&path, &found).expect("written");
            let differs = found
                .lines()
                .zip(pinned.lines())
                .find(|(a, b)| a != b)
                .map_or_else(
                    || "one list is longer".to_string(),
                    |(a, b)| format!("found `{a}` where `{b}` is pinned"),
                );
            panic!(
                "native coverage differs from refusals.txt: {differs}; the list found is in {}",
                path.display()
            );
        }
    }
}
