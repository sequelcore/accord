//! The exported function: it checks what the proofs assume of its caller,
//! its parameters' types and ranges and each `requires`, and then calls the
//! body. Integers in a `requires` are mathematical, so they are `bigint`s.
//!
//! A machine's state is a `readonly` object of its fields. An event or
//! observer takes it first and checks it, its fields and then every
//! invariant and helper invariant, before it checks anything else.

use super::enumeration;
use super::expr::{Context, Scope, camel, string, suspends};
use super::structured::{Structured, holds_i64, indent, outer};
use crate::syntax::{ClauseKind, Function, Machine, Program, Role, Type, Width};

pub(super) const TEXT_CHECK: &str = "function isText$(value: string): boolean {
  for (const character of value) {
    const point = character.codePointAt(0)!;
    if ((point >= 0xd800 && point <= 0xdfff) || point > 0x2ffff) {
      return false;
    }
  }
  return true;
}
";

/// The helpers that count, compare and slice texts by code point, as the
/// proofs do; JavaScript's `.length`, `<` and `.slice` count, compare and
/// slice UTF-16 units.
pub(super) const TEXT_HELPERS: [(&str, &str); 4] = [
    (
        "textSlice$(",
        "// The code points of `value` from `from` up to `to`, not included; with no
// `to`, the one at `from`.
function textSlice$(value: string, from: bigint, to: bigint = from + 1n): string {
  return codePoints$(value).slice(Number(from), Number(to)).join(\"\");
}
",
    ),
    (
        "textLength$(",
        "// The number of code points in `value`, not of UTF-16 units.
function textLength$(value: string): bigint {
  return BigInt(codePoints$(value).length);
}
",
    ),
    // After the two that call it, so either brings it in.
    (
        "codePoints$(",
        "// The code points of the two texts read last, so a scan of one text, or
// of two side by side, finds them once, not at every step.
let read$: [string, string[]][] = [];
// The code points of `value`.
function codePoints$(value: string): string[] {
  const found = read$.findIndex(([text]) => text === value);
  const entry: [string, string[]] = found === -1 ? [value, Array.from(value)] : read$[found]!;
  if (found !== 0) {
    read$ = [entry, ...read$.filter((_, i) => i !== found)].slice(0, 2);
  }
  return entry[1];
}
",
    ),
    (
        "textLess$(",
        "// Whether `a` comes before `b`, comparing code points, not UTF-16 units.
function textLess$(a: string, b: string): boolean {
  const left = a[Symbol.iterator]();
  const right = b[Symbol.iterator]();
  for (;;) {
    const x = left.next();
    const y = right.next();
    if (y.done) {
      return false;
    }
    if (x.done) {
      return true;
    }
    const p = x.value.codePointAt(0)!;
    const q = y.value.codePointAt(0)!;
    if (p !== q) {
      return p < q;
    }
  }
}
",
    ),
];

const TEXT_RANGE: &str = "must hold only characters up to U+2FFFF, with no lone surrogates";

/// `text` escaped for a template literal.
pub(super) fn escaped(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if matches!(c, '\\' | '`' | '$') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A template literal that starts with `${where}: `, so a check of a state
/// says which exported function it runs for. The message is escaped.
fn template(message: &str) -> String {
    format!("`${{where$}}: {}`", escaped(message))
}

/// An `if` that throws `error` with the message, a literal, when `check`.
fn throw(check: &str, error: &str, message: &str) -> String {
    format!("  if ({check}) {{\n    throw new {error}({message});\n  }}\n")
}

/// How a check words what it found.
pub(super) struct Words<'a> {
    /// What the value is called in a message, given its variable.
    pub subject: &'a dyn Fn(&str) -> String,
    /// A message as a TypeScript literal.
    pub render: &'a dyn Fn(&str) -> String,
    /// A TypeScript string naming the value, given its variable, or one of
    /// its elements, given also the variable that holds the element's index.
    pub place: &'a dyn Fn(&str, Option<&str>) -> String,
}

/// The checks of the value `field` names, of type `ty`, one `if` each;
/// whether one is of a text; and the value as the body takes it: an `i64`
/// as a `bigint`, a record or variant checked and copied.
pub(super) fn field_check(
    program: &Program,
    field: &str,
    ty: &Type,
    words: &Words,
) -> (String, bool, String) {
    let p = camel(field);
    let subject = (words.subject)(&p);
    let must = |what: &str| (words.render)(&format!("{subject} must be {what}"));
    let variants = |enum_name: &str| -> String {
        let e = enumeration(program, enum_name).expect("`check` resolves every enum");
        let values: Vec<String> = e.variants.iter().map(|v| string(&e.text(v))).collect();
        format!("[{}]", values.join(", "))
    };
    let mut out = String::new();
    let mut text = false;
    let mut value = p.clone();
    if Structured::of(ty, program).is_some() {
        let name = ty.name();
        value = format!("check{name}$({}, {p})", (words.place)(&p, None));
        return (out, text, value);
    }
    match ty {
        Type::Map(..) | Type::Set(_) => unreachable!("`accord build` refuses maps and sets"),
        Type::Bool => {
            out += &throw(
                &format!("typeof {p} !== \"boolean\""),
                "TypeError",
                &must("a Bool"),
            );
        }
        Type::Int(width) => {
            let article = if *width == Width::U8 { "a" } else { "an" };
            let label = format!("{article} {}", width.name());
            out += &throw(
                &format!("typeof {p} !== \"number\""),
                "TypeError",
                &must(&label),
            );
            out += &match width {
                Width::U8 | Width::I32 => throw(
                    &format!(
                        "!Number.isInteger({p}) || {p} < {} || {p} > {}",
                        width.min(),
                        width.max()
                    ),
                    "RangeError",
                    &must(&label),
                ),
                Width::I64 => {
                    value = format!("BigInt({p})");
                    throw(
                        &format!("!Number.isSafeInteger({p})"),
                        "RangeError",
                        &must("a safe integer"),
                    )
                }
            };
        }
        Type::Text => {
            text = true;
            out += &throw(
                &format!("typeof {p} !== \"string\""),
                "TypeError",
                &must("a Text"),
            );
            out += &throw(
                &format!("!isText$({p})"),
                "RangeError",
                &(words.render)(&format!("{subject} {TEXT_RANGE}")),
            );
        }
        Type::Enum(e) => {
            out += &throw(
                &format!("!{}.includes({p})", variants(e)),
                "TypeError",
                &must(&format!("a {e}")),
            );
        }
        Type::Record(_) => unreachable!("a record is structured"),
        // A `Uint8Array` holds only bytes, so its elements need no check.
        Type::Bytes => {
            out += &throw(
                &format!("!({p} instanceof Uint8Array)"),
                "TypeError",
                &must("a Bytes"),
            );
        }
        // The runtime's type is the shape of what it gives: an object a
        // caller may also make, which is read through `next`.
        Type::Runtime(name) => {
            out += &throw(
                &format!(
                    "typeof {p} !== \"object\" || {p} === null || typeof {p}.next !== \"function\""
                ),
                "TypeError",
                &must(&format!("a {name}")),
            );
        }
        Type::List(element) if Structured::of(element, program).is_some() => {
            out += &throw(
                &format!("!Array.isArray({p})"),
                "TypeError",
                &must(&format!("a {}", ty.name())),
            );
            value = format!(
                "{p}.map((item$, index$) => check{}$({}, item$))",
                element.name(),
                (words.place)(&p, Some("index$"))
            );
        }
        Type::List(element) if matches!(**element, Type::Int(_) | Type::List(_) | Type::Bytes) => {
            out += &throw(
                &format!("!Array.isArray({p})"),
                "TypeError",
                &must(&format!("a {}", ty.name())),
            );
            let place = (words.place)(&p, Some("index0$"));
            let (checks, uses_text) = item_checks(program, element, "item0$", &place, 0);
            text |= uses_text;
            out += &each(&p, 0, &checks);
            if let Some(converted) = item_value(program, element, "item0$", &place, 0) {
                value = mapped(&p, 0, &converted);
            }
        }
        Type::List(element) => {
            let item = match element.as_ref() {
                Type::Bool => "typeof item === \"boolean\"".to_string(),
                Type::Text => "typeof item === \"string\"".to_string(),
                Type::Enum(e) => format!("{}.includes(item)", variants(e)),
                other => unreachable!("`check` admits no List<{}>", other.name()),
            };
            let check = format!("!Array.isArray({p}) || !{p}.every((item) => {item})");
            out += &throw(&check, "TypeError", &must(&format!("a {}", ty.name())));
            if **element == Type::Text {
                text = true;
                out += &throw(
                    &format!("!{p}.every(isText$)"),
                    "RangeError",
                    &(words.render)(&format!("{subject} {TEXT_RANGE}")),
                );
            }
        }
    }
    (out, text, value)
}

/// What `place`, a template or string literal, holds, written for a template
/// literal, so another template can extend it.
fn inside(place: &str) -> String {
    if let Some(template) = place.strip_prefix('`').and_then(|p| p.strip_suffix('`')) {
        return template.to_string();
    }
    let quoted = place
        .strip_prefix('"')
        .and_then(|p| p.strip_suffix('"'))
        .expect("a place is a template or string literal");
    escaped(&quoted.replace("\\\"", "\"").replace("\\\\", "\\"))
}

/// `list.forEach` running `checks` on each element, `item<depth>$` at
/// `index<depth>$`; nothing when there are none.
fn each(list: &str, depth: usize, checks: &str) -> String {
    if checks.is_empty() {
        return String::new();
    }
    let index = if checks.contains(&format!("index{depth}$")) {
        format!(", index{depth}$")
    } else {
        String::new()
    };
    format!(
        "  {list}.forEach((item{depth}${index}) => {{\n{}  }});\n",
        indent(checks)
    )
}

/// `list.map` giving `value` for each element, `item<depth>$` at
/// `index<depth>$`.
fn mapped(list: &str, depth: usize, value: &str) -> String {
    let index = if value.contains(&format!("index{depth}$")) {
        format!(", index{depth}$")
    } else {
        String::new()
    };
    format!("{list}.map((item{depth}${index}) => {value})")
}

/// The checks of `item`, an element of a list `depth` lists deep, of type
/// `ty`, that `place` names; and whether one is of a text. A record or a
/// variant with fields is checked as [`item_value`] copies it.
fn item_checks(
    program: &Program,
    ty: &Type,
    item: &str,
    place: &str,
    depth: usize,
) -> (String, bool) {
    let must = |what: &str| format!("`{} must be {what}`", inside(place));
    let mut out = String::new();
    let mut text = false;
    if Structured::of(ty, program).is_some() {
        return (out, text);
    }
    match ty {
        Type::Map(..) | Type::Set(_) => unreachable!("`accord build` refuses maps and sets"),
        Type::Bool => {
            out += &throw(
                &format!("typeof {item} !== \"boolean\""),
                "TypeError",
                &must("a Bool"),
            );
        }
        Type::Text => {
            text = true;
            out += &throw(
                &format!("typeof {item} !== \"string\""),
                "TypeError",
                &must("a Text"),
            );
            out += &throw(
                &format!("!isText$({item})"),
                "RangeError",
                &format!("`{} {TEXT_RANGE}`", inside(place)),
            );
        }
        Type::Int(width) => {
            let article = if *width == Width::U8 { "a" } else { "an" };
            let label = format!("{article} {}", width.name());
            out += &throw(
                &format!("typeof {item} !== \"number\""),
                "TypeError",
                &must(&label),
            );
            out += &match width {
                Width::U8 | Width::I32 => throw(
                    &format!(
                        "!Number.isInteger({item}) || {item} < {} || {item} > {}",
                        width.min(),
                        width.max()
                    ),
                    "RangeError",
                    &must(&label),
                ),
                Width::I64 => throw(
                    &format!("!Number.isSafeInteger({item})"),
                    "RangeError",
                    &must("a safe integer"),
                ),
            };
        }
        Type::Enum(e) => {
            let e = enumeration(program, e).expect("`check` resolves every enum");
            let values: Vec<String> = e.variants.iter().map(|v| string(&e.text(v))).collect();
            out += &throw(
                &format!("![{}].includes({item})", values.join(", ")),
                "TypeError",
                &must(&format!("a {}", e.name)),
            );
        }
        Type::Bytes => {
            out += &throw(
                &format!("!({item} instanceof Uint8Array)"),
                "TypeError",
                &must("a Bytes"),
            );
        }
        Type::List(element) => {
            out += &throw(
                &format!("!Array.isArray({item})"),
                "TypeError",
                &must(&format!("a {}", ty.name())),
            );
            let inner = format!("item{}$", depth + 1);
            let at = format!("`{}[${{index{}$}}]`", inside(place), depth + 1);
            let (checks, uses_text) = item_checks(program, element, &inner, &at, depth + 1);
            text |= uses_text;
            out += &each(item, depth + 1, &checks);
        }
        Type::Record(_) => unreachable!("a record is structured"),
        Type::Runtime(_) => unreachable!("`check` admits no list of a runtime type"),
    }
    (out, text)
}

/// `item`, of type `ty`, as the body takes it, when that differs: an `i64`
/// as a `bigint`, a record or variant checked and copied, a list of either
/// mapped.
fn item_value(
    program: &Program,
    ty: &Type,
    item: &str,
    place: &str,
    depth: usize,
) -> Option<String> {
    if Structured::of(ty, program).is_some() {
        return Some(format!("check{}$({place}, {item})", ty.name()));
    }
    match ty {
        Type::Int(Width::I64) => Some(format!("BigInt({item})")),
        Type::List(element) => {
            let inner = format!("item{}$", depth + 1);
            let at = format!("`{}[${{index{}$}}]`", inside(place), depth + 1);
            item_value(program, element, &inner, &at, depth + 1)
                .map(|value| mapped(item, depth + 1, &value))
        }
        _ => None,
    }
}

/// `value`, of type `ty`, for the caller, when that differs: a `bigint`
/// checked to be a safe integer, a type that holds one copied back, a list
/// of either mapped. `place` names it.
pub(super) fn outer_value(
    program: &Program,
    ty: &Type,
    value: &str,
    place: &str,
    depth: usize,
) -> Option<String> {
    match ty {
        Type::Int(Width::I64) => Some(format!("safe$({place}, {value})")),
        Type::Enum(name) | Type::Record(name) if holds_i64(ty, program) => {
            Some(format!("outer{name}$({place}, {value})"))
        }
        Type::List(element) => {
            let item = format!("item{depth}$");
            let at = format!("`{}[${{index{depth}$}}]`", inside(place));
            outer_value(program, element, &item, &at, depth + 1)
                .map(|converted| mapped(value, depth, &converted))
        }
        _ => None,
    }
}

/// The checks of `params`' types and ranges, one `if` each, and whether any
/// is of a text. Each parameter is a variable of its camel-case name.
fn param_checks(program: &Program, params: &[(String, Type)], words: &Words) -> (String, bool) {
    let mut out = String::new();
    let mut text = false;
    for (param, ty) in params {
        let (check, uses_text, _) = field_check(program, param, ty, words);
        out += &check;
        text |= uses_text;
    }
    (out, text)
}

/// The fields as a comma-separated list of camel-case names.
fn field_names(machine: &Machine) -> String {
    let names: Vec<String> = machine.state.iter().map(|(n, _)| camel(n)).collect();
    names.join(", ")
}

/// The machine's state as a type: its fields, in order.
pub(super) fn state_type(machine: &Machine) -> String {
    let mut out = format!("export type {} = {{\n", machine.name);
    for (field, ty) in &machine.state {
        out += &format!("  readonly {}: {};\n", camel(field), outer(ty));
    }
    out + "};\n"
}

/// The function that checks a state: that it is an object with the fields'
/// types and ranges, and that it meets every invariant and then every helper
/// invariant. Also whether it checks a text.
pub(super) fn state_check(program: &Program, machine: &Machine) -> (String, bool) {
    let name = &machine.name;
    let mut out = format!("function check{name}$(where$: string, state$: {name}): {name} {{\n");
    out += &throw(
        "typeof state$ !== \"object\" || state$ === null",
        "TypeError",
        &template(&format!("state must be a {name}")),
    );
    out += &format!("  const {{ {} }} = state$;\n", field_names(machine));
    let (checks, text) = param_checks(
        program,
        &machine.state,
        &Words {
            subject: &|field| format!("state.{field}"),
            render: &template,
            place: &|field, _| template(&format!("state.{field}")),
        },
    );
    out += &checks;
    let spec = Scope {
        params: &machine.state,
        context: Context::Spec,
        functions: &[],
        enums: &program.enums,
        records: &program.records,
        renamed: &[],
        indices: &[],
    };
    for helper in [false, true] {
        for invariant in machine.invariants.iter().filter(|c| c.helper == helper) {
            let check = format!("!({})", spec.bare(&invariant.expr, None));
            out += &throw(
                &check,
                "RangeError",
                &template(&format!("state breaks {}", invariant.text)),
            );
        }
    }
    out += &format!("  return {{ {} }};\n", field_names(machine));
    (out + "}\n", text)
}

/// The exported function of a function, or of a machine's init, event or
/// observer, and whether it checks a text. An event or observer takes the
/// machine's state first; an init has none to take.
pub(super) fn wrapper(
    program: &Program,
    function: &Function,
    machine: Option<&Machine>,
) -> (String, bool) {
    let name = camel(&function.name);
    let role = function.machine.map(|m| m.role);
    let state = function.machine.map_or(0, |m| m.state);
    let reads_state = role.is_some_and(|r| r != Role::Init);
    let own = &function.params[state..];
    let ret = match (role, machine) {
        (Some(Role::Init | Role::Event), Some(machine)) => machine.name.clone(),
        _ => outer(&function.ret),
    };
    let mut params: Vec<String> = Vec::new();
    if let (true, Some(machine)) = (reads_state, machine) {
        params.push(format!("state$: {}", machine.name));
    }
    params.extend(
        own.iter()
            .map(|(n, t)| format!("{}: {}", camel(n), outer(t))),
    );
    // A function that waits on the world gives its result as a `Promise`.
    let waits = suspends(function);
    let (keyword, ret) = if waits {
        ("async function", format!("Promise<{ret}>"))
    } else {
        ("function", ret)
    };
    let mut out = format!("export {keyword} {name}({}): {ret} {{\n", params.join(", "));
    if let (true, Some(machine)) = (reads_state, machine) {
        out += &format!(
            "  const {{ {} }} = check{}$({}, state$);\n",
            field_names(machine),
            machine.name,
            string(&name)
        );
    }
    let words = Words {
        subject: &|p| p.to_string(),
        render: &|message| string(&format!("{name}: {message}")),
        place: &|p, index| match index {
            None => string(&format!("{name}: {p}")),
            Some(i) => format!("`{}[${{{i}}}]`", escaped(&format!("{name}: {p}"))),
        },
    };
    let mut text = false;
    // Each parameter as the body takes it, and those a check copied.
    let mut values: Vec<String> = Vec::new();
    let mut renamed: Vec<String> = Vec::new();
    for (param, ty) in own {
        let (check, uses_text, value) = field_check(program, param, ty, &words);
        out += &check;
        text |= uses_text;
        if Structured::of(ty, program).is_some()
            || matches!(ty, Type::List(_)) && value != camel(param)
        {
            out += &format!("  const {}$ = {value};\n", camel(param));
            values.push(format!("{}$", camel(param)));
            renamed.push(param.clone());
        } else {
            values.push(value);
        }
    }
    let spec = Scope {
        params: &function.params,
        context: Context::Spec,
        functions: &[],
        enums: &program.enums,
        records: &program.records,
        renamed: &renamed,
        indices: &[],
    };
    for clause in function
        .clauses
        .iter()
        .filter(|c| c.kind == ClauseKind::Requires)
    {
        let check = format!("!({})", spec.bare(&clause.expr, None));
        out += &throw(
            &check,
            "RangeError",
            &string(&format!("{name}: {}", clause.text)),
        );
    }
    // An event or observer passes the state's fields first; an init has none.
    let fields = if role == Some(Role::Init) {
        &[][..]
    } else {
        &function.params[..state]
    };
    let mut args: Vec<String> = fields
        .iter()
        .map(|(n, t)| match t {
            Type::Int(Width::I64) => format!("BigInt({})", camel(n)),
            _ => camel(n),
        })
        .collect();
    args.extend(values);
    let call = format!("{name}$({})", args.join(", "));
    let call = if waits { format!("await {call}") } else { call };
    let unsafe_fields: Vec<String> = match (role, machine) {
        (Some(Role::Init | Role::Event), Some(machine)) => machine
            .state
            .iter()
            .filter(|(_, ty)| *ty == Type::Int(Width::I64))
            .map(|(field, _)| format!("!Number.isSafeInteger(result.{})", camel(field)))
            .collect(),
        _ => Vec::new(),
    };
    if function.machine.is_none_or(|m| m.role == Role::Observer)
        && function.ret == Type::Int(Width::I64)
    {
        out += &format!("  const result = {call};\n");
        out += &throw(
            "result < -9007199254740991n || result > 9007199254740991n",
            "RangeError",
            &string(&format!("{name}: the result is not a safe integer")),
        );
        out += "  return Number(result);\n";
    } else if let Some(converted) = function
        .machine
        .is_none()
        .then(|| {
            let place = string(&format!("{name}: the result"));
            outer_value(program, &function.ret, &call, &place, 0)
        })
        .flatten()
    {
        out += &format!("  return {converted};\n");
    } else if unsafe_fields.is_empty() {
        out += &format!("  return {call};\n");
    } else {
        out += &format!("  const result = {call};\n");
        out += &throw(
            &unsafe_fields.join(" || "),
            "RangeError",
            &string(&format!(
                "{name}: the state has a field that is not a safe integer"
            )),
        );
        out += "  return result;\n";
    }
    out += "}\n";
    (out, text)
}
