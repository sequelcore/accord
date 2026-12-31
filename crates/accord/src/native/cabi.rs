//! **Experimental:** a proved module as a C library other languages load,
//! with its C header and a Python binding. No command builds one, and its
//! interface isn't settled: see the [record].
//!
//! Each exported function is a C function that checks what the proofs assume
//! of its caller, since a host is outside them: each pointer, each number's
//! range, each text's encoding, then every `requires`. Only then does it call
//! the compiled function, whose own runtime checks all stay on. It returns a
//! status ([`accord_runtime::cabi`]) and never ends the host's process.
//!
//! An integer, a `Bool` or an enum comes in as an `int64_t`, so that a host's
//! conversion to a narrower type can't truncate it unseen. A `Text` comes in
//! as a pointer and a length in bytes. A result goes out through a pointer:
//! a number by itself, or a flat struct whose texts are buffers the host
//! frees. Neither the header nor the binding names a value's own layout.
//!
//! [record]: https://github.com/sequelcore/accord/blob/main/docs/design/measurements/2026-12-30-cabi-outward-core-experiment/README.md

use std::collections::HashSet;
use std::fmt::Write;
use std::path::Path;

use accord_runtime::cabi as status;

use super::ir::{Helper, Module, elements, lower};
use super::{Clang, Report, Solvers, Sources, compile, unsupported};
use crate::Diagnostic;
use crate::syntax::{Body, ClauseKind, Expr, Function, Generics, Program, Type, Width};
use crate::syntax::{Enum, default_text};

/// Every status, by the name hosts read, with what it means.
const STATUSES: [(&str, i32, &str); 10] = [
    ("OK", status::OK, "the result is written"),
    ("POINTER", status::POINTER, "a pointer is null or unaligned"),
    ("RANGE", status::RANGE, "a number is outside its type"),
    ("VARIANT", status::VARIANT, "a number names no variant"),
    ("ENCODING", status::ENCODING, "a text isn't UTF-8"),
    (
        "CHARACTER",
        status::CHARACTER,
        "a text holds a character beyond U+2FFFF, or its length is impossible",
    ),
    (
        "REQUIRES",
        status::REQUIRES,
        "the arguments break a requires",
    ),
    ("STOPPED", status::STOPPED, "an operation can't be computed"),
    ("FAULT", status::FAULT, "the library is at fault"),
    (
        "FOREIGN",
        status::FOREIGN,
        "the buffer to free isn't one the library gave",
    ),
];

/// Words C, C++ or Python keeps, which a parameter or field can't be named.
const RESERVED: &str = " alignas alignof and and_eq as asm assert async auto await bitand bitor \
    bool break case catch char class compl concept const const_cast consteval constexpr constinit \
    continue co_await co_return co_yield decltype def default del delete do double dynamic_cast \
    elif else enum except explicit export extern false finally float for friend from global goto \
    if import in inline int is lambda long mutable namespace new noexcept nonlocal not not_eq \
    nullptr operator or or_eq out pass private protected public raise register reinterpret_cast \
    requires restrict return self short signed sizeof static static_assert static_cast struct \
    switch template this thread_local throw true try typedef typeid typename typeof union \
    unsigned using virtual void volatile wchar_t while with xor xor_eq yield ";

/// A library, checked, and its files' contents when all of it is proved.
pub struct Library {
    /// The check of the whole module.
    pub report: Report,
    /// What to write, `None` when an obligation isn't proved or an example
    /// didn't pass.
    pub files: Option<Files>,
}

/// A library's files, before clang links the first.
pub struct Files {
    pub ir: String,
    pub header: String,
    pub python: String,
}

/// How a value crosses.
#[derive(Clone)]
enum Crossing<'a> {
    Bool,
    Int(Width),
    Enum(&'a Enum),
    Text,
}

