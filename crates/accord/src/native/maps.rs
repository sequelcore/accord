//! Maps and sets as native code lays them out: a persistent tree, written as
//! LLVM IR for each type of map or set. Nothing outside this module knows
//! the layout. What it offers are the helpers [`super::ir::Module::helper`]
//! names: `insert`, `find`, `keys`, `compare` and `release`, with
//! [`SIZE`] and [`EMPTY`], which serve every type. The layout is provisional
//! ([the record](../../../../docs/design/native-collections.md)).
//!
//! An empty map is a null pointer. Any other is a node on the heap: the
//! header every value there has, with the number of keys under the node
//! where a list has its length, then an entry, a key with its value or for
//! a set the key alone, and the left and right children. Keys to the left
//! come before the node's in the built-in order, and those to the right
//! after it. Counting a reference to a map counts its root's.
//!
//! The tree is balanced by weight, the number of keys plus one: neither
//! child weighs more than [`HEAVIER`] times the other, and a rotation is
//! single when the inner grandchild weighs less than [`INNER`] times the
//! outer. An `insert` copies the path to its key and shares the rest with
//! the map it is given, which stays as it was.

use super::ir::{Helper, Lines, Module, Ty};
use crate::obligation::MAX_LENGTH;

/// An empty map or set, as a constant.
pub(crate) const EMPTY: &str = "null";

/// How many times heavier than its sibling a child may be.
const HEAVIER: u64 = 3;

/// How many times heavier than the outer grandchild the inner one must be
/// for a rotation to be double. With [`HEAVIER`] at 3, 2 is the integer
/// that keeps every insertion balanced.
const INNER: u64 = 2;

/// The most items a [`COMPARE`] cursor holds. A child has at most
/// `HEAVIER / (HEAVIER + 1)` of its parent's weight and a node weighs at
/// least 2, which bounds how deep the largest map goes. A cursor leaves two
/// items waiting for each level above the one it expands, and expanding
/// writes at most three.
fn pending() -> u64 {
    let (mut weight, mut levels) = (MAX_LENGTH + 1, 0);
    while weight >= 2 {
        levels += 1;
        weight = weight * HEAVIER / (HEAVIER + 1);
    }
    2 * levels + 1
}

/// The number of keys in a map or set of any type.
pub(crate) const SIZE: &str = "
define internal i64 @accord.map.size(ptr %map) {
start:
  %none = icmp eq ptr %map, null
  br i1 %none, label %empty, label %held
empty:
  ret i64 0
held:
  %at = getelementptr { i64, i64 }, ptr %map, i64 0, i32 1
  %size = load i64, ptr %at
  ret i64 %size
}
";

/// The definition of `helper` for the map or set `ty`, with the functions
/// only it calls.
pub(crate) fn define(module: &mut Module, helper: Helper, ty: &Ty) -> String {
    let Ty::Map(key, value) = ty else {
        unreachable!("the caller passes a map or a set")
    };
    let types = Types {
        key,
        value: value.as_deref(),
    };
    let mut names = vec![
        ("T", ty.key()),
        ("ENTRY", types.entry()),
        ("NODE", types.node()),
        ("KEY", key.llvm()),
    ];
    let template = match helper {
        Helper::Find => {
            names.extend(types.order(module, "%key", "%held.key"));
            let value = if value.is_some() { 1 } else { 0 };
            names.push(("PLACE", value.to_string()));
            FIND.to_string()
        }
        Helper::Insert => {
            names.extend(types.order(module, "%key", "%held.key"));
            names.push(("RETAIN", types.count(module, Helper::Retain)));
            names.push(("DROP_ENTRY", types.count(module, Helper::Release)));
            names.push(("HEAVIER", HEAVIER.to_string()));
            names.push(("INNER", INNER.to_string()));
            let found_shared = match value {
                Some(_) => REPLACED_SHARED.to_string(),
                // The set holds the key already: this one is let go.
                None => {
                    let mut f = Lines::new();
                    f.count(module, Helper::Release, "%key", key);
                    format!("{}\n  ret ptr null", f.lines.join("\n"))
                }
            };
            let found_unique = match value {
                Some(_) => REPLACED_UNIQUE.to_string(),
                // The set holds the key already: release the incoming key and
                // return the existing unique node untouched.
                None => {
                    let mut f = Lines::new();
                    f.count(module, Helper::Release, "%key", key);
                    format!("{}\n  ret ptr %node", f.lines.join("\n"))
                }
            };
            let parameters = match value {
                Some(value) => format!("{} %key, {} %value", key.llvm(), value.llvm()),
                None => format!("{} %key", key.llvm()),
            };
            names.push(("PARAMETERS", parameters));
            names.push(("BUILD", types.build()));
            // A rotation or shared fallback lets go of replaced subtrees.
            module.helper(Helper::Release, ty);
            [
                INSERT
                    .replace("$FOUND_SHARED", &found_shared)
                    .replace("$FOUND_UNIQUE", &found_unique),
                rotation(Heavy::Right),
                rotation(Heavy::Left),
            ]
            .concat()
        }
        Helper::Keys => {
            let mut f = Lines::new();
            f.count(module, Helper::Retain, "%key", key);
            names.push(("RETAIN", f.lines.join("\n")));
            KEYS.to_string()
        }
        Helper::Compare => {
            names.push(("PENDING", pending().to_string()));
            names.extend(types.same(module));
            COMPARE.to_string()
        }
        Helper::Release => {
            names.push(("RELEASE", types.count(module, Helper::Release)));
            RELEASE.to_string()
        }
        Helper::MakeNode => {
            names.push(("BUILD", types.build()));
            MAKE_NODE.to_string()
        }
        Helper::Retain | Helper::RetainPtr | Helper::ReleasePtr | Helper::ComparePtr => {
            unreachable!("handled by `ir.rs`")
        }
    };
    fill(&template, names)
}

