//! Byte offsets and LSP positions, which count UTF-16 code units.
//!
//! A [`LineIndex`] reads its text once and owns what it needs, so a server
//! can keep one beside each document. A lookup is a binary search, whatever
//! the length of the line.

/// A place in a document, both parts counted from zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Position {
    pub(crate) line: u32,
    /// UTF-16 code units from the start of the line.
    pub(crate) character: u32,
}

/// A span of a document; `end` is exclusive and never precedes `start`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Range {
    pub(crate) start: Position,
    pub(crate) end: Position,
}

/// A character that UTF-8 and UTF-16 encode in different lengths.
#[derive(Clone, Copy, Debug)]
struct Wide {
    /// Where it starts in the text, in bytes.
    byte: usize,
    /// Where it starts in the text, in UTF-16 code units.
    unit: usize,
    bytes: usize,
    units: usize,
}

/// The lines of one text and its characters outside ASCII.
#[derive(Clone, Debug)]
pub(crate) struct LineIndex {
    /// Each line's bytes without its terminator: `\n`, `\r\n` or a lone `\r`,
    /// as LSP defines them.
    lines: Vec<(usize, usize)>,
    /// Each compiler line's bytes without surrounding whitespace. The
    /// compiler ends a line at `\n` alone, so a lone `\r` makes these differ
    /// from `lines`.
    trimmed: Vec<(usize, usize)>,
    wide: Vec<Wide>,
    len: usize,
}

impl LineIndex {
    pub(crate) fn new(text: &str) -> Self {
        let mut lines = Vec::new();
        let mut wide = Vec::new();
        let (mut start, mut unit) = (0, 0);
        let mut chars = text.char_indices().peekable();
        while let Some((at, c)) = chars.next() {
            let (bytes, units) = (c.len_utf8(), c.len_utf16());
            if bytes != units {
                wide.push(Wide {
                    byte: at,
                    unit,
                    bytes,
                    units,
                });
            }
            unit += units;
            if c == '\n' || c == '\r' {
                lines.push((start, at));
                start = at + 1;
                if c == '\r' && chars.next_if(|(_, next)| *next == '\n').is_some() {
                    unit += 1;
                    start += 1;
                }
            }
        }
        lines.push((start, text.len()));

        let mut at = 0;
        let trimmed = text
            .split('\n')
            .map(|line| {
                let from = at;
                at += line.len() + 1;
                let content = line.trim_start();
                if content.is_empty() {
                    return (from, from);
                }
                let first = from + line.len() - content.len();
                (first, first + content.trim_end().len())
            })
            .collect();

        Self {
            lines,
            trimmed,
            wide,
            len: text.len(),
        }
    }

    /// The position of a byte offset. An offset past the text is its end, one
    /// inside a character is that character's start, and one inside a line's
    /// terminator is the end of that line.
    pub(crate) fn byte_to_utf16(&self, offset: usize) -> Position {
        let offset = offset.min(self.len);
        // The first line starts at 0, so at least one line starts by `offset`.
        let line = self.lines.partition_point(|(start, _)| *start <= offset) - 1;
        let (start, end) = self.lines[line];
        let character = self.unit(offset.min(end)) - self.unit(start);
        Position {
            line: saturate(line),
            character: saturate(character),
        }
    }

    /// The byte offset of a position, always on a character boundary. A line
    /// past the text is the text's end, a character past its line is that
    /// line's end, and one inside a surrogate pair is the pair's start.
    pub(crate) fn utf16_to_byte(&self, position: Position) -> usize {
        let line = usize::try_from(position.line).unwrap_or(usize::MAX);
        let Some(&(start, end)) = self.lines.get(line) else {
            return self.len;
        };
        let character = usize::try_from(position.character).unwrap_or(usize::MAX);
        let unit = self.unit(start).saturating_add(character);
        if unit >= self.unit(end) {
            return end;
        }
        let before = self.wide.partition_point(|wide| wide.unit < unit);
        match before.checked_sub(1).map(|last| self.wide[last]) {
            None => unit,
            Some(wide) if unit < wide.unit + wide.units => wide.byte,
            Some(wide) => wide.byte + wide.bytes + (unit - wide.unit - wide.units),
        }
    }

