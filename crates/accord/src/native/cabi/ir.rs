//! A library's C functions as LLVM IR. Each hands its arguments to the
//! runtime as a frame; the runtime runs the export's body on it, which
//! checks the arguments, calls the compiled function and leaves the result
//! in the frame; and the C function gives the host the result once the
//! runtime has found the call without fault.
//!
//! A value is converted in memory, by two functions for each type that
//! crosses: one reads the C value at a pointer, checking it, and writes the
//! Accord value; the other does the reverse. A check that fails returns its
//! status at once and leaves what was read so far, which the runtime frees
//! with the rest of the call.
//!
//! A machine's state goes between the library and the runtime, which keeps
//! it, as one `i64` a field. What the host holds is the number the runtime
//! gave for it. A new state is kept only once the runtime has found the call
//! that made it without fault, so a refused call keeps none.

use std::fmt::Write;

use accord_runtime::cabi as status;

use super::{Exported, Kind, Shape, states};
use crate::Diagnostic;
use crate::Solvers;
use crate::native::ir::{Code, Helper, Module, Ty, counted, declare_state, lower, offset};
use crate::native::symbol;
use crate::syntax::{Body, ClauseKind, Expr, Function, Generics, Program, Type, Width};

/// The function that gives whether the `requires` of `function` hold of its
/// parameters, a member's being its machine's fields and then its own. Each
/// is read only where those before it hold, as a proof of it assumes them.
/// `None` when it has none.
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
        machine: None,
        ..function.clone()
    })
}