/// `template` with each `$NAME` replaced by what `names` gives it.
fn fill(template: &str, mut names: Vec<(&str, String)>) -> String {
    // Longer names first, so that `$KEY` isn't read as `$K`.
    names.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
    let filled = names
        .iter()
        .fold(template.to_string(), |text, (name, value)| {
            text.replace(&format!("${name}"), value)
        });
    debug_assert!(!filled.contains('$'), "a name left: {filled}");
    filled
}

/// The types of a map's keys and values, or of a set's keys.
struct Types<'a> {
    key: &'a Ty,
    value: Option<&'a Ty>,
}

impl Types<'_> {
    /// An entry's parts, each at its place in the entry's struct.
    fn parts(&self) -> impl Iterator<Item = (usize, &Ty)> {
        std::iter::once(self.key).chain(self.value).enumerate()
    }

    fn entry(&self) -> String {
        let parts: Vec<String> = self.parts().map(|(_, ty)| ty.llvm()).collect();
        format!("{{ {} }}", parts.join(", "))
    }

    fn node(&self) -> String {
        format!("{{ i64, i64, {}, ptr, ptr }}", self.entry())
    }

    /// Counts one more reference, or one fewer, to what `%entry` holds.
    fn count(&self, module: &mut Module, helper: Helper) -> String {
        let mut f = Lines::new();
        for (at, ty) in self.parts() {
            let part = f.temp();
            f.emit(format!(
                "{part} = extractvalue {} %entry, {at}",
                self.entry()
            ));
            f.count(module, helper, &part, ty);
        }
        f.lines.join("\n")
    }

    /// Two keys compared, as the lines that do it and the names of whether
    /// the first comes before the second and whether they are equal.
    fn order(&self, module: &mut Module, a: &str, b: &str) -> [(&'static str, String); 3] {
        let mut f = Lines::new();
        let (before, equal) = f.compare(module, a, b, self.key);
        [
            ("ORDER", f.lines.join("\n")),
            ("BEFORE", before),
            ("EQUAL", equal),
        ]
    }

    /// Whether the entries `%a.entry` and `%b.entry` are equal, as the lines
    /// that compare them and the name of the answer.
    fn same(&self, module: &mut Module) -> [(&'static str, String); 2] {
        let mut f = Lines::new();
        let mut same = "true".to_string();
        for (at, ty) in self.parts() {
            let (a, b) = (f.temp(), f.temp());
            for (part, entry) in [(&a, "%a.entry"), (&b, "%b.entry")] {
                f.emit(format!(
                    "{part} = extractvalue {} {entry}, {at}",
                    self.entry()
                ));
            }
            let (_, equal) = f.compare(module, &a, &b, ty);
            let both = f.temp();
            f.emit(format!("{both} = and i1 {same}, {equal}"));
            same = both;
        }
        [("MATCH", f.lines.join("\n")), ("SAME", same)]
    }

    /// `%entry` built from the parameters `%key` and, for a map, `%value`.
    fn build(&self) -> String {
        let entry = self.entry();
        let key = self.key.llvm();
        match self.value {
            None => format!("  %entry = insertvalue {entry} zeroinitializer, {key} %key, 0"),
            Some(value) => format!(
                "  %keyed = insertvalue {entry} zeroinitializer, {key} %key, 0\n  %entry = insertvalue {entry} %keyed, {} %value, 1",
                value.llvm()
            ),
        }
    }
}

/// A map or set of constant entries, in the built-in order of their keys and
/// each its parts, as a literal: every node counts 0.
#[cfg(test)]
pub(crate) fn literal(module: &mut Module, ty: &Ty, entries: &[Vec<String>]) -> String {
    let Ty::Map(key, value) = ty else {
        unreachable!("the caller passes a map or a set")
    };
    if entries.is_empty() {
        return EMPTY.to_string();
    }
    let types = Types {
        key,
        value: value.as_deref(),
    };
    let middle = entries.len() / 2;
    let left = literal(module, ty, &entries[..middle]);
    let right = literal(module, ty, &entries[middle + 1..]);
    let parts: Vec<String> = types
        .parts()
        .zip(&entries[middle])
        .map(|((_, ty), part)| format!("{} {part}", ty.llvm()))
        .collect();
    module.global(
        types.node(),
        format!(
            "{{ i64 0, i64 {}, {} {{ {} }}, ptr {left}, ptr {right} }}",
            entries.len(),
            types.entry(),
            parts.join(", ")
        ),
    )
}

/// `@accord.check.T`, which gives the size of a map of type `ty`, or -1 for
/// one that isn't a tree this module could have made: a size that isn't its
/// children's and one, a child too heavy, or keys out of order.
#[cfg(test)]
pub(crate) fn check(module: &mut Module, ty: &Ty) -> String {
    let Ty::Map(key, value) = ty else {
        unreachable!("the caller passes a map or a set")
    };
    let types = Types {
        key,
        value: value.as_deref(),
    };
    let mut names = vec![
        ("T", ty.key()),
        ("ENTRY", types.entry()),
        ("NODE", types.node()),
        ("KEY", key.llvm()),
        ("HEAVIER", HEAVIER.to_string()),
    ];
    names.extend(types.order(module, "%last.key", "%key"));
    fill(CHECK, names)
}

const MAKE_NODE: &str = "
define internal ptr @accord.make_node.$T(ptr %key.ptr, ptr %value, ptr %left, ptr %right) {
start:
  %key = load $KEY, ptr %key.ptr
$BUILD
  %ls = call i64 @accord.map.size(ptr %left)
  %rs = call i64 @accord.map.size(ptr %right)
  %lr = add i64 %ls, %rs
  %size = add i64 %lr, 1
  %end = getelementptr $NODE, ptr null, i64 1
  %whole = ptrtoint ptr %end to i64
  %bytes = sub i64 %whole, 16
  %node = call ptr @accord_alloc(i64 1, i64 %bytes)
  %size.at = getelementptr $NODE, ptr %node, i64 0, i32 1
  store i64 %size, ptr %size.at
  %entry.at = getelementptr $NODE, ptr %node, i64 0, i32 2
  store $ENTRY %entry, ptr %entry.at
  %left.at = getelementptr $NODE, ptr %node, i64 0, i32 3
  store ptr %left, ptr %left.at
  %right.at = getelementptr $NODE, ptr %node, i64 0, i32 4
  store ptr %right, ptr %right.at
  ret ptr %node
}
";

/// Each node's key is checked against the last one met, going left to right.
#[cfg(test)]
const CHECK: &str = "
define internal i64 @accord.check.within.$T(ptr %map, ptr %last) {
start:
  %none = icmp eq ptr %map, null
  br i1 %none, label %empty, label %held
empty:
  ret i64 0
held:
  %left.at = getelementptr $NODE, ptr %map, i64 0, i32 3
  %left = load ptr, ptr %left.at
  %l = call i64 @accord.check.within.$T(ptr %left, ptr %last)
  %before = load ptr, ptr %last
  %first = icmp eq ptr %before, null
  br i1 %first, label %ordered, label %ordering
ordering:
  %last.at = getelementptr $NODE, ptr %before, i64 0, i32 2, i32 0
  %last.key = load $KEY, ptr %last.at
  %key.at = getelementptr $NODE, ptr %map, i64 0, i32 2, i32 0
  %key = load $KEY, ptr %key.at
$ORDER
  %distinct = xor i1 $EQUAL, true
  %after = and i1 $BEFORE, %distinct
  br i1 %after, label %ordered, label %bad
ordered:
  store ptr %map, ptr %last
  %right.at = getelementptr $NODE, ptr %map, i64 0, i32 4
  %right = load ptr, ptr %right.at
  %r = call i64 @accord.check.within.$T(ptr %right, ptr %last)
  %either = or i64 %l, %r
  %broken = icmp slt i64 %either, 0
  br i1 %broken, label %bad, label %sized
sized:
  %both = add i64 %l, %r
  %size = add i64 %both, 1
  %said = call i64 @accord.map.size(ptr %map)
  %true = icmp eq i64 %said, %size
  %l.weight = add i64 %l, 1
  %r.weight = add i64 %r, 1
  %l.most = mul i64 %l.weight, $HEAVIER
  %r.most = mul i64 %r.weight, $HEAVIER
  %l.fits = icmp ule i64 %l.weight, %r.most
  %r.fits = icmp ule i64 %r.weight, %l.most
  %fits = and i1 %l.fits, %r.fits
  %good = and i1 %true, %fits
  br i1 %good, label %checked, label %bad
checked:
  ret i64 %size
bad:
  ret i64 -1
}

define internal i64 @accord.check.$T(ptr %map) {
start:
  %last = alloca ptr
  store ptr null, ptr %last
  %size = call i64 @accord.check.within.$T(ptr %map, ptr %last)
  ret i64 %size
}
";

/// A pointer to the value a map holds at a key, or to the key a set holds;
/// null when it holds none. It borrows both.
const FIND: &str = "define internal ptr @accord.find.$T(ptr %map, $KEY %key) {
start:
  br label %head
head:
  %node = phi ptr [ %map, %start ], [ %next, %other ]
  %none = icmp eq ptr %node, null
  br i1 %none, label %absent, label %held
held:
  %held.at = getelementptr $NODE, ptr %node, i64 0, i32 2, i32 0
  %held.key = load $KEY, ptr %held.at
$ORDER
  br i1 $EQUAL, label %found, label %other
other:
  %left.at = getelementptr $NODE, ptr %node, i64 0, i32 3
  %right.at = getelementptr $NODE, ptr %node, i64 0, i32 4
  %next.at = select i1 $BEFORE, ptr %left.at, ptr %right.at
  %next = load ptr, ptr %next.at
  br label %head
found:
  %place = getelementptr $NODE, ptr %node, i64 0, i32 2, i32 $PLACE
  ret ptr %place
absent:
  ret ptr null
}
";

