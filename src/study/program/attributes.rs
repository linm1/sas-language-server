//! The LABEL, LENGTH, FORMAT and ATTRIB statements of a DATA step.

use super::{Attribute, Value, identifier, is, literal};
use crate::diagnostics::semantic::lex::Token;

fn attribute(variable: &Token, value: Value, start: usize, end: usize) -> Attribute {
    Attribute { variable: variable.text.clone(), value, start, end }
}

pub(super) fn label_statement(tokens: &[&Token]) -> Vec<Attribute> {
    let mut found = Vec::new();
    for window in tokens.windows(3) {
        if window[1].text == "="
            && identifier(&window[0].text)
            && let Some(label) = literal(window[2])
        {
            found.push(attribute(window[0], Value::Label(label), window[2].start, window[2].end));
        }
    }
    found
}

/// A length or format value that starts at `at`, with the `$` before it, and the index after it.
struct Sized {
    character: bool,
    text: String,
    start: usize,
    end: usize,
    next: usize,
}

fn value_at(tokens: &[&Token], at: usize) -> Option<Sized> {
    let first = tokens.get(at)?;
    let character = first.text == "$";
    let value = tokens.get(at + usize::from(character))?;
    Some(Sized {
        character,
        text: value.text.clone(),
        start: first.start,
        end: value.end,
        next: at + usize::from(character) + 1,
    })
}

fn length_value(sized: &Sized) -> Option<Value> {
    let length = sized.text.trim_end_matches('.').parse().ok()?;
    Some(Value::Length { character: sized.character, length })
}

fn format_value(sized: &Sized) -> Value {
    let dollar = if sized.character { "$" } else { "" };
    Value::Format(format!("{dollar}{}", sized.text))
}

/// Reads a LENGTH or FORMAT statement, in which each value applies to the names before it.
fn listed_values(
    tokens: &[&Token],
    value_starts: fn(&str) -> bool,
    make: fn(&Sized) -> Option<Value>,
) -> Vec<Attribute> {
    let mut found = Vec::new();
    let mut names: Vec<&Token> = Vec::new();
    let mut at = 1;
    while at < tokens.len() {
        let token = tokens[at];
        if token.text == "default" && is(tokens.get(at + 1), "=") {
            at = value_at(tokens, at + 2).map_or(tokens.len(), |value| value.next);
        } else if token.text == "$" || value_starts(&token.text) {
            let Some(sized) = value_at(tokens, at) else { break };
            for variable in names.drain(..) {
                if let Some(value) = make(&sized) {
                    found.push(attribute(variable, value, sized.start, sized.end));
                }
            }
            at = sized.next;
        } else {
            names.push(token);
            at += 1;
        }
    }
    found
}

pub(super) fn length_statement(tokens: &[&Token]) -> Vec<Attribute> {
    listed_values(tokens, |text| text.starts_with(|c: char| c.is_ascii_digit()), length_value)
}

pub(super) fn format_statement(tokens: &[&Token]) -> Vec<Attribute> {
    // A variable name holds no `.`, so a word with one is a format.
    listed_values(tokens, |text| text.contains('.'), |sized| Some(format_value(sized)))
}

pub(super) fn attrib_statement(tokens: &[&Token]) -> Vec<Attribute> {
    let mut found = Vec::new();
    let mut names: Vec<&Token> = Vec::new();
    let mut given = false;
    let mut at = 1;
    while at < tokens.len() {
        let token = tokens[at];
        if !is(tokens.get(at + 1), "=") {
            if given {
                names.clear();
                given = false;
            }
            names.push(token);
            at += 1;
            continue;
        }
        let Some(sized) = value_at(tokens, at + 2) else { break };
        for variable in &names {
            let value = match token.text.as_str() {
                "label" => tokens.get(at + 2).and_then(|token| literal(token)).map(Value::Label),
                "length" => length_value(&sized),
                "format" => Some(format_value(&sized)),
                _ => None,
            };
            if let Some(value) = value {
                found.push(attribute(variable, value, sized.start, sized.end));
            }
        }
        given = true;
        at = sized.next;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::read;

    #[test]
    fn gives_no_attribute_to_a_name_that_a_macro_call_is_attached_to() {
        for (attached, plain) in [
            ("label %prefix()studyid='Temp'", "label studyid='Temp'"),
            ("label studyid%sfx='Temp'", "label studyid='Temp'"),
            ("length %prefix()studyid $2", "length studyid $2"),
            ("format studyid%sfx date9.", "format studyid date9."),
            ("attrib %prefix()studyid label='Temp'", "attrib studyid label='Temp'"),
        ] {
            let attributes = |part: &str| read(&format!("data adxx; {part}; run;")).steps[0].attributes.len();
            assert_eq!(attributes(attached), 0, "{attached}");
            assert_eq!(attributes(plain), 1, "{plain}");
        }
    }

    #[test]
    fn skips_a_label_statement_that_holds_macro_code() {
        let attributes = |part: &str| read(&format!("data adxx; {part}; run;")).steps[0].attributes.len();
        assert_eq!(attributes("label studyid=\"Temp\" &more_labels"), 0);
        assert_eq!(attributes("%prefix()label studyid='Temp'"), 1);
    }
}
