//! Moves syntax findings to the place of the defect and drops those that only follow from another finding.
//!
//! The parser reports a missing closer or quote where it gives up, which can be far from the defect. A scan of the
//! statements and strings of the text, which does not depend on how the tree recovered, finds the block or the string.

use std::collections::HashSet;

use serde_json::json;
use tree_sitter::Node;

use super::Finding;
use crate::document::Document;

/// A syntax finding with the bytes of the node or construct that it is about.
pub(super) struct Syntax {
    pub finding: Finding,
    pub start: usize,
    pub end: usize,
}

struct Statement {
    start: usize,
    end: usize,
    /// The words and punctuation in lower case with their positions. A string is a `"`.
    words: Vec<(usize, String)>,
}

impl Statement {
    fn first(&self) -> &str {
        self.words.first().map_or("", |word| word.1.as_str())
    }
}

/// An opened block that has no closer.
struct Block {
    opener: usize,
    /// `%end`, `end` or `%mend`.
    closer: &'static str,
    /// Where the closer was expected, and the end of the statement there.
    boundary: usize,
    boundary_end: usize,
}

pub(super) struct Program {
    statements: Vec<Statement>,
    /// The quoted strings that run over statements.
    runaway: Vec<(usize, usize)>,
    /// The positions that separate steps.
    boundaries: Vec<usize>,
    blocks: Vec<Block>,
    /// The positions of the `%macro` statements that have a `%mend`.
    pub closed_macros: HashSet<usize>,
    /// The position of each character outside ASCII that is not in a comment or data lines, and true for one inside a
    /// quoted string.
    pub characters: Vec<(usize, bool)>,
}

impl Program {
    pub fn read(text: &str, has_error: bool) -> Program {
        let (statements, runaway, characters) = statements(text, has_error);
        let mut boundaries = Vec::new();
        for statement in &statements {
            match statement.first() {
                "data" | "proc" | "%macro" | "%mend" => boundaries.push(statement.start),
                "run" | "quit" => boundaries.push(statement.end),
                _ => {}
            }
        }
        let blocks = blocks(text, &statements);
        let open: HashSet<usize> =
            blocks.iter().filter(|block| block.closer == "%mend").map(|block| block.opener).collect();
        let closed_macros = statements
            .iter()
            .filter(|statement| statement.first() == "%macro" && !open.contains(&statement.start))
            .map(|statement| statement.start)
            .collect();
        Program { statements, runaway, boundaries, blocks, closed_macros, characters }
    }

    /// Returns the syntax findings to publish. `rules` are the findings of the other rules.
    pub fn recover(&self, document: &Document, mut found: Vec<Syntax>, rules: &[Finding]) -> Vec<Finding> {
        self.missing_closers(document, &mut found);
        self.unbalanced_quotes(document, &mut found);
        self.unknown_procedures(document, &mut found, rules);
        found.sort_by_key(|syntax| syntax.start);
        self.cascades(document, found)
    }

    /// Replaces the findings that a block without closer causes by one SAS002 at the line that opens the block.
    // shortcut: a closer that a macro generates is not seen, so a syntax error in such a block can be reported as a
    // missing closer. Skip blocks with macro calls when that happens in real programs.
    fn missing_closers(&self, document: &Document, found: &mut Vec<Syntax>) {
        let mut explained = HashSet::new();
        let mut added = Vec::new();
        for block in self.blocks.iter().filter(|block| block.closer != "%mend") {
            let hits: Vec<usize> = (0..found.len()).filter(|&i| explains(block, &found[i])).collect();
            if hits.is_empty() {
                continue;
            }
            // The quick fix inserts where the parser misses the token, or else where the block had to end.
            let missing = hits.iter().map(|&i| &found[i].finding).find(|finding| finding.rule == "SAS002");
            let (token, at) = match missing {
                Some(finding) => (inserted(finding).unwrap_or(block.closer).to_string(), finding.range.start),
                None => (format!("{};", block.closer), document.range(block.boundary..block.boundary).start),
            };
            explained.extend(hits);
            let closer = block.closer;
            let length = if closer == "%end" { "%do".len() } else { word_length(&document.text, block.opener) };
            let range = document.range(block.opener..block.opener + length);
            let opened = &document.text[block.opener..block.opener + length];
            let line = range.start.line + 1;
            let mut finding = Finding::new(
                "SAS002",
                range,
                format!("Missing `{closer}` for the `{}` block that opens on line {line}", opened.to_ascii_lowercase()),
                format!("Add `{closer};` after the last statement of the block."),
            );
            finding.data = Some(json!({ "insert": token, "at": at }));
            added.push(Syntax { finding, start: block.opener, end: block.boundary });
        }
        let mut index = 0;
        found.retain(|_| {
            index += 1;
            !explained.contains(&(index - 1))
        });
        found.extend(added);
    }

