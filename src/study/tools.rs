//! The results of `spec_lookup`, `scaffold_dataset` and `macro_lookup` of section 6 of `docs/study/SPEC.md`.

use std::collections::HashSet;

use serde_json::{Map, Value, json};

use super::Specs;
use super::catalog::CatalogMacro;
use super::program::identifier;
use super::workbook::{Dataset, SasType, Variable, written_format};

/// The longest line of a scaffold.
const LINE_LIMIT: usize = 100;

/// The indentation of the lines that continue the KEEP statement.
const CONTINUED: &str = "        ";

/// The further indentation of a line that continues the attributes of a variable.
const CONTINUED_MORE: &str = "    ";

/// The largest number of names that an unknown macro name lists.
const SUGGESTIONS: usize = 10;

fn unknown_dataset(specs: &Specs, name: &str) -> String {
    let names: Vec<&str> = specs.datasets().iter().map(|dataset| dataset.name.as_str()).collect();
    format!("Unknown dataset: {}. Datasets: {}", name.to_uppercase(), names.join(", "))
}

/// Returns an error when the usable workbooks do not have a dataset of this name.
pub fn known_dataset(specs: &Specs, name: &str) -> Result<(), String> {
    match specs.dataset(name) {
        None if !specs.books.is_empty() => Err(unknown_dataset(specs, name)),
        _ => Ok(()),
    }
}

fn sas_type(variable: &Variable) -> Option<&'static str> {
    variable.sas_type.map(|sas_type| match sas_type {
        SasType::Num => "num",
        SasType::Char => "char",
    })
}

fn variable(variable: &Variable) -> Value {
    let codelists: Vec<&str> = variable.codelists.iter().map(|list| list.name.as_str()).collect();
    json!({
        "name": variable.name,
        "label": variable.label,
        "type": sas_type(variable),
        "length": variable.length,
        "format": variable.format,
        "codelist": (!codelists.is_empty()).then(|| codelists.join(", ")),
        "derivation": variable.derivation,
        "mapping": variable.mapping,
        "parameters": variable.parameters,
    })
}

fn datasets(specs: &Specs) -> Vec<Value> {
    specs
        .datasets()
        .into_iter()
        .map(|dataset| {
            json!({
                "name": dataset.name,
                "label": dataset.label,
                "structure": dataset.structure,
                "class": dataset.class,
                "variables": dataset.used().count(),
            })
        })
        .collect()
}

/// Returns the result of `spec_lookup`. `requested` limits the variables of the dataset to those names.
pub fn lookup(
    specs: &Specs,
    dataset: Option<&str>,
    requested: Option<&[String]>,
    not_checked: Vec<String>,
) -> Result<Value, String> {
    let Some(name) = dataset else {
        return Ok(json!({ "datasets": datasets(specs), "not_checked": not_checked }));
    };
    let (dataset, book) = specs.dataset(name).ok_or_else(|| unknown_dataset(specs, name))?;
    let (listed, variables): (Vec<&Variable>, Vec<Value>) = match requested {
        None => dataset.used().map(|found| (found, variable(found))).unzip(),
        Some(requested) => {
            let listed: Vec<&Variable> = requested.iter().filter_map(|name| dataset.variable(name)).collect();
            let variables = requested.iter().map(|name| match dataset.variable(name) {
                Some(found) => variable(found),
                None => json!({ "name": name.to_uppercase(), "missing": true }),
            });
            (listed, variables.collect())
        }
    };
    let mut keys: Vec<(f64, &str)> =
        dataset.used().filter_map(|variable| Some((variable.sort?, variable.name.as_str()))).collect();
    keys.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut codelists = Map::new();
    for list in listed.iter().flat_map(|variable| &variable.codelists) {
        let codes = list.codes.iter().map(|code| json!({ "code": code.code, "decode": code.decode })).collect();
        codelists.insert(list.name.clone(), codes);
    }
    let texts: Vec<String> = listed
        .iter()
        .flat_map(|variable| [&variable.derivation, &variable.mapping])
        .flatten()
        .map(|text| text.to_lowercase())
        .collect();
    let named = |value: &Option<String>| {
        value.as_ref().is_some_and(|value| {
            let value = value.trim().to_lowercase();
            texts.iter().any(|text| text.contains(&value))
        })
    };
    let methods: Vec<Value> = book
        .workbook
        .methods
        .iter()
        .filter(|method| named(&method.oid) || named(&method.name))
        .map(|method| json!({ "oid": method.oid, "name": method.name, "description": method.description }))
        .collect();
    Ok(json!({
        "dataset": dataset.name,
        "label": dataset.label,
        "structure": dataset.structure,
        "class": dataset.class,
        "keys": keys.into_iter().map(|(_, name)| name).collect::<Vec<_>>(),
        "variables": variables,
        "codelists": codelists,
        "methods": methods,
        "not_checked": not_checked,
    }))
}

