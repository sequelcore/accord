//! A document layout engine for the formatter, after Wadler's "A prettier
//! printer" and Lindig's "Strictly Pretty".
//!
//! The printer describes a file as a [`Doc`]: text, the places a line may
//! break, and the groups that stay on one line when they fit. [`render`]
//! chooses the breaks. A group is laid out flat when it holds nothing that
//! must break and it fits in the width with whatever follows it on the line;
//! otherwise its own lines break, and the groups inside it choose again.
//!
//! The layout depends only on the document, never on the source's line
//! breaks, so a file formatted twice comes out the same as long as the
//! printer builds the same document from both.

/// The width a line stays within when its breaks allow it. A text that is
/// wider on its own overflows: nothing splits it.
pub(crate) const MAX_WIDTH: usize = 100;

/// The columns one level of indentation takes.
pub(crate) const INDENT: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Doc {
    Nil,
    /// Text within one line. [`Doc::text`] checks that it holds no newline.
    Text(String),
    Concat(Vec<Doc>),
    /// The document, its line breaks indented by this many more columns.
    Nest(usize, Box<Doc>),
    /// Flat if it fits, otherwise broken.
    Group(Box<Doc>),
    /// A space when flat, a line break when broken.
    Line,
    /// Nothing when flat, a line break when broken.
    SoftLine,
    /// Always a line break: every group around it breaks.
    HardLine,
    /// A [`Doc::HardLine`], but nothing where the line is still empty. What
    /// follows a comment starts with one, so that the comment never takes
    /// the code after it, whatever break the layout chose before it.
    FreshLine,
    /// One document or the other, as the innermost group around it is flat or
    /// broken. Outside every group, it is broken.
    IfBreak {
        flat: Box<Doc>,
        broken: Box<Doc>,
    },
    /// A `//` comment. It is held back to the end of its line, so whatever
    /// the document puts after it stays code, and every group around it
    /// breaks. One space separates it from the code before it; on a line of
    /// its own it takes the line's indentation. Its width never breaks the
    /// code before it.
    LineSuffix(String),
    /// The rows of a `decide` or a `match`, one per line, built by
    /// [`Doc::table`].
    Table(Vec<TableRow>),
}

/// A row of a [`Doc::Table`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TableRow {
    /// What stands above the row, such as comments on their own lines, with
    /// the line break that ends it; [`Doc::Nil`] for nothing. It has no part
    /// in the alignment.
    pub(crate) above: Doc,
    /// The row up to its arrow, without the space before it: `| Some(x)`.
    pub(crate) lhs: Doc,
    /// The arrow and what follows it. It is laid out as a group.
    pub(crate) arrow_and_rhs: Doc,
    /// The `//` comment that ends the row.
    pub(crate) trailing_comment: Option<String>,
}

impl TableRow {
    pub(crate) fn new(lhs: Doc, arrow_and_rhs: Doc, trailing_comment: Option<String>) -> TableRow {
        TableRow {
            above: Doc::Nil,
            lhs,
            arrow_and_rhs,
            trailing_comment,
        }
    }
}

impl Doc {
    /// Text within one line.
    ///
    /// # Panics
    ///
    /// If `text` holds a newline, whose column the layout couldn't know.
    pub(crate) fn text(text: impl Into<String>) -> Doc {
        let text = text.into();
        assert!(!text.contains('\n'), "a text holds no newline: {text:?}");
        if text.is_empty() {
            Doc::Nil
        } else {
            Doc::Text(text)
        }
    }

    /// The documents one after the other, nested sequences flattened.
    pub(crate) fn concat(docs: impl IntoIterator<Item = Doc>) -> Doc {
        let mut parts = Vec::new();
        for doc in docs {
            match doc {
                Doc::Nil => {}
                Doc::Concat(inner) => parts.extend(inner),
                doc => parts.push(doc),
            }
        }
        match parts.len() {
            0 => Doc::Nil,
            1 => parts.remove(0),
            _ => Doc::Concat(parts),
        }
    }

    pub(crate) fn group(doc: Doc) -> Doc {
        Doc::Group(Box::new(doc))
    }

