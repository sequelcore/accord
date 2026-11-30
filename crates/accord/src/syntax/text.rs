//! Text literals: reading one's escapes, and writing a text back as one.
//!
//! A literal's escapes are `\n`, `\t`, `\r`, `\"`, `\\` and `\u{…}` with one
//! to six hex digits; any other backslash is an error. A control character,
//! and one that changes the direction text is shown in, can't stand for
//! itself: it is written as its escape, so a reader sees it.

/// The last character SMT-LIB's strings, and so a `Text`, hold.
const LAST_CHARACTER: u32 = 0x2FFFF;

/// Whether `c` may stand for itself in a literal.
fn shown_as_itself(c: char) -> bool {
    !(c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
}

/// How `c` is written in a literal: an escape, or itself.
fn written(c: char) -> String {
    match c {
        '"' => "\\\"".to_string(),
        '\\' => "\\\\".to_string(),
        '\n' => "\\n".to_string(),
        '\t' => "\\t".to_string(),
        '\r' => "\\r".to_string(),
        c if !shown_as_itself(c) => format!("\\u{{{:X}}}", u32::from(c)),
        c => c.to_string(),
    }
}

/// `text` as an Accord literal, quotes included; [`literal`] reads it back.
pub(crate) fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    text.chars().for_each(|c| out.push_str(&written(c)));
    out.push('"');
    out
}

/// The text a literal stands for, read from `inner`, which starts just
/// after its opening quote: the text, and how many bytes of `inner` the
/// literal takes, its closing quote included. Or why it isn't a literal.
pub(crate) fn literal(inner: &str) -> Result<(String, usize), String> {
    let mut text = String::new();
    let mut chars = inner.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Ok((text, at + 1)),
            '\\' => match chars.next() {
                Some((_, 'n')) => text.push('\n'),
                Some((_, 't')) => text.push('\t'),
                Some((_, 'r')) => text.push('\r'),
                Some((_, '"')) => text.push('"'),
                Some((_, '\\')) => text.push('\\'),
                Some((_, 'u')) => {
                    let rest = chars.as_str();
                    let digits = rest
                        .strip_prefix('{')
                        .and_then(|r| r.split_once('}'))
                        .map(|(digits, _)| digits)
                        .filter(|d| (1..=6).contains(&d.len()))
                        .filter(|d| d.chars().all(|c| c.is_ascii_hexdigit()))
                        .ok_or("`\\u{` takes one to six hex digits, then `}`")?;
                    let point = u32::from_str_radix(digits, 16).expect("hex digits");
                    text.push(character(point)?);
                    // `{`, the digits and `}`, all ASCII.
                    for _ in 0..digits.len() + 2 {
                        chars.next();
                    }
                }
                Some((_, other)) => {
                    return Err(format!(
                        "`\\{other}` isn't an escape: a text's escapes are `\\n`, `\\t`, `\\r`, `\\\"`, `\\\\` and `\\u{{…}}`"
                    ));
                }
                None => break,
            },
            c if u32::from(c) > LAST_CHARACTER => return Err(beyond(u32::from(c))),
            c if !shown_as_itself(c) => {
                return Err(format!(
                    "a text can't hold U+{:04X} as itself: write `{}`",
                    u32::from(c),
                    written(c)
                ));
            }
            c => text.push(c),
        }
    }
    Err("a string must end on its line".to_string())
}

/// The character an escape names, if a text can hold it.
fn character(point: u32) -> Result<char, String> {
    if (0xD800..=0xDFFF).contains(&point) {
        return Err(format!("U+{point:X} is a surrogate, not a character"));
    }
    if point > LAST_CHARACTER {
        return Err(beyond(point));
    }
    Ok(char::from_u32(point).expect("a scalar value"))
}

fn beyond(point: u32) -> String {
    format!("a text can't hold U+{point:X}: the solvers reason about characters up to U+2FFFF")
}

#[cfg(test)]
mod tests {
    use super::{literal, quoted};

    #[test]
    fn every_text_reads_back_as_written() {
        for text in [
            "",
            "plain",
            "say \"hi\"",
            "a\\u{41}",
            "line\n\ttab\r",
            "\u{0}\u{7F}\u{85}",
            "a\u{202E}b\u{2066}",
            "café 😀 \u{2FFFF}",
        ] {
            let written = quoted(text);
            assert_eq!(
                literal(&written[1..]),
                Ok((text.to_string(), written.len() - 1)),
                "{written}"
            );
        }
    }

    #[test]
    fn a_literal_ends_at_its_first_unescaped_quote() {
        assert_eq!(literal(r#"a\"b" + c"#), Ok(("a\"b".to_string(), 5)));
        assert_eq!(literal(r#"\\" x"#), Ok(("\\".to_string(), 3)));
        assert!(literal(r#"a\"#).is_err());
        assert!(literal("a").is_err());
    }
}