/// What [`INSERT`] does where the key is found in a shared map node: allocate
/// a new node with the replacement entry over the same retained children.
const REPLACED_SHARED: &str = "  call void @accord.retain(ptr %left)
  call void @accord.retain(ptr %right)
  %over = call ptr @accord.map.node.$T($ENTRY %entry, ptr %left, ptr %right)
  ret ptr %over";

/// What [`INSERT`] does where the key is found in a uniquely owned (`rc == 1`)
/// map node: release the old entry and overwrite it in place.
const REPLACED_UNIQUE: &str = "  call void @accord.map.drop.$T($ENTRY %held.entry)
  store $ENTRY %entry, ptr %held.at
  ret ptr %node";

/// The map with the entry, consuming `%map` and the references `%entry` holds.
/// When a node along the spine is uniquely owned (`rc == 1`), updates happen
/// in place without allocating; when a node is shared (`rc != 1`), falls back
/// to persistent path-copying and releases the consumed reference to the old
/// node. `node`, `balance` and `rotate` take ownership of all arguments.
const INSERT: &str = "define internal ptr @accord.insert.$T(ptr %map, $PARAMETERS) {
start:
$BUILD
  %grown = call ptr @accord.map.grow.$T(ptr %map, $ENTRY %entry)
  ret ptr %grown
}

