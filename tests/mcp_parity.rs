//! Checks that every tool of `sas-language-server --mcp` returns the result of the Language Server Protocol request
//! that it names, in UTF-16 and in UTF-8 positions, on the fixtures of section 7 of `docs/agent-mode/SPEC.md`.
//!
//! The same scenario of tool calls runs against the executable in MCP mode and against `Server::serve` on an
//! in-memory connection, where a hand-written translation turns each tool call into the LSP request of the table in
//! section 3.2. The results are compared as parsed JSON. The values of section 7.1 are also asserted by hand, so the
//! comparison cannot pass when both sides are wrong in the same way.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use lsp_types::Url;
use sas_language_server::server::Server;
use sas_language_server::text::Encoding;
use serde_json::{Value, json};

/// The text of `macros.sas` of section 7.
const MACROS: &str = "/* é😀 */ %macro Report(ds, n=5);\n  proc print data=&ds(obs=&n); run;\n%mend Report;\n/* é😀 */ %let cutoff = 10;\n%macro Wrapper;\n  %report(sashelp.class)\n%mend Wrapper;\n";

/// The text of `main.sas` of section 7.
const MAIN: &str = "/* Übersicht */ %include 'macros.sas';\n/* é😀 */ %let x = 1;\ndata work.big;\n  set sashelp.class;\n  if age > &cutoff then do;\n    flag = &x;\n  end;\nrun;\n/* é😀 */ %REPORT(work.big, n=3)\ndata bad;\n  y = (1 + 2;\nrun;\n";

/// The tool names of the table in section 3.2, in the order of the table.
const TOOLS: [&str; 25] = [
    "sas_hover",
    "sas_completion",
    "sas_signature_help",
    "sas_definition",
    "sas_references",
    "sas_document_highlight",
    "sas_document_symbols",
    "sas_document_links",
    "sas_workspace_symbols",
    "sas_code_actions",
    "sas_format_document",
    "sas_format_range",
    "sas_format_on_type",
    "sas_prepare_rename",
    "sas_rename",
    "sas_folding_ranges",
    "sas_selection_ranges",
    "sas_prepare_call_hierarchy",
    "sas_incoming_calls",
    "sas_outgoing_calls",
    "sas_inlay_hints",
    "sas_semantic_tokens",
    "sas_semantic_tokens_delta",
    "sas_semantic_tokens_range",
    "sas_diagnostics",
];

/// The longest time that a test waits for one response.
const TIMEOUT: Duration = Duration::from_secs(30);

/// The result of a tool call, or the text of a call that failed.
type Outcome = Result<Value, String>;

/// Returns the tools that a provider key of the server capabilities requires, from the map of section 8.3.
///
/// The function panics with the name of the key when the map does not contain the key.
fn provider_tools(key: &str, value: &Value) -> Vec<&'static str> {
    match key {
        "hoverProvider" => vec!["sas_hover"],
        "completionProvider" => vec!["sas_completion"],
        "signatureHelpProvider" => vec!["sas_signature_help"],
        "definitionProvider" => vec!["sas_definition"],
        "referencesProvider" => vec!["sas_references"],
        "documentHighlightProvider" => vec!["sas_document_highlight"],
        "documentSymbolProvider" => vec!["sas_document_symbols"],
        "documentLinkProvider" => vec!["sas_document_links"],
        "workspaceSymbolProvider" => vec!["sas_workspace_symbols"],
        "codeActionProvider" => vec!["sas_code_actions"],
        "documentFormattingProvider" => vec!["sas_format_document"],
        "documentRangeFormattingProvider" => vec!["sas_format_range"],
        "documentOnTypeFormattingProvider" => vec!["sas_format_on_type"],
        "renameProvider" => {
            let mut tools = vec!["sas_rename"];
            if value["prepareProvider"] == true {
                tools.push("sas_prepare_rename");
            }
            tools
        }
        "foldingRangeProvider" => vec!["sas_folding_ranges"],
        "selectionRangeProvider" => vec!["sas_selection_ranges"],
        "callHierarchyProvider" => vec!["sas_prepare_call_hierarchy", "sas_incoming_calls", "sas_outgoing_calls"],
        "inlayHintProvider" => vec!["sas_inlay_hints"],
        "semanticTokensProvider" => {
            let mut tools = vec!["sas_semantic_tokens"];
            if value["full"]["delta"] == true {
                tools.push("sas_semantic_tokens_delta");
            }
            if value["range"] == true {
                tools.push("sas_semantic_tokens_range");
            }
            tools
        }
        other => panic!("the coverage map has no tools for the capability {other}"),
    }
}

/// Returns the tools that serialised server capabilities require. `sas_diagnostics` is always required.
fn required_tools(capabilities: &Value) -> BTreeSet<&'static str> {
    let mut tools = BTreeSet::from(["sas_diagnostics"]);
    for (key, value) in capabilities.as_object().expect("the capabilities are an object") {
        if key.ends_with("Provider") && !value.is_null() {
            tools.extend(provider_tools(key, value));
        }
    }
    tools
}

/// Returns the number of code units of a text in an encoding, as section 5 counts them. UTF-16 counts UTF-16 code
/// units and UTF-8 counts bytes.
fn units(encoding: Encoding, text: &str) -> u32 {
    let count = match encoding {
        Encoding::Utf16 => text.encode_utf16().count(),
        Encoding::Utf8 => text.len(),
    };
    count as u32
}

