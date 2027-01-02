//! Signature help for functions, CALL routines, macro functions and macros.

use std::ops::Range;

use lsp_types::{Documentation, ParameterInformation, ParameterLabel, Position, SignatureHelp, SignatureInformation};
use tree_sitter::Node;

use crate::analysis::SymbolKind;
use crate::builtins::{self, Callable};
use crate::document::Document;
use crate::functions;
use crate::study::Catalogs;
use crate::workspace::Workspace;

/// Returns the signature of the innermost call around a position and the index of the argument at the position.
pub fn signature_help(workspace: &Workspace, document: &Document, position: Position) -> Option<SignatureHelp> {
    let offset = document.offset(position);
    let (name, open, kind) = enclosing_call(document, offset)?;
    let typed = &document.text[open..offset];
    let arguments = if kind == CallKind::Macro { split_macro_arguments(typed) } else { split_arguments(typed) };
    let (label, parameters, description) = if kind == CallKind::Macro {
        user_macro(workspace, &name)
            .or_else(|| builtin(builtins::macro_function(&format!("%{name}"))?))
            .or_else(|| catalog_macro(workspace, &name))?
    } else {
        let builtin_call =
            if kind == CallKind::Routine { builtins::call_routine(&name) } else { builtins::function(&name) };
        builtin_call
            .and_then(builtin)
            .or_else(|| user_function(workspace, &name))
            .or_else(|| if kind == CallKind::Function { added_function(&name) } else { None })?
    };
    let active_parameter = if kind == CallKind::Macro {
        macro_parameter(&parameters, &arguments)
    } else {
        let active = arguments.len() - 1;
        let repeated = parameters.last().is_some_and(|parameter| parameter.ends_with("..."));
        if repeated { active.min(parameters.len().saturating_sub(1)) } else { active }
    };
    Some(SignatureHelp {
        signatures: vec![SignatureInformation {
            label,
            documentation: description.map(Documentation::String),
            parameters: Some(
                parameters
                    .into_iter()
                    .map(|parameter| ParameterInformation {
                        label: ParameterLabel::Simple(parameter),
                        documentation: None,
                    })
                    .collect(),
            ),
            active_parameter: Some(active_parameter as u32),
        }],
        active_signature: Some(0),
        active_parameter: Some(active_parameter as u32),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CallKind {
    Function,
    Routine,
    Macro,
}

type Signature = (String, Vec<String>, Option<String>);

fn builtin(callable: &Callable) -> Option<Signature> {
    Some((callable.signature(), callable.labels(), Some(callable.description.to_string())))
}

/// Returns the signature of a function that has no description.
fn added_function(name: &str) -> Option<Signature> {
    let signature = functions::signature(name)?;
    Some((signature.to_string(), functions::parameters(signature)?, None))
}

/// Returns the index of the macro parameter that the last argument fills. A keyword argument such as `by=x` fills
/// the parameter of that name, and a positional argument fills the positional parameter in the same position.
fn macro_parameter(parameters: &[String], arguments: &[&str]) -> usize {
    let keyword_name = |text: &str| {
        let (name, _) = text.split_once('=')?;
        let name = name.trim();
        let valid = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        valid.then(|| name.to_ascii_lowercase())
    };
    let current = arguments.last().copied().unwrap_or("");
    if let Some(name) = keyword_name(current) {
        return parameters
            .iter()
            .position(|parameter| keyword_name(parameter).is_some_and(|parameter| parameter == name))
            .unwrap_or(parameters.len());
    }
    let position =
        arguments[..arguments.len().saturating_sub(1)].iter().filter(|text| keyword_name(text).is_none()).count();
    let typed = current.trim().to_ascii_lowercase();
    let keyword = |exact: bool| {
        parameters.iter().position(|parameter| {
            keyword_name(parameter)
                .is_some_and(|name| if exact { name == typed } else { !typed.is_empty() && name.starts_with(&typed) })
        })
    };
    if let Some(index) = keyword(true) {
        return index;
    }
    let positional = parameters.iter().enumerate().filter(|(_, parameter)| !parameter.contains('=')).nth(position);
    let given: Vec<String> = arguments.iter().filter_map(|text| keyword_name(text)).collect();
    let unused = || {
        parameters.iter().position(|parameter| {
            keyword_name(parameter).is_some_and(|name| typed.is_empty() && !given.contains(&name))
        })
    };
    positional.map(|(index, _)| index).or_else(|| keyword(false)).or_else(unused).unwrap_or(parameters.len())
}

/// Returns the definition of a macro or FCMP function of the workspace.
fn user_definition<'workspace>(
    workspace: &'workspace Workspace,
    kind: SymbolKind,
    name: &str,
) -> Option<&'workspace crate::analysis::Occurrence> {
    let name = name.to_ascii_lowercase();
    workspace.files().flat_map(|(_, file)| file.named(kind, &name)).find(|occurrence| occurrence.definition)
}

/// Returns the parameters of a macro of the workspace as its definition writes them, such as `ds` and `n=5`.
pub fn macro_parameters(workspace: &Workspace, name: &str) -> Option<Vec<String>> {
    user_macro(workspace, name).map(|(_, parameters, _)| parameters)
}

/// Returns the signature of a macro of the workspace from the parameter list of its definition.
fn user_macro(workspace: &Workspace, name: &str) -> Option<Signature> {
    let definition = user_definition(workspace, SymbolKind::Macro, name)?;
    let detail = definition.detail.clone()?;
    let parameters = match detail.find('(') {
        Some(open) => parameter_list(&detail[open + 1..], Syntax::Macro),
        None => Vec::new(),
    };
    Some((detail, parameters, definition.documentation.clone()))
}

/// Returns the signature of a macro of a catalogue, with a positional parameter written without `=`.
fn catalog_macro(workspace: &Workspace, name: &str) -> Option<Signature> {
    let catalogs = Catalogs::of_settings(&workspace.settings, &workspace.roots);
    let entry = catalogs.find(name)?;
    let parameters = entry.declared();
    let label = format!("%{}({})", entry.name, parameters.join(", "));
    Some((label, parameters, entry.description.clone()))
}

/// Returns the signature of an FCMP function of the workspace from its header.
fn user_function(workspace: &Workspace, name: &str) -> Option<Signature> {
    let definition = user_definition(workspace, SymbolKind::Function, name)?;
    let detail = definition.detail.clone()?;
    let open = detail.find('(')?;
    let parameters = parameter_list(&detail[open + 1..], Syntax::Function);
    Some((detail.clone(), parameters, definition.documentation.clone()))
}

/// Returns the parameters of a parameter list that starts after its opening parenthesis, up to the closing one.
pub(crate) fn parameter_list(text: &str, syntax: Syntax) -> Vec<String> {
    let end = scan_arguments(text, syntax).end;
    split(&text[..end], syntax)
        .into_iter()
        .map(|parameter| parameter.trim().to_string())
        .filter(|parameter| !parameter.is_empty())
        .collect()
}

/// Finds the innermost call whose parentheses contain an offset and returns its name, the offset after its opening
/// parenthesis and its kind.
fn enclosing_call(document: &Document, offset: usize) -> Option<(String, usize, CallKind)> {
    let mut node = Some(document.leaf_at(offset.saturating_sub(1)));
    while let Some(current) = node {
        if let Some(found) = call_of(document, current, offset) {
            return Some(found);
        }
        node = current.parent();
    }
    None
}

/// Returns the call information of a node when it is a call whose argument list contains an offset.
fn call_of(document: &Document, node: Node, offset: usize) -> Option<(String, usize, CallKind)> {
    let (name_field, arguments_field, kind) = match node.kind() {
        "call_expression" => ("function", "arguments", CallKind::Function),
        "call_statement" => ("routine", "arguments", CallKind::Routine),
        "macro_call" => ("name", "arguments", CallKind::Macro),
        _ => return None,
    };
    let name = node.child_by_field_name(name_field)?;
    let arguments = node.child_by_field_name(arguments_field)?;
    let open = arguments.start_byte() + 1;
    let closed = document.text[..arguments.end_byte()].ends_with(')');
    let inside = open <= offset && (offset < arguments.end_byte() || !closed && offset <= arguments.end_byte());
    if !inside {
        return None;
    }
    let text = document.node_text(name).trim_start_matches('%').to_string();
    Some((text, open, kind))
}

/// Returns true when a `(` that follows a text opens the argument of `%STR` or `%NRSTR`.
pub(crate) fn opens_quoting(before: &str) -> bool {
    let before = before.trim_end().as_bytes();
    ["%str", "%nrstr"].iter().any(|name| {
        before.len().checked_sub(name.len()).is_some_and(|at| before[at..].eq_ignore_ascii_case(name.as_bytes()))
    })
}

/// Returns true when a text starts with a `%` and a quotation mark, parenthesis or `%`. Inside the argument of `%STR` or
/// `%NRSTR` the first `%` quotes the character after it.
pub(crate) fn starts_with_escape(text: &str) -> bool {
    matches!(text.as_bytes(), [b'%', b'\'' | b'"' | b'(' | b')' | b'%', ..])
}

/// The rules by which an argument text is read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Syntax {
    /// The arguments of a function or CALL routine and the header of an FCMP function, in which brackets and braces
    /// nest as parentheses do.
    Function,
    /// The arguments of a macro call and the parameters of a `%MACRO` statement, in which only parentheses nest.
    Macro,
}