/// The library as LLVM IR.
pub(super) fn ir(
    name: &str,
    checked: crate::evidence::CheckedProgram<(&Program, &[String])>,
    exports: &[Exported],
    solvers: &Solvers,
) -> Result<String, Diagnostic> {
    let (program, names) = checked.parts();
    // The guards are added once the program is checked: they are code the
    // library adds, lowered and compared with their clauses as any other.
    let mut guarded = program.clone();
    for shape in states(exports) {
        if let Kind::State { machine, .. } = shape.kind {
            declare_state(&mut guarded, machine);
        }
    }
    let guards: Vec<Option<Code>> = exports
        .iter()
        .map(|export| {
            guard(export.code?.of(program).0).map(|guard| {
                guarded.functions.push(guard);
                Code::Function(guarded.functions.len() - 1)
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
    for shape in super::distinct(exports.iter().flat_map(|e| e.params.iter().map(|(_, s)| s))) {
        out.push_str(&read(shape, &guarded));
    }
    for shape in super::distinct(exports.iter().map(|e| &e.result)) {
        out.push_str(&give(shape, &guarded));
    }
    for (export, guard) in exports.iter().zip(guards) {
        let mut symbol = |code| symbol(&mut module, code, names);
        let guard = guard.map(&mut symbol).transpose()?;
        let function = export.code.map(symbol).transpose()?;
        out.push_str(&body(
            &mut module,
            &guarded,
            export,
            guard.as_deref(),
            function.as_deref(),
        ));
        out.push_str(&entry(define, name, export));
    }
    for shape in states(exports) {
        out.push_str(&release(define, name, shape));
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
declare i32 @accord_cabi_list(ptr, i64, i64, i64)
declare ptr @accord_cabi_row(i64, i64, ptr)
declare void @accord_cabi_give(ptr, ptr, ptr, ptr)
declare i32 @accord_cabi_free(ptr)
declare i64 @accord_cabi_live()
declare i32 @accord_cabi_state_new(i64, ptr, i64, ptr)
declare i32 @accord_cabi_state_read(i64, i64, ptr, i64)
declare i32 @accord_cabi_state_release(i64, i64)
declare void @llvm.memset.p0.i64(ptr, i8, i64, i1)
declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i1)
"
    );
    Ok(format!(
        "; Every obligation of this program is proved. This IR is not proved
; equivalent to it. No LLVM flag or metadata assumes a proof.

{}{out}",
        module.finish()
    ))
}

/// The LLVM type of what a host gives for a value, wherever it is.
fn taken(shape: &Shape) -> String {
    match shape.kind {
        Kind::State { .. } => "{ i64 }".to_string(),
        _ => laid_out(shape, taken, |_| "i64"),
    }
}

/// The LLVM type a value goes out as. A new state is its fields until the
/// runtime keeps it: what the host gets is [`handed`].
fn given(shape: &Shape) -> String {
    if let Kind::State { fields, .. } = &shape.kind {
        return format!("[{} x i64]", fields.len());
    }
    laid_out(shape, given, |kind| match kind {
        Kind::Bool | Kind::Int(Width::U8) => "i8",
        Kind::Int(Width::I64) => "i64",
        _ => "i32",
    })
}

/// The LLVM type of what an export writes for the host.
fn handed(shape: &Shape) -> String {
    if shape.is_state() {
        taken(shape)
    } else {
        given(shape)
    }
}

/// What the runtime knows a machine by, never 0.
fn known(machine: usize) -> usize {
    machine + 1
}

/// The LLVM type of a C value whose parts are laid out by `part`, and whose
/// numbers and tags by `number`.
fn laid_out(
    shape: &Shape,
    part: fn(&Shape) -> String,
    number: fn(&Kind) -> &'static str,
) -> String {
    let fields = |fields: &[(&str, Shape)]| {
        let fields: Vec<String> = fields.iter().map(|(_, f)| part(f)).collect();
        format!("{{ {} }}", fields.join(", "))
    };
    match &shape.kind {
        Kind::Text | Kind::List(_) => "{ ptr, i64 }".to_string(),
        Kind::Record(parts) => fields(parts),
        Kind::Variant(_, variants) => {
            let mut members = vec![number(&shape.kind).to_string()];
            let held = variants.iter().filter(|v| !v.fields.is_empty());
            members.extend(held.map(|v| fields(&v.fields)));
            format!("{{ {} }}", members.join(", "))
        }
        other => number(other).to_string(),
    }
}

/// How many bytes `ty` takes, as an LLVM constant.
fn size(ty: &str) -> String {
    format!("ptrtoint (ptr getelementptr ({ty}, ptr null, i32 1) to i64)")
}

/// What `ty` is aligned to, as an LLVM constant.
fn align(ty: &str) -> String {
    format!("ptrtoint (ptr getelementptr ({{ i8, {ty} }}, ptr null, i32 0, i32 1) to i64)")
}

fn held(shape: &Shape, program: &Program) -> Ty {
    lower(&shape.ty, program).expect("lowered with its function")
}

/// Whether an argument comes in as a pointer to its struct.
fn pointed(shape: &Shape) -> bool {
    matches!(
        shape.kind,
        Kind::Record(_) | Kind::Variant(..) | Kind::State { .. }
    )
}

/// Sets `%good.{id}` to whether the pointer `pointer` can be read or written
/// as a `ty`.
fn sound(out: &mut String, id: &str, pointer: &str, ty: &str) {
    let _ = write!(
        out,
        "  %set.{id} = icmp ne ptr {pointer}, null
  %bits.{id} = ptrtoint ptr {pointer} to i64
  %mask.{id} = sub i64 {}, 1
  %rest.{id} = and i64 %bits.{id}, %mask.{id}
  %aligned.{id} = icmp eq i64 %rest.{id}, 0
  %good.{id} = and i1 %set.{id}, %aligned.{id}
",
        align(ty)
    );
}

/// Goes on when the pointer `pointer` can be read or written as a `ty`, and
/// otherwise ends the function with the status for one that can't.
fn usable(out: &mut String, id: &str, pointer: &str, ty: &str) {
    sound(out, id, pointer, ty);
    check(out, id, &format!("%good.{id}"), status::POINTER);
}

/// Sets `%apart.{id}` to whether the `ty` at `pointer` shares no byte with
/// the `other_ty` at `other`.
fn apart(out: &mut String, id: &str, (pointer, ty): (&str, &str), (other, other_ty): (&str, &str)) {
    let _ = write!(
        out,
        "  %one.{id} = ptrtoint ptr {pointer} to i64
  %one.end.{id} = add i64 %one.{id}, {}
  %two.{id} = ptrtoint ptr {other} to i64
  %two.end.{id} = add i64 %two.{id}, {}
  %before.{id} = icmp ule i64 %one.end.{id}, %two.{id}
  %after.{id} = icmp ule i64 %two.end.{id}, %one.{id}
  %apart.{id} = or i1 %before.{id}, %after.{id}
",
        size(ty),
        size(other_ty)
    );
}

/// Goes on when `holds`, an `i1`, is true, and otherwise ends the function
/// with `status`.
fn check(out: &mut String, id: &str, holds: &str, status: impl std::fmt::Display) {
    let _ = write!(
        out,
        "  br i1 {holds}, label %go.{id}, label %refuse.{id}
refuse.{id}:
  ret i32 {status}
go.{id}:
"
    );
}

/// The function that reads what a host gives for a `shape` at `%from` as the
/// Accord value at `%to`, and gives the first status that refuses it.
fn read(shape: &Shape, program: &Program) -> String {
    let (from, to) = (taken(shape), held(shape, program).llvm());
    let mut out = format!(
        "\ndefine internal i32 @accord.cabi.read.{}(ptr %from, ptr %to) {{\nstart:\n",
        shape.key
    );
    // Reads the field at `from` within the C value to `to` within Accord's.
    let field = |out: &mut String, id: &str, field: &Shape, at: String, place: usize| {
        let _ = write!(
            out,
            "  %from.{id} = getelementptr {from}, ptr %from, i32 0, {at}
  %to.{id} = getelementptr {to}, ptr %to, i32 0, i32 {place}
  %read.{id} = call i32 @accord.cabi.read.{}(ptr %from.{id}, ptr %to.{id})
  %is.{id} = icmp eq i32 %read.{id}, 0
",
            field.key
        );
        check(out, id, &format!("%is.{id}"), format!("%read.{id}"));
    };
    match &shape.kind {
        Kind::Text => out.push_str(
            "  %data = load ptr, ptr %from
  %length.at = getelementptr { ptr, i64 }, ptr %from, i32 0, i32 1
  %length = load i64, ptr %length.at
  %read = call i32 @accord_cabi_text(ptr %data, i64 %length, ptr %to)
  ret i32 %read
",
        ),
        Kind::List(element) => {
            let (c, own) = (taken(element), held(element, program).llvm());
            let _ = write!(
                out,
                "  %data = load ptr, ptr %from
  %length.at = getelementptr {{ ptr, i64 }}, ptr %from, i32 0, i32 1
  %length = load i64, ptr %length.at
  %usable = call i32 @accord_cabi_list(ptr %data, i64 %length, i64 {}, i64 {})
  %is.usable = icmp eq i32 %usable, 0
",
                size(&c),
                align(&c)
            );
            check(&mut out, "list", "%is.usable", "%usable");
            let _ = write!(
                out,
                "  %list = call ptr @accord_alloc(i64 %length, i64 {})
  br label %head
head:
  %at = phi i64 [ 0, %go.list ], [ %next, %go.element ]
  %more = icmp ult i64 %at, %length
  br i1 %more, label %element, label %done
element:
  %from.element = getelementptr {c}, ptr %data, i64 %at
  %to.element = getelementptr {{ i64, i64, [0 x {own}] }}, ptr %list, i64 0, i32 2, i64 %at
  %read = call i32 @accord.cabi.read.{}(ptr %from.element, ptr %to.element)
  %is.read = icmp eq i32 %read, 0
",
                size(&own),
                element.key
            );
            check(&mut out, "element", "%is.read", "%read");
            out.push_str(
                "  %next = add i64 %at, 1
  br label %head
done:
  store ptr %list, ptr %to
  ret i32 0
",
            );
        }
        Kind::Record(fields) => {
            for (at, (_, part)) in fields.iter().enumerate() {
                field(&mut out, &at.to_string(), part, format!("i32 {at}"), at);
            }
            out.push_str("  ret i32 0\n");
        }
        Kind::Variant(e, variants) => {
            // An `i64` no tag equals takes the default.
            let _ = write!(
                out,
                "  %tag = load i64, ptr %from
  store {to} zeroinitializer, ptr %to
  %place = trunc i64 %tag to i32
  switch i64 %tag, label %unknown [
"
            );
            for at in 0..variants.len() {
                let _ = writeln!(out, "    i64 {at}, label %variant.{at}");
            }
            let _ = write!(out, "  ]\nunknown:\n  ret i32 {}\n", status::VARIANT);
            let index = place(program, &e.name);
            let mut member = 0;
            for (at, variant) in variants.iter().enumerate() {
                let _ = writeln!(out, "variant.{at}:\n  store i32 %place, ptr %to");
                if !variant.fields.is_empty() {
                    member += 1;
                }
                for (k, (name, part)) in variant.fields.iter().enumerate() {
                    let to = offset(program, index, variant.name, name).expect("a field");
                    let from = format!("i32 {member}, i32 {k}");
                    field(&mut out, &format!("{at}.{k}"), part, from, to);
                }
                out.push_str("  ret i32 0\n");
            }
        }
        Kind::State { machine, fields } => {
            let count = fields.len();
            let _ = write!(
                out,
                "  %id = load i64, ptr %from
  %fields = alloca [{count} x i64]
  %kept = call i32 @accord_cabi_state_read(i64 {}, i64 %id, ptr %fields, i64 {count})
  %is.kept = icmp eq i32 %kept, 0
",
                known(*machine)
            );
            check(&mut out, "kept", "%is.kept", "%kept");
            for (at, (_, part)) in fields.iter().enumerate() {
                let _ = write!(
                    out,
                    "  %from.{at} = getelementptr [{count} x i64], ptr %fields, i64 0, i64 {at}
  %to.{at} = getelementptr {to}, ptr %to, i32 0, i32 {at}
  %read.{at} = call i32 @accord.cabi.read.{}(ptr %from.{at}, ptr %to.{at})
  %is.{at} = icmp eq i32 %read.{at}, 0
",
                    part.key
                );
                // The library wrote the field itself, so its range is no
                // mistake of the host's.
                check(
                    &mut out,
                    &at.to_string(),
                    &format!("%is.{at}"),
                    status::FAULT,
                );
            }
            out.push_str("  ret i32 0\n");
        }
        number => {
            let (least, most, status) = number.range();
            let _ = write!(
                out,
                "  %number = load i64, ptr %from
  %least = icmp sge i64 %number, {least}
  %most = icmp sle i64 %number, {most}
  %is = and i1 %least, %most
"
            );
            check(&mut out, "number", "%is", status);
            let value = if to == "i64" {
                "%number"
            } else {
                let _ = writeln!(out, "  %value = trunc i64 %number to {to}");
                "%value"
            };
            let _ = write!(out, "  store {to} {value}, ptr %to\n  ret i32 0\n");
        }
    }
    out.push_str("}\n");
    out
}

/// The function that writes the Accord value at `%from` for the host at
/// `%to`, all zero before. The value stays the caller's. The buffers it
/// makes are the host's to free, or `%owner`'s when that isn't null.
fn give(shape: &Shape, program: &Program) -> String {
    let (from, to) = (held(shape, program).llvm(), given(shape));
    let mut out = format!(
        "\ndefine internal void @accord.cabi.give.{}(ptr %from, ptr %to, ptr %owner) {{\nstart:\n",
        shape.key
    );
    let field = |out: &mut String, id: &str, field: &Shape, place: usize, at: String| {
        let _ = write!(
            out,
            "  %from.{id} = getelementptr {from}, ptr %from, i32 0, i32 {place}
  %to.{id} = getelementptr {to}, ptr %to, i32 0, {at}
  call void @accord.cabi.give.{}(ptr %from.{id}, ptr %to.{id}, ptr %owner)
",
            field.key
        );
    };
    match &shape.kind {
        Kind::Text => out.push_str(
            "  %text = load ptr, ptr %from
  %length.at = getelementptr { ptr, i64 }, ptr %to, i32 0, i32 1
  call void @accord_cabi_give(ptr %text, ptr %to, ptr %length.at, ptr %owner)
",
        ),
        Kind::List(element) => {
            let (own, c) = (held(element, program).llvm(), given(element));
            let _ = write!(
                out,
                "  %list = load ptr, ptr %from
  %count.at = getelementptr {{ i64, i64 }}, ptr %list, i64 0, i32 1
  %count = load i64, ptr %count.at
  %row = call ptr @accord_cabi_row(i64 %count, i64 {}, ptr %owner)
  %alone = icmp eq ptr %owner, null
  %owns = select i1 %alone, ptr %row, ptr %owner
  br label %head
head:
  %at = phi i64 [ 0, %start ], [ %next, %element ]
  %more = icmp ult i64 %at, %count
  br i1 %more, label %element, label %done
element:
  %from.element = getelementptr {{ i64, i64, [0 x {own}] }}, ptr %list, i64 0, i32 2, i64 %at
  %to.element = getelementptr {c}, ptr %row, i64 %at
  call void @accord.cabi.give.{}(ptr %from.element, ptr %to.element, ptr %owns)
  %next = add i64 %at, 1
  br label %head
done:
  store ptr %row, ptr %to
  %length.at = getelementptr {{ ptr, i64 }}, ptr %to, i32 0, i32 1
  store i64 %count, ptr %length.at
",
                size(&c),
                element.key
            );
        }
        Kind::Record(fields) => {
            for (at, (_, part)) in fields.iter().enumerate() {
                field(&mut out, &at.to_string(), part, at, format!("i32 {at}"));
            }
        }
        Kind::Variant(e, variants) => {
            out.push_str(
                "  %tag = load i32, ptr %from
  store i32 %tag, ptr %to
  switch i32 %tag, label %done [
",
            );
            for (at, _) in variants
                .iter()
                .enumerate()
                .filter(|(_, v)| !v.fields.is_empty())
            {
                let _ = writeln!(out, "    i32 {at}, label %variant.{at}");
            }
            out.push_str("  ]\n");
            let index = place(program, &e.name);
            let mut member = 0;
            for (at, variant) in variants.iter().enumerate() {
                if variant.fields.is_empty() {
                    continue;
                }
                member += 1;
                let _ = writeln!(out, "variant.{at}:");
                for (k, (name, part)) in variant.fields.iter().enumerate() {
                    let from = offset(program, index, variant.name, name).expect("a field");
                    let to = format!("i32 {member}, i32 {k}");
                    field(&mut out, &format!("{at}.{k}"), part, from, to);
                }
                out.push_str("  br label %done\n");
            }
            out.push_str("done:\n");
        }
        Kind::State { fields, .. } => {
            for (at, (_, part)) in fields.iter().enumerate() {
                let ty = held(part, program).llvm();
                let _ = write!(
                    out,
                    "  %from.{at} = getelementptr {from}, ptr %from, i32 0, i32 {at}
  %to.{at} = getelementptr {to}, ptr %to, i64 0, i64 {at}
  %value.{at} = load {ty}, ptr %from.{at}
"
                );
                let wide = match &part.kind {
                    Kind::Int(Width::I64) => format!("%value.{at}"),
                    kind => {
                        let extend = match kind {
                            Kind::Bool | Kind::Int(Width::U8) => "zext",
                            _ => "sext",
                        };
                        let _ = writeln!(out, "  %wide.{at} = {extend} {ty} %value.{at} to i64");
                        format!("%wide.{at}")
                    }
                };
                let _ = writeln!(out, "  store i64 {wide}, ptr %to.{at}");
            }
        }
        number => {
            let _ = writeln!(out, "  %value = load {from}, ptr %from");
            if matches!(number, Kind::Bool) {
                out.push_str("  %byte = zext i1 %value to i8\n  store i8 %byte, ptr %to\n");
            } else {
                let _ = writeln!(out, "  store {to} %value, ptr %to");
            }
        }
    }
    out.push_str("  ret void\n}\n");
    out
}

/// Where the enum `name` is in the program.
fn place(program: &Program, name: &str) -> usize {
    let mut enums = program.enums.iter();
    enums.position(|e| e.name == name).expect("a declared enum")
}

/// What an argument is in the [`frame`]: a number, a pointer to a struct, or
/// a pointer and a length.
fn argument(shape: &Shape) -> String {
    if pointed(shape) {
        "ptr".to_string()
    } else {
        taken(shape)
    }
}

/// The LLVM type of what an export and its [`body`] share: the arguments,
/// where the host wants the result, and the result until the runtime has
/// found the call without fault.
fn frame(export: &Exported) -> String {
    let mut members: Vec<String> = export.params.iter().map(|(_, s)| argument(s)).collect();
    members.push("ptr".to_string());
    members.push(given(&export.result));
    format!("{{ {} }}", members.join(", "))
}

/// The state an export takes, which is its first argument.
fn takes_state<'s, 'a>(export: &'s Exported<'a>) -> Option<&'s Shape<'a>> {
    let (_, first) = export.params.first()?;
    first.is_state().then_some(first)
}

/// The exported C function: it hands its arguments to the runtime, which
/// runs [`body`] on them, and only then writes where the host asked: the
/// result once the status is good, and otherwise zeros. That place can be
/// within an argument, so nothing is written to it while they are read. It
/// can't share a byte with the state, whose number the host would lose:
/// [`body`] refuses it, and nothing is written at all.
fn entry(define: &str, name: &str, export: &Exported) -> String {
    let frame = frame(export);
    let mut params = Vec::new();
    let mut stores = String::new();
    let mut put = |ty: &str, place: String| {
        let at = params.len();
        params.push(format!("{ty} %in.{at}"));
        let _ = write!(
            stores,
            "  %at.{at} = getelementptr {frame}, ptr %frame, i32 0, {place}
  store {ty} %in.{at}, ptr %at.{at}
"
        );
        at
    };
    for (at, (_, shape)) in export.params.iter().enumerate() {
        if matches!(shape.kind, Kind::Text | Kind::List(_)) {
            put("ptr", format!("i32 {at}, i32 0"));
            put("i64", format!("i32 {at}, i32 1"));
        } else {
            put(&argument(shape), format!("i32 {at}"));
        }
    }
    let to = export.params.len();
    let last = put("ptr", format!("i32 {to}"));
    let handed = handed(&export.result);
    let (mut clears, mut clear) = (String::new(), "%good.to");
    sound(&mut clears, "to", &format!("%in.{last}"), &handed);
    if let Some(state) = takes_state(export) {
        let (given, out) = (taken(state), format!("%in.{last}"));
        apart(&mut clears, "to", ("%in.0", &given), (&out, &handed));
        clears.push_str("  %clear.to = and i1 %good.to, %apart.to\n");
        clear = "%clear.to";
    }
    // What is written, from which block the function then ends, and what ends
    // it when the runtime can't keep a new state.
    let (write, written, refused) = match &export.result.kind {
        Kind::State { machine, fields } => (
            format!(
                "  %kept = call i32 @accord_cabi_state_new(i64 {}, ptr %result.at, i64 {}, ptr %id)
  %is.kept = icmp eq i32 %kept, 0
  br i1 %is.kept, label %hand, label %refused
hand:
  %new = load i64, ptr %id
  store i64 %new, ptr %in.{last}
",
                known(*machine),
                fields.len()
            ),
            "hand",
            "[ %status, %start ], [ %kept, %write ]",
        ),
        _ => (
            format!(
                "  call void @llvm.memcpy.p0.p0.i64(ptr %in.{last}, ptr %result.at, i64 {}, i1 false)\n",
                size(&handed)
            ),
            "write",
            "[ %status, %start ]",
        ),
    };
    let id = if export.result.is_state() {
        "  %id = alloca i64\n"
    } else {
        ""
    };
    format!(
        "
{define} i32 @{name}_{export}({}) {{
start:
  %frame = alloca {frame}
{id}{stores}  %status = call i32 @accord_cabi_call(ptr @accord.cabi.call.{export}, ptr %frame)
  %good = icmp eq i32 %status, 0
  br i1 %good, label %write, label %refused
write:
  %result.at = getelementptr {frame}, ptr %frame, i32 0, i32 {}
{write}  br label %end
refused:
  %why = phi i32 {refused}
{clears}  br i1 {clear}, label %clear, label %end
clear:
  call void @llvm.memset.p0.i64(ptr %in.{last}, i8 0, i64 {}, i1 false)
  br label %end
end:
  %answer = phi i32 [ 0, %{written} ], [ %why, %refused ], [ %why, %clear ]
  ret i32 %answer
}}
",
        params.join(", "),
        to + 1,
        size(&handed),
        export = export.name,
    )
}

/// The exported C function that releases a state of `shape`'s machine.
fn release(define: &str, name: &str, shape: &Shape) -> String {
    let Kind::State { machine, .. } = shape.kind else {
        unreachable!("only a state is released")
    };
    let mut out = format!(
        "\n{define} i32 @{name}_{}_release(ptr %state) {{\nstart:\n",
        shape.key
    );
    usable(&mut out, "state", "%state", &taken(shape));
    let _ = write!(
        out,
        "  %id = load i64, ptr %state
  %status = call i32 @accord_cabi_state_release(i64 {}, i64 %id)
  ret i32 %status
}}
",
        known(machine)
    );
    out
}

/// What the runtime runs for an export: the checks of its arguments, in
/// order, the call and the result written to the [`frame`]. Without a
/// `function` the result is what the state it takes holds.
fn body(
    module: &mut Module,
    program: &Program,
    export: &Exported,
    guard: Option<&str>,
    function: Option<&str>,
) -> String {
    let (frame, given) = (frame(export), given(&export.result));
    let ret = held(&export.result, program);
    let mut out = format!(
        "\ndefine internal i32 @accord.cabi.call.{}(ptr %frame) {{\nstart:\n  store i64 0, ptr @accord.depth\n  %given = alloca {}\n",
        export.name,
        ret.llvm()
    );
    for (at, (_, shape)) in export.params.iter().enumerate() {
        let _ = writeln!(
            out,
            "  %value.{at} = alloca {}",
            held(shape, program).llvm()
        );
    }
    let count = export.params.len();
    // Where the result goes is checked first, and written by [`entry`].
    let _ = write!(
        out,
        "  %to.at = getelementptr {frame}, ptr %frame, i32 0, i32 {count}
  %to = load ptr, ptr %to.at
  %result.at = getelementptr {frame}, ptr %frame, i32 0, i32 {}
",
        count + 1
    );
    let handed = handed(&export.result);
    usable(&mut out, "to", "%to", &handed);
    let _ = writeln!(
        out,
        "  call void @llvm.memset.p0.i64(ptr %result.at, i8 0, i64 {}, i1 false)",
        size(&given)
    );
    let mut args = Vec::new();
    if let Some(Code::Member { machine, .. }) = export.code
        && takes_state(export).is_none()
    {
        // An init doesn't read the fields it takes.
        for (_, ty) in &program.machines[machine].state {
            let ty = lower(ty, program).expect("lowered with its machine").llvm();
            args.push(format!("{ty} zeroinitializer"));
        }
    }
    // Those of the arguments that hold references, each with its type.
    let mut references = Vec::new();
    for (at, (_, shape)) in export.params.iter().enumerate() {
        let _ = writeln!(
            out,
            "  %slot.{at} = getelementptr {frame}, ptr %frame, i32 0, i32 {at}"
        );
        let mut from = format!("%slot.{at}");
        if pointed(shape) {
            let _ = writeln!(out, "  %from.{at} = load ptr, ptr {from}");
            from = format!("%from.{at}");
            usable(&mut out, &format!("from.{at}"), &from, &taken(shape));
        }
        if shape.is_state() {
            apart(&mut out, "state", (&from, &taken(shape)), ("%to", &handed));
            check(&mut out, "apart", "%apart.state", status::POINTER);
        }
        let _ = write!(
            out,
            "  %read.{at} = call i32 @accord.cabi.read.{}(ptr {from}, ptr %value.{at})
  %is.{at} = icmp eq i32 %read.{at}, 0
",
            shape.key
        );
        check(
            &mut out,
            &at.to_string(),
            &format!("%is.{at}"),
            format!("%read.{at}"),
        );
        let held = held(shape, program);
        let ty = held.llvm();
        let _ = writeln!(out, "  %arg.{at} = load {ty}, ptr %value.{at}");
        if let Kind::State { fields, .. } = &shape.kind {
            for (field, (_, part)) in fields.iter().enumerate() {
                let _ = writeln!(
                    out,
                    "  %field.{field} = extractvalue {ty} %arg.{at}, {field}"
                );
                let part = self::held(part, program).llvm();
                args.push(format!("{part} %field.{field}"));
            }
            continue;
        }
        let arg = format!("{ty} %arg.{at}");
        if counted(&held, program) {
            references.push((held, arg.clone()));
        }
        args.push(arg);
    }
    if let Some(guard) = guard {
        // A function takes over its arguments' references, and these are read
        // again.
        for (ty, arg) in &references {
            let retain = module.helper(Helper::Retain, ty);
            let _ = writeln!(out, "  call void {retain}({arg})");
        }
        let _ = writeln!(out, "  %holds = call i1 {guard}({})", args.join(", "));
        check(&mut out, "requires", "%holds", status::REQUIRES);
    }
    let llvm = ret.llvm();
    let Some(function) = function else {
        let _ = write!(
            out,
            "  call void @accord.cabi.give.{}(ptr %value.0, ptr %result.at, ptr null)
  ret i32 0
}}
",
            export.result.key
        );
        return out;
    };
    let _ = write!(
        out,
        "  %result = call {llvm} {function}({})
  store {llvm} %result, ptr %given
  call void @accord.cabi.give.{}(ptr %given, ptr %result.at, ptr null)
",
        args.join(", "),
        export.result.key
    );
    if counted(&ret, program) {
        let release = module.helper(Helper::Release, &ret);
        let _ = writeln!(out, "  call void {release}({llvm} %result)");
    }
    out.push_str("  ret i32 0\n}\n");
    out
}
