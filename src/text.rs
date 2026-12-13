//! Conversions between byte offsets, tree-sitter points and LSP positions.

use lsp_types::{Position, Range};
use tree_sitter::Point;

/// The unit in which the client counts the character offset of a position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    #[default]
    Utf16,
}

/// The byte offsets of the line starts of a text.
#[derive(Clone, Debug, Default)]
pub struct LineIndex {
    starts: Vec<usize>,
    encoding: Encoding,
}

impl LineIndex {
    /// Builds the index of a text.
    pub fn new(text: &str, encoding: Encoding) -> LineIndex {
        let mut starts = vec![0];
        starts.extend(text.bytes().enumerate().filter(|(_, byte)| *byte == b'\n').map(|(index, _)| index + 1));
        LineIndex { starts, encoding }
    }

    /// Returns the number of lines, counting the line after a final line break.
    pub fn line_count(&self) -> usize {
        self.starts.len()
    }

    /// Returns the byte offset of the start of a line, or the text length for a line after the end.
    pub fn line_start(&self, line: usize, text: &str) -> usize {
        self.starts.get(line).copied().unwrap_or(text.len())
    }

    /// Returns the byte range of a line without its line break.
    pub fn line_range(&self, line: usize, text: &str) -> std::ops::Range<usize> {
        let start = self.line_start(line, text);
        let mut end = self.starts.get(line + 1).map(|next| next - 1).unwrap_or(text.len());
        if end > start && text.as_bytes()[end - 1] == b'\r' {
            end -= 1;
        }
        start..end.max(start)
    }

    /// Returns the byte offset of an LSP position, clamped to the line and the text.
    pub fn offset(&self, position: Position, text: &str) -> usize {
        let line = position.line as usize;
        if line >= self.starts.len() {
            return text.len();
        }
        let range = self.line_range(line, text);
        let line_text = &text[range.clone()];
        let wanted = position.character as usize;
        let mut units = 0;
        for (index, character) in line_text.char_indices() {
            if units >= wanted {
                return range.start + index;
            }
            units += self.units(character);
        }
        range.end
    }

    /// Returns the LSP position of a byte offset.
    pub fn position(&self, offset: usize, text: &str) -> Position {
        let offset = floor_char_boundary(text, offset.min(text.len()));
        let line = self.starts.partition_point(|start| *start <= offset) - 1;
        let start = self.starts[line];
        let character: usize = text[start..offset].chars().map(|character| self.units(character)).sum();
        Position::new(line as u32, character as u32)
    }

    /// Returns the LSP range of a byte range.
    pub fn range(&self, range: std::ops::Range<usize>, text: &str) -> Range {
        Range::new(self.position(range.start, text), self.position(range.end, text))
    }

    /// Returns the tree-sitter point of a byte offset.
    pub fn point(&self, offset: usize) -> Point {
        let line = self.starts.partition_point(|start| *start <= offset) - 1;
        Point::new(line, offset - self.starts[line])
    }

    /// Returns the number of code units of a character in the encoding of the client.
    pub fn units(&self, character: char) -> usize {
        match self.encoding {
            Encoding::Utf8 => character.len_utf8(),
            Encoding::Utf16 => character.len_utf16(),
        }
    }
}

/// Returns the largest character boundary at or before a byte offset.
pub fn floor_char_boundary(text: &str, mut offset: usize) -> usize {
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// Returns true when a position lies inside a range, including its end.
pub fn contains(range: &Range, position: Position) -> bool {
    range.start <= position && position <= range.end
}

/// Returns true when the first range lies inside the second.
pub fn within(inner: &Range, outer: &Range) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

#[cfg(test)]
mod tests {
    use super::{Encoding, LineIndex};
    use lsp_types::Position;

    #[test]
    fn converts_between_offsets_and_utf16_positions() {
        let text = "data a;\n  x = 'é😀';\nrun;\n";
        let index = LineIndex::new(text, Encoding::Utf16);
        let offset = text.find("';").unwrap();
        let position = index.position(offset, text);
        assert_eq!(position, Position::new(1, 10));
        assert_eq!(index.offset(position, text), offset);
        assert_eq!(index.offset(Position::new(9, 0), text), text.len());
        assert_eq!(index.point(text.find("run").unwrap()), tree_sitter::Point::new(2, 0));
    }

    #[test]
    fn counts_bytes_in_utf8_positions() {
        let text = "x = 'é';";
        let index = LineIndex::new(text, Encoding::Utf8);
        assert_eq!(index.position(text.len(), text), Position::new(0, 9));
    }
}
