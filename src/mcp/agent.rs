//! The tools of the agent surface, which count lines and columns from 1 with columns in UTF-16 code units.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use lsp_server::Request;
use lsp_types::{
    DocumentSymbol, Hover, HoverContents, Location, Range, SymbolInformation, TextEdit, Url, WorkspaceEdit,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::arguments::Arguments;
use super::session::Session;
use super::tools::AgentTool;
use crate::analysis::SymbolKind;
use crate::diagnostics::{self, Finding};
use crate::document::Document;
use crate::language::Dialect;
use crate::roots::{self, Roots};
use crate::signature::{self, Syntax};
use crate::spec::{self, data};
use crate::study::{self, Catalogs, Specs, tools::ListedMacro, tools::ListedParameter};
use crate::text::{Encoding, LineIndex};
use crate::validate::{finding_json, limited, reported, summary};
use crate::workspace::{Stamp, parallel};

/// The name of the document of code that goes into no file. No file can have it.
const SNIPPET: &str = "<code>.sas";

fn text<'a>(arguments: &'a Arguments, name: &str) -> Option<&'a str> {
    arguments.get(name).and_then(Value::as_str)
}

fn number(arguments: &Arguments, name: &str) -> Option<u64> {
    arguments.get(name).and_then(Value::as_u64)
}

fn document(path: &Path, text: String) -> Result<Document, String> {
    let uri = Url::from_file_path(path).map_err(|()| format!("File not found: {}", path.display()))?;
    Ok(Document::new(uri, Dialect::from_path(path), 0, text, Encoding::Utf16))
}

