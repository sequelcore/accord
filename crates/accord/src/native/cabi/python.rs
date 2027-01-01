//! A library's Python binding: a module of `ctypes` alone.
//!
//! `ctypes` wraps an integer that doesn't fit an `int64_t`, which the library
//! can't see, so the binding refuses it, with the library's status for it. So
//! is a value of a type that isn't Python's own: a subclass can lie about its
//! number, its length or what it holds. Each container is read once, into a
//! copy no other thread can change.
//!
//! A name of the module's own starts with `_` or ends in `_t`, or is a
//! constant, so no parameter hides one: a parameter starts with a lower-case
//! letter, and the header refuses one called as a type.

use std::fmt::Write;

use super::header::{constants, crossing, enums, filled, number, read};
use super::{Exported, Kind, STATUSES, Shape, distinct, states};

/// What every binding starts with, after its constants.
const CHECKS: &str = "

class _Refused(Exception):
    def __init__(self, status):
        self.status = status


def _number(value):
    # The type first: a subclass can answer the comparison as it likes.
    if (type(value) is int or type(value) is bool) and -(2**63) <= value < 2**63:
        return value
    raise _Refused(STATUS_RANGE)


def _utf8(value):
    # `None` goes on, for the library to refuse as a null pointer, and a lone
    # surrogate is encoded as it is, for the library to refuse too.
    if type(value) is str:
        value = value.encode(\"utf-8\", \"surrogatepass\")
    elif value is not None and type(value) is not bytes:
        raise _Refused(STATUS_ENCODING)
    return value, len(value or b\"\")


def _items(value):
    if type(value) is not list:
        raise _Refused(STATUS_TYPE)
    return tuple(value)


def _fields(value, count):
    if type(value) is not tuple or len(value) != count:
        raise _Refused(STATUS_TYPE)
    return value


def _take(text):
    return _ctypes.string_at(text.data, text.length).decode(\"utf-8\")

";

/// What a binding with machines adds to [`CHECKS`]. A state is released when
/// Python is done with the object that holds it: nothing shares its number, so
/// one the host has released already is only refused again.
const STATE: &str = "
class _State:
    def __init__(self, given, release):
        self.pointer = _ctypes.pointer(given)
        self.release = release

    def __del__(self):
        self.release(self.pointer)


def _held(value, kind):
    if type(value) is not _State or value.pointer._type_ is not kind:
        raise _Refused(STATUS_TYPE)
    return value.pointer

";

/// The `ctypes` type of what comes in for a `shape`, or of what goes out.
fn c_type(shape: &Shape, comes_in: bool) -> String {
    match (shape.number(), comes_in) {
        (true, true) => "_ctypes.c_int64".to_string(),
        (true, false) => format!("_ctypes.c_{}", number(&shape.kind).trim_end_matches("_t")),
        (false, true) if !shape.is_state() => format!("{}_in_t", shape.key),
        (false, _) => format!("{}_t", shape.key),
    }
}

/// The class of the struct a host fills for a `shape`, or reads.
fn structure(shape: &Shape, comes_in: bool) -> String {
    let mut out = String::new();
    let mut class = |name: &str, fields: Vec<(String, String)>| {
        let _ = writeln!(out, "\nclass {name}(_ctypes.Structure):\n    _fields_ = [");
        for (field, ty) in fields {
            let _ = writeln!(out, "        (\"{field}\", {ty}),");
        }
        out.push_str("    ]\n\n");
    };
    let length = ("length".to_string(), "_ctypes.c_size_t".to_string());
    let held = |fields: &[(&str, Shape)]| {
        fields
            .iter()
            .map(|(field, part)| (field.to_string(), c_type(part, comes_in)))
            .collect::<Vec<_>>()
    };
    let name = c_type(shape, comes_in);
    match &shape.kind {
        Kind::Text => {
            let data = if comes_in { "c_char_p" } else { "c_void_p" };
            class(
                &name,
                vec![("data".to_string(), format!("_ctypes.{data}")), length],
            );
        }
        Kind::List(element) => {
            let data = format!("_ctypes.POINTER({})", c_type(element, comes_in));
            class(&name, vec![("data".to_string(), data), length]);
        }
        Kind::Record(fields) => class(&name, held(fields)),
        Kind::Variant(_, variants) => {
            let tag = if comes_in { "c_int64" } else { "c_int32" };
            let mut members = vec![("tag".to_string(), format!("_ctypes.{tag}"))];
            for variant in variants.iter().filter(|v| !v.fields.is_empty()) {
                let inner = format!("_{}__{name}", variant.member);
                class(&inner, held(&variant.fields));
                members.push((variant.member.clone(), inner));
            }
            class(&name, members);
        }
        Kind::State { .. } => {
            class(
                &name,
                vec![("id".to_string(), "_ctypes.c_uint64".to_string())],
            );
        }
        _ => unreachable!("a number has no struct"),
    }
    out
}

/// The expression that makes what comes in within a struct from `value`.
fn filled_from(shape: &Shape, value: &str) -> String {
    match shape.kind {
        _ if shape.number() => format!("_number({value})"),
        _ => format!("_to_{}({value}, keep)", shape.key),
    }
}

/// The function that makes the struct a host fills from a Python value. What
/// the struct points to is put in `keep`, which outlives the call.
fn to(shape: &Shape) -> String {
    let key = &shape.key;
    let mut out = format!("\ndef _to_{key}(value, keep):\n");
    let parts = |fields: &[(&str, Shape)], from: usize| {
        fields
            .iter()
            .enumerate()
            .map(|(at, (_, part))| filled_from(part, &format!("value[{}]", at + from)))
            .collect::<Vec<_>>()
    };
    match &shape.kind {
        Kind::Text => out.push_str(
            "    data, length = _utf8(value)
    keep.append(data)
    return text_in_t(data, length)
",
        ),
        Kind::List(_) => {
            let _ = writeln!(out, "    return {key}_in_t(*_row_{key}(value, keep))");
        }
        Kind::Record(fields) => {
            let _ = writeln!(out, "    value = _fields(value, {})", fields.len());
            let _ = writeln!(out, "    return {key}_in_t(");
            for part in parts(fields, 0) {
                let _ = writeln!(out, "        {part},");
            }
            out.push_str("    )\n");
        }
        Kind::Variant(_, variants) => {
            let _ = write!(
                out,
                "    if type(value) is not tuple or not value:
        raise _Refused(STATUS_TYPE)
    given = {key}_in_t()
    given.tag = _number(value[0])
"
            );
            for (at, variant) in variants.iter().enumerate() {
                let _ = write!(
                    out,
                    "    if given.tag == {at}:
        _fields(value, {})
",
                    variant.fields.len() + 1
                );
                for ((field, _), part) in variant.fields.iter().zip(parts(&variant.fields, 1)) {
                    let _ = writeln!(out, "        given.{}.{field} = {part}", variant.member);
                }
            }
            out.push_str("    return given\n");
        }
        _ => unreachable!("a number has no struct"),
    }
    out.push('\n');
    out
}

/// The function that makes the array a host gives for a list, and its length.
fn row(shape: &Shape, element: &Shape) -> String {
    format!(
        "
def _row_{}(value, keep):
    value = _items(value)
    row = ({} * max(len(value), 1))()
    keep.append(row)
    for at, item in enumerate(value):
        row[at] = {}
    return row, len(value)

",
        shape.key,
        c_type(element, true),
        filled_from(element, "item")
    )
}

/// The expression that reads what went out within a struct as a Python value.
fn read_from(shape: &Shape, value: &str) -> String {
    match shape.kind {
        Kind::Bool => format!("bool({value})"),
        Kind::Text => format!("_take({value})"),
        _ if shape.number() => value.to_string(),
        _ => format!("_from_{}({value})", shape.key),
    }
}

/// The function that copies what the library gave as a Python value.
fn from(shape: &Shape) -> String {
    let mut out = format!("\ndef _from_{}(value):\n", shape.key);
    match &shape.kind {
        Kind::List(element) => {
            let _ = writeln!(
                out,
                "    return [{} for at in range(value.length)]",
                read_from(element, "value.data[at]")
            );
        }
        Kind::Record(fields) => {
            out.push_str("    return (\n");
            for (field, part) in fields {
                let _ = writeln!(
                    out,
                    "        {},",
                    read_from(part, &format!("value.{field}"))
                );
            }
            out.push_str("    )\n");
        }
        Kind::Variant(_, variants) => {
            for (at, variant) in variants.iter().enumerate() {
                if variant.fields.is_empty() {
                    continue;
                }
                let _ = write!(
                    out,
                    "    if value.tag == {at}:
        return (
            value.tag,
"
                );
                for (field, part) in &variant.fields {
                    let at = format!("value.{}.{field}", variant.member);
                    let _ = writeln!(out, "            {},", read_from(part, &at));
                }
                out.push_str("        )\n");
            }
            out.push_str("    return (value.tag,)\n");
        }
        _ => unreachable!("a number and a text need no function"),
    }
    out.push('\n');
    out
}

/// What a value of `shape` is in Python, for a method's documentation.
fn words(shape: &Shape) -> String {
    let fields = |fields: &[(&str, Shape)]| {
        fields
            .iter()
            .map(|(field, part)| format!("{field}: {}", words(part)))
            .collect::<Vec<_>>()
    };
    match &shape.kind {
        Kind::Bool => "bool".to_string(),
        Kind::Int(width) => width.name().to_string(),
        Kind::Enum(e) => e.name.clone(),
        Kind::Text => "str".to_string(),
        Kind::List(element) => format!("[{}]", words(element)),
        Kind::Record(parts) => format!("({},)", fields(parts).join(", ")),
        Kind::Variant(e, variants) => constants(shape, e)
            .into_iter()
            .zip(variants)
            .map(|(constant, variant)| {
                let mut members = vec![constant];
                members.extend(fields(&variant.fields));
                format!("({},)", members.join(", "))
            })
            .collect::<Vec<_>>()
            .join(" or "),
        Kind::State { .. } => format!("a state of {}", shape.name),
    }
}

/// The binding.
pub(super) fn python(name: &str, exports: &[Exported]) -> String {
    let states = states(exports);
    let mut out = "\"\"\"Written by Accord. Experimental: this interface can change.

Each method of `Library` gives a status and a result, `None` unless the status
is `STATUS_OK`. A record is a tuple of its fields, in order. An enum is its
variant's constant, and one with fields a tuple of that constant and the
variant's fields. A list is a list. Texts and lists are copied, and the
library's own are freed. An argument must be of Python's own types: a value of
a subclass is refused.
"
    .to_string();
    if !states.is_empty() {
        out.push_str(
            "
A machine's state is an object to give back to the methods of its machine. An
event gives a new one and leaves the one it is given. A state is released with
its object, or before that by its machine's `release`.
",
        );
    }
    out.push_str("\"\"\"\n\nimport ctypes as _ctypes\n\n");
    for (status, number, _) in STATUSES {
        let _ = writeln!(out, "STATUS_{status} = {number}");
    }
    for (shape, e) in enums(&crossing(exports)) {
        for (at, constant) in constants(shape, e).into_iter().enumerate() {
            let _ = writeln!(out, "{constant} = {at}");
        }
    }
    out.push_str(CHECKS);
    if !states.is_empty() {
        out.push_str(STATE);
    }
    for shape in &states {
        out.push_str(&structure(shape, false));
    }
    for (comes_in, shapes) in [(true, filled(exports)), (false, read(exports))] {
        for shape in shapes {
            out.push_str(&structure(shape, comes_in));
        }
    }
    let given = distinct(exports.iter().flat_map(|e| e.params.iter().map(|(_, s)| s)));
    let structs = filled(exports);
    for shape in given {
        if let Kind::List(element) = &shape.kind {
            out.push_str(&row(shape, element));
        }
        if structs.iter().any(|s| s.key == shape.key) {
            out.push_str(&to(shape));
        }
    }
    for shape in read(exports) {
        if !matches!(shape.kind, Kind::Text) {
            out.push_str(&from(shape));
        }
    }
    let _ = write!(
        out,
        "
class Library:
    def __init__(self, path):
        dll = _ctypes.CDLL(path)
        self._free = dll.{name}_free
        self._free.argtypes = [_ctypes.c_void_p]
        self.live = dll.{name}_live
        self.live.argtypes = []
        self.live.restype = _ctypes.c_int64
"
    );
    for export in exports {
        let function = &export.name;
        let mut types: Vec<String> = Vec::new();
        for (_, shape) in &export.params {
            types.push(match &shape.kind {
                Kind::Text => "_ctypes.c_char_p, _ctypes.c_size_t".to_string(),
                Kind::List(element) => format!(
                    "_ctypes.POINTER({}), _ctypes.c_size_t",
                    c_type(element, true)
                ),
                Kind::Record(_) | Kind::Variant(..) | Kind::State { .. } => {
                    format!("_ctypes.POINTER({})", c_type(shape, true))
                }
                _ => c_type(shape, true),
            });
        }
        types.push(format!(
            "_ctypes.POINTER({})",
            c_type(&export.result, false)
        ));
        let _ = write!(
            out,
            "        self._{function} = dll.{name}_{function}
        self._{function}.argtypes = [{}]
",
            types.join(", ")
        );
    }
    for shape in &states {
        let key = &shape.key;
        let _ = write!(
            out,
            "        self._{key}_release = dll.{name}_{key}_release
        self._{key}_release.argtypes = [_ctypes.POINTER({})]
",
            c_type(shape, true)
        );
    }
    for export in exports {
        out.push_str(&method(export));
    }
    for shape in states {
        out.push_str(&release(shape));
    }
    out
}

/// The method that releases a state before Python is done with its object.
fn release(shape: &Shape) -> String {
    format!(
        "
    def {key}_release(self, state):
        # (state: {}) -> None
        try:
            _given = _held(state, {})
        except _Refused as _refused:
            return _refused.status, None
        return self._{key}_release(_given), None
",
        words(shape),
        c_type(shape, true),
        key = shape.key,
    )
}

/// The method that calls an export.
fn method(export: &Exported) -> String {
    let function = &export.name;
    let params: String = export
        .params
        .iter()
        .map(|(n, _)| format!(", {n}"))
        .collect();
    let told: Vec<String> = export
        .params
        .iter()
        .map(|(param, shape)| format!("{param}: {}", words(shape)))
        .collect();
    let mut out = format!(
        "
    def {function}(self{params}):
        # ({}) -> {}
        _keep = []
        try:
            _args = (
",
        told.join(", "),
        words(&export.result)
    );
    for (param, shape) in &export.params {
        let arg = match shape.kind {
            Kind::Text => format!("*_utf8({param})"),
            Kind::List(_) => format!("*_row_{}({param}, _keep)", shape.key),
            Kind::Record(_) | Kind::Variant(..) => {
                format!("_ctypes.byref(_to_{}({param}, _keep))", shape.key)
            }
            Kind::State { .. } => format!("_held({param}, {})", c_type(shape, true)),
            _ => format!("_number({param})"),
        };
        let _ = writeln!(out, "                {arg},");
    }
    let _ = write!(
        out,
        "            )
        except _Refused as _refused:
            return _refused.status, None
        _out = {}()
        _status = self._{function}(*_args, _ctypes.byref(_out))
        if _status:
            return _status, None
",
        c_type(&export.result, false)
    );
    let shape = &export.result;
    let owned = shape.owned("_out");
    let value = match shape.kind {
        Kind::State { .. } => format!("_State(_out, self._{}_release)", shape.key),
        _ if shape.number() => read_from(shape, "_out.value"),
        _ => read_from(shape, "_out"),
    };
    if owned.is_empty() {
        let _ = writeln!(out, "        return STATUS_OK, {value}");
    } else {
        let _ = write!(
            out,
            "        try:
            return STATUS_OK, {value}
        finally:
"
        );
        for data in owned {
            let _ = writeln!(out, "            self._free({data})");
        }
    }
    out
}
