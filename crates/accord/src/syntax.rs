//! The syntax tree for the subset Accord compiles today: enums, whose
//! variants may carry fields, records, and functions over `Bool`,
//! fixed-width integers, enums, records, texts and lists with `requires`,
//! `ensures` and a body that is an expression or a decision table, which may
//! call other functions.

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) mod analysis;
mod capabilities;
mod declarations;
mod expr;
mod machines;
mod parser;
mod text;
mod token;
pub(crate) mod tree;

pub(crate) use parser::{is_keyword, parse, parse_file};
pub(crate) use text::{literal, quoted};
pub(crate) use tree::{
    NodeKind, SyntaxElement, SyntaxNode, SyntaxToken, SyntaxTree, TokenKind, parse_tree,
};

/// The closed comparison capabilities of a type parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bound {
    Eq,
    Ord,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Binder {
    pub name: String,
    pub bound: Option<Bound>,
    pub(crate) index: usize,
    pub(crate) owner: String,
}

pub(crate) fn parameter_list(params: &[Binder]) -> String {
    if params.is_empty() {
        return String::new();
    }
    let written = params
        .iter()
        .map(|b| match b.bound {
            Some(bound) => format!("{}: {bound:?}", b.name),
            None => b.name.clone(),
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("<{written}>")
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Generics {
    pub params: Vec<Binder>,
    /// The source declaration and the arguments of a specialized copy.
    pub instance: Option<(String, Vec<Type>)>,
}

/// A type supported by Accord's checked functions.
#[derive(Clone, Debug, PartialEq)]
pub enum Type {
    /// An abstract value, with only the comparisons its binder declares.
    Parameter(Box<Binder>),
    /// A parsed application, resolved to an enum or record before checking.
    Apply(String, Vec<Type>),
    /// A Boolean.
    Bool,
    /// An exact, arbitrary-precision rational number.
    Rat,
    /// A signed fixed-width integer.
    Int(Width),
    /// A sequence of characters.
    Text,
    /// A list whose elements have this type.
    List(Box<Type>),
    /// An immutable sequence of `u8`.
    Bytes,
    /// A map from keys of the first type to values of the second, each key
    /// once, its keys in the built-in order.
    Map(Box<Type>, Box<Type>),
    /// A set of values of this type, each once, in the built-in order.
    Set(Box<Type>),
    /// An enum, by name. The parser reads every name it doesn't know as an
    /// enum; the checker turns a record's name into [`Type::Record`].
    Enum(String),
    /// A record, by name.
    Record(String),
    /// A `runtime type`, by name: a value only the runtime makes.
    Runtime(String),
}

/// A fixed-width integer type's width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Width {
    /// An unsigned 8-bit integer, a byte.
    U8,
    /// A signed 32-bit integer.
    I32,
    /// A signed 64-bit integer.
    I64,
}

impl Width {
    /// The Accord spelling.
    pub fn name(self) -> &'static str {
        match self {
            Width::U8 => "u8",
            Width::I32 => "i32",
            Width::I64 => "i64",
        }
    }

    /// The smallest representable value.
    pub fn min(self) -> i128 {
        match self {
            Width::U8 => 0,
            Width::I32 => i128::from(i32::MIN),
            Width::I64 => i128::from(i64::MIN),
        }
    }

    /// The largest representable value.
    pub fn max(self) -> i128 {
        match self {
            Width::U8 => i128::from(u8::MAX),
            Width::I32 => i128::from(i32::MAX),
            Width::I64 => i128::from(i64::MAX),
        }
    }
}

impl Type {
    /// The type as written in a function signature.
    pub fn name(&self) -> String {
        match self {
            Self::Parameter(b) => b.name.clone(),
            Self::Apply(name, args) => format!(
                "{name}<{}>",
                args.iter().map(Type::name).collect::<Vec<_>>().join(", ")
            ),
            Self::Bool => "Bool".to_string(),
            Self::Int(width) => width.name().to_string(),
            Self::Rat => "Rat".into(),
            Self::Text => "Text".to_string(),
            Self::List(element) => format!("List<{}>", element.name()),
            Self::Bytes => "Bytes".to_string(),
            Self::Map(key, value) => format!("Map<{}, {}>", key.name(), value.name()),
            Self::Set(element) => format!("Set<{}>", element.name()),
            Self::Enum(name) | Self::Record(name) | Self::Runtime(name) => name
                .split_once('!')
                .map_or(name.as_str(), |(base, _)| base)
                .to_string(),
        }
    }
}

/// What a function may touch outside its own values, from a closed list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Effect {
    Stdin,
    /// Reading an open input, a `Chunks` or an `Items`, it was given: it
    /// opens none.
    Input,
    Stdout,
    Stderr,
    /// Opening, reading, listing and inspecting files and folders.
    FilesRead,
    /// Writing, making and deleting files and folders.
    FilesWrite,
    /// Reading an open `Database` it was given: it opens none.
    DatabaseRead,
    /// Changing an open `Database` it was given.
    DatabaseWrite,
    Process,
    Env,
    Exit,
}