impl<'a> Crossing<'a> {
    fn of(ty: &Type, program: &'a Program) -> Option<Crossing<'a>> {
        match ty {
            Type::Bool => Some(Crossing::Bool),
            Type::Int(width) => Some(Crossing::Int(*width)),
            Type::Text => Some(Crossing::Text),
            Type::Enum(name) => program
                .enums
                .iter()
                .find(|e| e.name == *name && !e.has_fields())
                .map(Crossing::Enum),
            _ => None,
        }
    }

    /// The least and the greatest number it comes in as, and the status of
    /// one outside them.
    fn range(&self) -> (i128, i128, i32) {
        match self {
            Crossing::Bool => (0, 1, status::RANGE),
            Crossing::Int(width) => (width.min(), width.max(), status::RANGE),
            Crossing::Enum(e) => (0, e.variants.len() as i128 - 1, status::VARIANT),
            Crossing::Text => unreachable!("a text comes in as a pointer"),
        }
    }

    /// The type it goes out as in LLVM, C and Python's `ctypes`; a text is
    /// two members, and its C type is the module's.
    fn out(&self) -> (&'static str, &'static str, &'static str) {
        match self {
            Crossing::Bool | Crossing::Int(Width::U8) => ("i8", "uint8_t", "c_uint8"),
            Crossing::Int(Width::I32) | Crossing::Enum(_) => ("i32", "int32_t", "c_int32"),
            Crossing::Int(Width::I64) => ("i64", "int64_t", "c_int64"),
            Crossing::Text => ("{ ptr, i64 }", "", "text_t"),
        }
    }

    /// What it holds, in words.
    fn words(&self) -> String {
        match self {
            Crossing::Bool => "0 or 1".to_string(),
            Crossing::Int(width) => format!("{} to {}", width.min(), width.max()),
            Crossing::Enum(e) => format!("a variant of {}", e.name),
            Crossing::Text => "UTF-8".to_string(),
        }
    }
}

/// A function the library exports, and how its values cross.
struct Exported<'a> {
    index: usize,
    function: &'a Function,
    params: Vec<(&'a str, Crossing<'a>)>,
    /// The record it gives, `None` when it gives one value.
    record: Option<&'a str>,
    results: Vec<(&'a str, Crossing<'a>)>,
}

impl Exported<'_> {
    /// The C and Python name of what it gives, without the module's prefix.
    fn result(&self) -> Option<String> {
        self.record
            .map(|name| format!("{}_t", default_text(name)))
            .or_else(|| matches!(self.results[0].1, Crossing::Text).then(|| "text_t".to_string()))
    }
}

/// Checks `sources` and writes the functions `exports` names as a library
/// called `name`, the prefix of every name in it.
pub fn build(
    sources: &Sources,
    solvers: &Solvers,
    name: &str,
    exports: &[&str],
) -> Result<Library, Diagnostic> {
    let (program, names) = crate::package::program_of(sources)?;
    crate::run::check_provided(&program, &names, "accord build")?;
    if !identifier(name) {
        return Err(Diagnostic::new(
            0,
            format!("`{name}` can't start a C name: use lower-case letters, digits and `_`"),
        ));
    }
    let exported = exports
        .iter()
        .map(|export| exported(&program, &names, export))
        .collect::<Result<Vec<_>, _>>()?;
    let header = header(name, &exported)?;
    let report = crate::report(&program, None, &names, solvers);
    let files = if report.permits_execution() {
        Some(Files {
            ir: ir(name, &program, &names, &exported, solvers)?,
            header,
            python: python(name, &exported),
        })
    } else {
        None
    };
    Ok(Library { report, files })
}

