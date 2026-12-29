//! Shared helpers for running `check`, `--mcp` and the in-memory LSP server in `tests/study_catalog.rs`.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use lsp_types::Url;
use sas_language_server::server::Server;
use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(10);

/// Creates a clean temporary tree and writes each relative file under it.
pub fn tree(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let base = std::env::temp_dir().join(format!("sas-study-catalog-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    for (file, text) in files {
        let path = base.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    base
}

/// Runs `sas-language-server check` with optional settings and returns the exit code, stdout and stderr.
pub fn run_check(directory: &Path, arguments: &[&str], settings: Option<&str>) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sas-language-server"));
    command.env_remove("SAS_LANGUAGE_SERVER_SETTINGS");
    if let Some(settings) = settings {
        command.env("SAS_LANGUAGE_SERVER_SETTINGS", settings);
    }
    let output = command
        .args(arguments)
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    (output.status.code().unwrap(), text(output.stdout), text(output.stderr))
}

/// Runs `check --format json` on the given files and returns the exit code, parsed JSON report and stderr.
pub fn check_json(directory: &Path, files: &[&str], settings: Option<&str>) -> (i32, Value, String) {
    let mut arguments = vec!["check", "--format", "json"];
    arguments.extend_from_slice(files);
    let (code, stdout, stderr) = run_check(directory, &arguments, settings);
    let report = serde_json::from_str(&stdout).unwrap_or_else(|error| {
        panic!("check JSON parse failed ({error}), exit {code}, stderr:\n{stderr}\nstdout:\n{stdout}")
    });
    (code, report, stderr)
}

/// Extracts `(rule, severity, line, column)` tuples from a `findings` JSON array.
pub fn finding_tuples(findings: &Value) -> Vec<(String, String, u64, u64)> {
    findings
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| {
            (
                finding["rule"].as_str().unwrap().to_string(),
                finding["severity"].as_str().unwrap().to_string(),
                finding["line"].as_u64().unwrap(),
                finding["column"].as_u64().unwrap(),
            )
        })
        .collect()
}

/// Extracts `(rule, line, column)` tuples for a single file entry from a `check --format json` report.
pub fn check_places(report: &Value, file_index: usize) -> Vec<(String, u64, u64)> {
    report["files"][file_index]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| {
            (
                finding["rule"].as_str().unwrap().to_string(),
                finding["line"].as_u64().unwrap(),
                finding["column"].as_u64().unwrap(),
            )
        })
        .collect()
}

/// Builds a `(rule, line, column)` expectation tuple.
pub fn place(rule: &str, line: u64, column: u64) -> (String, u64, u64) {
    (rule.to_string(), line, column)
}

/// Builds a `(rule, severity, line, column)` expectation tuple.
pub fn finding(rule: &str, severity: &str, line: u64, column: u64) -> (String, String, u64, u64) {
    (rule.to_string(), severity.to_string(), line, column)
}

/// A running `sas-language-server --mcp` child process.
pub struct Mcp {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    stderr: Receiver<String>,
    next_id: i64,
}

impl Mcp {
    /// Starts `--mcp` on the given workspace roots with optional settings.
    pub fn start(roots: &[&Path], settings: Option<&str>) -> Mcp {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sas-language-server"));
        command.arg("--mcp").env_remove("SAS_LANGUAGE_SERVER_SETTINGS");
        for root in roots {
            command.arg("--root").arg(root);
        }
        if let Some(settings) = settings {
            command.env("SAS_LANGUAGE_SERVER_SETTINGS", settings);
        }
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let (sender, lines) = channel();
        let stdout = child.stdout.take().unwrap();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let (error_sender, stderr) = channel();
        let mut error_stream = child.stderr.take().unwrap();
        thread::spawn(move || {
            let mut text = String::new();
            let _ = error_stream.read_to_string(&mut text);
            let _ = error_sender.send(text);
        });
        let stdin = child.stdin.take();
        Mcp { child, stdin, lines, stderr, next_id: 0 }
    }