/// Reads a file that the check of the roots, made here right before the read, lets through.
fn read(roots: &Roots, path: &Path, given: &str) -> Result<String, String> {
    let real = roots.real(path).ok_or_else(|| roots::outside(given))?;
    let bytes = fs::read(real).map_err(|_| format!("File not found: {}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Returns the result of validate_sas. The counts are of every finding, also of those that the limit leaves out.
fn result(findings: &[Finding]) -> Value {
    let counts = summary(findings);
    let mut result = json!({ "valid": counts["errors"] == 0, "summary": counts });
    add_findings(&mut result, findings);
    result
}

/// Adds `findings` to a result, and `truncated` when the limit leaves some out.
fn add_findings(result: &mut Value, findings: &[Finding]) {
    let (kept, truncated) = limited(findings);
    result["findings"] = kept.into_iter().map(finding_json).collect();
    if truncated {
        result["truncated"] = Value::from(true);
    }
}

/// A text that validate_sas checked, with what its result depends on.
pub(super) struct Validated {
    document: Document,
    /// The bytes of the `code` in the text, or nothing when the text is a file.
    snippet: Option<(usize, usize)>,
    include_info: bool,
    /// The places of each included file and whether it was missing.
    includes: Vec<(Vec<PathBuf>, bool)>,
    /// Whether the findings depend on other files of the workspace.
    asks: bool,
    /// The generation of the index of the result, which counts when `asks` is true.
    generation: u64,
    /// The `dataset` argument of the call.
    dataset: Option<String>,
    /// The state of the workbooks and catalogues of the result.
    study: Vec<(PathBuf, Option<Stamp>)>,
    result: Value,
}

impl Session {
    pub(super) fn agent_call(&mut self, tool: AgentTool, arguments: &Arguments) -> Result<Value, String> {
        match tool {
            AgentTool::Validate => self.validate(arguments),
            AgentTool::CheckSpec => self.check_spec(arguments),
            AgentTool::Diagnose => {
                let dataset = self.dataset(arguments)?;
                match text(arguments, "file") {
                    Some(file) => self.validate_file(file, false, dataset),
                    None => self.diagnose_workspace(dataset.as_deref()),
                }
            }
            AgentTool::SpecLookup => self.spec_lookup(arguments),
            AgentTool::Scaffold => self.scaffold_dataset(arguments),
            AgentTool::MacroLookup => self.macro_lookup(text(arguments, "name").unwrap_or_default()),
            AgentTool::FindSymbol => self.find_symbol(arguments),
            AgentTool::References => {
                let locations: Option<Vec<Location>> = self.at_position(
                    arguments,
                    "textDocument/references",
                    json!({ "context": { "includeDeclaration": true } }),
                )?;
                let locations = self.inside_roots(locations.unwrap_or_default(), |location| &location.uri);
                Ok(locations.iter().map(|location| self.location(location)).collect())
            }
            AgentTool::RenameEdits => self.rename_edits(arguments),
            AgentTool::Outline => {
                let path = self.resolve(text(arguments, "file").unwrap_or_default())?;
                let id = self.next_id();
                let state = self.state(Encoding::Utf16);
                state.documents.refresh(&mut state.server);
                let uri = state.documents.open(&mut state.server, &path)?;
                let params = json!({ "textDocument": { "uri": uri } });
                let symbols: Option<Vec<DocumentSymbol>> = respond(state.server.handle_request(Request::new(
                    id,
                    "textDocument/documentSymbol".into(),
                    params,
                )))?;
                Ok(symbols.unwrap_or_default().iter().map(outline_item).collect())
            }
            AgentTool::ExplainAt => {
                let hover: Option<Hover> = self.at_position(arguments, "textDocument/hover", json!({}))?;
                Ok(hover.map_or(Value::Null, |hover| {
                    let text = match hover.contents {
                        HoverContents::Markup(markup) => markup.value,
                        other => serde_json::to_string(&other).unwrap_or_default(),
                    };
                    let mut value = hover.range.map_or_else(|| json!({}), one_based);
                    value["text"] = Value::from(text);
                    value
                }))
            }
        }
    }

    /// Returns the JSON of `spec`. The program, the folder and each of its files have to be inside the roots.
    fn check_spec(&mut self, arguments: &Arguments) -> Result<Value, String> {
        let file = text(arguments, "file").unwrap_or_default();
        let folder = text(arguments, "spec_dir").unwrap_or_default();
        let path = self.resolve(file)?;
        let directory = self.resolve(folder)?;
        let content = read(&self.roots, &path, file)?;
        let roots = &self.roots;
        let files =
            |json: &Path| data::read_file(&roots.real(json).ok_or_else(|| roots::outside(&json.to_string_lossy()))?);
        let report = spec::report(&content, &directory, &files).map_err(|lines| lines.join("\n"))?;
        Ok(report.json(&self.relative(&path), &self.relative(&directory)))
    }

    /// Sends a request about the position of the arguments to the server of UTF-16 positions.
    fn at_position<T: DeserializeOwned>(
        &mut self,
        arguments: &Arguments,
        method: &str,
        extra: Value,
    ) -> Result<T, String> {
        let file = text(arguments, "file").unwrap_or_default();
        let path = self.resolve(file)?;
        let line = number(arguments, "line").unwrap_or(1) - 1;
        let column = number(arguments, "column").unwrap_or(1) - 1;
        let id = self.next_id();
        let state = self.state(Encoding::Utf16);
        state.documents.refresh(&mut state.server);
        let uri = state.documents.open(&mut state.server, &path)?;
        if let Some(document) = state.server.workspace().open.get(&uri)
            && line >= document.lines.line_count() as u64
        {
            let count = document.lines.line_count();
            return Err(format!("Position outside the document: `line` is {} and {file} has {count} lines.", line + 1));
        }
        let mut params = extra;
        params["textDocument"] = json!({ "uri": uri });
        params["position"] = json!({
            "line": line.min(u64::from(u32::MAX)),
            "character": column.min(u64::from(u32::MAX)),
        });
        respond(state.server.handle_request(Request::new(id, method.to_string(), params)))
    }

    /// Returns the path of a `file:` URI, relative to the first root when it is inside it.
    fn shown(&self, uri: &Url) -> String {
        let Ok(path) = uri.to_file_path() else { return uri.to_string() };
        self.relative(&path)
    }

    fn relative(&self, path: &Path) -> String {
        let relative = self.roots.directories().first().and_then(|root| path.strip_prefix(root).ok());
        relative.unwrap_or(path).to_string_lossy().replace('\\', "/")
    }

    /// Returns a path relative to the root that contains it when that relative path leads back to it, which it does not
    /// when an earlier root holds a file of the same relative path. Otherwise the path is absolute.
    fn below_its_root(&self, path: &Path) -> String {
        let relative = self.roots.directories().iter().find_map(|root| path.strip_prefix(root).ok());
        let relative =
            relative.filter(|relative| self.locate(&relative.to_string_lossy()).is_ok_and(|back| back == path));
        relative.unwrap_or(path).to_string_lossy().replace('\\', "/")
    }

    fn location(&self, location: &Location) -> Value {
        let mut value = one_based(location.range);
        value["file"] = Value::from(self.shown(&location.uri));
        value
    }

    fn find_symbol(&mut self, arguments: &Arguments) -> Result<Value, String> {
        let position = ["file", "line", "column"].map(|name| arguments.contains_key(name));
        match (text(arguments, "query"), position) {
            (Some(query), [false, false, false]) => {
                let query = query.to_string();
                let id = self.next_id();
                let state = self.state(Encoding::Utf16);
                state.documents.refresh(&mut state.server);
                let request = Request::new(id, "workspace/symbol".into(), json!({ "query": query }));
                let symbols: Option<Vec<SymbolInformation>> = respond(state.server.handle_request(request))?;
                Ok(self
                    .inside_roots(symbols.unwrap_or_default(), |symbol| &symbol.location.uri)
                    .iter()
                    .map(|symbol| {
                        let mut value = self.location(&symbol.location);
                        value["name"] = Value::from(symbol.name.clone());
                        value["kind"] = Value::from(format!("{:?}", symbol.kind));
                        value
                    })
                    .collect())
            }
            (None, [true, true, true]) => {
                let found: Value = self.at_position(arguments, "textDocument/definition", json!({}))?;
                let locations: Vec<Location> = match found {
                    Value::Null => Vec::new(),
                    Value::Array(_) => serde_json::from_value(found).map_err(|error| error.to_string())?,
                    _ => vec![serde_json::from_value(found).map_err(|error| error.to_string())?],
                };
                let locations = self.inside_roots(locations, |location| &location.uri);
                Ok(locations.iter().map(|location| self.location(location)).collect())
            }
            _ => Err("Invalid arguments: give either `query`, or `file`, `line` and `column`.".to_string()),
        }
    }

    /// Keeps the items of the files whose real path is inside a root.
    fn inside_roots<T>(&self, items: Vec<T>, uri: impl Fn(&T) -> &Url) -> Vec<T> {
        let mut known: HashMap<Url, bool> = HashMap::new();
        items
            .into_iter()
            .filter(|item| {
                let inside = || uri(item).to_file_path().is_ok_and(|path| self.roots.contains(&path));
                *known.entry(uri(item).clone()).or_insert_with(inside)
            })
            .collect()
    }

    fn rename_edits(&mut self, arguments: &Arguments) -> Result<Value, String> {
        let new_name = text(arguments, "new_name").unwrap_or_default();
        let edit: Option<WorkspaceEdit> =
            self.at_position(arguments, "textDocument/rename", json!({ "newName": new_name }))?;
        let changes: Vec<(Url, Vec<TextEdit>)> =
            edit.and_then(|edit| edit.changes).unwrap_or_default().into_iter().collect();
        let count = changes.len();
        let changes = self.inside_roots(changes, |(uri, _)| uri);
        if changes.len() < count {
            return Err("Cannot rename: the symbol is also defined or used in files outside the workspace roots, \
                        which the edits would leave unchanged."
                .to_string());
        }
        let mut files: Vec<(String, Vec<TextEdit>)> =
            changes.into_iter().map(|(uri, edits)| (self.shown(&uri), edits)).collect();
        files.sort_by(|left, right| left.0.cmp(&right.0));
        Ok(files
            .into_iter()
            .map(|(file, edits)| {
                let edits: Vec<Value> = edits
                    .into_iter()
                    .map(|edit| {
                        let mut value = one_based(edit.range);
                        value["new_text"] = Value::from(edit.new_text);
                        value
                    })
                    .collect();
                json!({ "file": file, "edits": edits })
            })
            .collect())
    }

    fn validate(&mut self, arguments: &Arguments) -> Result<Value, String> {
        let include_info = arguments.get("include_info").and_then(Value::as_bool).unwrap_or(false);
        let context = text(arguments, "context_file");
        let at_line = number(arguments, "at_line");
        if at_line.is_some() && context.is_none() {
            return Err("Invalid arguments: `at_line` needs `context_file`.".to_string());
        }
        let dataset = self.dataset(arguments)?;
        match (text(arguments, "file"), text(arguments, "code")) {
            (Some(file), None) if context.is_none() => self.validate_file(file, include_info, dataset),
            (None, Some(code)) => self.validate_code(code, context, at_line, include_info, dataset),
            _ => {
                Err("Invalid arguments: give either `file` or `code`, and `context_file` only with `code`.".to_string())
            }
        }
    }

    /// Returns the `dataset` argument of validate_sas and diagnose. It is an error when the usable workbooks of the
    /// settings do not have the dataset.
    fn dataset(&self, arguments: &Arguments) -> Result<Option<String>, String> {
        let Some(dataset) = text(arguments, "dataset") else { return Ok(None) };
        let specs = Specs::of_settings(self.settings(), &self.roots);
        study::tools::known_dataset(&specs, dataset)?;
        Ok(Some(dataset.to_string()))
    }

    /// Returns the workbooks of the `spec` argument, or else those of the settings, and what cannot be read of them
    /// and of the macro catalogues.
    fn specs(&self, arguments: &Arguments) -> Result<(Specs, Vec<String>), String> {
        const NO_WORKBOOK: &str = "No specification workbook: set specWorkbooks or pass spec.";
        let given: Vec<&str> = match arguments.get("spec") {
            // An empty array names no workbook, so the settings are not used.
            Some(Value::Array(paths)) if paths.is_empty() => return Err(NO_WORKBOOK.to_string()),
            Some(Value::String(path)) => vec![path],
            Some(Value::Array(paths)) => paths.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        let specs = if !given.is_empty() {
            let paths = given.into_iter().map(|path| Ok((self.resolve(path)?, path.to_string())));
            Specs::of_paths(&paths.collect::<Result<Vec<_>, String>>()?)
        } else if !self.settings().spec_workbooks.is_empty() {
            Specs::of_settings(self.settings(), &self.roots)
        } else {
            return Err(NO_WORKBOOK.to_string());
        };
        let mut not_checked = specs.not_checked.clone();
        not_checked.extend(Catalogs::of_settings(self.settings(), &self.roots).not_checked);
        Ok((specs, not_checked))
    }

    fn spec_lookup(&mut self, arguments: &Arguments) -> Result<Value, String> {
        let (specs, not_checked) = self.specs(arguments)?;
        let variables: Option<Vec<String>> = arguments
            .get("variables")
            .and_then(Value::as_array)
            .map(|names| names.iter().filter_map(Value::as_str).map(str::to_string).collect());
        study::tools::lookup(&specs, text(arguments, "dataset"), variables.as_deref(), not_checked)
    }

    fn scaffold_dataset(&mut self, arguments: &Arguments) -> Result<Value, String> {
        let (specs, _) = self.specs(arguments)?;
        let dataset = text(arguments, "dataset").unwrap_or_default();
        study::tools::scaffold(&specs, dataset, text(arguments, "output"))
    }

    /// Returns a macro of the workspace or the autocall folders, or else of the catalogues.
    fn macro_lookup(&mut self, name: &str) -> Result<Value, String> {
        let name = name.trim_start_matches('%');
        self.refresh_validator();
        let catalogs = Catalogs::of_settings(self.settings(), &self.roots);
        let lower = name.to_ascii_lowercase();
        let workspace = self.validator().server.workspace();
        let definitions = workspace
            .files()
            .flat_map(|(uri, file)| file.named(SymbolKind::Macro, &lower).map(move |found| (uri, found)))
            .filter(|(_, occurrence)| occurrence.definition);
        // The first file by its URI answers, so that the result does not depend on the order of the index.
        let first = definitions.min_by(|a, b| (a.0, a.1.range.start).cmp(&(b.0, b.1.range.start)));
        if let Some((uri, occurrence)) = first.map(|(uri, occurrence)| (uri.clone(), occurrence.clone())) {
            let path = uri.to_file_path().ok().filter(|path| self.roots.contains(path));
            let listed = ListedMacro {
                name: occurrence.display.trim_start_matches('%').to_string(),
                source: "workspace",
                file: path.as_deref().map(|path| self.below_its_root(path)),
                line: path.is_some().then(|| occurrence.range.start.line + 1),
                description: occurrence.documentation,
                parameters: declared_parameters(occurrence.detail.as_deref().unwrap_or_default()),
            };
            return Ok(listed.json());
        }
        if let Some(entry) = catalogs.find(name) {
            return Ok(ListedMacro::of_catalog(entry).json());
        }
        let defined = self.validator().server.workspace().files().flat_map(|(_, file)| {
            file.occurrences
                .iter()
                .filter(|occurrence| occurrence.kind == SymbolKind::Macro && occurrence.definition)
                .map(|occurrence| occurrence.display.trim_start_matches('%'))
        });
        let known = catalogs.macros().map(|entry| entry.name.as_str()).chain(defined);
        Err(study::tools::unknown_macro(name, known))
    }

    /// Returns the result of a file.
    fn validate_file(&mut self, file: &str, include_info: bool, dataset: Option<String>) -> Result<Value, String> {
        let located = self.locate(file)?;
        // The index spells a file as its listing does, and so has to the document, which replaces the indexed file.
        let path: PathBuf = std::path::absolute(&located).unwrap_or(located);
        let content = read(&self.roots, &path, file)?;
        self.checked(path, content, None, include_info, dataset)
    }

    /// Returns the result of a file, or of the `code` at the bytes `snippet` of a text. The result of an earlier call
    /// is returned when nothing that it depends on has changed: the text, the files that `%INCLUDE` statements look
    /// for and, for a result that depends on other files, the index.
    fn checked(
        &mut self,
        path: PathBuf,
        content: String,
        snippet: Option<(usize, usize)>,
        include_info: bool,
        dataset: Option<String>,
    ) -> Result<Value, String> {
        let key = (path, snippet.is_some());
        let mut cached = self.validated.remove(&key).filter(|cached| cached.document.text == content);
        let mut refreshed = false;
        let study = study::revision(self.settings(), &self.roots);
        let roots = &self.roots;
        if let Some(entry) = cached.take_if(|entry| {
            entry.include_info == include_info
                && entry.snippet == snippet
                && entry.dataset == dataset
                && entry.study == study
                && entry.includes.iter().all(|(places, missing)| diagnostics::missing(roots, places) == *missing)
        }) {
            refreshed = entry.asks;
            if !entry.asks || entry.generation == self.refresh_validator() {
                let result = entry.result.clone();
                self.validated.insert(key, entry);
                return Ok(result);
            }
            cached = Some(entry);
        }
        // What a text asks does not change with other files.
        let known = cached.as_ref().filter(|entry| entry.include_info == include_info).map(|entry| entry.asks);
        let mut document = match cached {
            Some(cached) => cached.document,
            None => document(&key.0, content)?,
        };
        let asks = known.unwrap_or_else(|| !diagnostics::questions(self.settings(), &document).is_empty());
        if asks && !refreshed {
            self.refresh_validator();
        }
        let state = self.validator();
        if let Ok(uri) = Url::from_file_path(state.documents.spelling(&key.0)) {
            document.uri = uri;
        }
        // Looked up before the findings, so that a file that appears in between is seen at the next call.
        let includes = diagnostics::includes(state.server.workspace(), &document);
        let mut findings = diagnostics::findings_of(state.server.workspace(), &document, dataset.as_deref());
        if let Some(snippet) = snippet {
            findings = inside(&document, snippet, findings);
        }
        let result = result(&reported(findings, include_info));
        let generation = state.documents.generation();
        let entry = Validated {
            document,
            snippet,
            include_info,
            includes,
            asks,
            generation,
            dataset,
            study,
            result: result.clone(),
        };
        self.validated.insert(key, entry);
        Ok(result)
    }

    /// Brings the index of the validator up to date with the disk and returns its generation.
    fn refresh_validator(&mut self) -> u64 {
        let state = self.validator();
        state.documents.refresh_index(&mut state.server);
        state.documents.generation()
    }

    fn validate_code(
        &mut self,
        code: &str,
        context: Option<&str>,
        at_line: Option<u64>,
        include_info: bool,
        dataset: Option<String>,
    ) -> Result<Value, String> {
        let (path, mut before) = match context {
            Some(file) => {
                let located = self.locate(file)?;
                let path = std::path::absolute(&located).unwrap_or(located);
                let content = read(&self.roots, &path, file)?;
                (path, content)
            }
            None => {
                let root = self.roots.directories().first().cloned().unwrap_or_default();
                (root.join(SNIPPET), String::new())
            }
        };
        let mut after = String::new();
        if let Some(at_line) = at_line {
            let lines = before.lines().count() as u64;
            if at_line > lines + 1 {
                return Err(format!(
                    "Position outside the document: `at_line` is {at_line} and there are {lines} lines."
                ));
            }
            let index = LineIndex::new(&before, Encoding::Utf16);
            after = before.split_off(index.line_start(at_line as usize - 1, &before));
        }
        if !before.is_empty() && !before.ends_with('\n') {
            before.push('\n');
        }
        let snippet = (before.len(), before.len() + code.len());
        let newline = if code.ends_with('\n') || after.is_empty() { "" } else { "\n" };
        self.checked(path, format!("{before}{code}{newline}{after}"), Some(snippet), include_info, dataset)
    }

    fn diagnose_workspace(&mut self, dataset: Option<&str>) -> Result<Value, String> {
        self.refresh_validator();
        let state = self.validator();
        let mut paths: Vec<PathBuf> = state.documents.indexed_files().cloned().collect();
        paths.sort();
        let workspace = state.server.workspace();
        let found = parallel(&paths, |path| {
            // Only a file whose real path is inside a root is a file of the workspace, however it is spelled.
            let content = read(&workspace.roots, path, "").ok()?;
            let document = document(path, content).ok()?;
            Some(reported(diagnostics::findings_of(workspace, &document, dataset), false))
        });
        let files: Vec<Value> = paths
            .iter()
            .zip(found)
            .filter_map(|(path, found)| {
                let found = found.filter(|found| !found.is_empty())?;
                let counts = summary(&found);
                let mut entry = json!({
                    "file": self.below_its_root(path),
                    "errors": counts["errors"],
                    "warnings": counts["warnings"],
                });
                add_findings(&mut entry, &found);
                Some(entry)
            })
            .collect();
        Ok(json!({ "files": files }))
    }
}

/// Returns the findings that are inside the bytes `start..end` of a document, with lines counted from the line of
/// `start`.
fn inside(document: &Document, (start, end): (usize, usize), findings: Vec<Finding>) -> Vec<Finding> {
    let first_line = document.range(start..start).start.line;
    let mut found = Vec::new();
    for mut finding in findings {
        let mut from = document.offset(finding.range.start);
        let to = document.offset(finding.range.end);
        // A missing token at the end of the code can be placed after the white space that follows it.
        if from == to && from >= end {
            from = document.text[..from].trim_end().len();
            if from > start && from <= end {
                finding.range = document.range(from..from);
            } else {
                continue;
            }
        } else if from < start || from >= end {
            continue;
        } else if to > end {
            finding.range = document.range(from..end);
        }
        finding.range.start.line -= first_line;
        finding.range.end.line -= first_line;
        found.push(finding);
    }
    found
}

/// Returns the parameters of a `%MACRO` statement, which the detail of a definition holds as `%name(a,b=1)`.
fn declared_parameters(detail: &str) -> Vec<ListedParameter> {
    let Some((_, list)) = detail.split_once('(') else { return Vec::new() };
    signature::parameter_list(list, Syntax::Macro)
        .into_iter()
        .map(|parameter| {
            let (name, default) = match parameter.split_once('=') {
                Some((name, default)) => (name.trim().to_string(), Some(default.trim().to_string())),
                None => (parameter, None),
            };
            let positional = default.is_none();
            ListedParameter { name, required: false, positional, default, values: None, description: None }
        })
        .collect()
}

fn respond<T: DeserializeOwned>(response: lsp_server::Response) -> Result<T, String> {
    match response.error {
        Some(error) => Err(error.message),
        None => serde_json::from_value(response.result.unwrap_or(Value::Null)).map_err(|error| error.to_string()),
    }
}

/// Returns the 1-based lines and columns of a range of UTF-16 positions.
fn one_based(range: Range) -> Value {
    json!({
        "line": range.start.line + 1,
        "column": range.start.character + 1,
        "end_line": range.end.line + 1,
        "end_column": range.end.character + 1,
    })
}

fn outline_item(symbol: &DocumentSymbol) -> Value {
    let mut value = one_based(symbol.range);
    value["name"] = Value::from(symbol.name.clone());
    value["kind"] = Value::from(format!("{:?}", symbol.kind));
    let children: Vec<Value> = symbol.children.iter().flatten().map(outline_item).collect();
    value["children"] = Value::from(children);
    value
}
