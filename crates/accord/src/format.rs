//! The formatter: one layout for every file, with nothing to configure.
//!
//! [`print`] turns a file's lossless tree into a document and [`doc`] lays it
//! out. A formatter that lost a token or a comment would change a program
//! silently, so [`format_source`] compares what it printed with what it read
//! and gives no text when they differ.

mod doc;
mod print;

use std::fmt;

use crate::syntax::{SyntaxElement, SyntaxToken, SyntaxTree, TokenKind, parse_tree};

/// Why a file has no formatted text.
#[derive(Clone, Debug, PartialEq)]
pub enum FormatError {
    /// The source doesn't lex or parse.
    Parse(crate::Diagnostic),
    /// The formatter would have changed more than the layout: a defect of
    /// its own. The source must be left as it is.
    Fault(String),
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(diagnostic) => {
                write!(f, "line {}: {}", diagnostic.line, diagnostic.message)
            }
            Self::Fault(reason) => write!(f, "the formatter failed: {reason}"),
        }
    }
}

impl std::error::Error for FormatError {}

/// `source` in Accord's layout, with the line ending its first line has.
/// Formatting the result again gives the same text.
///
/// Only spacing, line breaks and the comma after a list's last item differ
/// from `source`; anything else is a [`FormatError::Fault`]. It recurses as
/// the parser does, so it needs [`crate::STACK`].
pub fn format_source(source: &str) -> Result<String, FormatError> {
    let tree = parse_tree(source).map_err(FormatError::Parse)?;
    if tree.text() != source {
        return Err(FormatError::Fault("its tree isn't the source".to_string()));
    }
    let newline = doc::detect_newline(source);
    let print = |tree: &SyntaxTree| doc::render(&print::file(tree), doc::MAX_WIDTH, newline);
    let formatted = print(&tree);
    if print(&checked(&tree, &formatted)?) != formatted {
        return Err(FormatError::Fault(
            "its output isn't stable: formatting it again changes it".to_string(),
        ));
    }
    Ok(formatted)
}

/// The tree of `formatted`, if it holds what `source` does.
fn checked(source: &SyntaxTree, formatted: &str) -> Result<SyntaxTree, FormatError> {
    let printed = parse_tree(formatted).map_err(|error| {
        FormatError::Fault(format!(
            "its output doesn't parse: line {}: {}",
            error.line, error.message
        ))
    })?;
    same("token", &code(source), &code(&printed))?;
    same("comment", &comments(source), &comments(&printed))?;
    Ok(printed)
}

/// Every token but trivia and a comma right before a closing bracket.
fn code(tree: &SyntaxTree) -> Vec<SyntaxToken<'_>> {
    let symbol = |token: SyntaxToken, of: &[&str]| {
        token.kind() == TokenKind::Symbol && of.contains(&token.text())
    };
    let mut out: Vec<SyntaxToken> = Vec::new();
    for token in tokens(tree).filter(|token| !token.kind().is_trivia()) {
        let closes = symbol(token, &[")", "]", "}"]);
        if closes && out.last().is_some_and(|last| symbol(*last, &[","])) {
            out.pop();
        }
        out.push(token);
    }
    out
}

fn comments(tree: &SyntaxTree) -> Vec<SyntaxToken<'_>> {
    tokens(tree)
        .filter(|token| matches!(token.kind(), TokenKind::Comment | TokenKind::DocComment))
        .collect()
}

/// Every token and trivium of the file, in order.
fn tokens(tree: &SyntaxTree) -> impl Iterator<Item = SyntaxToken<'_>> {
    let mut first = tree.root().children().next();
    while let Some(SyntaxElement::Node(node)) = first {
        first = node.children().next();
    }
    let first = first.and_then(|element| match element {
        SyntaxElement::Token(token) => Some(token),
        SyntaxElement::Node(_) => None,
    });
    std::iter::successors(first, |token| token.next())
}