/// Returns the line and the character of the byte `offset` inside the first occurrence of `needle` on a line of a
/// text, with the character counted in the units of an encoding.
fn locate(text: &str, line: u32, needle: &str, offset: usize, encoding: Encoding) -> (u32, u32) {
    let line_text = text.split('\n').nth(line as usize).expect("the line exists");
    let start = line_text.find(needle).unwrap_or_else(|| panic!("{needle:?} is on line {line}"));
    (line, units(encoding, &line_text[..start + offset]))
}

/// Returns the value for UTF-16 or for UTF-8.
fn pick(encoding: Encoding, utf16: u32, utf8: u32) -> u32 {
    match encoding {
        Encoding::Utf16 => utf16,
        Encoding::Utf8 => utf8,
    }
}

/// Returns an LSP range.
fn range(start_line: u32, start_character: u32, end_line: u32, end_character: u32) -> Value {
    json!({ "start": { "line": start_line, "character": start_character }, "end": { "line": end_line, "character": end_character } })
}

/// Returns the URI of an absolute path, as section 4.2 builds it.
fn file_uri(path: &str) -> String {
    Url::from_file_path(path).expect("the path is absolute").to_string()
}

/// A temporary directory that holds the two fixture files and is the only root.
struct Fixture {
    root: PathBuf,
    main: String,
    macros: String,
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        let root = std::env::temp_dir().join(format!("sas-mcp-parity-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("macros.sas"), MACROS).unwrap();
        fs::write(root.join("main.sas"), MAIN).unwrap();
        let main = root.join("main.sas").to_string_lossy().into_owned();
        let macros = root.join("macros.sas").to_string_lossy().into_owned();
        Fixture { root, main, macros }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A server that answers tool calls.
trait Session {
    fn call(&mut self, tool: &str, arguments: Value) -> Outcome;
}

/// A client of the executable in MCP mode, with newline-delimited JSON-RPC on its standard input and output.
struct McpClient {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    stderr: Option<JoinHandle<String>>,
    next_id: i64,
    encoding: Option<&'static str>,
}

impl McpClient {
    /// Starts the executable with one root. The client adds `encoding` to every call when it is given.
    fn start(root: &Path, encoding: Option<&'static str>) -> McpClient {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sas-language-server"))
            .arg("--mcp")
            .arg("--legacy-tools")
            .arg("--root")
            .arg(root)
            .env_remove("SAS_LANGUAGE_SERVER_SETTINGS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the executable starts");
        let stdout = child.stdout.take().unwrap();
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut stderr_pipe = child.stderr.take().unwrap();
        let stderr = thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr_pipe.read_to_string(&mut text);
            text
        });
        let stdin = child.stdin.take();
        let mut client = McpClient { child, stdin, lines, stderr: Some(stderr), next_id: 0, encoding };
        let initialize = client.request(
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "mcp_parity", "version": "1" } }),
        );
        assert!(initialize.get("result").is_some(), "initialize failed: {initialize}");
        client.notify("notifications/initialized", json!({}));
        client
    }

    /// Stops the executable and returns what it wrote to standard error.
    fn stop(&mut self) -> String {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.stderr.take().map(|handle| handle.join().unwrap_or_default()).unwrap_or_default()
    }

    /// Closes standard input and expects exit code 0 within 10 seconds, as section 8.1 describes. Every line that the
    /// server wrote after the last response must parse as a JSON-RPC response.
    fn finish(mut self) {
        self.stdin.take();
        let started = std::time::Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "the MCP server did not exit after standard input closed"
            );
            thread::sleep(Duration::from_millis(20));
        };
        while let Ok(line) = self.lines.recv_timeout(Duration::from_millis(200)) {
            let response: Value =
                serde_json::from_str(&line).unwrap_or_else(|error| panic!("not JSON ({error}): {line}"));
            assert_eq!(response["jsonrpc"], "2.0", "{line}");
            assert!(response.get("method").is_none(), "the server sent a request or a notification: {line}");
        }
        assert_eq!(status.code(), Some(0), "exit status after standard input closed");
    }

    fn write(&mut self, message: &Value) {
        let line = format!("{message}\n");
        let written = self.stdin.as_mut().expect("standard input is open").write_all(line.as_bytes());
        if let Err(error) = written.and_then(|()| self.stdin.as_mut().unwrap().flush()) {
            let stderr = self.stop();
            panic!("writing to the MCP server failed with {error}. Its standard error was:\n{stderr}");
        }
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.write(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    /// Sends a request and returns the whole response object with the same ID.
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.write(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            match self.lines.recv_timeout(TIMEOUT) {
                Ok(line) => {
                    let response: Value = serde_json::from_str(&line).unwrap_or_else(|error| {
                        panic!("the MCP server wrote a line that is not JSON ({error}): {line}")
                    });
                    assert_eq!(response["jsonrpc"], "2.0", "{line}");
                    if response["id"] == id {
                        return response;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    let stderr = self.stop();
                    panic!(
                        "the MCP server did not answer {method} within {TIMEOUT:?}. Its standard error was:\n{stderr}"
                    );
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let stderr = self.stop();
                    panic!(
                        "the MCP server closed its output before it answered {method}. Its standard error was:\n{stderr}"
                    );
                }
            }
        }
    }

    /// Returns the tool objects of `tools/list`.
    fn tools(&mut self) -> Vec<Value> {
        let response = self.request("tools/list", json!({}));
        response["result"]["tools"].as_array().cloned().unwrap_or_else(|| panic!("tools/list failed: {response}"))
    }
}

impl Session for McpClient {
    /// Calls a tool. A result with `isError` gives its text. A successful result gives `structuredContent.result`
    /// after the check that the text content parses to the same value as `structuredContent`.
    fn call(&mut self, tool: &str, mut arguments: Value) -> Outcome {
        if let Some(encoding) = self.encoding {
            arguments["encoding"] = json!(encoding);
        }
        let response = self.request("tools/call", json!({ "name": tool, "arguments": arguments }));
        assert!(response.get("error").is_none(), "{tool} gave a protocol error: {response}");
        let result = &response["result"];
        let content = result["content"].as_array().unwrap_or_else(|| panic!("{tool} has no content: {result}"));
        assert_eq!(content.len(), 1, "{tool} has one content item: {result}");
        assert_eq!(content[0]["type"], "text", "{result}");
        let text = content[0]["text"].as_str().unwrap_or_else(|| panic!("{tool} has a text item: {result}"));
        if result["isError"] == true {
            assert!(result.get("structuredContent").is_none(), "{tool} failed with structured content: {result}");
            return Err(text.to_string());
        }
        assert_eq!(result["isError"], false, "{result}");
        let structured = &result["structuredContent"];
        let keys: Vec<&String> = structured.as_object().map(|object| object.keys().collect()).unwrap_or_default();
        assert_eq!(keys, ["result"], "{tool} has the structured content {{\"result\": R}}: {result}");
        let parsed: Value = serde_json::from_str(text)
            .unwrap_or_else(|error| panic!("the text of {tool} is not JSON ({error}): {text}"));
        assert_eq!(&parsed, structured, "the text of {tool} parses to its structured content");
        Ok(structured["result"].clone())
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The reference session, `Server::serve` on an in-memory connection.
struct LspSession {
    connection: Connection,
    thread: Option<JoinHandle<Result<(), String>>>,
    next_id: i32,
    /// The diagnostics of the last publishDiagnostics notification of each URI.
    diagnostics: HashMap<String, Vec<Value>>,
}

impl LspSession {
    /// Initializes the server with the root as the workspace folder, waits for the indexing and opens the files in
    /// order, as section 8.2 describes.
    fn start(root: &Path, encoding: Encoding, open: &[(&str, &str)]) -> LspSession {
        let (server, client) = Connection::memory();
        let thread = thread::spawn(move || Server::serve(&server).map_err(|error| error.to_string()));
        let mut session =
            LspSession { connection: client, thread: Some(thread), next_id: 0, diagnostics: HashMap::new() };
        let root_uri = Url::from_file_path(root).unwrap();
        let capabilities = match encoding {
            Encoding::Utf8 => {
                json!({ "general": { "positionEncodings": ["utf-8"] }, "window": { "workDoneProgress": true } })
            }
            Encoding::Utf16 => json!({ "window": { "workDoneProgress": true } }),
        };
        let response = session.request(
            "initialize",
            json!({ "capabilities": capabilities, "workspaceFolders": [{ "uri": root_uri, "name": "root" }] }),
        );
        let negotiated = match encoding {
            Encoding::Utf8 => "utf-8",
            Encoding::Utf16 => "utf-16",
        };
        assert_eq!(response.result.unwrap()["capabilities"]["positionEncoding"], negotiated);
        session.notify("initialized", json!({}));
        session.wait_for_index();
        for (path, text) in open {
            session.notify(
                "textDocument/didOpen",
                json!({ "textDocument": { "uri": file_uri(path), "languageId": "sas", "version": 1, "text": text } }),
            );
        }
        // The server handles messages in order, so the diagnostics of the didOpen notifications arrive before the
        // answer to this request, which is an error because the method is unknown.
        let sync = session.request("textDocument/unknown", json!({}));
        assert!(sync.error.is_some());
        session
    }

    fn notify(&self, method: &str, params: Value) {
        self.connection.sender.send(Message::Notification(Notification::new(method.to_string(), params))).unwrap();
    }

    /// Handles a message from the server that is not the awaited response. It answers requests and records
    /// diagnostics. It returns true for the end of the indexing progress.
    fn handle(&mut self, message: Message) -> bool {
        match message {
            Message::Request(request) => {
                let response = Response::new_ok(request.id, Value::Null);
                self.connection.sender.send(Message::Response(response)).unwrap();
                false
            }
            Message::Notification(notification) if notification.method == "textDocument/publishDiagnostics" => {
                let uri = notification.params["uri"].as_str().unwrap().to_string();
                let found = notification.params["diagnostics"].as_array().cloned().unwrap_or_default();
                self.diagnostics.insert(uri, found);
                false
            }
            Message::Notification(notification) => {
                notification.method == "$/progress" && notification.params["value"]["kind"] == "end"
            }
            Message::Response(_) => false,
        }
    }

    fn wait_for_index(&mut self) {
        loop {
            let message = self.connection.receiver.recv_timeout(TIMEOUT).expect("the server indexes");
            if self.handle(message) {
                return;
            }
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Response {
        self.next_id += 1;
        let id = RequestId::from(self.next_id);
        self.connection.sender.send(Message::Request(Request::new(id.clone(), method.to_string(), params))).unwrap();
        loop {
            match self.connection.receiver.recv_timeout(TIMEOUT).expect("the server answers") {
                Message::Response(response) if response.id == id => return response,
                message => {
                    self.handle(message);
                }
            }
        }
    }

    fn finish(mut self) {
        let response = self.request("shutdown", Value::Null);
        assert!(response.error.is_none());
        self.notify("exit", Value::Null);
        self.thread.take().unwrap().join().unwrap().unwrap();
    }
}

impl Session for LspSession {
    /// Sends the LSP request of a tool. The diagnostics tool gives the last published diagnostics of the file.
    fn call(&mut self, tool: &str, arguments: Value) -> Outcome {
        if tool == "sas_diagnostics" {
            let uri = file_uri(arguments["file"].as_str().unwrap());
            let found = self.diagnostics.get(&uri).unwrap_or_else(|| panic!("no diagnostics were published for {uri}"));
            return Ok(Value::Array(found.clone()));
        }
        let (method, params) = lsp_request(tool, &arguments);
        let response = self.request(method, params);
        match response.error {
            Some(error) => Err(error.message),
            None => Ok(response.result.unwrap_or(Value::Null)),
        }
    }
}

/// Returns a value with one more key.
fn with(mut base: Value, key: &str, value: Value) -> Value {
    base[key] = value;
    base
}

/// Translates the arguments of a tool into the method and the params of its LSP request, by the table of section 3.2
/// and the defaults of the arguments.
fn lsp_request(tool: &str, arguments: &Value) -> (&'static str, Value) {
    let argument = |name: &str, default: Value| arguments.get(name).cloned().unwrap_or(default);
    let document = || json!({ "uri": file_uri(arguments["file"].as_str().expect("file is a string")) });
    let only_document = || json!({ "textDocument": document() });
    let position = || json!({ "line": arguments["line"], "character": arguments["character"] });
    let at = || json!({ "textDocument": document(), "position": position() });
    let span = || {
        json!({
            "start": { "line": arguments["start_line"], "character": arguments["start_character"] },
            "end": { "line": arguments["end_line"], "character": arguments["end_character"] },
        })
    };
    let options =
        || json!({ "tabSize": argument("tab_size", json!(4)), "insertSpaces": argument("insert_spaces", json!(true)) });
    match tool {
        "sas_hover" => ("textDocument/hover", at()),
        "sas_completion" => ("textDocument/completion", at()),
        "sas_signature_help" => ("textDocument/signatureHelp", at()),
        "sas_definition" => ("textDocument/definition", at()),
        "sas_references" => (
            "textDocument/references",
            with(at(), "context", json!({ "includeDeclaration": argument("include_declaration", json!(true)) })),
        ),
        "sas_document_highlight" => ("textDocument/documentHighlight", at()),
        "sas_document_symbols" => ("textDocument/documentSymbol", only_document()),
        "sas_document_links" => ("textDocument/documentLink", only_document()),
        "sas_workspace_symbols" => ("workspace/symbol", json!({ "query": argument("query", json!("")) })),
        "sas_code_actions" => (
            "textDocument/codeAction",
            json!({ "textDocument": document(), "range": span(), "context": { "diagnostics": argument("diagnostics", json!([])) } }),
        ),
        "sas_format_document" => ("textDocument/formatting", with(only_document(), "options", options())),
        "sas_format_range" => {
            ("textDocument/rangeFormatting", with(with(only_document(), "range", span()), "options", options()))
        }
        "sas_format_on_type" => {
            ("textDocument/onTypeFormatting", with(with(at(), "ch", argument("ch", json!(";"))), "options", options()))
        }
        "sas_prepare_rename" => ("textDocument/prepareRename", at()),
        "sas_rename" => ("textDocument/rename", with(at(), "newName", arguments["new_name"].clone())),
        "sas_folding_ranges" => ("textDocument/foldingRange", only_document()),
        "sas_selection_ranges" => {
            ("textDocument/selectionRange", json!({ "textDocument": document(), "positions": [position()] }))
        }
        "sas_prepare_call_hierarchy" => ("textDocument/prepareCallHierarchy", at()),
        "sas_incoming_calls" => ("callHierarchy/incomingCalls", json!({ "item": arguments["item"] })),
        "sas_outgoing_calls" => ("callHierarchy/outgoingCalls", json!({ "item": arguments["item"] })),
        "sas_inlay_hints" => ("textDocument/inlayHint", with(only_document(), "range", span())),
        "sas_semantic_tokens" => ("textDocument/semanticTokens/full", only_document()),
        "sas_semantic_tokens_delta" => (
            "textDocument/semanticTokens/full/delta",
            with(only_document(), "previousResultId", arguments["previous_result_id"].clone()),
        ),
        "sas_semantic_tokens_range" => ("textDocument/semanticTokens/range", with(only_document(), "range", span())),
        other => panic!("{other} has no LSP request"),
    }
}

/// One call of the scenario.
struct Step {
    label: &'static str,
    tool: &'static str,
    outcome: Outcome,
}

/// Runs the calls of a scenario on a session and keeps their outcomes.
struct Recorder<'a> {
    session: &'a mut dyn Session,
    steps: Vec<Step>,
}

impl Recorder<'_> {
    fn call(&mut self, label: &'static str, tool: &'static str, arguments: Value) -> Value {
        let outcome = self.session.call(tool, arguments);
        let value = outcome.clone().unwrap_or(Value::Null);
        self.steps.push(Step { label, tool, outcome });
        value
    }
}

/// Returns the `file`, `line` and `character` arguments of a position.
fn at(file: &str, (line, character): (u32, u32)) -> Value {
    json!({ "file": file, "line": line, "character": character })
}

/// Returns the arguments of a range in a file.
fn span(file: &str, start: (u32, u32), end: (u32, u32)) -> Value {
    json!({ "file": file, "start_line": start.0, "start_character": start.1, "end_line": end.0, "end_character": end.1 })
}

/// Runs every tool on the fixtures. Calls that need an earlier result take it from the same session, as section 3.3
/// describes. The first two calls load `main.sas` and then `macros.sas`, which is the order in which the reference
/// session opens them.
fn scenario(session: &mut dyn Session, fixture: &Fixture, encoding: Encoding) -> Vec<Step> {
    let main = fixture.main.as_str();
    let macros = fixture.macros.as_str();
    let mut run = Recorder { session, steps: Vec::new() };

    let report = locate(MAIN, 8, "REPORT", 1, encoding);
    let cutoff = locate(MAIN, 4, "cutoff", 1, encoding);
    let x = locate(MAIN, 1, "x =", 0, encoding);
    let x_use = locate(MAIN, 5, "&x", 1, encoding);
    let keyword_value = locate(MAIN, 8, "n=3", 2, encoding);
    let macro_name = locate(MACROS, 0, "Report", 2, encoding);
    let parameter = locate(MACROS, 1, "&ds", 1, encoding);
    let line_end =
        |text: &str, line: u32| locate(text, line, "", text.split('\n').nth(line as usize).unwrap().len(), encoding);

    let diagnostics = run.call("diagnostics main", "sas_diagnostics", json!({ "file": main }));
    run.call("diagnostics macros", "sas_diagnostics", json!({ "file": macros }));

    run.call("hover REPORT", "sas_hover", at(main, report));
    run.call("hover cutoff", "sas_hover", at(main, cutoff));
    run.call("hover macro name", "sas_hover", at(macros, macro_name));
    run.call("completion REPORT", "sas_completion", at(main, report));
    run.call("completion &x", "sas_completion", at(main, x_use));
    run.call("signature help n=3", "sas_signature_help", at(main, keyword_value));
    run.call("definition REPORT", "sas_definition", at(main, report));
    run.call("definition cutoff", "sas_definition", at(main, cutoff));
    run.call("definition x", "sas_definition", at(main, x));
    run.call("definition &ds", "sas_definition", at(macros, parameter));
    run.call("references REPORT", "sas_references", at(main, report));
    run.call(
        "references REPORT without declaration",
        "sas_references",
        with(at(main, report), "include_declaration", json!(false)),
    );
    run.call("highlight x", "sas_document_highlight", at(main, x));
    run.call("highlight macro name", "sas_document_highlight", at(macros, macro_name));
    run.call("symbols main", "sas_document_symbols", json!({ "file": main }));
    run.call("symbols macros", "sas_document_symbols", json!({ "file": macros }));
    run.call("links main", "sas_document_links", json!({ "file": main }));
    run.call("workspace symbols REPORT", "sas_workspace_symbols", json!({ "query": "REPORT" }));
    run.call("workspace symbols all", "sas_workspace_symbols", json!({}));

    let first = &diagnostics[0]["range"];
    let start =
        (first["start"]["line"].as_u64().unwrap_or(0) as u32, first["start"]["character"].as_u64().unwrap_or(0) as u32);
    let end =
        (first["end"]["line"].as_u64().unwrap_or(0) as u32, first["end"]["character"].as_u64().unwrap_or(0) as u32);
    let diagnostics_array = if diagnostics.is_array() { diagnostics.clone() } else { json!([]) };
    run.call("code actions", "sas_code_actions", with(span(main, start, end), "diagnostics", diagnostics_array));
    run.call("code actions without diagnostics", "sas_code_actions", span(main, start, end));

    run.call("format main", "sas_format_document", json!({ "file": main }));
    run.call(
        "format macros with tabs",
        "sas_format_document",
        json!({ "file": macros, "tab_size": 2, "insert_spaces": false }),
    );
    run.call("format range", "sas_format_range", span(main, (0, 0), (12, 0)));
    run.call("format on type set", "sas_format_on_type", at(main, line_end(MAIN, 3)));
    run.call(
        "format on type REPORT",
        "sas_format_on_type",
        with(with(at(main, line_end(MAIN, 8)), "ch", json!(";")), "tab_size", json!(2)),
    );

    run.call("prepare rename REPORT", "sas_prepare_rename", at(main, report));
    run.call("prepare rename white space", "sas_prepare_rename", at(main, (3, 0)));
    run.call("rename Summary", "sas_rename", with(at(main, report), "new_name", json!("Summary")));
    run.call("rename 1bad", "sas_rename", with(at(main, report), "new_name", json!("1bad")));
    run.call("rename x", "sas_rename", with(at(main, x), "new_name", json!("y2")));

    run.call("folding main", "sas_folding_ranges", json!({ "file": main }));
    run.call("folding macros", "sas_folding_ranges", json!({ "file": macros }));
    run.call("selection x", "sas_selection_ranges", at(main, x));
    run.call("selection REPORT", "sas_selection_ranges", at(main, report));

    let items = run.call("prepare call hierarchy", "sas_prepare_call_hierarchy", at(main, report));
    let incoming = run.call("incoming calls", "sas_incoming_calls", json!({ "item": items[0] }));
    let wrapper = incoming
        .as_array()
        .and_then(|calls| calls.iter().find(|call| call["from"]["name"] == "%Wrapper"))
        .map(|call| call["from"].clone())
        .unwrap_or(Value::Null);
    run.call("outgoing calls of %Wrapper", "sas_outgoing_calls", json!({ "item": wrapper }));
    run.call("outgoing calls of %Report", "sas_outgoing_calls", json!({ "item": items[0] }));

    run.call("inlay hints", "sas_inlay_hints", span(main, (0, 0), (12, 0)));

    let tokens = run.call("semantic tokens main", "sas_semantic_tokens", json!({ "file": main }));
    let delta = run.call(
        "semantic tokens delta",
        "sas_semantic_tokens_delta",
        json!({ "file": main, "previous_result_id": tokens["resultId"] }),
    );
    run.call(
        "semantic tokens delta again",
        "sas_semantic_tokens_delta",
        json!({ "file": main, "previous_result_id": delta["resultId"] }),
    );
    run.call(
        "semantic tokens delta unknown id",
        "sas_semantic_tokens_delta",
        json!({ "file": main, "previous_result_id": "unknown" }),
    );
    run.call("semantic tokens macros", "sas_semantic_tokens", json!({ "file": macros }));
    run.call("semantic tokens range", "sas_semantic_tokens_range", span(main, (8, 0), (9, 0)));
    run.steps
}

/// Returns a value in a form that does not depend on the order that section 8.2 leaves open. The items of completion
/// and the symbols of workspace symbols are sorted by their serialised JSON.
fn normalize(tool: &str, outcome: &Outcome) -> Outcome {
    let sorted = |values: &[Value]| {
        let mut values = values.to_vec();
        values.sort_by_key(|value| value.to_string());
        Value::Array(values)
    };
    match (tool, outcome) {
        ("sas_completion" | "sas_workspace_symbols", Ok(Value::Array(values))) => Ok(sorted(values)),
        ("sas_completion", Ok(Value::Object(list))) if list.get("items").is_some_and(Value::is_array) => {
            let mut list = list.clone();
            let items = sorted(list["items"].as_array().unwrap());
            list.insert("items".to_string(), items);
            Ok(Value::Object(list))
        }
        _ => outcome.clone(),
    }
}

/// Returns the outcome of the step with a label.
fn outcome<'a>(steps: &'a [Step], label: &str) -> &'a Outcome {
    &steps.iter().find(|step| step.label == label).unwrap_or_else(|| panic!("no step {label}")).outcome
}

/// Returns the successful result of the step with a label.
fn result<'a>(steps: &'a [Step], label: &str) -> &'a Value {
    match outcome(steps, label) {
        Ok(value) => value,
        Err(error) => panic!("{label} failed: {error}"),
    }
}

