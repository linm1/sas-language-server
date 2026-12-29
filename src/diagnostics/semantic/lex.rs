//! The statements of a SAS text as tokens, without comments and data lines.

/// A word, a quoted string or an operator. Words and operators are lower case, strings are as written.
pub struct Token {
    pub text: String,
    pub start: usize,
    pub end: usize,
}

const OPERATORS: [&str; 7] = ["<=", ">=", "^=", "~=", "||", "**", "<>"];

/// Returns the index after the data lines that start at `from` and end at a line that starts with `end`.
fn after_data_lines(text: &str, from: usize, end: &str) -> usize {
    let mut at = text[from..].find('\n').map_or(text.len(), |index| from + index + 1);
    while at < text.len() {
        if text[at..].trim_start_matches([' ', '\t']).starts_with(end) {
            break;
        }
        at = text[at..].find('\n').map_or(text.len(), |index| at + index + 1);
    }
    at
}

pub fn statements(text: &str) -> Vec<Vec<Token>> {
    let bytes = text.as_bytes();
    let mut statements = Vec::new();
    let mut tokens: Vec<Token> = Vec::new();
    let mut at = 0;
    let is_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '&');
    while let Some(character) = text[at..].chars().next() {
        let rest = &text[at..];
        if let Some(comment) = rest.strip_prefix("/*") {
            at = comment.find("*/").map_or(text.len(), |index| at + index + 4);
            continue;
        }
        if character.is_whitespace() {
            at += character.len_utf8();
            continue;
        }
        // A comment statement ends at the first semicolon.
        if tokens.is_empty() && (character == '*' || rest.starts_with("%*")) {
            at = rest.find(';').map_or(text.len(), |index| at + index + 1);
            continue;
        }
        let start = at;
        if character == ';' {
            at += 1;
            if let [only] = tokens.as_slice() {
                let end = match only.text.as_str() {
                    "datalines" | "cards" | "lines" => Some(";"),
                    "datalines4" | "cards4" | "lines4" => Some(";;;;"),
                    _ => None,
                };
                if let Some(end) = end {
                    at = after_data_lines(text, at, end);
                }
            }
            if !tokens.is_empty() {
                statements.push(std::mem::take(&mut tokens));
            }
            continue;
        }
        let word = if matches!(character, '"' | '\'') {
            at += 1;
            while at < text.len() {
                if bytes[at] == character as u8 {
                    at += 1;
                    if bytes.get(at) != Some(&(character as u8)) {
                        break;
                    }
                }
                at += 1;
            }
            // The suffix of a literal such as '01jan2000'd belongs to it.
            while bytes.get(at).is_some_and(u8::is_ascii_alphabetic) {
                at += 1;
            }
            while !text.is_char_boundary(at) {
                at += 1;
            }
            text[start..at.min(text.len())].to_string()
        } else {
            if is_word(character) || character == '%' {
                at += character.len_utf8();
                at += text[at..].find(|c| !is_word(c)).unwrap_or(text.len() - at);
            } else if let Some(operator) = OPERATORS.iter().find(|operator| rest.starts_with(**operator)) {
                at += operator.len();
            } else {
                at += character.len_utf8();
            }
            text[start..at].to_lowercase()
        };
        tokens.push(Token { text: word, start, end: at.min(text.len()) });
    }
    if !tokens.is_empty() {
        statements.push(tokens);
    }
    statements
}
