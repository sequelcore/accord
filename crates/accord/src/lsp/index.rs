//! A read-only index over the syntax trees of a package and the packages it
//! imports: document symbols, definitions, references, hover and completions.
//!
//! It reads names as written and does no type checking. Where that isn't
//! enough to tell two declarations apart, such as a bare variant two enums
//! have, it answers nothing rather than guess.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::syntax::tree::{
    NodeKind, SyntaxElement, SyntaxNode, SyntaxToken, SyntaxTree, TokenKind,
};

/// Words the grammar gives a meaning, offered as completions. Some of them
/// are names elsewhere.
const KEYWORDS: [&str; 59] = [
    "all",
    "and",
    "any",
    "bind",
    "bundle",
    "by",
    "capability",
    "count",
    "decide",
    "decimal",
    "decreases",
    "else",
    "ensures",
    "enum",
    "event",
    "example",
    "false",
    "fn",
    "fold",
    "for",
    "from",
    "group",
    "helper",
    "if",
    "implies",
    "import",
    "in",
    "indices",
    "init",
    "intent",
    "invariant",
    "length",
    "let",
    "machine",
    "match",
    "needs",
    "next",
    "not",
    "open",
    "or",
    "otherwise",
    "provider",
    "pub",
    "record",
    "requires",
    "result",
    "runtime",
    "slice",
    "sort",
    "spec",
    "starts_with",
    "state",
    "sum",
    "true",
    "type",
    "until",
    "when",
    "where",
    "with",
];

/// How far a value's type is followed through `let`s and fields.
const TYPE_DEPTH: usize = 16;

/// A range of bytes in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LocationSpan {
    pub path: PathBuf,
    pub range: Range<usize>,
}

/// What a declaration or a binding is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SymbolKind {
    Function,
    SpecFn,
    RuntimeFn,
    RuntimeType,
    Record,
    Field,
    Enum,
    Variant,
    Machine,
    Init,
    Event,
    Observer,
    Invariant,
    Parameter,
    TypeParameter,
    Local,
}

/// A declaration in a file's outline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DocSymbol {
    pub name: String,
    pub kind: SymbolKind,
    /// The whole declaration.
    pub range: Range<usize>,
    /// Its name.
    pub selection_range: Range<usize>,
    pub children: Vec<DocSymbol>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HoverInfo {
    /// Markdown.
    pub contents: String,
    /// The name hovered, in the asked file.
    pub range: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompletionKind {
    Symbol(SymbolKind),
    Package,
    Keyword,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CompletionItem {
    pub label: String,
    pub kind: CompletionKind,
    /// The declaration's signature.
    pub detail: Option<String>,
}

/// One parsed file. `path` is `None` for a file that isn't on disk, such as
/// the standard library's.
#[derive(Debug)]
pub(crate) struct IndexedFile {
    pub path: Option<PathBuf>,
    pub tree: Arc<SyntaxTree>,
}

#[derive(Debug)]
struct IndexedPackage {
    name: String,
    files: Vec<IndexedFile>,
}

/// The trees of a package and of those it imports. For a file that doesn't
/// parse now, give its last tree that did.
#[derive(Debug, Default)]
pub(crate) struct WorkspaceIndex {
    packages: Vec<IndexedPackage>,
}

impl WorkspaceIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a package under the name `import` reaches it by; a root without
    /// a manifest has an empty one.
    pub fn add_package(&mut self, name: impl Into<String>, files: Vec<IndexedFile>) {
        self.packages.push(IndexedPackage {
            name: name.into(),
            files,
        });
    }

    fn locate(&self, path: &Path) -> Option<At> {
        self.packages.iter().enumerate().find_map(|(package, p)| {
            let file = p
                .files
                .iter()
                .position(|f| f.path.as_deref() == Some(path))?;
            Some(At { package, file })
        })
    }

    fn tree(&self, at: At) -> &SyntaxTree {
        &self.packages[at.package].files[at.file].tree
    }

    fn package(&self, name: &str) -> Option<usize> {
        self.packages.iter().position(|p| p.name == name)
    }

    /// Every top-level declaration of a package.
    fn declarations(&self, package: usize) -> impl Iterator<Item = Def<'_>> {
        let files = &self.packages[package].files;
        files.iter().enumerate().flat_map(move |(file, f)| {
            f.tree.root().nodes().filter_map(move |node| {
                Def::declaring(At { package, file }, node, declaration_kind(node.kind())?)
            })
        })
    }

    fn declaration(&self, package: usize, name: &str, kinds: &[SymbolKind]) -> Option<Def<'_>> {
        self.declarations(package)
            .find(|d| d.name.text() == name && kinds.contains(&d.kind))
    }
}

/// A file of the workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct At {
    package: usize,
    file: usize,
}

/// A declaration or binding: what names a symbol, and the node around it.
#[derive(Clone, Copy)]
struct Def<'t> {
    at: At,
    kind: SymbolKind,
    name: SyntaxToken<'t>,
    node: SyntaxNode<'t>,
}