    /// SAS008. The syntax errors inside the string and up to the end of the step after it follow from the quote.
    fn unbalanced_quotes(&self, document: &Document, found: &mut Vec<Syntax>) {
        let mut covered = 0;
        for &(quote, end) in &self.runaway {
            if quote < covered {
                continue;
            }
            let next = self.statements.iter().find(|statement| statement.start >= end);
            covered = next
                .and_then(|statement| self.boundaries.iter().find(|&&boundary| boundary > statement.start))
                .map_or(document.text.len(), |&boundary| boundary);
            found.retain(|syntax| {
                !matches!(syntax.finding.rule, "SAS001" | "SAS002") || syntax.end < quote || syntax.start >= covered
            });
            let finding = Finding::new(
                "SAS008",
                document.range(quote..quote + 1),
                "Possible unbalanced quotation mark",
                "Close the string on the line where it starts.",
            );
            found.push(Syntax { finding, start: quote, end });
        }
    }

    /// Drops the syntax errors of the body of a step whose procedure name is unknown.
    fn unknown_procedures(&self, document: &Document, found: &mut Vec<Syntax>, rules: &[Finding]) {
        for unknown in rules.iter().filter(|finding| finding.rule == "SAS013") {
            let header = self.statements.iter().find(|statement| {
                let range = document.range(statement.start..statement.end);
                range.start <= unknown.range.start && unknown.range.start < range.end
            });
            let Some(header) = header else { continue };
            let step = self.step(header.start);
            found.retain(|syntax| {
                !matches!(syntax.finding.rule, "SAS001" | "SAS002")
                    || syntax.start < header.end
                    || self.step(syntax.start) != step
            });
        }
    }

    /// Keeps the first syntax error of a step, and each later one that a parsed statement separates from it.
    fn cascades(&self, document: &Document, found: Vec<Syntax>) -> Vec<Finding> {
        let mut parsed = parsed_statements(document.tree.root_node(), 0);
        for program in &document.embedded {
            parsed.extend(parsed_statements(program.tree.root_node(), program.offset));
        }
        let mut last: Option<(usize, usize)> = None;
        let mut kept = Vec::new();
        for syntax in found {
            let step = self.step(syntax.start);
            let previous = last.filter(|last| last.0 == step).map(|last| last.1);
            let follows =
                previous.is_some_and(|end| !parsed.iter().any(|&(start, stop)| start >= end && stop <= syntax.start));
            last = Some((step, syntax.end.max(previous.unwrap_or(0))));
            if !(follows && syntax.finding.rule == "SAS001") {
                kept.push(syntax.finding);
            }
        }
        kept
    }

    fn step(&self, at: usize) -> usize {
        self.boundaries.partition_point(|&boundary| boundary <= at)
    }
}

/// Returns the token that the quick fix of a finding inserts.
fn inserted(finding: &Finding) -> Option<&str> {
    finding.data.as_ref()?.get("insert")?.as_str()
}

/// Returns true for a finding that the missing closer of a block causes.
fn explains(block: &Block, syntax: &Syntax) -> bool {
    let spans = |at: usize| syntax.start <= at && at <= syntax.end;
    match syntax.finding.rule {
        "SAS002" => {
            inserted(&syntax.finding).is_some_and(|token| token.eq_ignore_ascii_case(block.closer))
                && (block.opener..=block.boundary_end).contains(&syntax.start)
        }
        // The ERROR node holds the line of the opener or reaches the place of the closer.
        "SAS001" => spans(block.opener) || (syntax.start <= block.boundary_end && syntax.end >= block.boundary),
        _ => false,
    }
}

/// The ranges of the statements that the parser read without an error, in a tree that starts at a byte offset.
fn parsed_statements(root: Node, offset: usize) -> Vec<(usize, usize)> {
    let mut parsed = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if !node.has_error() && node.kind().ends_with("_statement") && node.kind() != "null_statement" {
            parsed.push((offset + node.start_byte(), offset + node.end_byte()));
        }
        let mut cursor = node.walk();
        stack.extend(node.children(&mut cursor));
    }
    parsed
}