/// The file a library called `name` is on this system, as linkers look for it.
pub fn file_name(name: &str) -> String {
    format!(
        "{}{name}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// Compiles the IR at `ir` and links it with the runtime into `library`,
/// which exports what the IR does and nothing of the runtime; otherwise gives
/// clang's own words. On Windows it writes the import library beside it.
pub fn link(clang: &Clang, ir: &Path, library: &Path) -> Result<(), String> {
    let mut flags = vec!["-shared".to_string()];
    if cfg!(target_os = "macos") {
        let file = library.file_name().unwrap_or_default().to_string_lossy();
        flags.push(format!("-Wl,-install_name,@rpath/{file}"));
        // The runtime's symbols are visible, and only the IR's start so.
        let stem = file.trim_start_matches("lib").trim_end_matches(".dylib");
        flags.push(format!("-Wl,-exported_symbol,_{stem}_*"));
    } else if cfg!(not(windows)) {
        flags.push("-fPIC".to_string());
        flags.push("-Wl,--exclude-libs,ALL".to_string());
    }
    let flags: Vec<&str> = flags.iter().map(String::as_str).collect();
    compile(clang, ir, library, &flags)
}

/// Whether `name` is `snake_case` ASCII no language keeps.
fn identifier(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !RESERVED.contains(&format!(" {name} "))
}

/// `program`'s function `name` as an export, or why it can't be one.
fn exported<'a>(
    program: &'a Program,
    names: &[String],
    name: &str,
) -> Result<Exported<'a>, Diagnostic> {
    let Some(index) = program.functions.iter().position(|f| f.name == name) else {
        return Err(Diagnostic::new(0, format!("no `fn {name}` to export")));
    };
    let function = &program.functions[index];
    let refused = |what: String| {
        Err(unsupported(
            function.line,
            function.file,
            names,
            &format!("a C library doesn't export {what} yet"),
        ))
    };
    if function.spec || function.is_runtime() || !function.generic.params.is_empty() {
        return refused(format!("`{name}`, which has no code of its own,"));
    }
    if !function.effects.is_empty() {
        return refused(format!("`{name}`, which has effects,"));
    }
    let mut params = Vec::new();
    for (param, ty) in &function.params {
        match Crossing::of(ty, program) {
            Some(crossing) => params.push((param.as_str(), crossing)),
            None => return refused(format!("the type of the parameter `{param}`")),
        }
    }
    let (record, fields) = match &function.ret {
        Type::Record(name) => {
            let record = program.records.iter().find(|r| r.name == *name);
            let record = record.expect("a declared record");
            let fields: Vec<(&str, &Type)> =
                record.fields.iter().map(|(f, ty)| (&**f, ty)).collect();
            (Some(record.name.as_str()), fields)
        }
        ty => (None, vec![("out", ty)]),
    };
    let mut results = Vec::new();
    for (field, ty) in fields {
        match Crossing::of(ty, program) {
            Some(crossing) => results.push((field, crossing)),
            None if record.is_some() => {
                return refused(format!("the type of the result's field `{field}`"));
            }
            None => return refused(format!("the result of `{name}`")),
        }
    }
    let fields = results.iter().filter(|_| record.is_some());
    for (named, _) in params.iter().chain(fields) {
        if !identifier(named) {
            return refused(format!("`{named}`, a name C or Python can't use,"));
        }
    }
    // A text's length is a parameter of its own.
    let mut taken = HashSet::new();
    for (param, crossing) in &params {
        let length = matches!(crossing, Crossing::Text).then(|| format!("{param}_length"));
        for given in std::iter::once(param.to_string()).chain(length) {
            if taken.contains(&given) {
                return refused(format!("two parameters both named `{given}`"));
            }
            taken.insert(given);
        }
    }
    if !identifier(name) || results.is_empty() {
        return refused(format!("`{name}`, by its name or its empty result,"));
    }
    Ok(Exported {
        index,
        function,
        params,
        record,
        results,
    })
}

/// The function that gives whether the `requires` of `function` hold of its
/// parameters. Each is read only where those before it hold, as a proof of it
/// assumes them. `None` when it has none.
fn guard(function: &Function) -> Option<Function> {
    let requires: Vec<&Expr> = function
        .clauses
        .iter()
        .filter(|c| c.kind == ClauseKind::Requires)
        .map(|c| &c.expr)
        .collect();
    let (last, before) = requires.split_last()?;
    let body = before.iter().rev().fold((*last).clone(), |rest, clause| {
        Expr::If(
            Box::new((*clause).clone()),
            Box::new(rest),
            Box::new(Expr::Bool(false)),
        )
    });
    Some(Function {
        generic: Generics::default(),
        // No source can name it.
        name: format!("requires of {}", function.name),
        public: false,
        intent: None,
        ret: Type::Bool,
        clauses: Vec::new(),
        body: Body::Expr(body),
        written: None,
        ..function.clone()
    })
}

