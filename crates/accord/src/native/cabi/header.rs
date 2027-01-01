//! A library's C header, for C11 and C++17.

use std::collections::HashSet;
use std::fmt::Write;

use super::{Exported, Kind, Names, STATUSES, Shape, distinct, refused, states};
use crate::Diagnostic;
use crate::syntax::{ClauseKind, Enum, Width, default_text};

/// What a number or a tag goes out as.
pub(super) fn number(kind: &Kind) -> &'static str {
    match kind {
        Kind::Bool | Kind::Int(Width::U8) => "uint8_t",
        Kind::Int(Width::I64) => "int64_t",
        _ => "int32_t",
    }
}

/// The C type of what comes in for a value of `shape`, or of what goes out.
fn c_type(name: &str, shape: &Shape, comes_in: bool) -> String {
    match (shape.number(), comes_in) {
        (true, true) => "int64_t".to_string(),
        (true, false) => number(&shape.kind).to_string(),
        // The host gives back the state it was given.
        (false, true) if !shape.is_state() => format!("{name}_{}_in_t", shape.key),
        (false, _) => format!("{name}_{}_t", shape.key),
    }
}

/// The struct a host fills for a `shape`, or reads.
fn structure(name: &str, shape: &Shape, comes_in: bool, given: &str) -> String {
    let mut out = String::from("\n");
    let constant = if comes_in { "const " } else { "" };
    let fields = |out: &mut String, indent: &str, fields: &[(&str, Shape)]| {
        for (field, part) in fields {
            let _ = writeln!(
                out,
                "{indent}{} {field}; /* {} */",
                c_type(name, part, comes_in),
                part.kind.words()
            );
        }
    };
    match &shape.kind {
        Kind::Text => {
            out.push_str(if comes_in {
                "/* UTF-8 the host keeps. */\n"
            } else {
                "/* UTF-8 the library gave, not ended by a zero. */\n"
            });
            let _ = writeln!(out, "typedef struct {{\n    {constant}uint8_t *data;");
            out.push_str("    size_t length; /* in bytes */\n");
        }
        Kind::List(element) => {
            let _ = writeln!(
                out,
                "typedef struct {{\n    {constant}{} *data; /* {} */
    size_t length;",
                c_type(name, element, comes_in),
                shape.kind.words(),
            );
        }
        Kind::Record(parts) => {
            out.push_str("typedef struct {\n");
            fields(&mut out, "    ", parts);
        }
        Kind::Variant(e, variants) => {
            let read = if comes_in {
                "The library reads only the member `tag` names."
            } else {
                "Every member but the one `tag` names is zero."
            };
            let tag = if comes_in { "int64_t" } else { "int32_t" };
            let _ = writeln!(
                out,
                "/* {read} */\ntypedef struct {{\n    {tag} tag; /* a variant of {} */",
                e.name
            );
            for variant in variants.iter().filter(|v| !v.fields.is_empty()) {
                out.push_str("    struct {\n");
                fields(&mut out, "        ", &variant.fields);
                let _ = writeln!(out, "    }} {};", variant.member);
            }
        }
        _ => unreachable!("a number has no struct"),
    }
    let _ = writeln!(out, "}} {given};");
    out
}

/// What `live` counts.
pub(super) fn held(exports: &[Exported]) -> &'static str {
    if states(exports).is_empty() {
        "How many results' texts and lists are not yet freed."
    } else {
        "How many results' texts and lists are not yet freed, and states not yet released."
    }
}

/// The constant that names each variant's number, without the library's
/// name: `PLAN_FREE`.
pub(super) fn constants(shape: &Shape, e: &Enum) -> Vec<String> {
    e.variants
        .iter()
        .map(|variant| format!("{}_{}", shape.key, default_text(variant)).to_uppercase())
        .collect()
}