define internal ptr @accord.map.grow.$T(ptr %node, $ENTRY %entry) {
start:
  %none = icmp eq ptr %node, null
  br i1 %none, label %leaf, label %check.rc
leaf:
  %new = call ptr @accord.map.node.$T($ENTRY %entry, ptr null, ptr null)
  ret ptr %new
check.rc:
  %rc = load i64, ptr %node
  %unique = icmp eq i64 %rc, 1
  br i1 %unique, label %owned, label %shared
shared:
  %copied = call ptr @accord.map.grow.shared.$T(ptr %node, $ENTRY %entry)
  %unchanged = icmp eq ptr %copied, null
  br i1 %unchanged, label %keep, label %swap
keep:
  ret ptr %node
swap:
  call void @accord.release.$T(ptr %node)
  ret ptr %copied
owned:
  %held.at = getelementptr $NODE, ptr %node, i64 0, i32 2
  %held.entry = load $ENTRY, ptr %held.at
  %left.at = getelementptr $NODE, ptr %node, i64 0, i32 3
  %left = load ptr, ptr %left.at
  %right.at = getelementptr $NODE, ptr %node, i64 0, i32 4
  %right = load ptr, ptr %right.at
  %key = extractvalue $ENTRY %entry, 0
  %held.key = extractvalue $ENTRY %held.entry, 0
$ORDER
  br i1 $EQUAL, label %found, label %other
found:
$FOUND_UNIQUE
other:
  br i1 $BEFORE, label %before, label %after
before:
  %new.left = call ptr @accord.map.grow.$T(ptr %left, $ENTRY %entry)
  %reused.left = call ptr @accord.map.reuse.$T(ptr %node, $ENTRY %held.entry, ptr %new.left, ptr %right)
  ret ptr %reused.left
after:
  %new.right = call ptr @accord.map.grow.$T(ptr %right, $ENTRY %entry)
  %reused.right = call ptr @accord.map.reuse.$T(ptr %node, $ENTRY %held.entry, ptr %left, ptr %new.right)
  ret ptr %reused.right
}