    /// The range between two byte offsets, given in either order.
    pub(crate) fn range_to_lsp(&self, start: usize, end: usize) -> Range {
        Range {
            start: self.byte_to_utf16(start.min(end)),
            end: self.byte_to_utf16(start.max(end)),
        }
    }

    /// The text of a compiler line, counted from one, without the whitespace
    /// around it. A blank line gives an empty range at its start, line 0 is
    /// read as line 1 and a line past the text as the last one.
    pub(crate) fn line_trimmed_range(&self, one_based_line: usize) -> Range {
        let line = one_based_line.saturating_sub(1).min(self.trimmed.len() - 1);
        let (start, end) = self.trimmed[line];
        self.range_to_lsp(start, end)
    }

    /// The UTF-16 code units before a byte offset.
    fn unit(&self, offset: usize) -> usize {
        let before = self.wide.partition_point(|wide| wide.byte < offset);
        match before.checked_sub(1).map(|last| self.wide[last]) {
            None => offset,
            Some(wide) if offset < wide.byte + wide.bytes => wide.unit,
            Some(wide) => wide.unit + wide.units + (offset - wide.byte - wide.bytes),
        }
    }
}

fn saturate(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: u32, character: u32) -> Position {
        Position { line, character }
    }

    fn span(start: Position, end: Position) -> Range {
        Range { start, end }
    }

    /// Whether an offset falls between a `\r` and its `\n`.
    fn splits_terminator(text: &str, offset: usize) -> bool {
        text[..offset].ends_with('\r') && text[offset..].starts_with('\n')
    }

    /// The position LSP defines, counted from the start of the text.
    fn counted(text: &str, offset: usize) -> Position {
        let offset = offset - usize::from(splits_terminator(text, offset));
        let before = text[..offset].replace("\r\n", "\n").replace('\r', "\n");
        let last = before.rsplit('\n').next().unwrap();
        at(
            saturate(before.matches('\n').count()),
            saturate(last.encode_utf16().count()),
        )
    }

    #[test]
    fn every_boundary_matches_a_plain_count_and_returns() {
        for text in [
            "",
            "\n",
            "\r",
            "\r\n",
            "a",
            "a\nb",
            "a\r\nb\r\n",
            "a\rb\r\rc\n\r\r\nd",
            "año𝑥 = 1\r\n😀😀b\rñ\n\n€",
            "😀",
            "\u{FEFF}let 𝑥\n",
        ] {
            let index = LineIndex::new(text);
            for offset in (0..=text.len()).filter(|at| text.is_char_boundary(*at)) {
                let position = index.byte_to_utf16(offset);
                assert_eq!(position, counted(text, offset), "{text:?} at {offset}");
                let back = offset - usize::from(splits_terminator(text, offset));
                assert_eq!(index.utf16_to_byte(position), back, "{text:?} at {offset}");
            }
        }
    }

    #[test]
    fn surrogate_pairs_count_two_units() {
        let index = LineIndex::new("a😀b");
        assert_eq!(index.byte_to_utf16(1), at(0, 1));
        assert_eq!(index.byte_to_utf16(5), at(0, 3));
        assert_eq!(index.byte_to_utf16(6), at(0, 4));
        // Inside the character, from either side.
        for offset in 2..5 {
            assert_eq!(index.byte_to_utf16(offset), at(0, 1));
        }
        assert_eq!(index.utf16_to_byte(at(0, 2)), 1);
        assert_eq!(index.utf16_to_byte(at(0, 3)), 5);
    }

    #[test]
    fn an_astral_identifier_has_its_utf16_width() {
        let text = "let año𝑥 = 1";
        let index = LineIndex::new(text);
        let start = text.find("año").unwrap();
        let end = start + "año𝑥".len();
        assert_eq!(index.range_to_lsp(start, end), span(at(0, 4), at(0, 9)));
    }

    #[test]
    fn each_terminator_ends_a_line() {
        let index = LineIndex::new("a\nb\r\nc\rd");
        for (offset, line) in [(0, 0), (2, 1), (5, 2), (7, 3)] {
            assert_eq!(index.byte_to_utf16(offset), at(line, 0));
            assert_eq!(index.utf16_to_byte(at(line, 0)), offset);
        }
        // Between `\r` and `\n`.
        assert_eq!(index.byte_to_utf16(4), at(1, 1));
        // A character past the line stops before its terminator.
        assert_eq!(index.utf16_to_byte(at(1, 9)), 3);
    }

    #[test]
    fn positions_outside_the_text_are_clamped() {
        for text in ["", "a", "ñ😀\r\nb", "a\n"] {
            let index = LineIndex::new(text);
            let end = index.byte_to_utf16(text.len());
            assert_eq!(index.byte_to_utf16(usize::MAX), end);
            assert_eq!(index.utf16_to_byte(at(u32::MAX, 0)), text.len());
            assert_eq!(index.utf16_to_byte(at(u32::MAX, u32::MAX)), text.len());
            for line in 0..4 {
                for character in (0..8).chain([u32::MAX]) {
                    let offset = index.utf16_to_byte(at(line, character));
                    assert!(text.is_char_boundary(offset));
                }
            }
        }
        let index = LineIndex::new("ñ😀\r\nb");
        assert_eq!(index.utf16_to_byte(at(0, u32::MAX)), 6);
    }

    #[test]
    fn an_inverted_range_is_put_in_order() {
        let index = LineIndex::new("ab\ncd");
        let range = span(at(0, 1), at(1, 1));
        assert_eq!(index.range_to_lsp(1, 4), range);
        assert_eq!(index.range_to_lsp(4, 1), range);
        assert_eq!(index.range_to_lsp(usize::MAX, 1), span(at(0, 1), at(1, 2)));
    }

    #[test]
    fn a_line_range_leaves_out_the_whitespace_around_it() {
        let index = LineIndex::new("one\r\n\t 😀 x \t\r\n   \r\nlast");
        assert_eq!(index.line_trimmed_range(1), span(at(0, 0), at(0, 3)));
        assert_eq!(index.line_trimmed_range(2), span(at(1, 2), at(1, 6)));
        assert_eq!(index.line_trimmed_range(3), span(at(2, 0), at(2, 0)));
        let last = span(at(3, 0), at(3, 4));
        assert_eq!(index.line_trimmed_range(4), last);
        assert_eq!(index.line_trimmed_range(usize::MAX), last);
        assert_eq!(index.line_trimmed_range(0), index.line_trimmed_range(1));
        assert_eq!(LineIndex::new("").line_trimmed_range(1), Range::default());
    }

    #[test]
    fn a_compiler_line_is_found_after_a_lone_carriage_return() {
        // The compiler's line 2 is the editor's third.
        let index = LineIndex::new("a\rb\n  c\n");
        assert_eq!(index.line_trimmed_range(2), span(at(2, 2), at(2, 3)));
    }

    #[test]
    fn a_long_line_is_not_read_again_for_each_lookup() {
        // Reading the line for each of these lookups would visit about 10^10
        // characters, so a rescan shows as a test that takes minutes.
        let text = "x😀".repeat(50_000);
        let index = LineIndex::new(&text);
        for pair in 0..50_000 {
            let position = at(0, saturate(pair * 3 + 1));
            assert_eq!(index.byte_to_utf16(pair * 5 + 1), position);
            assert_eq!(index.utf16_to_byte(position), pair * 5 + 1);
        }
    }
}