/// Asserts the values of section 7.1 and the worked example of section 5.
fn check_hand_values(steps: &[Step], fixture: &Fixture, encoding: Encoding) {
    let main_uri = file_uri(&fixture.main);
    let macros_uri = file_uri(&fixture.macros);
    let p = |utf16, utf8| pick(encoding, utf16, utf8);

    // The positions of the requests follow the worked example of section 5.
    assert_eq!(locate(MAIN, 1, "x =", 0, encoding), (1, p(15, 18)));
    assert_eq!(locate(MAIN, 8, "REPORT", 1, encoding), (8, p(12, 15)));
    assert_eq!(locate(MAIN, 4, "cutoff", 1, encoding), (4, 13));

    let diagnostics = result(steps, "diagnostics main").as_array().unwrap();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0]["severity"], 1);
    assert_eq!(diagnostics[0]["range"]["start"], json!({ "line": 10, "character": 12 }));
    assert_eq!(result(steps, "diagnostics macros"), &json!([]));

    assert_eq!(result(steps, "code actions")[0]["title"], "Insert `)`");

    let definition = result(steps, "definition REPORT");
    assert_eq!(definition, &json!([{ "uri": macros_uri, "range": range(0, p(17, 20), 0, p(23, 26)) }]));
    let definition = result(steps, "definition cutoff");
    assert_eq!(definition, &json!([{ "uri": macros_uri, "range": range(3, p(15, 18), 3, p(21, 24)) }]));
    let definition = result(steps, "definition x").as_array().unwrap();
    assert_eq!(definition.len(), 1, "{definition:?}");
    assert_eq!(definition[0]["uri"], main_uri);
    assert_eq!(definition[0]["range"]["start"], json!({ "line": 1, "character": p(15, 18) }));

    let references = result(steps, "references REPORT").as_array().unwrap();
    let places: Vec<(&str, u64)> = references
        .iter()
        .map(|location| (location["uri"].as_str().unwrap(), location["range"]["start"]["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(
        places,
        [(macros_uri.as_str(), 0), (macros_uri.as_str(), 2), (macros_uri.as_str(), 5), (main_uri.as_str(), 8)]
    );
    assert_eq!(references[1]["range"], range(2, 6, 2, 12));
    assert_eq!(references[2]["range"], range(5, 3, 5, 9));

    let changes = &result(steps, "rename Summary")["changes"];
    assert_eq!(changes[&macros_uri].as_array().map(Vec::len), Some(3), "{changes}");
    assert_eq!(changes[&main_uri].as_array().map(Vec::len), Some(1), "{changes}");
    for edit in changes[&macros_uri].as_array().unwrap().iter().chain(changes[&main_uri].as_array().unwrap()) {
        assert_eq!(edit["newText"], "Summary");
    }
    assert!(outcome(steps, "rename 1bad").is_err());
    assert_eq!(outcome(steps, "prepare rename white space"), &Err("There is no symbol at the cursor.".to_string()));

    let links = result(steps, "links main").as_array().unwrap();
    assert_eq!(links.len(), 1, "{links:?}");
    assert_eq!(links[0]["range"], range(0, p(26, 27), 0, p(36, 37)));
    assert_eq!(links[0]["target"], macros_uri);

    let hints = result(steps, "inlay hints").as_array().unwrap();
    let ds = json!({ "line": 8, "character": p(18, 21) });
    assert!(hints.iter().any(|hint| hint["label"] == "ds:" && hint["position"] == ds), "{hints:?}");

    let items = result(steps, "prepare call hierarchy").as_array().unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["name"], "%Report");
    assert_eq!(items[0]["uri"], macros_uri);
    let incoming = result(steps, "incoming calls").as_array().unwrap();
    assert_eq!(incoming.len(), 2, "{incoming:?}");
    let wrapper = incoming.iter().find(|call| call["from"]["name"] == "%Wrapper").expect("a call from %Wrapper");
    assert_eq!(wrapper["from"]["uri"], macros_uri);
    assert_eq!(wrapper["fromRanges"], json!([range(5, 3, 5, 9)]));
    assert!(incoming.iter().any(|call| call["from"]["name"] == "main.sas"), "{incoming:?}");
    let outgoing = result(steps, "outgoing calls of %Wrapper").as_array().unwrap();
    assert_eq!(outgoing.len(), 1, "{outgoing:?}");
    assert_eq!(outgoing[0]["to"]["name"], "%Report");

    let symbols = result(steps, "workspace symbols REPORT").as_array().unwrap();
    assert!(symbols.iter().any(|symbol| symbol["name"] == "%Report"), "{symbols:?}");

    assert_eq!(result(steps, "semantic tokens delta")["edits"], json!([]));
    assert!(!result(steps, "folding main").as_array().unwrap().is_empty());
}

