//! The places at which macro code keeps the rules from reading a name or a clause, and the macro code that stands
//! around the SAS code of a statement.

use std::ops::Range;

use super::{after_group, closing, identifier, is};
use crate::diagnostics::semantic::lex::Token;

/// The tokens that end a WHERE, ON or HAVING clause of PROC SQL outside parentheses. [`ends`] gives those of the
/// other clauses. LEFT, RIGHT and FULL are not listed, because they are also functions and a `join` follows them.
const CLAUSE_ENDS: [&str; 13] = [
    ",",
    "cross",
    "except",
    "group",
    "having",
    "inner",
    "intersect",
    "join",
    "natural",
    "on",
    "order",
    "union",
    "where",
];

/// The macro statements that write no SAS statement.
const SILENT_MACRO_STATEMENTS: [&str; 14] = [
    "%abort", "%copy", "%display", "%global", "%goto", "%input", "%let", "%local", "%put", "%return", "%symdel",
    "%syscall", "%syslput", "%sysrput",
];

/// Returns true when a statement starts with macro code that can write SAS statements.
pub(super) fn generates(statement: &[&Token]) -> bool {
    statement.first().is_some_and(|first| {
        let word = first.text.as_str();
        word.starts_with('%') && !word.ends_with(':') && !SILENT_MACRO_STATEMENTS.contains(&word)
    })
}

