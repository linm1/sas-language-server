//! Semantic tokens from the highlights queries of the three grammars.

use lsp_types::{Range, SemanticToken, SemanticTokenModifier, SemanticTokenType, SemanticTokensLegend};
use streaming_iterator::StreamingIterator;
use tree_sitter::{QueryCursor, Tree};

use crate::document::Document;
use crate::language::Dialect;

/// The token types of the legend, in the order of their indexes.
const TYPES: [SemanticTokenType; 15] = [
    SemanticTokenType::KEYWORD,
    SemanticTokenType::FUNCTION,
    SemanticTokenType::METHOD,
    SemanticTokenType::MACRO,
    SemanticTokenType::VARIABLE,
    SemanticTokenType::PARAMETER,
    SemanticTokenType::PROPERTY,
    SemanticTokenType::STRING,
    SemanticTokenType::NUMBER,
    SemanticTokenType::COMMENT,
    SemanticTokenType::OPERATOR,
    SemanticTokenType::TYPE,
    SemanticTokenType::NAMESPACE,
    SemanticTokenType::ENUM_MEMBER,
    SemanticTokenType::new("label"),
];

/// The token modifiers of the legend, in the order of their bits.
const MODIFIERS: [SemanticTokenModifier; 3] =
    [SemanticTokenModifier::DECLARATION, SemanticTokenModifier::DEFAULT_LIBRARY, SemanticTokenModifier::READONLY];

/// Returns the legend that the server announces.
pub fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend { token_types: TYPES.to_vec(), token_modifiers: MODIFIERS.to_vec() }
}

/// Returns the token type index and modifier bits of a highlight capture name, or nothing for an unmapped name.
fn classify(capture: &str) -> Option<(u32, u32)> {
    let declaration = 1;
    let default_library = 2;
    let readonly = 4;
    let mapped = match capture {
        "keyword" | "keyword.function" | "keyword.return" | "keyword.repeat" | "keyword.conditional" => (0, 0),
        "keyword.directive" => (3, 0),
        "keyword.operator" => (10, 0),
        "function" => (1, declaration),
        "function.call" => (1, 0),
        "function.builtin" => (1, default_library),
        "function.method.call" | "function.method" => (2, 0),
        "function.macro" => (3, 0),
        "variable" => (4, 0),
        "variable.special" => (4, readonly),
        "variable.builtin" => (4, default_library),
        "variable.parameter" => (5, 0),
        "property" => (6, 0),
        "string" | "string.special" => (7, 0),
        "number" | "number.float" => (8, 0),
        "comment" => (9, 0),
        "operator" => (10, 0),
        "type" | "type.builtin" => (11, 0),
        "module" => (12, 0),
        "constant.builtin" | "constant" | "boolean" => (13, 0),
        "label" => (14, 0),
        _ => return None,
    };
    Some(mapped)
}

/// Returns the encoded semantic tokens of a document, or of the part of it inside a range.
pub fn tokens(document: &Document, range: Option<Range>) -> Vec<SemanticToken> {
    let mut paint: Vec<Option<(u32, u32)>> = vec![None; document.text.len()];
    highlight(document.dialect, &document.tree, &document.text, 0, &mut paint);
    for program in &document.embedded {
        for cell in &mut paint[program.offset..program.offset + program.text.len()] {
            *cell = None;
        }
        highlight(program.dialect, &program.tree, &program.text, program.offset, &mut paint);
    }
    encode(document, &paint, range)
}

