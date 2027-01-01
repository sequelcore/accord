//! The lossless syntax tree: every byte of a file, comments and spacing
//! included, under nodes that name its grammar. The parser reports each node
//! as it reads it, so a file has a tree exactly when it parses, and nothing
//! here decides what the grammar is but a machine's members.
//!
//! A node runs from its first token to its last. White space, line breaks
//! and comments outside those, such as a comment above a declaration, are
//! children of the node around them, in source order; those at the ends of a
//! file are the [`NodeKind::File`]'s.

use std::collections::HashMap;
use std::ops::Range;

use super::parser::{Node, Parser, parse_with_nodes};
use super::token::{Lexeme, Token, Trivia, lossless};
use crate::Diagnostic;

/// A piece of Accord's grammar. Punctuation and words a kind's syntax fixes
/// are its tokens; what can vary is in its nodes, but for a declared or bound
/// name, which is a [`TokenKind::Word`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum NodeKind {
    /// The whole source: imports, then declarations and examples.
    File,
    /// `import name`.
    Import,
    /// `package.declaration`, written where a name goes.
    QualifiedName,

    // Declarations, each from its `pub` where it has one.
    Function,
    SpecFn,
    RuntimeFn,
    RuntimeType,
    Record,
    Enum,
    /// `Name(field: Type, …) = "value"`, its fields a [`NodeKind::ParamList`].
    EnumVariant,
    Machine,
    /// `example f(…) == value`: the name, an [`NodeKind::ArgList`] and the value.
    Example,
    /// `example Machine`, a [`NodeKind::Call`] per step, then `gives condition`.
    MachineExample,
    /// `capability Name { … }`, an [`NodeKind::Operation`] each.
    Capability,
    /// `provider Name(state: Type) for Capability needs { … } / { … } { … }`.
    Provider,
    /// A `fn` of a capability, with no body, or of a provider.
    Operation,
    /// `needs { Tls, … }`.
    Needs,
    /// `bundle Name { … }`, a [`NodeKind::ProviderBinding`] each.
    Bundle,
    /// `Capability = Provider`, its first state an [`NodeKind::ArgList`].
    ProviderBinding,
    /// `bind main` and a [`NodeKind::With`].
    Bind,
    /// `with Bundle, …` or `with { Capability = Provider, … }`.
    With,

    // A machine's members.
    /// `state` and a [`NodeKind::FieldList`].
    State,
    Init,
    Event,
    /// A `fn` of a machine.
    Observer,
    /// `invariant name: condition`, or `helper invariant …`.
    Invariant,

    // Parts of a signature.
    /// `<T, K: Ord>`.
    TypeParamList,
    TypeParam,
    /// `(name: Type, …)`.
    ParamList,
    Param,
    /// `{ name: Type, … }`.
    FieldList,
    Field,
    /// A type, each of its arguments a type inside it.
    Type,
    /// `/ { stdin, … }`, the `/` included.
    EffectList,

    // Clauses.
    Intent,
    Requires,
    Ensures,
    OpenWhen,
    Decreases,

    // Bodies.
    /// `{ … }`: any [`NodeKind::Let`]s, then a value or a [`NodeKind::Next`].
    Block,
    /// `let name = value`, without the rest of its block.
    Let,
    /// `next { … }`, its fields each a [`NodeKind::FieldInit`].
    Next,
    Decide,
    /// `| condition => result`; an init's or event's result may be `let`s and
    /// a `next` or `if`, each a child.
    DecideRow,

    // Expressions.
    /// `if … { … } else …`, ending in a block or an [`NodeKind::ElseIf`].
    If,
    /// The `if` after an `else`; the `else` is the parent's token.
    ElseIf,
    Match,
    /// `| Pattern => result`.
    MatchArm,
    /// A variant and the names for its fields, each a [`NodeKind::Binding`].
    Pattern,
    Binding,
    /// `fold item in items from …`: its start, event or step a [`NodeKind::Call`].
    Fold,
    /// `all`, `any` or `count`.
    Quantifier,
    /// `for`, `sum`, `group` or `sort`.
    Build,
    /// A call or a variant with fields: what is called, then an
    /// [`NodeKind::ArgList`]. `length(…)`, `indices(…)` and the other
    /// built-in operations are calls too.
    Call,
    ArgList,
    /// `value` or `label: value`.
    Arg,
    ListLit,
    /// `Name { field: value, … }`.
    RecordLit,
    FieldInit,
    ParenExpr,
    BinaryExpr,
    UnaryExpr,
    /// `value.field` or `Type.Variant`, which only the checker tells apart.
    FieldExpr,
    IndexExpr,
    /// A name, `result` or the word of a built-in operation.
    NameExpr,
    /// A number, a string, `true` or `false`.
    Literal,
}

