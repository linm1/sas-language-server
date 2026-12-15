//! Runs tool calls on one language server state per position encoding.

use std::path::{Path, PathBuf};

use lsp_server::{Request, RequestId};
use lsp_types::Url;
use serde_json::Value;

use super::arguments::{self, Arguments, ENCODINGS};
use super::documents::Documents;
use super::tools::Tool;
use crate::diagnostics;
use crate::server::Server;
use crate::settings::Settings;
use crate::text::Encoding;

/// The arguments that name a line of the document of the call.
const LINE_ARGUMENTS: [&str; 3] = ["line", "start_line", "end_line"];

/// A language server state and the stamps of the files that it has read.
struct State {
    server: Server,
    documents: Documents,
}

/// The states of the MCP server, created at the first call in each encoding.
pub struct Session {
    roots: Vec<PathBuf>,
    settings: Settings,
    states: Vec<(Encoding, State)>,
    next_request: i32,
}

impl Session {
    /// Creates a session without states. `roots` is not empty and its first root is the base of relative files.
    pub fn new(roots: Vec<PathBuf>, settings: Settings) -> Session {
        Session { roots, settings, states: Vec::new(), next_request: 0 }
    }

    /// Runs a tool and returns the value for `structuredContent.result`, or the text of a failed call.
    pub fn call(&mut self, tool: &Tool, arguments: &serde_json::Map<String, Value>) -> Result<Value, String> {
        let arguments = arguments::check(&tool.params(), arguments)?;
        let encoding = match arguments.get("encoding").and_then(Value::as_str) {
            Some(name) if name == ENCODINGS[1] => Encoding::Utf8,
            _ => Encoding::Utf16,
        };
        let file = match arguments.get("file").and_then(Value::as_str) {
            Some(text) => Some(self.resolve(text)?),
            None => None,
        };
        self.next_request += 1;
        let id = RequestId::from(self.next_request);
        let state = self.state(encoding);
        state.documents.refresh(&mut state.server);
        if let Some(uri) = arguments.get("item").and_then(|item| item.get("uri")).and_then(Value::as_str) {
            state.documents.open_uri(&mut state.server, uri);
        }
        let Some(path) = file else { return state.request(tool, &arguments, "", id) };
        let uri = state.documents.open(&mut state.server, &path)?;
        state.check_lines(&uri, &path, &arguments)?;
        match tool.method {
            Some(_) => state.request(tool, &arguments, uri.as_str(), id),
            None => state.diagnostics(&uri),
        }
    }

    /// Returns the absolute path of a `file` argument. A relative path is joined to the first root without resolving
    /// any component.
    fn resolve(&self, file: &str) -> Result<PathBuf, String> {
        if file.starts_with("file:") {
            return Url::parse(file)
                .ok()
                .and_then(|uri| uri.to_file_path().ok())
                .ok_or_else(|| format!("Invalid arguments: `file` is not a file: URI of a path: {file}"));
        }
        let path = Path::new(file);
        Ok(match self.roots.first() {
            Some(root) if path.is_relative() => root.join(path),
            _ => path.to_path_buf(),
        })
    }

    /// Returns the state of an encoding and creates it when it does not exist.
    fn state(&mut self, encoding: Encoding) -> &mut State {
        let index = match self.states.iter().position(|(existing, _)| *existing == encoding) {
            Some(index) => index,
            None => {
                let server = Server::for_agent(self.roots.clone(), self.settings.clone(), encoding);
                self.states.push((encoding, State { server, documents: Documents::default() }));
                self.states.len() - 1
            }
        };
        &mut self.states[index].1
    }
}

impl State {
    /// Fails when a line argument is at or after the line count of the open document.
    fn check_lines(&self, uri: &Url, path: &Path, arguments: &Arguments) -> Result<(), String> {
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
