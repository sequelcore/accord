//! Maps and sets as TypeScript. A map is a `readonly` array of its entries,
//! each a `readonly` pair of a key and its value, and a set a `readonly`
//! array of its values, both in the built-in order of the keys with no key
//! twice ([`super::structured::outer`]). The order is Accord's, written as
//! the comparison [`comparator`] gives, so a map keyed by records or variants
//! needs no JavaScript `Map`, whose keys compare by reference. Two equal maps
//! or sets are equal arrays, which `value$equal` compares by contents.
//!
//! An `insert` makes a new array and leaves its argument as it was. A
//! lookup searches by halves. `m[k]` needs no check of its own: that `k` is
//! in `m` is an obligation the proofs discharged.

use super::expr::{Context, Scope};
use super::structured::{inner, less};
use crate::syntax::{Expr, Keyed, Ordered, Program, Type, Width};

impl Scope<'_> {
    /// An operation on a map or a set, `operands` as [`Keyed`] lists them.
    pub(super) fn keyed(&self, op: Keyed, operands: &[Expr], ordered: &Ordered) -> String {
        let (key, value) = match &ordered.ty {
            Type::Map(key, value) => (&**key, Some(&**value)),
            Type::Set(element) => (&**element, None),
            _ => unreachable!("`check` writes an `Expr::Keyed` only for a map or a set"),
        };
        let kind = if value.is_some() { "map" } else { "set" };
        // A map holds what the body would: an `i64` as a `bigint`, a
        // narrower integer as a `number`, even in a `requires`, where an
        // integer read from a map is a `bigint` again.
        let narrow = |ty: &Type| matches!(ty, Type::Int(Width::U8 | Width::I32));
        let stored = |at: usize, ty: &Type| match ty {
            Type::Int(width) => self.held(&operands[at], *width),
            _ => self.bare(&operands[at], None),
        };
        let collection = || self.bare(&operands[0], None);
        let less = comparator(key, self.program);
        match op {
            Keyed::Empty => format!("([] as {})", self.written(&ordered.ty)),
            Keyed::Insert => match value {
                Some(value) => format!(
                    "map$insert({}, {}, {}, {less})",
                    collection(),
                    stored(1, key),
                    stored(2, value)
                ),
                None => format!("set$insert({}, {}, {less})", collection(), stored(1, key)),
            },
            // The key is evaluated first, as it is written first.
            Keyed::Has => format!("{kind}$has({}, {}, {less})", stored(1, key), collection()),
            Keyed::Get => {
                let get = format!("map$get({}, {}, {less})", collection(), stored(1, key));
                match value {
                    Some(value) if self.context == Context::Spec && narrow(value) => {
                        format!("BigInt({get})")
                    }
                    _ => get,
                }
            }
            Keyed::Keys => {
                let keys = match value {
                    Some(_) => format!(
                        "{}.map((entry$) => entry$[0])",
                        self.wrapped(&operands[0], None)
                    ),
                    // A set's array is already its values in order, and no
                    // one changes it.
                    None => collection(),
                };
                // A list of `u8`s is `Bytes`; in a specification a key may
                // be past a byte.
                match key {
                    Type::Int(Width::U8) if self.context == Context::Spec => {
                        format!("bytes$held({keys})")
                    }
                    Type::Int(Width::U8) => format!("new Uint8Array({keys})"),
                    _ => keys,
                }
            }
            Keyed::Size => self.length(&operands[0]),
        }
    }

    /// `ty` as the body writes it.
    fn written(&self, ty: &Type) -> String {
        inner(ty, self.program)
    }

    /// The type of what an operation on a map or a set gives.
    pub(super) fn keyed_type(op: Keyed, ordered: &Ordered) -> Option<Type> {
        let (key, value) = match &ordered.ty {
            Type::Map(key, value) => (&**key, Some(&**value)),
            Type::Set(element) => (&**element, None),
            _ => return None,
        };
        match op {
            Keyed::Empty | Keyed::Insert => Some(ordered.ty.clone()),
            Keyed::Get => value.cloned(),
            Keyed::Has => Some(Type::Bool),
            Keyed::Keys if *key == Type::Int(Width::U8) => Some(Type::Bytes),
            Keyed::Keys => Some(Type::List(Box::new(key.clone()))),
            Keyed::Size => Some(Type::Int(Width::I64)),
        }
    }
}