fn is_name(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn word_length(text: &str, at: usize) -> usize {
    text[at..].bytes().take_while(|&byte| is_name(byte)).count()
}

/// The keywords of steps and statements that start a line of code.
const KEYWORDS: [&str; 47] = [
    "run",
    "quit",
    "data",
    "proc",
    "set",
    "merge",
    "by",
    "if",
    "else",
    "do",
    "end",
    "select",
    "when",
    "otherwise",
    "where",
    "keep",
    "drop",
    "length",
    "format",
    "label",
    "retain",
    "array",
    "output",
    "title",
    "title1",
    "footnote",
    "footnote1",
    "ods",
    "options",
    "libname",
    "define",
    "compute",
    "break",
    "var",
    "class",
    "tables",
    "%macro",
    "%mend",
    "%let",
    "%put",
    "%if",
    "%do",
    "%else",
    "%end",
    "%include",
    "%global",
    "%local",
];

/// Returns true for a string over several lines that holds a `;` and a later line that looks like code.
fn runs_over_statements(string: &str) -> bool {
    let Some(semicolon) = string.find(';') else { return false };
    string[semicolon..].lines().skip(1).any(|line| {
        let line = line.trim_start();
        KEYWORDS.iter().any(|keyword| {
            line.get(..keyword.len()).is_some_and(|start| start.eq_ignore_ascii_case(keyword))
                && !line.as_bytes().get(keyword.len()).is_some_and(|&byte| is_name(byte))
        })
    })
}

/// Returns the position after the quote that closes the string at `at`, or the length of the text.
fn after_string(bytes: &[u8], at: usize) -> usize {
    let quote = bytes[at];
    let mut index = at + 1;
    while index < bytes.len() {
        if bytes[index] != quote {
            index += 1;
        } else if bytes.get(index + 1) == Some(&quote) {
            index += 2;
        } else {
            return index + 1;
        }
    }
    bytes.len()
}

/// The statements of a program, its strings that run over statements and its characters outside ASCII.
type Scanned = (Vec<Statement>, Vec<(usize, usize)>, Vec<(usize, bool)>);

/// Returns the statements of a program and, when the parser found an error, its strings that run over statements. Such
/// a string is read as closed on its first line, so that the code after it is read as code. A program without errors
/// can hold code in a string, as PROC CAS does. The characters outside ASCII come with true when they are in a string.
fn statements(text: &str, has_error: bool) -> Scanned {
    let bytes = text.as_bytes();
    let find = |from: usize, what: &str| text[from..].find(what).map_or(text.len(), |index| from + index);
    let (mut statements, mut runaway, mut characters) = (Vec::new(), Vec::new(), Vec::new());
    let mut words: Vec<(usize, String)> = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        let next = bytes.get(at + 1).copied();
        if byte.is_ascii_whitespace() {
            at += 1;
        } else if byte == b'/' && next == Some(b'*') {
            at = (find(at + 2, "*/") + 2).min(text.len());
        } else if words.is_empty() && (byte == b'*' || byte == b'%' && next == Some(b'*')) {
            at = (find(at, ";") + 1).min(text.len());
        } else if byte == b'\'' || byte == b'"' {
            words.push((at, "\"".to_string()));
            let mut end = after_string(bytes, at);
            if has_error && runs_over_statements(&text[at..end]) {
                runaway.push((at, end));
                let line = &text[at..find(at, "\n")];
                end = at + line.find(';').unwrap_or(line.len());
            }
            characters.extend(text[at..end].char_indices().filter(|(_, c)| !c.is_ascii()).map(|(i, _)| (at + i, true)));
            at = end;
        } else if byte == b';' {
            at += 1;
            if let Some(&(start, _)) = words.first() {
                statements.push(Statement { start, end: at, words: std::mem::take(&mut words) });
                at = after_data(text, at, &statements[statements.len() - 1]);
            }
        } else if byte == b'%' && matches!(next, Some(b'\'' | b'"' | b'(' | b')')) {
            // A quoting function such as %str takes these as text.
            at += 2;
        } else {
            let mut end = at + 1;
            if is_name(byte) || byte == b'%' || byte == b'&' {
                while bytes.get(end).is_some_and(|&byte| is_name(byte)) {
                    end += 1;
                }
            } else {
                end = at + text[at..].chars().next().map_or(1, char::len_utf8);
                if !byte.is_ascii() {
                    characters.push((at, false));
                }
            }
            words.push((at, text[at..end].to_ascii_lowercase()));
            at = end;
        }
    }
    if let Some(&(start, _)) = words.first() {
        statements.push(Statement { start, end: text.len(), words });
    }
    (statements, runaway, characters)
}