/// Asserts that a scenario called each of the 25 tools.
fn check_every_tool_called(steps: &[Step]) {
    let called: BTreeSet<&str> = steps.iter().map(|step| step.tool).collect();
    assert_eq!(called, BTreeSet::from(TOOLS));
}

/// Runs the scenario on the reference session and on the MCP server and compares every outcome.
fn check_parity(name: &str, encoding: Encoding, argument: Option<&'static str>) {
    let fixture = Fixture::new(name);
    let open = [(fixture.main.as_str(), MAIN), (fixture.macros.as_str(), MACROS)];
    let mut lsp = LspSession::start(&fixture.root, encoding, &open);
    let expected = scenario(&mut lsp, &fixture, encoding);
    lsp.finish();

    let mut mcp = McpClient::start(&fixture.root, argument);
    let actual = scenario(&mut mcp, &fixture, encoding);
    check_every_tool_called(&actual);
    for (expected, actual) in expected.iter().zip(&actual) {
        assert_eq!(expected.label, actual.label);
        assert_eq!(
            normalize(actual.tool, &actual.outcome),
            normalize(expected.tool, &expected.outcome),
            "{} ({}) in {encoding:?} differs from the LSP response",
            actual.label,
            actual.tool,
        );
    }
    assert_eq!(expected.len(), actual.len());
    check_hand_values(&actual, &fixture, encoding);
    mcp.finish();
}