impl<'t> Def<'t> {
    fn declaring(at: At, node: SyntaxNode<'t>, kind: SymbolKind) -> Option<Def<'t>> {
        Some(Def {
            at,
            kind,
            name: name_of(node)?,
            node,
        })
    }

    fn same(&self, other: &Def) -> bool {
        self.at == other.at && self.name.range() == other.name.range()
    }
}

const TYPES: [SymbolKind; 4] = [
    SymbolKind::Record,
    SymbolKind::Enum,
    SymbolKind::RuntimeType,
    SymbolKind::Machine,
];

const CALLABLE: [SymbolKind; 3] = [
    SymbolKind::Function,
    SymbolKind::SpecFn,
    SymbolKind::RuntimeFn,
];

const MEMBERS: [SymbolKind; 3] = [SymbolKind::Init, SymbolKind::Event, SymbolKind::Observer];

fn declaration_kind(kind: NodeKind) -> Option<SymbolKind> {
    Some(match kind {
        NodeKind::Function => SymbolKind::Function,
        NodeKind::SpecFn => SymbolKind::SpecFn,
        NodeKind::RuntimeFn => SymbolKind::RuntimeFn,
        NodeKind::RuntimeType => SymbolKind::RuntimeType,
        NodeKind::Record => SymbolKind::Record,
        NodeKind::Enum => SymbolKind::Enum,
        NodeKind::Machine => SymbolKind::Machine,
        _ => return None,
    })
}

fn member_kind(kind: NodeKind) -> Option<SymbolKind> {
    Some(match kind {
        NodeKind::Init => SymbolKind::Init,
        NodeKind::Event => SymbolKind::Event,
        NodeKind::Observer => SymbolKind::Observer,
        NodeKind::Invariant => SymbolKind::Invariant,
        _ => return None,
    })
}

/// The words directly in `node`, in order.
fn words(node: SyntaxNode<'_>) -> impl Iterator<Item = SyntaxToken<'_>> {
    node.tokens().filter(|t| t.kind() == TokenKind::Word)
}

/// The word of `node` after its word `keyword`.
fn word_after<'t>(node: SyntaxNode<'t>, keyword: &str) -> Option<SyntaxToken<'t>> {
    let mut words = words(node);
    words.find(|w| w.text() == keyword)?;
    words.next()
}