impl Effect {
    /// Every effect as a diagnostic lists them.
    pub fn list() -> String {
        Effect::ALL
            .iter()
            .map(|e| format!("`{}`", e.name()))
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub const ALL: [Effect; 11] = [
        Effect::Stdin,
        Effect::Input,
        Effect::Stdout,
        Effect::Stderr,
        Effect::FilesRead,
        Effect::FilesWrite,
        Effect::DatabaseRead,
        Effect::DatabaseWrite,
        Effect::Process,
        Effect::Env,
        Effect::Exit,
    ];

    /// The Accord spelling.
    pub fn name(self) -> &'static str {
        match self {
            Effect::Stdin => "stdin",
            Effect::Input => "input",
            Effect::Stdout => "stdout",
            Effect::Stderr => "stderr",
            Effect::FilesRead => "files_read",
            Effect::FilesWrite => "files_write",
            Effect::DatabaseRead => "database_read",
            Effect::DatabaseWrite => "database_write",
            Effect::Process => "process",
            Effect::Env => "env",
            Effect::Exit => "exit",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Op {
    And,
    Or,
    Implies,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    /// An element in a list.
    In,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Arith {
    Add,
    Sub,
    Mul,
    Div,
}

/// Where an arithmetic operation is and what it is, for its overflow
/// obligation. The checker sets `width` for integers and leaves it unset for rationals.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Site {
    pub width: Option<Width>,
    pub text: String,
    pub line: usize,
    /// The call's place among potentially effectful calls, assigned before
    /// normalization so copies of a `let` binding keep the same number.
    pub call: Option<usize>,
    /// The token the operation starts at, so a copy of a `let`'s value is
    /// told from the same operation written again, on its line or another;
    /// 0 for one the checker writes.
    pub origin: usize,
}

impl Site {
    /// The site of what the checker writes or reads only a line of.
    pub fn at(line: usize) -> Site {
        Site {
            width: None,
            text: String::new(),
            line,
            call: None,
            origin: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Expr {
    Bool(bool),
    /// A non-negative integer literal; `-` before it is a negation.
    Int(i128, usize),
    /// A text literal's characters, without its quotes.
    Text(String, usize),
    /// A list literal, with its element type once the checker knows it.
    List(Vec<Expr>, Option<Type>, usize),
    /// A parameter, `result`, or a bare variant until the checker resolves it.
    Name(String, usize),
    /// A variant of the named enum: written qualified, or resolved by the checker.
    Variant(String, String, usize),
    Not(Box<Expr>),
    Binary(Op, Box<Expr>, Box<Expr>),
    Arith(Arith, Box<Expr>, Box<Expr>, Site),
    Neg(Box<Expr>, Site),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    /// A call: the function's name, each argument with its label where
    /// written, and where the call is. The checker puts the arguments in the
    /// order of the parameters, each labelled.
    Call(String, Vec<(Option<String>, Expr)>, Site),
    /// `all`, `any` or `count`: the name it binds, what that name ranges
    /// over, the condition, and its line.
    Quantified(Quantifier, String, Range, Box<Expr>, usize),
    /// `length(list)`, with its line.
    Length(Box<Expr>, usize),
    /// `list[index]`, and where it is.
    Index(Box<Expr>, Box<Expr>, Site),
    /// `next { field: value, ... }`, the state an init or event ends in, and
    /// its line. Only a machine's init or event ends in one; once checked, it
    /// gives every field of the state, in the state's order.
    Next(Vec<(String, Expr)>, usize),
    /// A variant with fields built like a call: its enum, which the checker
    /// sets where it is written bare, the variant, and each field with its
    /// label where written. The checker puts the fields in their declared
    /// order, each labelled. `Capability.operation(…)` is read as one too,
    /// until the capabilities are resolved and make it a call at its site.
    Construct(String, String, Vec<(Option<String>, Expr)>, Site),
    /// `Name { field: value, ... }`: a record's value. The checker puts the
    /// fields in their declared order.
    Record(String, Vec<(String, Expr)>, usize),
    /// `value.field`, with what the field belongs to once checked. A name a
    /// `match` arm binds becomes the field of the value matched, read only
    /// where the arm's variant is the value's.
    Field(Box<Expr>, Option<Owner>, String, usize),
    /// `match value { | Pattern => result ... }`, with its line.
    Match(Box<Expr>, Vec<Arm>, usize),
    /// `let name = value` and the rest of its block, which reads `name`:
    /// the name, the value's type once the checker knows it, the value, the
    /// rest, and the line of the `let`.
    Let(String, Option<Type>, Box<Expr>, Box<Expr>, usize),
    /// Whether the value is the named variant of the named enum. Only the
    /// checker writes one: the condition under which a `match` arm runs.
    Is(Box<Expr>, String, String),
    /// `length(text)`: how many code points the text holds. Only the checker
    /// writes one, from a `length` whose argument is a `Text`.
    TextLength(Box<Expr>, usize),
    /// `<`, `<=`, `>` or `>=` between values of a type other than an
    /// integer, in the built-in order; or `==` or `!=` between maps or
    /// sets, which compares their contents. Only the checker writes one,
    /// from a comparison of such values.
    Order(Op, Box<Expr>, Box<Expr>, Ordered),
    /// `a + b` between texts: `a` followed by `b`. Only the checker writes
    /// one, from a `+` whose operands are `Text`; it keeps the `+`'s site
    /// for the obligation that the text it makes fits in a `Text`.
    Concat(Box<Expr>, Box<Expr>, Site),
    /// A rational constructor, parser or formatter resolved by the checker.
    Rational(String, Vec<Expr>, Site),
    /// `decimal(n)`: an integer's decimal text, and where it is. The checker
    /// sets the width of `n`, which bounds how long the text is.
    Decimal(Box<Expr>, Site),
    /// `slice(text, from, to)`: the code points of `text` from `from` up to
    /// `to`, not included, and where it is. The checker writes `text[k]` as
    /// one with no `to`: the code point at `k`, as a text of one.
    Slice(Box<Expr>, Box<Expr>, Option<Box<Expr>>, Site),
    /// `starts_with(text, prefix)`: whether `text` begins with `prefix`,
    /// with its line.
    StartsWith(Box<Expr>, Box<Expr>, usize),
    /// An operation on a map or a set, its operands, what it works on, and
    /// where it is. Only the checker writes one, from `Map.empty`,
    /// `Set.empty`, `insert`, `keys`, `m[k]`, `k in m` and `length(m)`.
    Keyed(Keyed, Vec<Expr>, Box<Ordered>, Site),
    /// `fold chunk in chunks from Machine.init(…): event(chunk: chunk)`, or
    /// `fold name in items from r = first: step(…) until condition`. The
    /// checker turns each into a call of the function [`Body::Fold`] gives,
    /// so no later pass sees one.
    Fold(Box<Fold>),
    /// `for`, `sum`, `group` or `sort`: a value built from a list's
    /// elements, with no function value and nothing captured but the names
    /// in scope.
    Build(Box<Build>),
}

/// What a value-building form builds from the elements it keeps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Form {
    /// `for x in xs: value`: a list of each kept element's value.
    For,
    /// `sum x in xs: value`: the total of each kept element's value, an
    /// integer of the value's width.
    Sum,
    /// `group x in xs by key`: a map from each key to the kept elements
    /// that give it, in their order.
    Group,
    /// `sort x in xs by key`: the kept elements in the built-in order of
    /// their keys, those with equal keys in their order.
    Sort,
}

impl Form {
    /// The form as written.
    pub fn name(self) -> &'static str {
        match self {
            Form::For => "for",
            Form::Sum => "sum",
            Form::Group => "group",
            Form::Sort => "sort",
        }
    }

    /// Whether its body is a key, written after `by`.
    pub fn keyed(self) -> bool {
        matches!(self, Form::Group | Form::Sort)
    }
}

/// `form name in range where filter: body`, or `… by body` for `group` and
/// `sort`. The checker sets the types; `site.width` is a `sum`'s in code.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Build {
    pub form: Form,
    pub name: String,
    pub range: Range,
    pub filter: Option<Expr>,
    /// The value of each kept element, or its key.
    pub body: Expr,
    /// The type `name` has, once checked.
    pub element: Option<Type>,
    /// The body's type, once checked: the built list's elements, the sum's
    /// width or the key.
    pub body_type: Option<Type>,
    /// The key's order, for `group` and `sort`, once checked.
    pub order: Option<Ordered>,
    pub site: Site,
}

impl Build {
    /// The type of the value it builds, once checked.
    pub fn built(&self) -> Option<Type> {
        let (element, body) = (self.element.clone()?, self.body_type.clone()?);
        let elements = Type::List(Box::new(element));
        Some(match self.form {
            Form::For => Type::List(Box::new(body)),
            Form::Sum => body,
            Form::Group => Type::Map(Box::new(body), Box::new(elements)),
            Form::Sort => elements,
        })
    }
}

/// An operation on a map or a set, and the operands an [`Expr::Keyed`]
/// holds for it, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Keyed {
    /// `Map.empty` or `Set.empty`: none.
    Empty,
    /// `insert(map, key, value)` or `insert(set, value)`: the map or set,
    /// then the key and value or the value. It gives a new map or set.
    Insert,
    /// `map[key]`: the map and the key, which must be in it.
    Get,
    /// `key in map` or `value in set`: the map or set, then the key or value.
    Has,
    /// `keys(map)` or `keys(set)`, a list in the built-in order: the map or set.
    Keys,
    /// `length(map)` or `length(set)`, an `i64`: the map or set.
    Size,
}

impl Keyed {
    /// `operands`, held in the order each variant lists, in the order they
    /// are evaluated: left to right as the source writes them, so the key of
    /// `key in map` comes before the map.
    pub(crate) fn evaluated(self, operands: &[Expr]) -> Vec<&Expr> {
        let mut out: Vec<&Expr> = operands.iter().collect();
        if self == Keyed::Has {
            out.reverse();
        }
        out
    }
}

/// What an [`Expr::Order`] compares. The built-in order puts `false` before
/// `true`, texts by code point, an enum's variants as declared and then by
/// their fields, and records by their first field, then by the next where
/// the first are equal.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ordered {
    /// The type of both values: `Bool`, `Text`, an enum or a record, or a
    /// map or set compared with `==` or `!=`. In an [`Expr::Keyed`], the map
    /// or set, whose keys are ordered.
    pub ty: Type,
    /// The variants, in the order declared, of each enum a value of `ty`
    /// holds, `ty` included.
    pub ranks: Vec<(String, Vec<String>)>,
}

/// A `fold` as written: the runtime takes each item `source` gives, until
/// the input ends, and hands it to what `start` names.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fold {
    /// The name each item is bound to.
    pub chunk: String,
    pub source: Expr,
    /// The source's type, once the checker knows it.
    pub source_type: Option<Type>,
    pub start: Start,
    pub site: Site,
}