/// Paints the captures of the highlights query of one tree into a per-byte array.
///
/// Larger nodes are painted first and later patterns override earlier ones, so the innermost node and the last
/// matching pattern win, as in Neovim.
fn highlight(dialect: Dialect, tree: &Tree, text: &str, offset: usize, paint: &mut [Option<(u32, u32)>]) {
    let query = &dialect.queries().highlights;
    let names = query.capture_names();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), text.as_bytes());
    let mut captures = Vec::new();
    while let Some(found) = matches.next() {
        for capture in found.captures() {
            if let Some(class) = classify(names[capture.index as usize]) {
                let node = capture.node;
                captures.push((node.end_byte() - node.start_byte(), found.pattern_index, node.byte_range(), class));
            }
        }
    }
    captures.sort_by(|left, right| right.0.cmp(&left.0).then(left.1.cmp(&right.1)));
    for (_, _, bytes, class) in captures {
        for cell in &mut paint[offset + bytes.start..offset + bytes.end] {
            *cell = Some(class);
        }
    }
}

/// Turns runs of equal paint into tokens that do not cross line ends, delta encoded.
fn encode(document: &Document, paint: &[Option<(u32, u32)>], range: Option<Range>) -> Vec<SemanticToken> {
    let text = &document.text;
    let (first_line, last_line) = match range {
        Some(range) => (range.start.line as usize, range.end.line as usize),
        None => (0, document.lines.line_count().saturating_sub(1)),
    };
    let mut tokens = Vec::new();
    let mut previous_line = 0;
    let mut previous_start = 0;
    for line in first_line..=last_line.min(document.lines.line_count().saturating_sub(1)) {
        let bytes = document.lines.line_range(line, text);
        let mut index = bytes.start;
        let mut column = 0u32;
        while index < bytes.end {
            let class = paint[index];
            let start_column = column;
            let mut end = index;
            let mut width = 0u32;
            while end < bytes.end && paint[end] == class {
                let next = text[end..].chars().next().expect("end is a character boundary");
                width += document.lines.units(next) as u32;
                end += next.len_utf8();
            }
            if let Some((token_type, modifiers)) = class
                && !text[index..end].trim().is_empty()
            {
                let delta_line = line as u32 - previous_line;
                let delta_start = if delta_line == 0 { start_column - previous_start } else { start_column };
                tokens.push(SemanticToken {
                    delta_line,
                    delta_start,
                    length: width,
                    token_type,
                    token_modifiers_bitset: modifiers,
                });
                previous_line = line as u32;
                previous_start = start_column;
            }
            column += width;
            index = end;
        }
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::{TYPES, tokens};
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use lsp_types::{SemanticTokenType, Url};

    fn decode(document: &Document) -> Vec<(u32, u32, String, SemanticTokenType)> {
        let mut line = 0;
        let mut start = 0;
        let mut decoded = Vec::new();
        for token in tokens(document, None) {
            if token.delta_line > 0 {
                line += token.delta_line;
                start = token.delta_start;
            } else {
                start += token.delta_start;
            }
            let text_line = document.text.lines().nth(line as usize).unwrap();
            let text: String = text_line.chars().skip(start as usize).take(token.length as usize).collect();
            decoded.push((line, start, text, TYPES[token.token_type as usize].clone()));
        }
        decoded
    }

    #[test]
    fn classifies_keywords_strings_and_macros() {
        let document = Document::new(
            Url::parse("file:///a.sas").unwrap(),
            Dialect::Sas,
            1,
            "data a;\n  x = 'é';\nrun;\n%put &x;\n".to_string(),
            Encoding::Utf16,
        );
        let decoded = decode(&document);
        assert!(decoded.contains(&(0, 0, "data".to_string(), SemanticTokenType::KEYWORD)));
        assert!(decoded.contains(&(1, 6, "'é'".to_string(), SemanticTokenType::STRING)));
        assert!(decoded.iter().any(|token| token.2 == "&x" && token.3 == SemanticTokenType::VARIABLE));
    }

    #[test]
    fn highlights_embedded_casl() {
        let document = Document::new(
            Url::parse("file:///a.sas").unwrap(),
            Dialect::Sas,
            1,
            "proc cas;\n  function f(u); return u; end;\nquit;\n".to_string(),
            Encoding::Utf16,
        );
        let decoded = decode(&document);
        assert!(decoded.contains(&(1, 2, "function".to_string(), SemanticTokenType::KEYWORD)));
    }
}