/// Where the parts of an argument text stand.
pub(crate) struct ArgumentList {
    /// The byte of the parenthesis that closes the list, or the length of the text.
    pub end: usize,
    /// The bytes of the commas that separate the arguments.
    commas: Vec<usize>,
    /// The bytes of the comments before the end.
    pub comments: Vec<Range<usize>>,
}

/// Reads an argument text that starts after its opening parenthesis. Parentheses, commas and quotation marks inside
/// quotes or comments are text. In the argument of `%STR` or `%NRSTR`, a quotation mark or parenthesis that `%` quotes
/// outside quotes neither opens nor closes anything.
pub(crate) fn scan_arguments(text: &str, syntax: Syntax) -> ArgumentList {
    let brackets = syntax == Syntax::Function;
    let mut list = ArgumentList { end: text.len(), commas: Vec::new(), comments: Vec::new() };
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    // The depth inside the parentheses of the `%STR` or `%NRSTR` that the character is in.
    let mut quoting = None;
    // The end of the last character that is no white space and is in no comment.
    let mut written = 0;
    let mut at = 0;
    while let Some(character) = text[at..].chars().next() {
        let mut next = at + character.len_utf8();
        match (quote, character) {
            (Some(open), _) if character == open => quote = None,
            (Some(_), _) => {}
            (None, '%') if quoting.is_some() && starts_with_escape(&text[at..]) => next += 1,
            (None, '\'' | '"') => quote = Some(character),
            (None, '/') if text[at..].starts_with("/*") => {
                next = text[at + 2..].find("*/").map_or(text.len(), |end| at + end + 4);
                list.comments.push(at..next);
                at = next;
                continue;
            }
            (None, '(' | '[' | '{') if character == '(' || brackets => {
                depth += 1;
                let opens = character == '(' && opens_quoting(&text[..written]);
                quoting = quoting.or_else(|| opens.then_some(depth));
            }
            (None, ')') if depth == 0 => {
                list.end = at;
                break;
            }
            (None, ')' | ']' | '}') if character == ')' || brackets => {
                depth = depth.saturating_sub(1);
                quoting = quoting.filter(|&group| depth >= group);
            }
            (None, ',') if depth == 0 => list.commas.push(at),
            _ => {}
        }
        if !character.is_whitespace() {
            written = next;
        }
        at = next;
    }
    list
}