/// Accord's order on keys of `key`, as the body writes them: an arrow
/// function that gives whether its first argument comes before its second.
pub(super) fn comparator(key: &Type, program: &Program) -> String {
    let written = inner(key, program);
    format!(
        "(x$: {written}, y$: {written}): boolean => {}",
        less(key, "x$", "y$")
    )
}

/// The helpers maps and sets need, each with the call that shows a module
/// uses it. A helper comes before the helpers it calls, so a module that
/// brings in one brings in those too.
pub(super) const HELPERS: [(&str, &str); 8] = [
    ("list$group(", "// Evaluate each key once and preserve input order within equal keys.
function list$group<T, K>(items: readonly T[], key: (item: T) => K, less: (a: K, b: K) => boolean): readonly (readonly [K, readonly T[]])[] {
  const keyed = items.map((item) => ({ item, key: key(item) }));
  keyed.sort((a, b) => less(a.key, b.key) ? -1 : less(b.key, a.key) ? 1 : 0);
  const groups: [K, T[]][] = [];
  for (const entry of keyed) {
    const last = groups[groups.length - 1];
    if (last === undefined || less(last[0], entry.key)) {
      groups.push([entry.key, [entry.item]]);
    } else {
      last[1].push(entry.item);
    }
  }
  return groups;
}
"),
    (
        "map$insert(",
        "// A new map: `map` with `value` at `key`, in place of any value there.
function map$insert<K, V>(map: readonly (readonly [K, V])[], key: K, value: V, less$: (a: K, b: K) => boolean): readonly (readonly [K, V])[] {
  const at = keyed$place(map, (entry) => entry[0], key, less$);
  const after = at < map.length && !less$(key, map[at]![0]) ? at + 1 : at;
  return [...map.slice(0, at), [key, value], ...map.slice(after)];
}
",
    ),
    (
        "map$get(",
        "// The value at `key`, which the proofs show is in `map`.
function map$get<K, V>(map: readonly (readonly [K, V])[], key: K, less$: (a: K, b: K) => boolean): V {
  return map[keyed$place(map, (entry) => entry[0], key, less$)]![1];
}
",
    ),
    (
        "map$has(",
        "// Whether `key` is in `map`.
function map$has<K, V>(key: K, map: readonly (readonly [K, V])[], less$: (a: K, b: K) => boolean): boolean {
  const at = keyed$place(map, (entry) => entry[0], key, less$);
  return at < map.length && !less$(key, map[at]![0]);
}
",
    ),
    (
        "set$insert(",
        "// A new set: `set` with `value`, or `set` itself when it holds `value`.
function set$insert<T>(set: readonly T[], value: T, less$: (a: T, b: T) => boolean): readonly T[] {
  const at = keyed$place(set, (item) => item, value, less$);
  if (at < set.length && !less$(value, set[at]!)) {
    return set;
  }
  return [...set.slice(0, at), value, ...set.slice(at)];
}
",
    ),
    (
        "set$has(",
        "// Whether `value` is in `set`.
function set$has<T>(value: T, set: readonly T[], less$: (a: T, b: T) => boolean): boolean {
  const at = keyed$place(set, (item) => item, value, less$);
  return at < set.length && !less$(value, set[at]!);
}
",
    ),
    (
        "keyed$checked(",
        "// `items`, a map's entries or a set's values a caller gave, checked to hold
// their keys in Accord's order, each once, as every map and set does.
function keyed$checked<T, K>(where$: string, items: readonly T[], key$: (item: T) => K, less$: (a: K, b: K) => boolean): readonly T[] {
  for (let index = 1; index < items.length; index += 1) {
    if (!less$(key$(items[index - 1]!), key$(items[index]!))) {
      throw new TypeError(`${where$} must hold its keys in Accord's order, each once`);
    }
  }
  return items;
}
",
    ),
    (
        "keyed$place(",
        "// The first place in `items`, whose keys are in Accord's order, whose key
// doesn't come before `key`: where `key` is, or where it would go.
function keyed$place<T, K>(items: readonly T[], key$: (item: T) => K, key: K, less$: (a: K, b: K) => boolean): number {
  let low = 0;
  let high = items.length;
  while (low < high) {
    const middle = Math.floor((low + high) / 2);
    if (less$(key$(items[middle]!), key)) {
      low = middle + 1;
    } else {
      high = middle;
    }
  }
  return low;
}
",
    ),
];
