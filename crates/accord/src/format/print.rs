//! Builds the [`Doc`] of a file from its lossless tree.
//!
//! The document holds every token the tree does, in its order, but for the
//! commas before a closing bracket, which the layout decides. The source's
//! line breaks are read for two things only: to tell a comment that ends a
//! line from one on its own line, and to keep a blank line between items.
//!
//! A comment belongs to the gap between two tokens, and the innermost node
//! around both prints it. So a comment after a node's last token stands
//! outside the node's groups and never breaks them.

use super::doc::{Doc, TableRow, display_width};
use crate::syntax::{NodeKind, SyntaxElement, SyntaxNode, SyntaxToken, SyntaxTree, TokenKind};

/// The document of a whole file.
pub(super) fn file(tree: &SyntaxTree) -> Doc {
    let root = tree.root();
    let mut out = Seq::default();
    let mut above: Option<NodeKind> = None;
    for node in root.nodes() {
        let element = SyntaxElement::Node(node);
        let mut gap = match out.last {
            Some(_) => out.gap_before(element),
            None => file_start(root, Some(element)),
        };
        let separator = match above {
            Some(above) => {
                if !may_touch(above, node.kind()) {
                    gap.ensure_blank();
                }
                Sep::Hard
            }
            None => {
                gap.drop_first_blank();
                Sep::Start
            }
        };
        out.join(gap, separator, print(node));
        out.last = Some(last_token(node));
        above = Some(node.kind());
    }
    let mut gap = match out.last {
        Some(last) => Gap::scan(last.next(), None),
        None => file_start(root, None),
    };
    if out.last.is_none() {
        gap.drop_first_blank();
    }
    out.close(gap);
    out.doc()
}

/// The gap from the start of the file up to `to`.
fn file_start<'t>(root: SyntaxNode<'t>, to: Option<SyntaxElement<'t>>) -> Gap<'t> {
    let first = root.tokens().next();
    Gap::scan(first.filter(|token| token.previous().is_none()), to)
}

/// Whether two neighbours at the top of a file may have no blank line between
/// them: imports, what the runtime provides, and examples, which come in runs.
fn may_touch(above: NodeKind, below: NodeKind) -> bool {
    use NodeKind::{Example, Import, MachineExample, RuntimeFn, RuntimeType};
    let run = |kinds: &[NodeKind]| kinds.contains(&above) && kinds.contains(&below);
    run(&[Import]) || run(&[RuntimeFn, RuntimeType]) || run(&[Example, MachineExample])
}

// ---- Comments and what stands between tokens ----

/// The comments and blank lines between two tokens.
#[derive(Default)]
struct Gap<'t> {
    /// The comment that ends the line of the token before.
    trailing: Option<&'t str>,
    /// Those on lines of their own, each with whether a blank line is above.
    own: Vec<(bool, &'t str)>,
    /// Whether a blank line ends the gap.
    blank: bool,
}

impl<'t> Gap<'t> {
    /// Reads from `from` up to `to`, or to the end of the file. Punctuation
    /// in between, a comma or an arrow, is printed before the gap's comments,
    /// so a comment before it counts as after it.
    fn scan(from: Option<SyntaxToken<'t>>, to: Option<SyntaxElement<'t>>) -> Gap<'t> {
        let mut gap = Gap::default();
        // The start of the file is the start of a line.
        let mut lines = usize::from(from.is_some_and(|token| token.previous().is_none()));
        let end = to.map(|element| element.range().start);
        let mut next = from;
        while let Some(token) = next.filter(|token| Some(token.range().start) != end) {
            match token.kind() {
                TokenKind::Newline => lines += 1,
                TokenKind::Whitespace => {}
                TokenKind::Comment | TokenKind::DocComment => {
                    let text = token.text().trim_end();
                    if lines == 0 && !gap.has_comment() {
                        gap.trailing = Some(text);
                    } else {
                        gap.own.push((lines > 1, text));
                    }
                    lines = 0;
                }
                _ if !gap.has_comment() => lines = 0,
                _ => {}
            }
            next = token.next();
        }
        gap.blank = lines > 1;
        gap
    }

    fn has_comment(&self) -> bool {
        self.trailing.is_some() || !self.own.is_empty()
    }

    /// Adds a blank line above everything in the gap, unless it has one.
    fn ensure_blank(&mut self) {
        if !self.blank && !self.own.iter().any(|(blank, _)| *blank) {
            *self.first_blank() = true;
        }
    }

    /// Drops the blank line right after an opening bracket or the file's
    /// start.
    fn drop_first_blank(&mut self) {
        if self.trailing.is_none() {
            *self.first_blank() = false;
        }
    }

    fn first_blank(&mut self) -> &mut bool {
        match self.own.first_mut() {
            Some((blank, _)) => blank,
            None => &mut self.blank,
        }
    }

    fn without_blanks(mut self) -> Self {
        self.blank = false;
        for (blank, _) in &mut self.own {
            *blank = false;
        }
        self
    }
}