/// The enums among `shapes`, each with its shape.
pub(super) fn enums<'s, 'a>(shapes: &[&'s Shape<'a>]) -> Vec<(&'s Shape<'a>, &'a Enum)> {
    shapes
        .iter()
        .filter_map(|&shape| match shape.kind {
            Kind::Enum(e) | Kind::Variant(e, _) => Some((shape, e)),
            _ => None,
        })
        .collect()
}

/// Every shape an export's arguments or result holds.
pub(super) fn crossing<'s, 'a>(exports: &'s [Exported<'a>]) -> Vec<&'s Shape<'a>> {
    distinct(
        exports
            .iter()
            .flat_map(|e| e.params.iter().map(|(_, s)| s).chain([&e.result])),
    )
}

/// The shapes whose structs a host fills: a text or a list that is an
/// argument by itself needs none.
pub(super) fn filled<'s, 'a>(exports: &'s [Exported<'a>]) -> Vec<&'s Shape<'a>> {
    let params = exports.iter().flat_map(|e| e.params.iter().map(|(_, s)| s));
    let roots = params.flat_map(|shape| match &shape.kind {
        Kind::Text => Vec::new(),
        Kind::List(element) => vec![&**element],
        _ => vec![shape],
    });
    structs(distinct(roots))
}

/// The shapes whose structs a host reads.
pub(super) fn read<'s, 'a>(exports: &'s [Exported<'a>]) -> Vec<&'s Shape<'a>> {
    structs(distinct(exports.iter().map(|e| &e.result)))
}

/// The structs of what comes in, those [`filled`] leaves out included: the
/// Rust binding declares them all.
pub(super) fn given<'s, 'a>(exports: &'s [Exported<'a>]) -> Vec<&'s Shape<'a>> {
    let params = exports.iter().flat_map(|e| e.params.iter().map(|(_, s)| s));
    structs(distinct(params))
}

/// The struct that holds the number of a state of `shape`'s machine.
fn state(name: &str, shape: &Shape) -> String {
    let (key, machine) = (&shape.key, &shape.name);
    format!(
        "
/* A state of {machine}. The library keeps it and never changes it. Copy this
   and use it on any thread, but release it once, whatever copies there are. An
   event gives a new state and leaves the one it is given, still to be
   released. All zero is no state. `{name}_{key}_fields` reads what one holds,
   and no function takes that back. A result can't be written over a state. */
typedef struct {{
    uint64_t id;
}} {};
",
        c_type(name, shape, false)
    )
}