define internal ptr @accord.map.reuse.$T(ptr %node, $ENTRY %entry, ptr %left, ptr %right) {
start:
  %l = call i64 @accord.map.size(ptr %left)
  %r = call i64 @accord.map.size(ptr %right)
  %l.weight = add i64 %l, 1
  %r.weight = add i64 %r, 1
  %l.most = mul i64 %l.weight, $HEAVIER
  %r.most = mul i64 %r.weight, $HEAVIER
  %right.heavy = icmp ugt i64 %r.weight, %l.most
  %left.heavy = icmp ugt i64 %l.weight, %r.most
  %unbalanced = or i1 %right.heavy, %left.heavy
  br i1 %unbalanced, label %rotate, label %inplace
inplace:
  %both = add i64 %l, %r
  %size = add i64 %both, 1
  %size.at = getelementptr $NODE, ptr %node, i64 0, i32 1
  store i64 %size, ptr %size.at
  %left.at = getelementptr $NODE, ptr %node, i64 0, i32 3
  store ptr %left, ptr %left.at
  %right.at = getelementptr $NODE, ptr %node, i64 0, i32 4
  store ptr %right, ptr %right.at
  ret ptr %node
rotate:
  call void @accord_free(ptr %node)
  %balanced = call ptr @accord.map.balance.$T($ENTRY %entry, ptr %left, ptr %right)
  ret ptr %balanced
}

define internal ptr @accord.map.grow.shared.$T(ptr %node, $ENTRY %entry) {
start:
  %none = icmp eq ptr %node, null
  br i1 %none, label %leaf, label %held
leaf:
  %new = call ptr @accord.map.node.$T($ENTRY %entry, ptr null, ptr null)
  ret ptr %new
held:
  %held.at = getelementptr $NODE, ptr %node, i64 0, i32 2
  %held.entry = load $ENTRY, ptr %held.at
  %left.at = getelementptr $NODE, ptr %node, i64 0, i32 3
  %left = load ptr, ptr %left.at
  %right.at = getelementptr $NODE, ptr %node, i64 0, i32 4
  %right = load ptr, ptr %right.at
  %key = extractvalue $ENTRY %entry, 0
  %held.key = extractvalue $ENTRY %held.entry, 0
$ORDER
  br i1 $EQUAL, label %found, label %other
found:
$FOUND_SHARED
other:
  br i1 $BEFORE, label %before, label %after
before:
  %grown.left = call ptr @accord.map.grow.shared.$T(ptr %left, $ENTRY %entry)
  %left.unchanged = icmp eq ptr %grown.left, null
  br i1 %left.unchanged, label %unchanged, label %leftward
leftward:
  call void @accord.map.share.$T($ENTRY %held.entry)
  call void @accord.retain(ptr %right)
  %a = call ptr @accord.map.balance.$T($ENTRY %held.entry, ptr %grown.left, ptr %right)
  ret ptr %a
after:
  %grown.right = call ptr @accord.map.grow.shared.$T(ptr %right, $ENTRY %entry)
  %right.unchanged = icmp eq ptr %grown.right, null
  br i1 %right.unchanged, label %unchanged, label %rightward
rightward:
  call void @accord.map.share.$T($ENTRY %held.entry)
  call void @accord.retain(ptr %left)
  %b = call ptr @accord.map.balance.$T($ENTRY %held.entry, ptr %left, ptr %grown.right)
  ret ptr %b
unchanged:
  ret ptr null
}

define internal void @accord.map.share.$T($ENTRY %entry) {
start:
$RETAIN
  ret void
}

define internal void @accord.map.drop.$T($ENTRY %entry) {
start:
$DROP_ENTRY
  ret void
}