/// What a `fold` hands each item to.
#[derive(Clone, Debug, PartialEq)]
#[allow(
    clippy::large_enum_variant,
    reason = "each `Fold` holds one and is boxed, so no larger value carries its size"
)]
pub(crate) enum Start {
    /// `Machine.init(…): event(…)`: the machine, started with `init`, applies
    /// `event` to each chunk.
    Machine {
        machine: String,
        init: String,
        init_args: Vec<(Option<String>, Expr)>,
        event: String,
        event_args: Vec<(Option<String>, Expr)>,
    },
    /// `r = first: step(…) until condition`: the state `name`, at first
    /// `first`, becomes what the function `step` gives of it and the item,
    /// until `until` holds of it.
    State {
        name: String,
        first: Expr,
        step: String,
        step_args: Vec<(Option<String>, Expr)>,
        until: Option<Expr>,
        /// The text of `until` in one spacing, whatever the source's: it is
        /// part of the traversal's name, which hashes read.
        until_text: String,
    },
}

/// The variants of `Fed<M>`, the type a `fold` gives: the input ended, or a
/// read failed, each with the state reached.
pub(crate) const ENDED: &str = "Ended";
pub(crate) const INTERRUPTED: &str = "Interrupted";

/// The name of the type a `fold` over `machine` gives.
pub(crate) fn fed(machine: &str) -> String {
    format!("Fed<{machine}>")
}