impl NodeKind {
    /// Whether it is a clause of a function, an init or an event.
    pub fn is_clause(self) -> bool {
        matches!(
            self,
            Self::Intent | Self::Requires | Self::Ensures | Self::OpenWhen | Self::Decreases
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TokenKind {
    /// A name or a keyword; many keywords are names elsewhere.
    Word,
    /// A word that starts with a digit.
    Number,
    /// A string, quotes and escapes as written.
    String,
    Symbol,
    /// White space within a line.
    Whitespace,
    /// One line break, `\n` or `\r\n`.
    Newline,
    /// `// …`, without its line break.
    Comment,
    /// `/// …`, without its line break.
    DocComment,
}

impl TokenKind {
    /// Whether it carries no meaning: spacing or a comment.
    pub fn is_trivia(self) -> bool {
        matches!(
            self,
            Self::Whitespace | Self::Newline | Self::Comment | Self::DocComment
        )
    }

    fn of(lexeme: &Lexeme) -> Self {
        match lexeme {
            Lexeme::Token(Token::Word(word)) if word.starts_with(|c: char| c.is_ascii_digit()) => {
                Self::Number
            }
            Lexeme::Token(Token::Word(_)) => Self::Word,
            Lexeme::Token(Token::Sym(_)) => Self::Symbol,
            Lexeme::Token(Token::Str(..)) => Self::String,
            Lexeme::Trivia(Trivia::Whitespace) => Self::Whitespace,
            Lexeme::Trivia(Trivia::Newline) => Self::Newline,
            Lexeme::Trivia(Trivia::Comment) => Self::Comment,
            Lexeme::Trivia(Trivia::DocComment) => Self::DocComment,
        }
    }
}

/// A file's tree. Its first node is the root.
#[derive(Debug)]
pub(crate) struct SyntaxTree {
    source: String,
    nodes: Vec<NodeData>,
    tokens: Vec<TokenData>,
}

#[derive(Debug)]
struct NodeData {
    kind: NodeKind,
    range: Range<usize>,
    parent: Option<usize>,
    children: Vec<Child>,
}

#[derive(Debug)]
struct TokenData {
    kind: TokenKind,
    range: Range<usize>,
    parent: usize,
}

/// A child, by its index among the tree's nodes or tokens.
#[derive(Clone, Copy, Debug)]
enum Child {
    Node(usize),
    Token(usize),
}

/// A node of a [`SyntaxTree`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct SyntaxNode<'t> {
    tree: &'t SyntaxTree,
    index: usize,
}

/// A token or a trivium of a [`SyntaxTree`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct SyntaxToken<'t> {
    tree: &'t SyntaxTree,
    index: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum SyntaxElement<'t> {
    Node(SyntaxNode<'t>),
    Token(SyntaxToken<'t>),
}

/// The tree of `source`, a file on its own or of a package, or the error the
/// parser gives for it. The packages it imports needn't be known.
pub(crate) fn parse_tree(source: &str) -> Result<SyntaxTree, Diagnostic> {
    let mut spans = Vec::new();
    parse_with_nodes(source, &[], None, Some(&mut spans))?;
    // Outer nodes first. The parser finishes a node after those inside it,
    // so of two over the same bytes the later is the outer.
    spans.reverse();
    spans.sort_by_key(|(_, range)| (range.start, std::cmp::Reverse(range.end)));
    let mut tree = SyntaxTree {
        source: source.to_string(),
        nodes: vec![NodeData {
            kind: NodeKind::File,
            range: 0..source.len(),
            parent: None,
            children: Vec::new(),
        }],
        tokens: Vec::new(),
    };
    let mut spans = spans.into_iter().peekable();
    let mut current = 0;
    for piece in lossless(source)? {
        while let Some(parent) = tree.nodes[current].parent
            && tree.nodes[current].range.end <= piece.start
        {
            current = parent;
        }
        while let Some((kind, range)) = spans.next_if(|(_, range)| range.start == piece.start) {
            debug_assert!(range.end <= tree.nodes[current].range.end, "{kind:?}");
            let index = tree.nodes.len();
            tree.nodes[current].children.push(Child::Node(index));
            tree.nodes.push(NodeData {
                kind,
                range,
                parent: Some(current),
                children: Vec::new(),
            });
            current = index;
        }
        let token = tree.tokens.len();
        tree.nodes[current].children.push(Child::Token(token));
        tree.tokens.push(TokenData {
            kind: TokenKind::of(&piece.lexeme),
            range: piece.start..piece.end,
            parent: current,
        });
    }
    debug_assert!(spans.next().is_none(), "every node starts at a token");
    Ok(tree)
}

impl SyntaxTree {
    /// The [`NodeKind::File`].
    pub fn root(&self) -> SyntaxNode<'_> {
        SyntaxNode {
            tree: self,
            index: 0,
        }
    }

    /// The source, put together from the tree's tokens.
    pub fn text(&self) -> String {
        let mut out = String::with_capacity(self.source.len());
        let mut pending = vec![SyntaxElement::Node(self.root())];
        while let Some(element) = pending.pop() {
            match element {
                SyntaxElement::Token(token) => out.push_str(token.text()),
                SyntaxElement::Node(node) => pending.extend(node.children().rev()),
            }
        }
        out
    }
}

impl<'t> SyntaxNode<'t> {
    fn data(self) -> &'t NodeData {
        &self.tree.nodes[self.index]
    }

    pub fn kind(self) -> NodeKind {
        self.data().kind
    }

    /// Its bytes in the source.
    pub fn range(self) -> Range<usize> {
        self.data().range.clone()
    }

    /// Its source, from its first token to its last.
    pub fn text(self) -> &'t str {
        &self.tree.source[self.range()]
    }

