//! Records and variants with fields as TypeScript (row 10 of the native
//! code constraints). A record is a plain object of its fields in
//! `camelCase`. A variant with fields is an object whose `$kind` holds the
//! variant's value, beside its fields; a variant without fields is its
//! string, as in an enum without fields. No Accord name holds a `$`, so
//! `$kind` never collides with a field.
//!
//! Inside the module an `i64` is a `bigint`, so a type that holds one has a
//! second declaration for the body, `<Type>$in`. At the boundary a
//! value is checked and copied into that form, `check<Type>$`, and a result
//! is copied back, `outer<Type>$`, each `bigint` checked to be a safe
//! integer. The check reads each field once and rejects an object with a key
//! its type doesn't declare, at the first such key.

use super::boundary::{Words, field_check};
use super::expr::camel;
use super::names::{bound, inside, local};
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
    pub(super) fn field_types(&self) -> Vec<&'a Type> {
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
        Type::List(element) | Type::Set(element) => holds_i64(element, program),
        Type::Map(key, value) => holds_i64(key, program) || holds_i64(value, program),
        other => Structured::of(other, program)
            .is_some_and(|s| s.field_types().iter().any(|t| holds_i64(t, program))),
    }
}

/// The global type `name`, for a module that may see a type of the
/// program's by that name.
pub(super) fn global(name: &str, program: &Program) -> String {
    let mut types = program.enums.iter().map(|e| &e.name);
    let mut records = program.records.iter().map(|r| &r.name);
    let mut machines = program.machines.iter().map(|m| &m.name);
    if types.any(|n| n == name) || records.any(|n| n == name) || machines.any(|n| n == name) {
        format!("globalThis.{name}")
    } else {
        name.to_string()
    }
}

/// A type as the exported function's caller sees it.
pub(super) fn outer(ty: &Type, program: &Program) -> String {
    match ty {
        Type::Apply(..) | Type::Parameter(_) => {
            unreachable!("only concrete types reach TypeScript")
        }
        Type::Bool => "boolean".to_string(),
        Type::Int(_) => "number".to_string(),
        Type::Rat => "Rat$".into(),
        Type::Text => "string".to_string(),
        Type::List(element) => array(&outer(element, program), element),
        Type::Bytes => global("Uint8Array", program),
        Type::Map(key, value) => map(&outer(key, program), &outer(value, program)),
        Type::Set(element) => array(&outer(element, program), element),
        Type::Runtime(name) | Type::Enum(name) | Type::Record(name) => name.clone(),
    }
}

/// A map as an array of its entries, each a key, written `key`, and its
/// value, written `value`, in the built-in order of the keys. A set is an
/// array of its values in that order. Either holds no key twice, so two
/// equal maps or sets are equal arrays, whatever order their keys were
/// inserted in.
fn map(key: &str, value: &str) -> String {
    format!("readonly (readonly [{key}, {value}])[]")
}

/// A `readonly` array of `written`, the element type `element` written; an
/// array of arrays needs parentheses.
fn array(written: &str, element: &Type) -> String {
    if matches!(element, Type::List(_) | Type::Map(..) | Type::Set(_)) {
        format!("readonly ({written})[]")
    } else {
        format!("readonly {written}[]")
    }
}