/// The name of the traversal a `fold` becomes, which no declaration can
/// have: `fold(Chunks, Counter.start, take)`.
pub(crate) fn traversal_name(source: &str, machine: &str, init: &str, event: &str) -> String {
    format!("fold({source}, {machine}.{init}, {event})")
}

/// The name of the traversal of a `fold` that threads the state `binder`
/// through `step`, whose parameters `state` and `item` take the state and
/// the item: `fold(Items, r = counted(r: r, name: item) until r.stopped)`.
/// Its contract, its loop and the arguments its calls give depend on each of
/// these, so two `fold`s share a traversal only when all are the same.
pub(crate) fn stepped_name(
    source: &str,
    binder: &str,
    step: &str,
    (state, item): (&str, &str),
    until: Option<&str>,
) -> String {
    let until = until.map_or_else(String::new, |text| format!("{UNTIL}{text}"));
    format!("fold({source}, {binder} = {step}({state}: {binder}, {item}: item){until})")
}

/// What stands before `until`'s condition, as written, in a traversal's name.
pub(crate) const UNTIL: &str = " until ";

/// The name, in a normalized unit, of the function whose body is the `until`
/// of the traversal `traversal`, which no declaration can have.
pub(crate) fn stop_name(traversal: &str) -> String {
    format!("{traversal}{STOP}")
}

const STOP: &str = ".until";

/// Whether `name` is a `fold`'s traversal.
pub(crate) fn is_traversal(name: &str) -> bool {
    name.starts_with("fold(")
}

/// What a `fold` runs.
#[derive(Clone, Debug)]
pub(crate) enum Traversal {
    Machine(Feed),
    State(Stepped),
}

/// A `fold` over a machine: `machine`'s `init`, then its `event` once per
/// chunk.
#[derive(Clone, Debug)]
pub(crate) struct Feed {
    pub machine: Machine,
    pub init: String,
    pub event: String,
}

/// A `fold` that threads a state through a function: its traversal's
/// parameters are [`STATE`], the first state, [`ITEMS`], the items, and then
/// the step's other arguments, each named after the step's parameter.
#[derive(Clone, Debug)]
pub(crate) struct Stepped {
    /// The step's name in the source; `call` names it as the program does.
    pub step: String,
    /// The call of the step, of [`ITEM`] and the traversal's parameters but
    /// the items, each by its name.
    pub call: Expr,
    /// The condition that stops the traversal after a step, of its first
    /// parameter, the state.
    pub until: Option<Expr>,
    /// What it gives.
    pub gives: Fed,
}

/// The `Fed<R>` a traversal gives, by the names its values have, which a
/// normalized unit writes otherwise.
#[derive(Clone, Debug)]
pub(crate) struct Fed {
    pub name: String,
    pub ended: String,
    pub interrupted: String,
    /// The field of both variants that holds the state.
    pub state: String,
    /// The field of `interrupted` that says why a read failed.
    pub message: String,
}

/// The names a traversal gives the state, the items and the item: a keyword
/// or a name that starts with a `$`, so no parameter has one.
pub(crate) const STATE: &str = "$state";
pub(crate) const ITEMS: &str = "in";
pub(crate) const ITEM: &str = "$item";

/// The runtime type whose items, each a `Text`, a `fold` over a state reads.
pub(crate) const ITEMS_TYPE: &str = "Items";

/// The runtime type whose chunks, each a `Bytes`, a `fold` over a machine or
/// a state reads.
pub(crate) const CHUNKS_TYPE: &str = "Chunks";

/// What a field belongs to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Owner {
    /// The named record.
    Record(String),
    /// The named enum's named variant.
    Variant(String, String),
}

/// A pattern's name for one field, with the field's label where written;
/// the name is `None` for `_`.
pub(crate) type Binding = (Option<String>, Option<String>);

/// One row of a `match`: a variant, a name for each of its fields or `_`
/// for none, and the result. The checker puts the names in the fields'
/// declared order and sets `test`, the condition under which the arm runs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Arm {
    pub variant: String,
    pub bindings: Vec<Binding>,
    pub test: Option<Expr>,
    pub result: Expr,
    pub line: usize,
}

/// How deep an expression may nest, counting each expression inside
/// another as one level. Every pass over an expression recurses into it, so
/// a deeper one could overflow the stack; in a release build on a 1 MiB
/// stack, the first crash measured was at 211 levels.
pub(crate) const MAX_NESTING: usize = 128;

impl Expr {
    /// How many expressions the longest path from this one down holds,
    /// itself included; walked without recursion, so any depth is safe.
    pub fn depth(&self) -> usize {
        let mut deepest = 0;
        let mut pending = vec![(self, 1)];
        while let Some((expr, level)) = pending.pop() {
            deepest = deepest.max(level);
            pending.extend(expr.children().into_iter().map(|c| (c, level + 1)));
        }
        deepest
    }

    /// The name a quantifier or a value-building form binds, and what it
    /// ranges over; `None` for any other expression.
    pub fn binder(&self) -> Option<(&str, &Range)> {
        match self {
            Expr::Quantified(_, name, range, ..) => Some((name, range)),
            Expr::Build(build) => Some((&build.name, &build.range)),
            _ => None,
        }
    }