    /// Sends one JSON-RPC request and returns the parsed response.
    pub fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let payload = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let stdin = self.stdin.as_mut().expect("standard input is open");
        writeln!(stdin, "{payload}").unwrap();
        stdin.flush().unwrap();
        let line = match self.lines.recv_timeout(TIMEOUT) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => panic!("no MCP response for {method} within {TIMEOUT:?}"),
            Err(RecvTimeoutError::Disconnected) => {
                let stderr = self.stderr.recv_timeout(TIMEOUT).unwrap_or_default();
                panic!("MCP server closed stdout during {method}, stderr:\n{stderr}");
            }
        };
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], id, "unexpected response id: {response}");
        response
    }

    /// Sends a JSON-RPC request and asserts that it returned a result without an error.
    pub fn result(&mut self, method: &str, params: Value) -> Value {
        let response = self.request(method, params);
        assert!(response.get("error").is_none(), "{method} failed: {response}");
        response["result"].clone()
    }

    /// Calls an MCP tool and returns its raw `tools/call` result.
    pub fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.result("tools/call", json!({ "name": tool, "arguments": arguments }))
    }

    /// Calls an MCP tool expecting success and returns `structuredContent.result`.
    pub fn ok(&mut self, tool: &str, arguments: Value) -> Value {
        let result = self.call(tool, arguments.clone());
        assert_eq!(result["isError"], false, "{tool} {arguments} failed: {result}");
        result["structuredContent"]["result"].clone()
    }

    /// Calls an MCP tool expecting an error and returns the error message text.
    pub fn error(&mut self, tool: &str, arguments: Value) -> String {
        let result = self.call(tool, arguments.clone());
        assert_eq!(result["isError"], true, "{tool} {arguments} did not fail: {result}");
        result["content"][0]["text"].as_str().unwrap().to_string()
    }

    /// Closes standard input, waits for a clean exit and returns everything written to standard error.
    pub fn finish(mut self) -> String {
        drop(self.stdin.take());
        let started = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            if started.elapsed() > TIMEOUT {
                let _ = self.child.kill();
                panic!("MCP server did not exit within {TIMEOUT:?}");
            }
            thread::sleep(Duration::from_millis(20));
        };
        let stderr = self.stderr.recv_timeout(TIMEOUT).unwrap_or_default();
        assert_eq!(status.code(), Some(0), "MCP exit status after EOF, stderr:\n{stderr}");
        stderr
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// An in-memory LSP client talking to `Server::serve` on a background thread.
pub struct Lsp {
    connection: Connection,
    thread: Option<thread::JoinHandle<Result<(), String>>>,
    next_id: i32,
}

impl Lsp {
    /// Starts an initialized LSP session for a workspace root and initialization options.
    pub fn start(root: &Path, init_options: Value) -> Lsp {
        let root_uri = Url::from_file_path(root).unwrap();
        let (server, client) = Connection::memory();
        let thread = thread::spawn(move || Server::serve(&server).map_err(|error| error.to_string()));
        let mut lsp = Lsp { connection: client, thread: Some(thread), next_id: 0 };
        lsp.result(
            "initialize",
            json!({
                "capabilities": { "window": { "workDoneProgress": true } },
                "initializationOptions": init_options,
                "rootUri": root_uri,
                "workspaceFolders": [{ "uri": root_uri, "name": "study" }],
            }),
        );
        lsp.notify("initialized", json!({}));
        lsp.wait_for_index();
        lsp
    }

    /// Sends an LSP request and returns its matching response.
    pub fn request(&mut self, method: &str, params: Value) -> Response {
        self.next_id += 1;
        let id = RequestId::from(self.next_id);
        self.connection.sender.send(Message::Request(Request::new(id.clone(), method.to_string(), params))).unwrap();
        loop {
            match self.connection.receiver.recv_timeout(TIMEOUT).expect("the server answers") {
                Message::Response(response) if response.id == id => return response,
                Message::Request(request) => {
                    self.connection.sender.send(Message::Response(Response::new_ok(request.id, Value::Null))).unwrap();
                }
                _ => {}
            }
        }
    }

    /// Sends an LSP request and returns its result JSON.
    pub fn result(&mut self, method: &str, params: Value) -> Value {
        let response = self.request(method, params);
        assert!(response.error.is_none(), "{method} failed: {:?}", response.error);
        response.result.unwrap_or(Value::Null)
    }

    /// Sends an LSP notification.
    pub fn notify(&self, method: &str, params: Value) {
        self.connection.sender.send(Message::Notification(Notification::new(method.to_string(), params))).unwrap();
    }

    /// Waits for the server to finish its initial workspace index.
    fn wait_for_index(&self) {
        loop {
            match self.connection.receiver.recv_timeout(TIMEOUT).expect("the server indexes") {
                Message::Request(request) => {
                    self.connection.sender.send(Message::Response(Response::new_ok(request.id, Value::Null))).unwrap();
                }
                Message::Notification(notification)
                    if notification.method == "$/progress" && notification.params["value"]["kind"] == "end" =>
                {
                    return;
                }
                _ => {}
            }
        }
    }

    /// Opens a SAS document and returns the published diagnostics for it.
    pub fn open_sas(&self, path: &Path, version: i64, text: &str) -> (String, Vec<Value>) {
        let uri = Url::from_file_path(path).unwrap().to_string();
        self.notify(
            "textDocument/didOpen",
            json!({ "textDocument": { "uri": uri, "languageId": "sas", "version": version, "text": text } }),
        );
        let diagnostics = self.diagnostics(&uri);
        (uri, diagnostics)
    }

    /// Waits for the next `publishDiagnostics` notification for a URI.
    pub fn diagnostics(&self, uri: &str) -> Vec<Value> {
        loop {
            match self.connection.receiver.recv_timeout(TIMEOUT).expect("the server publishes diagnostics") {
                Message::Notification(notification)
                    if notification.method == "textDocument/publishDiagnostics"
                        && notification.params["uri"] == uri =>
                {
                    return notification.params["diagnostics"].as_array().cloned().unwrap_or_default();
                }
                Message::Request(request) => {
                    self.connection.sender.send(Message::Response(Response::new_ok(request.id, Value::Null))).unwrap();
                }
                _ => {}
            }
        }
    }

    /// Shuts down the LSP server cleanly.
    pub fn shutdown(mut self) {
        self.result("shutdown", Value::Null);
        self.notify("exit", Value::Null);
        if let Some(handle) = self.thread.take() {
            handle.join().unwrap().unwrap();
        }
    }
}
