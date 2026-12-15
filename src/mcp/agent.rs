//! The tools of the agent surface, which count lines and columns from 1 with columns in UTF-16 code units.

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
use crate::diagnostics::{self, Finding};
use crate::document::Document;
use crate::language::Dialect;
use crate::text::{Encoding, LineIndex};
use crate::validate::{finding_json, reported, summary};
use crate::workspace::parallel;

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

fn read(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|_| format!("File not found: {}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn result(findings: &[Finding]) -> Value {
    let counts = summary(findings);
    let findings: Vec<Value> = findings.iter().map(finding_json).collect();
    json!({ "valid": counts["errors"] == 0, "summary": counts, "findings": findings })
}

/// A file that validate_sas read, with what its result depends on.
pub(super) struct Validated {
    document: Document,
    include_info: bool,
    /// Whether the findings depend on other files of the workspace.
    asks: bool,
    /// The generation of the index of the result, which counts when `asks` is true.
    generation: u64,
    result: Value,
}

impl Session {
    pub(super) fn agent_call(&mut self, tool: AgentTool, arguments: &Arguments) -> Result<Value, String> {
        match tool {
            AgentTool::Validate => self.validate(arguments),
            AgentTool::Diagnose => match text(arguments, "file") {
                Some(file) => self.validate_file(file, false),
                None => self.diagnose_workspace(),
            },
            AgentTool::FindSymbol => self.find_symbol(arguments),
            AgentTool::References => {
                let locations: Option<Vec<Location>> = self.at_position(
                    arguments,
                    "textDocument/references",
                    json!({ "context": { "includeDeclaration": true } }),
                )?;
                Ok(locations.unwrap_or_default().iter().map(|location| self.location(location)).collect())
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
                Ok(symbols
                    .unwrap_or_default()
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
                Ok(locations.iter().map(|location| self.location(location)).collect())
            }
            _ => Err("Invalid arguments: give either `query`, or `file`, `line` and `column`.".to_string()),
        }
    }

    fn rename_edits(&mut self, arguments: &Arguments) -> Result<Value, String> {
        let new_name = text(arguments, "new_name").unwrap_or_default();
        let edit: Option<WorkspaceEdit> =
            self.at_position(arguments, "textDocument/rename", json!({ "newName": new_name }))?;
        let mut files: Vec<(String, Vec<TextEdit>)> = edit
            .and_then(|edit| edit.changes)
            .unwrap_or_default()
            .into_iter()
            .map(|(uri, edits)| (self.shown(&uri), edits))
            .collect();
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
        match (text(arguments, "file"), text(arguments, "code")) {
            (Some(file), None) if context.is_none() => self.validate_file(file, include_info),
            (None, Some(code)) => self.validate_code(code, context, at_line, include_info),
            _ => {
                Err("Invalid arguments: give either `file` or `code`, and `context_file` only with `code`.".to_string())
            }
        }
    }

    /// Indexes the workspace when a document needs other files to be checked, and returns its findings.
    fn findings(&mut self, document: &Document, include_info: bool) -> Vec<Finding> {
        let questions = diagnostics::questions(self.settings(), document, include_info);
        if !questions.is_empty() {
            self.refresh_validator();
        }
        diagnostics::findings(self.validator().server.workspace(), document)
    }

    /// Returns the result of a file. The result of an earlier call is returned when the file and, for a result that
    /// depends on other files, the index have not changed. A file with `%INCLUDE` is checked again at every call,
    /// because its findings depend on which files exist.
    fn validate_file(&mut self, file: &str, include_info: bool) -> Result<Value, String> {
        let resolved = self.resolve(file)?;
        // The index spells a file as its listing does, and so has to the document, which replaces the indexed file.
        let path: PathBuf = std::path::absolute(&resolved).unwrap_or(resolved);
        let content = read(&path)?;
        let mut cached = self.validated.remove(&path).filter(|cached| cached.document.text == content);
        let includes = content.as_bytes().windows(4).any(|window| window.eq_ignore_ascii_case(b"%inc"));
        let mut refreshed = false;
        if let Some(entry) = cached.take_if(|entry| entry.include_info == include_info && !includes) {
            refreshed = entry.asks;
            if !entry.asks || entry.generation == self.refresh_validator() {
                let result = entry.result.clone();
                self.validated.insert(path, entry);
                return Ok(result);
            }
            cached = Some(entry);
        }
        let mut document = match cached {
            Some(cached) => cached.document,
            None => document(&path, content)?,
        };
        let asks = !diagnostics::questions(self.settings(), &document, include_info).is_empty();
        if asks && !refreshed {
            self.refresh_validator();
        }
        let state = self.validator();
        let spelled = state.documents.spelling(&path);
        if let Ok(uri) = Url::from_file_path(spelled) {
            document.uri = uri;
        }
        let result = result(&reported(diagnostics::findings(state.server.workspace(), &document), include_info));
        let generation = state.documents.generation();
        self.validated.insert(path, Validated { document, include_info, asks, generation, result: result.clone() });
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
    ) -> Result<Value, String> {
        let (path, mut before) = match context {
            Some(file) => {
                let resolved = self.resolve(file)?;
                let path = std::path::absolute(&resolved).unwrap_or(resolved);
                let content = read(&path)?;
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
        let (start, end) = (before.len(), before.len() + code.len());
        let newline = if code.ends_with('\n') || after.is_empty() { "" } else { "\n" };
        let document = document(&path, format!("{before}{code}{newline}{after}"))?;
        let first_line = document.range(start..start).start.line;
        let mut found = Vec::new();
        for mut finding in self.findings(&document, include_info) {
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
        Ok(result(&reported(found, include_info)))
    }

    fn diagnose_workspace(&mut self) -> Result<Value, String> {
        self.refresh_validator();
        let state = self.validator();
        let autocall = state.server.autocall_directories();
        let roots = state.server.roots();
        let mut paths: Vec<PathBuf> = state
            .documents
            .indexed_files()
            // The files of the autocall folders outside the roots are read for their macros only.
            .filter(|path| {
                roots.iter().any(|root| path.starts_with(root))
                    || !autocall.iter().any(|directory| path.starts_with(directory))
            })
            .cloned()
            .collect();
        paths.sort();
        let workspace = state.server.workspace();
        let found = parallel(&paths, |path| {
            let document = document(path, read(path).ok()?).ok()?;
            Some(reported(diagnostics::findings(workspace, &document), false))
        });
        let files: Vec<Value> = paths
            .iter()
            .zip(found)
            .filter_map(|(path, found)| {
                let found = found.filter(|found| !found.is_empty())?;
                let counts = summary(&found);
                let findings: Vec<Value> = found.iter().map(finding_json).collect();
                Some(json!({
                    "file": self.relative(path),
                    "errors": counts["errors"],
                    "warnings": counts["warnings"],
                    "findings": findings,
                }))
            })
            .collect();
        Ok(json!({ "files": files }))
    }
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