/// The token that names what `node` declares or binds.
fn name_of(node: SyntaxNode<'_>) -> Option<SyntaxToken<'_>> {
    match node.kind() {
        NodeKind::Function | NodeKind::SpecFn | NodeKind::RuntimeFn | NodeKind::Observer => {
            word_after(node, "fn")
        }
        NodeKind::RuntimeType => word_after(node, "type"),
        NodeKind::Record => word_after(node, "record"),
        NodeKind::Enum => word_after(node, "enum"),
        NodeKind::Machine => word_after(node, "machine"),
        NodeKind::Init => word_after(node, "init"),
        NodeKind::Event => word_after(node, "event"),
        NodeKind::Invariant => word_after(node, "invariant"),
        NodeKind::Let => word_after(node, "let"),
        NodeKind::EnumVariant | NodeKind::Field | NodeKind::Param | NodeKind::TypeParam => {
            words(node).next()
        }
        // The label, where written, comes before the name.
        NodeKind::Binding => words(node).last().filter(|w| w.text() != "_"),
        NodeKind::Quantifier | NodeKind::Build => words(node).nth(1),
        _ => None,
    }
}

/// The declaration whose leading words, such as `pub fn`, hold `token`.
fn introduced(at: At, token: SyntaxToken<'_>) -> Option<Def<'_>> {
    let node = token.parent();
    let kind = declaration_kind(node.kind()).or_else(|| member_kind(node.kind()))?;
    Def::declaring(at, node, kind).filter(|d| token.range().end <= d.name.range().start)
}

/// The `label` of `label: value`.
fn label_of(node: SyntaxNode<'_>) -> Option<SyntaxToken<'_>> {
    node.tokens()
        .any(|t| t.text() == ":")
        .then(|| words(node).next())?
}

fn child(node: SyntaxNode<'_>, kind: NodeKind) -> Option<SyntaxNode<'_>> {
    node.nodes().find(|n| n.kind() == kind)
}

fn enclosing(mut node: SyntaxNode<'_>, kind: NodeKind) -> Option<SyntaxNode<'_>> {
    loop {
        if node.kind() == kind {
            return Some(node);
        }
        node = node.parent()?;
    }
}

fn same_node(a: SyntaxNode, b: SyntaxNode) -> bool {
    a.kind() == b.kind() && a.range() == b.range()
}

/// Every word of `tree`, in source order.
fn all_words(tree: &SyntaxTree) -> Vec<SyntaxToken<'_>> {
    let mut out = Vec::new();
    let mut pending = vec![SyntaxElement::Node(tree.root())];
    while let Some(element) = pending.pop() {
        match element {
            SyntaxElement::Token(token) if token.kind() == TokenKind::Word => out.push(token),
            SyntaxElement::Token(_) => {}
            SyntaxElement::Node(node) => pending.extend(node.children().rev()),
        }
    }
    out
}

/// The word at `offset`, or the one that ends there.
fn word_at(tree: &SyntaxTree, offset: usize) -> Option<SyntaxToken<'_>> {
    let words = all_words(tree);
    words
        .iter()
        .find(|w| w.range().contains(&offset))
        .or_else(|| words.iter().find(|w| w.range().end == offset))
        .copied()
}

/// The innermost node with `offset` after its start and not after its end.
fn node_at(tree: &SyntaxTree, offset: usize) -> SyntaxNode<'_> {
    let mut node = tree.root();
    while let Some(inner) = node
        .nodes()
        .find(|n| n.range().start < offset && offset <= n.range().end)
    {
        node = inner;
    }
    node
}

// ── Document symbols ────────────────────────────────────────────────────

fn symbol(node: SyntaxNode, kind: SymbolKind, children: Vec<DocSymbol>) -> Option<DocSymbol> {
    let name = name_of(node)?;
    Some(DocSymbol {
        name: name.text().to_string(),
        kind,
        range: node.range(),
        selection_range: name.range(),
        children,
    })
}

fn fields(node: SyntaxNode) -> impl Iterator<Item = DocSymbol> {
    child(node, NodeKind::FieldList)
        .into_iter()
        .flat_map(SyntaxNode::nodes)
        .filter_map(|f| symbol(f, SymbolKind::Field, Vec::new()))
}

/// A file's outline.
pub(crate) fn document_symbols(tree: &SyntaxTree) -> Vec<DocSymbol> {
    tree.root()
        .nodes()
        .filter_map(|node| {
            let kind = declaration_kind(node.kind())?;
            let children = match kind {
                SymbolKind::Record => fields(node).collect(),
                SymbolKind::Enum => node
                    .nodes()
                    .filter(|n| n.kind() == NodeKind::EnumVariant)
                    .filter_map(|v| symbol(v, SymbolKind::Variant, Vec::new()))
                    .collect(),
                SymbolKind::Machine => node
                    .nodes()
                    .flat_map(|member| match member_kind(member.kind()) {
                        Some(kind) => symbol(member, kind, Vec::new()).into_iter().collect(),
                        None => fields(member).collect::<Vec<_>>(),
                    })
                    .collect(),
                _ => Vec::new(),
            };
            symbol(node, kind, children)
        })
        .collect()
}

// ── Resolution ──────────────────────────────────────────────────────────

impl WorkspaceIndex {
    /// What `token`, a word of the file `at`, names.
    fn resolve<'t>(&'t self, at: At, token: SyntaxToken<'t>) -> Option<Def<'t>> {
        let node = token.parent();
        let text = token.text();
        let is = |other: Option<SyntaxToken>| other.is_some_and(|o| o.range() == token.range());
        let here = |kind| Def::declaring(at, node, kind);
        match node.kind() {
            NodeKind::QualifiedName => {
                let mut parts = words(node);
                let head = parts.next()?;
                if is(Some(head)) {
                    return None;
                }
                let package = self.package(head.text())?;
                self.declarations(package)
                    .find(|d| d.name.text() == text && words(d.node).any(|w| w.text() == "pub"))
            }
            NodeKind::Function
            | NodeKind::SpecFn
            | NodeKind::RuntimeFn
            | NodeKind::RuntimeType
            | NodeKind::Record
            | NodeKind::Enum
            | NodeKind::Machine => {
                is(name_of(node)).then(|| here(declaration_kind(node.kind())?))?
            }
            NodeKind::Init | NodeKind::Event | NodeKind::Observer | NodeKind::Invariant => {
                is(name_of(node)).then(|| here(member_kind(node.kind())?))?
            }
            NodeKind::EnumVariant => is(name_of(node)).then(|| here(SymbolKind::Variant))?,
            NodeKind::Field => is(name_of(node)).then(|| here(SymbolKind::Field))?,
            NodeKind::Param => {
                let owner = node.parent()?.parent()?;
                let kind = if owner.kind() == NodeKind::EnumVariant {
                    SymbolKind::Field
                } else {
                    SymbolKind::Parameter
                };
                is(name_of(node)).then(|| here(kind))?
            }
            NodeKind::TypeParam => is(name_of(node)).then(|| here(SymbolKind::TypeParameter))?,
            NodeKind::Let | NodeKind::Quantifier | NodeKind::Build => {
                is(name_of(node)).then(|| here(SymbolKind::Local))?
            }
            NodeKind::Binding => {
                if is(name_of(node)) {
                    return here(SymbolKind::Local);
                }
                if !is(label_of(node)) {
                    return None;
                }
                let pattern = node.parent()?;
                let variant = self.variant_of(at, pattern, words(pattern).next()?.text())?;
                self.field_of(variant, text)
            }
            NodeKind::Pattern => self.variant_of(at, node, text),
            NodeKind::Fold => {
                let binds = is(word_after(node, "fold")) || is(word_after(node, "from"));
                binds.then_some(Def {
                    at,
                    kind: SymbolKind::Local,
                    name: token,
                    node,
                })
            }
            NodeKind::FieldInit => {
                if !is(words(node).next()) {
                    return None;
                }
                let owner = node.parent()?;
                match owner.kind() {
                    NodeKind::Next => {
                        let machine = enclosing(owner, NodeKind::Machine)?;
                        self.state_field(at, machine, text)
                    }
                    NodeKind::RecordLit => {
                        let record = self.type_of(at, owner, 0)?;
                        self.field_of(record, text)
                    }
                    _ => None,
                }
            }
            NodeKind::Arg => {
                if !is(label_of(node)) {
                    return None;
                }
                let call = node.parent()?.parent()?;
                let callee = match call.kind() {
                    NodeKind::Example => {
                        let name = word_after(call, "example")?;
                        self.declaration(at.package, name.text(), &CALLABLE)?
                    }
                    _ => self.callee(at, call)?,
                };
                self.field_of(callee, text)
            }
            NodeKind::FieldExpr => {
                let base = node.nodes().next()?;
                self.member(at, base, text)
            }
            NodeKind::NameExpr => {
                let parent = node.parent()?;
                let is_callee = parent.kind() == NodeKind::Call
                    && parent.nodes().next().is_some_and(|n| same_node(n, node));
                if is_callee {
                    self.called(at, parent, text)
                } else {
                    self.value(at, node, text)
                }
            }
            NodeKind::Type => {
                if text == "Fed" || words(node).next().is_some_and(|w| w.text() == "Fed") {
                    return self.declaration(at.package, text, &[SymbolKind::Machine]);
                }
                self.type_named(at, node, text)
            }
            NodeKind::Example => is(word_after(node, "example"))
                .then(|| self.declaration(at.package, text, &CALLABLE))?,
            NodeKind::MachineExample => is(word_after(node, "example"))
                .then(|| self.declaration(at.package, text, &[SymbolKind::Machine]))?,
            _ => None,
        }
    }

    /// A type written at `node`: a type parameter around it, or a
    /// declaration of the package.
    fn type_named<'t>(&'t self, at: At, node: SyntaxNode<'t>, name: &str) -> Option<Def<'t>> {
        let mut outer = Some(node);
        while let Some(owner) = outer {
            let param = child(owner, NodeKind::TypeParamList).and_then(|list| {
                list.nodes()
                    .find(|p| name_of(*p).is_some_and(|n| n.text() == name))
            });
            if let Some(param) = param {
                return Def::declaring(at, param, SymbolKind::TypeParameter);
            }
            outer = owner.parent();
        }
        self.declaration(at.package, name, &TYPES)
    }

    /// The declaration a `Type` node names, in the file `at`.
    fn type_at<'t>(&'t self, at: At, ty: SyntaxNode<'t>) -> Option<Def<'t>> {
        if let Some(qualified) = child(ty, NodeKind::QualifiedName) {
            return self.resolve(at, words(qualified).last()?);
        }
        self.type_named(at, ty, words(ty).next()?.text())
    }

    /// The record or enum a value has, where the source says it.
    fn type_of<'t>(&'t self, at: At, expr: SyntaxNode<'t>, depth: usize) -> Option<Def<'t>> {
        if depth > TYPE_DEPTH {
            return None;
        }
        match expr.kind() {
            NodeKind::ParenExpr => self.type_of(at, expr.nodes().next()?, depth + 1),
            NodeKind::RecordLit => {
                let name = expr.nodes().next()?;
                self.declaration_written(at, name)
            }
            NodeKind::Call => {
                let callee = self.callee(at, expr)?;
                match callee.kind {
                    SymbolKind::Variant => self.enum_of(callee),
                    _ => self.type_at(callee.at, child(callee.node, NodeKind::Type)?),
                }
            }
            NodeKind::NameExpr | NodeKind::FieldExpr => {
                let token = match child(expr, NodeKind::QualifiedName) {
                    Some(qualified) => words(qualified).last()?,
                    None => words(expr).last()?,
                };
                if token.text() == "result" {
                    let mut owner = expr;
                    while declaration_kind(owner.kind()).is_none()
                        && member_kind(owner.kind()) != Some(SymbolKind::Observer)
                    {
                        owner = owner.parent()?;
                    }
                    return self.type_at(at, child(owner, NodeKind::Type)?);
                }
                let def = self.resolve(at, token)?;
                match def.node.kind() {
                    NodeKind::Param | NodeKind::Field => {
                        self.type_at(def.at, child(def.node, NodeKind::Type)?)
                    }
                    NodeKind::Let => self.type_of(def.at, def.node.nodes().next()?, depth + 1),
                    NodeKind::EnumVariant => self.enum_of(def),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The declaration a `NameExpr` that names one refers to.
    fn declaration_written<'t>(&'t self, at: At, name: SyntaxNode<'t>) -> Option<Def<'t>> {
        match child(name, NodeKind::QualifiedName) {
            Some(qualified) => self.resolve(at, words(qualified).last()?),
            None => self.declaration(at.package, words(name).next()?.text(), &TYPES),
        }
    }

    fn enum_of<'t>(&'t self, variant: Def<'t>) -> Option<Def<'t>> {
        Def::declaring(variant.at, variant.node.parent()?, SymbolKind::Enum)
    }

    fn variant_in<'t>(&self, owner: Def<'t>, name: &str) -> Option<Def<'t>> {
        let node = owner
            .node
            .nodes()
            .filter(|n| n.kind() == NodeKind::EnumVariant)
            .find(|n| name_of(*n).is_some_and(|t| t.text() == name))?;
        Def::declaring(owner.at, node, SymbolKind::Variant)
    }

    /// A variant written without its enum: of this package, or else a public
    /// one of an imported package. `None` if two have it.
    fn bare_variant(&self, package: usize, name: &str) -> Option<Def<'_>> {
        let find = |p: usize, public: bool| {
            self.declarations(p)
                .filter(move |d| d.kind == SymbolKind::Enum)
                .filter(move |d| !public || words(d.node).any(|w| w.text() == "pub"))
                .filter_map(|d| self.variant_in(d, name))
                .collect::<Vec<_>>()
        };
        let mut found = find(package, false);
        if found.is_empty() {
            found = (0..self.packages.len())
                .filter(|p| *p != package)
                .flat_map(|p| find(p, true))
                .collect();
        }
        match found[..] {
            [one] => Some(one),
            _ => None,
        }
    }

    /// The variant a `match` pattern names, of the matched value's enum
    /// where that is written.
    fn variant_of<'t>(&'t self, at: At, pattern: SyntaxNode<'t>, name: &str) -> Option<Def<'t>> {
        let matched = enclosing(pattern, NodeKind::Match).and_then(|m| m.nodes().next());
        matched
            .and_then(|value| self.type_of(at, value, 0))
            .filter(|d| d.kind == SymbolKind::Enum)
            .and_then(|d| self.variant_in(d, name))
            .or_else(|| self.bare_variant(at.package, name))
    }

    /// A field of a record or of a variant, or a parameter of a function or
    /// a machine's member.
    fn field_of<'t>(&self, owner: Def<'t>, name: &str) -> Option<Def<'t>> {
        let (list, kind) = match owner.kind {
            SymbolKind::Record => (NodeKind::FieldList, SymbolKind::Field),
            SymbolKind::Variant => (NodeKind::ParamList, SymbolKind::Field),
            _ => (NodeKind::ParamList, SymbolKind::Parameter),
        };
        let node = child(owner.node, list)?
            .nodes()
            .find(|n| name_of(*n).is_some_and(|t| t.text() == name))?;
        Def::declaring(owner.at, node, kind)
    }

    fn state_field<'t>(&self, at: At, machine: SyntaxNode<'t>, name: &str) -> Option<Def<'t>> {
        let node = child(child(machine, NodeKind::State)?, NodeKind::FieldList)?
            .nodes()
            .find(|n| name_of(*n).is_some_and(|t| t.text() == name))?;
        Def::declaring(at, node, SymbolKind::Field)
    }

    fn machine_member<'t>(
        &self,
        at: At,
        machine: SyntaxNode<'t>,
        name: &str,
        kinds: &[SymbolKind],
    ) -> Option<Def<'t>> {
        machine.nodes().find_map(|node| {
            let kind = member_kind(node.kind()).filter(|k| kinds.contains(k))?;
            Def::declaring(at, node, kind).filter(|d| d.name.text() == name)
        })
    }

    /// `base.name`: a variant, a machine's member or a record's field.
    fn member<'t>(&'t self, at: At, base: SyntaxNode<'t>, name: &str) -> Option<Def<'t>> {
        if base.kind() == NodeKind::NameExpr {
            let local = words(base)
                .next()
                .and_then(|w| self.local(at, base, w.text()));
            if local.is_none() {
                match self.declaration_written(at, base) {
                    Some(owner) if owner.kind == SymbolKind::Enum => {
                        return self.variant_in(owner, name);
                    }
                    Some(owner) if owner.kind == SymbolKind::Machine => {
                        return self.machine_member(owner.at, owner.node, name, &MEMBERS);
                    }
                    _ => {}
                }
            }
        }
        if let Some(record) = self.type_of(at, base, 0) {
            return self.field_of(record, name);
        }
        // The value's type isn't written: the only record with such a field.
        let mut found = self
            .declarations(at.package)
            .filter(|d| d.kind == SymbolKind::Record)
            .filter_map(|d| self.field_of(d, name));
        found.next().filter(|_| found.next().is_none())
    }

    /// What `call` calls.
    fn callee<'t>(&'t self, at: At, call: SyntaxNode<'t>) -> Option<Def<'t>> {
        let callee = call.nodes().next()?;
        let token = match child(callee, NodeKind::QualifiedName) {
            Some(qualified) => words(qualified).last()?,
            None => words(callee).last()?,
        };
        self.resolve(at, token)
    }

    /// The name `call` calls, written bare.
    fn called<'t>(&'t self, at: At, call: SyntaxNode<'t>, name: &str) -> Option<Def<'t>> {
        let parent = call.parent()?;
        // The event of a `fold` over a machine, and the steps of its example.
        let machine = match parent.kind() {
            NodeKind::Fold => parent
                .nodes()
                .filter(|n| n.kind() == NodeKind::Call)
                .filter_map(|n| child(n, NodeKind::FieldExpr)?.nodes().next())
                .find_map(|n| self.declaration_written(at, n)),
            NodeKind::MachineExample => self.example_machine(at, parent),
            _ => None,
        };
        if let Some(found) = machine.and_then(|m| self.machine_member(m.at, m.node, name, &MEMBERS))
        {
            return Some(found);
        }
        enclosing(call, NodeKind::Machine)
            .and_then(|m| self.machine_member(at, m, name, &[SymbolKind::Observer]))
            .or_else(|| self.declaration(at.package, name, &CALLABLE))
            .or_else(|| self.bare_variant(at.package, name))
    }

    fn example_machine<'t>(&'t self, at: At, example: SyntaxNode<'t>) -> Option<Def<'t>> {
        let name = word_after(example, "example")?;
        self.declaration(at.package, name.text(), &[SymbolKind::Machine])
    }

    /// A name an expression reads.
    fn value<'t>(&'t self, at: At, node: SyntaxNode<'t>, name: &str) -> Option<Def<'t>> {
        self.local(at, node, name)
            .or_else(|| {
                let example = enclosing(node, NodeKind::MachineExample)?;
                let machine = self.example_machine(at, example)?;
                self.state_field(machine.at, machine.node, name)
            })
            .or_else(|| self.bare_variant(at.package, name))
            .or_else(|| self.declaration(at.package, name, &TYPES))
            .or_else(|| self.declaration(at.package, name, &CALLABLE))
    }

    /// The binding of `name` in scope at `node`.
    fn local<'t>(&'t self, at: At, node: SyntaxNode<'t>, name: &str) -> Option<Def<'t>> {
        self.scope(at, node, node.range().start)
            .into_iter()
            .find(|d| d.name.text() == name)
    }

    /// The bindings and state fields a name at byte `offset` inside `node`
    /// can read, the innermost first.
    fn scope<'t>(&self, at: At, node: SyntaxNode<'t>, offset: usize) -> Vec<Def<'t>> {
        let mut out = Vec::new();
        // The child of `owner` the walk came from, or the offset itself.
        let mut from = offset;
        let mut owner = Some(node);
        while let Some(node) = owner {
            let binding = |n: SyntaxNode<'t>, kind| Def::declaring(at, n, kind);
            // A `let` is read after it, in the node that holds it. One that
            // ends at the offset counts: a new line may be being typed.
            out.extend(
                node.nodes()
                    .rev()
                    .filter(|n| n.kind() == NodeKind::Let && n.range().end <= offset)
                    .filter_map(|n| binding(n, SymbolKind::Local)),
            );
            match node.kind() {
                NodeKind::Quantifier | NodeKind::Build => {
                    let after_range = node.nodes().next().is_some_and(|r| r.range().end < from);
                    if after_range {
                        out.extend(binding(node, SymbolKind::Local));
                    }
                }
                NodeKind::Fold => {
                    let colon = node.tokens().find(|t| t.text() == ":");
                    if colon.is_some_and(|c| c.range().start < from) {
                        for keyword in ["fold", "from"] {
                            // `from Machine.init(…)` names no state.
                            let name = word_after(node, keyword);
                            out.extend(name.map(|name| Def {
                                at,
                                kind: SymbolKind::Local,
                                name,
                                node,
                            }));
                        }
                    }
                }
                NodeKind::MatchArm => {
                    let pattern = child(node, NodeKind::Pattern);
                    out.extend(
                        pattern
                            .into_iter()
                            .flat_map(SyntaxNode::nodes)
                            .filter_map(|b| binding(b, SymbolKind::Local)),
                    );
                }
                NodeKind::Function
                | NodeKind::SpecFn
                | NodeKind::RuntimeFn
                | NodeKind::Init
                | NodeKind::Event
                | NodeKind::Observer => {
                    out.extend(
                        child(node, NodeKind::ParamList)
                            .into_iter()
                            .flat_map(SyntaxNode::nodes)
                            .filter_map(|p| binding(p, SymbolKind::Parameter)),
                    );
                }
                NodeKind::Machine => {
                    out.extend(
                        child(node, NodeKind::State)
                            .and_then(|s| child(s, NodeKind::FieldList))
                            .into_iter()
                            .flat_map(SyntaxNode::nodes)
                            .filter_map(|f| binding(f, SymbolKind::Field)),
                    );
                }
                _ => {}
            }
            from = node.range().start;
            owner = node.parent();
        }
        out
    }

    fn resolve_at(&self, file: &Path, offset: usize) -> Option<(Def<'_>, SyntaxToken<'_>)> {
        let at = self.locate(file)?;
        let token = word_at(self.tree(at), offset)?;
        let def = self.resolve(at, token).or_else(|| introduced(at, token))?;
        Some((def, token))
    }

    fn location(&self, at: At, range: Range<usize>) -> Option<LocationSpan> {
        let path = self.packages[at.package].files[at.file].path.clone()?;
        Some(LocationSpan { path, range })
    }
}