    /// The node around it; `None` for the root.
    pub fn parent(self) -> Option<SyntaxNode<'t>> {
        let tree = self.tree;
        self.data().parent.map(|index| SyntaxNode { tree, index })
    }

    /// Its nodes, tokens and trivia, in source order and with no gap.
    pub fn children(self) -> impl DoubleEndedIterator<Item = SyntaxElement<'t>> {
        let tree = self.tree;
        self.data().children.iter().map(move |child| match *child {
            Child::Node(index) => SyntaxElement::Node(SyntaxNode { tree, index }),
            Child::Token(index) => SyntaxElement::Token(SyntaxToken { tree, index }),
        })
    }

    /// The nodes directly inside it.
    pub fn nodes(self) -> impl DoubleEndedIterator<Item = SyntaxNode<'t>> {
        self.children().filter_map(|child| match child {
            SyntaxElement::Node(node) => Some(node),
            SyntaxElement::Token(_) => None,
        })
    }

    /// The tokens and trivia directly inside it.
    pub fn tokens(self) -> impl DoubleEndedIterator<Item = SyntaxToken<'t>> {
        self.children().filter_map(|child| match child {
            SyntaxElement::Token(token) => Some(token),
            SyntaxElement::Node(_) => None,
        })
    }
}

impl<'t> SyntaxToken<'t> {
    fn data(self) -> &'t TokenData {
        &self.tree.tokens[self.index]
    }

    pub fn kind(self) -> TokenKind {
        self.data().kind
    }

    /// Its bytes in the source.
    pub fn range(self) -> Range<usize> {
        self.data().range.clone()
    }

    /// Its source, exactly.
    pub fn text(self) -> &'t str {
        &self.tree.source[self.range()]
    }

    /// The node directly around it.
    pub fn parent(self) -> SyntaxNode<'t> {
        SyntaxNode {
            tree: self.tree,
            index: self.data().parent,
        }
    }

    /// The token or trivium before it in the file, in whatever node.
    pub fn previous(self) -> Option<SyntaxToken<'t>> {
        let index = self.index.checked_sub(1)?;
        Some(SyntaxToken { index, ..self })
    }

    /// The token or trivium after it in the file, in whatever node.
    pub fn next(self) -> Option<SyntaxToken<'t>> {
        let index = self.index + 1;
        (index < self.tree.tokens.len()).then_some(SyntaxToken { index, ..self })
    }
}

