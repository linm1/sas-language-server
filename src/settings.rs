//! The settings that a client sends in the initialization options and in workspace/didChangeConfiguration.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::logging;

/// The environment variable that holds the settings in the format of the LSP initialization options.
const SETTINGS_VARIABLE: &str = "SAS_LANGUAGE_SERVER_SETTINGS";

/// The settings of the server.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// The directories whose `.sas` files define autocall macros. A relative directory is resolved against the first
    /// workspace folder.
    pub autocall: Vec<String>,
    /// The names of macro variables that are defined outside the workspace, such as in an autoexec file.
    pub macro_variables: Vec<String>,
    /// The names of procedures that SAS has beyond the list of the server, such as those of other products.
    pub procedures: Vec<String>,
    /// The names of options that SAS034 accepts on the PROC statement of a procedure, by the name of the procedure.
    pub procedure_options: HashMap<String, Vec<String>>,
    /// The specification workbooks of a study. A relative path is resolved against the first workspace folder.
    pub spec_workbooks: Vec<SpecWorkbook>,
    /// The catalogues of macros whose source is not in the workspace. A relative path is resolved against the first
    /// workspace folder.
    pub macro_catalogs: Vec<String>,
    pub diagnostics: DiagnosticSettings,
}

/// A specification workbook, given as a path or as a path with the librefs that hold its datasets.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum SpecWorkbook {
    Path(String),
    Limited {
        path: String,
        #[serde(default)]
        librefs: Vec<String>,
    },
}

impl SpecWorkbook {
    pub fn path(&self) -> &str {
        match self {
            SpecWorkbook::Path(path) | SpecWorkbook::Limited { path, .. } => path,
        }
    }

    /// Returns the librefs that limit the reads of the datasets of the workbook. An empty list sets no limit.
    pub fn librefs(&self) -> &[String] {
        match self {
            SpecWorkbook::Path(_) => &[],
            SpecWorkbook::Limited { librefs, .. } => librefs,
        }
    }
}

/// The checks that can be turned off.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct DiagnosticSettings {
    /// Warns about macro variable references without a definition in the workspace.
    pub undefined_macro_variables: bool,
    /// Marks %LOCAL macro variables that the macro does not use.
    pub unused_local_macro_variables: bool,
    /// Warns about names on a PROC statement that are no options of the procedure.
    pub procedure_options: bool,
    /// Checks programs against the specification workbooks.
    pub spec: bool,
}

impl Default for DiagnosticSettings {
    fn default() -> DiagnosticSettings {
        DiagnosticSettings {
            undefined_macro_variables: true,
            unused_local_macro_variables: true,
            procedure_options: true,
            spec: true,
        }
    }
}

impl Settings {
    /// Reads the settings from the environment of the MCP mode and of the `check` command. An unset or empty variable
    /// gives the default settings, and a value that is not a JSON object or does not decode gives the default settings
    /// and a warning.
    pub fn from_environment() -> Settings {
        Settings::try_from_environment().unwrap_or_else(|error| {
            logging::warn(format_args!("{SETTINGS_VARIABLE} is ignored because it does not decode: {error}"));
            Settings::default()
        })
    }

    /// As `from_environment`, with the error of a value that does not decode in place of the warning.
    pub fn try_from_environment() -> Result<Settings, String> {
        let Some(text) = std::env::var_os(SETTINGS_VARIABLE) else { return Ok(Settings::default()) };
        let text = text.to_string_lossy();
        if text.trim().is_empty() {
            return Ok(Settings::default());
        }
        serde_json::from_str::<Value>(&text).map_err(|error| error.to_string()).and_then(|value| {
            if value.is_object() {
                Settings::decode(&value).map_err(|error| error.to_string())
            } else {
                Err("the value is not a JSON object".to_string())
            }
        })
    }

    /// Reads the settings from a JSON value. The value is either the settings object itself or an object with the
    /// settings under the key `sasLanguageServer` or `sas`. A value that does not decode gives the default settings.
    pub fn from_value(value: Option<&Value>) -> Settings {
        value.and_then(|value| Settings::decode(value).ok()).unwrap_or_default()
    }

    /// Decodes the settings from a JSON value in the forms that `from_value` accepts and returns the error of a
    /// value that does not decode.
    pub fn decode(value: &Value) -> Result<Settings, serde_json::Error> {
        let inner = value.get("sasLanguageServer").or_else(|| value.get("sas")).unwrap_or(value);
        serde_json::from_value(inner.clone())
    }

    /// Returns the autocall directories as absolute paths.
    pub fn autocall_directories(&self, roots: &[PathBuf]) -> Vec<PathBuf> {
        self.autocall
            .iter()
            .map(|directory| {
                let path = Path::new(directory);
                match roots.first() {
                    Some(root) if path.is_relative() => root.join(path),
                    _ => path.to_path_buf(),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::Settings;
    use serde_json::json;

    #[test]
    fn reads_study_settings_in_both_workbook_forms() {
        let settings = Settings::from_value(Some(&json!({
            "specWorkbooks": ["a.xlsx", { "path": "b.xlsx", "librefs": ["adam"] }, { "path": "c.xlsx" }],
            "macroCatalogs": ["m.json"],
            "diagnostics": { "spec": false }
        })));
        let books: Vec<_> = settings.spec_workbooks.iter().map(|book| (book.path(), book.librefs().len())).collect();
        assert_eq!(books, [("a.xlsx", 0), ("b.xlsx", 1), ("c.xlsx", 0)]);
        assert_eq!(settings.macro_catalogs, ["m.json"]);
        assert!(!settings.diagnostics.spec);
        assert!(Settings::default().diagnostics.spec);
    }

    #[test]
    fn reads_nested_and_partial_settings() {
        let settings = Settings::from_value(Some(&json!({ "sasLanguageServer": { "autocall": ["macros"] } })));
        assert_eq!(settings.autocall, ["macros"]);
        assert!(settings.diagnostics.undefined_macro_variables);
        let settings = Settings::from_value(Some(
            &json!({ "diagnostics": { "undefinedMacroVariables": false }, "macroVariables": ["env"] }),
        ));
        assert!(!settings.diagnostics.undefined_macro_variables);
        assert!(settings.diagnostics.unused_local_macro_variables);
        assert_eq!(settings.macro_variables, ["env"]);
        assert_eq!(Settings::from_value(Some(&json!(3))), Settings::default());
    }
}
