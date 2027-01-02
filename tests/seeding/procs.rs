//! Finds the PROC statements of the procedures that SAS034 checks, for the seed class `unknown_proc_option`. It works
//! on the text of the file and shares no code with the validator.

use super::source::{Source, is_name, words};

/// The procedures whose PROC statement SAS034 checks, as `docs/validation/PROCEDURE_OPTIONS.md` lists them.
pub const REVIEWED: [&str; 27] = [
    "append",
    "compare",
    "contents",
    "corr",
    "datasets",
    "format",
    "freq",
    "genmod",
    "glm",
    "lifetest",
    "logistic",
    "means",
    "mixed",
    "phreg",
    "print",
    "printto",
    "rank",
    "reg",
    "report",
    "sgpanel",
    "sgplot",
    "sgrender",
    "sort",
    "summary",
    "tabulate",
    "transpose",
    "univariate",
];

pub struct ProcStatement {
    /// The name of the procedure in lower case.
    pub procedure: String,
    /// Byte offset of the `;` that ends the statement.
    pub end: usize,
    /// Whether macro code stands outside the values of the options. SAS034 reports no bare name after such code.
    pub macro_code: bool,
}

pub fn proc_statements(source: &Source) -> Vec<ProcStatement> {
    let statements = source.statements.iter().filter(|statement| source.first_word(statement) == "proc");
    statements
        .filter_map(|statement| {
            let procedure = words(source.code_of(statement)).get(1).copied().unwrap_or("");
            if !REVIEWED.contains(&procedure) {
                return None;
            }
            let end = statement_end(&source.text, statement.start);
            let code = &source.code[statement.start..end];
            let options = &code[code.find(procedure).expect("the name is in the statement") + procedure.len()..];
            Some(ProcStatement { procedure: procedure.to_string(), end, macro_code: has_macro_code(options) })
        })
        .collect()
}

/// The offset of the `;` that ends the statement that starts at `from`. A `;` in a comment, in a string or in the
/// parentheses of a macro call or macro quoting function does not end it. Inside such parentheses a `%` quotes the
/// quotation mark, parenthesis or `%` that follows it.
fn statement_end(text: &str, from: usize) -> usize {
    let bytes = text.as_bytes();
    let (mut i, mut depth) = (from, 0usize);
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2 + text[i + 2..].find("*/").expect("the comment is closed") + 2;
                continue;
            }
            quote @ (b'\'' | b'"') => i += 1 + text[i + 1..].find(quote as char).expect("the string is closed"),
            b'%' if depth > 0 && matches!(bytes.get(i + 1), Some(b'\'' | b'"' | b'(' | b')' | b'%')) => i += 1,
            b'%' => {
                let name = text[i + 1..].bytes().take_while(|&byte| is_name(byte)).count();
                let after = i + 1 + name;
                if name > 0 && bytes.get(after) == Some(&b'(') {
                    depth += 1;
                    i = after + 1;
                    continue;
                }
            }
            b'(' if depth > 0 => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b';' if depth == 0 => return i,
            _ => {}
        }
        i += 1;
    }
    panic!("a PROC statement has no `;`");
}

/// Whether `&name` or `%name` stands in the options outside the values after `=` and outside every group.
fn has_macro_code(options: &str) -> bool {
    let bytes = options.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'=' => {
                i += 1;
                i += options[i..].len() - options[i..].trim_start().len();
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i = skip(bytes, i);
                }
            }
            b'&' | b'%' if bytes.get(i + 1).is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_') => {
                return true;
            }
            _ => i = skip(bytes, i),
        }
    }
    false
}

/// The offset after the byte at `from`, or after the whole string or group that starts there. The contents of the
/// strings are blank, so the next quotation mark closes a string.
fn skip(bytes: &[u8], from: usize) -> usize {
    match bytes[from] {
        quote @ (b'\'' | b'"') => {
            bytes[from + 1..].iter().position(|&byte| byte == quote).map_or(bytes.len(), |at| from + at + 2)
        }
        b'(' | b'{' | b'[' => {
            let mut i = from + 1;
            while i < bytes.len() && !matches!(bytes[i], b')' | b'}' | b']') {
                i = skip(bytes, i);
            }
            (i + 1).min(bytes.len())
        }
        _ => from + 1,
    }
}