/// A fault at the first of the `what`s that differ. The space that ends a
/// comment is no part of it; a token has none.
fn same(what: &str, source: &[SyntaxToken], printed: &[SyntaxToken]) -> Result<(), FormatError> {
    let at = source
        .iter()
        .zip(printed)
        .take_while(|(source, printed)| {
            source.kind() == printed.kind() && source.text().trim() == printed.text().trim()
        })
        .count();
    if at == source.len() && at == printed.len() {
        return Ok(());
    }
    let name = |tokens: &[SyntaxToken]| match tokens.get(at) {
        Some(token) => format!("`{}` of a {:?}", token.text(), token.parent().kind()),
        None => "nothing".to_string(),
    };
    Err(FormatError::Fault(format!(
        "{what} {} is {} in the source and {} in its output",
        at + 1,
        name(source),
        name(printed)
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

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

    /// Every conformance and site file that parses, with its name.
    fn corpus() -> Vec<(String, String)> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut paths = Vec::new();
        files(&root.join("conformance"), &mut paths);
        files(&root.join("site/examples"), &mut paths);
        let read = |path: PathBuf| {
            let source = std::fs::read_to_string(&path).expect("UTF-8");
            (path.display().to_string(), source)
        };
        let corpus: Vec<_> = paths
            .into_iter()
            .map(read)
            .filter(|(_, source)| parse_tree(source).is_ok())
            .collect();
        assert!(corpus.len() > 300, "only {} files parsed", corpus.len());
        corpus
    }

    fn format(source: &str) -> String {
        format_source(source).unwrap_or_else(|error| panic!("{error}\n{source}"))
    }

    /// Formats `source` and checks that the result is stable.
    fn stable(name: &str, source: &str) -> String {
        let once = format_source(source).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(format_source(&once), Ok(once.clone()), "{name}");
        once
    }

    #[test]
    fn every_file_formats_and_stays_as_formatted() {
        for (name, source) in corpus() {
            let once = stable(&name, &source);
            let printed = parse_tree(&once).expect("parses");
            let settled = doc::render(&print::file(&printed), doc::MAX_WIDTH, doc::Newline::Lf);
            assert_eq!(settled, once, "{name} is printed once");
            assert!(once.ends_with('\n') && !once.ends_with("\n\n"), "{name}");
            assert!(!once.contains("\n\n\n"), "{name}");
            assert!(once.lines().all(|line| line.trim_end() == line), "{name}");
            // What the conformance tests read stays where they read it.
            for (line, start) in [(0, "// expect:"), (1, "// open:")] {
                let written = source.lines().nth(line).filter(|l| l.starts_with(start));
                if written.is_some() {
                    assert_eq!(once.lines().nth(line), written, "{name}");
                }
            }
        }
    }

    #[test]
    fn a_files_line_ending_is_kept() {
        for (name, source) in corpus() {
            let lf = source.replace("\r\n", "\n");
            let crlf = stable(&name, &lf.replace('\n', "\r\n"));
            assert_eq!(crlf.matches('\n').count(), crlf.matches("\r\n").count());
            assert_eq!(crlf.replace("\r\n", "\n"), format(&lf), "{name}");
        }
    }

    /// The tokens of `source` that aren't trivia, each with whether the next
    /// must stay beside it: a package's name and its declaration's, or an
    /// `import` and its name.
    fn pieces(source: &str) -> Vec<(String, bool)> {
        use crate::syntax::NodeKind;
        let tree = parse_tree(source).expect("parses");
        tokens(&tree)
            .filter(|token| !token.kind().is_trivia())
            .map(|token| {
                let node = token.parent();
                let whole = matches!(node.kind(), NodeKind::QualifiedName | NodeKind::Import);
                let joined = whole && token.range().end < node.range().end;
                (token.text().to_string(), joined)
            })
            .collect()
    }

    /// `pieces` with `between` between each two that may be apart.
    fn spaced(pieces: &[(String, bool)], between: impl Fn(usize) -> String) -> String {
        let mut out = String::new();
        for (index, (text, joined)) in pieces.iter().enumerate() {
            out.push_str(text);
            if !joined {
                out.push_str(&between(index));
            } else if text == "import" {
                out.push(' ');
            }
        }
        out
    }

    #[test]
    fn the_layout_ignores_the_sources_line_breaks() {
        for (name, source) in corpus() {
            let pieces = pieces(&source);
            let one_line = stable(&name, &spaced(&pieces, |_| " ".to_string()));
            let line_each = stable(&name, &spaced(&pieces, |_| "\n".to_string()));
            assert_eq!(one_line, line_each, "{name}");
        }
    }

    #[test]
    fn a_comment_may_stand_between_any_two_tokens() {
        let comments = [
            |at: usize| format!(" // c{at}\n"),
            |at: usize| format!("\n// c{at}\n"),
            |at: usize| format!(" /// c{at}\n\n\n// d{at}\n\n"),
        ];
        for (index, (name, source)) in corpus().iter().enumerate() {
            let pieces = pieces(source);
            // The few longest files hold nothing the others don't.
            if pieces.len() > 1500 {
                continue;
            }
            let comment = comments[index % comments.len()];
            stable(name, &spaced(&pieces, comment));
            // Few enough that most lists may still take one line.
            let some = |at: usize| match at % 7 == index % 7 {
                true => comment(at),
                false => " ".to_string(),
            };
            stable(name, &spaced(&pieces, some));
        }
    }

    #[test]
    fn only_a_text_goes_past_the_width() {
        for (name, source) in corpus() {
            for line in format(&source).lines() {
                let wide = doc::display_width(line) > doc::MAX_WIDTH;
                // 120 `not`s in a row have no place to break either.
                let whole = line.contains("//") || line.contains('"') || line.contains("not (not");
                assert!(!wide || whole, "{name}: {line}");
            }
        }
    }

    /// `source` formats as `formatted`, which stays as it is.
    #[track_caller]
    fn check(source: &str, formatted: &str) {
        assert_eq!(format(source), formatted);
        assert_eq!(format(formatted), formatted);
    }

    /// As [`check`], of a file already in the layout.
    #[track_caller]
    fn kept(source: &str) {
        check(source, source);
    }

    #[test]
    fn a_file_of_no_declarations() {
        for source in ["", " ", "\n\n", "\r\n \t\r\n"] {
            check(source, "");
        }
        check("\n\n// a  \n\n\n\n/// b\n//// c", "// a\n\n/// b\n//// c\n");
        check("// a\r\n\r\n\r\n// b", "// a\r\n\r\n// b\r\n");
    }

    #[test]
    fn declarations_are_a_blank_line_apart() {
        check(
            "// expect: error
// open: none
import p
import q
enum E{A,B(x:i32,)=\"b\",}
pub record R<T:Eq,U>{x:Map<Text,List<T>>,y:q.T}
runtime type C
runtime  fn f( ) -> C/{stdin,}
runtime fn g(c:C)->i32


runtime fn h() -> i32 intent \"why\"
example f(x:1,)==R{x:Map . empty}
example M s(a:-1) gives not a==b
example g()==[1,2,]
// about k
fn k()->i32{1} // end
// after k

/// about l
spec fn l()->i32{k()}
// last",
            "// expect: error
// open: none
import p
import q

enum E { A, B(x: i32) = \"b\" }

pub record R<T: Eq, U> { x: Map<Text, List<T>>, y: q.T }

runtime type C
runtime fn f() -> C / { stdin }
runtime fn g(c: C) -> i32

runtime fn h() -> i32
    intent \"why\"

example f(x: 1) == R { x: Map.empty }
example M
    s(a: -1)
    gives not a == b
example g() == [1, 2]

// about k
fn k() -> i32
{
    1
} // end
// after k

/// about l
spec fn l() -> i32
{
    k()
}
// last
",
        );
    }

    #[test]
    fn a_function_s_clauses_and_body() {
        check(
            "pub fn f<K:Ord>(a:K)->i32/{files_read,stdout} intent \"a  b\" requires a and b
ensures x implies y open when z

decreases n{let a=1 let b=-a


a+b*(a-b)}
fn g(n:i32)->i32 requires n>0 decide{|n>50=>1|otherwise=>2}",
            "pub fn f<K: Ord>(a: K) -> i32 / { files_read, stdout }
    intent \"a  b\"
    requires a and b
    ensures x implies y
    open when z

    decreases n
{
    let a = 1
    let b = -a

    a + b * (a - b)
}

fn g(n: i32) -> i32
    requires n > 0
decide {
    | n > 50    => 1
    | otherwise => 2
}
",
        );
    }

    #[test]
    fn a_machine_s_members() {
        check(
            "machine M{intent \"i\" state{a:i32}
init s(){next{a:0}}


init t(b:i32) requires b>0{let c=b next{a:c,}}
event u() decide{|a>1=>next{}|otherwise=>let c=1 next{a:c}}
event v(){if a>1{next{a:0}}else if a>0{next{}}else{next{a:1}}}
fn w()->i32{a}
helper invariant x:a>=0
invariant y:a<9
// end
}",
            "machine M {
    intent \"i\"
    state {
        a: i32,
    }
    init s() {
        next { a: 0 }
    }

    init t(b: i32)
        requires b > 0
    {
        let c = b
        next { a: c }
    }
    event u() decide {
        | a > 1 => next {}
        | otherwise =>
            let c = 1
            next { a: c }
    }
    event v() {
        if a > 1 { next { a: 0 } } else if a > 0 { next {} } else { next { a: 1 } }
    }
    fn w() -> i32
    {
        a
    }
    helper invariant x: a >= 0
    invariant y: a < 9
    // end
}
",
        );
    }

    #[test]
    fn forms_over_a_list_and_tables() {
        check(
            "fn f()->T{let a=all i in indices(xs):xs[i]>0 let b=for x in xs where x.y:x
let c=group x in xs where x.y by x.z let d=sort x in xs by x let e=sum x in xs:x
let g=fold x in xs from r=a:step(r:r,x:x)until r.done
let h=slice(t,1,length(t))
match fold x in xs from M.start():take(x:x){|Ended(s)=>{let z=s z}|Interrupted(state:_,message:m,)=>m}}",
            "fn f() -> T
{
    let a = all i in indices(xs): xs[i] > 0
    let b = for x in xs where x.y: x
    let c = group x in xs where x.y by x.z
    let d = sort x in xs by x
    let e = sum x in xs: x
    let g = fold x in xs from r = a: step(r: r, x: x) until r.done
    let h = slice(t, 1, length(t))
    match fold x in xs from M.start(): take(x: x) {
        | Ended(s) => {
            let z = s
            z
        }
        | Interrupted(state: _, message: m) => m
    }
}
",
        );
        // The words of these forms are names too.
        kept(
            "fn f() -> T\n{\n    fold from in xs from until = by: step(until: until) until where\n}\n",
        );
        kept("fn f() -> T\n{\n    sum by in xs where where: by\n}\n");
    }

    #[test]
    fn a_long_list_takes_a_line_per_item() {
        let long = "x".repeat(60);
        kept(&format!(
            "enum E {{
    A,
    B(
        {long}: i32,
        y{long}: i32,
    ),

    C = \"{long}\",
}}

record R {{
    {long}: i32,
    y{long}: i32,
}}

fn f(
    {long}: i32,
    y{long}: i32,
) -> i32
{{
    let a = [
        {long},
        y{long},
    ]
    let b = starts_with(
        {long},
        y{long}
    )
    let c = f(a: [
        {long},
        y{long},
    ])
    R {{
        {long}: 1,
        y{long}: f(1),
    }}
}}
"
        ));
    }

    #[test]
    fn a_long_condition_breaks_before_its_operators() {
        let long = "x".repeat(40);
        kept(&format!(
            "fn f() -> Bool
    requires {long} > 0
        and not {long}
        and {long} == 1
    ensures {long}
        implies {long}
            or {long}
            or c and d
    ensures {long}
            and {long}
            and {long}
        implies result
    ensures all i in {long}:
        {long}[i] != {long}
{{
    if a
        and {long}
        and ({long} or b)
        and {long} {{
        b
    }} else {{
        c
    }}
}}
"
        ));
    }

    #[test]
    fn the_comma_that_breaking_adds_changes_no_layout() {
        // Around the length where a side's commas would tip the comparison.
        for size in 30..60 {
            let (left, right) = ("x".repeat(100), "y".repeat(size + 60));
            for comma in ["", ","] {
                let source = format!("fn f() -> Bool {{ g({left}, b{comma}) == {right} }}");
                stable("a comparison", &source);
            }
        }
    }

    #[test]
    fn a_table_too_wide_to_align_keeps_one_space() {
        let long = "x".repeat(80);
        kept(&format!(
            "fn f() -> i32
decide {{
    | a => {long}
    | b and c => {long}
    | otherwise =>
        y{long}{long}
}}
"
        ));
    }

    #[test]
    fn comments_stay_where_they_are() {
        kept(
            "// top

/// doc
fn f( // open
    a: i32, // a

    // own
    b: i32, // b
    // last
) -> i32 // result
    // first
    intent \"i\" // intent
    // second
    requires a // left
        // middle
        and b // right
// body
{ // brace
    // let
    let c = a // c

    // table
    match c { // rows
        // one
        | A    => 1 // one

        // two
        | B(x) => 2 // two
        // end
    }
    // value
} // done

// end
",
        );
        kept("fn f() -> i32\n{\n    g( // none\n    )\n}\n");
        kept("fn f() -> i32\n{\n    g(\n        // none\n    )\n}\n");
    }

    #[test]
    fn a_comment_before_a_comma_or_an_arrow_follows_it() {
        check(
            "fn f() -> i32 decide { | a // a\n => 1 | b => [1 // one\n , 2 // two\n] }",
            "fn f() -> i32
decide {
    | a => // a
        1
    | b => [
        1, // one
        2, // two
    ]
}
",
        );
    }

    #[test]
    fn a_comment_after_an_item_leaves_it_on_one_line() {
        check(
            "fn f() -> i32 requires a and b // why\n{ g(a, b) // not\n}",
            "fn f() -> i32\n    requires a and b // why\n{\n    g(a, b) // not\n}\n",
        );
    }

    #[test]
    fn what_does_not_parse_is_an_error() {
        let error = format_source("fn f() -> i32\n{ 1 + }").expect_err("no operand");
        let FormatError::Parse(diagnostic) = &error else {
            panic!("a diagnostic, not {error:?}")
        };
        assert_eq!(diagnostic.line, 2);
        assert_eq!(error.to_string(), format!("line 2: {}", diagnostic.message));
        assert!(matches!(
            format_source("\"open"),
            Err(FormatError::Parse(_))
        ));
    }

    #[test]
    fn an_output_that_differs_is_a_fault() {
        let source = "fn f() -> i32\n{\n    g([a, b], 1) // why\n}\n";
        let tree = parse_tree(source).expect("parses");
        let fault = |formatted: &str| match checked(&tree, formatted) {
            Ok(_) => String::new(),
            Err(error) => error.to_string(),
        };
        assert_eq!(fault(source), "");
        assert_eq!(fault("fn f() -> i32 {g([a,b,],1,)// why \n}"), "");
        for (from, to, what) in [
            ("g(", "h(", "token 8 is `g`"),
            ("a, b", "b, a", "token 11 is `a`"),
            ("[a, b]", "([a, b])", "token 10 is `[`"),
            (", 1", "", "token 15 is `,`"),
            ("1)", "\"1\")", "token 16 is `1`"),
            ("// why", "// Why", "comment 1 is `// why`"),
            ("// why", "/// why", "comment 1 is `// why`"),
            ("// why", "", "comment 1 is `// why`"),
            ("// why", "// why\n// not", "comment 2 is nothing"),
            ("1)", "1", "doesn't parse"),
        ] {
            let fault = fault(&source.replace(from, to));
            assert!(fault.contains(what), "{to}: {fault}");
        }
    }
}
