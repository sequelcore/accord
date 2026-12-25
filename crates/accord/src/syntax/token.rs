//! Splits source text into words, symbols and strings, each with its line
//! and column, and keeps the trivia between them for the lossless tree.
//! `//` starts a comment, except inside a string.

use super::text::literal;
use crate::Diagnostic;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Token {
    Word(String),
    Sym(&'static str),
    /// A string literal: the text it stands for, with its escapes read, and
    /// how many bytes it takes in the source, quotes included.
    Str(String, usize),
}

impl Token {
    /// How many bytes it takes in the source.
    pub(super) fn width(&self) -> usize {
        match self {
            Token::Word(word) => word.len(),
            Token::Sym(sym) => sym.len(),
            Token::Str(_, width) => *width,
        }
    }
}

/// Longer symbols first, so `->`, `<=` and the like aren't read as two.
const SYMBOLS: [&str; 23] = [
    "->", "=>", "==", "!=", "<=", ">=", "<", ">", "=", "+", "-", "*", "/", "(", ")", "{", "}", "[",
    "]", ":", ",", ".", "|",
];

/// What separates tokens and carries no meaning. A line break is a trivium
/// of its own, `\n` or `\r\n`, and a comment ends before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Trivia {
    /// White space within a line.
    Whitespace,
    Newline,
    /// `//` to the end of the line.
    Comment,
    /// `///`, and no fourth `/`, to the end of the line.
    DocComment,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Lexeme {
    Token(Token),
    Trivia(Trivia),
}

/// One piece of the source: `source[start..end]`, and where it starts, as a
/// one-based line and a byte column.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Piece {
    pub(super) lexeme: Lexeme,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) line: usize,
    pub(super) column: usize,
}

/// The tokens the parser reads, each with its line and column.
pub(super) fn tokenize(source: &str) -> Result<Vec<(Token, usize, usize)>, Diagnostic> {
    Ok(lossless(source)?
        .into_iter()
        .filter_map(|piece| match piece.lexeme {
            Lexeme::Token(token) => Some((token, piece.line, piece.column)),
            Lexeme::Trivia(_) => None,
        })
        .collect())
}

/// Every piece of `source`, trivia included, in order and with no gap: put
/// together, they are `source`.
pub(super) fn lossless(source: &str) -> Result<Vec<Piece>, Diagnostic> {
    let mut pieces = Vec::new();
    let mut offset = 0;
    for (index, full) in source.split_inclusive('\n').enumerate() {
        let line = index + 1;
        // A line as `str::lines` gives it, which is how positions count.
        let text = full
            .strip_suffix('\n')
            .map_or(full, |text| text.strip_suffix('\r').unwrap_or(text));
        let mut column = 0;
        while column < text.len() {
            let (lexeme, len) =
                next(&text[column..]).map_err(|message| Diagnostic::new(line, message))?;
            pieces.push(Piece {
                lexeme,
                start: offset + column,
                end: offset + column + len,
                line,
                column,
            });
            column += len;
        }
        if text.len() < full.len() {
            pieces.push(Piece {
                lexeme: Lexeme::Trivia(Trivia::Newline),
                start: offset + text.len(),
                end: offset + full.len(),
                line,
                column: text.len(),
            });
        }
        offset += full.len();
    }
    Ok(pieces)
}

/// The piece that starts `rest`, which isn't empty and is on one line, and
/// how many bytes it takes; or why there is none.
fn next(rest: &str) -> Result<(Lexeme, usize), String> {
    let until = |stop: fn(char) -> bool| rest.find(stop).unwrap_or(rest.len());
    let space = until(|c| !c.is_whitespace());
    if space > 0 {
        return Ok((Lexeme::Trivia(Trivia::Whitespace), space));
    }
    if rest.starts_with("//") {
        let doc = rest.starts_with("///") && !rest.starts_with("////");
        let comment = if doc {
            Trivia::DocComment
        } else {
            Trivia::Comment
        };
        return Ok((Lexeme::Trivia(comment), rest.len()));
    }
    if let Some(inner) = rest.strip_prefix('"') {
        let (text, used) = literal(inner)?;
        return Ok((Lexeme::Token(Token::Str(text, used + 1)), used + 1));
    }
    if let Some(sym) = SYMBOLS.iter().find(|s| rest.starts_with(**s)) {
        return Ok((Lexeme::Token(Token::Sym(sym)), sym.len()));
    }
    let len = until(|c| !(c.is_alphanumeric() || c == '_'));
    if len == 0 {
        let found = rest.chars().next().unwrap_or(' ');
        return Err(if found == '%' {
            format!("`{found}` isn't supported yet")
        } else {
            format!("unexpected character `{found}`")
        });
    }
    Ok((Lexeme::Token(Token::Word(rest[..len].to_string())), len))
}