impl<'t> SyntaxElement<'t> {
    /// Its bytes in the source.
    pub fn range(self) -> Range<usize> {
        match self {
            Self::Node(node) => node.range(),
            Self::Token(token) => token.range(),
        }
    }

    /// Its source, exactly.
    pub fn text(self) -> &'t str {
        match self {
            Self::Node(node) => node.text(),
            Self::Token(token) => token.text(),
        }
    }
}

/// The nodes of a machine's members, found again from its tokens and the
/// nodes the shared grammar reported: `machines.rs` reports none of its own.
/// The machine has parsed, so each token here is the one its grammar needs.
struct Members<'p, 'a> {
    parser: &'p mut Parser<'a>,
    /// The end of the longest node that starts at each token.
    ends: HashMap<usize, usize>,
}

impl Parser<'_> {
    /// Reports the members of the machine just parsed, whose word is token
    /// `machine`.
    pub(super) fn finish_members(&mut self, machine: usize) {
        let Some(nodes) = &self.nodes else {
            return;
        };
        let mut ends = HashMap::new();
        for node in nodes.iter().filter(|node| node.start > machine) {
            let end = ends.entry(node.start).or_insert(node.end);
            *end = node.end.max(*end);
        }
        // `machine Name {`, and its intent.
        let mut at = machine + 3;
        let end = self.pos - 1;
        let mut members = Members { parser: self, ends };
        if members.is(at, "intent") {
            at = members.ends[&at];
        }
        while at < end {
            at = members.member(at);
        }
    }
}

impl Members<'_, '_> {
    fn is(&self, at: usize, text: &str) -> bool {
        match &self.parser.tokens[at].0 {
            Token::Word(word) => word == text,
            Token::Sym(sym) => *sym == text,
            Token::Str(..) => false,
        }
    }

    /// Reports tokens `start..end` as a `kind`, and gives `end`.
    fn finish(&mut self, kind: NodeKind, start: usize, end: usize) -> usize {
        self.parser
            .nodes
            .get_or_insert_default()
            .push(Node { kind, start, end });
        end
    }

    /// The member that starts at `start`; each function here gives the token
    /// after what it reports.
    fn member(&mut self, start: usize) -> usize {
        if self.is(start, "state") {
            return self.finish(NodeKind::State, start, self.ends[&(start + 1)]);
        }
        if self.is(start, "helper") || self.is(start, "invariant") {
            // `helper`, then `invariant name:`.
            let condition = start + 3 + usize::from(self.is(start, "helper"));
            return self.finish(NodeKind::Invariant, start, self.ends[&condition]);
        }
        let kind = if self.is(start, "init") {
            NodeKind::Init
        } else if self.is(start, "event") {
            NodeKind::Event
        } else {
            NodeKind::Observer
        };
        // The word and the name, then the rest of the signature and clauses.
        let mut at = start + 2;
        while !self.is(at, "{") && !self.is(at, "decide") {
            at = if self.is(at, "->") {
                at + 1
            } else {
                self.ends[&at]
            };
        }
        let end = if kind == NodeKind::Observer {
            self.ends[&at]
        } else if self.is(at, "decide") {
            let mut row = at + 2;
            while self.is(row, "|") {
                let condition = row + 1;
                let arrow = if self.is(condition, "otherwise") {
                    condition + 1
                } else {
                    self.ends[&condition]
                };
                row = self.step(arrow + 1);
            }
            row + 1
        } else {
            self.block(at)
        };
        self.finish(kind, start, end)
    }

    /// `{ step }`.
    fn block(&mut self, start: usize) -> usize {
        let end = self.step(start + 1) + 1;
        self.finish(NodeKind::Block, start, end)
    }

    /// Any `let`s, then a `next` or an `if`.
    fn step(&mut self, mut start: usize) -> usize {
        while self.is(start, "let") {
            start = self.finish(NodeKind::Let, start, self.ends[&(start + 3)]);
        }
        if self.is(start, "if") {
            return self.conditional(NodeKind::If, start);
        }
        let mut at = start + 2;
        while !self.is(at, "}") {
            at = self.finish(NodeKind::FieldInit, at, self.ends[&(at + 2)]);
            at += usize::from(self.is(at, ","));
        }
        self.finish(NodeKind::Next, start, at + 1)
    }