    pub(crate) fn nest(columns: usize, doc: Doc) -> Doc {
        Doc::Nest(columns, Box::new(doc))
    }

    /// `doc`, one level of indentation deeper.
    pub(crate) fn indent(doc: Doc) -> Doc {
        Doc::nest(INDENT, doc)
    }

    pub(crate) fn if_break(flat: Doc, broken: Doc) -> Doc {
        Doc::IfBreak {
            flat: Box::new(flat),
            broken: Box::new(broken),
        }
    }

    /// The comma after the last item of a list, only when the list is broken.
    pub(crate) fn trailing_comma() -> Doc {
        Doc::if_break(Doc::Nil, Doc::text(","))
    }

    /// A `//` comment, its slashes included: see [`Doc::LineSuffix`].
    ///
    /// # Panics
    ///
    /// If `comment` holds a newline: what follows it would be code.
    pub(crate) fn line_suffix(comment: impl Into<String>) -> Doc {
        let comment = comment.into();
        assert!(
            !comment.contains('\n'),
            "a comment holds no newline: {comment:?}"
        );
        Doc::LineSuffix(comment)
    }

    /// `=>` and `rhs`, which moves to its own indented line when the two
    /// don't fit. For a right side that stays beside its arrow when it
    /// breaks, as a block does, put `=> ` before it instead.
    pub(crate) fn arrow(rhs: Doc) -> Doc {
        Doc::concat([Doc::text("=>"), Doc::indent(Doc::concat([Doc::Line, rhs]))])
    }

    /// The rows of a table, one per line. Its arrows align when every row,
    /// its comment included, then fits on one line. Otherwise no row is
    /// padded, and each breaks by itself where it has to.
    ///
    /// The table starts on a line of its own, and a line break follows it.
    pub(crate) fn table(rows: Vec<TableRow>) -> Doc {
        if rows.is_empty() {
            Doc::Nil
        } else {
            Doc::Table(rows)
        }
    }
}

/// How a file ends its lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Newline {
    Lf,
    CrLf,
}

impl Newline {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Newline::Lf => "\n",
            Newline::CrLf => "\r\n",
        }
    }
}

/// The line ending of the first line of `source`; LF if it has only one line.
pub(crate) fn detect_newline(source: &str) -> Newline {
    match source.split_once('\n') {
        Some((first, _)) if first.ends_with('\r') => Newline::CrLf,
        _ => Newline::Lf,
    }
}

/// The columns `text` takes in a monospaced editor.
pub(crate) fn display_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

/// Blocks of characters that take no column: combining marks, joiners,
/// direction marks and variation selectors.
const ZERO_WIDTH: [(u32, u32); 10] = [
    (0x0300, 0x036F),
    (0x0483, 0x0489),
    (0x0591, 0x05BD),
    (0x064B, 0x065F),
    (0x1AB0, 0x1ACE),
    (0x1DC0, 0x1DFF),
    (0x200B, 0x200F),
    (0x20D0, 0x20F0),
    (0xFE00, 0xFE0F),
    (0xFE20, 0xFE2F),
];

/// Blocks of characters that take two columns: Hangul, kana, ideographs,
/// full-width forms and emoji.
const DOUBLE_WIDTH: [(u32, u32); 11] = [
    (0x1100, 0x115F),
    (0x2E80, 0x303E),
    (0x3041, 0x4DBF),
    (0x4E00, 0xA4C6),
    (0xA960, 0xA97C),
    (0xAC00, 0xD7A3),
    (0xF900, 0xFAFF),
    (0xFE30, 0xFE6B),
    (0xFF01, 0xFF60),
    (0x1F300, 0x1FAFF),
    (0x20000, 0x3FFFD),
];

/// An approximation by whole blocks, not Unicode's own table: a character it
/// gets wrong shifts a break or an arrow by a column, never what is printed.
fn char_width(c: char) -> usize {
    let within = |blocks: &[(u32, u32)]| {
        blocks
            .iter()
            .any(|&(first, last)| (first..=last).contains(&u32::from(c)))
    };
    if c.is_ascii() {
        1
    } else if within(&ZERO_WIDTH) {
        0
    } else if within(&DOUBLE_WIDTH) {
        2
    } else {
        1
    }
}

