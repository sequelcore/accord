//! A library's Rust binding: the C declarations, in a module `ffi`, and a
//! function for each export that takes and gives Rust's own types.
//!
//! Rust converts no integer by itself, so a wrapper's types already hold each
//! number to its range. A type of the program keeps its name, so everything
//! else is named in full (`::std::…`) or is in a module of its own.

use std::fmt::Write;

use super::header::{crossing, given, held, number, read};
use super::{Exported, Kind, Names, STATUSES, Shape, distinct, states};
use crate::Diagnostic;
use crate::syntax::ClauseKind;

/// Rust's keywords that no other language here keeps, so that a parameter or
/// a field can have them, written `r#type`.
const RAW: &str = " abstract become box dyn final fn gen impl let loop macro match mod move mut \
    override priv pub ref trait type unsized use where ";

/// `name` as Rust writes it.
fn raw(name: &str) -> String {
    if RAW.contains(&format!(" {name} ")) {
        format!("r#{name}")
    } else {
        name.to_string()
    }
}

/// A type's name: `Option<i64>` is `OptionI64`.
fn camel(name: &str) -> String {
    let mut out = String::new();
    let mut start = true;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            start = true;
        } else if start {
            out.extend(c.to_uppercase());
            start = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// The Rust type a value of `shape` is, within another or as a result.
/// `root` leads to the types of the program.
fn owned(shape: &Shape, root: &str) -> String {
    match &shape.kind {
        Kind::Bool => "bool".to_string(),
        Kind::Int(width) => width.name().to_string(),
        Kind::Text => "::std::string::String".to_string(),
        Kind::List(element) => format!("::std::vec::Vec<{}>", owned(element, root)),
        _ => format!("{root}{}", camel(&shape.name)),
    }
}

/// The Rust type of a function's parameter.
fn borrowed(shape: &Shape, root: &str) -> String {
    match &shape.kind {
        Kind::Text => "&str".to_string(),
        Kind::List(element) => format!("&[{}]", owned(element, root)),
        Kind::Record(_) | Kind::Variant(..) | Kind::State { .. } => {
            format!("&{}", owned(shape, root))
        }
        _ => owned(shape, root),
    }
}

/// The type in `ffi` of what comes in for a `shape`, or of what goes out.
/// `root` leads to `ffi`.
fn c_type(name: &str, shape: &Shape, comes_in: bool, root: &str) -> String {
    match (shape.number(), comes_in) {
        (true, true) => "i64".to_string(),
        (true, false) => match number(&shape.kind) {
            "uint8_t" => "u8",
            "int32_t" => "i32",
            _ => "i64",
        }
        .to_string(),
        (false, true) if !shape.is_state() => format!("{root}{name}_{}_in_t", shape.key),
        (false, _) => format!("{root}{name}_{}_t", shape.key),
    }
}

/// The type of a record or an enum, as a program in Rust declares it, or of a
/// machine's states.
fn declaration(library: &str, shape: &Shape) -> String {
    let name = camel(&shape.name);
    let mut out = String::new();
    match &shape.kind {
        Kind::State { .. } => {
            return format!(
                "
/// A state of `{}`, which never changes. The library keeps it until this is
/// dropped.
#[derive(Debug)]
pub struct {name}({});

impl ::std::ops::Drop for {name} {{
    fn drop(&mut self) {{
        // SAFETY: it is a pointer to the number the library gave.
        unsafe {{ ffi::{library}_{}_release(&self.0) }};
    }}
}}
",
                shape.name,
                c_type(library, shape, false, "ffi::"),
                shape.key
            );
        }
        Kind::Enum(e) => {
            let _ = writeln!(
                out,
                "\n#[derive(Clone, Copy, Debug, PartialEq, Eq)]\npub enum {name} {{"
            );
            for (at, variant) in e.variants.iter().enumerate() {
                let _ = writeln!(out, "    {variant} = {at},");
            }
        }
        Kind::Record(fields) => {
            let _ = writeln!(
                out,
                "\n#[derive(Clone, Debug, PartialEq, Eq)]\npub struct {name} {{"
            );
            for (field, part) in fields {
                let _ = writeln!(out, "    pub {}: {},", raw(field), owned(part, ""));
            }
        }
        Kind::Variant(_, variants) => {
            let _ = writeln!(
                out,
                "\n#[derive(Clone, Debug, PartialEq, Eq)]\npub enum {name} {{"
            );
            for variant in variants {
                if variant.fields.is_empty() {
                    let _ = writeln!(out, "    {},", variant.name);
                    continue;
                }
                let _ = writeln!(out, "    {} {{", variant.name);
                for (field, part) in &variant.fields {
                    let _ = writeln!(out, "        {}: {},", raw(field), owned(part, ""));
                }
                out.push_str("    },\n");
            }
        }
        _ => return out,
    }
    out.push_str("}\n");
    out
}

/// The struct in `ffi` a host fills for a `shape`, or reads.
fn structure(name: &str, shape: &Shape, comes_in: bool) -> String {
    let mut out = String::new();
    let mut declare = |name: &str, fields: Vec<(String, String)>| {
        let _ = writeln!(
            out,
            "\n    #[repr(C)]\n    #[derive(Clone, Copy, Debug)]\n    pub struct {name} {{"
        );
        for (field, ty) in fields {
            let _ = writeln!(out, "        pub {}: {ty},", raw(&field));
        }
        out.push_str("    }\n");
    };
    let held = |fields: &[(&str, Shape)]| {
        fields
            .iter()
            .map(|(field, part)| (field.to_string(), c_type(name, part, comes_in, "")))
            .collect::<Vec<_>>()
    };
    let pointer = |to: &str| {
        let kind = if comes_in { "const" } else { "mut" };
        vec![
            ("data".to_string(), format!("*{kind} {to}")),
            ("length".to_string(), "usize".to_string()),
        ]
    };
    let given = c_type(name, shape, comes_in, "");
    match &shape.kind {
        Kind::Text => declare(&given, pointer("u8")),
        Kind::List(element) => declare(&given, pointer(&c_type(name, element, comes_in, ""))),
        Kind::Record(fields) => declare(&given, held(fields)),
        Kind::Variant(_, variants) => {
            let tag = if comes_in { "i64" } else { "i32" };
            let mut members = vec![("tag".to_string(), tag.to_string())];
            for variant in variants.iter().filter(|v| !v.fields.is_empty()) {
                let inner = format!("{}__{given}", variant.member);
                declare(&inner, held(&variant.fields));
                members.push((variant.member.clone(), inner));
            }
            declare(&given, members);
        }
        Kind::State { .. } => declare(&given, vec![("id".to_string(), "u64".to_string())]),
        _ => unreachable!("a number has no struct"),
    }
    out
}

/// The function in `convert` that makes what comes in from a Rust value.
/// What it points to is the value's, or is put in `keep`.
fn into(name: &str, shape: &Shape) -> String {
    let key = &shape.key;
    let ffi = "super::ffi::";
    // By reference, whatever the type: an element or a field is behind one.
    let takes = match shape.number() {
        true => format!("&{}", owned(shape, "super::")),
        false => borrowed(shape, "super::"),
    };
    let gives = c_type(name, shape, true, ffi);
    let mut out =
        format!("\n    pub fn into_{key}(value: {takes}, keep: &mut Keep) -> {gives} {{\n");
    match &shape.kind {
        Kind::Enum(_) => out.push_str("        *value as i64\n"),
        Kind::Bool | Kind::Int(_) => out.push_str("        i64::from(*value)\n"),
        Kind::Text => {
            let _ = writeln!(
                out,
                "        {gives} {{ data: value.as_ptr(), length: value.len() }}"
            );
        }
        Kind::List(element) => {
            let _ = write!(
                out,
                "        let row: ::std::vec::Vec<{}> =
            value.iter().map(|item| into_{}(item, keep)).collect();
        let given = {gives} {{ data: row.as_ptr(), length: row.len() }};
        keep.push(::std::boxed::Box::new(row));
        given
",
                c_type(name, element, true, ffi),
                element.key
            );
        }
        Kind::Record(fields) => {
            let _ = writeln!(out, "        {gives} {{");
            for (field, part) in fields {
                let field = raw(field);
                let _ = writeln!(
                    out,
                    "            {field}: into_{}(&value.{field}, keep),",
                    part.key
                );
            }
            out.push_str("        }\n");
        }
        Kind::Variant(_, variants) => {
            let own = owned(shape, "super::");
            let _ = write!(
                out,
                "        // SAFETY: numbers and pointers can all be zero.
        let mut given: {gives} = unsafe {{ ::std::mem::zeroed() }};
        match value {{
"
            );
            for (at, variant) in variants.iter().enumerate() {
                // A field's own name could hide one used here.
                let binds: Vec<String> = variant
                    .fields
                    .iter()
                    .enumerate()
                    .map(|(k, (field, _))| format!("{}: field_{k}", raw(field)))
                    .collect();
                let _ = writeln!(
                    out,
                    "            {own}::{} {{ {} }} => {{
                given.tag = {at};",
                    variant.name,
                    binds.join(", ")
                );
                for (k, (field, part)) in variant.fields.iter().enumerate() {
                    let _ = writeln!(
                        out,
                        "                given.{}.{} = into_{}(field_{k}, keep);",
                        raw(&variant.member),
                        raw(field),
                        part.key
                    );
                }
                out.push_str("            }\n");
            }
            out.push_str("        }\n        given\n");
        }
        Kind::State { .. } => unreachable!("a state goes in as it came out"),
    }
    out.push_str("    }\n");
    out
}

/// The function in `convert` that copies what the library gave.
fn from(name: &str, shape: &Shape) -> String {
    let gives = owned(shape, "super::");
    let mut out = format!(
        "\n    /// # Safety\n    ///\n    /// The library must have given `value`, its buffers not yet freed.
    pub unsafe fn from_{}(value: &{}) -> {gives} {{\n",
        shape.key,
        c_type(name, shape, false, "super::ffi::")
    );
    let copied = |fields: &[(&str, Shape)], at: &str, indent: &str| {
        let mut out = String::new();
        for (field, part) in fields {
            let field = raw(field);
            let _ = writeln!(
                out,
                "{indent}{field}: unsafe {{ from_{}(&{at}.{field}) }},",
                part.key
            );
        }
        out
    };
    match &shape.kind {
        Kind::State { .. } => {
            let _ = writeln!(out, "        {gives}(*value)");
        }
        Kind::Bool => out.push_str("        *value != 0\n"),
        Kind::Int(_) => out.push_str("        *value\n"),
        Kind::Enum(e) => {
            out.push_str("        match *value {\n");
            for (at, variant) in e.variants.iter().enumerate() {
                let _ = writeln!(out, "            {at} => {gives}::{variant},");
            }
            out.push_str(
                "            other => ::std::unreachable!(\"the library gave no variant {other}\"),
        }
",
            );
        }
        Kind::Text => out.push_str(
            "        let bytes = unsafe { ::std::slice::from_raw_parts(value.data, value.length) };
        ::std::string::String::from_utf8(bytes.to_vec()).expect(\"the library gives UTF-8\")
",
        ),
        Kind::List(element) => {
            let _ = write!(
                out,
                "        let row = unsafe {{ ::std::slice::from_raw_parts(value.data, value.length) }};
        row.iter().map(|item| unsafe {{ from_{}(item) }}).collect()
",
                element.key
            );
        }
        Kind::Record(fields) => {
            let _ = writeln!(out, "        {gives} {{");
            out.push_str(&copied(fields, "value", "            "));
            out.push_str("        }\n");
        }
        Kind::Variant(_, variants) => {
            out.push_str("        match value.tag {\n");
            for (at, variant) in variants.iter().enumerate() {
                let _ = writeln!(out, "            {at} => {gives}::{} {{", variant.name);
                let member = format!("value.{}", raw(&variant.member));
                out.push_str(&copied(&variant.fields, &member, "                "));
                out.push_str("            },\n");
            }
            out.push_str(
                "            other => ::std::unreachable!(\"the library gave no variant {other}\"),
        }
",
            );
        }
    }
    out.push_str("    }\n");
    out
}

/// The function that calls an export.
fn wrapper(name: &str, export: &Exported) -> String {
    let function = &export.name;
    let params: Vec<String> = export
        .params
        .iter()
        .map(|(param, shape)| format!("{}: {}", raw(param), borrowed(shape, "")))
        .collect();
    let mut out = String::from("\n");
    for clause in export.clauses {
        if clause.kind == ClauseKind::Requires {
            for line in clause.text.lines() {
                let _ = writeln!(out, "// {}", line.trim());
            }
        }
    }
    let _ = write!(
        out,
        "pub fn {}({}) -> ::std::result::Result<{}, i32> {{
    let mut _keep: convert::Keep = ::std::vec::Vec::new();
",
        raw(function),
        params.join(", "),
        owned(&export.result, "")
    );
    let mut args = Vec::new();
    for (at, (param, shape)) in export.params.iter().enumerate() {
        if shape.is_state() {
            args.push(format!("&{}.0", raw(param)));
            continue;
        }
        let given = if shape.number() { "&" } else { "" };
        let _ = writeln!(
            out,
            "    let _in_{at} = convert::into_{}({given}{}, &mut _keep);",
            shape.key,
            raw(param)
        );
        match &shape.kind {
            Kind::Text | Kind::List(_) => {
                args.push(format!("_in_{at}.data"));
                args.push(format!("_in_{at}.length"));
            }
            Kind::Record(_) | Kind::Variant(..) => args.push(format!("&_in_{at}")),
            _ => args.push(format!("_in_{at}")),
        }
    }
    args.push("&mut _out".to_string());
    let _ = write!(
        out,
        "    // SAFETY: numbers and pointers can all be zero.
    let mut _out: {} = unsafe {{ ::std::mem::zeroed() }};
    // SAFETY: each pointer is to what its length says, kept until the end.
    let _status = unsafe {{ ffi::{name}_{function}({}) }};
    if _status != STATUS_OK {{
        return ::std::result::Result::Err(_status);
    }}
    // SAFETY: the status says the library wrote the result.
    let _given = unsafe {{ convert::from_{}(&_out) }};
",
        c_type(name, &export.result, false, "ffi::"),
        args.join(", "),
        export.result.key
    );
    for data in export.result.owned("_out") {
        // Each step of the path is a member, which can be a keyword.
        let data: Vec<String> = data.split('.').map(raw).collect();
        let _ = write!(
            out,
            "    // SAFETY: the library gave the buffer, copied above and freed once.
    unsafe {{ ffi::{name}_free({}.cast()) }};
",
            data.join(".")
        );
    }
    out.push_str("    ::std::result::Result::Ok(_given)\n}\n");
    out
}

/// The binding, or a refusal when two of its types would have one name.
pub(super) fn rust(name: &str, exports: &[Exported]) -> Result<String, Diagnostic> {
    let mut out = "//! Written by Accord. Experimental: this interface can change.
//!
//! Each function gives its result, or the status that says why there is none.
//! Declare this file as a module, and link the library it is beside.

#![allow(dead_code, non_camel_case_types, non_snake_case, unused_mut, unused_variables)]

"
    .to_string();
    for (status, number, words) in STATUSES {
        let _ = writeln!(
            out,
            "/// {words}\npub const STATUS_{status}: i32 = {number};"
        );
    }
    let mut names = Names::new(name);
    for shape in crossing(exports) {
        let declared = declaration(name, shape);
        if !declared.is_empty() {
            let own = names.take(camel(&shape.name))?;
            if own == "Self" {
                return Err(super::refused("Rust can't name a type `Self`".to_string()));
            }
        }
        out.push_str(&declared);
    }
    for export in exports {
        out.push_str(&wrapper(name, export));
    }
    let _ = write!(
        out,
        "
/// {} These functions free
/// their own.
pub fn live() -> i64 {{
    // SAFETY: it takes nothing.
    unsafe {{ ffi::{name}_live() }}
}}

/// The library as its header declares it.
pub mod ffi {{",
        held(exports)
    );
    for shape in states(exports) {
        out.push_str(&structure(name, shape, false));
    }
    // An argument's text or list is made by the function a field's is, so its
    // struct is declared even where no field needs it.
    for (comes_in, shapes) in [(true, given(exports)), (false, read(exports))] {
        for shape in shapes {
            out.push_str(&structure(name, shape, comes_in));
        }
    }
    let _ = write!(
        out,
        "\n    #[link(name = \"{name}\")]\n    unsafe extern \"C\" {{\n"
    );
    for export in exports {
        let mut params = Vec::new();
        for (param, shape) in &export.params {
            let own = raw(param);
            match &shape.kind {
                Kind::Text => {
                    params.push(format!("{own}: *const u8, {param}_length: usize"));
                }
                Kind::List(element) => params.push(format!(
                    "{own}: *const {}, {param}_length: usize",
                    c_type(name, element, true, "")
                )),
                Kind::Record(_) | Kind::Variant(..) | Kind::State { .. } => {
                    params.push(format!("{own}: *const {}", c_type(name, shape, true, "")));
                }
                _ => params.push(format!("{own}: i64")),
            }
        }
        params.push(format!(
            "out: *mut {}",
            c_type(name, &export.result, false, "")
        ));
        let _ = writeln!(
            out,
            "        pub fn {name}_{}({}) -> i32;",
            export.name,
            params.join(", ")
        );
    }
    for shape in states(exports) {
        let _ = writeln!(
            out,
            "        pub fn {name}_{}_release(state: *const {}) -> i32;",
            shape.key,
            c_type(name, shape, true, "")
        );
    }
    let _ = write!(
        out,
        "        pub fn {name}_free(data: *mut ::std::ffi::c_void) -> i32;
        pub fn {name}_live() -> i64;
    }}
}}

mod convert {{
    /// What an argument points to, until the call is over.
    pub type Keep = ::std::vec::Vec<::std::boxed::Box<dyn ::std::any::Any>>;
"
    );
    for shape in distinct(exports.iter().flat_map(|e| e.params.iter().map(|(_, s)| s))) {
        if !shape.is_state() {
            out.push_str(&into(name, shape));
        }
    }
    for shape in distinct(exports.iter().map(|e| &e.result)) {
        out.push_str(&from(name, shape));
    }
    out.push_str("}\n");
    Ok(out)
}
