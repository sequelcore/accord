//! Records and variants with fields as TypeScript (row 10 of the native
//! code constraints). A record is a plain object of its fields in
//! `camelCase`. A variant with fields is an object whose `$kind` holds the
//! variant's value, beside its fields; a variant without fields is its
//! string, as in an enum without fields. No Accord name holds a `$`, so
//! `$kind` never collides with a field.
//!
//! Inside the module an `i64` is a `bigint`, so a type that holds one has a
//! second declaration for the body, named with a `$`. At the boundary a
//! value is checked and copied into that form, `check<Type>$`, and a result
//! is copied back, `outer<Type>$`, each `bigint` checked to be a safe
//! integer. The check reads each field once and rejects an object with a key
//! its type doesn't declare, at the first such key.

use super::boundary::{Words, field_check};
use super::expr::camel;
use crate::syntax::{Enum, Program, Record, Type, Width};

/// A record or an enum with fields, by name.
pub(super) enum Structured<'a> {
    Record(&'a Record),
    Enum(&'a Enum),
}

impl<'a> Structured<'a> {
    pub(super) fn of(ty: &Type, program: &'a Program) -> Option<Structured<'a>> {
        match ty {
            Type::Record(name) => program
                .records
                .iter()
                .find(|r| r.name == *name)
                .map(Structured::Record),
            Type::Enum(name) => program
                .enums
                .iter()
                .find(|e| e.name == *name && e.has_fields())
                .map(Structured::Enum),
            _ => None,
        }
    }

    fn name(&self) -> &'a str {
        self.declared_at().0
    }

    /// Its name, and the line and file it is declared at.
    pub(super) fn declared_at(&self) -> (&'a str, usize, usize) {
        match self {
            Structured::Record(r) => (&r.name, r.line, r.file),
            Structured::Enum(e) => (&e.name, e.line, e.file),
        }
    }

    /// Its type.
    pub(super) fn ty(&self) -> Type {
        match self {
            Structured::Record(r) => Type::Record(r.name.clone()),
            Structured::Enum(e) => Type::Enum(e.name.clone()),
        }
    }

    /// Every field's type, in every variant.
    fn field_types(&self) -> Vec<&'a Type> {
        match self {
            Structured::Record(r) => r.fields.iter().map(|(_, t)| t).collect(),
            Structured::Enum(e) => e.fields.iter().flatten().map(|(_, t)| t).collect(),
        }
    }
}

/// Whether `ty` is a record or an enum with fields, or a list of either.
pub(super) fn is_structured(ty: &Type, program: &Program) -> bool {
    match ty {
        Type::List(element) => is_structured(element, program),
        other => Structured::of(other, program).is_some(),
    }
}

/// Whether a value of `ty` holds an `i64`, anywhere inside.
pub(super) fn holds_i64(ty: &Type, program: &Program) -> bool {
    match ty {
        Type::Int(Width::I64) => true,
        Type::List(element) => holds_i64(element, program),
        other => Structured::of(other, program)
            .is_some_and(|s| s.field_types().iter().any(|t| holds_i64(t, program))),
    }
}

/// Whether a value of `ty` holds a `u8` or `Bytes`, anywhere inside.
pub(super) fn holds_bytes(ty: &Type, program: &Program) -> bool {
    match ty {
        Type::Int(Width::U8) | Type::Bytes => true,
        Type::List(element) => holds_bytes(element, program),
        other => Structured::of(other, program)
            .is_some_and(|s| s.field_types().iter().any(|t| holds_bytes(t, program))),
    }
}

/// A type as the exported function's caller sees it.
pub(super) fn outer(ty: &Type) -> String {
    match ty {
        Type::Bool => "boolean".to_string(),
        Type::Int(_) => "number".to_string(),
        Type::Text => "string".to_string(),
        Type::List(element) => format!("readonly {}[]", outer(element)),
        Type::Bytes => "Uint8Array".to_string(),
        Type::Runtime(_) => {
            unreachable!("`accord build` refuses a program with a runtime declaration")
        }
        Type::Enum(name) | Type::Record(name) => name.clone(),
    }
}

