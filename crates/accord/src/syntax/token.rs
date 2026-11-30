//! Splits source text into words, symbols and strings, each with its line
//! and column. `//` starts a comment, except inside a string.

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

/// Longer symbols first, so `->`, `<=` and the like aren't read as two.
const SYMBOLS: [&str; 23] = [
    "->", "=>", "==", "!=", "<=", ">=", "<", ">", "=", "+", "-", "*", "/", "(", ")", "{", "}", "[",
    "]", ":", ",", ".", "|",
];

pub(super) fn tokenize(source: &str) -> Result<Vec<(Token, usize, usize)>, Diagnostic> {
    let mut tokens = Vec::new();
    for (index, raw) in source.lines().enumerate() {
        let line = index + 1;
        let text = raw;
        let mut rest = text;
        while let Some(start) = rest.find(|c: char| !c.is_whitespace()) {
            let at = text.len() - rest.len() + start;
            rest = &rest[start..];
            if rest.starts_with("//") {
                break;
            }
            if let Some(inner) = rest.strip_prefix('"') {
                let (text, used) =
                    literal(inner).map_err(|message| Diagnostic::new(line, message))?;
                tokens.push((Token::Str(text, used + 1), line, at));
                rest = &inner[used..];
                continue;
            }
            if let Some(sym) = SYMBOLS.iter().find(|s| rest.starts_with(**s)) {
                tokens.push((Token::Sym(sym), line, at));
                rest = &rest[sym.len()..];
                continue;
            }
            let len = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            if len == 0 {
                let found = rest.chars().next().unwrap_or(' ');
                let message = if found == '%' {
                    format!("`{found}` isn't supported yet")
                } else {
                    format!("unexpected character `{found}`")
                };
                return Err(Diagnostic::new(line, message));
            }
            tokens.push((Token::Word(rest[..len].to_string()), line, at));
            rest = &rest[len..];
        }
    }
    Ok(tokens)
}