/// Returns a statement without the macro code before its SAS code, and true when the statement starts or ends a macro
/// definition.
pub(super) fn sas_code<'a>(mut tokens: &'a [&'a Token]) -> (&'a [&'a Token], bool) {
    loop {
        let Some(first) = tokens.first() else { return (tokens, false) };
        let rest = &tokens[1..];
        tokens = match first.text.as_str() {
            "%macro" | "%mend" => return (&[], true),
            "%then" | "%else" => rest,
            "%if" => {
                let then = rest.iter().position(|token| token.text == "%then");
                then.map_or(&[][..], |then| &rest[then + 1..])
            }
            "%abort" | "%copy" | "%display" | "%do" | "%end" | "%global" | "%goto" | "%inc" | "%include" | "%input"
            | "%let" | "%local" | "%put" | "%return" | "%symdel" | "%syscall" | "%sysexec" | "%syslput"
            | "%sysrput" | "%window" => &[],
            word if word.starts_with('%') => {
                let rest = &rest[after_group(rest, 0)..];
                if is(rest.first(), ":") { &rest[1..] } else { rest }
            }
            // A statement label.
            word if identifier(word) && is(rest.first(), ":") => &rest[1..],
            _ => return (tokens, false),
        };
    }
}

/// Returns true when a token outside single quotation marks calls a macro or refers to a macro variable. A `&` that
/// stands alone is the operator AND.
pub(super) fn holds_macro_code(tokens: &[&Token]) -> bool {
    tokens.iter().any(|token| {
        let reference = token.text.contains('&') && !token.text.chars().all(|c| c == '&');
        !token.text.starts_with('\'') && (reference || token.text.contains('%'))
    })
}

/// Returns true when the name at `at` is only a part of a name, because a macro call is written directly before or
/// after it.
pub(super) fn attached(tokens: &[&Token], at: usize) -> bool {
    followed(tokens, at) || follows_call(tokens, at)
}

/// Returns true when a macro call starts where the token at `at` ends.
fn followed(tokens: &[&Token], at: usize) -> bool {
    tokens.get(at + 1).is_some_and(|next| next.start == tokens[at].end && next.text.starts_with('%'))
}

/// Returns true when the token at `at` starts where the arguments of a macro call end.
fn follows_call(tokens: &[&Token], at: usize) -> bool {
    let Some(last) = at.checked_sub(1) else { return false };
    if tokens[last].text != ")" || tokens[last].end != tokens[at].start {
        return false;
    }
    let mut depth = 0usize;
    for index in (0..=last).rev() {
        match tokens[index].text.as_str() {
            ")" => depth += 1,
            "(" => {
                depth -= 1;
                if depth == 0 {
                    return index.checked_sub(1).is_some_and(|name| tokens[name].text.starts_with('%'));
                }
            }
            _ => {}
        }
    }
    false
}

/// Returns the index after the name at `at` and the macro calls that are attached to its end.
pub(super) fn after_name(tokens: &[&Token], mut at: usize) -> usize {
    while followed(tokens, at) {
        let end = after_group(tokens, at + 2);
        at = end - 1;
    }
    at + 1
}

/// Returns true when a word ends the clause of PROC SQL that the keyword `clause` starts.
fn ends(clause: &str, word: &str) -> bool {
    let set_operator = matches!(word, "except" | "intersect" | "union");
    match clause {
        "select" => set_operator || matches!(word, "from" | "into"),
        "from" => set_operator || matches!(word, "group" | "having" | "order" | "where"),
        "group" => set_operator || matches!(word, "having" | "order"),
        "order" => set_operator,
        _ => CLAUSE_ENDS.contains(&word),
    }
}

/// Returns the index at which the clause that starts at `from` ends.
fn clause_end(tokens: &[&Token], from: usize, clause: &str) -> usize {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(from) {
        match token.text.as_str() {
            "(" => depth += 1,
            ")" if depth == 0 => return index,
            ")" => depth -= 1,
            word if depth == 0 && ends(clause, word) => return index,
            _ => {}
        }
    }
    tokens.len()
}

/// Returns the indices of the tokens of the clause or `WHERE=` option that the token at `index` starts. FROM is not
/// one of them, because [`skipped_from`] reads it.
fn clause_at(tokens: &[&Token], index: usize) -> Option<Range<usize>> {
    let word = tokens[index].text.as_str();
    let next = index + 1;
    match word {
        "where" if is(tokens.get(next), "=") => Some(next + 1..after_group(tokens, next + 1)),
        "select" | "where" | "on" | "having" => Some(next..clause_end(tokens, next, word)),
        "group" | "order" if is(tokens.get(next), "by") => Some(next + 1..clause_end(tokens, next + 1, word)),
        _ => None,
    }
}

/// Returns the bytes of the tokens of each FROM clause that holds macro code. The ON conditions and the queries in
/// parentheses are clauses of their own. A table name that a known `%LET` value completes is no macro code.
fn skipped_from(tokens: &[&Token], table_names: &[usize]) -> Vec<Range<usize>> {
    let conditions: Vec<Range<usize>> =
        (0..tokens.len()).filter(|&index| tokens[index].text == "on").filter_map(|on| clause_at(tokens, on)).collect();
    let mut skipped = Vec::new();
    for (from, _) in tokens.iter().enumerate().filter(|(_, token)| token.text == "from") {
        let end = clause_end(tokens, from + 1, "from");
        let mut own = Vec::new();
        let mut at = from + 1;
        while at < end {
            if tokens[at].text == "(" && is(tokens.get(at + 1), "select") {
                at = closing(tokens, at);
                continue;
            }
            if !conditions.iter().any(|condition| condition.contains(&at)) {
                own.push(tokens[at]);
            }
            at += 1;
        }
        let code: Vec<&Token> = own.iter().copied().filter(|token| !table_names.contains(&token.start)).collect();
        if holds_macro_code(&code) {
            skipped.extend(own.iter().map(|token| token.start..token.end));
        }
    }
    skipped
}

/// Returns the bytes of each clause and `WHERE=` option of a statement of PROC SQL that holds macro code.
/// `table_names` holds the bytes at which the table names of FROM and JOIN start.
pub(super) fn skipped_clauses(tokens: &[&Token], table_names: &[usize]) -> Vec<Range<usize>> {
    let clauses = (0..tokens.len()).filter_map(|index| clause_at(tokens, index));
    let mut skipped: Vec<Range<usize>> = clauses
        .filter(|clause| holds_macro_code(&tokens[clause.clone()]))
        .map(|clause| tokens[clause.start].start..tokens[clause.end - 1].end)
        .collect();
    skipped.extend(skipped_from(tokens, table_names));
    skipped
}

#[cfg(test)]
mod tests {
    use super::super::read;

    #[test]
    fn leaves_a_condition_unchecked_when_its_action_holds_macro_code() {
        let constants = |statement: &str| read(&format!("data a; {statement}; run;")).constants.len();
        for action in ["y=&value", "y{&i}=1", "y=\"&value\"", "y=\"50%\""] {
            assert_eq!(constants(&format!("if x='BAD' then {action}")), 0, "{action}");
        }
        for action in ["y=1", "y=a & b", "output"] {
            assert_eq!(constants(&format!("if x='BAD' then {action}")), 1, "{action}");
        }
    }

    #[test]
    fn skips_a_statement_that_holds_double_quoted_macro_code() {
        let step = |statement: &str| read(&format!("data a; {statement}; run;")).steps.remove(0);
        assert_eq!(step("attrib x length=8 label=\"&l\"").attributes.len(), 0);
        assert_eq!(step("attrib x length=8 label='&l'").attributes.len(), 1);
        assert!(read("data a; if x=\"&v\" or y='BAD' then z=1; run;").constants.is_empty());
    }
}
