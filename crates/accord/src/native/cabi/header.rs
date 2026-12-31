//! A library's C header, for C11 and C++17.

use std::fmt::Write;

use super::{Exported, Kind, Names, STATUSES, Shape, distinct};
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
        (false, true) => format!("{name}_{}_in_t", shape.key),
        (false, false) => format!("{name}_{}_t", shape.key),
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

/// Those of `shapes` that cross as structs.
pub(super) fn structs<'s, 'a>(shapes: Vec<&'s Shape<'a>>) -> Vec<&'s Shape<'a>> {
    shapes.into_iter().filter(|s| !s.number()).collect()
}

/// The header, or a refusal when two of its names would be the same.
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
    for (comes_in, shapes) in [(true, filled(exports)), (false, read(exports))] {
        for shape in shapes {
            let given = names.take(c_type(name, shape, comes_in))?;
            out.push_str(&structure(name, shape, comes_in, &given));
        }
    }
    for export in exports {
        let symbol = names.take(format!("{name}_{}", export.function.name))?;
        out.push('\n');
        for clause in &export.function.clauses {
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
                Kind::Record(_) | Kind::Variant(..) => {
                    format!("const {} *{param}", c_type(name, shape, true))
                }
                number => format!("int64_t {param} /* {} */", number.words()),
            });
        }
        params.push(format!("{} *out", c_type(name, &export.result, false)));
        let _ = writeln!(out, "int32_t {symbol}(\n    {}\n);", params.join(",\n    "));
    }
    let free = names.take(format!("{name}_free"))?;
    let live = names.take(format!("{name}_live"))?;
    let _ = write!(
        out,
        "
/* Frees the `data` of a text or a list the library gave, on any thread. A
   list's frees every text and list inside it, which can't be freed alone.
   Null is freed already. */
int32_t {free}(void *data);

/* How many results' texts and lists are not yet freed. */
int64_t {live}(void);

#ifdef __cplusplus
}}
#endif

#endif
"
    );
    Ok(out)
}
