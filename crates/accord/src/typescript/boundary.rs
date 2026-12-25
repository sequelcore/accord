//! The exported function: it checks what the proofs assume of its caller,
//! its parameters' types and ranges and each `requires`, and then calls the
//! body. Integers in a `requires` are mathematical, so they are `bigint`s.
//!
//! A machine's state is a `readonly` object of its fields. An event or
//! observer takes it first and checks it, its fields and then every
//! invariant and helper invariant, before it checks anything else.

use super::enumeration;
use super::expr::{Context, Scope, camel, string, suspends};
use super::inferred::Known;
use super::keyed::comparator;
use super::names::{body, bound, checked, declared, label, local, wrapper_name};
use super::runtime::DATABASE_TYPE;
use super::structured::{Structured, global, holds_i64, indent, outer};
use crate::syntax::{ClauseKind, Function, Machine, Program, Role, Type, Width};

pub(super) const TEXT_CHECK: &str = "function text$is(value: string): boolean {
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
        "text$slice(",
        "// The code points of `value` from `from` up to `to`, not included; with no
// `to`, the one at `from`.
function text$slice(value: string, from: bigint, to: bigint = from + 1n): string {
  return text$points(value).slice(Number(from), Number(to)).join(\"\");
}
",
    ),
    (
        "text$length(",
        "// The number of code points in `value`, not of UTF-16 units.
function text$length(value: string): bigint {
  return BigInt(text$points(value).length);
}
",
    ),
    // After the two that call it, so either brings it in.
    (
        "text$points(",
        "// The code points of the two texts read last, so a scan of one text, or
// of two side by side, finds them once, not at every step.
let text$read: [string, string[]][] = [];
// The code points of `value`.
function text$points(value: string): string[] {
  const found = text$read.findIndex(([text]) => text === value);
  const entry: [string, string[]] = found === -1 ? [value, Array.from(value)] : text$read[found]!;
  if (found !== 0) {
    text$read = [entry, ...text$read.filter((_, i) => i !== found)].slice(0, 2);
  }
  return entry[1];
}
",
    ),
    (
        "text$less(",
        "// Whether `a` comes before `b`, comparing code points, not UTF-16 units.
function text$less(a: string, b: string): boolean {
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
    /// What the value is called in a message, given its label.
    pub subject: &'a dyn Fn(&str) -> String,
    /// A message as a TypeScript literal.
    pub render: &'a dyn Fn(&str) -> String,
    /// A TypeScript string naming the value, given its label, or one of
    /// its elements, given also the variable that holds the element's index.
    pub place: &'a dyn Fn(&str, Option<&str>) -> String,
}

/// The checks of the value `variable` holds, of type `ty`, one `if` each,
/// which call it `label`; whether one is of a text; and the value as the
/// body takes it: an `i64` as a `bigint`, a record or variant checked and
/// copied.
pub(super) fn field_check(
    program: &Program,
    variable: &str,
    label: &str,
    ty: &Type,
    words: &Words,
) -> (String, bool, String) {
    value_check(program, (variable, label), ty, words, 0)
}

fn value_check(
    program: &Program,
    (variable, label): (&str, &str),
    ty: &Type,
    words: &Words,
    depth: usize,
) -> (String, bool, String) {
    let p = variable.to_string();
    let subject = (words.subject)(label);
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
        value = format!("check{name}$({}, {p})", (words.place)(label, None));
        return (out, text, value);
    }
    match ty {
        Type::Apply(..) | Type::Parameter(_) => {
            unreachable!("only concrete types reach TypeScript")
        }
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
        Type::Rat => value = format!("checkRat$({p})"),
        Type::Text => {
            text = true;
            out += &throw(
                &format!("typeof {p} !== \"string\""),
                "TypeError",
                &must("a Text"),
            );
            out += &throw(
                &format!("!text$is({p})"),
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
        // caller may also make, which is read through `next`; or a database,
        // Node's own, which is worked on through `prepare`.
        Type::Runtime(name) => {
            let method = if name == DATABASE_TYPE {
                "prepare"
            } else {
                "next"
            };
            out += &throw(
                &format!(
                    "typeof {p} !== \"object\" || {p} === null || typeof {p}.{method} !== \"function\""
                ),
                "TypeError",
                &must(&format!("a {name}")),
            );
        }
        Type::Map(key, entry_value) => {
            out += &throw(
                &format!("!Array.isArray({p})"),
                "TypeError",
                &must(&format!("a {}", ty.name())),
            );
            let index = format!("index{depth}$");
            let entry = format!("entry{depth}$");
            let place = (words.place)(label, Some(&index));
            let subject = inside(&place);
            let mut body = format!("  const {entry} = {p}[{index}] as unknown;\n");
            body += &throw(
                &format!("!Array.isArray({entry}) || {entry}.length !== 2"),
                "TypeError",
                &format!("`{subject} must be a key and its value`"),
            );
            let mut parts = Vec::new();
            for (at, (part, part_ty)) in [("key", &**key), ("value", &**entry_value)]
                .into_iter()
                .enumerate()
            {
                let variable = format!("{part}{depth}$");
                let written = if Structured::of(part_ty, program).is_some() {
                    "unknown".to_string()
                } else {
                    outer(part_ty, program)
                };
                body += &format!("  const {variable} = {entry}[{at}] as {written};\n");
                let own = format!("{subject}[{at}]");
                let part_words = Words {
                    subject: &|_| own.clone(),
                    render: &|message| format!("`{message}`"),
                    place: &|_, i| match i {
                        None => format!("`{own}`"),
                        Some(i) => format!("`{own}[${{{i}}}]`"),
                    },
                };
                let (checks, uses_text, converted) = value_check(
                    program,
                    (&variable, &variable),
                    part_ty,
                    &part_words,
                    depth + 1,
                );
                text |= uses_text;
                body += &checks;
                parts.push(converted);
            }
            body += &format!("  return [{}] as const;\n", parts.join(", "));
            value = format!(
                "keyed$checked({}, Array.from({{ length: {p}.length }}, (_, {index}) => {{\n{}  }}), (entry$) => entry$[0], {})",
                (words.place)(label, None),
                indent(&body),
                comparator(key, program)
            );
        }
        Type::List(element) | Type::Set(element) => {
            out += &throw(
                &format!("!Array.isArray({p})"),
                "TypeError",
                &must(&format!("a {}", ty.name())),
            );
            // Read each index once, including holes. A getter can return a
            // different value if the body reads the caller's array again.
            let index = format!("index{depth}$");
            let item = format!("item{depth}$");
            let place = (words.place)(label, Some(&index));
            let subject = inside(&place);
            let item_words = Words {
                subject: &|_| subject.clone(),
                render: &|message| format!("`{message}`"),
                place: &|_, i| match i {
                    None => place.clone(),
                    Some(i) => format!("`{subject}[${{{i}}}]`"),
                },
            };
            let (checks, uses_text, converted) =
                value_check(program, (&item, &item), element, &item_words, depth + 1);
            text = uses_text;
            let body = format!("  const {item} = {p}[{index}]!;\n{checks}  return {converted};\n");
            value = format!(
                "Array.from({{ length: {p}.length }}, (_, {index}) => {{\n{}  }})",
                indent(&body)
            );
            // A set's values must also come in the built-in order, each once.
            if let Type::Set(_) = ty {
                value = format!(
                    "keyed$checked({}, {value}, (item$) => item$, {})",
                    (words.place)(label, None),
                    comparator(element, program)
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
        Type::Int(Width::I64) => Some(format!("value$safe({place}, {value})")),
        Type::Enum(name) | Type::Record(name) if holds_i64(ty, program) => {
            Some(format!("outer{name}$({place}, {value})"))
        }
        Type::List(element) | Type::Set(element) => {
            let item = format!("item{depth}$");
            let at = format!("`{}[${{index{depth}$}}]`", inside(place));
            outer_value(program, element, &item, &at, depth + 1)
                .map(|converted| mapped(value, depth, &converted))
        }
        // Each entry copied, its key and its value each as the caller
        // takes it; the order of the keys stays.
        Type::Map(key, entry_value) => {
            if !holds_i64(ty, program) {
                return None;
            }
            let entry = format!("item{depth}$");
            let parts: Vec<String> = [&**key, &**entry_value]
                .into_iter()
                .enumerate()
                .map(|(at, part_ty)| {
                    let read = format!("{entry}[{at}]");
                    let place = format!("`{}[${{index{depth}$}}][{at}]`", inside(place));
                    outer_value(program, part_ty, &read, &place, depth + 1).unwrap_or(read)
                })
                .collect();
            Some(mapped(
                value,
                depth,
                &format!("[{}] as const", parts.join(", ")),
            ))
        }
        _ => None,
    }
}

/// The checks of a state's `fields`, one `if` each, and whether any is of a
/// text. Each field is in the variable [`local`] names.
fn state_checks(program: &Program, fields: &[(String, Type)], words: &Words) -> (String, bool) {
    let mut out = String::new();
    let mut text = false;
    for (field, ty) in fields {
        let variable = local(field);
        let (check, uses_text, value) = field_check(program, &variable, &camel(field), ty, words);
        if *ty == Type::Rat {
            out += &format!("  {variable} = {value};\n");
        }
        out += &check;
        text |= uses_text;
    }
    (out, text)
}

/// The fields as a comma-separated list, each with its variable.
fn field_names(machine: &Machine) -> String {
    let names: Vec<String> = machine.state.iter().map(|(n, _)| bound(n)).collect();
    names.join(", ")
}

/// The machine's state as a type: its fields, in order.
pub(super) fn state_type(machine: &Machine, program: &Program) -> String {
    let mut out = format!("export type {} = {{\n", machine.name);
    for (field, ty) in &machine.state {
        out += &format!("  readonly {}: {};\n", camel(field), outer(ty, program));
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
    let binding = if machine.state.iter().any(|(_, t)| *t == Type::Rat) {
        "let"
    } else {
        "const"
    };
    out += &format!("  {binding} {{ {} }} = state$;\n", field_names(machine));
    let (checks, text) = state_checks(
        program,
        &machine.state,
        &Words {
            subject: &|field| format!("state.{field}"),
            render: &template,
            place: &|field, _| template(&format!("state.{field}")),
        },
    );
    out += &checks;
    let mut known = Known::new();
    for helper in [false, true] {
        for invariant in machine.invariants.iter().filter(|c| c.helper == helper) {
            let spec = Scope {
                params: &machine.state,
                context: Context::Spec,
                functions: &[],
                program,
                renamed: &[],
                indices: &[],
                known: &known,
            };
            let check = format!("!({})", spec.bare(&invariant.expr, None));
            out += &throw(
                &check,
                "RangeError",
                &template(&format!("state breaks {}", invariant.text)),
            );
            known = spec.outcomes(&invariant.expr).0;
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
    let name = wrapper_name(&function.name);
    let (export, own_name, exported) = declared(&function.name);
    let role = function.machine.map(|m| m.role);
    let state = function.machine.map_or(0, |m| m.state);
    let reads_state = role.is_some_and(|r| r != Role::Init);
    let own = &function.params[state..];
    let ret = match (role, machine) {
        (Some(Role::Init | Role::Event), Some(machine)) => machine.name.clone(),
        _ => outer(&function.ret, program),
    };
    let mut params: Vec<String> = Vec::new();
    if let (true, Some(machine)) = (reads_state, machine) {
        params.push(format!("state$: {}", machine.name));
    }
    params.extend(
        own.iter()
            .map(|(n, t)| format!("{}: {}", local(n), outer(t, program))),
    );
    // A function that waits on the world gives its result as a `Promise`.
    let waits = suspends(function);
    let (keyword, ret) = if waits {
        (
            "async function",
            format!("{}<{ret}>", global("Promise", program)),
        )
    } else {
        ("function", ret)
    };
    let mut out = format!(
        "{export}{keyword} {own_name}({}): {ret} {{\n",
        params.join(", ")
    );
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
        let variable = local(param);
        let (check, uses_text, value) = field_check(program, &variable, &label(param), ty, &words);
        out += &check;
        text |= uses_text;
        if Structured::of(ty, program).is_some()
            || matches!(ty, Type::Rat | Type::List(_) | Type::Map(..) | Type::Set(_))
                && value != variable
        {
            out += &format!("  const {} = {value};\n", checked(param));
            values.push(checked(param));
            renamed.push(param.clone());
        } else {
            values.push(value);
        }
    }
    // Each check throws, so what comes after it knows that it held.
    let mut known = Known::new();
    for clause in function
        .clauses
        .iter()
        .filter(|c| c.kind == ClauseKind::Requires)
    {
        let spec = Scope {
            params: &function.params,
            context: Context::Spec,
            functions: &[],
            program,
            renamed: &renamed,
            indices: &[],
            known: &known,
        };
        let check = format!("!({})", spec.bare(&clause.expr, None));
        out += &throw(
            &check,
            "RangeError",
            &string(&format!("{name}: {}", clause.text)),
        );
        known = spec.outcomes(&clause.expr).0;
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
            Type::Int(Width::I64) => format!("BigInt({})", local(n)),
            _ => local(n),
        })
        .collect();
    args.extend(values);
    let call = format!("{}({})", body(&function.name), args.join(", "));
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
    (out + &exported, text)
}