/// Splits a text at the commas that separate its arguments. The result has one more element than the text has such
/// commas.
fn split(text: &str, syntax: Syntax) -> Vec<&str> {
    let mut start = 0;
    let mut pieces = Vec::new();
    for comma in scan_arguments(text, syntax).commas {
        pieces.push(&text[start..comma]);
        start = comma + 1;
    }
    pieces.push(&text[start..]);
    pieces
}

/// Splits the argument text of a function call.
pub(crate) fn split_arguments(text: &str) -> Vec<&str> {
    split(text, Syntax::Function)
}

/// Splits the argument text of a macro call.
pub(crate) fn split_macro_arguments(text: &str) -> Vec<&str> {
    split(text, Syntax::Macro)
}

#[cfg(test)]
mod tests {
    use super::{Syntax, parameter_list, signature_help, split_arguments, split_macro_arguments};
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use crate::workspace::Workspace;
    use lsp_types::{Position, Url};

    fn help(text: &str, position: Position) -> Option<(String, u32)> {
        let mut workspace = Workspace::default();
        let uri = Url::parse("file:///a.sas").unwrap();
        workspace
            .open
            .insert(uri.clone(), Document::new(uri.clone(), Dialect::Sas, 1, text.to_string(), Encoding::Utf16));
        signature_help(&workspace, &workspace.open[&uri], position)
            .map(|help| (help.signatures[0].label.clone(), help.active_parameter.unwrap()))
    }