define internal ptr @accord.map.node.$T($ENTRY %entry, ptr %left, ptr %right) {
start:
  %l = call i64 @accord.map.size(ptr %left)
  %r = call i64 @accord.map.size(ptr %right)
  %both = add i64 %l, %r
  %size = add i64 %both, 1
  %end = getelementptr $NODE, ptr null, i64 1
  %whole = ptrtoint ptr %end to i64
  %bytes = sub i64 %whole, 16
  %node = call ptr @accord_alloc(i64 1, i64 %bytes)
  %size.at = getelementptr $NODE, ptr %node, i64 0, i32 1
  store i64 %size, ptr %size.at
  %entry.at = getelementptr $NODE, ptr %node, i64 0, i32 2
  store $ENTRY %entry, ptr %entry.at
  %left.at = getelementptr $NODE, ptr %node, i64 0, i32 3
  store ptr %left, ptr %left.at
  %right.at = getelementptr $NODE, ptr %node, i64 0, i32 4
  store ptr %right, ptr %right.at
  ret ptr %node
}

define internal ptr @accord.map.balance.$T($ENTRY %entry, ptr %left, ptr %right) {
start:
  %l = call i64 @accord.map.size(ptr %left)
  %r = call i64 @accord.map.size(ptr %right)
  %l.weight = add i64 %l, 1
  %r.weight = add i64 %r, 1
  %l.most = mul i64 %l.weight, $HEAVIER
  %r.most = mul i64 %r.weight, $HEAVIER
  %right.heavy = icmp ugt i64 %r.weight, %l.most
  br i1 %right.heavy, label %from.right, label %other
other:
  %left.heavy = icmp ugt i64 %l.weight, %r.most
  br i1 %left.heavy, label %from.left, label %even
even:
  %node = call ptr @accord.map.node.$T($ENTRY %entry, ptr %left, ptr %right)
  ret ptr %node
from.right:
  %a = call ptr @accord.map.rotate.right.$T($ENTRY %entry, ptr %left, ptr %right)
  ret ptr %a
from.left:
  %b = call ptr @accord.map.rotate.left.$T($ENTRY %entry, ptr %right, ptr %left)
  ret ptr %b
}
";

/// The side a rotation's heavy child is on.
#[derive(Clone, Copy, PartialEq)]
enum Heavy {
    Left,
    Right,
}

/// The rotation that turns the heavy child up over the light one, or for a
/// double one the heavy child's inner child over both.
fn rotation(heavy: Heavy) -> String {
    let (side, inner, outer) = match heavy {
        Heavy::Right => ("right", 3, 4),
        Heavy::Left => ("left", 4, 3),
    };
    // Two children, the one nearer the light side first.
    let children = |near: &str, far: &str| match heavy {
        Heavy::Right => format!("ptr {near}, ptr {far}"),
        Heavy::Left => format!("ptr {far}, ptr {near}"),
    };
    let names = [
        ("SIDE", side.to_string()),
        ("NEAR", inner.to_string()),
        ("FAR", outer.to_string()),
        ("SINGLE_LOW", children("%light", "%inner")),
        ("SINGLE_TOP", children("%single.low", "%outer")),
        ("DOUBLE_LOW", children("%light", "%inner.near")),
        ("DOUBLE_HIGH", children("%inner.far", "%outer")),
        ("DOUBLE_TOP", children("%double.low", "%double.high")),
    ];
    // The names of the type stay for `define` to fill in.
    names
        .iter()
        .fold(ROTATE.to_string(), |text, (name, value)| {
            text.replace(&format!("${name}"), value)
        })
}

const ROTATE: &str = "
define internal ptr @accord.map.rotate.$SIDE.$T($ENTRY %entry, ptr %light, ptr %heavy) {
start:
  %heavy.at = getelementptr $NODE, ptr %heavy, i64 0, i32 2
  %heavy.entry = load $ENTRY, ptr %heavy.at
  %inner.at = getelementptr $NODE, ptr %heavy, i64 0, i32 $NEAR
  %inner = load ptr, ptr %inner.at
  %outer.at = getelementptr $NODE, ptr %heavy, i64 0, i32 $FAR
  %outer = load ptr, ptr %outer.at
  call void @accord.map.share.$T($ENTRY %heavy.entry)
  call void @accord.retain(ptr %outer)
  %inner.size = call i64 @accord.map.size(ptr %inner)
  %outer.size = call i64 @accord.map.size(ptr %outer)
  %inner.weight = add i64 %inner.size, 1
  %outer.weight = add i64 %outer.size, 1
  %most = mul i64 %outer.weight, $INNER
  %once = icmp ult i64 %inner.weight, %most
  br i1 %once, label %single, label %double
single:
  call void @accord.retain(ptr %inner)
  %single.low = call ptr @accord.map.node.$T($ENTRY %entry, $SINGLE_LOW)
  %single.top = call ptr @accord.map.node.$T($ENTRY %heavy.entry, $SINGLE_TOP)
  call void @accord.release.$T(ptr %heavy)
  ret ptr %single.top
double:
  %middle.at = getelementptr $NODE, ptr %inner, i64 0, i32 2
  %middle = load $ENTRY, ptr %middle.at
  %inner.near.at = getelementptr $NODE, ptr %inner, i64 0, i32 $NEAR
  %inner.near = load ptr, ptr %inner.near.at
  %inner.far.at = getelementptr $NODE, ptr %inner, i64 0, i32 $FAR
  %inner.far = load ptr, ptr %inner.far.at
  call void @accord.map.share.$T($ENTRY %middle)
  call void @accord.retain(ptr %inner.near)
  call void @accord.retain(ptr %inner.far)
  %double.low = call ptr @accord.map.node.$T($ENTRY %entry, $DOUBLE_LOW)
  %double.high = call ptr @accord.map.node.$T($ENTRY %heavy.entry, $DOUBLE_HIGH)
  %double.top = call ptr @accord.map.node.$T($ENTRY %middle, $DOUBLE_TOP)
  call void @accord.release.$T(ptr %heavy)
  ret ptr %double.top
}
";