/// A file whose two lines end with a call of `%REPORT`, the second after a prefix outside ASCII.
const CALLS: &str = "%REPORT\n/* é😀 */ %REPORT\n";

/// A file that defines the macro of `CALLS`.
const DEFINES: &str = "%macro Report;\n%mend Report;\n";

/// The tools whose position is checked beyond the end of its line.
const POSITION_TOOLS: [&str; 4] = ["sas_definition", "sas_hover", "sas_references", "sas_prepare_rename"];

/// The labels and the outcomes of the out-of-line calls of a session.
type Labelled = Vec<(String, Outcome)>;

/// Calls the position tools on both lines of `CALLS` at the end of the line, one and 100 units after it, at
/// u32::MAX and at `beyond`. The first two calls load `calls.sas` and then `defines.sas`, which is the order in which
/// the reference session opens them.
fn out_of_line_calls(
    session: &mut dyn Session,
    calls: &str,
    defines: &str,
    encoding: Encoding,
    beyond: u64,
) -> Labelled {
    session.call("sas_diagnostics", json!({ "file": calls })).expect("calls.sas loads");
    session.call("sas_diagnostics", json!({ "file": defines })).expect("defines.sas loads");
    let mut outcomes = Vec::new();
    for line in 0..2u32 {
        let end = u64::from(locate(CALLS, line, "", CALLS.split('\n').nth(line as usize).unwrap().len(), encoding).1);
        for character in [end, end + 1, end + 100, u64::from(u32::MAX), beyond] {
            for tool in POSITION_TOOLS {
                let arguments = json!({ "file": calls, "line": line, "character": character });
                outcomes.push((format!("{tool} at {line}:{character}"), session.call(tool, arguments)));
            }
        }
    }
    outcomes
}