/// `doc` within `max_width` columns, its lines ended by `newline`.
///
/// No line ends with a space or a tab, and the text ends with exactly one
/// line ending; a document that prints nothing gives an empty text.
pub(crate) fn render(doc: &Doc, max_width: usize, newline: Newline) -> String {
    let mut renderer = Renderer {
        max_width,
        newline: newline.as_str(),
        out: String::new(),
        line_start: 0,
        column: 0,
        unwritten_indent: 0,
        suffixes: Vec::new(),
        steps: vec![Step::Layout(0, Mode::Break, doc)],
    };
    while let Some(step) = renderer.steps.pop() {
        renderer.take(step);
    }
    renderer.finish()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Flat,
    Break,
}

/// What is left to print. A step's first number is its indentation.
#[derive(Clone, Copy)]
enum Step<'a> {
    Layout(usize, Mode, &'a Doc),
    /// The document as a group: flat if it fits, otherwise broken.
    Choose(usize, &'a Doc),
    Newline(usize),
    /// This many spaces.
    Spaces(usize),
    Suffix(&'a str),
}

struct Renderer<'a> {
    max_width: usize,
    newline: &'static str,
    out: String,
    /// Where the current line starts in `out`.
    line_start: usize,
    /// The column the next text starts at, `unwritten_indent` included.
    column: usize,
    /// The current line's indentation, written with its first text so that a
    /// blank line holds none.
    unwritten_indent: usize,
    /// The comments held back to the end of the current line.
    suffixes: Vec<&'a str>,
    /// The next step is the last.
    steps: Vec<Step<'a>>,
}

impl<'a> Renderer<'a> {
    fn take(&mut self, step: Step<'a>) {
        match step {
            Step::Layout(indent, mode, doc) => self.layout(indent, mode, doc),
            Step::Choose(indent, doc) => {
                let mode = if self.fits(doc) {
                    Mode::Flat
                } else {
                    Mode::Break
                };
                self.steps.push(Step::Layout(indent, mode, doc));
            }
            Step::Newline(indent) => self.break_line(indent),
            Step::Spaces(count) => self.write(&" ".repeat(count)),
            Step::Suffix(comment) => self.suffixes.push(comment),
        }
    }

    fn layout(&mut self, indent: usize, mode: Mode, doc: &'a Doc) {
        match doc {
            Doc::Nil => {}
            Doc::Text(text) => self.write(text),
            Doc::Concat(docs) => {
                let steps = docs.iter().rev().map(|d| Step::Layout(indent, mode, d));
                self.steps.extend(steps);
            }
            Doc::Nest(columns, doc) => self.steps.push(Step::Layout(indent + columns, mode, doc)),
            Doc::Group(doc) => self.steps.push(match mode {
                Mode::Flat => Step::Layout(indent, Mode::Flat, doc),
                Mode::Break => Step::Choose(indent, doc),
            }),
            Doc::Line if mode == Mode::Flat => self.write(" "),
            Doc::SoftLine if mode == Mode::Flat => {}
            Doc::Line | Doc::SoftLine | Doc::HardLine => self.break_line(indent),
            Doc::FreshLine => {
                let written = !self.out[self.line_start..].trim().is_empty();
                if written || !self.suffixes.is_empty() {
                    self.break_line(indent);
                }
            }
            Doc::IfBreak { flat, broken } => {
                let doc = match mode {
                    Mode::Flat => flat,
                    Mode::Break => broken,
                };
                self.steps.push(Step::Layout(indent, mode, doc));
            }
            Doc::LineSuffix(comment) => self.suffixes.push(comment),
            Doc::Table(rows) => self.table(indent, rows),
        }
    }

    fn table(&mut self, indent: usize, rows: &'a [TableRow]) {
        let aligned = self.aligned_widths(indent, rows);
        let mut steps = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                steps.push(Step::Newline(indent));
            }
            steps.push(Step::Layout(indent, Mode::Break, &row.above));
            match &aligned {
                Some((widths, widest)) => {
                    steps.push(Step::Layout(indent, Mode::Flat, &row.lhs));
                    steps.push(Step::Spaces(widest - widths[index] + 1));
                    steps.push(Step::Layout(indent, Mode::Flat, &row.arrow_and_rhs));
                }
                None => {
                    steps.push(Step::Choose(indent, &row.lhs));
                    steps.push(Step::Spaces(1));
                    steps.push(Step::Choose(indent, &row.arrow_and_rhs));
                }
            }
            if let Some(comment) = &row.trailing_comment {
                steps.push(Step::Suffix(comment));
            }
        }
        self.steps.extend(steps.into_iter().rev());
    }

    /// The width of each row's left side and the widest of them, if every row
    /// fits on one line with the arrows aligned.
    fn aligned_widths(&self, indent: usize, rows: &[TableRow]) -> Option<(Vec<usize>, usize)> {
        let available = self.max_width.checked_sub(indent)?;
        let widths = rows
            .iter()
            .map(|row| flat_width(&row.lhs, available))
            .collect::<Option<Vec<usize>>>()?;
        let widest = widths.iter().copied().max()?;
        let right = available.checked_sub(widest + 1)?;
        for row in rows {
            let comment = match &row.trailing_comment {
                Some(comment) => 1 + display_width(comment.trim()),
                None => 0,
            };
            flat_width(&row.arrow_and_rhs, right.checked_sub(comment)?)?;
        }
        Some((widths, widest))
    }

    /// Whether `doc` can be flat here: nothing in it must break, and it fits
    /// with what follows it up to the next place the line may break.
    fn fits(&self, doc: &Doc) -> bool {
        let Some(available) = self.max_width.checked_sub(self.column) else {
            return false;
        };
        let Some(width) = flat_width(doc, available) else {
            return false;
        };
        let mut left = available - width;
        for step in self.steps.iter().rev() {
            let (mode, doc) = match step {
                Step::Layout(_, mode, doc) => (*mode, *doc),
                Step::Choose(_, doc) => (Mode::Break, *doc),
                Step::Newline(_) => return true,
                Step::Spaces(count) => match left.checked_sub(*count) {
                    Some(rest) => {
                        left = rest;
                        continue;
                    }
                    None => return false,
                },
                Step::Suffix(_) => continue,
            };
            match width_to_break(doc, mode, left) {
                Ahead::Text(width) => left -= width,
                Ahead::Break => return true,
                Ahead::TooWide => return false,
            }
        }
        true
    }

    fn write(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.out.push_str(&" ".repeat(self.unwritten_indent));
        self.unwritten_indent = 0;
        self.out.push_str(text);
        self.column += display_width(text);
    }

    fn break_line(&mut self, indent: usize) {
        self.end_line();
        self.out.push_str(self.newline);
        self.line_start = self.out.len();
        self.column = indent;
        self.unwritten_indent = indent;
    }

    /// Writes the comments held back, and drops the line's trailing space.
    fn end_line(&mut self) {
        for comment in std::mem::take(&mut self.suffixes) {
            self.trim_line();
            if self.out.len() > self.line_start {
                self.write(" ");
            }
            self.write(comment.trim());
        }
        self.trim_line();
    }

    fn trim_line(&mut self) {
        let line = &self.out[self.line_start..];
        let kept = line.trim_end_matches([' ', '\t', '\r']).len();
        self.out.truncate(self.line_start + kept);
    }

    fn finish(mut self) -> String {
        self.end_line();
        let kept = self.out.trim_end_matches(['\r', '\n']).len();
        self.out.truncate(kept);
        if !self.out.is_empty() {
            self.out.push_str(self.newline);
        }
        self.out
    }
}