/// What stands between two tokens that have no comment between them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sep {
    None,
    Space,
    Line,
    Soft,
    Hard,
    /// Nothing, where a line has just started.
    Start,
}

impl Sep {
    /// Whether what follows starts a line when the layout is broken.
    fn breaks(self) -> bool {
        !matches!(self, Sep::None | Sep::Space)
    }

    fn doc(self) -> Doc {
        match self {
            Sep::None | Sep::Start => Doc::Nil,
            Sep::Space => Doc::text(" "),
            Sep::Line => Doc::Line,
            Sep::Soft => Doc::SoftLine,
            Sep::Hard => Doc::HardLine,
        }
    }
}

/// Tokens and nodes printed in source order. Each brings the comments
/// between it and the one before it.
#[derive(Default)]
struct Seq<'t> {
    parts: Vec<Doc>,
    /// The last token printed, commas and arrows aside.
    last: Option<SyntaxToken<'t>>,
}

impl<'t> Seq<'t> {
    fn after(last: Option<SyntaxToken<'t>>) -> Self {
        Seq {
            parts: Vec::new(),
            last,
        }
    }

    /// The gap from the last token printed up to `element`.
    fn gap_before(&self, element: SyntaxElement<'t>) -> Gap<'t> {
        let last = self.last.expect("a token is before the gap");
        Gap::scan(last.next(), Some(element))
    }

    /// Text whose comments the next element brings, such as a comma.
    fn text(&mut self, text: &str) {
        self.parts.push(Doc::text(text));
    }

    /// The comment that ends the line.
    fn trail(&mut self, comment: Option<&str>) {
        self.parts.extend(comment.map(Doc::line_suffix));
    }

    /// Adds what `gap` holds, then `doc`. A blank line is kept only where
    /// the two are on different lines.
    fn join(&mut self, gap: Gap, separator: Sep, doc: Doc) {
        let commented = gap.has_comment();
        let blank_line = |blank: bool| {
            (blank && separator.breaks()).then(|| Doc::if_break(Doc::Nil, Doc::HardLine))
        };
        // With no break of its own, what a comment pushes to the next line
        // continues this one.
        let fresh = || {
            if separator.breaks() {
                Doc::FreshLine
            } else {
                Doc::indent(Doc::FreshLine)
            }
        };
        self.trail(gap.trailing);
        self.parts.push(separator.doc());
        for (blank, comment) in gap.own {
            self.parts.push(fresh());
            self.parts.extend(blank_line(blank));
            self.parts.push(Doc::line_suffix(comment));
        }
        if commented {
            self.parts.push(fresh());
        }
        self.parts.extend(blank_line(gap.blank));
        self.parts.push(doc);
    }

    /// Adds `element` printed as `doc`. The first of a sequence brings
    /// nothing: the comments before it belong to the node around.
    fn add_as(&mut self, separator: Sep, element: SyntaxElement<'t>, doc: Doc) {
        if self.last.is_none() {
            self.parts.push(doc);
        } else {
            let gap = self.gap_before(element).without_blanks();
            self.join(gap, separator, doc);
        }
        self.last = Some(end(element));
    }

    fn add(&mut self, separator: Sep, element: SyntaxElement<'t>) {
        self.add_as(separator, element, print_element(element));
    }

    /// Adds one of several items, with the blank line the source has above
    /// it unless it is the `first`.
    fn item(&mut self, separator: Sep, element: SyntaxElement<'t>, doc: Doc, first: bool) {
        let mut gap = self.gap_before(element);
        if first {
            gap.drop_first_blank();
        }
        self.join(gap, separator, doc);
        self.last = Some(end(element));
    }

    /// What `add` adds, one level of indentation deeper.
    fn indented(&mut self, add: impl FnOnce(&mut Seq<'t>)) {
        let mut inner = Seq::after(self.last);
        add(&mut inner);
        self.last = inner.last;
        self.parts.push(Doc::indent(inner.doc()));
    }

    /// The comments that end a bracket's contents, or the file. The break
    /// before the bracket is still to come.
    fn close(&mut self, gap: Gap) {
        self.trail(gap.trailing);
        for (blank, comment) in gap.own {
            self.parts.push(Doc::FreshLine);
            if blank {
                self.parts.push(Doc::HardLine);
            }
            self.parts.push(Doc::line_suffix(comment));
        }
    }

    fn doc(self) -> Doc {
        Doc::concat(self.parts)
    }
}

// ---- Reading the tree ----

/// The last token of `element`.
fn end(element: SyntaxElement) -> SyntaxToken {
    match element {
        SyntaxElement::Token(token) => token,
        SyntaxElement::Node(node) => last_token(node),
    }
}

fn last_token(mut node: SyntaxNode) -> SyntaxToken {
    loop {
        match node.children().next_back().expect("a node holds a token") {
            SyntaxElement::Token(token) => return token,
            SyntaxElement::Node(inner) => node = inner,
        }
    }
}

/// The children of `node` that aren't trivia.
fn parts(node: SyntaxNode) -> Vec<SyntaxElement> {
    node.children()
        .filter(|child| !matches!(child, SyntaxElement::Token(t) if t.kind().is_trivia()))
        .collect()
}

fn is(element: SyntaxElement, text: &str) -> bool {
    matches!(element, SyntaxElement::Token(token) if token.text() == text)
}

fn kind(element: SyntaxElement) -> Option<NodeKind> {
    match element {
        SyntaxElement::Node(node) => Some(node.kind()),
        SyntaxElement::Token(_) => None,
    }
}

/// The columns of an element's tokens, whatever the source's layout: its
/// spacing doesn't count, nor do its commas, as breaking a list adds one.
fn token_width(element: SyntaxElement) -> usize {
    match element {
        SyntaxElement::Token(_) if is(element, ",") => 0,
        SyntaxElement::Token(token) => display_width(token.text()),
        SyntaxElement::Node(node) => parts(node).into_iter().map(token_width).sum(),
    }
}

// ---- Every node ----

fn print_element(element: SyntaxElement) -> Doc {
    match element {
        SyntaxElement::Token(token) => Doc::text(token.text()),
        SyntaxElement::Node(node) => print(node),
    }
}

fn print(node: SyntaxNode) -> Doc {
    match node.kind() {
        NodeKind::File => unreachable!("nothing holds a file"),
        NodeKind::DecideRow | NodeKind::MatchArm => unreachable!("a table prints its rows"),

        NodeKind::Function
        | NodeKind::SpecFn
        | NodeKind::RuntimeFn
        | NodeKind::Observer
        | NodeKind::Operation => function(node, true),
        NodeKind::Init | NodeKind::Event => function(node, false),
        NodeKind::Machine | NodeKind::Capability | NodeKind::Provider => members(node),
        NodeKind::MachineExample => machine_example(node),
        NodeKind::State => state(node),

        NodeKind::Import
        | NodeKind::Bind
        | NodeKind::RuntimeType
        | NodeKind::Intent
        | NodeKind::Requires
        | NodeKind::Ensures
        | NodeKind::OpenWhen
        | NodeKind::Decreases => spaced(node, |_, _| false),
        NodeKind::TypeParam
        | NodeKind::Param
        | NodeKind::Field
        | NodeKind::Binding
        | NodeKind::Arg
        | NodeKind::FieldInit
        | NodeKind::Invariant => spaced(node, |_, after| is(after, ":")),
        NodeKind::TypeParamList | NodeKind::Type => spaced(node, |before, _| !is(before, ",")),
        NodeKind::Record
        | NodeKind::EnumVariant
        | NodeKind::Example
        | NodeKind::ProviderBinding => spaced(node, |_, after| is_list(after)),
        NodeKind::UnaryExpr => spaced(node, |before, _| is(before, "-")),
        NodeKind::QualifiedName
        | NodeKind::NameExpr
        | NodeKind::Literal
        | NodeKind::Call
        | NodeKind::IndexExpr
        | NodeKind::FieldExpr
        | NodeKind::ParenExpr => spaced(node, |_, _| true),

        NodeKind::With if node.nodes().all(|n| n.kind() != NodeKind::ProviderBinding) => {
            spaced(node, |_, after| is(after, ","))
        }
        NodeKind::Enum
        | NodeKind::EffectList
        | NodeKind::Needs
        | NodeKind::Bundle
        | NodeKind::With
        | NodeKind::RecordLit
        | NodeKind::Next
        | NodeKind::Pattern => bracketed(node),
        NodeKind::ParamList | NodeKind::ListLit | NodeKind::ArgList | NodeKind::FieldList => {
            list(&parts(node), List::of(node))
        }

        NodeKind::Let => assignment(node),
        NodeKind::Block => Doc::group(block(node, false)),
        NodeKind::Decide | NodeKind::Match => table(node),
        NodeKind::If | NodeKind::ElseIf => Doc::group(conditional(node)),
        NodeKind::Fold => fold(node),
        NodeKind::Quantifier | NodeKind::Build => build(node),
        NodeKind::BinaryExpr => binary(node),
    }
}

/// The children of `node`, with a space between each two that `tight` doesn't
/// join.
fn spaced(node: SyntaxNode, tight: impl Fn(SyntaxElement, SyntaxElement) -> bool) -> Doc {
    let mut out = Seq::default();
    let mut before = None;
    for child in parts(node) {
        let separator = match before {
            Some(before) if !tight(before, child) => Sep::Space,
            _ => Sep::None,
        };
        out.add(separator, child);
        before = Some(child);
    }
    out.doc()
}

/// Whether `element` is a list that joins the name before it.
fn is_list(element: SyntaxElement) -> bool {
    matches!(
        kind(element),
        Some(NodeKind::TypeParamList | NodeKind::ParamList | NodeKind::ArgList)
    )
}

// ---- Declarations ----

/// A function, init or event: its signature, a clause per line, its body.
/// The body starts its own line if `own_line`, or if a clause is above it.
fn function(node: SyntaxNode, own_line: bool) -> Doc {
    let mut out = Seq::default();
    let mut clauses = false;
    for child in parts(node) {
        match child {
            SyntaxElement::Node(clause) if clause.kind().is_clause() => {
                out.indented(|line| line.item(Sep::Hard, child, print(clause), !clauses));
                clauses = true;
            }
            SyntaxElement::Node(body)
                if matches!(body.kind(), NodeKind::Block | NodeKind::Decide) =>
            {
                let separator = if own_line || clauses {
                    Sep::Hard
                } else {
                    Sep::Space
                };
                let doc = match body.kind() {
                    NodeKind::Block => block(body, true),
                    _ => table(body),
                };
                out.add_as(separator, child, doc);
            }
            _ if is_list(child) => out.add(Sep::None, child),
            _ => out.add(Sep::Space, child),
        }
    }
    out.doc()
}

/// The members of a machine, a capability or a provider, each on its lines.
fn members(node: SyntaxNode) -> Doc {
    let children = parts(node);
    let open = children
        .iter()
        .position(|child| is(*child, "{"))
        .expect("members are in braces");
    let mut out = Seq::default();
    for &child in &children[..=open] {
        let separator = if is_list(child) {
            Sep::None
        } else {
            Sep::Space
        };
        out.add(separator, child);
    }
    let close = last_token(node);
    out.indented(|inside| {
        for (index, &member) in children[open + 1..children.len() - 1].iter().enumerate() {
            inside.item(Sep::Hard, member, print_element(member), index == 0);
        }
        inside.close(inside.gap_before(SyntaxElement::Token(close)));
    });
    out.parts.push(Doc::HardLine);
    out.text("}");
    out.doc()
}

/// A machine's state. It takes a line per field, as its other members take
/// one per statement.
fn state(node: SyntaxNode) -> Doc {
    let mut out = Seq::default();
    for child in parts(node) {
        let doc = match child {
            SyntaxElement::Token(_) => print_element(child),
            SyntaxElement::Node(fields) => {
                let style = List {
                    edge: Sep::Hard,
                    ..List::of(fields)
                };
                list(&parts(fields), style)
            }
        };
        out.add_as(Sep::Space, child, doc);
    }
    out.doc()
}

/// `example Machine`, then its steps and `gives …`, one per line.
fn machine_example(node: SyntaxNode) -> Doc {
    let children = parts(node);
    let [example, machine, steps @ .., gives, condition] = &children[..] else {
        unreachable!("a machine's example gives a condition")
    };
    let mut out = Seq::default();
    out.add(Sep::Space, *example);
    out.add(Sep::Space, *machine);
    out.indented(|lines| {
        for (index, &line) in steps.iter().chain([gives]).enumerate() {
            lines.item(Sep::Hard, line, print_element(line), index == 0);
        }
        lines.add(Sep::Space, *condition);
    });
    out.doc()
}

// ---- Bracketed lists ----

/// How a list prints.
#[derive(Clone, Copy)]
struct List {
    /// What stands inside each bracket.
    edge: Sep,
    /// Whether the grammar takes a comma after the last item.
    trailing_comma: bool,
}

impl List {
    /// How the list `node` holds prints. Braces are padded.
    fn of(node: SyntaxNode) -> List {
        let braces = matches!(
            node.kind(),
            NodeKind::FieldList
                | NodeKind::Enum
                | NodeKind::EffectList
                | NodeKind::Needs
                | NodeKind::Bundle
                | NodeKind::With
                | NodeKind::RecordLit
                | NodeKind::Next
        );
        List {
            edge: if braces { Sep::Line } else { Sep::Soft },
            trailing_comma: !(node.kind() == NodeKind::ArgList && fixed_operands(node)),
        }
    }
}

/// Whether `arguments` are a built-in operation's, whose grammar takes no
/// comma after the last. The operations' names are keywords.
fn fixed_operands(arguments: SyntaxNode) -> bool {
    let called = arguments.parent().and_then(|call| call.nodes().next());
    called.is_some_and(|called| {
        matches!(
            called.text(),
            "length" | "decimal" | "slice" | "starts_with" | "indices"
        )
    })
}

/// `children`, from an opening bracket to its closing one: on one line, or
/// an item per line.
fn list(children: &[SyntaxElement], style: List) -> Doc {
    let [
        SyntaxElement::Token(open),
        items @ ..,
        close @ SyntaxElement::Token(_),
    ] = children
    else {
        unreachable!("a list has brackets")
    };
    let items: Vec<_> = items.iter().filter(|item| !is(**item, ",")).collect();
    let mut inside = Seq::after(Some(*open));
    if let [item] = items[..]
        && hugged(*item)
    {
        let after = Seq::after(Some(end(*item))).gap_before(*close);
        if !inside.gap_before(*item).has_comment() && !after.has_comment() {
            return Doc::concat([
                Doc::text(open.text()),
                print_element(*item),
                Doc::text(close.text()),
            ]);
        }
    }
    for (index, &&item) in items.iter().enumerate() {
        let separator = if index == 0 || style.edge == Sep::Hard {
            style.edge
        } else {
            Sep::Line
        };
        if index > 0 {
            inside.text(",");
        }
        inside.item(separator, item, print_element(item), index == 0);
    }
    let mut gap = inside.gap_before(*close);
    if items.is_empty() {
        if !gap.has_comment() {
            return Doc::text(format!("{}{}", open.text(), close.text()));
        }
        gap.drop_first_blank();
    } else if style.trailing_comma {
        inside.parts.push(Doc::trailing_comma());
    }
    inside.close(gap);
    Doc::group(Doc::concat([
        Doc::text(open.text()),
        Doc::indent(inside.doc()),
        style.edge.doc(),
        Doc::text(close.text()),
    ]))
}

/// Whether an argument, if it is the only one, stays beside its parentheses
/// and breaks inside its own brackets: `f(rows: [ … ])`.
fn hugged(item: SyntaxElement) -> bool {
    let SyntaxElement::Node(item) = item else {
        return false;
    };
    item.kind() == NodeKind::Arg
        && item
            .nodes()
            .next_back()
            .is_some_and(|value| matches!(value.kind(), NodeKind::ListLit | NodeKind::RecordLit))
}

/// Words and names, then a list whose brackets are the node's own: an enum,
/// a record's value, `next`, effects or a pattern.
fn bracketed(node: SyntaxNode) -> Doc {
    let children = parts(node);
    let open = children
        .iter()
        .position(|child| is(*child, "{") || is(*child, "("))
        .unwrap_or(children.len());
    let mut out = Seq::default();
    for &child in &children[..open] {
        let separator = if is_list(child) {
            Sep::None
        } else {
            Sep::Space
        };
        out.add(separator, child);
    }
    if let Some(&bracket) = children.get(open) {
        let separator = if is(bracket, "(") {
            Sep::None
        } else {
            Sep::Space
        };
        out.add_as(separator, bracket, list(&children[open..], List::of(node)));
    }
    out.doc()
}

// ---- Tables ----

/// `decide { … }` or `match value { … }`.
fn table(node: SyntaxNode) -> Doc {
    let children = parts(node);
    let open = children
        .iter()
        .position(|child| is(*child, "{"))
        .expect("a table has braces");
    let mut out = Seq::default();
    for &child in &children[..=open] {
        out.add(Sep::Space, child);
    }
    let close = last_token(node);
    out.indented(|inside| {
        let mut rows: Vec<TableRow> = Vec::new();
        for row in node.nodes() {
            if !matches!(row.kind(), NodeKind::DecideRow | NodeKind::MatchArm) {
                continue;
            }
            let mut gap = inside.gap_before(SyntaxElement::Node(row));
            match rows.last_mut() {
                Some(above) => above.trailing_comment = gap.trailing.map(str::to_string),
                None => {
                    inside.trail(gap.trailing);
                    gap.trailing = None;
                    gap.drop_first_blank();
                }
            }
            let mut printed = table_row(row);
            printed.above = above_row(&gap);
            rows.push(printed);
            inside.last = Some(last_token(row));
        }
        let mut gap = inside.gap_before(SyntaxElement::Token(close));
        if let Some(last) = rows.last_mut() {
            last.trailing_comment = gap.trailing.take().map(str::to_string);
        }
        inside.parts.extend([Doc::HardLine, Doc::table(rows)]);
        inside.close(gap);
    });
    out.parts.push(Doc::HardLine);
    out.text("}");
    out.doc()
}

/// The comments and the blank line that stand above a row.
fn above_row(gap: &Gap) -> Doc {
    let mut above = Vec::new();
    let blank_line = |blank: bool| blank.then_some(Doc::HardLine);
    for (blank, comment) in &gap.own {
        above.extend(blank_line(*blank));
        above.extend([Doc::line_suffix(*comment), Doc::HardLine]);
    }
    above.extend(blank_line(gap.blank));
    Doc::concat(above)
}

/// `| condition => result`. A machine's row may have `let`s before its
/// `next`, each on its line.
fn table_row(node: SyntaxNode) -> TableRow {
    let children = parts(node);
    let arrow = children
        .iter()
        .position(|child| is(*child, "=>"))
        .expect("a row has an arrow");
    let mut lhs = Seq::default();
    for &child in &children[..arrow] {
        lhs.add(Sep::Space, child);
    }
    let results = &children[arrow + 1..];
    let result = results[0];
    let mut rhs = Seq::after(lhs.last);
    let commented = rhs.gap_before(result).has_comment();
    let rhs = if results.len() > 1 || commented {
        for (index, &result) in results.iter().enumerate() {
            rhs.item(Sep::Hard, result, print_element(result), index == 0);
        }
        Doc::concat([Doc::text("=>"), Doc::indent(rhs.doc())])
    } else if beside_arrow(result) {
        Doc::concat([Doc::text("=> "), print_element(result)])
    } else {
        Doc::arrow(print_element(result))
    };
    TableRow::new(Doc::group(lhs.doc()), rhs, None)
}

/// Whether a result starts beside its arrow however it breaks.
fn beside_arrow(result: SyntaxElement) -> bool {
    matches!(
        kind(result),
        Some(
            NodeKind::Match
                | NodeKind::Block
                | NodeKind::If
                | NodeKind::Next
                | NodeKind::RecordLit
                | NodeKind::ListLit
        )
    )
}

// ---- Blocks and conditions ----

/// `{ … }`, its `let`s and its value each on their line. With no `let`, and
/// unless `broken`, the group around it may put it on one.
fn block(node: SyntaxNode, broken: bool) -> Doc {
    let children = parts(node);
    let [
        SyntaxElement::Token(open),
        items @ ..,
        close @ SyntaxElement::Token(_),
    ] = &children[..]
    else {
        unreachable!("a block has braces")
    };
    let separator = if broken || items.len() > 1 {
        Sep::Hard
    } else {
        Sep::Line
    };
    let mut inside = Seq::after(Some(*open));
    for (index, &item) in items.iter().enumerate() {
        inside.item(separator, item, print_element(item), index == 0);
    }
    inside.close(inside.gap_before(*close));
    Doc::concat([
        Doc::text("{"),
        Doc::indent(inside.doc()),
        separator.doc(),
        Doc::text("}"),
    ])
}

/// `if … { … } else …`. The group around it puts it all on one line or
/// breaks every block of the chain.
fn conditional(node: SyntaxNode) -> Doc {
    let mut out = Seq::default();
    for child in parts(node) {
        let doc = match child {
            SyntaxElement::Node(inner) if inner.kind() == NodeKind::Block => block(inner, false),
            SyntaxElement::Node(inner) if inner.kind() == NodeKind::ElseIf => conditional(inner),
            _ => print_element(child),
        };
        out.add_as(Sep::Space, child, doc);
    }
    out.doc()
}

/// `let name = value`. A value with nowhere to break moves to its own line
/// when it doesn't fit.
fn assignment(node: SyntaxNode) -> Doc {
    let children = parts(node);
    let (&value, words) = children.split_last().expect("a `let` has a value");
    let mut out = Seq::default();
    for &word in words {
        out.add(Sep::Space, word);
    }
    let doc = print_element(value);
    if can_break(&doc) {
        out.add_as(Sep::Space, value, doc);
        return out.doc();
    }
    out.indented(|line| line.add_as(Sep::Line, value, doc));
    Doc::group(out.doc())
}

/// Whether `doc` has a place to break of its own.
fn can_break(doc: &Doc) -> bool {
    match doc {
        Doc::Nil | Doc::Text(_) | Doc::LineSuffix(_) => false,
        Doc::Concat(docs) => docs.iter().any(can_break),
        Doc::Nest(_, doc) | Doc::Group(doc) => can_break(doc),
        Doc::IfBreak { broken, .. } => can_break(broken),
        Doc::Line | Doc::SoftLine | Doc::HardLine | Doc::FreshLine | Doc::Table(_) => true,
    }
}

// ---- Expressions over a list ----

/// Where the clause after `word name in items` starts, in a fold, a
/// quantifier or a value-building form. The words there aren't reserved, so a
/// search for one could find a name.
const AFTER_RANGE: usize = 4;

/// `fold item in items from …: step(…) until …`, broken before `from` and
/// `until`.
fn fold(node: SyntaxNode) -> Doc {
    let children = parts(node);
    let mut out = Seq::default();
    for &child in &children[..AFTER_RANGE] {
        out.add(Sep::Space, child);
    }
    out.indented(|rest| {
        for (index, &child) in children.iter().enumerate().skip(AFTER_RANGE) {
            let until = is(child, "until") && kind(children[index - 1]) == Some(NodeKind::Call);
            let separator = if index == AFTER_RANGE || until {
                Sep::Line
            } else if is(child, ":") {
                Sep::None
            } else {
                Sep::Space
            };
            rest.add(separator, child);
        }
    });
    Doc::group(out.doc())
}

/// A quantifier, `for`, `sum`, `group` or `sort`: its range and filter, then
/// its body, which moves to its own line when it doesn't fit.
fn build(node: SyntaxNode) -> Doc {
    let children = parts(node);
    let mut out = Seq::default();
    for &child in &children[..AFTER_RANGE] {
        out.add(Sep::Space, child);
    }
    let mut rest = &children[AFTER_RANGE..];
    if let [word, filter, after @ ..] = rest
        && is(*word, "where")
    {
        out.indented(|line| {
            line.add(Sep::Line, *word);
            line.add(Sep::Space, *filter);
        });
        out = Seq {
            parts: vec![Doc::group(Doc::concat(out.parts))],
            last: out.last,
        };
        rest = after;
    }
    let [word, value] = *rest else {
        unreachable!("a body ends the form")
    };
    if is(word, "by") {
        out.indented(|line| {
            line.add(Sep::Line, word);
            line.add(Sep::Space, value);
        });
        return Doc::group(out.doc());
    }
    out.add(Sep::None, word);
    let beside = match kind(value) {
        Some(NodeKind::Match | NodeKind::Block | NodeKind::RecordLit | NodeKind::ListLit) => true,
        Some(NodeKind::If) => takes_lines(value),
        _ => false,
    };
    if beside {
        out.add(Sep::Space, value);
        return out.doc();
    }
    out.indented(|line| line.add(Sep::Line, value));
    Doc::group(out.doc())
}

/// Whether an expression holds a table or a `let`, which no line holds.
fn takes_lines(element: SyntaxElement) -> bool {
    let SyntaxElement::Node(node) = element else {
        return false;
    };
    matches!(node.kind(), NodeKind::Match | NodeKind::Let) || node.children().any(takes_lines)
}

// ---- Operators ----

const IMPLIES: u8 = 0;
const COMPARISON: u8 = 3;

/// How tightly an operator binds.
fn precedence(operator: &str) -> u8 {
    match operator {
        "implies" => IMPLIES,
        "or" => 1,
        "and" => 2,
        "+" | "-" => 4,
        "*" | "/" => 5,
        _ => COMPARISON,
    }
}

/// The operands and operator of a binary expression.
fn sides(node: SyntaxNode) -> [SyntaxElement; 3] {
    parts(node)
        .try_into()
        .expect("an operator between two operands")
}

/// The precedence of `element`'s operator, if it is a binary expression.
fn operator_level(element: SyntaxElement) -> Option<u8> {
    match element {
        SyntaxElement::Node(node) if node.kind() == NodeKind::BinaryExpr => {
            Some(precedence(sides(node)[1].text()))
        }
        _ => None,
    }
}

/// A chain of operators of one precedence: on one line, or broken before
/// each of them.
fn binary(node: SyntaxNode) -> Doc {
    let level = precedence(sides(node)[1].text());
    if level == COMPARISON {
        return comparison(node);
    }
    // The chain's elements. `a or b or c` nests to the left, so it is read
    // from its end; `a implies b implies c` nests to the right.
    let mut links = Vec::new();
    let mut rest = SyntaxElement::Node(node);
    while let SyntaxElement::Node(node) = rest
        && operator_level(rest) == Some(level)
    {
        let [left, operator, right] = sides(node);
        if level == IMPLIES {
            links.extend([left, operator]);
            rest = right;
        } else {
            links.extend([right, operator]);
            rest = left;
        }
    }
    links.push(rest);
    if level != IMPLIES {
        links.reverse();
    }
    let mut out = Seq::default();
    // A first operand that is a chain breaks deeper than this one does.
    let first = print_element(links[0]);
    let first = match operator_level(links[0]) {
        None | Some(COMPARISON) => first,
        Some(_) => Doc::indent(first),
    };
    out.add_as(Sep::None, links[0], first);
    out.indented(|line| {
        for link in links[1..].chunks(2) {
            line.add(Sep::Line, link[0]);
            line.add(Sep::Space, link[1]);
        }
    });
    Doc::group(out.doc())
}

/// `a == b`: broken inside the brackets of a side that has them, otherwise
/// before the operator. Brackets on the left don't help a wider right side.
fn comparison(node: SyntaxNode) -> Doc {
    let [left, operator, right] = sides(node);
    let mut out = Seq::default();
    out.add(Sep::None, left);
    if has_brackets(right) || (has_brackets(left) && token_width(left) >= token_width(right)) {
        out.add(Sep::Space, operator);
        out.add(Sep::Space, right);
        return out.doc();
    }
    out.indented(|line| {
        line.add(Sep::Line, operator);
        line.add(Sep::Space, right);
    });
    Doc::group(out.doc())
}

/// Whether an operand ends in brackets that hold something to break.
fn has_brackets(operand: SyntaxElement) -> bool {
    let SyntaxElement::Node(node) = operand else {
        return false;
    };
    let last = node.nodes().next_back();
    match node.kind() {
        NodeKind::Call => last.is_some_and(|arguments| arguments.nodes().next().is_some()),
        NodeKind::ListLit | NodeKind::RecordLit | NodeKind::Match | NodeKind::If => last.is_some(),
        _ => false,
    }
}