/// Returns the ATTRIB lines of a variable. An attribute that does not fit in the line goes on in the next line. A label
/// that is longer than a line stays whole.
fn attribute(variable: &Variable) -> String {
    let mut line = format!("{CONTINUED}{}", variable.name);
    if let Some(length) = variable.length {
        match variable.sas_type {
            Some(SasType::Char) => line.push_str(&format!(" length=${length}")),
            Some(SasType::Num) if length <= 8 => line.push_str(&format!(" length={length}")),
            _ => {}
        }
    }
    let mut parts = Vec::new();
    if let Some(label) = &variable.label {
        parts.push(format!("label=\"{}\"", label.trim_end().replace('"', "\"\"")));
    }
    if let Some(format) = &variable.format {
        parts.push(format!("format={}", written_format(format)));
    }
    let mut text = String::new();
    for part in parts {
        if line.chars().count() + 1 + part.chars().count() > LINE_LIMIT {
            text.push_str(&line);
            text.push('\n');
            line = format!("{CONTINUED}{CONTINUED_MORE}{part}");
        } else {
            line.push(' ');
            line.push_str(&part);
        }
    }
    text.push_str(&line);
    text
}

/// Returns a KEEP statement whose lines are at most `LINE_LIMIT` characters.
fn keep_statement(dataset: &Dataset) -> String {
    let mut text = "    keep".to_string();
    let mut width = text.len();
    for variable in dataset.used() {
        // One more character holds the semicolon of the statement.
        if width + 1 + variable.name.len() + 1 > LINE_LIMIT {
            text.push('\n');
            text.push_str(CONTINUED);
            text.push_str(&variable.name);
            width = CONTINUED.len() + variable.name.len();
        } else {
            text.push(' ');
            text.push_str(&variable.name);
            width += 1 + variable.name.len();
        }
    }
    text.push(';');
    text
}

/// Returns the DATA step of `scaffold_dataset`.
pub fn scaffold(specs: &Specs, name: &str, output: Option<&str>) -> Result<Value, String> {
    let (dataset, _) = specs.dataset(name).ok_or_else(|| unknown_dataset(specs, name))?;
    let output = output.map_or_else(|| dataset.name.to_lowercase(), str::to_string);
    let parts: Vec<&str> = output.split('.').collect();
    if parts.len() > 2 || !parts.iter().all(|part| identifier(part)) {
        return Err(format!("Invalid arguments: `output` must be the name of a SAS data set, not {output}."));
    }
    let mut code = format!("data {output};\n");
    let attributes: Vec<String> = dataset.used().map(attribute).collect();
    if attributes.is_empty() {
        code.push_str("    /* derivations */\n");
    } else {
        code.push_str(&format!(
            "    attrib\n{}\n    ;\n    /* derivations */\n{}\n",
            attributes.join("\n"),
            keep_statement(dataset)
        ));
    }
    code.push_str("run;\n");
    Ok(json!({ "code": code }))
}

/// A parameter as `macro_lookup` lists it.
pub struct ListedParameter {
    pub name: String,
    pub required: bool,
    pub positional: bool,
    pub default: Option<String>,
    pub values: Option<Vec<String>>,
    pub description: Option<String>,
}

/// A macro as `macro_lookup` returns it.
pub struct ListedMacro {
    pub name: String,
    /// `catalog` or `workspace`.
    pub source: &'static str,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub description: Option<String>,
    pub parameters: Vec<ListedParameter>,
}

impl ListedMacro {
    pub fn of_catalog(entry: &CatalogMacro) -> ListedMacro {
        let parameters = entry.parameters.iter().map(|parameter| ListedParameter {
            name: parameter.name.clone(),
            required: parameter.required,
            positional: parameter.positional,
            default: parameter.default.clone(),
            values: parameter.values.clone(),
            description: parameter.description.clone(),
        });
        ListedMacro {
            name: entry.name.clone(),
            source: "catalog",
            file: None,
            line: None,
            description: entry.description.clone(),
            parameters: parameters.collect(),
        }
    }

    pub fn json(&self) -> Value {
        let parameters: Vec<Value> = self
            .parameters
            .iter()
            .map(|parameter| {
                json!({
                    "name": parameter.name,
                    "required": parameter.required,
                    "positional": parameter.positional,
                    "default": parameter.default,
                    "values": parameter.values,
                    "description": parameter.description,
                })
            })
            .collect();
        json!({
            "name": self.name,
            "source": self.source,
            "file": self.file,
            "line": self.line,
            "description": self.description,
            "parameters": parameters,
        })
    }
}

/// Returns the error of an unknown macro name, which lists known names that start with the same three letters.
pub fn unknown_macro<'a>(name: &str, known: impl Iterator<Item = &'a str>) -> String {
    let start = |name: &str| name.chars().take(3).collect::<String>().to_lowercase();
    let mut seen = HashSet::new();
    let mut close: Vec<&str> =
        known.filter(|known| start(known) == start(name) && seen.insert(known.to_lowercase())).collect();
    close.sort_by_key(|name| name.to_lowercase());
    close.truncate(SUGGESTIONS);
    if close.is_empty() {
        format!("Unknown macro: {name}.")
    } else {
        format!("Unknown macro: {name}. Known macros with the same start: {}", close.join(", "))
    }
}