/// Where the name at `byte_offset` of `file` is declared; `None` too for a
/// declaration in a file that isn't on disk.
pub(crate) fn definition(
    workspace: &WorkspaceIndex,
    file: &Path,
    byte_offset: usize,
) -> Option<LocationSpan> {
    let (def, _) = workspace.resolve_at(file, byte_offset)?;
    workspace.location(def.at, def.name.range())
}

/// Every place on disk that names what `byte_offset` of `file` names.
pub(crate) fn references(
    workspace: &WorkspaceIndex,
    file: &Path,
    byte_offset: usize,
    include_declaration: bool,
) -> Vec<LocationSpan> {
    let Some((target, _)) = workspace.resolve_at(file, byte_offset) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (package, p) in workspace.packages.iter().enumerate() {
        for (file, f) in p.files.iter().enumerate() {
            let at = At { package, file };
            for token in all_words(&f.tree) {
                if token.text() != target.name.text() {
                    continue;
                }
                let declares = at == target.at && token.range() == target.name.range();
                if (declares && !include_declaration)
                    || !workspace
                        .resolve(at, token)
                        .is_some_and(|d| d.same(&target))
                {
                    continue;
                }
                out.extend(workspace.location(at, token.range()));
            }
        }
    }
    out
}

// ── Hover ───────────────────────────────────────────────────────────────