    /// The line the expression starts on, or 0 for a `Bool` literal, which
    /// carries none.
    pub fn line(&self) -> usize {
        match self {
            Expr::Name(_, line)
            | Expr::Variant(_, _, line)
            | Expr::Int(_, line)
            | Expr::Text(_, line)
            | Expr::List(_, _, line)
            | Expr::Quantified(.., line)
            | Expr::Next(_, line)
            | Expr::Record(_, _, line)
            | Expr::Field(.., line)
            | Expr::Match(_, _, line)
            | Expr::Let(.., line)
            | Expr::Length(_, line)
            | Expr::StartsWith(.., line)
            | Expr::TextLength(_, line) => *line,
            Expr::Arith(.., site)
            | Expr::Concat(.., site)
            | Expr::Rational(.., site)
            | Expr::Decimal(_, site)
            | Expr::Slice(.., site)
            | Expr::Neg(_, site)
            | Expr::Call(.., site)
            | Expr::Construct(.., site)
            | Expr::Keyed(.., site)
            | Expr::Index(.., site) => site.line,
            Expr::Fold(fold) => fold.site.line,
            Expr::Build(build) => build.site.line,
            Expr::Not(inner) | Expr::Is(inner, ..) => inner.line(),
            Expr::Binary(_, left, _) | Expr::Order(_, left, ..) | Expr::If(left, _, _) => {
                left.line()
            }
            Expr::Bool(_) => 0,
        }
    }

    /// Puts the expression and all it holds on `line`.
    pub fn relocate(&mut self, line: usize) {
        match self {
            Expr::Name(_, at)
            | Expr::Variant(_, _, at)
            | Expr::Int(_, at)
            | Expr::Text(_, at)
            | Expr::List(_, _, at)
            | Expr::Quantified(.., at)
            | Expr::Next(_, at)
            | Expr::Record(_, _, at)
            | Expr::Field(.., at)
            | Expr::Match(_, _, at)
            | Expr::Let(.., at)
            | Expr::Length(_, at)
            | Expr::StartsWith(.., at)
            | Expr::TextLength(_, at) => *at = line,
            Expr::Arith(.., site)
            | Expr::Concat(.., site)
            | Expr::Rational(.., site)
            | Expr::Decimal(_, site)
            | Expr::Slice(.., site)
            | Expr::Neg(_, site)
            | Expr::Call(.., site)
            | Expr::Construct(.., site)
            | Expr::Keyed(.., site)
            | Expr::Index(.., site) => site.line = line,
            Expr::Fold(fold) => fold.site.line = line,
            Expr::Build(build) => build.site.line = line,
            Expr::Bool(_)
            | Expr::Not(_)
            | Expr::Is(..)
            | Expr::Binary(..)
            | Expr::Order(..)
            | Expr::If(..) => {}
        }
        if let Expr::Match(_, arms, _) = self {
            arms.iter_mut().for_each(|arm| arm.line = line);
        }
        for child in self.children_mut() {
            child.relocate(line);
        }
    }

    /// The expressions directly inside this one.
    pub fn children(&self) -> Vec<&Expr> {
        match self {
            Expr::Bool(_) | Expr::Int(..) | Expr::Text(..) | Expr::Name(..) | Expr::Variant(..) => {
                Vec::new()
            }
            Expr::Rational(_, items, _) | Expr::List(items, ..) | Expr::Keyed(_, items, ..) => {
                items.iter().collect()
            }
            Expr::Not(inner)
            | Expr::Neg(inner, _)
            | Expr::Length(inner, _)
            | Expr::TextLength(inner, _)
            | Expr::Decimal(inner, _)
            | Expr::Field(inner, ..)
            | Expr::Is(inner, ..) => vec![inner],
            Expr::Binary(_, left, right)
            | Expr::Order(_, left, right, _)
            | Expr::Arith(_, left, right, _)
            | Expr::Concat(left, right, _)
            | Expr::StartsWith(left, right, _)
            | Expr::Index(left, right, _) => vec![left, right],
            Expr::Slice(text, from, to, _) => std::iter::once(&**text)
                .chain(std::iter::once(&**from))
                .chain(to.as_deref())
                .collect(),
            Expr::If(condition, then, otherwise) => vec![condition, then, otherwise],
            Expr::Let(_, _, value, rest, _) => vec![value, rest],
            Expr::Call(_, args, _) | Expr::Construct(_, _, args, _) => {
                args.iter().map(|(_, arg)| arg).collect()
            }
            Expr::Quantified(_, _, range, condition, _) => vec![range.list(), condition],
            Expr::Build(build) => std::iter::once(build.range.list())
                .chain(build.filter.as_ref())
                .chain(std::iter::once(&build.body))
                .collect(),
            Expr::Next(fields, _) | Expr::Record(_, fields, _) => {
                fields.iter().map(|(_, value)| value).collect()
            }
            Expr::Match(value, arms, _) => {
                let mut out: Vec<&Expr> = vec![value];
                for arm in arms {
                    out.extend(arm.test.as_ref());
                    out.push(&arm.result);
                }
                out
            }
            Expr::Fold(fold) => {
                let mut out = vec![&fold.source];
                match &fold.start {
                    Start::Machine {
                        init_args,
                        event_args,
                        ..
                    } => out.extend(init_args.iter().chain(event_args).map(|(_, arg)| arg)),
                    Start::State {
                        first,
                        step_args,
                        until,
                        ..
                    } => {
                        out.push(first);
                        out.extend(step_args.iter().map(|(_, arg)| arg));
                        out.extend(until);
                    }
                }
                out
            }
        }
    }

