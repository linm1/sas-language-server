//! Runs tool calls on one language server state per position encoding.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use lsp_server::{Request, RequestId};
use lsp_types::Url;
use serde_json::Value;

use super::agent::Validated;
use super::arguments::{self, Arguments, ENCODINGS};
use super::documents::Documents;
use super::tools::Tool;
use crate::diagnostics;
use crate::roots::{self, Roots};
use crate::server::Server;
use crate::settings::Settings;
use crate::text::Encoding;

/// The arguments that name a line of the document of the call.
const LINE_ARGUMENTS: [&str; 3] = ["line", "start_line", "end_line"];

/// A language server state and the stamps of the files that it has read.
pub(super) struct State {
    pub(super) server: Server,
    pub(super) documents: Documents,
}

/// The states of the MCP server, created at the first call in each encoding.
pub struct Session {
    pub(super) roots: Roots,
    settings: Settings,
    legacy_tools: bool,
    states: Vec<(Encoding, State)>,
    /// The state of validate_sas and diagnose, which holds the index of the workspace and no open documents.
    validator: Option<State>,
    /// The last checked text of each file and of each `code` with its result, by path and whether it was `code`.
    pub(super) validated: HashMap<(PathBuf, bool), Validated>,
    next_request: i32,
}

impl Session {
    /// Creates a session without states. `roots` is not empty and its first root is the base of relative files.
    pub fn new(roots: Vec<PathBuf>, settings: Settings, legacy_tools: bool) -> Session {
        let roots = Roots::new(&roots);
        let validated = HashMap::new();
        Session { roots, settings, legacy_tools, states: Vec::new(), validator: None, validated, next_request: 0 }
    }

    /// Returns true when `tools/list` lists the tools of the language server too.
    pub fn legacy_tools(&self) -> bool {
        self.legacy_tools
    }

    /// Returns the settings.
    pub(super) fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Returns the state of the validator and creates it when it does not exist.
    pub(super) fn validator(&mut self) -> &mut State {
        self.validator.get_or_insert_with(|| {
            let server = Server::for_agent(&self.roots, self.settings.clone(), Encoding::Utf16);
            State { server, documents: Documents::default() }
        })
    }

    /// Runs a tool and returns the value for `structuredContent.result`, or the text of a failed call.
    pub fn call(&mut self, tool: &Tool, arguments: &serde_json::Map<String, Value>) -> Result<Value, String> {
        let arguments = arguments::check(&tool.params(), arguments)?;
        if let Some(agent) = tool.agent() {
            return self.agent_call(agent, &arguments);
        }
        let encoding = match arguments.get("encoding").and_then(Value::as_str) {
            Some(name) if name == ENCODINGS[1] => Encoding::Utf8,
            _ => Encoding::Utf16,
        };
        let file = match arguments.get("file").and_then(Value::as_str) {
            Some(text) => Some(self.resolve(text)?),
            None => None,
        };
        let id = self.next_id();
        let roots = self.roots.clone();
        let state = self.state(encoding);
        state.documents.refresh(&mut state.server);
        if let Some(uri) = arguments.get("item").and_then(|item| item.get("uri")).and_then(Value::as_str) {
            state.documents.open_uri(&mut state.server, uri, &roots)?;
        }
        let Some(path) = file else { return state.request(tool, &arguments, "", id) };
        let uri = state.documents.open(&mut state.server, &path)?;
        state.check_lines(&uri, &path, &arguments)?;
        match tool.method {
            Some(_) => state.request(tool, &arguments, uri.as_str(), id),
            None => state.diagnostics(&uri),
        }
    }

    pub(super) fn next_id(&mut self) -> RequestId {
        self.next_request += 1;
        RequestId::from(self.next_request)
    }

    /// Returns the absolute path of a `file` argument, which has to be inside a root.
    pub(super) fn resolve(&self, file: &str) -> Result<PathBuf, String> {
        let path = self.locate(file)?;
        if !self.roots.contains(&path) {
            return Err(roots::outside(file));
        }
        Ok(path)
    }

    /// Returns the path that a `file` argument names, without a check of the roots. A relative path is joined to the
    /// first root under which it exists (else the first root), without resolving any component.
    pub(super) fn locate(&self, file: &str) -> Result<PathBuf, String> {
        let path = if file.starts_with("file:") {
            Url::parse(file)
                .ok()
                .and_then(|uri| uri.to_file_path().ok())
                .ok_or_else(|| format!("Invalid arguments: `file` is not a file: URI of a path: {file}"))?
        } else {
            let directories = self.roots.directories();
            // Only a path that stays below its root is looked for under the other roots, so no probe leaves them.
            let below =
                Path::new(file).components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
            match directories.first() {
                Some(first) if Path::new(file).is_relative() => directories
                    .iter()
                    .map(|root| root.join(file))
                    .find(|path| below && path.exists())
                    .unwrap_or_else(|| first.join(file)),
                _ => PathBuf::from(file),
            }
        };
        Ok(path)
    }

    /// Returns the state of an encoding and creates it when it does not exist.
    pub(super) fn state(&mut self, encoding: Encoding) -> &mut State {
        let index = match self.states.iter().position(|(existing, _)| *existing == encoding) {
            Some(index) => index,
            None => {
                let server = Server::for_agent(&self.roots, self.settings.clone(), encoding);
                self.states.push((encoding, State { server, documents: Documents::default() }));
                self.states.len() - 1
            }
        };
        &mut self.states[index].1
    }
}

impl State {
    /// Fails when a line argument is at or after the line count of the open document.
    pub(super) fn check_lines(&self, uri: &Url, path: &Path, arguments: &Arguments) -> Result<(), String> {
        let Some(document) = self.server.workspace().open.get(uri) else { return Ok(()) };
        let count = document.lines.line_count() as u64;
        for name in LINE_ARGUMENTS {
            if let Some(line) = arguments.get(name).and_then(Value::as_u64)
                && line >= count
            {
                return Err(format!(
                    "Position outside the document: `{name}` is {line} and {} has {count} lines, numbered from 0.",
                    path.display()
                ));
            }
        }
        Ok(())
    }

    /// Sends the LSP request of a tool to the server and returns its result or the message of its error.
    fn request(&mut self, tool: &Tool, arguments: &Arguments, uri: &str, id: RequestId) -> Result<Value, String> {
        let method = tool.method.unwrap_or_default();
        let request = Request::new(id, method.to_string(), tool.request_params(arguments, uri));
        let response = self.server.handle_request(request);
        match response.error {
            Some(error) => Err(error.message),
            None => Ok(response.result.unwrap_or(Value::Null)),
        }
    }

    /// Returns the diagnostics of an open document, computed as for the publishDiagnostics notification.
    fn diagnostics(&self, uri: &Url) -> Result<Value, String> {
        let workspace = self.server.workspace();
        let document = workspace.open.get(uri).ok_or_else(|| format!("File not found: {uri}"))?;
        serde_json::to_value(diagnostics::diagnostics(workspace, document)).map_err(|error| error.to_string())
    }
}
