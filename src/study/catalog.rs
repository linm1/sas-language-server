//! Macro catalogues of section 5 of `docs/study/SPEC.md`, which describe macros whose source is not in the workspace,
//! and what SAS006, SAS027 and SAS033 take from them.

use std::collections::{HashMap, HashSet};

use lsp_types::Range;
use serde::Deserialize;

use super::program::{is_macro_code, starts_with_trigger};
use crate::analysis::MacroCall;
use crate::diagnostics::Finding;
use crate::signature::{opens_quoting, split_arguments, starts_with_escape};

/// The only value of `schema` that is read.
const SCHEMA: u64 = 1;

#[derive(Debug, Default)]
pub struct Catalog {
    pub macros: Vec<CatalogMacro>,
}

#[derive(Debug, Deserialize)]
pub struct CatalogMacro {
    #[serde(default)]
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub parameters: Vec<Parameter>,
    #[serde(default)]
    pub creates: Vec<Creates>,
}

#[derive(Debug, Deserialize)]
pub struct Parameter {
    pub name: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub positional: bool,
    pub default: Option<String>,
    pub values: Option<Vec<String>>,
    pub description: Option<String>,
}

/// Global macro variables that a call defines.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Creates {
    /// The variable of this name.
    Name(String),
    /// Every variable whose name starts with the value of this parameter.
    PrefixParameter(String),
}

#[derive(Deserialize)]
struct File {
    macros: Vec<CatalogMacro>,
}

/// Reads a catalogue from the bytes of its file.
pub fn read(bytes: &[u8]) -> Result<Catalog, String> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|error| format!("it is not JSON: {error}"))?;
    if value.get("schema").and_then(serde_json::Value::as_u64) != Some(SCHEMA) {
        return Err(format!("its schema is not {SCHEMA}"));
    }
    let File { macros } =
        serde_json::from_value(value).map_err(|error| format!("it is not a macro catalogue: {error}"))?;
    if macros.iter().any(|entry| entry.name.is_empty()) {
        return Err("it has a macro without a name".to_string());
    }
    Ok(Catalog { macros })
}

impl CatalogMacro {
    fn parameter(&self, name: &str) -> Option<&Parameter> {
        self.parameters.iter().find(|parameter| parameter.name.eq_ignore_ascii_case(name))
    }

    /// Returns the signature in the form `%name(param=default, ...)`.
    pub fn signature(&self) -> String {
        let parameters: Vec<String> = self
            .parameters
            .iter()
            .map(|parameter| format!("{}={}", parameter.name, parameter.default.as_deref().unwrap_or_default()))
            .collect();
        format!("%{}({})", self.name, parameters.join(", "))
    }

    /// Returns the parameters as a `%MACRO` statement writes them, a positional one without `=`.
    pub fn declared(&self) -> Vec<String> {
        self.parameters
            .iter()
            .map(|parameter| {
                if parameter.positional {
                    parameter.name.clone()
                } else {
                    format!("{}={}", parameter.name, parameter.default.as_deref().unwrap_or_default())
                }
            })
            .collect()
    }

    /// Returns the value that a call gives a parameter, or else its default value.
    fn value<'a>(&'a self, call: &'a MacroCall, name: &str) -> Option<&'a str> {
        let keyword = call.keywords.iter().find(|(keyword, _)| keyword.eq_ignore_ascii_case(name));
        let place = self.parameters.iter().position(|parameter| parameter.name.eq_ignore_ascii_case(name));
        let positional = place.filter(|&place| self.parameters[place].positional);
        keyword
            .map(|(_, value)| value)
            .or_else(|| positional.and_then(|place| call.positional.get(place)))
            .map(String::as_str)
            .or_else(|| self.parameter(name).and_then(|parameter| parameter.default.as_deref()))
    }
}