/// A type as the body sees it: `i64` is a `bigint`, and a type that holds
/// one is its own declaration with a `$`.
pub(super) fn inner(ty: &Type, program: &Program) -> String {
    match ty {
        Type::Int(Width::I64) => "bigint".to_string(),
        Type::List(element) => format!("readonly {}[]", inner(element, program)),
        Type::Enum(name) | Type::Record(name) if holds_i64(ty, program) => format!("{name}$"),
        other => outer(other),
    }
}

/// The members of an enum with fields, each type written by `write`.
fn members(e: &Enum, write: &dyn Fn(&Type) -> String) -> String {
    let members: Vec<String> = e
        .variants
        .iter()
        .zip(&e.fields)
        .map(|(variant, fields)| {
            let value = super::expr::string(&e.text(variant));
            if fields.is_empty() {
                return value;
            }
            let fields: String = fields
                .iter()
                .map(|(field, ty)| format!("; readonly {}: {}", camel(field), write(ty)))
                .collect();
            format!("{{ readonly $kind: {value}{fields} }}")
        })
        .collect();
    members.join(" | ")
}

/// A record's fields, one per line, each type written by `write`.
fn record_fields(r: &Record, write: &dyn Fn(&Type) -> String) -> String {
    r.fields
        .iter()
        .map(|(field, ty)| format!("  readonly {}: {};\n", camel(field), write(ty)))
        .collect()
}

/// The declarations of `s`: its exported type, when `exported`, and its
/// type for the body, when it holds an `i64`.
pub(super) fn declarations(s: &Structured, program: &Program, exported: bool) -> Vec<String> {
    let name = s.name();
    let ty = match s {
        Structured::Record(_) => Type::Record(name.to_string()),
        Structured::Enum(_) => Type::Enum(name.to_string()),
    };
    let inside = |t: &Type| inner(t, program);
    let mut out = Vec::new();
    let write = |prefix: &str, own: &str, write: &dyn Fn(&Type) -> String| match s {
        Structured::Record(r) => {
            format!("{prefix}type {own} = {{\n{}}};\n", record_fields(r, write))
        }
        Structured::Enum(e) => format!("{prefix}type {own} = {};\n", members(e, write)),
    };
    if exported {
        out.push(write("export ", name, &outer));
    }
    if holds_i64(&ty, program) {
        out.push(write("", &format!("{name}$"), &inside));
    }
    out
}

/// Every record and enum with fields that a value of one of `types` holds,
/// in the program's order: enums, then records.
pub(super) fn reached<'a>(types: &[&Type], program: &'a Program) -> Vec<Structured<'a>> {
    let mut names: Vec<String> = Vec::new();
    let mut pending: Vec<Type> = types.iter().map(|t| (*t).clone()).collect();
    while let Some(ty) = pending.pop() {
        match &ty {
            Type::List(element) => pending.push((**element).clone()),
            other => {
                if let Some(s) = Structured::of(other, program)
                    && !names.iter().any(|n| n == s.name())
                {
                    names.push(s.name().to_string());
                    pending.extend(s.field_types().into_iter().cloned());
                }
            }
        }
    }
    let enums = program
        .enums
        .iter()
        .filter(|e| names.contains(&e.name))
        .map(Structured::Enum);
    let records = program
        .records
        .iter()
        .filter(|r| names.contains(&r.name))
        .map(Structured::Record);
    enums.chain(records).collect()
}

/// `text` with every line indented by two more spaces.
fn indent(text: &str) -> String {
    text.lines()
        .map(|line| {
            if line.is_empty() {
                "\n".to_string()
            } else {
                format!("  {line}\n")
            }
        })
        .collect()
}

