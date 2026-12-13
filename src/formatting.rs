//! Indentation of steps, DO groups, macro blocks and continued statements, and removal of trailing white space.
//!
//! The formatter changes only the white space at the start and the end of lines. It leaves data lines, SUBMIT
//! blocks, pass-through SQL, DS2 and CASL programs, multi-line comments, strings and macro values, and lines in
//! ERROR nodes as they are.

use lsp_types::{FormattingOptions, Range, TextEdit};
use tree_sitter::Node;

use crate::document::Document;
use crate::language::Dialect;

/// The node kinds whose body is indented one level.
const BLOCKS: [&str; 12] = [
    "data_step",
    "proc_step",
    "proc_sql",
    "proc_iml",
    "do_statement",
    "select_statement",
    "macro_definition",
    "macro_do_statement",
    "compute_block",
    "function_definition",
    "module_definition",
    "submit_block",
];

/// The keywords that close a block and stand at the indentation of the block.
const CLOSERS: [&str; 8] = ["end", "%end", "%mend", "endcomp", "endsub", "finish", "endsubmit", "enddata"];

/// The node kinds whose text the formatter does not change.
/// A macro value keeps its inner white space, which is part of the value.
const RAW: [&str; 8] =
    ["datalines", "submit_body", "sql_text", "ds2_code", "casl_code", "comment", "string", "macro_value"];

/// Returns the edits that format the lines of a document, or the lines inside a range.
pub fn format(document: &Document, options: &FormattingOptions, range: Option<Range>) -> Vec<TextEdit> {
    if document.dialect != Dialect::Sas {
        return Vec::new();
    }
    let unit = if options.insert_spaces { " ".repeat(options.tab_size as usize) } else { "\t".to_string() };
    let text = &document.text;
    let (first, last) = match range {
        Some(range) if range.end.character == 0 && range.end.line > range.start.line => {
            (range.start.line as usize, range.end.line as usize - 1)
        }
        Some(range) => (range.start.line as usize, range.end.line as usize),
        None => (0, document.lines.line_count().saturating_sub(1)),
    };
    let mut edits = Vec::new();
    for line in first..=last.min(document.lines.line_count().saturating_sub(1)) {
        let bytes = document.lines.line_range(line, text);
        let content = &text[bytes.clone()];
        let leading = content.len() - content.trim_start().len();
        let trailing = content.len() - content.trim_end().len();
        if content.trim().is_empty() {
            if !content.is_empty() && !in_raw(document, bytes.start, false) {
                edits.push(TextEdit::new(document.range(bytes.clone()), String::new()));
            }
            continue;
        }
        let token_start = bytes.start + leading;
        let kept =
            in_raw(document, token_start, true) || in_error(document, token_start) || ends_data(document, token_start);
        if !kept {
            let indent = unit.repeat(level(document, line, token_start));
            if text[bytes.start..token_start] != indent {
                edits.push(TextEdit::new(document.range(bytes.start..token_start), indent));
            }
        }
        let content_end = bytes.end - trailing;
        if trailing > 0 && !in_raw(document, content_end, false) {
            edits.push(TextEdit::new(document.range(content_end..bytes.end), String::new()));
        }
    }
    edits
}

/// Returns the indentation level of a line whose first token starts at a byte offset.
fn level(document: &Document, line: usize, offset: usize) -> usize {
    let leaf = document.leaf_at(offset);
    let mut level = 0;
    let mut innermost_block: Option<Node> = None;
    let mut continuation = false;
    let mut node = leaf.parent();
    let mut statement_found = false;
    while let Some(current) = node {
        let starts_before = current.start_position().row < line;
        if BLOCKS.contains(&current.kind()) {
            if starts_before {
                level += 1;
                innermost_block.get_or_insert(current);
            }
            statement_found = true;
        } else if !statement_found && current.kind().ends_with("_statement") {
            statement_found = true;
            continuation = starts_before && !starts_else(document, offset);
        }
        node = current.parent();
    }
    if let Some(block) = innermost_block
        && closes(document, block, leaf, offset)
    {
        level -= 1;
        continuation = false;
    }
    level + usize::from(continuation)
}

/// Returns true when the text at an offset starts with the keyword ELSE or %ELSE, which stands at the indentation of
/// its IF.
fn starts_else(document: &Document, offset: usize) -> bool {
    let rest = document.text[offset..].trim_start_matches('%');
    rest.get(..4).is_some_and(|word| word.eq_ignore_ascii_case("else"))
        && !rest[4..].starts_with(|character: char| character.is_ascii_alphanumeric() || character == '_')
}

/// Returns true when an offset is on the line that ends the data lines of a DATALINES or DATALINES4 statement. SAS
/// recognises `;;;;` only in the first four columns, so the line is not indented.
fn ends_data(document: &Document, offset: usize) -> bool {
    let mut node = Some(document.leaf_at(offset));
    while let Some(current) = node {
        if current.kind() == "datalines_statement" {
            return current.child_by_field_name("data").is_some_and(|data| data.end_byte() <= offset);
        }
        node = current.parent();
    }
    false
}

/// Returns true when the token at an offset starts the statement or keyword that closes a block.
fn closes(document: &Document, block: Node, leaf: Node, offset: usize) -> bool {
    let mut node = leaf;
    loop {
        let parent_is_block = node.parent() == Some(block);
        if parent_is_block {
            let text = document.node_text(node).to_ascii_lowercase();
            return node.start_byte() == offset
                && (matches!(node.kind(), "run_statement" | "quit_statement") || CLOSERS.contains(&text.as_str()));
        }
        match node.parent() {
            Some(parent) if parent.start_byte() == offset => node = parent,
            _ => return false,
        }
    }
}