/// The columns `doc` takes on one line, or `None` if it must break or takes
/// more than `available`.
fn flat_width(doc: &Doc, available: usize) -> Option<usize> {
    let mut left = available;
    let mut docs = vec![doc];
    while let Some(doc) = docs.pop() {
        match doc {
            Doc::Nil | Doc::SoftLine => {}
            Doc::Text(text) => left = left.checked_sub(display_width(text))?,
            Doc::Line => left = left.checked_sub(1)?,
            Doc::Concat(inner) => docs.extend(inner.iter().rev()),
            Doc::Nest(_, inner) | Doc::Group(inner) => docs.push(inner),
            Doc::IfBreak { flat, .. } => docs.push(flat),
            Doc::HardLine | Doc::FreshLine | Doc::LineSuffix(_) | Doc::Table(_) => return None,
        }
    }
    Some(available - left)
}

/// What a document puts on the current line.
enum Ahead {
    /// All of it, this many columns wide.
    Text(usize),
    /// What stands before a place the line may break; it fits.
    Break,
    TooWide,
}

/// What `doc` adds to the line before the first place it may break. Its
/// groups haven't chosen yet, so in [`Mode::Break`] theirs count.
fn width_to_break(doc: &Doc, mode: Mode, available: usize) -> Ahead {
    let mut left = available;
    let mut docs = vec![doc];
    while let Some(doc) = docs.pop() {
        let width = match doc {
            Doc::Nil | Doc::LineSuffix(_) => 0,
            Doc::Text(text) => display_width(text),
            Doc::Concat(inner) => {
                docs.extend(inner.iter().rev());
                0
            }
            Doc::Nest(_, inner) | Doc::Group(inner) => {
                docs.push(inner);
                0
            }
            Doc::Line if mode == Mode::Flat => 1,
            Doc::SoftLine if mode == Mode::Flat => 0,
            Doc::Line | Doc::SoftLine | Doc::HardLine | Doc::FreshLine | Doc::Table(_) => {
                return Ahead::Break;
            }
            Doc::IfBreak { flat, broken } => {
                docs.push(if mode == Mode::Flat { flat } else { broken });
                0
            }
        };
        match left.checked_sub(width) {
            Some(rest) => left = rest,
            None => return Ahead::TooWide,
        }
    }
    Ahead::Text(available - left)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> Doc {
        Doc::text(t)
    }

    fn lf(doc: &Doc) -> String {
        render(doc, MAX_WIDTH, Newline::Lf)
    }

    /// `name(items)`, each item with the comment after it, if any.
    fn list(name: &str, items: &[(String, Option<String>)]) -> Doc {
        let mut parts = vec![Doc::SoftLine];
        for (index, (item, comment)) in items.iter().enumerate() {
            parts.push(text(item));
            parts.extend(comment.iter().map(Doc::line_suffix));
            if index + 1 < items.len() {
                parts.extend([text(","), Doc::Line]);
            }
        }
        parts.push(Doc::trailing_comma());
        Doc::group(Doc::concat([
            text(name),
            text("("),
            Doc::indent(Doc::concat(parts)),
            Doc::SoftLine,
            text(")"),
        ]))
    }

    fn items(items: &[&str]) -> Vec<(String, Option<String>)> {
        items.iter().map(|i| (i.to_string(), None)).collect()
    }

    fn row(lhs: &str, rhs: &str, comment: Option<&str>) -> TableRow {
        TableRow::new(
            text(lhs),
            Doc::arrow(text(rhs)),
            comment.map(str::to_string),
        )
    }

    /// `decide { rows }`, with the table one level in.
    fn decide(rows: Vec<TableRow>) -> Doc {
        Doc::concat([
            text("decide {"),
            Doc::indent(Doc::concat([Doc::HardLine, Doc::table(rows)])),
            Doc::HardLine,
            text("}"),
        ])
    }

    #[test]
    fn a_group_breaks_only_past_the_width() {
        for (width, breaks) in [(99, false), (100, false), (101, true)] {
            // `f(`, the item, `, b)`.
            let item = "a".repeat(width - 6);
            let out = lf(&list("f", &items(&[&item, "b"])));
            if breaks {
                assert_eq!(out, format!("f(\n    {item},\n    b,\n)\n"));
            } else {
                assert_eq!(out, format!("f({item}, b)\n"));
                assert_eq!(out.trim_end().len(), width);
            }
        }
    }

    #[test]
    fn what_follows_a_group_on_its_line_counts() {
        for (tail, breaks) in [(1, false), (2, true)] {
            let item = "a".repeat(96);
            let doc = Doc::concat([list("f", &items(&[&item])), text(&";".repeat(tail))]);
            assert_eq!(lf(&doc).starts_with("f(\n"), breaks);
        }
    }

    #[test]
    fn a_later_group_that_can_break_leaves_an_earlier_one_flat() {
        let long = "b".repeat(95);
        let doc = Doc::concat([list("f", &items(&["a"])), list("g", &items(&[&long]))]);
        assert_eq!(lf(&doc), format!("f(a)g(\n    {long},\n)\n"));
    }

    #[test]
    fn an_inner_group_stays_flat_when_the_outer_one_breaks() {
        let long = "a".repeat(90);
        let inner = list("g", &items(&["x", "y"]));
        let doc = Doc::group(Doc::concat([
            text("f("),
            Doc::indent(Doc::concat([
                Doc::SoftLine,
                text(&long),
                text(","),
                Doc::Line,
                inner,
                Doc::trailing_comma(),
            ])),
            Doc::SoftLine,
            text(")"),
        ]));
        assert_eq!(lf(&doc), format!("f(\n    {long},\n    g(x, y),\n)\n"));
    }

    #[test]
    fn a_hard_line_breaks_every_group_around_it() {
        let inner = Doc::group(Doc::concat([text("a"), Doc::HardLine, text("b")]));
        let doc = Doc::group(Doc::concat([
            text("{"),
            Doc::indent(Doc::concat([Doc::Line, inner])),
            Doc::Line,
            text("}"),
        ]));
        assert_eq!(lf(&doc), "{\n    a\n    b\n}\n");
    }

    #[test]
    fn a_hard_line_after_a_group_leaves_it_flat() {
        let doc = Doc::concat([list("f", &items(&["a"])), Doc::HardLine, text("b")]);
        assert_eq!(lf(&doc), "f(a)\nb\n");
    }

    #[test]
    fn a_trailing_comma_appears_only_when_broken() {
        let doc = list("f", &items(&["a", "b"]));
        assert_eq!(render(&doc, 7, Newline::Lf), "f(a, b)\n");
        assert_eq!(render(&doc, 6, Newline::Lf), "f(\n    a,\n    b,\n)\n");
    }

    #[test]
    fn a_comment_never_takes_the_code_after_it() {
        let commented = |c: &str| Some(c.to_string());
        let doc = list(
            "f",
            &[
                ("a".to_string(), commented("// first")),
                ("b".to_string(), commented("// last")),
            ],
        );
        assert_eq!(lf(&doc), "f(\n    a, // first\n    b, // last\n)\n");

        // With no line break between them, the code goes before the comment.
        let doc = Doc::group(Doc::concat([
            text("a"),
            Doc::line_suffix("// note  "),
            text(" + b"),
        ]));
        assert_eq!(lf(&doc), "a + b // note\n");
    }

    #[test]
    fn a_comment_on_its_own_line_is_indented() {
        let doc = Doc::concat([
            text("{"),
            Doc::indent(Doc::concat([
                Doc::HardLine,
                Doc::line_suffix("// alone"),
                Doc::HardLine,
                text("a"),
            ])),
            Doc::HardLine,
            text("}"),
        ]);
        assert_eq!(lf(&doc), "{\n    // alone\n    a\n}\n");
    }

    #[test]
    fn a_fresh_line_breaks_only_a_line_that_holds_something() {
        let doc = Doc::concat([
            Doc::FreshLine,
            text("a"),
            Doc::line_suffix("// one"),
            Doc::FreshLine,
            Doc::line_suffix("// two"),
            Doc::FreshLine,
            Doc::FreshLine,
            text("b"),
            Doc::HardLine,
            Doc::FreshLine,
            text("c"),
        ]);
        assert_eq!(lf(&doc), "a // one\n// two\nb\nc\n");
    }

    #[test]
    fn a_long_comment_after_a_group_leaves_it_flat() {
        let comment = format!("// {}", "c".repeat(120));
        let doc = Doc::concat([
            list("f", &items(&["a"])),
            Doc::line_suffix(comment.as_str()),
        ]);
        assert_eq!(lf(&doc), format!("f(a) {comment}\n"));
    }

    #[test]
    fn a_table_that_fits_aligns_its_arrows() {
        let doc = decide(vec![
            row("| n > 50", "true", Some("// large")),
            row("| otherwise", "false", None),
        ]);
        assert_eq!(
            lf(&doc),
            "decide {\n    | n > 50    => true // large\n    | otherwise => false\n}\n"
        );
    }

    #[test]
    fn a_table_aligns_by_display_width() {
        let doc = Doc::table(vec![
            row("| \"日本\"", "1", None),
            row("| \"e\u{301}\"", "2", None),
        ]);
        assert_eq!(lf(&doc), "| \"日本\" => 1\n| \"e\u{301}\"    => 2\n");
    }

    #[test]
    fn a_table_too_wide_to_align_is_not_padded_at_all() {
        // Aligned, the second row takes 4 + 11 + 1 + 3 columns and its right
        // side; unaligned, it takes 8 fewer.
        for (rhs, aligned) in [(81, true), (82, false)] {
            let rhs = "r".repeat(rhs);
            let doc = decide(vec![row("| otherwise", "a", None), row("| b", &rhs, None)]);
            let pad = if aligned { "        " } else { "" };
            assert_eq!(
                lf(&doc),
                format!("decide {{\n    | otherwise => a\n    | b{pad} => {rhs}\n}}\n")
            );
        }
    }

    #[test]
    fn a_row_too_wide_by_itself_breaks_after_its_arrow() {
        let rhs = "r".repeat(90);
        let doc = decide(vec![
            row("| otherwise", "a", None),
            row("| b", &rhs, Some("// why")),
        ]);
        assert_eq!(
            lf(&doc),
            format!("decide {{\n    | otherwise => a\n    | b =>\n        {rhs} // why\n}}\n")
        );
    }

    #[test]
    fn a_comment_counts_toward_a_tables_width() {
        for (width, aligned) in [(78, true), (79, false)] {
            let comment = format!("// {}", "c".repeat(width - 3));
            let doc = decide(vec![
                row("| otherwise", "a", None),
                row("| b", "cc", Some(&comment)),
            ]);
            let out = lf(&doc);
            assert_eq!(out.contains("| b         => cc //"), aligned, "{out}");
            assert_eq!(out.contains("| b => cc //"), !aligned, "{out}");
        }
    }

    #[test]
    fn a_row_with_a_hard_line_leaves_the_table_unaligned() {
        let block = Doc::concat([
            text("=> {"),
            Doc::indent(Doc::concat([Doc::HardLine, text("x")])),
            Doc::HardLine,
            text("}"),
        ]);
        let doc = Doc::table(vec![
            TableRow::new(text("| a"), block, None),
            row("| otherwise", "y", None),
        ]);
        assert_eq!(lf(&doc), "| a => {\n    x\n}\n| otherwise => y\n");
    }

    #[test]
    fn a_comment_above_a_row_leaves_the_table_aligned() {
        let mut second = row("| otherwise", "2", None);
        second.above = Doc::concat([Doc::line_suffix("// the rest"), Doc::HardLine]);
        let doc = decide(vec![row("| a", "1", None), second]);
        assert_eq!(
            lf(&doc),
            "decide {\n    | a         => 1\n    // the rest\n    | otherwise => 2\n}\n"
        );
    }

    #[test]
    fn no_line_ends_with_a_space() {
        let body = Doc::concat([
            Doc::HardLine,
            text("a "),
            Doc::HardLine,
            Doc::HardLine,
            text(" "),
            Doc::HardLine,
            Doc::HardLine,
            text("b"),
        ]);
        let doc = Doc::concat([text("{"), Doc::indent(body), Doc::HardLine, text("}")]);
        assert_eq!(lf(&doc), "{\n    a\n\n\n\n    b\n}\n");
        assert_eq!(
            render(&doc, MAX_WIDTH, Newline::CrLf),
            "{\r\n    a\r\n\r\n\r\n\r\n    b\r\n}\r\n"
        );
    }

    #[test]
    fn the_text_ends_with_one_line_ending() {
        for newline in [Newline::Lf, Newline::CrLf] {
            let end = newline.as_str();
            let doc = Doc::concat([text("a"), Doc::HardLine, Doc::HardLine, Doc::HardLine]);
            assert_eq!(render(&doc, MAX_WIDTH, newline), format!("a{end}"));
            assert_eq!(render(&text("a"), MAX_WIDTH, newline), format!("a{end}"));
            assert_eq!(render(&Doc::HardLine, MAX_WIDTH, newline), "");
            let doc = Doc::concat([text("a"), Doc::line_suffix("// b")]);
            assert_eq!(render(&doc, MAX_WIDTH, newline), format!("a // b{end}"));
        }
    }

    #[test]
    fn the_first_line_ending_is_the_files() {
        assert_eq!(detect_newline("a\r\nb\n"), Newline::CrLf);
        assert_eq!(detect_newline("a\nb\r\n"), Newline::Lf);
        assert_eq!(detect_newline("\r\n"), Newline::CrLf);
        assert_eq!(detect_newline("a\rb"), Newline::Lf);
        assert_eq!(detect_newline(""), Newline::Lf);
    }

    #[test]
    fn width_counts_columns() {
        assert_eq!(display_width("café"), 4);
        assert_eq!(display_width("e\u{301}"), 1);
        assert_eq!(display_width("日本"), 4);
        assert_eq!(display_width("😀"), 2);
    }

    #[test]
    fn concat_flattens_and_drops_only_nil() {
        let nested = Doc::concat([
            Doc::Nil,
            text("a"),
            Doc::concat([text("b"), Doc::Line]),
            text(""),
        ]);
        assert_eq!(nested, Doc::Concat(vec![text("a"), text("b"), Doc::Line]));
        assert_eq!(Doc::concat([Doc::Nil]), Doc::Nil);
    }

    #[test]
    #[should_panic(expected = "holds no newline")]
    fn a_text_with_a_newline_is_refused() {
        Doc::text("a\nb");
    }

    #[test]
    #[should_panic(expected = "holds no newline")]
    fn a_comment_with_a_newline_is_refused() {
        Doc::line_suffix("// a\nb");
    }

    /// The items of a list that `list` printed.
    fn read_list(printed: &str) -> Vec<(String, Option<String>)> {
        let inner = printed.trim_end().strip_prefix("f(").expect("a list");
        let inner = inner.strip_suffix(')').expect("a list");
        let mut items: Vec<(String, Option<String>)> = Vec::new();
        for line in inner.lines() {
            let (code, comment) = match line.split_once("//") {
                Some((code, comment)) => (code, Some(format!("//{comment}"))),
                None => (line, None),
            };
            let names = code.split(',').map(str::trim).filter(|n| !n.is_empty());
            items.extend(names.map(|n| (n.to_string(), None)));
            if comment.is_some() {
                items.last_mut().expect("an item").1 = comment;
            }
        }
        items
    }

    /// The rows of a table that `decide` printed.
    fn read_table(printed: &str) -> Vec<TableRow> {
        let inner = printed.strip_prefix("decide {").expect("a table");
        let inner = inner.strip_suffix("}\n").expect("a table");
        let read = |printed: &str| {
            let (code, comment) = match printed.split_once("//") {
                Some((code, comment)) => (code, Some(format!("//{}", comment.trim_end()))),
                None => (printed, None),
            };
            let (lhs, rhs) = code.split_once("=>").expect("an arrow");
            let lhs = format!("| {}", lhs.trim());
            row(&lhs, rhs.trim(), comment.as_deref())
        };
        inner.split("| ").skip(1).map(read).collect()
    }

    #[test]
    fn printing_what_was_printed_changes_nothing() {
        for size in 70..110 {
            let long = "x".repeat(size);
            for comment in [None, Some("// why".to_string())] {
                let mut source = items(&["a", &long, "c"]);
                source[1].1 = comment.clone();
                let once = lf(&list("f", &source));
                assert_eq!(read_list(&once), source);
                assert_eq!(lf(&list("f", &read_list(&once))), once);

                let rows = vec![
                    row("| otherwise", "a", None),
                    row("| b", &long, comment.as_deref()),
                ];
                let once = lf(&decide(rows.clone()));
                assert_eq!(read_table(&once), rows);
                assert_eq!(lf(&decide(read_table(&once))), once);
            }
        }
    }
}