/// How a check inside `check<Type>$` names a field: after the place
/// `where$` names.
fn field_words() -> Words<'static> {
    Words {
        subject: &|field| format!("${{where$}}.{field}"),
        render: &|message| format!("`{message}`"),
        place: &|field, index| match index {
            None => format!("`${{where$}}.{field}`"),
            Some(i) => format!("`${{where$}}.{field}[${{{i}}}]`"),
        },
    }
}

/// The checks of `fields`, the destructuring that reads each once, and the
/// object of their values for the body, after `prefix` (`$kind`, for a
/// variant). Also whether a check is of a text.
fn read_fields(
    program: &Program,
    fields: &[(String, Type)],
    prefix: &str,
) -> (String, String, bool) {
    let names: Vec<String> = fields.iter().map(|(f, _)| camel(f)).collect();
    let cast: Vec<String> = fields
        .iter()
        .map(|(field, ty)| {
            let written = if is_structured(ty, program) {
                "unknown".to_string()
            } else {
                outer(ty)
            };
            format!("readonly {}: {written}", camel(field))
        })
        .collect();
    let read = format!(
        "  const {{ {} }} = value$ as {{ {} }};\n",
        names.join(", "),
        cast.join("; ")
    );
    let words = field_words();
    let mut checks = String::new();
    let mut text = false;
    let mut values = Vec::new();
    for (field, ty) in fields {
        let (check, uses_text, value) = field_check(program, field, ty, &words);
        checks += &check;
        text |= uses_text;
        values.push(format!("{}: {value}", camel(field)));
    }
    let object = format!("{{ {prefix}{} }}", values.join(", "));
    (read + &checks, object, text)
}

/// The test that every own key of `value$` is one of `keys`.
fn keys_check(keys: &[String], owner: &str) -> String {
    let tests: Vec<String> = keys.iter().map(|k| format!("key$ === \"{k}\"")).collect();
    format!(
        "  if (!Object.keys(value$).every((key$) => {})) {{\n    throw new TypeError(`${{where$}} has a key that {owner} doesn't declare`);\n  }}\n",
        tests.join(" || ")
    )
}

const NOT_AN_OBJECT: &str =
    "  if (typeof value$ !== \"object\" || value$ === null || Array.isArray(value$)) {\n";

/// `check<Type>$`: the value checked and copied for the body. Also whether
/// it checks a text.
pub(super) fn checker(s: &Structured, program: &Program) -> (String, bool) {
    let name = s.name();
    let ty = match s {
        Structured::Record(_) => Type::Record(name.to_string()),
        Structured::Enum(_) => Type::Enum(name.to_string()),
    };
    let not_one = format!("    throw new TypeError(`${{where$}} must be a {name}`);\n  }}\n");
    let mut out = format!(
        "function check{name}$(where$: string, value$: unknown): {} {{\n",
        inner(&ty, program)
    );
    let mut text = false;
    match s {
        Structured::Record(r) => {
            out += NOT_AN_OBJECT;
            out += &not_one;
            let keys: Vec<String> = r.fields.iter().map(|(f, _)| camel(f)).collect();
            out += &keys_check(&keys, name);
            let (read, object, uses_text) = read_fields(program, &r.fields, "");
            text |= uses_text;
            out += &read;
            out += &format!("  return {object};\n");
        }
        Structured::Enum(e) => {
            let plain: Vec<String> = e
                .variants
                .iter()
                .zip(&e.fields)
                .filter(|(_, f)| f.is_empty())
                .map(|(v, _)| format!("value$ === {}", super::expr::string(&e.text(v))))
                .collect();
            if !plain.is_empty() {
                out += &format!(
                    "  if ({}) {{\n    return value$;\n  }}\n",
                    plain.join(" || ")
                );
            }
            out += NOT_AN_OBJECT;
            out += &not_one;
            out += "  const kind$ = (value$ as { readonly $kind?: unknown }).$kind;\n";
            for (variant, fields) in e.variants.iter().zip(&e.fields) {
                if fields.is_empty() {
                    continue;
                }
                let value = super::expr::string(&e.text(variant));
                let mut keys = vec!["$kind".to_string()];
                keys.extend(fields.iter().map(|(f, _)| camel(f)));
                let (read, object, uses_text) =
                    read_fields(program, fields, &format!("$kind: {value}, "));
                text |= uses_text;
                let block = keys_check(&keys, &format!("{name}.{variant}"))
                    + &read
                    + &format!("  return {object};\n");
                out += &format!("  if (kind$ === {value}) {{\n{}  }}\n", indent(&block));
            }
            out += &format!("  throw new TypeError(`${{where$}} must be a {name}`);\n");
        }
    }
    (out + "}\n", text)
}