/// Returns the lower-case names and name prefixes of the macro variables that calls of catalogue macros define.
pub fn created<'a>(
    catalogs: &super::Catalogs,
    calls: impl Iterator<Item = &'a MacroCall>,
) -> (HashSet<String>, Vec<String>) {
    let mut exact = HashSet::new();
    let mut prefixes = HashSet::new();
    if catalogs.is_empty() {
        return (exact, Vec::new());
    }
    let mut known: HashMap<&str, &CatalogMacro> = HashMap::new();
    for call in calls {
        let entry = match known.get(call.name.as_str()) {
            Some(entry) => entry,
            None => {
                let Some(entry) = catalogs.find(&call.name) else { continue };
                known.entry(call.name.as_str()).or_insert(entry)
            }
        };
        for creates in &entry.creates {
            match creates {
                Creates::Name(name) => {
                    exact.insert(name.to_ascii_lowercase());
                }
                Creates::PrefixParameter(parameter) => {
                    let value = entry.value(call, parameter).map(str::trim).unwrap_or_default();
                    if !value.is_empty() && !is_macro_code(value) {
                        prefixes.insert(value.to_ascii_lowercase());
                    }
                }
            }
        }
    }
    (exact, prefixes.into_iter().collect())
}

/// Returns the text inside the parentheses that follow the name of a call, without its comments.
fn arguments(text: &str, name_end: usize) -> String {
    let mut after = text[name_end..].trim_start();
    while let Some(comment) = after.strip_prefix("/*") {
        after = comment.find("*/").map_or("", |end| comment[end + 2..].trim_start());
    }
    let Some(inside) = after.strip_prefix('(') else { return String::new() };
    let mut found = String::new();
    let mut depth = 0usize;
    let mut quote = None;
    // The depth inside the parentheses of the `%STR` or `%NRSTR` that the character is in.
    let mut quoting = None;
    let mut characters = inside.char_indices();
    while let Some((at, character)) = characters.next() {
        match (quote, character) {
            (Some(open), _) if character == open => quote = None,
            (Some(_), _) => {}
            (None, '%') if quoting.is_some() && starts_with_escape(&inside[at..]) => {
                found.push(character);
                found.extend(characters.next().map(|(_, quoted)| quoted));
                continue;
            }
            (None, '\'' | '"') => quote = Some(character),
            (None, '/') if inside[at..].starts_with("/*") => {
                let end = inside[at + 2..].find("*/").map_or(inside.len(), |end| at + end + 4);
                while characters.as_str().len() > inside.len() - end && characters.next().is_some() {}
                found.push(' ');
                continue;
            }
            (None, '(') => {
                depth += 1;
                quoting = quoting.or_else(|| opens_quoting(&inside[..at]).then_some(depth));
            }
            (None, ')') if depth == 0 => break,
            (None, ')') => {
                depth -= 1;
                quoting = quoting.filter(|&group| depth >= group);
            }
            _ => {}
        }
        found.push(character);
    }
    found
}

/// Returns the name and value of an argument that is written as `name=value`.
fn keyword(argument: &str) -> Option<(&str, &str)> {
    let (name, value) = argument.split_once('=')?;
    let name = name.trim();
    super::program::identifier(name).then(|| (name, value.trim()))
}

/// Returns true for an argument that the macro processor can turn into several arguments, which is a macro variable
/// reference or a macro call that is not written after `name=`.
fn expands(argument: &str) -> bool {
    if keyword(argument).is_some() || !starts_with_trigger(argument) {
        return false;
    }
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    if argument.starts_with('&') {
        return argument.chars().all(|c| word(c) || c == '&' || c == '.');
    }
    argument.strip_prefix('%').is_some_and(|rest| {
        let after = rest.trim_start_matches(word);
        let after_name = after.len() < rest.len();
        after_name
            && (after.trim().is_empty() || after.trim_start().starts_with('(') && after.trim_end().ends_with(')'))
    })
}

/// A call of a catalogue macro in a document.
pub struct Call<'a> {
    /// The name as written, with its `%`.
    pub display: &'a str,
    pub range: Range,
    /// The byte after the name.
    pub name_end: usize,
    /// The lower-case name, the written name and the range of each keyword argument.
    pub keywords: &'a [(String, String, Range)],
}

