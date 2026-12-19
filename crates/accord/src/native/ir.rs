//! A program's functions as LLVM IR, written by one of two paths while the
//! backend moves to the IR with explicit ownership ([`route`]). A function
//! whose values are all scalars is lowered ([`super::lower`]), has its
//! reference counts inserted ([`super::counts`]) and verified
//! ([`super::ownership`]), and is written from that IR
//! ([`super::emit`]). Every other function is written by [`Emitter`], as
//! the rest of this page describes. Both give a function the same symbol,
//! signature, runtime calls, messages and counting of calls, so each calls
//! the other's functions.
//!
//! The emitter builds `Bool`, `u8`, `i32`, `i64`, enums,
//! records, `Text`, `Bytes`, lists, `if`, `let`, `match`, decision tables,
//! calls, calls to the runtime's `write_stdout`, `write_stderr`,
//! `environment`, `stdin_chunks`, `items`, `open_file` and `file_size`, and
//! both kinds of `fold`.
//!
//! A machine's init and events are functions that give its state, the
//! record `check` declares for it; its observers are functions its members
//! call. A `fold` becomes a call of its traversal, a loop that runs the init,
//! then reads each chunk through the runtime, checks it against the event's
//! `requires`, and applies the event to it, until the input ends or a read
//! fails. A `fold` that threads a state is a loop of the same shape over
//! the runtime's items, calling its step, and stopping early when `until`
//! holds.
//!
//! A record or an enum whose variants carry fields is a plain value, an
//! LLVM struct passed and returned by value, with no allocation: no type
//! contains itself, so each has a size the compiler knows. A record holds
//! its fields in their declared order. An enum with fields holds its
//! variant's place, then every variant's fields in turn, the fields of
//! the variants it isn't zero (a null pointer for a value on the heap), so
//! equality and the built-in order read every field without asking which
//! variant holds. This layout is native code's own: no value crosses to
//! code outside Accord yet.
//!
//! A `Text`, `Bytes` or a list is a pointer to the heap: a header of two
//! `i64`, the count of references and the number of elements, then the
//! elements, a `Text`'s code points as `i32`, `Bytes` as `i8`, a list's as
//! their own type. A count of 0 marks a literal, a constant never counted
//! or freed. Every value an expression gives is owned. Reading a name
//! counts one more reference unless indexing borrows the named collection
//! for the load. An operation lets its owned operands go once it
//! has read them, a call hands its arguments to the callee, and a function
//! lets its parameters and names go when it returns or jumps back to its
//! start. The last reference to go frees the value, and its elements'
//! references with it. The runtime allocates and frees, and stops a run
//! that ends with a value still allocated.
//!
//! Every value is evaluated as the interpreter evaluates it, left to right,
//! both operands of `and` and `or` included. Each arithmetic operation is
//! checked with an `llvm.*.with.overflow` intrinsic, each index against
//! its list's length, each call counts the calls running inside one
//! another, and a check that fails stops the run through the runtime's
//! `accord_stop` with the interpreter's words. A call a function makes to
//! itself in tail position is a jump back to its start. `requires`,
//! `ensures` and spec functions are erased, except `main`'s `requires`:
//! `main` is entered from the runtime with the arguments, which no proof
//! covers, so it checks them first; every other function is entered only
//! from `main`, and its callers' `requires` are proved.
//!
//! Nothing here relies on a proof: no `nsw`, `nuw`, `!range` or
//! unreachable default. `accord_stop` is declared `cold noreturn
//! nounwind`, a fact about the runtime that its Rust type (`-> !`) and
//! `panic = "abort"` guarantee, so LLVM moves each stop out of the way of
//! the code that runs.

use super::flow::Function as Flow;
use crate::check::holds_handle;
use crate::syntax::{
    Arith, Arm, Body, ClauseKind, ENDED, Expr, Feed, Function, INTERRUPTED, ITEM, MAX_DEPTH, Op,
    Ordered, Owner, Program, Quantifier, Range, Role, STATE, Site, Stepped, Traversal, Type, Width,
};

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
    /// An input a `fold` reads, as the runtime numbers it: 0 for standard
    /// input, then each file `open_file` opened.
    Chunks,
    /// An input split into items, as the runtime numbers it.
    Items,
}

impl Ty {
    pub(crate) fn llvm(&self) -> String {
        match self {
            Ty::Bool => "i1".to_string(),
            Ty::Int(Width::U8) => "i8".to_string(),
            Ty::Int(Width::I32) | Ty::Enum => "i32".to_string(),
            Ty::Int(Width::I64) | Ty::Chunks | Ty::Items => "i64".to_string(),
            Ty::Record(index) => format!("%accord.record.{index}"),
            Ty::Variant(index) => format!("%accord.enum.{index}"),
            Ty::Text | Ty::Bytes | Ty::List(_) => "ptr".to_string(),
        }
    }

    /// A value of the type, written where a stop leaves nothing to return,
    /// and the value of a variant's fields before they are set.
    pub(crate) fn zero(&self) -> &'static str {
        match self {
            Ty::Bool => "false",
            Ty::Record(_) | Ty::Variant(_) => "zeroinitializer",
            Ty::Text | Ty::Bytes | Ty::List(_) => "null",
            _ => "0",
        }
    }

    /// Whether `<` compares it as unsigned: a `u8`, a `Bool` or a place.
    fn unsigned(&self) -> bool {
        matches!(self, Ty::Bool | Ty::Enum | Ty::Int(Width::U8))
    }

    /// What a value on the heap holds after its header, as LLVM holds each:
    /// a `Text`'s code points, `Bytes`' bytes or a list's elements.
    pub(crate) fn items(&self) -> Option<Ty> {
        match self {
            Ty::Text => Some(Ty::Int(Width::I32)),
            Ty::Bytes => Some(Ty::Int(Width::U8)),
            Ty::List(element) => Some((**element).clone()),
            _ => None,
        }
    }

    /// The type's part of a helper's symbol, unique to it.
    fn key(&self) -> String {
        match self {
            Ty::Bool => "bool".to_string(),
            Ty::Int(width) => width.name().to_string(),
            Ty::Enum => "enum".to_string(),
            Ty::Record(index) => format!("record.{index}"),
            Ty::Variant(index) => format!("variant.{index}"),
            Ty::Text => "text".to_string(),
            Ty::Bytes => "bytes".to_string(),
            Ty::List(element) => format!("list.{}", element.key()),
            Ty::Chunks => "chunks".to_string(),
            Ty::Items => "items".to_string(),
        }
    }

    /// Whether it is a value with a header, rather than one held inline.
    fn heap(&self) -> bool {
        self.items().is_some()
    }

    /// Whether `<` and `==` read it through a helper rather than inline.
    pub(crate) fn compound(&self) -> bool {
        self.heap() || matches!(self, Ty::Record(_) | Ty::Variant(_))
    }
}