/// A field of `value$` for the caller: a `bigint` checked to be a safe
/// integer, a type that holds one copied back, anything else as it is.
fn outer_field(program: &Program, field: &str, ty: &Type) -> String {
    let at = format!("`${{where$}}.{field}`");
    let read = format!("value$.{field}");
    match ty {
        Type::Int(Width::I64) => format!("safe$({at}, {read})"),
        Type::Enum(name) | Type::Record(name) if holds_i64(ty, program) => {
            format!("outer{name}$({at}, {read})")
        }
        _ => read,
    }
}

/// `outer<Type>$`, for a type that holds an `i64`: the body's value copied
/// for the caller.
pub(super) fn outer_copy(s: &Structured, program: &Program) -> String {
    let name = s.name();
    let mut out = format!("function outer{name}$(where$: string, value$: {name}$): {name} {{\n");
    let object = |prefix: &str, fields: &[(String, Type)]| {
        let parts: Vec<String> = fields
            .iter()
            .map(|(f, t)| format!("{}: {}", camel(f), outer_field(program, &camel(f), t)))
            .collect();
        format!("{{ {prefix}{} }}", parts.join(", "))
    };
    match s {
        Structured::Record(r) => out += &format!("  return {};\n", object("", &r.fields)),
        Structured::Enum(e) => {
            if e.fields.iter().any(Vec::is_empty) {
                out += "  if (typeof value$ === \"string\") {\n    return value$;\n  }\n";
            }
            let with_fields: Vec<(&String, &Vec<(String, Type)>)> = e
                .variants
                .iter()
                .zip(&e.fields)
                .filter(|(_, f)| !f.is_empty())
                .collect();
            for (index, (variant, fields)) in with_fields.iter().enumerate() {
                let value = super::expr::string(&e.text(variant));
                let copy = object(&format!("$kind: {value}, "), fields);
                if index + 1 == with_fields.len() {
                    out += &format!("  return {copy};\n");
                } else {
                    out +=
                        &format!("  if (value$.$kind === {value}) {{\n    return {copy};\n  }}\n");
                }
            }
        }
    }
    out + "}\n"
}

/// The helpers structured values need, each with the call that shows a
/// module uses it.
pub(super) const HELPERS: [(&str, &str); 2] = [
    (
        "safe$(",
        "// The value of `value`, which a safe integer must hold, as a number.
function safe$(where$: string, value$: bigint): number {
  if (value$ < -9007199254740991n || value$ > 9007199254740991n) {
    throw new RangeError(`${where$} is not a safe integer`);
  }
  return Number(value$);
}
",
    ),
    (
        "equal$(",
        "// Whether two values are equal, comparing records and variants field by field.
function equal$(a: unknown, b: unknown): boolean {
  if (a === b) {
    return true;
  }
  if (typeof a !== \"object\" || typeof b !== \"object\" || a === null || b === null) {
    return false;
  }
  const left = Object.entries(a);
  const right = new Map(Object.entries(b));
  return left.length === right.size && left.every(([key, value]) => right.has(key) && equal$(value, right.get(key)));
}
",
    ),
];