/// The library as LLVM IR.
fn ir(
    name: &str,
    program: &Program,
    names: &[String],
    exports: &[Exported],
    solvers: &Solvers,
) -> Result<String, Diagnostic> {
    // The guards are added once the program is checked: they are code the
    // library adds, lowered and compared with their clauses as any other.
    let mut guarded = program.clone();
    let guards: Vec<Option<usize>> = exports
        .iter()
        .map(|export| {
            guard(export.function).map(|guard| {
                guarded.functions.push(guard);
                guarded.functions.len() - 1
            })
        })
        .collect();
    let mut module = Module::new(&guarded);
    module.solvers = Some(solvers);
    let define = if cfg!(windows) {
        "define dllexport"
    } else {
        "define"
    };
    let mut out = String::new();
    for (export, guard) in exports.iter().zip(guards) {
        let mut symbol = |index| super::symbol(&mut module, index, names);
        let guard = guard.map(&mut symbol).transpose()?;
        let function = symbol(export.index)?;
        out.push_str(&body(
            &mut module,
            &guarded,
            export,
            guard.as_deref(),
            &function,
        ));
        out.push_str(&entry(define, name, export));
    }
    let _ = write!(
        out,
        "
{define} i32 @{name}_free(ptr %data) {{
  %status = call i32 @accord_cabi_free(ptr %data)
  ret i32 %status
}}

{define} i64 @{name}_live() {{
  %live = call i64 @accord_cabi_live()
  ret i64 %live
}}

declare i32 @accord_cabi_call(ptr, ptr)
declare i32 @accord_cabi_text(ptr, i64, ptr)
declare void @accord_cabi_give(ptr, ptr, ptr)
declare i32 @accord_cabi_free(ptr)
declare i64 @accord_cabi_live()
"
    );
    Ok(format!(
        "; Every obligation of this program is proved. This IR is not proved
; equivalent to it. No LLVM flag or metadata assumes a proof.

{}{out}",
        module.finish()
    ))
}

/// The LLVM types of an export's C parameters: its own, then where its
/// result goes.
fn slots(export: &Exported) -> Vec<&'static str> {
    let mut slots = Vec::new();
    for (_, crossing) in &export.params {
        match crossing {
            Crossing::Text => slots.extend(["ptr", "i64"]),
            _ => slots.push("i64"),
        }
    }
    slots.push("ptr");
    slots
}

/// The LLVM type an export's result goes out as.
fn given(export: &Exported) -> String {
    let given: Vec<&str> = export.results.iter().map(|(_, c)| c.out().0).collect();
    format!("{{ {} }}", given.join(", "))
}

/// The LLVM type of what an export and its [`body`] share: the arguments,
/// and the result until the runtime has found the call without fault.
fn frame(export: &Exported) -> String {
    format!("{{ {}, {} }}", slots(export).join(", "), given(export))
}

/// The exported C function: it hands its arguments to the runtime, which
/// runs [`body`] on them, and writes the result where the host asked once
/// the status is good.
fn entry(define: &str, name: &str, export: &Exported) -> String {
    let slots = slots(export);
    let (frame, given) = (frame(export), given(export));
    let params: Vec<String> = slots
        .iter()
        .enumerate()
        .map(|(at, ty)| format!("{ty} %in.{at}"))
        .collect();
    let mut out = format!(
        "\n{define} i32 @{name}_{}({}) {{\n  %frame = alloca {frame}\n",
        export.function.name,
        params.join(", ")
    );
    for (at, ty) in slots.iter().enumerate() {
        let _ = write!(
            out,
            "  %at.{at} = getelementptr {frame}, ptr %frame, i32 0, i32 {at}
  store {ty} %in.{at}, ptr %at.{at}
"
        );
    }
    let _ = write!(
        out,
        "  %status = call i32 @accord_cabi_call(ptr @accord.cabi.{}, ptr %frame)
  %good = icmp eq i32 %status, 0
  br i1 %good, label %write, label %end
write:
  %result.at = getelementptr {frame}, ptr %frame, i32 0, i32 {}
  %result = load {given}, ptr %result.at
  store {given} %result, ptr %in.{}
  br label %end
end:
  ret i32 %status
}}
",
        export.index,
        slots.len(),
        slots.len() - 1
    );
    out
}