/// The keys of a map or set, which it borrows, as a new list or `Bytes`.
const KEYS: &str = "define internal ptr @accord.keys.$T(ptr %map) {
start:
  %size = call i64 @accord.map.size(ptr %map)
  %end = getelementptr $KEY, ptr null, i64 1
  %bytes = ptrtoint ptr %end to i64
  %list = call ptr @accord_alloc(i64 %size, i64 %bytes)
  call void @accord.map.fill.$T(ptr %map, ptr %list, i64 0)
  ret ptr %list
}

define internal void @accord.map.fill.$T(ptr %node, ptr %list, i64 %at) {
start:
  %none = icmp eq ptr %node, null
  br i1 %none, label %done, label %held
held:
  %left.at = getelementptr $NODE, ptr %node, i64 0, i32 3
  %left = load ptr, ptr %left.at
  call void @accord.map.fill.$T(ptr %left, ptr %list, i64 %at)
  %before = call i64 @accord.map.size(ptr %left)
  %here = add i64 %at, %before
  %key.at = getelementptr $NODE, ptr %node, i64 0, i32 2, i32 0
  %key = load $KEY, ptr %key.at
$RETAIN
  %element = getelementptr { i64, i64, [0 x $KEY] }, ptr %list, i64 0, i32 2, i64 %here
  store $KEY %key, ptr %element
  %next = add i64 %here, 1
  %right.at = getelementptr $NODE, ptr %node, i64 0, i32 4
  %right = load ptr, ptr %right.at
  call void @accord.map.fill.$T(ptr %right, ptr %list, i64 %next)
  br label %done
done:
  ret void
}
";

/// Lets go of one reference, and with the last of a node, of its entry's and
/// its children's.
const RELEASE: &str = "define internal void @accord.release.$T(ptr %map) {
start:
  %last = call i1 @accord.drop(ptr %map)
  br i1 %last, label %free, label %done
free:
  %entry.at = getelementptr $NODE, ptr %map, i64 0, i32 2
  %entry = load $ENTRY, ptr %entry.at
$RELEASE
  %left.at = getelementptr $NODE, ptr %map, i64 0, i32 3
  %left = load ptr, ptr %left.at
  call void @accord.release.$T(ptr %left)
  %right.at = getelementptr $NODE, ptr %map, i64 0, i32 4
  %right = load ptr, ptr %right.at
  call void @accord.release.$T(ptr %right)
  call void @accord_free(ptr %map)
  br label %done
done:
  ret void
}
";

/// 0 when two maps or sets hold the same entries, whatever their shapes, and
/// 1 otherwise: the language gives them no order.
///
/// A cursor goes through each in the order of its keys: a stack whose top is
/// what comes next, a subtree or, one byte past a node's address, that
/// node's entry alone. Both cursors have always passed as many entries, so a
/// part both have on top is equal without being read. Otherwise the larger
/// subtree is expanded, until two entries are compared.
const COMPARE: &str = "define internal i32 @accord.compare.$T(ptr %a, ptr %b) {
start:
  %a.items = alloca [$PENDING x ptr]
  %b.items = alloca [$PENDING x ptr]
  %a.count = alloca i64
  %b.count = alloca i64
  %identical = icmp eq ptr %a, %b
  br i1 %identical, label %equal, label %sizes
sizes:
  %a.size = call i64 @accord.map.size(ptr %a)
  %b.size = call i64 @accord.map.size(ptr %b)
  %sized = icmp eq i64 %a.size, %b.size
  br i1 %sized, label %walk, label %differ