/// Appends SAS027 and SAS033 of a call of a catalogue macro that no file of the workspace defines.
pub fn check_call(text: &str, call: &Call, entry: &CatalogMacro, found: &mut Vec<Finding>) {
    for (name, display, range) in call.keywords {
        if entry.parameter(name).is_none() {
            let parameters: Vec<&str> = entry.parameters.iter().map(|parameter| parameter.name.as_str()).collect();
            found.push(Finding::new(
                "SAS027",
                *range,
                format!("{} has no parameter {display}", call.display),
                format!("Use one of the parameters of the macro: {}.", parameters.join(", ")),
            ));
        }
    }
    let written = arguments(text, call.name_end);
    let written: Vec<&str> = split_arguments(&written).into_iter().map(str::trim).collect();
    if written.iter().any(|argument| expands(argument)) {
        return;
    }
    for (place, parameter) in entry.parameters.iter().enumerate().filter(|(_, parameter)| parameter.required) {
        let named = written.iter().any(|argument| {
            keyword(argument)
                .is_some_and(|(name, value)| name.eq_ignore_ascii_case(&parameter.name) && !value.is_empty())
        });
        let placed = parameter.positional
            && written.get(place).is_some_and(|argument| !argument.is_empty() && keyword(argument).is_none());
        if !named && !placed {
            found.push(Finding::new(
                "SAS033",
                call.range,
                format!("{} needs a value for {}", call.display, parameter.name),
                "Give the parameter a value. The tool macro_lookup describes the parameters.",
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_files_that_are_not_catalogues() {
        assert!(read(b"{").unwrap_err().contains("not JSON"));
        assert!(read(br#"{"schema": 2, "macros": []}"#).unwrap_err().contains("schema"));
        assert!(read(br#"{"schema": 1, "macros": 3}"#).unwrap_err().contains("not a macro catalogue"));
        assert!(read(br#"{"schema": 1, "macros": [{}]}"#).unwrap_err().contains("without a name"));
        assert!(read(b"\xef\xbb\xbf{\"schema\": 1, \"macros\": []}").unwrap().macros.is_empty());
    }

    #[test]
    fn reads_the_arguments_of_a_call_without_comments() {
        let text = "%m (a, /* ) é */ b=\"x)\", c=%f(1, 2)) d";
        assert_eq!(arguments(text, 2), "a,   b=\"x)\", c=%f(1, 2)");
        assert_eq!(arguments("%m;", 2), "");
        assert_eq!(arguments("%m(a /* open", 2), "a  ");
        assert_eq!(arguments("%m /* c */ (a)", 2), "a");
        assert_eq!(arguments("%m/* ( */\n/**/(a=1)", 2), "a=1");
        assert_eq!(arguments("%m /* open (a)", 2), "");
    }

    #[test]
    fn knows_arguments_that_can_expand() {
        for expandable in ["&a", "&a.", "&&a&i", "%m", "%m(x=1)", "%m (x)"] {
            assert!(expands(expandable), "{expandable}");
        }
        for fixed in ["a=&x", "&a x", "%m(x) y", "% ", "&", "&1", "%1", "x", ""] {
            assert!(!expands(fixed), "{fixed}");
        }
    }

    #[test]
    fn reads_the_arguments_past_the_characters_that_macro_quoting_escapes() {
        for inside in ["a=%str(Subject%'s), b=1", "a=%str(x%)y), b=1", "a=%str(x%(y), b=1", "a=%str(4%%), b=1"] {
            assert_eq!(arguments(&format!("%m({inside}) c"), 2), inside);
        }
        assert_eq!(arguments("%m(a='50%') c", 2), "a='50%'");
    }

    #[test]
    fn finds_a_required_parameter_after_an_escaped_quotation_mark() {
        let catalog = read(
            br#"{"schema": 1, "macros": [{"name": "mxTest",
                "parameters": [{"name": "label"}, {"name": "dataIn", "required": true}]}]}"#,
        )
        .unwrap();
        let rules = |text: &str| {
            let call = Call { display: "%mxTest", range: Range::default(), name_end: 7, keywords: &[] };
            let mut found = Vec::new();
            check_call(text, &call, &catalog.macros[0], &mut found);
            found.len()
        };
        assert_eq!(rules("%mxTest(label=%str(Subject%'s Value), dataIn=work.a)"), 0);
        assert_eq!(rules("%mxTest(label=%str(Subject%'s Value))"), 1);
        assert_eq!(rules("%mxTest(label=n (%), dataIn=work.a)"), 0);
        assert_eq!(rules("%mxTest(label=%bquote(50%), dataIn=work.a)"), 0);
    }
}