/// What the runtime runs for an export: the checks of its arguments, in
/// order, the call and the result written to the [`frame`].
fn body(
    module: &mut Module,
    program: &Program,
    export: &Exported,
    guard: Option<&str>,
    function: &str,
) -> String {
    let slots = slots(export);
    let (frame, given) = (frame(export), given(export));
    let mut out = format!(
        "\ndefine internal i32 @accord.cabi.{}(ptr %frame) {{\nstart:\n  store i64 0, ptr @accord.depth\n",
        export.index
    );
    for (at, (_, crossing)) in export.params.iter().enumerate() {
        if matches!(crossing, Crossing::Text) {
            let _ = writeln!(out, "  %text.at.{at} = alloca ptr");
        }
    }
    for (at, (_, crossing)) in export.results.iter().enumerate() {
        if matches!(crossing, Crossing::Text) {
            let _ = writeln!(out, "  %given.at.{at} = alloca {{ ptr, i64 }}");
        }
    }
    for (at, ty) in slots.iter().enumerate() {
        let _ = write!(
            out,
            "  %at.{at} = getelementptr {frame}, ptr %frame, i32 0, i32 {at}
  %in.{at} = load {ty}, ptr %at.{at}
"
        );
    }
    let mut checks = 0;
    // Goes on when `holds`, an `i1`, is true, and otherwise ends the call.
    let mut check = |out: &mut String, holds: &str, status: &str| {
        let _ = write!(
            out,
            "  br i1 {holds}, label %go.{checks}, label %refuse.{checks}
refuse.{checks}:
  ret i32 {status}
go.{checks}:
"
        );
        checks += 1;
    };
    // Where the result goes comes first, so a refusal or a fault leaves it
    // zeroed.
    let to = format!("%in.{}", slots.len() - 1);
    let _ = write!(
        out,
        "  %to.set = icmp ne ptr {to}, null
  %to.bits = ptrtoint ptr {to} to i64
  %to.aligned.at = getelementptr {{ i8, {given} }}, ptr null, i32 0, i32 1
  %to.align = ptrtoint ptr %to.aligned.at to i64
  %to.mask = sub i64 %to.align, 1
  %to.rest = and i64 %to.bits, %to.mask
  %to.aligned = icmp eq i64 %to.rest, 0
  %to.good = and i1 %to.set, %to.aligned
"
    );
    check(&mut out, "%to.good", &status::POINTER.to_string());
    let _ = writeln!(out, "  store {given} zeroinitializer, ptr {to}");
    let mut args = Vec::new();
    let mut slot = 0;
    for (at, (_, crossing)) in export.params.iter().enumerate() {
        if let Crossing::Text = crossing {
            let _ = write!(
                out,
                "  %read.{at} = call i32 @accord_cabi_text(ptr %in.{slot}, i64 %in.{}, ptr %text.at.{at})
  %is.{at} = icmp eq i32 %read.{at}, 0
",
                slot + 1
            );
            check(&mut out, &format!("%is.{at}"), &format!("%read.{at}"));
            let _ = writeln!(out, "  %arg.{at} = load ptr, ptr %text.at.{at}");
            args.push(format!("ptr %arg.{at}"));
            slot += 2;
            continue;
        }
        let (least, most, status) = crossing.range();
        let _ = write!(
            out,
            "  %least.{at} = icmp sge i64 %in.{slot}, {least}
  %most.{at} = icmp sle i64 %in.{slot}, {most}
  %is.{at} = and i1 %least.{at}, %most.{at}
"
        );
        check(&mut out, &format!("%is.{at}"), &status.to_string());
        args.push(match crossing {
            Crossing::Int(Width::I64) => format!("i64 %in.{slot}"),
            Crossing::Bool => {
                let _ = writeln!(out, "  %arg.{at} = trunc i64 %in.{slot} to i1");
                format!("i1 %arg.{at}")
            }
            _ => {
                let ty = crossing.out().0;
                let _ = writeln!(out, "  %arg.{at} = trunc i64 %in.{slot} to {ty}");
                format!("{ty} %arg.{at}")
            }
        });
        slot += 1;
    }
    let args = args.join(", ");
    if let Some(guard) = guard {
        // A function takes over its arguments' references, and these are read
        // again.
        for (at, (_, crossing)) in export.params.iter().enumerate() {
            if matches!(crossing, Crossing::Text) {
                let _ = writeln!(out, "  call void @accord.retain(ptr %arg.{at})");
            }
        }
        let _ = writeln!(out, "  %holds = call i1 {guard}({args})");
        check(&mut out, "%holds", &status::REQUIRES.to_string());
    }
    let ret = lower(&export.function.ret, program).expect("lowered with its function");
    let _ = writeln!(out, "  %result = call {} {function}({args})", ret.llvm());
    if export.record.is_some() {
        for (at, _) in elements(&ret, program).iter().enumerate() {
            let _ = writeln!(
                out,
                "  %field.{at} = extractvalue {} %result, {at}",
                ret.llvm()
            );
        }
    }
    let held = |at: usize| match export.record {
        Some(_) => format!("%field.{at}"),
        None => "%result".to_string(),
    };
    for (at, (_, crossing)) in export.results.iter().enumerate() {
        if matches!(crossing, Crossing::Text) {
            let _ = write!(
                out,
                "  %given.length.{at} = getelementptr {{ ptr, i64 }}, ptr %given.at.{at}, i32 0, i32 1
  call void @accord_cabi_give(ptr {}, ptr %given.at.{at}, ptr %given.length.{at})
  %given.{at} = load {{ ptr, i64 }}, ptr %given.at.{at}
",
                held(at)
            );
        }
    }
    if super::ir::counted(&ret, program) {
        let release = module.helper(Helper::Release, &ret);
        let _ = writeln!(out, "  call void {release}({} %result)", ret.llvm());
    }
    let _ = writeln!(
        out,
        "  %result.at = getelementptr {frame}, ptr %frame, i32 0, i32 {}",
        slots.len()
    );
    for (at, (_, crossing)) in export.results.iter().enumerate() {
        let ty = crossing.out().0;
        let value = match crossing {
            Crossing::Text => format!("%given.{at}"),
            Crossing::Bool => {
                let _ = writeln!(out, "  %byte.{at} = zext i1 {} to i8", held(at));
                format!("%byte.{at}")
            }
            _ => held(at),
        };
        let _ = write!(
            out,
            "  %to.{at} = getelementptr {given}, ptr %result.at, i32 0, i32 {at}
  store {ty} {value}, ptr %to.{at}
"
        );
    }
    out.push_str("  ret i32 0\n}\n");
    out
}