/// Takes the name of every struct the header or a binding declares, and
/// refuses a parameter or a field that would hide one.
fn types(name: &str, exports: &[Exported], names: &mut Names) -> Result<(), Diagnostic> {
    let mut types = HashSet::new();
    for (comes_in, shapes) in [(true, given(exports)), (false, read(exports))] {
        for shape in shapes {
            types.insert(names.take(c_type(name, shape, comes_in))?);
        }
    }
    for shape in states(exports) {
        types.insert(names.take(c_type(name, shape, false))?);
    }
    let hides = |what: String| {
        Err(refused(format!(
            "{what} has the name of a type of the C library `{name}`"
        )))
    };
    for export in exports {
        for (param, _) in &export.params {
            // Python's types don't start with the library's name.
            if types.contains(*param) || types.contains(&format!("{name}_{param}")) {
                let function = &export.name;
                return hides(format!("the parameter `{param}` of `{function}`"));
            }
        }
    }
    // In C++ a member hides a type from the members beside it.
    for shape in crossing(exports) {
        let owner = &shape.name;
        let field = |fields: &[(&str, Shape)]| {
            let hidden = fields.iter().find(|(field, _)| types.contains(*field));
            hidden.map_or(Ok(()), |(field, _)| {
                hides(format!("the field `{field}` of `{owner}`"))
            })
        };
        match &shape.kind {
            Kind::Record(fields) => field(fields)?,
            Kind::Variant(_, variants) => {
                for variant in variants.iter().filter(|v| !v.fields.is_empty()) {
                    if types.contains(&variant.member) {
                        return hides(format!("the variant `{}` of `{owner}`", variant.name));
                    }
                    field(&variant.fields)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Those of `shapes` that cross as structs of their parts.
fn structs<'s, 'a>(shapes: Vec<&'s Shape<'a>>) -> Vec<&'s Shape<'a>> {
    let parted = |s: &&Shape| !s.number() && !s.is_state();
    shapes.into_iter().filter(parted).collect()
}

/// The header, or a refusal when two of its names, or of the structs a binding
/// declares, would be the same.
pub(super) fn header(name: &str, exports: &[Exported]) -> Result<String, Diagnostic> {
    let upper = name.to_uppercase();
    let mut names = Names::new(name);
    let mut out = format!(
        "/* Written by Accord. Experimental: this interface can change.
   Every function returns a status. When it isn't {upper}_STATUS_OK, the
   result is zeroed, unless the pointer to it is what is wrong. A type whose
   name ends in `_in_t` is what the host gives and keeps; the others are what
   the library gives. */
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
        let constant = names.take(format!("{upper}_STATUS_{status}"))?;
        let _ = writeln!(out, "    {constant} = {number}, /* {words} */");
    }
    out.push_str("};\n");
    for (shape, e) in enums(&crossing(exports)) {
        let _ = writeln!(out, "\n/* {} */\nenum {{", e.name);
        for (at, constant) in constants(shape, e).into_iter().enumerate() {
            let constant = names.take(format!("{upper}_{constant}"))?;
            let _ = writeln!(out, "    {constant} = {at},");
        }
        out.push_str("};\n");
    }
    types(name, exports, &mut names)?;
    for (comes_in, shapes) in [(true, filled(exports)), (false, read(exports))] {
        for shape in shapes {
            let given = c_type(name, shape, comes_in);
            out.push_str(&structure(name, shape, comes_in, &given));
        }
    }
    for shape in states(exports) {
        out.push_str(&state(name, shape));
    }
    for export in exports {
        let symbol = names.take(format!("{name}_{}", export.name))?;
        out.push('\n');
        for clause in export.clauses {
            if clause.kind == ClauseKind::Requires {
                let _ = writeln!(out, "/* {} */", clause.text.replace("*/", "* /"));
            }
        }
        let mut params: Vec<String> = Vec::new();
        for (param, shape) in &export.params {
            params.push(match &shape.kind {
                Kind::Text => {
                    format!("const uint8_t *{param}, size_t {param}_length")
                }
                Kind::List(element) => format!(
                    "const {} *{param}, size_t {param}_length",
                    c_type(name, element, true)
                ),
                Kind::Record(_) | Kind::Variant(..) | Kind::State { .. } => {
                    format!("const {} *{param}", c_type(name, shape, true))
                }
                number => format!("int64_t {param} /* {} */", number.words()),
            });
        }
        params.push(format!("{} *out", c_type(name, &export.result, false)));
        let _ = writeln!(out, "int32_t {symbol}(\n    {}\n);", params.join(",\n    "));
    }
    for shape in states(exports) {
        let symbol = names.take(format!("{name}_{}_release", shape.key))?;
        let _ = write!(
            out,
            "
/* Releases a state of {}, on any thread. All zero is released already. */
int32_t {symbol}(const {} *state);
",
            shape.name,
            c_type(name, shape, true)
        );
    }
    let held = held(exports);
    let free = names.take(format!("{name}_free"))?;
    let live = names.take(format!("{name}_live"))?;
    let _ = write!(
        out,
        "
/* Frees the `data` of a text or a list the library gave, on any thread. A
   list's frees every text and list inside it, which can't be freed alone.
   Null is freed already. */
int32_t {free}(void *data);

/* {held} */
int64_t {live}(void);

#ifdef __cplusplus
}}
#endif

#endif
"
    );
    Ok(out)
}
