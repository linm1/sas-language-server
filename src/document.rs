//! An open or indexed source file with its parse tree.

use lsp_types::{Position, Range, TextDocumentContentChangeEvent, Url};
use tree_sitter::{InputEdit, Node, Tree};

use crate::analysis::{self, FileSymbols};
use crate::language::Dialect;
use crate::text::{Encoding, LineIndex};

/// A DS2 or CASL program inside PROC DS2 or PROC CAS, parsed with its own grammar.
pub struct Embedded {
    pub dialect: Dialect,
    /// The byte offset of the program in the SAS text.
    pub offset: usize,
    pub text: String,
    pub tree: Tree,
}

/// A source file.
pub struct Document {
    pub uri: Url,
    pub dialect: Dialect,
    pub version: i32,
    pub text: String,
    pub lines: LineIndex,
    pub tree: Tree,
    pub embedded: Vec<Embedded>,
    pub symbols: FileSymbols,
    encoding: Encoding,
    /// True when an edit replaced the whole text, so the old tree cannot be reused.
    replaced: bool,
}

impl Document {
    /// Parses a text.
    pub fn new(uri: Url, dialect: Dialect, version: i32, text: String, encoding: Encoding) -> Document {
        let tree = dialect.parse(&text, None);
        let mut document = Document {
            uri,
            dialect,
            version,
            lines: LineIndex::new(&text, encoding),
            text,
            tree,
            embedded: Vec::new(),
            symbols: FileSymbols::default(),
            encoding,
            replaced: false,
        };
        document.refresh();
        document
    }

    /// Applies the changes of a didChange notification and parses the text again incrementally.
    pub fn apply_changes(&mut self, version: i32, changes: Vec<TextDocumentContentChangeEvent>) {
        self.edit(version, changes);
        self.reparse();
    }

    /// Applies the changes of a didChange notification to the text and the old tree without parsing.
    ///
    /// `reparse` parses the text afterwards, so that several notifications in a row cost one parse.
    pub fn edit(&mut self, version: i32, changes: Vec<TextDocumentContentChangeEvent>) {
        for change in changes {
            match change.range {
                Some(range) => {
                    let start = self.lines.offset(range.start, &self.text);
                    let old_end = self.lines.offset(range.end, &self.text).max(start);
                    let start_position = self.lines.point(start);
                    let old_end_position = self.lines.point(old_end);
                    self.text.replace_range(start..old_end, &change.text);
                    self.lines = LineIndex::new(&self.text, self.encoding);
                    let new_end = start + change.text.len();
                    self.tree.edit(&InputEdit {
                        start_byte: start,
                        old_end_byte: old_end,
                        new_end_byte: new_end,
                        start_position,
                        old_end_position,
                        new_end_position: self.lines.point(new_end),
                    });
                }
                None => {
                    self.text = change.text;
                    self.lines = LineIndex::new(&self.text, self.encoding);
                    self.replaced = true;
                }
            }
        }
        self.version = version;
    }

    /// Parses the text after `edit`, reusing the edited old tree unless the whole text was replaced.
    pub fn reparse(&mut self) {
        self.tree = if self.replaced {
            self.dialect.parse(&self.text, None)
        } else {
            self.dialect.parse(&self.text, Some(&self.tree))
        };
        self.replaced = false;
        self.refresh();
    }

    /// Parses the embedded programs and extracts the symbols again.
    fn refresh(&mut self) {
        self.embedded.clear();
        if self.dialect == Dialect::Sas {
            let mut found = Vec::new();
            collect_embedded(self.tree.root_node(), &mut found);
            for (dialect, range) in found {
                let text = self.text[range.clone()].to_string();
                let tree = dialect.parse(&text, None);
                self.embedded.push(Embedded { dialect, offset: range.start, text, tree });
            }
        }
        self.symbols = analysis::extract(self);
    }

    /// Returns the source text of a node.
    pub fn node_text(&self, node: Node) -> &str {
        &self.text[node.byte_range()]
    }

    /// Returns the LSP range of a node.
    pub fn node_range(&self, node: Node) -> Range {
        self.lines.range(node.byte_range(), &self.text)
    }

    /// Returns the LSP range of a byte range.
    pub fn range(&self, range: std::ops::Range<usize>) -> Range {
        self.lines.range(range, &self.text)
    }

    /// Returns the byte offset of a position.
    pub fn offset(&self, position: Position) -> usize {
        self.lines.offset(position, &self.text)
    }

    /// Returns the smallest named node that contains a position, preferring the node that ends at the position when
    /// the cursor is directly after a word.
    pub fn node_at(&self, position: Position) -> Node<'_> {
        let offset = self.offset(position);
        let root = self.tree.root_node();
        let at = root.named_descendant_for_byte_range(offset, offset).unwrap_or(root);
        if offset > 0 && (at == root || at.start_byte() == offset) {
            let before = root.named_descendant_for_byte_range(offset - 1, offset - 1).unwrap_or(root);
            if before.end_byte() == offset && before != root {
                return before;
            }
        }
        at
    }

    /// Returns the smallest node, named or anonymous, that contains a byte offset.
    pub fn leaf_at(&self, offset: usize) -> Node<'_> {
        let root = self.tree.root_node();
        root.descendant_for_byte_range(offset, offset).unwrap_or(root)
    }

    /// Returns the embedded program that contains a byte offset of the SAS text.
    pub fn embedded_at(&self, offset: usize) -> Option<&Embedded> {
        self.embedded.iter().find(|program| program.offset <= offset && offset <= program.offset + program.text.len())
    }
}

/// Collects the dialect and byte range of each `ds2_code` and `casl_code` node.
fn collect_embedded(node: Node, found: &mut Vec<(Dialect, std::ops::Range<usize>)>) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "ds2_code" => found.push((Dialect::Ds2, child.byte_range())),
            "casl_code" => found.push((Dialect::Casl, child.byte_range())),
            _ => collect_embedded(child, found),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use lsp_types::{Position, Range, TextDocumentContentChangeEvent, Url};

    fn document(text: &str) -> Document {
        Document::new(Url::parse("file:///a.sas").unwrap(), Dialect::Sas, 1, text.to_string(), Encoding::Utf16)
    }

    #[test]
    fn applies_incremental_changes() {
        let mut document = document("data a;\n  x = 1;\nrun;\n");
        document.apply_changes(
            2,
            vec![TextDocumentContentChangeEvent {
                range: Some(Range::new(Position::new(1, 6), Position::new(1, 7))),
                range_length: None,
                text: "2 + y".to_string(),
            }],
        );
        assert_eq!(document.text, "data a;\n  x = 2 + y;\nrun;\n");
        let fresh = Dialect::Sas.parse(&document.text, None);
        assert_eq!(document.tree.root_node().to_sexp(), fresh.root_node().to_sexp());
    }

    #[test]
    fn parses_embedded_programs() {
        let document = document("proc cas;\n  table.tableInfo / caslib='x';\nquit;\n");
        assert_eq!(document.embedded.len(), 1);
        assert_eq!(document.embedded[0].dialect, Dialect::Casl);
        assert!(!document.embedded[0].tree.root_node().has_error());
    }
}