/// The enums the exports cross with and the records they give, each once.
fn declared<'a>(exports: &[Exported<'a>]) -> (Vec<&'a Enum>, Vec<usize>) {
    let mut enums: Vec<&Enum> = Vec::new();
    let mut records: Vec<usize> = Vec::new();
    for (at, export) in exports.iter().enumerate() {
        for (_, crossing) in export.params.iter().chain(&export.results) {
            if let Crossing::Enum(e) = crossing
                && !enums.iter().any(|known| known.name == e.name)
            {
                enums.push(e);
            }
        }
        if export.record.is_some()
            && !records
                .iter()
                .any(|&known| exports[known].record == export.record)
        {
            records.push(at);
        }
    }
    (enums, records)
}

/// The C header, or a refusal when two of its names would be the same.
fn header(name: &str, exports: &[Exported]) -> Result<String, Diagnostic> {
    let upper = name.to_uppercase();
    let mut taken: HashSet<String> = HashSet::new();
    let mut take = |given: String| {
        if taken.insert(given.clone()) {
            Ok(given)
        } else {
            Err(Diagnostic::new(
                0,
                format!("two names of the C library `{name}` are both `{given}`"),
            ))
        }
    };
    let mut out = format!(
        "/* Written by Accord. Experimental: this interface can change.
   Every function returns a status. When it isn't {upper}_STATUS_OK, the
   result is zeroed, unless the pointer to it is what is wrong. */
#ifndef {upper}_H
#define {upper}_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern \"C\" {{
#endif

enum {{
"
    );
    for (status, number, words) in STATUSES {
        let constant = take(format!("{upper}_STATUS_{status}"))?;
        let _ = writeln!(out, "    {constant} = {number}, /* {words} */");
    }
    out.push_str("};\n");
    let (enums, records) = declared(exports);
    for e in enums {
        let _ = writeln!(out, "\n/* {} */\nenum {{", e.name);
        for (at, variant) in e.variants.iter().enumerate() {
            let constant = take(format!(
                "{upper}_{}_{}",
                default_text(&e.name).to_uppercase(),
                default_text(variant).to_uppercase()
            ))?;
            let _ = writeln!(out, "    {constant} = {at},");
        }
        out.push_str("};\n");
    }
    let text = take(format!("{name}_text_t"))?;
    let _ = write!(
        out,
        "
/* UTF-8 the library gave, not ended by a zero. Free `data` with {name}_free. */
typedef struct {{
    uint8_t *data;
    size_t length;
}} {text};
"
    );
    let c_type = |crossing: &Crossing| match crossing {
        Crossing::Text => text.clone(),
        other => other.out().1.to_string(),
    };
    for at in records {
        let given = take(format!(
            "{name}_{}",
            exports[at].result().expect("it gives a record")
        ))?;
        out.push_str("\ntypedef struct {\n");
        for (field, crossing) in &exports[at].results {
            let _ = writeln!(
                out,
                "    {} {field}; /* {} */",
                c_type(crossing),
                crossing.words()
            );
        }
        let _ = writeln!(out, "}} {given};");
    }
    for export in exports {
        let symbol = take(format!("{name}_{}", export.function.name))?;
        out.push('\n');
        for clause in &export.function.clauses {
            if clause.kind == ClauseKind::Requires {
                let _ = writeln!(out, "/* {} */", clause.text.replace("*/", "* /"));
            }
        }
        let mut params: Vec<String> = Vec::new();
        for (param, crossing) in &export.params {
            params.push(match crossing {
                Crossing::Text => {
                    format!("const uint8_t *{param}, size_t {param}_length")
                }
                other => format!("int64_t {param} /* {} */", other.words()),
            });
        }
        let given = match export.result() {
            Some(given) => format!("{name}_{given}"),
            None => c_type(&export.results[0].1),
        };
        params.push(format!("{given} *out"));
        let _ = writeln!(out, "int32_t {symbol}(\n    {}\n);", params.join(",\n    "));
    }
    let (free, live) = (take(format!("{name}_free"))?, take(format!("{name}_live"))?);
    let _ = write!(
        out,
        "
/* Frees a text's `data`, on any thread. Null is freed already. */
int32_t {free}(uint8_t *data);

/* How many texts are not yet freed. */
int64_t {live}(void);

#ifdef __cplusplus
}}
#endif

#endif
"
    );
    Ok(out)
}