/// A type as the body sees it: `i64` is a `bigint`, and a type that holds
/// one has a declaration of its own.
pub(super) fn inner(ty: &Type, program: &Program) -> String {
    match ty {
        Type::Int(Width::I64) => "bigint".to_string(),
        Type::List(element) | Type::Set(element) => array(&inner(element, program), element),
        Type::Map(key, value) => map(&inner(key, program), &inner(value, program)),
        Type::Enum(name) | Type::Record(name) if holds_i64(ty, program) => inside(name),
        other => outer(other, program),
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
    let within = |t: &Type| inner(t, program);
    let without = |t: &Type| outer(t, program);
    let mut out = Vec::new();
    let write = |prefix: &str, own: &str, write: &dyn Fn(&Type) -> String| match s {
        Structured::Record(r) => {
            format!("{prefix}type {own} = {{\n{}}};\n", record_fields(r, write))
        }
        Structured::Enum(e) => format!("{prefix}type {own} = {};\n", members(e, write)),
    };
    if exported {
        out.push(write("export ", name, &without));
    }
    if holds_i64(&ty, program) {
        out.push(write("", &inside(name), &within));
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
            Type::List(element) | Type::Set(element) => pending.push((**element).clone()),
            Type::Map(key, value) => pending.extend([(**key).clone(), (**value).clone()]),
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
pub(super) fn indent(text: &str) -> String {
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
    let names: Vec<String> = fields.iter().map(|(f, _)| bound(f)).collect();
    let cast: Vec<String> = fields
        .iter()
        .map(|(field, ty)| {
            let written = if is_structured(ty, program) {
                "unknown".to_string()
            } else {
                outer(ty, program)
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
        let (check, uses_text, value) =
            field_check(program, &local(field), &camel(field), ty, &words);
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
    super::boundary::outer_value(program, ty, &read, &at, 0).unwrap_or(read)
}

/// `outer<Type>$`, for a type that holds an `i64`: the body's value copied
/// for the caller.
pub(super) fn outer_copy(s: &Structured, program: &Program) -> String {
    let name = s.name();
    let mut out = format!(
        "function outer{name}$(where$: string, value$: {}): {name} {{\n",
        inside(name)
    );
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

/// That `a` comes before `b` in the built-in order, both of `ty`: a call,
/// or for a field, a comparison.
pub(super) fn less(ty: &Type, a: &str, b: &str) -> String {
    match ty {
        Type::Apply(..) | Type::Parameter(_) => {
            unreachable!("only concrete types reach TypeScript")
        }
        Type::Bool => format!("!{a} && {b}"),
        Type::Int(_) => format!("{a} < {b}"),
        Type::Rat => format!("ratLess$({a}, {b})"),
        Type::Text => format!("text$less({a}, {b})"),
        Type::Enum(name) | Type::Record(name) => format!("less${name}({a}, {b})"),
        Type::List(_) | Type::Bytes | Type::Map(..) | Type::Set(_) | Type::Runtime(_) => {
            unreachable!("`check` orders no list, map, set or runtime value")
        }
    }
}

/// The statements that return whether `a`'s fields come before `b`'s: the
/// first that differ decides.
fn fields_less(fields: &[(String, Type)], program: &Program) -> String {
    let mut out = String::new();
    for (index, (field, ty)) in fields.iter().enumerate() {
        let (x, y) = (format!("a.{}", camel(field)), format!("b.{}", camel(field)));
        let here = less(ty, &x, &y);
        if index + 1 == fields.len() {
            return out + &format!("return {here};\n");
        }
        let differ = if *ty == Type::Rat || is_structured(ty, program) {
            format!("!value$equal({x}, {y})")
        } else {
            format!("{x} !== {y}")
        };
        out += &format!("if ({differ}) {{\n  return {here};\n}}\n");
    }
    out + "return false;\n"
}

/// `less$<Type>`, the built-in order on an enum or a record: an enum's
/// variants as declared, then by their fields; a record's fields in order.
pub(super) fn order(ty: &Type, program: &Program) -> Option<String> {
    let own = inner(ty, program);
    let (name, body) = match ty {
        Type::Record(name) => {
            let r = program.records.iter().find(|r| r.name == *name)?;
            (name, fields_less(&r.fields, program))
        }
        Type::Enum(name) => {
            let e = program.enums.iter().find(|e| e.name == *name)?;
            let texts: Vec<String> = e
                .variants
                .iter()
                .map(|v| super::expr::string(&e.text(v)))
                .collect();
            let plain = e.fields.iter().any(Vec::is_empty);
            let fielded = !e.fields.iter().all(Vec::is_empty);
            let tag = match (plain, fielded) {
                (true, true) => "typeof value$ === \"string\" ? value$ : value$.$kind",
                (true, false) => "value$",
                _ => "value$.$kind",
            };
            let mut body = format!(
                "const order$ = [{}];\nconst rank$ = (value$: {own}): number => order$.indexOf({tag});\n",
                texts.join(", ")
            );
            if !fielded {
                body += "return rank$(a) < rank$(b);\n";
                return Some(less_function(name, &own, &body));
            }
            body += "if (rank$(a) !== rank$(b)) {\n  return rank$(a) < rank$(b);\n}\n";
            for (fields, text) in e.fields.iter().zip(&texts) {
                if fields.is_empty() {
                    continue;
                }
                let is = |v: &str| {
                    if plain {
                        format!("typeof {v} !== \"string\" && {v}.$kind === {text}")
                    } else {
                        format!("{v}.$kind === {text}")
                    }
                };
                body += &format!(
                    "if ({} && {}) {{\n{}}}\n",
                    is("a"),
                    is("b"),
                    indent(&fields_less(fields, program))
                );
            }
            body += "return false;\n";
            (name, body)
        }
        _ => return None,
    };
    Some(less_function(name, &own, &body))
}

/// `less$<name>`, of values written `own`, returning as `body` does.
fn less_function(name: &str, own: &str, body: &str) -> String {
    format!(
        "// Whether `a` comes before `b` in Accord's order.\nfunction less${name}(a: {own}, b: {own}): boolean {{\n{}}}\n",
        indent(body)
    )
}

/// The helpers structured values need, each with the call that shows a
/// module uses it.
pub(super) const HELPERS: [(&str, &str); 5] = [
    (
        "bytes$held(",
        "// `items`, a specification's `Bytes`: a `Uint8Array` where each is a byte.
// One that isn't would wrap there, so `items` stays as it is, equal to none.
function bytes$held(items: readonly number[]): Uint8Array {
  return items.every((item) => item >= 0 && item <= 255) ? new Uint8Array(items) : items as unknown as Uint8Array;
}
",
    ),
    (
        "value$held(",
        "// A specification's integer as a value holds one of a narrow type: a
// `number`, or the `bigint` itself past what a `number` holds exactly, which
// equals no such value and still compares in order with one.
function value$held(value: bigint): number {
  const held = Number(value);
  return Number.isSafeInteger(held) ? held : value as unknown as number;
}
",
    ),
    (
        "list$sort(",
        "// `items` in the order of their keys; items with equal keys keep their order.
function list$sort<T, K>(items: readonly T[], key: (item: T) => K, less: (a: K, b: K) => boolean): T[] {
  const keyed = items.map((item) => ({ item, key: key(item) }));
  keyed.sort((a, b) => (less(a.key, b.key) ? -1 : less(b.key, a.key) ? 1 : 0));
  return keyed.map((entry) => entry.item);
}
",
    ),
    (
        "value$safe(",
        "// The value of `value`, which a safe integer must hold, as a number.
function value$safe(where$: string, value$: bigint): number {
  if (value$ < -9007199254740991n || value$ > 9007199254740991n) {
    throw new RangeError(`${where$} is not a safe integer`);
  }
  return Number(value$);
}
",
    ),
    (
        "value$equal(",
        "// Whether two values are equal, comparing records and variants field by field.
function value$equal(a: unknown, b: unknown): boolean {
  if (a === b) {
    return true;
  }
  if (typeof a !== \"object\" || typeof b !== \"object\" || a === null || b === null) {
    return false;
  }
  const left = Object.entries(a);
  const right = new Map(Object.entries(b));
  return left.length === right.size && left.every(([key, value]) => right.has(key) && value$equal(value, right.get(key)));
}
",
    ),
];