    #[test]
    fn shows_function_and_macro_signatures() {
        let text = "%macro rpt(ds, by=); %mend;\ndata a; x = substr(s, 2, 3); run;\n%rpt(a, by=x)\n";
        assert_eq!(help(text, Position::new(1, 22)), Some(("SUBSTR(string, position <, length>)".to_string(), 1)));
        assert_eq!(help(text, Position::new(2, 8)), Some(("%rpt(ds, by=)".to_string(), 1)));
    }

    #[test]
    fn splits_at_top_level_commas() {
        assert_eq!(split_arguments("a, f(b, c), 'x,y', ").len(), 4);
    }

    #[test]
    fn nests_brackets_and_braces_only_outside_macro_code() {
        for text in ["a[i, j], b", "a{i, j}, b"] {
            assert_eq!(split_arguments(text).len(), 2, "{text}");
            assert_eq!(split_macro_arguments(text).len(), 3, "{text}");
        }
        for text in ["label=%str([), x=1", "label=], x=1", "a=%str([0, 10%)), b", "%str /*(*/ (a%)b), c"] {
            assert_eq!(split_macro_arguments(text).len(), 2, "{text}");
        }
        assert_eq!(split_macro_arguments("a /* , ' */, b").len(), 2);
    }

    #[test]
    fn ends_a_parameter_list_at_its_own_parenthesis() {
        let parameters = parameter_list("a=%str(x%)y), b=')' /* ) */) tail", Syntax::Macro);
        assert_eq!(parameters, ["a=%str(x%)y)", "b=')' /* ) */"]);
    }

    #[test]
    fn matches_keyword_arguments_by_name() {
        let text = "%macro rpt(ds, title, by=%str(a,b), where=); %mend;\n%rpt(by=x, a)\n%rpt(a, where=)\n";
        assert_eq!(help(text, Position::new(1, 7)), Some(("%rpt(ds, title, by=%str(a,b), where=)".to_string(), 2)));
        assert_eq!(help(text, Position::new(1, 12)).map(|help| help.1), Some(0));
        assert_eq!(help(text, Position::new(2, 14)).map(|help| help.1), Some(3));
    }

    #[test]
    fn splits_past_the_quotes_and_parentheses_that_macro_quoting_escapes() {
        for text in [
            "%str(Subject%'s Value), b",
            "%str(a %\" quote), b",
            "%str(a%)b), c",
            "%str(a%(b), c",
            "%str(400%%), b",
            "x='50%', y",
            "x=\"Change (%)\", y",
            "%STR (a%)b), c",
            "%nrstr((a)%'), c",
            "stat=n (%), by=",
            "label=%bquote(50%), by=",
            "label=%str(x) (%), by=",
        ] {
            assert_eq!(split_arguments(text).len(), 2, "{text}");
        }
    }
}