/// Compares the out-of-line calls of the MCP server with those of the reference session in one encoding. The MCP
/// server gets 4294967296 where the reference session gets u32::MAX, because an LSP position cannot hold the larger
/// number and section 5 clamps it.
fn check_out_of_line_parity(name: &str, encoding: Encoding, argument: Option<&'static str>) {
    // The files of section 7 also define `%macro Report`, so they are removed and the root holds only the two files
    // of this test.
    let fixture = Fixture::new(name);
    fs::remove_file(&fixture.main).unwrap();
    fs::remove_file(&fixture.macros).unwrap();
    let calls = fixture.root.join("calls.sas").to_string_lossy().into_owned();
    let defines = fixture.root.join("defines.sas").to_string_lossy().into_owned();
    fs::write(&calls, CALLS).unwrap();
    fs::write(&defines, DEFINES).unwrap();
    let open = [(calls.as_str(), CALLS), (defines.as_str(), DEFINES)];
    let mut lsp = LspSession::start(&fixture.root, encoding, &open);
    let expected = out_of_line_calls(&mut lsp, &calls, &defines, encoding, u64::from(u32::MAX));
    lsp.finish();

    // The definition is found when the cursor is at the end of the name, which is also the end of the line.
    let end = pick(encoding, 17, 20);
    let at_end = expected.iter().find(|(label, _)| *label == format!("sas_definition at 1:{end}")).unwrap();
    let defines_uri = file_uri(&defines);
    assert_eq!(at_end.1, Ok(json!([{ "uri": defines_uri, "range": range(0, 7, 0, 13) }])), "{encoding:?}");

    let mut mcp = McpClient::start(&fixture.root, argument);
    let actual = out_of_line_calls(&mut mcp, &calls, &defines, encoding, 4_294_967_296);
    assert_eq!(actual.len(), expected.len());
    for ((label, outcome), (_, reference)) in actual.iter().zip(&expected) {
        assert_eq!(outcome, reference, "{label} in {encoding:?} differs from the LSP response");
    }
    mcp.finish();
}