/// Returns where code continues after a statement, past data lines and the code of another language.
fn after_data(text: &str, at: usize, statement: &Statement) -> usize {
    let lines = |end: &str| {
        let mut position = at;
        // The first piece is the rest of the line of the statement.
        for line in text[at..].split_inclusive('\n') {
            if position > at && line.contains(end) {
                return position;
            }
            position += line.len();
        }
        text.len()
    };
    match statement.first() {
        "datalines" | "cards" | "lines" | "parmcards" if statement.words.len() == 1 => lines(";"),
        "datalines4" | "cards4" | "lines4" | "parmcards4" => lines(";;;;"),
        "submit" => text[at..].to_ascii_lowercase().find("endsubmit").map_or(text.len(), |index| at + index),
        _ => at,
    }
}

/// Returns the column of a position, and whether only white space is before it on its line.
fn indent(text: &str, at: usize) -> (usize, bool) {
    let line = &text[text[..at].rfind('\n').map_or(0, |index| index + 1)..];
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    (indent, text[..at].trim_end_matches([' ', '\t']).ends_with('\n') || at == indent)
}

/// Closes the innermost block at a closer. When the closer is indented like an outer block, the blocks inside that one
/// are the ones without closer.
fn close(
    text: &str,
    open: &mut Vec<usize>,
    at: usize,
    statement: &Statement,
    found: &mut Vec<Block>,
    closer: &'static str,
) {
    let (column, first) = indent(text, at);
    let floor = open.iter().rposition(|&opener| opener == usize::MAX).map_or(0, |index| index + 1);
    if first && open[floor..].iter().any(|&opener| indent(text, opener).0 == column) {
        while open.len() > floor + 1 && indent(text, open[open.len() - 1]).0 > column {
            let opener = open.pop().expect("the length is checked");
            found.push(Block { opener, closer, boundary: statement.start, boundary_end: statement.end });
        }
    }
    if open.len() > floor {
        open.pop();
    }
}

/// Returns the DO and SELECT groups of DATA steps, the %DO blocks and the macro definitions that have no closer.
fn blocks(text: &str, statements: &[Statement]) -> Vec<Block> {
    let mut found = Vec::new();
    // `usize::MAX` marks a macro definition on the stack of %DO blocks, whose own position is on `definitions`.
    let (mut macro_blocks, mut definitions) = (Vec::new(), Vec::new());
    let mut data: Option<Vec<usize>> = None;
    let end_of_text = Statement { start: text.len(), end: text.len(), words: Vec::new() };
    for statement in statements.iter().chain([&end_of_text]) {
        let first = statement.first();
        let at_end = statement.words.is_empty();
        let closed = |closer, opener| Block { opener, closer, boundary: statement.start, boundary_end: statement.end };
        if at_end || matches!(first, "data" | "proc" | "run" | "quit" | "%macro" | "%mend") {
            found.extend(data.take().into_iter().flatten().map(|opener| closed("end", opener)));
            data = (first == "data").then(Vec::new);
        }
        if first == "%macro" {
            macro_blocks.push(usize::MAX);
            definitions.push(statement.start);
        }
        for (index, (at, word)) in statement.words.iter().enumerate() {
            let before = index.checked_sub(1).map(|index| statement.words[index].1.as_str());
            let assigned = statement.words.get(index + 1).is_some_and(|next| next.1 == "=");
            if let Some(open) = data.as_mut()
                && matches!(word.as_str(), "do" | "select")
                && matches!(before, None | Some("then" | "else" | "otherwise" | ")" | ":"))
                && !assigned
            {
                open.push(*at);
            }
            match word.as_str() {
                "%do" => macro_blocks.push(*at),
                "%end" => close(text, &mut macro_blocks, *at, statement, &mut found, "%end"),
                _ => {}
            }
        }
        if let Some(open) = data.as_mut()
            && first == "end"
            && statement.words.len() == 1
        {
            close(text, open, statement.start, statement, &mut found, "end");
        }
        if first == "%mend" || at_end {
            while let Some(opener) = macro_blocks.pop() {
                if opener != usize::MAX {
                    found.push(closed("%end", opener));
                } else {
                    let definition = definitions.pop();
                    if first == "%mend" {
                        break;
                    }
                    found.extend(definition.map(|opener| closed("%mend", opener)));
                }
            }
        }
    }
    found
}