    /// The expressions directly inside this one, to change them.
    pub fn children_mut(&mut self) -> Vec<&mut Expr> {
        match self {
            Expr::Bool(_) | Expr::Int(..) | Expr::Text(..) | Expr::Name(..) | Expr::Variant(..) => {
                Vec::new()
            }
            Expr::Rational(_, items, _) | Expr::List(items, ..) | Expr::Keyed(_, items, ..) => {
                items.iter_mut().collect()
            }
            Expr::Not(inner)
            | Expr::Neg(inner, _)
            | Expr::Length(inner, _)
            | Expr::TextLength(inner, _)
            | Expr::Decimal(inner, _)
            | Expr::Field(inner, ..)
            | Expr::Is(inner, ..) => vec![inner],
            Expr::Binary(_, left, right)
            | Expr::Order(_, left, right, _)
            | Expr::Arith(_, left, right, _)
            | Expr::Concat(left, right, _)
            | Expr::StartsWith(left, right, _)
            | Expr::Index(left, right, _) => vec![left, right],
            Expr::Slice(text, from, to, _) => {
                let mut out: Vec<&mut Expr> = vec![text, from];
                out.extend(to.as_deref_mut());
                out
            }
            Expr::If(condition, then, otherwise) => vec![condition, then, otherwise],
            Expr::Let(_, _, value, rest, _) => vec![value, rest],
            Expr::Call(_, args, _) | Expr::Construct(_, _, args, _) => {
                args.iter_mut().map(|(_, arg)| arg).collect()
            }
            Expr::Quantified(_, _, range, condition, _) => vec![range.list_mut(), condition],
            Expr::Build(build) => {
                let Build {
                    range,
                    filter,
                    body,
                    ..
                } = &mut **build;
                let mut out: Vec<&mut Expr> = vec![range.list_mut()];
                out.extend(filter.as_mut());
                out.push(body);
                out
            }
            Expr::Next(fields, _) | Expr::Record(_, fields, _) => {
                fields.iter_mut().map(|(_, value)| value).collect()
            }
            Expr::Match(value, arms, _) => {
                let mut out: Vec<&mut Expr> = vec![value];
                for arm in arms {
                    out.extend(arm.test.as_mut());
                    out.push(&mut arm.result);
                }
                out
            }
            Expr::Fold(fold) => {
                let Fold { source, start, .. } = &mut **fold;
                let mut out: Vec<&mut Expr> = vec![source];
                match start {
                    Start::Machine {
                        init_args,
                        event_args,
                        ..
                    } => out.extend(
                        init_args
                            .iter_mut()
                            .chain(event_args.iter_mut())
                            .map(|(_, arg)| arg),
                    ),
                    Start::State {
                        first,
                        step_args,
                        until,
                        ..
                    } => {
                        out.push(first);
                        out.extend(step_args.iter_mut().map(|(_, arg)| arg));
                        out.extend(until.as_mut());
                    }
                }
                out
            }
        }
    }
}

/// What a quantifier over a list gives: whether the condition holds of every
/// element, of some element, or of how many.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Quantifier {
    All,
    Any,
    Count,
}

impl Quantifier {
    /// The quantifier as written.
    pub fn name(self) -> &'static str {
        match self {
            Quantifier::All => "all",
            Quantifier::Any => "any",
            Quantifier::Count => "count",
        }
    }
}

/// What a quantifier's name ranges over: a list's elements, or its indices.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Range {
    Elements(Box<Expr>),
    Indices(Box<Expr>),
}

impl Range {
    /// The list the name ranges over.
    pub fn list(&self) -> &Expr {
        match self {
            Range::Elements(list) | Range::Indices(list) => list,
        }
    }

    /// The list the name ranges over, to change it.
    pub fn list_mut(&mut self) -> &mut Expr {
        match self {
            Range::Elements(list) | Range::Indices(list) => list,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ClauseKind {
    Requires,
    Ensures,
    /// The measure of a function that calls itself: an integer that each
    /// call makes smaller and keeps non-negative.
    Decreases,
    /// `open when`: inputs for which any result the contract allows is fine.
    Open,
    /// A machine's invariant or helper invariant. An event or observer
    /// assumes it of the state it reads; an init or event must meet it in
    /// the state it ends in.
    Invariant,
}

#[derive(Clone, Debug)]
pub(crate) struct Clause {
    pub kind: ClauseKind,
    /// A helper invariant: assumed and proved as an invariant is, but support
    /// for proving the others rather than a claim.
    pub helper: bool,
    pub expr: Expr,
    pub text: String,
    pub line: usize,
}

/// One row of a decision table; `condition` is `None` for `otherwise`.
#[derive(Clone, Debug)]
pub(crate) struct Row {
    pub condition: Option<Expr>,
    pub result: Expr,
    pub text: String,
    pub line: usize,
}

#[derive(Clone, Debug)]
pub(crate) enum Body {
    Expr(Expr),
    /// A decision table, with the line of `decide`.
    Decide(Vec<Row>, usize),
    /// None: a `runtime fn`, which the runtime provides.
    Runtime,
    /// The runtime's traversal a `fold` becomes: its parameters are the
    /// init's, then the chunks; its `requires` is the init's, and its
    /// `ensures` that the state it gives meets the machine's invariants and
    /// helper invariants, which is trusted, not proved.
    Fold(Box<Traversal>),
}

/// What a function is to the machine that declares it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Role {
    /// A way to start. Its body ends in a `next`; it doesn't read the state.
    Init,
    /// A transition. Its body ends in a `next`.
    Event,
    /// A pure function of the state.
    Observer,
}

/// A function that belongs to a machine. Once checked, its first `state`
/// parameters are the machine's fields, in order, and its invariants are
/// clauses. An init's fields are placeholders: it doesn't read them. An init
/// or event's `ret` is a placeholder too: its value is its `next`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Member {
    pub role: Role,
    pub state: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct Function {
    pub generic: Generics,
    pub name: String,
    /// Declared `pub`: reached from other packages, and exported from its
    /// file's generated module.
    pub public: bool,
    /// Declared `spec fn`: called only from specifications and other spec
    /// functions, with mathematical integers, and never run as code.
    pub spec: bool,
    pub intent: Option<String>,
    pub line: usize,
    /// The index of the file it was declared in, within its folder.
    pub file: usize,
    pub params: Vec<(String, Type)>,
    pub ret: Type,
    /// What it may touch, after its result type; none for a pure function.
    pub effects: Vec<Effect>,
    /// The capabilities whose operations it may call, listed with its
    /// effects. For a capability's operation, that capability; for a
    /// provider's, those the provider needs.
    pub capabilities: Vec<String>,
    /// What it is to a capability or a provider, for an operation of one.
    pub operation: Option<Operation>,
    pub clauses: Vec<Clause>,
    pub body: Body,
    /// The body as written, with its first line, for a function read from
    /// source: a spec function's receipt shows it as its specification.
    pub written: Option<(usize, String)>,
    pub machine: Option<Member>,
}

/// An operation of a capability, which a caller knows by its contract, or a
/// provider's implementation of one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Operation {
    pub capability: String,
    /// The provider that implements it; `None` for the capability's own.
    pub provider: Option<String>,
}

/// The name of `owner`'s operation `name` as a function. No declaration has
/// one: a declared name holds no `.` but its package's.
pub(crate) fn operation_name(owner: &str, name: &str) -> String {
    format!("{owner}.{name}")
}

/// The most calls that may run inside one another, apart from a call a
/// function makes to itself in tail position, which runs in the frame of
/// the call it ends. Every executor holds to it: the interpreter refuses a
/// run that needs more, and a function whose calls to itself nest has the
/// `stack_depth` obligation, that its measure stays below it.
pub(crate) const MAX_DEPTH: usize = 1000;

impl Function {
    pub fn origin(&self) -> &str {
        self.generic
            .instance
            .as_ref()
            .map_or(&self.name, |(name, _)| name)
    }

