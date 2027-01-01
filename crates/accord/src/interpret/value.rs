//! Values, and reading a solver's value for a parameter.

use std::cmp::Ordering;
use std::sync::Arc;

use crate::syntax::{Ordered, Program, Type, literal, quoted};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Value {
    Bool(bool),
    Rat(crate::rat::Rat),
    Int(i128),
    Text(String),
    /// Shared, so reading or passing a list never copies it.
    List(Arc<Vec<Value>>),
    /// A map's entries, each key once, in the built-in order of the keys.
    Map(Arc<Vec<(Value, Value)>>),
    /// A set's values, each once, in the built-in order.
    Set(Arc<Vec<Value>>),
    /// An enum's variant: the enum, the variant, and its fields, each with
    /// its name, in their declared order.
    Variant(String, String, Vec<(String, Value)>),
    /// A record: its name, and its fields, each with its name, in their
    /// declared order.
    Record(String, Vec<(String, Value)>),
    /// A value of a runtime type, which only the runtime makes: the type,
    /// and which value it is, as the runtime or a solver names it.
    Runtime(String, String),
}

/// Fields as Accord writes them: `name: value`, separated by commas.
fn labelled(fields: &[(String, Value)]) -> String {
    fields
        .iter()
        .map(|(name, value)| format!("{name}: {}", value.source()))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Value {
    /// A list of `items`.
    pub fn list(items: Vec<Value>) -> Value {
        Value::List(Arc::new(items))
    }

    /// The value as Accord source.
    pub fn source(&self) -> String {
        match self {
            Value::Bool(b) => b.to_string(),
            Value::Rat(x) => {
                let (n, d) = x.parts();
                format!("{n}/{d}")
            }
            Value::Int(n) => n.to_string(),
            Value::Text(t) => quoted(t),
            Value::List(items) => format!(
                "[{}]",
                items
                    .iter()
                    .map(Value::source)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Value::Map(entries) => entries.iter().fold("Map.empty".to_string(), |map, (k, v)| {
                format!("insert({map}, {}, {})", k.source(), v.source())
            }),
            Value::Set(values) => values.iter().fold("Set.empty".to_string(), |set, v| {
                format!("insert({set}, {})", v.source())
            }),
            Value::Variant(owner, name, fields) if fields.is_empty() => format!("{owner}.{name}"),
            Value::Variant(owner, name, fields) => format!("{owner}.{name}({})", labelled(fields)),
            Value::Record(name, fields) => format!("{name} {{ {} }}", labelled(fields)),
            Value::Runtime(_, which) => which.clone(),
        }
    }
}

/// Where `a` comes against `b` in the built-in order, both of the type
/// `ordered` names. UTF-8 orders strings by their code points, so Rust's
/// order on `str` is the order of code points.
pub(crate) fn order(a: &Value, b: &Value, ordered: &Ordered) -> Ordering {
    let fields = |x: &[(String, Value)], y: &[(String, Value)]| {
        x.iter()
            .zip(y)
            .map(|((_, x), (_, y))| order(x, y, ordered))
            .find(|o| o.is_ne())
            .unwrap_or(Ordering::Equal)
    };
    match (a, b) {
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Rat(x), Value::Rat(y)) => x.cmp(y),
        (Value::Int(x), Value::Int(y)) => x.cmp(y),
        (Value::Text(x), Value::Text(y)) => x.cmp(y),
        (Value::Record(_, x), Value::Record(_, y)) => fields(x, y),
        (Value::Variant(owner, v, x), Value::Variant(_, w, y)) => {
            let rank = |variant: &String| {
                ordered
                    .ranks
                    .iter()
                    .find(|(e, _)| e == owner)
                    .and_then(|(_, variants)| variants.iter().position(|n| n == variant))
            };
            rank(v).cmp(&rank(w)).then_with(|| fields(x, y))
        }
        _ => unreachable!("`check` orders only booleans, integers, texts, enums and records"),
    }
}

/// `collection` with `value` added under `key` for a map, or `key` added for
/// a set, in the built-in order of its keys. A key already there keeps its
/// place, and in a map takes the new value.
pub(crate) fn insert(
    collection: &Value,
    key: Value,
    value: Option<Value>,
    ordered: &Ordered,
) -> Value {
    let find = |keys: &mut dyn Iterator<Item = &Value>| {
        let mut at = 0;
        for k in keys {
            match order(k, &key, ordered) {
                Ordering::Less => at += 1,
                Ordering::Equal => return Ok(at),
                Ordering::Greater => break,
            }
        }
        Err(at)
    };
    match (collection, value) {
        (Value::Map(entries), Some(value)) => {
            let mut entries = (**entries).clone();
            match find(&mut entries.iter().map(|(k, _)| k)) {
                Ok(at) => entries[at].1 = value,
                Err(at) => entries.insert(at, (key, value)),
            }
            Value::Map(Arc::new(entries))
        }
        (Value::Set(values), None) => {
            let mut values = (**values).clone();
            if let Err(at) = find(&mut values.iter()) {
                values.insert(at, key);
            }
            Value::Set(Arc::new(values))
        }
        _ => unreachable!("`check` inserts a key and a value into a map, a value into a set"),
    }
}

/// Reads one value as [`Value::source`] writes it, from `text` at `at`.
struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl Reader<'_> {
    fn rest(&self) -> &str {
        &self.text[self.at..]
    }

    fn skip_space(&mut self) {
        let rest = self.rest();
        self.at += rest.len() - rest.trim_start().len();
    }

    fn eat(&mut self, symbol: &str) -> bool {
        self.skip_space();
        if self.rest().starts_with(symbol) {
            self.at += symbol.len();
            true
        } else {
            false
        }
    }

    fn word(&mut self) -> Option<String> {
        self.skip_space();
        let rest = self.rest();
        let len = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(rest.len());
        let word = rest[..len].to_string();
        self.at += len;
        (len > 0).then_some(word)
    }

    /// Keep the type argument of `Fed`, including nested type applications.
    fn type_argument(&mut self) -> Option<&str> {
        let start = self.at;
        let mut depth = 0;
        for (index, byte) in self.rest().bytes().enumerate() {
            match byte {
                b'<' => depth += 1,
                b'>' => {
                    depth -= 1;
                    if depth == 0 {
                        self.at += index + 1;
                        return Some(&self.text[start..self.at]);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// `name: value, ...` up to `close`.
    fn fields(&mut self, close: &str) -> Option<Vec<(String, Value)>> {
        let mut fields = Vec::new();
        while !self.eat(close) {
            if !fields.is_empty() && !self.eat(",") {
                return None;
            }
            let name = self.word()?;
            if !self.eat(":") {
                return None;
            }
            fields.push((name, self.value()?));
        }
        Some(fields)
    }

    fn value(&mut self) -> Option<Value> {
        self.skip_space();
        if self.eat("\"") {
            let (text, used) = literal(self.rest()).ok()?;
            self.at += used;
            return Some(Value::Text(text));
        }
        if self.eat("[") {
            let mut items = Vec::new();
            while !self.eat("]") {
                if !items.is_empty() && !self.eat(",") {
                    return None;
                }
                items.push(self.value()?);
            }
            return Some(Value::list(items));
        }
        let word = self.word()?;
        match word.as_str() {
            "true" => return Some(Value::Bool(true)),
            "false" => return Some(Value::Bool(false)),
            // What `Value::source` writes holds its entries in order, so
            // each is added after the last.
            "insert" if self.eat("(") => {
                let collection = self.value()?;
                self.eat(",").then_some(())?;
                let first = self.value()?;
                let value = if self.eat(",") {
                    Some(self.value()?)
                } else {
                    None
                };
                self.eat(")").then_some(())?;
                return match (collection, value) {
                    (Value::Map(entries), Some(value)) => {
                        let mut entries = (*entries).clone();
                        entries.push((first, value));
                        Some(Value::Map(Arc::new(entries)))
                    }
                    (Value::Set(values), None) => {
                        let mut values = (*values).clone();
                        values.push(first);
                        Some(Value::Set(Arc::new(values)))
                    }
                    _ => None,
                };
            }
            "Map" | "Set" if self.rest().starts_with(".empty") => {
                self.at += ".empty".len();
                return Some(if word == "Map" {
                    Value::Map(Arc::new(Vec::new()))
                } else {
                    Value::Set(Arc::new(Vec::new()))
                });
            }
            _ => {}
        }
        if word.starts_with(|c: char| c.is_ascii_digit() || c == '-')
            && self.rest().starts_with(['.', '/'])
        {
            let separator = self.rest().chars().next()?;
            self.at += 1;
            let digits = self.word()?;
            return crate::rat::Rat::parse(&format!("{word}{separator}{digits}")).map(Value::Rat);
        }
        if let Ok(n) = word.parse() {
            return Some(Value::Int(n));
        }
        // An imported type's name starts with its package's, and a `fold`'s
        // holds what it folds into: `geo.Point`, `Fed<geo.Tally>`.
        let mut name = word;
        if name == "Fed" && self.rest().starts_with('<') {
            name.push_str(self.type_argument()?);
        }
        let mut last_dot = None;
        while self.eat(".") {
            last_dot = Some(name.len());
            name.push('.');
            name.push_str(&self.word()?);
        }
        if self.eat("{") {
            return Some(Value::Record(name, self.fields("}")?));
        }
        let (owner, variant) = name.split_at(last_dot?);
        let fields = if self.eat("(") {
            self.fields(")")?
        } else {
            Vec::new()
        };
        Some(Value::Variant(
            owner.to_string(),
            variant[1..].to_string(),
            fields,
        ))
    }
}

/// Whether `value` has the shape of `ty`: its own kind, a list's elements
/// each, and an enum's or record's name.
fn shaped(value: &Value, ty: &Type) -> bool {
    match (value, ty) {
        (Value::Bool(_), Type::Bool)
        | (Value::Rat(_), Type::Rat)
        | (Value::Int(_), Type::Int(_))
        | (Value::Text(_), Type::Text) => true,
        (Value::List(items), Type::List(element)) | (Value::Set(items), Type::Set(element)) => {
            items.iter().all(|i| shaped(i, element))
        }
        (Value::Map(entries), Type::Map(key, value)) => entries
            .iter()
            .all(|(k, v)| shaped(k, key) && shaped(v, value)),
        (Value::List(items), Type::Bytes) => items
            .iter()
            .all(|i| matches!(i, Value::Int(n) if (0..=255).contains(n))),
        (Value::Variant(owner, ..), Type::Enum(name))
        | (Value::Record(owner, _), Type::Record(name))
        | (Value::Runtime(owner, _), Type::Runtime(name)) => owner == name,
        _ => false,
    }
}

impl Value {
    /// Whether a running program can hold this value, one [`shaped`] as
    /// `ty`: each integer in it is within its width, however deep. What
    /// `obligation::fits` asserts of a term, asked of a value.
    pub fn fits(&self, ty: &Type, program: &Program) -> bool {
        let each = |values: &[(String, Value)], types: &[(String, Type)]| {
            values.len() == types.len()
                && values
                    .iter()
                    .zip(types)
                    .all(|((name, value), (field, ty))| name == field && value.fits(ty, program))
        };
        match (self, ty) {
            (Value::Int(n), Type::Int(width)) => (width.min()..=width.max()).contains(n),
            (Value::List(items), Type::List(element)) | (Value::Set(items), Type::Set(element)) => {
                items.iter().all(|item| item.fits(element, program))
            }
            (Value::Map(entries), Type::Map(key, value)) => entries
                .iter()
                .all(|(k, v)| k.fits(key, program) && v.fits(value, program)),
            (Value::Record(owner, fields), Type::Record(_)) => program
                .records
                .iter()
                .find(|r| r.name == *owner)
                .is_some_and(|r| each(fields, &r.fields)),
            (Value::Variant(owner, variant, fields), Type::Enum(_)) => program
                .enums
                .iter()
                .find(|e| e.name == *owner)
                .is_some_and(|e| {
                    e.variants.contains(variant) && each(fields, e.fields_of(variant))
                }),
            _ => shaped(self, ty),
        }
    }
}

/// Reads a solver's value for a parameter of type `ty`, written as
/// [`Value::source`] writes it.
pub(crate) fn read(value: &str, ty: &Type) -> Option<Value> {
    if *ty == Type::Rat {
        return crate::rat::Rat::parse(value).map(Value::Rat);
    }
    // A runtime type's value is whatever the solver calls it.
    if let Type::Runtime(name) = ty {
        let which = value.trim();
        return (!which.is_empty() && !which.contains(char::is_whitespace))
            .then(|| Value::Runtime(name.clone(), which.to_string()));
    }
    let mut reader = Reader { text: value, at: 0 };
    let read = reader.value()?;
    reader.skip_space();
    (reader.rest().is_empty() && shaped(&read, ty)).then_some(read)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dot_inside_a_fold_type_does_not_begin_a_variant() {
        let ty = Type::Enum("Fed<List<geo.Point>>".into());
        let source = "Fed<List<geo.Point>>.Ended(state: [geo.Point { x: 3 }])";
        assert_eq!(read(source, &ty).unwrap().source(), source);
        for broken in [
            "Fed<List<geo.Point>.Ended(state: [])",
            "Fed<List<geo.Point>>",
            "Fed<List<geo.Point>>..Ended",
            "Fed<List<geo.Other>>.Ended(state: [])",
            "Fed<List<geo.Point>>.Ended(state: []) trailing",
        ] {
            assert!(read(broken, &ty).is_none(), "{broken}");
        }
    }
}