/// A declaration without its clauses and body.
fn signature(def: &Def) -> String {
    let node = def.node;
    let text = match def.kind {
        SymbolKind::Function
        | SymbolKind::SpecFn
        | SymbolKind::RuntimeFn
        | SymbolKind::Init
        | SymbolKind::Event
        | SymbolKind::Observer => {
            let start = node.range().start;
            let end = node
                .nodes()
                .find(|n| {
                    n.kind().is_clause() || matches!(n.kind(), NodeKind::Block | NodeKind::Decide)
                })
                .map_or(node.range().end, |n| n.range().start);
            let head = &node.text()[..end - start];
            // An init or event has no `Block` node around its `{`.
            head.trim_end().trim_end_matches('{')
        }
        SymbolKind::Machine => return format!("machine {}", def.name.text()),
        SymbolKind::Variant => {
            let owner = node.parent().and_then(name_of);
            return match owner {
                Some(owner) => format!("{}.{}", owner.text(), node.text()),
                None => node.text().to_string(),
            };
        }
        SymbolKind::Local => match node.kind() {
            NodeKind::Let => node.text(),
            _ => def.name.text(),
        },
        _ => node.text(),
    };
    text.trim_end().to_string()
}

/// The `///` lines right above `node`.
fn documentation(node: SyntaxNode) -> String {
    let mut first = node;
    let token = loop {
        match first.children().next() {
            Some(SyntaxElement::Token(token)) => break token,
            Some(SyntaxElement::Node(inner)) => first = inner,
            None => return String::new(),
        }
    };
    let mut lines = Vec::new();
    let mut breaks = 0;
    let mut before = token.previous();
    while let Some(token) = before {
        match token.kind() {
            TokenKind::Whitespace => {}
            TokenKind::Newline if breaks == 0 => breaks = 1,
            TokenKind::DocComment => {
                let line = token.text().trim_start_matches('/');
                lines.push(line.strip_prefix(' ').unwrap_or(line));
                breaks = 0;
            }
            TokenKind::Comment => breaks = 0,
            _ => break,
        }
        before = token.previous();
    }
    lines.reverse();
    lines.join("\n")
}