    /// Whether the runtime provides it: a `runtime fn`, or the traversal a
    /// `fold` becomes.
    pub fn is_runtime(&self) -> bool {
        matches!(self.body, Body::Runtime | Body::Fold(_))
    }

    /// Whether it lists an effect or a capability, so that two calls with
    /// the same arguments may give two values.
    pub fn is_effectful(&self) -> bool {
        !self.effects.is_empty() || !self.capabilities.is_empty()
    }

    /// Its effects and capabilities, by name.
    pub fn listed(&self) -> Vec<String> {
        let effects = self.effects.iter().map(|e| e.name().to_string());
        effects.chain(self.capabilities.iter().cloned()).collect()
    }

    /// Whether it is a capability's operation, known only by its contract:
    /// the bound provider runs in its place.
    pub fn is_abstract_operation(&self) -> bool {
        matches!(&self.operation, Some(o) if o.provider.is_none())
    }

    /// The expressions whose value is the function's value: its body, or
    /// each row's result; then both branches of an `if` and each arm's
    /// result of a `match` in one of them, and so on. A call there is the
    /// last thing the function does. The operands of `and` and `or` are
    /// never in tail position: both are always evaluated.
    pub fn tail_positions(&self) -> Vec<&Expr> {
        let mut pending: Vec<&Expr> = match &self.body {
            Body::Runtime | Body::Fold(_) => Vec::new(),
            Body::Expr(body) => vec![body],
            Body::Decide(rows, _) => rows.iter().map(|row| &row.result).collect(),
        };
        let mut out = Vec::new();
        while let Some(expr) = pending.pop() {
            out.push(expr);
            match expr {
                Expr::If(_, then, otherwise) => pending.extend([&**then, &**otherwise]),
                Expr::Match(_, arms, _) => pending.extend(arms.iter().map(|arm| &arm.result)),
                Expr::Let(_, _, _, rest, _) => pending.push(rest),
                _ => {}
            }
        }
        out
    }

    /// Whether `expr` is a call this function makes to itself in tail
    /// position.
    pub fn is_tail_call(&self, expr: &Expr) -> bool {
        self.is_self_call(expr) && self.tail_positions().iter().any(|t| std::ptr::eq(*t, expr))
    }

    fn is_self_call(&self, expr: &Expr) -> bool {
        matches!(expr, Expr::Call(name, ..) if *name == self.name)
    }

    /// The calls the body makes to itself that aren't in tail position:
    /// each waits for the value of the next, so they nest.
    pub fn nested_self_calls(&self) -> Vec<&Expr> {
        let tail = self.tail_positions();
        let mut pending: Vec<&Expr> = match &self.body {
            Body::Runtime | Body::Fold(_) => Vec::new(),
            Body::Expr(body) => vec![body],
            Body::Decide(rows, _) => rows
                .iter()
                .flat_map(|row| row.condition.iter().chain([&row.result]))
                .collect(),
        };
        let mut out = Vec::new();
        while let Some(expr) = pending.pop() {
            if self.is_self_call(expr) && !tail.iter().any(|t| std::ptr::eq(*t, expr)) {
                out.push(expr);
            }
            pending.extend(expr.children());
        }
        out
    }
}

/// A state, the ways it starts, the events that move it, and what must hold
/// in every state it reaches.
#[derive(Clone, Debug)]
pub(crate) struct Machine {
    pub name: String,
    pub public: bool,
    pub intent: Option<String>,
    pub line: usize,
    pub file: usize,
    pub state: Vec<(String, Type)>,
    pub inits: Vec<Function>,
    pub events: Vec<Function>,
    pub observers: Vec<Function>,
    /// Each invariant and helper invariant, as written.
    pub invariants: Vec<Clause>,
}

impl Machine {
    /// The functions a member of this machine may call: `globals`, and the
    /// machine's observers as callees know them, without the invariants they
    /// assume of the state they read.
    pub fn functions(&self, globals: &[Function]) -> Vec<Function> {
        let mut functions = globals.to_vec();
        for observer in &self.observers {
            let mut callee = observer.clone();
            callee.clauses.retain(|c| c.kind != ClauseKind::Invariant);
            functions.push(callee);
        }
        functions
    }