#[test]
fn positions_beyond_the_end_of_the_line_give_the_lsp_results_in_utf16() {
    check_out_of_line_parity("beyond-utf16", Encoding::Utf16, None);
}

#[test]
fn positions_beyond_the_end_of_the_line_give_the_lsp_results_in_utf8() {
    check_out_of_line_parity("beyond-utf8", Encoding::Utf8, Some("utf-8"));
}

#[test]
fn every_provider_of_the_capabilities_has_its_tools() {
    let capabilities = serde_json::to_value(Server::capabilities(Encoding::Utf16)).unwrap();
    assert_eq!(required_tools(&capabilities), BTreeSet::from(TOOLS));
}

#[test]
#[should_panic(expected = "colorProvider")]
fn the_coverage_guard_fails_for_a_provider_without_tools() {
    let mut capabilities = serde_json::to_value(Server::capabilities(Encoding::Utf16)).unwrap();
    capabilities["colorProvider"] = json!(true);
    required_tools(&capabilities);
}

#[test]
fn tools_list_offers_exactly_the_tools_of_the_capabilities() {
    let fixture = Fixture::new("tools-list");
    let mut mcp = McpClient::start(&fixture.root, None);
    // The tools of the agent surface come first and have no LSP request.
    let mut tools = mcp.tools();
    let agent: Vec<&str> =
        tools.iter().filter_map(|tool| tool["name"].as_str()).filter(|name| !name.starts_with("sas_")).collect();
    assert_eq!(
        agent,
        [
            "validate_sas",
            "diagnose",
            "find_symbol",
            "references",
            "rename_edits",
            "outline",
            "explain_at",
            "check_spec",
            "spec_lookup",
            "scaffold_dataset",
            "macro_lookup"
        ]
    );
    tools.retain(|tool| tool["name"].as_str().is_some_and(|name| name.starts_with("sas_")));
    let names: Vec<&str> = tools.iter().map(|tool| tool["name"].as_str().unwrap_or("")).collect();
    assert_eq!(names, TOOLS);
    for tool in &tools {
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
    }
    let capabilities = serde_json::to_value(Server::capabilities(Encoding::Utf16)).unwrap();
    for required in required_tools(&capabilities) {
        assert!(names.contains(&required), "tools/list lacks {required}");
    }
    mcp.finish();
}

#[test]
fn lsp_responses_match_the_hand_written_values() {
    for (name, encoding) in [("hand-utf16", Encoding::Utf16), ("hand-utf8", Encoding::Utf8)] {
        let fixture = Fixture::new(name);
        let open = [(fixture.main.as_str(), MAIN), (fixture.macros.as_str(), MACROS)];
        let mut lsp = LspSession::start(&fixture.root, encoding, &open);
        let steps = scenario(&mut lsp, &fixture, encoding);
        lsp.finish();
        check_every_tool_called(&steps);
        check_hand_values(&steps, &fixture, encoding);
    }
}

#[test]
fn tools_return_the_lsp_results_in_utf16() {
    check_parity("utf16", Encoding::Utf16, None);
}

#[test]
fn tools_return_the_lsp_results_in_utf8() {
    check_parity("utf8", Encoding::Utf8, Some("utf-8"));
}