/// The declaration at `byte_offset` of `file`, as Markdown. `standing` is
/// what the caller knows of its verification.
pub(crate) fn hover(
    workspace: &WorkspaceIndex,
    file: &Path,
    byte_offset: usize,
    standing: Option<&str>,
) -> Option<HoverInfo> {
    let (def, token) = workspace.resolve_at(file, byte_offset)?;
    let mut contents = format!("```accord\n{}\n```", signature(&def));
    let docs = documentation(def.node);
    if !docs.is_empty() {
        contents.push_str("\n\n");
        contents.push_str(&docs);
    }
    // A machine's `intent` and invariants are its contract.
    let clauses: Vec<&str> = def
        .node
        .nodes()
        .filter(|n| n.kind().is_clause() || n.kind() == NodeKind::Invariant)
        .map(SyntaxNode::text)
        .collect();
    if !clauses.is_empty() {
        contents.push_str(&format!("\n\n```accord\n{}\n```", clauses.join("\n")));
    }
    if let Some(standing) = standing {
        contents.push_str(&format!("\n\n*{standing}*"));
    }
    Some(HoverInfo {
        contents,
        range: token.range(),
    })
}

// ── Completions ─────────────────────────────────────────────────────────

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The names before the `.`s that lead to the word being typed, outermost
/// first; empty when no `.` does.
fn qualifiers(before: &str) -> Vec<&str> {
    let mut rest = before.trim_end_matches(is_word);
    let mut out = Vec::new();
    while let Some(head) = rest.strip_suffix('.') {
        rest = head.trim_end_matches(is_word);
        out.push(&head[rest.len()..]);
    }
    out.reverse();
    out
}

