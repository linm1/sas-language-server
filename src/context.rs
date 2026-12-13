//! The syntactic context of a cursor position: the enclosing step and the text before the cursor.

use lsp_types::Position;
use tree_sitter::Node;

use crate::document::Document;

/// The step or block that contains a position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Data,
    Proc(String),
    Sql,
    Program,
}

/// The text around a cursor position.
pub struct CursorContext<'document> {
    /// The byte offset of the cursor.
    pub offset: usize,
    /// The text of the line before the cursor.
    pub line_before: &'document str,
    /// The word before the cursor, including a leading `%`, `&` or `$` and dots.
    pub word: &'document str,
    /// The byte offset where the word starts.
    pub word_start: usize,
    pub step: Step,
    /// True when only white space or a statement end comes between the start of the statement and the word.
    pub statement_start: bool,
}

/// Returns the context of a position.
pub fn cursor_context(document: &Document, position: Position) -> CursorContext<'_> {
    let offset = document.offset(position);
    let line_start = document.lines.line_start(position.line as usize, &document.text);
    let line_before = &document.text[line_start..offset];
    let word_length = line_before
        .chars()
        .rev()
        .take_while(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '%' | '&' | '$' | '.'))
        .map(char::len_utf8)
        .sum::<usize>();
    let word_start = offset - word_length;
    let word = &document.text[word_start..offset];
    let before_word = document.text[..word_start].trim_end();
    let statement_start = before_word.is_empty() || before_word.ends_with(';') || before_word.ends_with("*/");
    CursorContext { offset, line_before, word, word_start, step: step_at(document, offset), statement_start }
}

/// Returns the step that contains a byte offset.
pub fn step_at(document: &Document, offset: usize) -> Step {
    let probe = offset.saturating_sub(1);
    let mut node = Some(document.leaf_at(probe));
    while let Some(current) = node {
        match current.kind() {
            "data_step" => return Step::Data,
            "proc_sql" => return Step::Sql,
            "proc_step" => return Step::Proc(proc_name(document, current).unwrap_or_default()),
            _ => node = current.parent(),
        }
    }
    Step::Program
}

/// Returns the lower case procedure name of a `proc_step` node.
pub fn proc_name(document: &Document, step: Node) -> Option<String> {
    let mut cursor = step.walk();
    let statement = step.named_children(&mut cursor).find(|child| child.kind() == "proc_statement")?;
    statement.child_by_field_name("name").map(|name| document.node_text(name).to_ascii_lowercase())
}

/// Returns the word directly before the current word, in lower case, such as `proc` in `proc so`.
pub fn previous_word(context: &CursorContext) -> String {
    let before = &context.line_before[..context.line_before.len() - context.word.len()];
    before
        .trim_end()
        .rsplit(|character: char| !(character.is_ascii_alphanumeric() || character == '_' || character == '='))
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::{Step, cursor_context, previous_word};
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use lsp_types::{Position, Url};

    #[test]
    fn finds_the_word_step_and_statement_start() {
        let document = Document::new(
            Url::parse("file:///a.sas").unwrap(),
            Dialect::Sas,
            1,
            "data a;\n  set b;\n  x = &mv\nrun;\nproc so".to_string(),
            Encoding::Utf16,
        );
        let context = cursor_context(&document, Position::new(2, 9));
        assert_eq!(context.word, "&mv");
        assert_eq!(context.step, Step::Data);
        assert!(!context.statement_start);
        let context = cursor_context(&document, Position::new(4, 7));
        assert_eq!(context.word, "so");
        assert_eq!(previous_word(&context), "proc");
    }
}