/// Whether a value of type `ty` holds a reference to count: it is on the
/// heap, or holds such a value among its fields.
pub(crate) fn counted(ty: &Ty, program: &Program) -> bool {
    ty.heap() || elements(ty, program).iter().any(|e| counted(e, program))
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
fn offset(program: &Program, e: usize, variant: &str, field: &str) -> Option<usize> {
    let declared = &program.enums[e];
    let at = declared.variants.iter().position(|v| v == variant)?;
    let before: usize = declared.fields[..at].iter().map(Vec::len).sum();
    let within = declared.fields[at].iter().position(|(f, _)| f == field)?;
    Some(1 + before + within)
}

/// The record a machine's state is, which `check` declares for it.
pub(crate) fn state_type(program: &Program, machine: usize) -> Result<Ty, String> {
    lower(
        &Type::Record(program.machines[machine].name.clone()),
        program,
    )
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
        Type::Rat => Err("Rat".into()),
        Type::Text => Ok(Ty::Text),
        Type::List(element) => Ok(Ty::List(Box::new(lower(element, program)?))),
        Type::Bytes => Ok(Ty::Bytes),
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
        Type::Apply(..) | Type::Parameter(_) => Err("an unspecialized type".into()),
        Type::Runtime(name) if name == "Chunks" => Ok(Ty::Chunks),
        Type::Runtime(name) if name == "Items" => Ok(Ty::Items),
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
    /// reads the others' only to tell whether they are equal.
    Compare,
}

impl Helper {
    fn name(self) -> &'static str {
        match self {
            Helper::Retain => "retain",
            Helper::Release => "release",
            Helper::Compare => "compare",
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

/// Which of the two writers builds a function, while both exist.
#[derive(Debug)]
pub(crate) enum Route {
    /// Lowered to the IR with explicit ownership, its counts inserted and
    /// verified, and written from that IR.
    Flow(Flow<super::lower::Op>),
    /// Written by [`Emitter`].
    Emitter,
}

/// A function takes the new path when every value it holds is a scalar
/// (`Bool`, an integer or an enum without fields, none of which holds a
/// reference to count) and its body calls no runtime function and holds
/// no `fold`: exactly when lowering accepts it. The emitter writes every
/// other function.
pub(crate) fn route(program: &Program, code: Code) -> Route {
    match super::lower::function(program, code) {
        Ok(function) => Route::Flow(function),
        Err(_) => Route::Emitter,
    }
}

/// `function` with its reference counts inserted, once the verifier has
/// accepted them. A function it rejects is a fault of the compiler: the
/// build panics, naming the function and what the verifier found, which
/// ends `accord build` with exit code 101 before it writes anything.
fn settled(function: Flow<super::lower::Op>) -> Flow<super::lower::Op> {
    let function = super::counts::insert(function);
    if let Err(fault) = super::ownership::verify(&function) {
        panic!("{}", fault_message(&fault));
    }
    function
}

/// How a function the verifier rejects is reported.
fn fault_message(fault: &super::ownership::Fault) -> String {
    format!(
        "compiler fault: {}: {}; this is a bug in Accord, please report it",
        fault.function,
        fault.finding()
    )
}

/// The functions written so far, the messages they stop with, and the
/// functions still to write.
pub(crate) struct Module<'a> {
    program: &'a Program,
    /// Each function, in the order its definition is written; those after
    /// `written` are still to write.
    order: Vec<Code>,
    written: usize,
    messages: Vec<String>,
    definitions: Vec<String>,
    /// Constants: each one's type and value.
    globals: Vec<(String, String)>,
    /// The helpers asked for, each once.
    helpers: Vec<(Helper, Ty)>,
}

impl<'a> Module<'a> {
    pub(crate) fn new(program: &'a Program) -> Module<'a> {
        Module {
            program,
            order: Vec::new(),
            written: 0,
            messages: Vec::new(),
            definitions: Vec::new(),
            globals: Vec::new(),
            helpers: Vec::new(),
        }
    }

    /// The symbol of `program.functions[index]`, which is written along
    /// with every function it calls.
    pub(crate) fn function(&mut self, index: usize) -> Result<String, Unsupported> {
        self.code(Code::Function(index))
    }

    /// The symbol of the member at `member` among the inits, events and
    /// observers of `program.machines[machine]`, written along with every
    /// function it calls. It takes the machine's fields, which an init
    /// doesn't read, then its own parameters; an init or event gives the
    /// state.
    #[cfg(test)]
    pub(crate) fn member(&mut self, machine: usize, member: usize) -> Result<String, Unsupported> {
        self.code(Code::Member { machine, member })
    }

    /// The symbol of `code`, which is written along with every function it
    /// calls.
    pub(super) fn code(&mut self, code: Code) -> Result<String, Unsupported> {
        if !self.order.contains(&code) {
            self.order.push(code);
        }
        while self.written < self.order.len() {
            let next = self.order[self.written];
            self.written += 1;
            let definition = match route(self.program, next) {
                Route::Flow(function) => super::emit::define(self, next, &settled(function))?,
                Route::Emitter => Emitter::define(self, next)?,
            };
            self.definitions.push(definition);
        }
        Ok(code.symbol())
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

    /// A constant of LLVM type `ty` with value `value`, as a pointer to it.
    pub(crate) fn global(&mut self, ty: String, value: String) -> String {
        self.globals.push((ty, value));
        format!("@accord.constant.{}", self.globals.len() - 1)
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
        out.push_str("@accord.depth = internal global i64 0\n");
        for (index, text) in self.messages.iter().enumerate() {
            out.push_str(&format!(
                "@accord.message.{index} = private unnamed_addr constant [{} x i8] c\"{}\"\n",
                text.len(),
                c_string(text)
            ));
        }
        for (index, (ty, value)) in self.globals.iter().enumerate() {
            out.push_str(&format!(
                "@accord.constant.{index} = private unnamed_addr constant {ty} {value}\n"
            ));
        }
        for definition in self.definitions.iter().chain(&helpers) {
            out.push('\n');
            out.push_str(definition);
        }
        out.push_str(COUNTS);
        out.push_str(
            "\ndeclare void @accord_stop(ptr, i64) cold noreturn nounwind
declare ptr @accord_alloc(i64, i64)
declare void @accord_free(ptr)
declare ptr @accord_text_concat(ptr, ptr, ptr, i64)
declare ptr @accord_text_slice(ptr, i64, i64, i64, ptr, i64)
declare i8 @accord_text_starts_with(ptr, ptr)
declare ptr @accord_decimal(i64)
declare i8 @accord_write_stdout(ptr)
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
declare i64 @accord_items(i64, i8)
declare ptr @accord_item(i64, i64, ptr, i64, ptr)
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
    fn compare(&mut self, module: &mut Module, l: &str, r: &str, ty: &Ty) -> (String, String) {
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
    fn element(&mut self, value: &str, k: &str, items: &Ty) -> String {
        let at = self.temp();
        self.emit(format!(
            "{at} = getelementptr {}, ptr {value}, i64 0, i32 2, i64 {k}",
            heap_type(items)
        ));
        at
    }

    /// How many elements `value` holds.
    fn length(&mut self, value: &str) -> String {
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
    };
    match (helper, ty.items()) {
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
    }
    let mut out = format!("define internal {ret} {symbol}({params}) {{\nstart:\n");
    for line in f.lines {
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("}\n");
    out
}

/// A name in scope: its value, or what native code can't read of it yet.
type Bound = (String, Result<(String, Ty), String>);

/// Writes one function's definition.
struct Emitter<'m, 'a> {
    module: &'m mut Module<'a>,
    program: &'a Program,
    function: &'a Function,
    ret: Ty,
    out: Lines,
    names: Vec<Bound>,
    /// Each parameter's slot and type, which a tail call stores into.
    slots: Vec<Option<(String, Ty)>>,
    /// The block the next instruction lands in.
    block: String,
    /// The machine the function belongs to, if it does: its observers are
    /// among the functions it calls, and its `next` is its state.
    machine: Option<usize>,
    /// Stack slots, made once on entry so a loop doesn't grow the stack.
    allocas: Vec<String>,
    /// For a function that may open files, the slot holding where the
    /// files it opens start, and whether a call it makes to itself in tail
    /// position closes them, since no parameter can carry one on.
    files: Option<(&'static str, bool)>,
}

impl<'m, 'a> Emitter<'m, 'a> {
    fn define(module: &'m mut Module<'a>, code: Code) -> Result<String, Unsupported> {
        let program = module.program;
        let (function, machine) = code.of(program);
        let here = |line: usize, what: String| Unsupported {
            line,
            file: function.file,
            what,
        };
        let traversal = match &function.body {
            Body::Fold(traversal) => Some(&**traversal),
            Body::Runtime => {
                return Err(here(function.line, "the runtime's functions".to_string()));
            }
            Body::Expr(_) | Body::Decide(..) => None,
        };
        // An init's or an event's value is its `next`: the machine's state.
        let ret = match (machine, function.machine) {
            (Some(machine), Some(member)) if member.role != Role::Observer => {
                state_type(program, machine).map_err(|what| here(function.line, what))?
            }
            _ => lower(&function.ret, program).map_err(|what| here(function.line, what))?,
        };
        let mut emitter = Emitter {
            module,
            program,
            function,
            ret,
            out: Lines {
                lines: Vec::new(),
                temps: 0,
            },
            names: Vec::new(),
            slots: Vec::new(),
            block: "start".to_string(),
            machine,
            allocas: Vec::new(),
            files: None,
        };
        // A function that may open files owns them: it takes where they
        // start on entry and closes those still open when it returns.
        let mut entry = Vec::new();
        if crate::check::owns_files(function) {
            let carries = function
                .params
                .iter()
                .any(|(_, ty)| holds_handle(ty, &program.enums, &program.records));
            entry.push("  %files.slot = alloca i64".to_string());
            entry.push("  %files.mark = call i64 @accord_files_mark()".to_string());
            entry.push("  store i64 %files.mark, ptr %files.slot".to_string());
            emitter.files = Some(("%files.slot", !carries));
        }
        let mut params = Vec::new();
        let mut loads = Vec::new();
        let mut given = Vec::new();
        for (position, (name, ty)) in function.params.iter().enumerate() {
            let ty = lower(ty, program).map_err(|what| here(function.line, what))?;
            let t = ty.llvm();
            params.push(format!("{t} %arg.{position}"));
            entry.push(format!("  %slot.{position} = alloca {t}"));
            entry.push(format!("  store {t} %arg.{position}, ptr %slot.{position}"));
            loads.push(format!(
                "  %param.{position} = load {t}, ptr %slot.{position}"
            ));
            emitter
                .slots
                .push(Some((format!("%slot.{position}"), ty.clone())));
            given.push((name.clone(), Ok((format!("%arg.{position}"), ty.clone()))));
            emitter
                .names
                .push((name.clone(), Ok((format!("%param.{position}"), ty))));
        }
        // `main` is entered from the runtime, whose arguments no proof
        // covers: its `requires` is checked on them first, as `accord run`
        // checks it, in a block a tail call doesn't jump back to.
        let first = if crate::run::is_main(function)
            && function
                .clauses
                .iter()
                .any(|c| c.kind == ClauseKind::Requires)
        {
            let body = std::mem::replace(&mut emitter.names, given);
            emitter.block = "boundary".to_string();
            for clause in function
                .clauses
                .iter()
                .filter(|c| c.kind == ClauseKind::Requires)
            {
                let (holds, _) = emitter.value(&clause.expr, Some(Ty::Bool))?;
                let broken = emitter.temp();
                emitter.emit(format!("{broken} = xor i1 {holds}, true"));
                emitter.check(&broken, &format!("the arguments break `{}`", clause.text));
            }
            emitter.names = body;
            emitter.emit("br label %start".to_string());
            emitter.start("start");
            "boundary"
        } else {
            "start"
        };
        emitter.out.lines.extend(loads);
        if let Some(traversal) = traversal {
            params.push("ptr %arg.fold".to_string());
            params.push("i64 %arg.fold.length".to_string());
            match traversal {
                Traversal::Machine(feed) => emitter.traverse(feed)?,
                Traversal::State(stepped) => emitter.thread(stepped)?,
            }
        }
        match &function.body {
            Body::Fold(_) => {}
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
            Body::Runtime => unreachable!("refused above"),
        }
        let mut out = format!(
            "; {}\ndefine internal {} {}({}) {{\nentry:\n",
            function.name.replace('\n', " "),
            emitter.ret.llvm(),
            code.symbol(),
            params.join(", ")
        );
        for line in entry.iter().chain(&emitter.allocas) {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str(&format!("  br label %{first}\n{first}:\n"));
        for line in emitter.out.lines {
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
        self.out.temp()
    }

    fn label(&mut self, what: &str) -> String {
        self.out.label(what)
    }

    fn emit(&mut self, line: String) {
        self.out.emit(line);
    }

    fn start(&mut self, label: &str) {
        self.out.start(label);
        self.block = label.to_string();
    }

    fn branch(&mut self, condition: &str, then: &str, otherwise: &str) {
        self.emit(format!(
            "br i1 {condition}, label %{then}, label %{otherwise}"
        ));
    }

    /// Counts one more reference to every value on the heap `value` holds.
    fn retain(&mut self, value: &str, ty: &Ty) {
        self.out.count(self.module, Helper::Retain, value, ty);
    }

    /// Lets go of one reference to every value on the heap `value` holds.
    fn release(&mut self, value: &str, ty: &Ty) {
        self.out.count(self.module, Helper::Release, value, ty);
    }

    /// Lets go of every name in scope, parameters included: done before
    /// the function returns or jumps back to its start.
    fn release_names(&mut self) {
        let held: Vec<(String, Ty)> = self
            .names
            .iter()
            .filter_map(|(_, bound)| bound.as_ref().ok().cloned())
            .collect();
        for (value, ty) in held {
            self.release(&value, &ty);
        }
    }

    fn compare(&mut self, l: &str, r: &str, ty: &Ty) -> (String, String) {
        self.out.compare(self.module, l, r, ty)
    }

    /// Stops the run with `message`, then returns a placeholder the stop
    /// never lets anyone read.
    fn stop(&mut self, message: &str) {
        let (constant, length) = self.module.message(message);
        self.emit(format!(
            "call void @accord_stop(ptr {constant}, i64 {length})"
        ));
        let ret = self.ret.clone();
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
                    let want = self.slots[position].as_ref().map(|(_, ty)| ty.clone());
                    values.push(self.value(arg, want)?);
                }
                self.release_names();
                if let Some((slot, true)) = self.files {
                    self.close_files(slot);
                    let mark = self.temp();
                    self.emit(format!("{mark} = call i64 @accord_files_mark()"));
                    self.emit(format!("store i64 {mark}, ptr {slot}"));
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
                let ret = self.ret.clone();
                let (value, _) = self.value(expr, Some(ret.clone()))?;
                self.release_names();
                if let Some((slot, _)) = self.files {
                    self.close_files(slot);
                }
                self.emit(format!("ret {} {value}", ret.llvm()));
                Ok(())
            }
        }
    }

    /// Closes the files opened since the mark in `slot` that are still open.
    fn close_files(&mut self, slot: &str) {
        let mark = self.temp();
        self.emit(format!("{mark} = load i64, ptr {slot}"));
        self.emit(format!("call void @accord_files_release(i64 {mark})"));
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

    /// The type of `expr` where it has one of its own; an integer literal
    /// takes the type of what it meets.
    fn hint(&self, expr: &Expr, names: &[(String, Option<Ty>)]) -> Option<Ty> {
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
            Expr::List(_, Some(element), _) => self.list_type(element).ok(),
            Expr::Index(list, ..) => self.hint(list, names).and_then(|list| list.items()),
            Expr::Variant(owner, ..) | Expr::Construct(owner, ..) => {
                lower(&Type::Enum(owner.clone()), self.program).ok()
            }
            Expr::Record(name, ..) => lower(&Type::Record(name.clone()), self.program).ok(),
            Expr::Next(..) => self
                .machine
                .and_then(|machine| state_type(self.program, machine).ok()),

            Expr::Field(_, owner, field, _) => self.field(owner.as_ref(), field).map(|(_, ty)| ty),
            Expr::Match(_, arms, _) => arms.iter().find_map(|arm| self.hint(&arm.result, names)),
            Expr::Arith(.., site) | Expr::Neg(_, site) => site.width.map(Ty::Int),
            Expr::Name(name, _) => names
                .iter()
                .rev()
                .find(|(n, _)| n == name)
                .and_then(|(_, ty)| ty.clone())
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

    fn binding(&self, name: &str) -> Option<&Bound> {
        self.names.iter().rev().find(|(n, _)| n == name)
    }

    fn named(&self, name: &str) -> Option<Ty> {
        self.binding(name)
            .and_then(|(_, bound)| bound.as_ref().ok().map(|(_, ty)| ty.clone()))
    }

    /// The binding owns the value until its scope ends. A caller that
    /// needs its own reference must retain it.
    fn borrow_name(&self, name: &str, line: usize) -> Result<(String, Ty), Unsupported> {
        match self.binding(name) {
            Some((_, Ok(bound))) => Ok(bound.clone()),
            Some((_, Err(what))) => Err(self.unsupported(line, what.clone())),
            None => Err(self.unsupported(line, format!("`{name}` here"))),
        }
    }

    /// The type of a list of `element`: `Bytes` for `u8`.
    fn list_type(&self, element: &Type) -> Result<Ty, String> {
        match lower(element, self.program)? {
            Ty::Int(Width::U8) => Ok(Ty::Bytes),
            element => Ok(Ty::List(Box::new(element))),
        }
    }

    /// `value`, an integer of type `ty`, as an `i64`.
    fn widened(&mut self, value: &str, ty: &Ty) -> String {
        let how = match ty {
            Ty::Int(Width::I64) => return value.to_string(),
            Ty::Int(Width::U8) => "zext",
            _ => "sext",
        };
        let out = self.temp();
        self.emit(format!("{out} = {how} {} {value} to i64", ty.llvm()));
        out
    }

    /// Writes `expr` and gives its value, as an operand, with its type;
    /// `want` is the type an integer literal takes. The value is owned:
    /// whoever takes it lets it go.
    fn value(&mut self, expr: &Expr, want: Option<Ty>) -> Result<(String, Ty), Unsupported> {
        match expr {
            Expr::Bool(b) => Ok((b.to_string(), Ty::Bool)),
            Expr::Int(n, line) => self.literal(*n, *line, want),
            Expr::Name(name, line) => {
                let (value, ty) = self.borrow_name(name, *line)?;
                self.retain(&value, &ty);
                Ok((value, ty))
            }
            Expr::Variant(owner, variant, line) => self.construct(owner, variant, &[], *line),
            Expr::Construct(owner, variant, args, line) => {
                self.construct(owner, variant, args, *line)
            }
            Expr::Record(name, fields, line) => {
                let ty = lower(&Type::Record(name.clone()), self.program)
                    .map_err(|what| self.unsupported(*line, what))?;
                self.record(ty, fields)
            }
            // A machine's next state, its fields in their declared order.
            Expr::Next(fields, line) => {
                let Some(machine) = self.machine else {
                    return Err(self.unsupported(*line, "`next` here"));
                };
                let ty = state_type(self.program, machine)
                    .map_err(|what| self.unsupported(*line, what))?;
                self.record(ty, fields)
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
                self.retain(&out, &ty);
                self.release(&whole, &whole_ty);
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
                    _ => whole.clone(),
                };
                self.release(&whole, &ty);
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
            Expr::Binary(op, left, right) | Expr::Order(op @ (Op::Eq | Op::Ne), left, right, _) => {
                self.binary(*op, left, right)
            }
            Expr::Order(op, left, right, ordered) => self.order(*op, left, right, ordered),
            Expr::Arith(arith, left, right, site) => {
                let width = self.width(site)?;
                let (l, _) = self.value(left, Some(Ty::Int(width)))?;
                let (r, _) = self.value(right, Some(Ty::Int(width)))?;
                let op = match arith {
                    Arith::Add => "add",
                    Arith::Sub => "sub",
                    Arith::Mul => "mul",
                    Arith::Div => return Err(self.unsupported(site.line, "Rat")),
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
                let (y, _) = self.value(otherwise, Some(tx.clone()))?;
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
                if let Some((_, Ok((value, ty)))) = self.names.pop() {
                    self.release(&value, &ty);
                }
                out
            }
            Expr::Call(name, args, site) => self.call(name, args, site),
            Expr::Text(text, _) => Ok((self.module.text(text), Ty::Text)),
            Expr::List(items, element, line) => {
                let Some(element) = element else {
                    return Err(self.unsupported(*line, "a list whose type isn't known"));
                };
                let ty = self
                    .list_type(element)
                    .map_err(|what| self.unsupported(*line, what))?;
                let of = ty.items().expect("a list holds items");
                let mut values = Vec::new();
                for item in items {
                    values.push(self.value(item, Some(of.clone()))?.0);
                }
                let size = self.temp();
                self.emit(format!(
                    "{size} = getelementptr {}, ptr null, i64 1",
                    of.llvm()
                ));
                let bytes = self.temp();
                self.emit(format!("{bytes} = ptrtoint ptr {size} to i64"));
                let list = self.temp();
                self.emit(format!(
                    "{list} = call ptr @accord_alloc(i64 {}, i64 {bytes})",
                    values.len()
                ));
                for (k, value) in values.iter().enumerate() {
                    let at = self.out.element(&list, &k.to_string(), &of);
                    self.emit(format!("store {} {value}, ptr {at}", of.llvm()));
                }
                Ok((list, ty))
            }
            Expr::Length(list, _) | Expr::TextLength(list, _) => {
                let (value, ty) = self.value(list, None)?;
                let length = self.out.length(&value);
                self.release(&value, &ty);
                Ok((length, Ty::Int(Width::I64)))
            }
            Expr::Index(list, index, site) => {
                // Evaluating the index cannot end an enclosing binding's
                // scope. A temporary, however, belongs to this expression.
                let ((value, ty), owned) = match list.as_ref() {
                    Expr::Name(name, line) => (self.borrow_name(name, *line)?, false),
                    other => (self.value(other, None)?, true),
                };
                let Some(of) = ty.items() else {
                    return Err(self.unsupported(site.line, "maps and sets"));
                };
                let (k, kt) = self.value(index, Some(Ty::Int(Width::I64)))?;
                let k = self.widened(&k, &kt);
                let length = self.out.length(&value);
                let outside = self.temp();
                self.emit(format!("{outside} = icmp uge i64 {k}, {length}"));
                self.check(&outside, &format!("`{}` is out of range", site.text));
                let at = self.out.element(&value, &k, &of);
                let out = self.temp();
                self.emit(format!("{out} = load {}, ptr {at}", of.llvm()));
                // The element may outlive either kind of collection.
                self.retain(&out, &of);
                if owned {
                    self.release(&value, &ty);
                }
                Ok((out, of))
            }
            Expr::Quantified(quantifier, name, range, condition, _) => {
                self.quantified(*quantifier, name, range, condition)
            }
            Expr::Concat(left, right, site) => {
                let (l, _) = self.value(left, Some(Ty::Text))?;
                let (r, _) = self.value(right, Some(Ty::Text))?;
                let (constant, length) = self
                    .module
                    .message(&format!("`{}` is longer than a `Text` holds", site.text));
                let out = self.temp();
                self.emit(format!(
                    "{out} = call ptr @accord_text_concat(ptr {l}, ptr {r}, ptr {constant}, i64 {length})"
                ));
                self.release(&l, &Ty::Text);
                self.release(&r, &Ty::Text);
                Ok((out, Ty::Text))
            }
            Expr::Decimal(value, site) => {
                let width = self.width(site)?;
                let (n, ty) = self.value(value, Some(Ty::Int(width)))?;
                let n = self.widened(&n, &ty);
                let out = self.temp();
                self.emit(format!("{out} = call ptr @accord_decimal(i64 {n})"));
                Ok((out, Ty::Text))
            }
            Expr::Slice(text, from, to, site) => {
                let (t, _) = self.value(text, Some(Ty::Text))?;
                let (f, ft) = self.value(from, Some(Ty::Int(Width::I64)))?;
                let f = self.widened(&f, &ft);
                let (to, one) = match to {
                    Some(to) => {
                        let (to, tt) = self.value(to, Some(Ty::Int(Width::I64)))?;
                        (self.widened(&to, &tt), 0)
                    }
                    None => ("0".to_string(), 1),
                };
                let (constant, length) = self
                    .module
                    .message(&format!("`{}` is out of range", site.text));
                let out = self.temp();
                self.emit(format!(
                    "{out} = call ptr @accord_text_slice(ptr {t}, i64 {f}, i64 {to}, i64 {one}, ptr {constant}, i64 {length})"
                ));
                self.release(&t, &Ty::Text);
                Ok((out, Ty::Text))
            }
            Expr::StartsWith(text, prefix, _) => {
                let (t, _) = self.value(text, Some(Ty::Text))?;
                let (p, _) = self.value(prefix, Some(Ty::Text))?;
                let answer = self.temp();
                self.emit(format!(
                    "{answer} = call i8 @accord_text_starts_with(ptr {t}, ptr {p})"
                ));
                self.release(&t, &Ty::Text);
                self.release(&p, &Ty::Text);
                let out = self.temp();
                self.emit(format!("{out} = icmp ne i8 {answer}, 0"));
                Ok((out, Ty::Bool))
            }
            Expr::Rational(.., site) => Err(self.unsupported(site.line, "Rat")),
            Expr::Keyed(.., site) => Err(self.unsupported(site.line, "maps and sets")),
            Expr::Build(build) => Err(self.unsupported(
                build.site.line,
                format!("`{}` over a list", build.form.name()),
            )),
            Expr::Fold(fold) => Err(self.unsupported(fold.site.line, "`fold`")),
        }
    }

    /// A record of type `ty`, its fields in the order its struct holds them.
    fn record(&mut self, ty: Ty, fields: &[(String, Expr)]) -> Result<(String, Ty), Unsupported> {
        let types = elements(&ty, self.program);
        let mut out = ty.zero().to_string();
        for (at, ((_, field), want)) in fields.iter().zip(types).enumerate() {
            let (value, _) = self.value(field, Some(want.clone()))?;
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

    /// `all`, `any` or `count` over a list's elements or its indices: the
    /// condition is evaluated for every element, as the interpreter does,
    /// and the holds are counted.
    fn quantified(
        &mut self,
        quantifier: Quantifier,
        name: &str,
        range: &Range,
        condition: &Expr,
    ) -> Result<(String, Ty), Unsupported> {
        let (list, ty) = self.value(range.list(), None)?;
        let Some(of) = ty.items() else {
            return Err(self.unsupported(range.list().line(), "maps and sets"));
        };
        let length = self.out.length(&list);
        let before = self.block.clone();
        let (head, body, done) = (self.label("head"), self.label("body"), self.label("done"));
        let (k, holds, next, more) = (self.temp(), self.temp(), self.temp(), self.temp());
        let counted = self.temp();
        self.emit(format!("br label %{head}"));
        self.start(&head);
        // The block the loop comes back from is known only once its body is
        // written: the phis name it through a placeholder.
        let back = format!("%back.{}", self.out.temps + 1);
        let phis = self.out.lines.len();
        self.emit(format!(
            "{k} = phi i64 [ 0, %{before} ], [ {next}, {back} ]"
        ));
        self.emit(format!(
            "{holds} = phi i64 [ 0, %{before} ], [ {counted}, {back} ]"
        ));
        self.emit(format!("{more} = icmp slt i64 {k}, {length}"));
        self.branch(&more, &body, &done);
        self.start(&body);
        let bound = match range {
            Range::Elements(_) => {
                let at = self.out.element(&list, &k, &of);
                let element = self.temp();
                self.emit(format!("{element} = load {}, ptr {at}", of.llvm()));
                self.retain(&element, &of);
                (element, of)
            }
            Range::Indices(_) => (k.clone(), Ty::Int(Width::I64)),
        };
        self.names.push((name.to_string(), Ok(bound)));
        let (holds_here, _) = self.value(condition, Some(Ty::Bool))?;
        if let Some((_, Ok((value, ty)))) = self.names.pop() {
            self.release(&value, &ty);
        }
        let one = self.temp();
        self.emit(format!("{one} = zext i1 {holds_here} to i64"));
        self.emit(format!("{counted} = add i64 {holds}, {one}"));
        self.emit(format!("{next} = add i64 {k}, 1"));
        self.emit(format!("br label %{head}"));
        let latch = format!("%{}", self.block);
        for line in &mut self.out.lines[phis..phis + 2] {
            *line = line.replace(&back, &latch);
        }
        self.start(&done);
        self.release(&list, &ty);
        let out = self.temp();
        match quantifier {
            Quantifier::All => self.emit(format!("{out} = icmp eq i64 {holds}, {length}")),
            Quantifier::Any => self.emit(format!("{out} = icmp ne i64 {holds}, 0")),
            Quantifier::Count => return Ok((holds, Ty::Int(Width::I64))),
        }
        Ok((out, Ty::Bool))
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
            let (value, _) = self.value(arg, Some(want.clone()))?;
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

    fn width(&self, site: &Site) -> Result<Width, Unsupported> {
        site.width.ok_or_else(|| self.unsupported(site.line, "Rat"))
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
            return self.member(left, right);
        }
        let ty = self
            .hint(left, &[])
            .or_else(|| self.hint(right, &[]))
            .unwrap_or(Ty::Int(Width::I64));
        let (l, _) = self.value(left, Some(ty.clone()))?;
        let (r, _) = self.value(right, Some(ty.clone()))?;
        let out = self.temp();
        let t = ty.llvm();
        if ty.compound() && matches!(op, Op::Eq | Op::Ne) {
            let (_, equal) = self.compare(&l, &r, &ty);
            self.release(&l, &ty);
            self.release(&r, &ty);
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

    /// Whether `right`, a list or `Bytes`, holds `left`, each evaluated in
    /// turn: every element is compared, as the interpreter compares them,
    /// and both are let go.
    fn member(&mut self, left: &Expr, right: &Expr) -> Result<(String, Ty), Unsupported> {
        let of = match self.hint(right, &[]) {
            Some(Ty::List(element)) => *element,
            Some(Ty::Bytes) => Ty::Int(Width::U8),
            _ => return Err(self.unsupported(right.line(), "`in` here")),
        };
        let (item, _) = self.value(left, Some(of.clone()))?;
        let (list, ty) = self.value(right, None)?;

        let length = self.out.length(&list);
        let before = self.block.clone();
        let (head, body, done) = (self.label("head"), self.label("body"), self.label("done"));
        let (k, found, next, more, seen) = (
            self.temp(),
            self.temp(),
            self.temp(),
            self.temp(),
            self.temp(),
        );
        self.emit(format!("br label %{head}"));
        self.start(&head);
        let back = format!("%back.{}", self.out.temps + 1);
        let phis = self.out.lines.len();
        self.emit(format!(
            "{k} = phi i64 [ 0, %{before} ], [ {next}, {back} ]"
        ));
        self.emit(format!(
            "{found} = phi i1 [ false, %{before} ], [ {seen}, {back} ]"
        ));
        self.emit(format!("{more} = icmp slt i64 {k}, {length}"));
        self.branch(&more, &body, &done);
        self.start(&body);
        let at = self.out.element(&list, &k, &of);
        let element = self.temp();
        self.emit(format!("{element} = load {}, ptr {at}", of.llvm()));
        let (_, equal) = self.compare(&element, &item, &of);
        self.emit(format!("{seen} = or i1 {found}, {equal}"));
        self.emit(format!("{next} = add i64 {k}, 1"));
        self.emit(format!("br label %{head}"));
        let latch = format!("%{}", self.block);
        for line in &mut self.out.lines[phis..phis + 2] {
            *line = line.replace(&back, &latch);
        }
        self.start(&done);
        self.release(&item, &of);
        self.release(&list, &ty);
        Ok((found, Ty::Bool))
    }

    /// An ordering in the built-in order: `false` first, an enum's variants
    /// as declared and then by their fields, a record by its fields in turn,
    /// a `Text` by its code points in turn, a shorter one first.
    fn order(
        &mut self,
        op: Op,
        left: &Expr,
        right: &Expr,
        ordered: &Ordered,
    ) -> Result<(String, Ty), Unsupported> {
        let ty =
            lower(&ordered.ty, self.program).map_err(|what| self.unsupported(left.line(), what))?;
        let (l, _) = self.value(left, Some(ty.clone()))?;
        let (r, _) = self.value(right, Some(ty.clone()))?;
        let (before, equal) = self.compare(&l, &r, &ty);
        self.release(&l, &ty);
        self.release(&r, &ty);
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
    /// toward the calls a run may hold inside one another. The callee takes
    /// the arguments and lets them go.
    fn call(
        &mut self,
        name: &str,
        args: &[(Option<String>, Expr)],
        site: &Site,
    ) -> Result<(String, Ty), Unsupported> {
        let Some((code, callee)) = self.callee(name) else {
            return Err(self.unsupported(site.line, format!("`{name}` here")));
        };
        match callee.body {
            Body::Runtime => return self.runtime(callee, args, site),
            Body::Fold(_) => return self.fold(code, callee, args, site),
            Body::Expr(_) | Body::Decide(..) => {}
        }
        let mut values = Vec::new();
        for ((_, arg), (_, ty)) in args.iter().zip(&callee.params) {
            let want = lower(ty, self.program).map_err(|what| self.unsupported(site.line, what))?;
            let (value, _) = self.value(arg, Some(want.clone()))?;
            values.push(format!("{} {value}", want.llvm()));
        }
        let ret =
            lower(&callee.ret, self.program).map_err(|what| self.unsupported(site.line, what))?;
        let symbol = self.module.code(code)?;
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

    /// A call to a function the runtime provides, which borrows its
    /// arguments: they are let go once it returns. It runs no Accord code,
    /// so it doesn't count toward the calls inside one another, as in the
    /// interpreter.
    fn runtime(
        &mut self,
        callee: &Function,
        args: &[(Option<String>, Expr)],
        site: &Site,
    ) -> Result<(String, Ty), Unsupported> {
        let name = callee.name.as_str();
        if name == "items" {
            let [(_, chunks), (_, separator)] = args else {
                return Err(self.unsupported(site.line, format!("`{name}` here")));
            };
            let (chunks, _) = self.value(chunks, Some(Ty::Chunks))?;
            let (separator, _) = self.value(separator, Some(Ty::Int(Width::U8)))?;
            let out = self.temp();
            self.emit(format!(
                "{out} = call i64 @accord_items(i64 {chunks}, i8 {separator})"
            ));
            return Ok((out, Ty::Items));
        }
        if name == "stdin_chunks" {
            let out = self.temp();
            self.emit(format!("{out} = call i64 @accord_stdin_chunks()"));
            return Ok((out, Ty::Chunks));
        }
        let known = [
            "write_stdout",
            "write_stderr",
            "environment",
            "open_file",
            "file_size",
        ];
        if !known.contains(&name) {
            return Err(self.unsupported(site.line, format!("the runtime's `{name}`")));
        }
        let [(_, arg)] = args else {
            return Err(self.unsupported(site.line, format!("`{name}` here")));
        };
        let (text, _) = self.value(arg, Some(Ty::Text))?;
        if matches!(name, "write_stdout" | "write_stderr") {
            let out = self.temp();
            self.emit(format!("{out} = call i8 @accord_{name}(ptr {text})"));
            self.release(&text, &Ty::Text);
            let written = self.temp();
            self.emit(format!("{written} = icmp ne i8 {out}, 0"));
            return Ok((written, Ty::Bool));
        }
        let ty =
            lower(&callee.ret, self.program).map_err(|what| self.unsupported(site.line, what))?;
        let Ty::Variant(e) = ty else {
            return Err(self.unsupported(site.line, format!("`{name}` here")));
        };
        let at = |variant: &str, field: &str| offset(self.program, e, variant, field);
        let place = |variant: &str| {
            self.program.enums[e]
                .variants
                .iter()
                .position(|v| v == variant)
        };
        let refused = || self.unsupported(site.line, format!("`{name}` here"));
        match name {
            // `Set(value)` with the value the runtime gave, or `Unset` for
            // null.
            "environment" => {
                let (Some(set), Some(unset), Some(value_at)) =
                    (place("Set"), place("Unset"), at("Set", "value"))
                else {
                    return Err(refused());
                };
                let out = self.temp();
                self.emit(format!("{out} = call ptr @accord_environment(ptr {text})"));
                self.release(&text, &Ty::Text);
                let missing = self.temp();
                self.emit(format!("{missing} = icmp eq ptr {out}, null"));
                let tag = self.temp();
                self.emit(format!(
                    "{tag} = select i1 {missing}, i32 {unset}, i32 {set}"
                ));
                Ok((self.variant(&ty, &tag, &[(value_at, "ptr", &out)]), ty))
            }
            // `File(chunks)`, or `Missing(message)` with the reason the
            // runtime gave, which it writes to a slot it is given.
            "open_file" => {
                let (Some(file), Some(missing), Some(chunks_at), Some(message_at)) = (
                    place("File"),
                    place("Missing"),
                    at("File", "chunks"),
                    at("Missing", "message"),
                ) else {
                    return Err(refused());
                };
                let slot = self.slot("ptr");
                self.emit(format!("store ptr null, ptr {slot}"));
                let handle = self.temp();
                self.emit(format!(
                    "{handle} = call i64 @accord_open_file(ptr {text}, ptr {slot})"
                ));
                self.release(&text, &Ty::Text);
                let message = self.temp();
                self.emit(format!("{message} = load ptr, ptr {slot}"));
                let opened = self.temp();
                self.emit(format!("{opened} = icmp sge i64 {handle}, 0"));
                let tag = self.temp();
                self.emit(format!(
                    "{tag} = select i1 {opened}, i32 {file}, i32 {missing}"
                ));
                let chunks = self.temp();
                self.emit(format!(
                    "{chunks} = select i1 {opened}, i64 {handle}, i64 0"
                ));
                let fields = [(chunks_at, "i64", &chunks), (message_at, "ptr", &message)];
                Ok((self.variant(&ty, &tag, &fields), ty))
            }
            // `Regular(bytes)` for a size, `Other` for -1, `Unknown` for -2.
            _ => {
                let (Some(regular), Some(other), Some(unknown), Some(bytes_at)) = (
                    place("Regular"),
                    place("Other"),
                    place("Unknown"),
                    at("Regular", "bytes"),
                ) else {
                    return Err(refused());
                };
                let size = self.temp();
                self.emit(format!("{size} = call i64 @accord_file_size(ptr {text})"));
                self.release(&text, &Ty::Text);
                let (sized, is_other) = (self.temp(), self.temp());
                self.emit(format!("{sized} = icmp sge i64 {size}, 0"));
                self.emit(format!("{is_other} = icmp eq i64 {size}, -1"));
                let (unsized_tag, tag) = (self.temp(), self.temp());
                self.emit(format!(
                    "{unsized_tag} = select i1 {is_other}, i32 {other}, i32 {unknown}"
                ));
                self.emit(format!(
                    "{tag} = select i1 {sized}, i32 {regular}, i32 {unsized_tag}"
                ));
                let bytes = self.temp();
                self.emit(format!("{bytes} = select i1 {sized}, i64 {size}, i64 0"));
                Ok((self.variant(&ty, &tag, &[(bytes_at, "i64", &bytes)]), ty))
            }
        }
    }

    /// A value of `ty`, an enum with fields, of the variant at place `tag`,
    /// with each field given at its offset: the fields of every variant
    /// it isn't must be given as zero.
    fn variant(&mut self, ty: &Ty, tag: &str, fields: &[(usize, &str, &String)]) -> String {
        let t = ty.llvm();
        let mut out = self.temp();
        self.emit(format!(
            "{out} = insertvalue {t} zeroinitializer, i32 {tag}, 0"
        ));
        for (at, field_ty, value) in fields {
            let next = self.temp();
            self.emit(format!(
                "{next} = insertvalue {t} {out}, {field_ty} {value}, {at}"
            ));
            out = next;
        }
        out
    }

    /// A stack slot of LLVM type `ty`, made on entry.
    fn slot(&mut self, ty: &str) -> String {
        let slot = format!("%local.{}", self.temp().trim_start_matches("%t."));
        self.allocas.push(format!("  {slot} = alloca {ty}"));
        slot
    }

    /// A `fold`: a call of its traversal, the runtime's loop, which runs no
    /// code of the function's own, so it doesn't count toward the calls
    /// inside one another, as in the interpreter. It takes the init's
    /// arguments, then the chunks, then the `fold` as written, which a stop
    /// inside the traversal names.
    fn fold(
        &mut self,
        code: Code,
        callee: &Function,
        args: &[(Option<String>, Expr)],
        site: &Site,
    ) -> Result<(String, Ty), Unsupported> {
        let mut values = Vec::new();
        for ((_, arg), (_, ty)) in args.iter().zip(&callee.params) {
            let want = lower(ty, self.program).map_err(|what| self.unsupported(site.line, what))?;
            let (value, _) = self.value(arg, Some(want.clone()))?;
            values.push(format!("{} {value}", want.llvm()));
        }
        let ret =
            lower(&callee.ret, self.program).map_err(|what| self.unsupported(site.line, what))?;
        let symbol = self.module.code(code)?;
        let (written, length) = self.module.message(&site.text);
        values.push(format!("ptr {written}"));
        values.push(format!("i64 {length}"));
        let out = self.temp();
        self.emit(format!(
            "{out} = call {} {symbol}({})",
            ret.llvm(),
            values.join(", ")
        ));
        Ok((out, ret))
    }

    /// Checks each `requires` of `taker` of the names bound to its
    /// parameters, and stops the run when one breaks, as the interpreter
    /// does: what the `fold` read, its `noun` number `count`, breaks it.
    fn admitted(&mut self, taker: &Function, noun: &str, count: &str) -> Result<(), Unsupported> {
        for clause in taker
            .clauses
            .iter()
            .filter(|c| c.kind == ClauseKind::Requires)
        {
            let (holds, _) = self.value(&clause.expr, Some(Ty::Bool))?;
            let (stop, go) = (self.label("refused"), self.label("admitted"));
            self.branch(&holds, &go, &stop);
            self.start(&stop);
            let (noun, noun_length) = self.module.message(noun);
            let (rest, length) = self
                .module
                .message(&format!(" breaks `{}` of `{}`", clause.text, taker.name));
            self.emit(format!(
                "call void @accord_refused(ptr %arg.fold, i64 %arg.fold.length, ptr {noun}, i64 {noun_length}, i64 {count}, ptr {rest}, i64 {length})"
            ));
            let ret = self.ret.clone();
            self.emit(format!("ret {} {}", ret.llvm(), ret.zero()));
            self.start(&go);
        }
        Ok(())
    }

    /// A traversal that threads a state through a step: for each item the
    /// runtime gives, which it stops on when the item isn't UTF-8 up to
    /// U+2FFFF, the step's `requires` checked of its arguments and the step
    /// called on them, until the input ends, a read fails, or `until` holds
    /// of the state the step gave. The step is called from here as from the
    /// function holding the `fold`, as in the interpreter.
    fn thread(&mut self, stepped: &'a Stepped) -> Result<(), Unsupported> {
        let program = self.program;
        let line = self.function.line;
        let refused =
            |emitter: &Self| emitter.unsupported(line, format!("`{}` here", stepped.step));
        let (Some((_, step)), Expr::Call(_, step_args, _)) =
            (self.callee(&stepped.step), &stepped.call)
        else {
            return Err(refused(self));
        };
        let Ty::Variant(e) = self.ret else {
            return Err(refused(self));
        };
        let tag = |variant: &str| program.enums[e].variants.iter().position(|v| v == variant);
        let (Some(ended), Some(stopped), Some(ended_at), Some(stopped_at), Some(message_at)) = (
            tag(ENDED),
            tag(INTERRUPTED),
            offset(program, e, ENDED, "state"),
            offset(program, e, INTERRUPTED, "state"),
            offset(program, e, INTERRUPTED, "message"),
        ) else {
            return Err(refused(self));
        };
        // The traversal's parameters: the first state, the items, then the
        // step's other arguments, each named as the step's parameter.
        let given = std::mem::take(&mut self.names);
        let [(_, Ok((first, state))), (_, Ok((items, _))), others @ ..] = given.as_slice() else {
            return Err(refused(self));
        };
        let others: Vec<Bound> = others.to_vec();
        let s = state.llvm();
        let state_slot = self.slot(&s);
        let read_slot = self.slot("i64");
        let message_slot = self.slot("ptr");
        self.emit(format!("store {s} {first}, ptr {state_slot}"));
        self.emit(format!("store i64 0, ptr {read_slot}"));
        let (read, take, over) = (self.label("read"), self.label("take"), self.label("over"));
        self.emit(format!("br label %{read}"));
        self.start(&read);
        self.emit(format!("store ptr null, ptr {message_slot}"));
        let (before, count) = (self.temp(), self.temp());
        self.emit(format!("{before} = load i64, ptr {read_slot}"));
        self.emit(format!("{count} = add i64 {before}, 1"));
        let item = self.temp();
        self.emit(format!(
            "{item} = call ptr @accord_item(i64 {items}, i64 {count}, ptr %arg.fold, i64 %arg.fold.length, ptr {message_slot})"
        ));
        let end = self.temp();
        self.emit(format!("{end} = icmp eq ptr {item}, null"));
        self.branch(&end, &over, &take);
        self.start(&take);
        self.emit(format!("store i64 {count}, ptr {read_slot}"));
        let now = self.temp();
        self.emit(format!("{now} = load {s}, ptr {state_slot}"));
        let mut bound = vec![
            (STATE.to_string(), Ok((now.clone(), state.clone()))),
            (ITEM.to_string(), Ok((item.clone(), Ty::Text))),
        ];
        bound.extend(others.iter().cloned());
        // The step's `requires`, of its parameters bound to its arguments.
        self.names = step
            .params
            .iter()
            .zip(step_args)
            .map(|((param, _), (_, arg))| {
                let value = match arg {
                    Expr::Name(name, _) => bound
                        .iter()
                        .find(|(n, _)| n == name)
                        .map(|(_, b)| b.clone()),
                    _ => None,
                };
                (
                    param.clone(),
                    value.unwrap_or_else(|| Err("an argument here".to_string())),
                )
            })
            .collect();
        self.admitted(step, "item", &count)?;
        self.names = bound;
        let (next, _) = self.value(&stepped.call, Some(state.clone()))?;
        self.release(&now, state);
        self.release(&item, &Ty::Text);
        self.emit(format!("store {s} {next}, ptr {state_slot}"));
        match &stepped.until {
            Some(until) => {
                self.names = vec![(STATE.to_string(), Ok((next, state.clone())))];
                let (stops, _) = self.value(until, Some(Ty::Bool))?;
                self.branch(&stops, &over, &read);
            }
            None => self.emit(format!("br label %{read}")),
        }
        self.names = others;
        self.start(&over);
        self.release_names();
        let (message, last) = (self.temp(), self.temp());
        self.emit(format!("{message} = load ptr, ptr {message_slot}"));
        self.emit(format!("{last} = load {s}, ptr {state_slot}"));
        let failed = self.temp();
        self.emit(format!("{failed} = icmp ne ptr {message}, null"));
        let (ended_block, stopped_block) = (self.label("ended"), self.label("interrupted"));
        self.branch(&failed, &stopped_block, &ended_block);
        let ret = self.ret.clone();
        self.start(&ended_block);
        let value = self.variant(&ret, &ended.to_string(), &[(ended_at, &s, &last)]);
        self.emit(format!("ret {} {value}", ret.llvm()));
        self.start(&stopped_block);
        let fields = [
            (stopped_at, s.as_str(), &last),
            (message_at, "ptr", &message),
        ];
        let value = self.variant(&ret, &stopped.to_string(), &fields);
        self.emit(format!("ret {} {value}", ret.llvm()));
        Ok(())
    }

    /// A traversal's body: the init on its arguments, then, for each chunk
    /// the runtime reads, the event's `requires` checked of it and the
    /// event applied to it, until the input ends, giving `Ended`, or a read
    /// fails, giving `Interrupted` with the reason. The init and the events
    /// run as the interpreter runs them: none of the calls around the
    /// `fold` counts toward the calls inside one another, and a stop inside
    /// them names the `fold`.
    fn traverse(&mut self, feed: &'a Feed) -> Result<(), Unsupported> {
        let program = self.program;
        let line = self.function.line;
        let refused =
            |emitter: &Self| emitter.unsupported(line, format!("`{}` here", feed.machine.name));
        let Some(machine) = program
            .machines
            .iter()
            .position(|m| m.name == feed.machine.name)
        else {
            return Err(refused(self));
        };
        let declared = &program.machines[machine];
        let place = |name: &str| declared.members().position(|f| f.name == name);
        let (Some(init), Some(event)) = (place(&feed.init), place(&feed.event)) else {
            return Err(refused(self));
        };
        let event_fn = declared.members().nth(event).expect("placed above");
        let state = state_type(program, machine).map_err(|what| self.unsupported(line, what))?;
        let Ty::Variant(e) = self.ret else {
            return Err(refused(self));
        };
        let tag = |variant: &str| program.enums[e].variants.iter().position(|v| v == variant);
        let (Some(ended), Some(stopped), Some(ended_at), Some(stopped_at), Some(message_at)) = (
            tag(ENDED),
            tag(INTERRUPTED),
            offset(program, e, ENDED, "state"),
            offset(program, e, INTERRUPTED, "state"),
            offset(program, e, INTERRUPTED, "message"),
        ) else {
            return Err(refused(self));
        };
        let init_symbol = self.module.code(Code::Member {
            machine,
            member: init,
        })?;
        let event_symbol = self.module.code(Code::Member {
            machine,
            member: event,
        })?;
        let s = state.llvm();
        let fields = elements(&state, program);
        let state_slot = self.slot(&s);
        let read_slot = self.slot("i64");
        let message_slot = self.slot("ptr");
        // The traversal's parameters: the init's own, then the chunks.
        let given: Vec<(String, Ty)> = std::mem::take(&mut self.names)
            .into_iter()
            .filter_map(|(_, bound)| bound.ok())
            .collect();
        let Some(((chunks, _), init_args)) = given.split_last() else {
            return Err(refused(self));
        };
        self.emit("call void @accord_within(ptr %arg.fold, i64 %arg.fold.length)".to_string());
        let saved = self.temp();
        self.emit(format!("{saved} = load i64, ptr @accord.depth"));
        self.emit("store i64 0, ptr @accord.depth".to_string());
        let mut args: Vec<String> = fields
            .iter()
            .map(|ty| format!("{} {}", ty.llvm(), ty.zero()))
            .collect();
        args.extend(
            init_args
                .iter()
                .map(|(value, ty)| format!("{} {value}", ty.llvm())),
        );
        let first = self.temp();
        self.emit(format!(
            "{first} = call {s} {init_symbol}({})",
            args.join(", ")
        ));
        self.emit(format!("store {s} {first}, ptr {state_slot}"));
        self.emit(format!("store i64 0, ptr {read_slot}"));
        let (read, take, over) = (self.label("read"), self.label("take"), self.label("over"));
        self.emit(format!("br label %{read}"));
        self.start(&read);
        self.emit(format!("store ptr null, ptr {message_slot}"));
        let chunk = self.temp();
        self.emit(format!(
            "{chunk} = call ptr @accord_chunk(i64 {chunks}, ptr {message_slot})"
        ));
        let end = self.temp();
        self.emit(format!("{end} = icmp eq ptr {chunk}, null"));
        self.branch(&end, &over, &take);
        self.start(&take);
        let (before, count) = (self.temp(), self.temp());
        self.emit(format!("{before} = load i64, ptr {read_slot}"));
        self.emit(format!("{count} = add i64 {before}, 1"));
        self.emit(format!("store i64 {count}, ptr {read_slot}"));
        let now = self.temp();
        self.emit(format!("{now} = load {s}, ptr {state_slot}"));
        for (at, ((name, _), ty)) in declared.state.iter().zip(&fields).enumerate() {
            let field = self.temp();
            self.emit(format!("{field} = extractvalue {s} {now}, {at}"));
            self.retain(&field, ty);
            self.names.push((name.clone(), Ok((field, ty.clone()))));
        }
        let Some((chunk_name, _)) = event_fn.params.get(declared.state.len()) else {
            return Err(refused(self));
        };
        self.names
            .push((chunk_name.clone(), Ok((chunk.clone(), Ty::Bytes))));
        self.admitted(event_fn, "chunk", &count)?;
        // The event takes the fields and the chunk, and lets them go.
        let args: Vec<String> = std::mem::take(&mut self.names)
            .into_iter()
            .filter_map(|(_, bound)| bound.ok())
            .map(|(value, ty)| format!("{} {value}", ty.llvm()))
            .collect();
        let next = self.temp();
        self.emit(format!(
            "{next} = call {s} {event_symbol}({})",
            args.join(", ")
        ));
        self.emit(format!("store {s} {next}, ptr {state_slot}"));
        self.emit(format!("br label %{read}"));
        self.start(&over);
        self.emit(format!("store i64 {saved}, ptr @accord.depth"));
        self.emit("call void @accord_within(ptr null, i64 0)".to_string());
        let (message, last) = (self.temp(), self.temp());
        self.emit(format!("{message} = load ptr, ptr {message_slot}"));
        self.emit(format!("{last} = load {s}, ptr {state_slot}"));
        let failed = self.temp();
        self.emit(format!("{failed} = icmp ne ptr {message}, null"));
        let (ended_block, stopped_block) = (self.label("ended"), self.label("interrupted"));
        self.branch(&failed, &stopped_block, &ended_block);
        let ret = self.ret.clone();
        self.start(&ended_block);
        let value = self.variant(&ret, &ended.to_string(), &[(ended_at, &s, &last)]);
        self.emit(format!("ret {} {value}", ret.llvm()));
        self.start(&stopped_block);
        let fields = [
            (stopped_at, s.as_str(), &last),
            (message_at, "ptr", &message),
        ];
        let value = self.variant(&ret, &stopped.to_string(), &fields);
        self.emit(format!("ret {} {value}", ret.llvm()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Ty, settled};
    use crate::native::flow::{BlockData, Function, Terminator, Value, ValueInfo};

    #[test]
    #[should_panic(
        expected = "compiler fault: held: b0: %0 is a `Text` taken as a `Bool`; this is a bug in Accord, please report it"
    )]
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
        settled(function);
    }
}