    fn conditional(&mut self, kind: NodeKind, start: usize) -> usize {
        let otherwise = self.block(self.ends[&(start + 1)]) + 1;
        let end = if self.is(otherwise, "if") {
            self.conditional(NodeKind::ElseIf, otherwise)
        } else {
            self.block(otherwise)
        };
        self.finish(kind, start, end)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Body, parse, parse_file};
    use super::*;
    use std::path::{Path, PathBuf};

    /// Every `.accord` file under `folder`, but installed packages.
    fn files(folder: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).expect("a folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                if path.file_name().is_some_and(|name| name != "node_modules") {
                    files(&path, out);
                }
            } else if path.extension().is_some_and(|e| e == "accord") {
                out.push(path);
            }
        }
    }

    /// Every node of `tree`, outer first and in source order.
    fn all(tree: &SyntaxTree) -> Vec<SyntaxNode<'_>> {
        let mut out = Vec::new();
        let mut pending = vec![tree.root()];
        while let Some(node) = pending.pop() {
            out.push(node);
            pending.extend(node.nodes().rev());
        }
        out
    }

    /// The nodes of `node` as `Kind(…)`, with the text of those with none.
    fn shape(node: SyntaxNode) -> String {
        let inner: Vec<String> = node.nodes().map(shape).collect();
        if inner.is_empty() {
            return format!("{:?} `{}`", node.kind(), node.text());
        }
        format!("{:?}({})", node.kind(), inner.join(", "))
    }

    /// The shape of `fn f() -> T { source }`'s value.
    fn value(source: &str) -> String {
        let tree = parse_tree(&format!("fn f() -> T {{ {source} }}")).expect("parses");
        let block = tree.root().nodes().next().expect("a function");
        let block = block.nodes().last().expect("a body");
        shape(block.nodes().last().expect("a value"))
    }

    #[test]
    fn every_file_that_parses_reads_back_exactly() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut paths = Vec::new();
        files(&root.join("conformance"), &mut paths);
        files(&root.join("site/examples"), &mut paths);
        let mut trees = 0;
        let mut kinds = std::collections::HashSet::new();
        for path in paths {
            let source = std::fs::read_to_string(&path).expect("UTF-8");
            let (tree, program) = (parse_tree(&source), parse_file(&source, &[]));
            assert_eq!(
                tree.as_ref().err(),
                program.as_ref().err(),
                "{}",
                path.display()
            );
            let Ok(tree) = tree else { continue };
            assert_eq!(tree.text(), source, "{}", path.display());
            for ending in ["\r\n", "\r\n\r\n"] {
                let source = source.replace("\r\n", "\n").replace('\n', ending);
                let tree = parse_tree(&source).expect("line endings change nothing");
                assert_eq!(tree.text(), source, "{}", path.display());
            }
            for node in all(&tree) {
                kinds.insert(node.kind());
                let mut at = node.range().start;
                for child in node.children() {
                    assert_eq!(child.range().start, at, "a gap in {}", path.display());
                    at = child.range().end;
                }
                assert_eq!(at, node.range().end, "{}", path.display());
                if node.kind() == NodeKind::File {
                    continue;
                }
                for end in [node.children().next(), node.children().last()] {
                    let trivia =
                        matches!(end, Some(SyntaxElement::Token(t)) if t.kind().is_trivia());
                    assert!(!trivia, "{:?} in {}", node.kind(), path.display());
                }
            }
            trees += 1;
        }
        assert!(trees > 300, "only {trees} files parsed");
        // The corpus reaches the whole grammar.
        assert_eq!(kinds.len(), 66, "{kinds:?}");
    }

    #[test]
    fn nodes_follow_precedence_and_keep_parentheses() {
        assert_eq!(
            value("a + b * (c - 1)"),
            "BinaryExpr(NameExpr `a`, BinaryExpr(NameExpr `b`, ParenExpr(BinaryExpr(NameExpr `c`, Literal `1`))))"
        );
        assert_eq!(
            value("a - b - c"),
            "BinaryExpr(BinaryExpr(NameExpr `a`, NameExpr `b`), NameExpr `c`)"
        );
        assert_eq!(
            value("not not -x.y[0]"),
            "UnaryExpr(UnaryExpr(UnaryExpr(IndexExpr(FieldExpr(NameExpr `x`), Literal `0`))))"
        );
        assert_eq!(
            value("length(E.V(a: [x]))"),
            "Call(NameExpr `length`, ArgList(Arg(Call(FieldExpr(NameExpr `E`), ArgList(Arg(ListLit(NameExpr `x`)))))))"
        );
        assert_eq!(
            value("if a { b } else if c { d } else { e }"),
            "If(NameExpr `a`, Block(NameExpr `b`), ElseIf(NameExpr `c`, Block(NameExpr `d`), Block(NameExpr `e`)))"
        );
    }

    #[test]
    fn a_machines_members_are_nodes() {
        let tree = parse_tree(
            "pub machine M {
    state { event: i32 }
    init start(n: i32) intent \"i\" requires n > 0 { let m = n next { event: m, } }
    event go() decide {
        | event > 1 => if event > 2 { next { event: 0 } } else if event > 1 { next {} } else { next {} }
        | otherwise => let a = 1 next { event: a }
    }
    fn seen() -> Map<Text, i32> { event }
    helper invariant low: event >= 0
    invariant event: event < 9
}
example M
    start(n: 1) // one
    go()
    gives event == 0
",
        )
        .expect("parses");
        let [machine, example] = tree.root().nodes().collect::<Vec<_>>()[..] else {
            panic!("a machine and its example")
        };
        assert!(machine.text().starts_with("pub machine"));
        assert_eq!(
            machine.nodes().map(shape).collect::<Vec<_>>(),
            [
                "State(FieldList(Field(Type `i32`)))",
                "Init(ParamList(Param(Type `i32`)), Intent `intent \"i\"`, Requires(BinaryExpr(NameExpr `n`, Literal `0`)), Block(Let(NameExpr `n`), Next(FieldInit(NameExpr `m`))))",
                "Event(ParamList `()`, Decide(DecideRow(BinaryExpr(NameExpr `event`, Literal `1`), If(BinaryExpr(NameExpr `event`, Literal `2`), Block(Next(FieldInit(Literal `0`))), ElseIf(BinaryExpr(NameExpr `event`, Literal `1`), Block(Next `next {}`), Block(Next `next {}`)))), DecideRow(Let(Literal `1`), Next(FieldInit(NameExpr `a`)))))",
                "Observer(ParamList `()`, Type(Type `Text`, Type `i32`), Block(NameExpr `event`))",
                "Invariant(BinaryExpr(NameExpr `event`, Literal `0`))",
                "Invariant(BinaryExpr(NameExpr `event`, Literal `9`))",
            ]
        );
        assert_eq!(
            shape(example),
            "MachineExample(Call(NameExpr `start`, ArgList(Arg(Literal `1`))), Call(NameExpr `go`, ArgList `()`), BinaryExpr(NameExpr `event`, Literal `0`))"
        );
    }

    #[test]
    fn comments_belong_to_the_node_around_them() {
        let source = "// top\r\n/// doc\r\nfn f() -> Text { // why\r\n    \"//\" }\n//// end";
        let tree = parse_tree(source).expect("parses");
        assert_eq!(tree.text(), source);
        let kinds = |node: SyntaxNode| node.tokens().map(SyntaxToken::kind).collect::<Vec<_>>();
        use TokenKind::{Comment, DocComment, Newline, Symbol, Whitespace};
        assert_eq!(
            kinds(tree.root()),
            [Comment, Newline, DocComment, Newline, Newline, Comment]
        );
        let block = tree.root().nodes().next().and_then(|f| f.nodes().last());
        let block = block.expect("a body");
        assert_eq!(
            kinds(block),
            [
                Symbol, Whitespace, Comment, Newline, Whitespace, Whitespace, Symbol
            ]
        );
        let comment = block.tokens().nth(2).expect("a comment");
        assert_eq!(comment.text(), "// why");
        assert_eq!(comment.parent().kind(), NodeKind::Block);
        assert_eq!(comment.next().map(SyntaxToken::text), Some("\r\n"));
        assert_eq!(comment.previous().map(SyntaxToken::text), Some(" "));
        let first = tree.root().children().next().expect("a comment");
        assert_eq!((first.text(), first.range()), ("// top", 0..6));
        assert_eq!(
            block.parent().map(SyntaxNode::kind),
            Some(NodeKind::Function)
        );
        assert!(tree.root().parent().is_none());
    }

    #[test]
    fn an_imported_name_is_one_node() {
        let tree =
            parse_tree("import shop\nfn f(x: shop.Item) -> i32\n    requires shop.ok(x)\n{ 1 }")
                .expect("parses");
        assert_eq!(
            shape(tree.root()),
            "File(Import `import shop`, Function(ParamList(Param(Type(QualifiedName `shop.Item`))), Type `i32`, Requires(Call(NameExpr(QualifiedName `shop.ok`), ArgList(Arg(NameExpr `x`)))), Block(Literal `1`)))"
        );
        let function = tree.root().nodes().last().expect("a function");
        let clauses = function.nodes().filter(|node| node.kind().is_clause());
        assert_eq!(clauses.count(), 1);
        assert!(
            function
                .tokens()
                .all(|token| token.kind() != TokenKind::Number)
        );
    }

    #[test]
    fn empty_and_broken_files() {
        for source in ["", "\r", " \n\r\n", "// only"] {
            assert_eq!(parse_tree(source).expect("parses").text(), source);
        }
        let error = parse_tree("fn f() -> i32\n{ 1 + }").expect_err("no operand");
        assert_eq!(error.line, 2);
    }

    /// The texts of the clauses, rows and examples of `source`.
    fn texts(source: &str) -> Vec<String> {
        let program = parse(source).expect("parses");
        let mut out = Vec::new();
        for function in &program.functions {
            out.extend(function.clauses.iter().map(|c| c.text.clone()));
            if let Body::Decide(rows, _) = &function.body {
                out.extend(rows.iter().map(|row| row.text.clone()));
            }
        }
        out.extend(program.examples.iter().map(|e| e.text.clone()));
        out.extend(program.machine_examples.iter().map(|e| e.text.clone()));
        let machines = program.machines.iter().flat_map(|m| &m.invariants);
        out.extend(machines.map(|c| c.text.clone()));
        out
    }

    #[test]
    fn displayed_text_is_whole_wherever_lines_break() {
        let source = "fn f(x: Text) -> Text
    requires x != \"http://a\" // no
        and x != \"b\" // nor
decide {
    | x == \"//\" => // to
        \"c\"
    | otherwise => x
}
example f(\"http://x\") == // is
    \"http://x\" // it
machine M {
    state { n: i32 }
    init zero() { next { n: 0 } }
    invariant low: n >= 0
        and n < 9 // both
}
example M
    zero() // first

    gives n == 0
";
        assert_eq!(
            texts(source),
            [
                "requires x != \"http://a\" and x != \"b\"",
                "| x == \"//\" => \"c\"",
                "| otherwise => x",
                "example f(\"http://x\") == \"http://x\"",
                "example M zero() gives n == 0",
                "invariant low: n >= 0 and n < 9",
            ]
        );
        // Two rows on one line are two texts.
        assert_eq!(
            texts("fn f(x: Bool) -> Bool decide { | x => x | otherwise => x }"),
            ["| x => x", "| otherwise => x"]
        );
    }

    #[test]
    fn until_has_one_spelling() {
        let until = |condition: &str| {
            let source = format!(
                "fn f() -> T {{ fold i in items from r = a: step(r: r, i: i) until {condition} }}"
            );
            let program = parse(&source).expect("parses");
            let Body::Expr(crate::syntax::Expr::Fold(fold)) = &program.functions[0].body else {
                panic!("a fold")
            };
            let crate::syntax::Start::State { until_text, .. } = &fold.start else {
                panic!("a state")
            };
            until_text.clone()
        };
        for (written, one) in [
            ("r.n>3", "r.n > 3"),
            ("r . n\n > // three\n 3", "r.n > 3"),
            (
                "not( f(a:r.n ,)==-1)or g[ 0 ]-1<2",
                "not (f(a: r.n) == -1) or g[0] - 1 < 2",
            ),
            ("r==R{a:1,b:[ ]}", "r == R { a: 1, b: [] }"),
            ("r.t==\"a  //b\"", "r.t == \"a  //b\""),
        ] {
            assert_eq!(until(written), one);
            assert_eq!(until(one), one);
        }
        assert_ne!(until("r.t == \"a b\""), until("r.t == \"ab\""));
    }
}