/// Where `offset` of `new` is in `old`, the two differing by an edit.
pub(crate) fn old_offset(old: &str, new: &str, offset: usize) -> usize {
    let same =
        |pairs: &mut dyn Iterator<Item = (u8, u8)>| pairs.take_while(|(a, b)| a == b).count();
    let prefix = same(&mut old.bytes().zip(new.bytes()));
    if offset <= prefix {
        return offset;
    }
    let suffix = same(&mut old.bytes().rev().zip(new.bytes().rev()));
    let left = new.len() - offset;
    if left <= suffix {
        old.len() - left
    } else {
        prefix
    }
}

fn item(def: &Def) -> CompletionItem {
    CompletionItem {
        label: def.name.text().to_string(),
        kind: CompletionKind::Symbol(def.kind),
        detail: Some(signature(def)),
    }
}

impl WorkspaceIndex {
    /// What may follow `names.`.
    fn after_dot<'t>(&'t self, at: At, offset: usize, names: &[&str]) -> Vec<Def<'t>> {
        let Some((first, mut rest)) = names.split_first() else {
            return Vec::new();
        };
        let scope = self.scope(at, node_at(self.tree(at), offset), offset);
        let local = scope.into_iter().find(|d| d.name.text() == *first);
        let mut owner = match local {
            Some(local) => child(local.node, NodeKind::Type)
                .and_then(|ty| self.type_at(local.at, ty))
                .or_else(|| self.type_of(local.at, local.node.nodes().next()?, 0)),
            None => match self.package(first) {
                Some(package) if !first.is_empty() => {
                    let public = |d: &Def| words(d.node).any(|w| w.text() == "pub");
                    let Some((name, tail)) = rest.split_first() else {
                        return self.declarations(package).filter(public).collect();
                    };
                    rest = tail;
                    self.declarations(package)
                        .find(|d| d.name.text() == *name && public(d))
                }
                _ => self.declaration(at.package, first, &TYPES),
            },
        };
        for name in rest {
            owner = owner
                .and_then(|o| self.field_of(o, name))
                .and_then(|f| self.type_at(f.at, child(f.node, NodeKind::Type)?));
        }
        let Some(owner) = owner else {
            return Vec::new();
        };
        let nodes: Vec<SyntaxNode> = match owner.kind {
            SymbolKind::Record => child(owner.node, NodeKind::FieldList)
                .into_iter()
                .flat_map(SyntaxNode::nodes)
                .collect(),
            _ => owner.node.nodes().collect(),
        };
        nodes
            .into_iter()
            .filter_map(|node| {
                let kind = match (owner.kind, node.kind()) {
                    (SymbolKind::Record, NodeKind::Field) => SymbolKind::Field,
                    (SymbolKind::Enum, NodeKind::EnumVariant) => SymbolKind::Variant,
                    (SymbolKind::Machine, kind) => {
                        member_kind(kind).filter(|k| MEMBERS.contains(k))?
                    }
                    _ => return None,
                };
                Def::declaring(owner.at, node, kind)
            })
            .collect()
    }
}

/// What may be typed at `byte_offset` of `source`, the file's current text.
/// The workspace's tree for `file` may be older, from before an edit that
/// doesn't parse.
pub(crate) fn completions(
    workspace: &WorkspaceIndex,
    file: &Path,
    byte_offset: usize,
    source: &str,
) -> Vec<CompletionItem> {
    let Some(at) = workspace.locate(file) else {
        return Vec::new();
    };
    let mut offset = byte_offset.min(source.len());
    while !source.is_char_boundary(offset) {
        offset -= 1;
    }
    let tree = workspace.tree(at);
    let old = old_offset(&tree.text(), source, offset);
    let names = qualifiers(&source[..offset]);
    if !names.is_empty() {
        return workspace
            .after_dot(at, old, &names)
            .iter()
            .map(item)
            .collect();
    }
    let node = node_at(tree, old);
    let mut defs = workspace.scope(at, node, old);
    if let Some(machine) = enclosing(node, NodeKind::Machine) {
        defs.extend(machine.nodes().filter_map(|n| {
            let kind = member_kind(n.kind()).filter(|k| *k == SymbolKind::Observer)?;
            Def::declaring(at, n, kind)
        }));
    }
    defs.extend(workspace.declarations(at.package));
    let mut out: Vec<CompletionItem> = Vec::new();
    for def in &defs {
        // The innermost binding of a name hides the others.
        if !out.iter().any(|i| i.label == def.name.text()) {
            out.push(item(def));
        }
    }
    let imports = source.lines().filter_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some("import")).then(|| words.next())?
    });
    out.extend(imports.map(|name| CompletionItem {
        label: name.to_string(),
        kind: CompletionKind::Package,
        detail: None,
    }));
    out.extend(KEYWORDS.iter().map(|word| CompletionItem {
        label: (*word).to_string(),
        kind: CompletionKind::Keyword,
        detail: None,
    }));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::tree::parse_tree;

    const SHOP: &str = "/// An item.