walk:
  store ptr %a, ptr %a.items
  store ptr %b, ptr %b.items
  store i64 1, ptr %a.count
  store i64 1, ptr %b.count
  br label %head
head:
  %a.held = load i64, ptr %a.count
  %over = icmp eq i64 %a.held, 0
  br i1 %over, label %equal, label %next
next:
  %b.held = load i64, ptr %b.count
  %a.top = sub i64 %a.held, 1
  %b.top = sub i64 %b.held, 1
  %a.at = getelementptr ptr, ptr %a.items, i64 %a.top
  %b.at = getelementptr ptr, ptr %b.items, i64 %b.top
  %x = load ptr, ptr %a.at
  %y = load ptr, ptr %b.at
  %shared = icmp eq ptr %x, %y
  br i1 %shared, label %pass, label %apart
pass:
  store i64 %a.top, ptr %a.count
  store i64 %b.top, ptr %b.count
  br label %head
apart:
  %x.bits = ptrtoint ptr %x to i64
  %y.bits = ptrtoint ptr %y to i64
  %x.low = and i64 %x.bits, 1
  %y.low = and i64 %y.bits, 1
  %x.tree = icmp eq i64 %x.low, 0
  %y.tree = icmp eq i64 %y.low, 0
  br i1 %x.tree, label %x.subtree, label %x.entry
x.subtree:
  br i1 %y.tree, label %subtrees, label %expand.a
x.entry:
  br i1 %y.tree, label %expand.b, label %entries
subtrees:
  %x.size = call i64 @accord.map.size(ptr %x)
  %y.size = call i64 @accord.map.size(ptr %y)
  %larger = icmp uge i64 %x.size, %y.size
  br i1 %larger, label %expand.a, label %expand.b
expand.a:
  call void @accord.map.expand.$T(ptr %x, ptr %a.items, ptr %a.count)
  br label %head
expand.b:
  call void @accord.map.expand.$T(ptr %y, ptr %b.items, ptr %b.count)
  br label %head
entries:
  %a.node = getelementptr i8, ptr %x, i64 -1
  %b.node = getelementptr i8, ptr %y, i64 -1
  %a.entry.at = getelementptr $NODE, ptr %a.node, i64 0, i32 2
  %b.entry.at = getelementptr $NODE, ptr %b.node, i64 0, i32 2
  %a.entry = load $ENTRY, ptr %a.entry.at
  %b.entry = load $ENTRY, ptr %b.entry.at
$MATCH
  br i1 $SAME, label %pass, label %differ
equal:
  ret i32 0
differ:
  ret i32 1
}

define internal void @accord.map.expand.$T(ptr %node, ptr %items, ptr %count) {
start:
  %held = load i64, ptr %count
  %top = sub i64 %held, 1
  %right.at = getelementptr $NODE, ptr %node, i64 0, i32 4
  %right = load ptr, ptr %right.at
  %right.item = getelementptr ptr, ptr %items, i64 %top
  store ptr %right, ptr %right.item
  %right.none = icmp eq ptr %right, null
  %middle = select i1 %right.none, i64 %top, i64 %held
  %entry = getelementptr i8, ptr %node, i64 1
  %entry.item = getelementptr ptr, ptr %items, i64 %middle
  store ptr %entry, ptr %entry.item
  %low = add i64 %middle, 1
  %left.at = getelementptr $NODE, ptr %node, i64 0, i32 3
  %left = load ptr, ptr %left.at
  %left.item = getelementptr ptr, ptr %items, i64 %low
  store ptr %left, ptr %left.item
  %left.none = icmp eq ptr %left, null
  %past = add i64 %low, 1
  %filled = select i1 %left.none, i64 %low, i64 %past
  store i64 %filled, ptr %count
  ret void
}
";

#[cfg(test)]
mod tests {
    use super::{HEAVIER, pending};
    use crate::obligation::MAX_LENGTH;

    /// The fewest keys a tree `levels` deep holds: a chain of nodes, each
    /// with one child as heavy as its other allows.
    fn fewest(levels: u64) -> u64 {
        (1..levels).fold(1, |size, _| {
            let light = (size + 1).div_ceil(HEAVIER);
            size + light
        })
    }

    #[test]
    fn a_cursor_has_room_for_the_deepest_map_the_language_allows() {
        let levels = (1..)
            .take_while(|&levels| fewest(levels) <= MAX_LENGTH)
            .last()
            .expect("a map of one key");
        // Two items wait at each level above the deepest, whose expansion
        // writes at most three.
        assert!(
            2 * (levels - 1) + 3 <= pending(),
            "{levels} levels, {}",
            pending()
        );
        assert!(pending() < 160, "{}", pending());
    }
}