/// The Python binding: a module of `ctypes` alone. `ctypes` wraps an integer
/// that doesn't fit an `int64_t`, which the library can't see, so it is
/// refused here, with the library's status for it. So is a value of a type
/// that isn't Python's own: a subclass can lie about its number or length.
fn python(name: &str, exports: &[Exported]) -> String {
    let mut out = "\"\"\"Written by Accord. Experimental: this interface can change.

Each method of `Library` gives a status and a result, `None` unless the status
is `STATUS_OK`. Texts are copied, and the library's own are freed.
\"\"\"

import ctypes

"
    .to_string();
    for (status, number, _) in STATUSES {
        let _ = writeln!(out, "STATUS_{status} = {number}");
    }
    let (enums, records) = declared(exports);
    for e in enums {
        let owner = default_text(&e.name).to_uppercase();
        for (at, variant) in e.variants.iter().enumerate() {
            let _ = writeln!(
                out,
                "{owner}_{} = {at}",
                default_text(variant).to_uppercase()
            );
        }
    }
    out.push_str(
        "

class text_t(ctypes.Structure):
    _fields_ = [(\"data\", ctypes.c_void_p), (\"length\", ctypes.c_size_t)]
",
    );
    let c_type = |crossing: &Crossing| match crossing {
        Crossing::Text => "text_t".to_string(),
        other => format!("ctypes.{}", other.out().2),
    };
    for at in records {
        let given = exports[at].result().expect("it gives a record");
        let _ = writeln!(
            out,
            "\n\nclass {given}(ctypes.Structure):\n    _fields_ = ["
        );
        for (field, crossing) in &exports[at].results {
            let _ = writeln!(out, "        (\"{field}\", {}),", c_type(crossing));
        }
        out.push_str("    ]\n");
    }
    let _ = write!(
        out,
        "

def _fits(value):
    # The type first: a subclass can answer the comparison as it likes.
    return (type(value) is int or type(value) is bool) and -(2**63) <= value < 2**63


def _reads(value):
    # `None` goes on, for the library to refuse as a null pointer.
    return value is None or type(value) is str or type(value) is bytes


def _utf8(value):
    # A lone surrogate is encoded as it is, for the library to refuse.
    return value.encode(\"utf-8\", \"surrogatepass\") if type(value) is str else value


class Library:
    def __init__(self, path):
        dll = ctypes.CDLL(path)
        self._free = dll.{name}_free
        self._free.argtypes = [ctypes.c_void_p]
        self.live = dll.{name}_live
        self.live.argtypes = []
        self.live.restype = ctypes.c_int64
"
    );
    for export in exports {
        let function = &export.function.name;
        let mut types: Vec<String> = Vec::new();
        for (_, crossing) in &export.params {
            types.push(
                match crossing {
                    Crossing::Text => "ctypes.c_char_p, ctypes.c_size_t",
                    _ => "ctypes.c_int64",
                }
                .to_string(),
            );
        }
        let given = export
            .result()
            .unwrap_or_else(|| c_type(&export.results[0].1));
        types.push(format!("ctypes.POINTER({given})"));
        let _ = write!(
            out,
            "        self._{function} = dll.{name}_{function}
        self._{function}.argtypes = [{}]
",
            types.join(", ")
        );
    }
    out.push_str(
        "
    def _take(self, text):
        try:
            return ctypes.string_at(text.data, text.length).decode(\"utf-8\")
        finally:
            self._free(text.data)
",
    );
    for export in exports {
        let function = &export.function.name;
        let names: Vec<&str> = export.params.iter().map(|(name, _)| *name).collect();
        let _ = writeln!(
            out,
            "\n    def {function}(self{}):",
            names.iter().map(|n| format!(", {n}")).collect::<String>()
        );
        let mut args = Vec::new();
        let mut fits = Vec::new();
        let mut reads = Vec::new();
        for (param, crossing) in &export.params {
            if matches!(crossing, Crossing::Text) {
                reads.push(*param);
                args.push(format!("{param}, len({param} or b\"\")"));
            } else {
                fits.push(format!("_fits({param})"));
                args.push(param.to_string());
            }
        }
        if !fits.is_empty() {
            let _ = write!(
                out,
                "        if not ({}):\n            return STATUS_RANGE, None\n",
                fits.join(" and ")
            );
        }
        for param in reads {
            let _ = write!(
                out,
                "        if not _reads({param}):
            return STATUS_ENCODING, None
        {param} = _utf8({param})
"
            );
        }
        args.push("ctypes.byref(out)".to_string());
        let given = export
            .result()
            .unwrap_or_else(|| c_type(&export.results[0].1));
        let _ = write!(
            out,
            "        out = {given}()
        status = self._{function}({})
        if status:
            return status, None
",
            args.join(", ")
        );
        let value = |field: &str, crossing: &Crossing| match (export.record, crossing) {
            (Some(_), Crossing::Text) => format!("self._take(out.{field})"),
            (Some(_), Crossing::Bool) => format!("bool(out.{field})"),
            (Some(_), _) => format!("out.{field}"),
            (None, Crossing::Text) => "self._take(out)".to_string(),
            (None, Crossing::Bool) => "bool(out.value)".to_string(),
            (None, _) => "out.value".to_string(),
        };
        let results: Vec<String> = export.results.iter().map(|(f, c)| value(f, c)).collect();
        let given = match export.record {
            Some(_) => format!("({},)", results.join(", ")),
            None => results[0].clone(),
        };
        let _ = writeln!(out, "        return STATUS_OK, {given}");
    }
    out
}
