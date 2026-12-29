//! The places at which macro code keeps the rules from reading a name or a clause.

use std::ops::Range;

use super::{after_group, is, quoted};
use crate::diagnostics::semantic::lex::Token;

/// The words that end a WHERE clause of PROC SQL.
const AFTER_WHERE: [&str; 6] = ["except", "group", "having", "intersect", "order", "union"];

/// Returns true when a token outside quotation marks calls a macro or refers to a macro variable. A `&` that stands
/// alone is the operator AND.
pub(super) fn holds_macro_code(tokens: &[&Token]) -> bool {
    tokens.iter().any(|token| {
        let reference = token.text.contains('&') && !token.text.chars().all(|c| c == '&');
        !quoted(token) && (reference || token.text.contains('%'))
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

/// Returns the index at which the WHERE clause that starts at `from` ends.
fn clause_end(tokens: &[&Token], from: usize) -> usize {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(from) {
        match token.text.as_str() {
            "(" => depth += 1,
            ")" if depth == 0 => return index,
            ")" => depth -= 1,
            word if depth == 0 && AFTER_WHERE.contains(&word) => return index,
            _ => {}
        }
    }
    tokens.len()
}

/// Returns the bytes of each WHERE clause and `WHERE=` option of a statement of PROC SQL that holds macro code.
pub(super) fn skipped_where(tokens: &[&Token]) -> Vec<Range<usize>> {
    let wheres = tokens.iter().enumerate().filter(|(_, token)| token.text == "where");
    wheres
        .filter_map(|(index, _)| {
            let clause = if is(tokens.get(index + 1), "=") {
                &tokens[index + 2..after_group(tokens, index + 2)]
            } else {
                &tokens[index + 1..clause_end(tokens, index + 1)]
            };
            let (first, last) = (clause.first()?, clause.last()?);
            holds_macro_code(clause).then(|| first.start..last.end)
        })
        .collect()
}