pub record Item { price: i64 }
pub enum State { Open, Shut }
pub fn cost(item: Item) -> i64
    requires item.price >= 0
{ let p = item.price p }
";
    const APP: &str = "import shop
fn total(x: shop.Item, xs: List<i64>) -> i64 {
    let y = shop.cost(item: x)
    y + sum v in xs: v
}
fn opened(s: shop.State) -> Bool { s == shop.State.Open }
machine Till {
    state { n: i64 }
    init zero() { next { n: 0 } }
    event add(by: i64) { next { n: n + by } }
}
";

    fn file(path: &str, source: &str) -> IndexedFile {
        IndexedFile {
            path: Some(PathBuf::from(path)),
            tree: Arc::new(parse_tree(source).expect("parses")),
        }
    }

    fn workspace() -> WorkspaceIndex {
        let mut workspace = WorkspaceIndex::new();
        workspace.add_package("app", vec![file("app.accord", APP)]);
        workspace.add_package("shop", vec![file("shop.accord", SHOP)]);
        workspace
    }

    /// The offset of `part` within the first `around` of `source`.
    fn offset(source: &str, around: &str, part: &str) -> usize {
        let start = source.find(around).expect("present");
        start + around.find(part).expect("part of it")
    }

    fn defined(around: &str, part: &str) -> Option<(String, usize)> {
        let at = offset(APP, around, part);
        let found = definition(&workspace(), Path::new("app.accord"), at)?;
        Some((found.path.display().to_string(), found.range.start))
    }

    #[test]
    fn definitions_cross_packages_and_respect_scope() {
        let shop = |around, part| Some(("shop.accord".to_string(), offset(SHOP, around, part)));
        let app = |around, part| Some(("app.accord".to_string(), offset(APP, around, part)));
        assert_eq!(defined("shop.cost", "cost"), shop("fn cost", "cost"));
        assert_eq!(defined("shop.Item", "Item"), shop("record Item", "Item"));
        assert_eq!(defined("cost(item: x", "item"), shop("(item:", "item"));
        assert_eq!(defined("item: x)", "x"), app("total(x", "x"));
        assert_eq!(defined("xs: v", "v"), app("sum v", "v"));
        assert_eq!(defined("State.Open", "Open"), shop("Open,", "Open"));
        assert_eq!(defined("n + by", "n"), app("{ n: i64", "n"));
        assert_eq!(defined("n + by", "by"), app("add(by", "by"));
    }

    #[test]
    fn references_hover_and_symbols() {
        let workspace = workspace();
        let shop = Path::new("shop.accord");
        let price = offset(SHOP, "price: i64", "price");
        assert_eq!(references(&workspace, shop, price, true).len(), 3);
        assert_eq!(references(&workspace, shop, price, false).len(), 2);
        let cost = offset(SHOP, "fn cost", "cost");
        let info = hover(&workspace, shop, cost, Some("verified")).expect("hovers");
        assert_eq!(
            info.contents,
            "```accord\npub fn cost(item: Item) -> i64\n```\n\n```accord\nrequires item.price >= 0\n```\n\n*verified*"
        );
        let item = offset(SHOP, "record Item", "Item");
        let info = hover(&workspace, shop, item, None).expect("hovers");
        assert!(info.contents.ends_with("An item."), "{}", info.contents);
        let keyword = offset(SHOP, "pub record Item", "record");
        let info = hover(&workspace, shop, keyword, None).expect("hovers");
        assert!(info.contents.contains("record Item"), "{}", info.contents);
        assert_eq!(&SHOP[info.range], "record");
        let outline = document_symbols(&parse_tree(APP).expect("parses"));
        let till: Vec<&str> = outline[2]
            .children
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(till, ["n", "zero", "add"]);
    }

    #[test]
    fn completions_work_in_a_broken_buffer() {
        let workspace = workspace();
        let complete = |typed: &str| {
            let source = APP.replace("y + sum", &format!("{typed}\n    y + sum"));
            let at = offset(&source, typed, typed) + typed.len();
            completions(&workspace, Path::new("app.accord"), at, &source)
                .into_iter()
                .map(|i| i.label)
                .collect::<Vec<_>>()
        };
        assert_eq!(complete("shop."), ["Item", "State", "cost"]);
        assert_eq!(complete("shop.State."), ["Open", "Shut"]);
        assert_eq!(complete("Till."), ["zero", "add"]);
        assert_eq!(complete("x."), ["price"]);
        let names = complete("let z = ");
        for name in ["y", "x", "xs", "total", "shop", "match"] {
            assert!(names.iter().any(|n| n == name), "{name}: {names:?}");
        }
        for offset in 0..APP.len() + 2 {
            completions(&workspace, Path::new("app.accord"), offset, "é(.");
            hover(&workspace, Path::new("app.accord"), offset, None);
        }
    }
}