    /// Inits, then events, then observers: the order of the machine's
    /// obligations.
    pub fn members(&self) -> impl Iterator<Item = &Function> {
        self.inits.iter().chain(&self.events).chain(&self.observers)
    }
}

/// `example Machine`, then an init and events one per line, then
/// `gives condition`: a run and the condition that must hold after it.
#[derive(Clone, Debug)]
pub(crate) struct MachineExample {
    pub machine: String,
    pub file: usize,
    /// Each step as a call, which the checker puts in the order of the
    /// parameters, each labelled.
    pub steps: Vec<Expr>,
    pub gives: Expr,
    pub text: String,
    pub line: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct Enum {
    pub generic: Generics,
    pub name: String,
    /// Declared `pub`: reached from other packages.
    pub public: bool,
    pub variants: Vec<String>,
    /// Each variant's value outside Accord, where written: `Cancelled = "CANCELLED"`.
    pub values: Vec<Option<String>>,
    /// Each variant's fields, in order; empty for a variant without any.
    pub fields: Vec<Vec<(String, Type)>>,
    pub line: usize,
    pub file: usize,
}

impl Enum {
    /// The fields of the named variant.
    pub fn fields_of(&self, variant: &str) -> &[(String, Type)] {
        self.variants
            .iter()
            .position(|v| v == variant)
            .map_or(&[], |index| &self.fields[index])
    }

    /// Whether some variant carries fields.
    pub fn has_fields(&self) -> bool {
        self.fields.iter().any(|f| !f.is_empty())
    }
}

/// `record Name { field: Type, ... }`: a value made of named fields.
/// `runtime type Name`: a type whose values only the runtime makes.
#[derive(Clone, Debug)]
pub(crate) struct RuntimeType {
    pub name: String,
    pub line: usize,
    pub file: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct Record {
    pub generic: Generics,
    pub name: String,
    /// Declared `pub`: reached from other packages.
    pub public: bool,
    pub fields: Vec<(String, Type)>,
    pub line: usize,
    pub file: usize,
}

impl Enum {
    /// The string a variant is outside Accord, as in TypeScript: its written
    /// value, or else its `PascalCase` name in `snake_case`.
    pub fn text(&self, variant: &str) -> String {
        let index = self.variants.iter().position(|v| v == variant);
        if let Some(Some(value)) = index.map(|i| &self.values[i]) {
            return value.clone();
        }
        default_text(variant)
    }
}

/// A variant's `PascalCase` name in `snake_case`: its value outside Accord
/// when none is written.
pub(crate) fn default_text(variant: &str) -> String {
    let mut out = String::new();
    for (index, c) in variant.chars().enumerate() {
        if c.is_uppercase() && index > 0 {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

/// `example name(label: value, ...) == value`: a concrete call and the
/// result it must give. A label is `None` where the call omits it.
#[derive(Clone, Debug)]
pub(crate) struct Example {
    pub function: String,
    pub file: usize,
    pub args: Vec<(Option<String>, Expr)>,
    /// `with Fixed`: the providers it runs with.
    pub with: Option<With>,
    pub expected: Expr,
    pub text: String,
    pub line: usize,
}

/// `capability Name { … }`: what each of its operations takes, returns and
/// promises. Resolving capabilities moves the operations to the program's
/// functions.
#[derive(Clone, Debug)]
pub(crate) struct Capability {
    pub name: String,
    pub public: bool,
    pub operations: Vec<Function>,
    pub line: usize,
    pub file: usize,
}

/// `provider Name(state: Type) for Capability needs { … } / { … } { … }`.
/// Resolving capabilities moves the operations to the program's functions.
#[derive(Clone, Debug)]
pub(crate) struct Provider {
    pub name: String,
    pub public: bool,
    /// The state each operation reads, and gives its next value of in a
    /// `Reply`.
    pub state: Option<(String, Type)>,
    pub capability: String,
    /// The capabilities its operations call.
    pub needs: Vec<String>,
    /// The host authorities it has, after `/`.
    pub effects: Vec<Effect>,
    pub operations: Vec<Function>,
    pub line: usize,
    pub file: usize,
}

/// `Capability = Provider`, or `Capability = Provider(state)`.
#[derive(Clone, Debug)]
pub(crate) struct ProviderBinding {
    pub capability: String,
    pub provider: String,
    /// The first state, given exactly when the provider keeps one.
    pub state: Option<Expr>,
    pub line: usize,
}

/// `bundle Name { … }`: bindings under one name.
#[derive(Clone, Debug)]
pub(crate) struct Bundle {
    pub name: String,
    pub public: bool,
    pub bindings: Vec<ProviderBinding>,
    pub line: usize,
    pub file: usize,
}

/// `with Fixed`, `with Fixed, Extra` or `with { Capability = Provider }`.
#[derive(Clone, Debug)]
pub(crate) struct With {
    pub bundles: Vec<String>,
    /// The bindings written in place. Resolving capabilities adds those of
    /// the bundles, and keeps only the capabilities reached, in name order.
    pub bindings: Vec<ProviderBinding>,
    /// The bindings written in place that nothing reaches, kept only to be
    /// checked: no evidence depends on them.
    pub unreached: Vec<ProviderBinding>,
    pub line: usize,
}

/// `bind main with Bundle`: the program's one choice of providers.
#[derive(Clone, Debug)]
pub(crate) struct Bind {
    pub function: String,
    pub with: With,
    pub line: usize,
    pub file: usize,
}

/// Everything declared in one file, in source order within each kind.
#[derive(Clone, Debug, Default)]
pub(crate) struct Program {
    pub runtime_types: Vec<RuntimeType>,
    pub enums: Vec<Enum>,
    pub records: Vec<Record>,
    pub functions: Vec<Function>,
    pub machines: Vec<Machine>,
    pub examples: Vec<Example>,
    pub machine_examples: Vec<MachineExample>,
    pub capabilities: Vec<Capability>,
    pub providers: Vec<Provider>,
    pub bundles: Vec<Bundle>,
    pub binds: Vec<Bind>,
}