/// Returns true when a byte offset lies inside a node whose text is kept as it is.
///
/// With `including_start`, an offset at the start of a DS2, CASL or data lines node also counts, so that the whole
/// program text is kept.
fn in_raw(document: &Document, offset: usize, including_start: bool) -> bool {
    let mut node = Some(document.leaf_at(offset));
    while let Some(current) = node {
        if RAW.contains(&current.kind()) {
            let whole = matches!(current.kind(), "ds2_code" | "casl_code" | "datalines" | "submit_body" | "sql_text");
            let inside = current.start_byte() < offset && offset < current.end_byte();
            let at_start = including_start && whole && current.start_byte() == offset;
            if inside || at_start {
                return true;
            }
        }
        node = current.parent();
    }
    false
}

/// Returns true when a byte offset lies inside an ERROR node.
fn in_error(document: &Document, offset: usize) -> bool {
    let mut node = Some(document.leaf_at(offset));
    while let Some(current) = node {
        if current.is_error() {
            return true;
        }
        node = current.parent();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::format;
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use lsp_types::{FormattingOptions, TextEdit, Url};

    fn formatted(text: &str) -> String {
        let document =
            Document::new(Url::parse("file:///a.sas").unwrap(), Dialect::Sas, 1, text.to_string(), Encoding::Utf16);
        let options = FormattingOptions { tab_size: 2, insert_spaces: true, ..FormattingOptions::default() };
        apply(&document, format(&document, &options, None))
    }

    fn apply(document: &Document, mut edits: Vec<TextEdit>) -> String {
        edits.sort_by_key(|edit| std::cmp::Reverse(edit.range.start));
        let mut text = document.text.clone();
        for edit in edits {
            let start = document.offset(edit.range.start);
            let end = document.offset(edit.range.end);
            text.replace_range(start..end, &edit.new_text);
        }
        text
    }

    #[test]
    fn indents_steps_blocks_and_continued_statements() {
        let source = "data a;\nset b;   \nif x then do;\ny = 1;\nend;\nkeep a\nb;\nrun;\n%macro m;\n%if &x %then %do;\nproc print data=a;\nrun;\n%end;\n%mend;\n";
        let expected = "data a;\n  set b;\n  if x then do;\n    y = 1;\n  end;\n  keep a\n    b;\nrun;\n%macro m;\n  %if &x %then %do;\n    proc print data=a;\n    run;\n  %end;\n%mend;\n";
        assert_eq!(formatted(source), expected);
    }

    #[test]
    fn aligns_else_with_its_if_and_keeps_the_end_of_data_lines() {
        let source = "data a;\nif x then y=1;\n    else y=2;\nif z then do;\nend;\nelse do;\nend;\ninput a;\ndatalines4;\n1;2\n;;;;\nrun;\n%macro m;\n%if 1 %then %do;\n%end;\n%else %do;\n%end;\n%mend;\n";
        let expected = "data a;\n  if x then y=1;\n  else y=2;\n  if z then do;\n  end;\n  else do;\n  end;\n  input a;\n  datalines4;\n1;2\n;;;;\nrun;\n%macro m;\n  %if 1 %then %do;\n  %end;\n  %else %do;\n  %end;\n%mend;\n";
        assert_eq!(formatted(source), expected);
    }

    #[test]
    fn formats_only_the_lines_of_a_range() {
        let text = "data a;\nx=1;\ny=2;\nrun;\n";
        let document =
            Document::new(Url::parse("file:///a.sas").unwrap(), Dialect::Sas, 1, text.to_string(), Encoding::Utf16);
        let options = FormattingOptions { tab_size: 2, insert_spaces: true, ..FormattingOptions::default() };
        let range = lsp_types::Range::new(lsp_types::Position::new(1, 0), lsp_types::Position::new(2, 0));
        assert_eq!(apply(&document, format(&document, &options, Some(range))), "data a;\n  x=1;\ny=2;\nrun;\n");
    }

    #[test]
    fn indents_one_line_for_on_type_formatting() {
        let text = "data a;\n  do i = 1 to 2;\n    x = 1;\n    end;\nrun;\n";
        let document =
            Document::new(Url::parse("file:///a.sas").unwrap(), Dialect::Sas, 1, text.to_string(), Encoding::Utf16);
        let options = FormattingOptions { tab_size: 2, insert_spaces: true, ..FormattingOptions::default() };
        let line = lsp_types::Position::new(3, 0);
        let edits = format(&document, &options, Some(lsp_types::Range::new(line, line)));
        assert_eq!(apply(&document, edits), "data a;\n  do i = 1 to 2;\n    x = 1;\n  end;\nrun;\n");
    }

    #[test]
    fn keeps_data_lines_comments_and_embedded_programs() {
        let source = "data a;\ninput x;\ndatalines;\n   1\n 2\n;\nrun;\n/* a\n     b */\nproc ds2;\ndata _null_;\n    method init(); end;\nenddata;\nrun;\nquit;\n";
        let result = formatted(source);
        assert!(result.contains("datalines;\n   1\n 2\n"));
        assert!(result.contains("/* a\n     b */"));
        assert!(result.contains("data _null_;\n    method init(); end;\nenddata;"));
    }

    #[test]
    fn leaves_formatted_text_unchanged() {
        let source = "proc sql;\n  create table x as\n    select a\n    from b;\nquit;\n";
        assert_eq!(formatted(source), source);
    }
}
