//! Runs `sas-language-server --mcp` as a child process and checks the command line, the MCP protocol, the
//! errors, the cross-file results on the fixtures of the specification, the refresh from disk and the settings.
//! The expected values are written by hand from `docs/agent-mode/SPEC.md` and the text of the fixtures.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use lsp_types::Url;
use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(10);

const USAGE: &str = "\
Usage: sas-language-server [--stdio]
       sas-language-server --mcp [--root <dir>]... [--legacy-tools]
       sas-language-server check [--root <dir>]... [--format text|json] [--fail-on error|warning] [--include-info] [FILE]...
       sas-language-server check --hook claude|codex|copilot|antigravity [--root <dir>]...

Runs the SAS, DS2 and CASL language server on standard input and output, or checks files.

Options:
  --stdio         Speak the Language Server Protocol. This is the default.
  --mcp           Speak the Model Context Protocol and offer the features of the server as tools.
  --root <dir>    A workspace folder of the MCP server or of check. The default is the current directory.
  --legacy-tools  List the 25 sas_* tools of the MCP server in addition to its agent tools.
  check           Check files and exit with 0 without findings, 1 with findings and 2 when a file cannot be checked.
  --format        The output of check, text by default.
  --fail-on       The lowest severity that makes check exit with 1, warning by default.
  --include-info  Report information and hints too.
  --hook <agent>  Check the files that the hook input of an agent on standard input names.
  --version       Print the version.
  --help          Print this text.";

const MACROS: &str = "/* é😀 */ %macro Report(ds, n=5);
  proc print data=&ds(obs=&n); run;
%mend Report;
/* é😀 */ %let cutoff = 10;
%macro Wrapper;
  %report(sashelp.class)
%mend Wrapper;
";

const MAIN: &str = "/* Übersicht */ %include 'macros.sas';
/* é😀 */ %let x = 1;
data work.big;
  set sashelp.class;
  if age > &cutoff then do;
    flag = &x;
  end;
run;
/* é😀 */ %REPORT(work.big, n=3)
data bad;
  y = (1 + 2;
run;
";

/// The tools that `tools/list` lists without `--legacy-tools`.
const AGENT_TOOLS: [&str; 11] = [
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
    "macro_lookup",
];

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

/// The LSP method that the description of each tool names, in the order of `TOOLS`. `sas_diagnostics` has none.
const METHODS: [&str; 24] = [
    "textDocument/hover",
    "textDocument/completion",
    "textDocument/signatureHelp",
    "textDocument/definition",
    "textDocument/references",
    "textDocument/documentHighlight",
    "textDocument/documentSymbol",
    "textDocument/documentLink",
    "workspace/symbol",
    "textDocument/codeAction",
    "textDocument/formatting",
    "textDocument/rangeFormatting",
    "textDocument/onTypeFormatting",
    "textDocument/prepareRename",
    "textDocument/rename",
    "textDocument/foldingRange",
    "textDocument/selectionRange",
    "textDocument/prepareCallHierarchy",
    "callHierarchy/incomingCalls",
    "callHierarchy/outgoingCalls",
    "textDocument/inlayHint",
    "textDocument/semanticTokens/full",
    "textDocument/semanticTokens/full/delta",
    "textDocument/semanticTokens/range",
];

/// The position encodings of the tools, with the `encoding` argument and the index of the expected value in the
/// `[utf-16, utf-8]` pairs of the tests.
const ENCODINGS: [(&str, usize); 2] = [("utf-16", 0), ("utf-8", 1)];

/// A new empty directory in the temporary directory, named after the process and the test.
fn temporary_directory(name: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!("sas-mcp-behaviour-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    directory
}

/// A temporary directory that holds `macros.sas` and `main.sas` of the specification.
fn fixtures(name: &str) -> PathBuf {
    let root = temporary_directory(name);
    fs::write(root.join("macros.sas"), MACROS).unwrap();
    fs::write(root.join("main.sas"), MAIN).unwrap();
    root
}

/// The URI of a path as `Url::from_file_path` gives it.
fn uri(path: &Path) -> String {
    Url::from_file_path(path).unwrap().to_string()
}

/// The JSON of an LSP range.
fn range(start: (u32, u32), end: (u32, u32)) -> Value {
    json!({ "start": { "line": start.0, "character": start.1 }, "end": { "line": end.0, "character": end.1 } })
}

/// The JSON of an LSP location.
fn location(path: &Path, start: (u32, u32), end: (u32, u32)) -> Value {
    json!({ "uri": uri(path), "range": range(start, end) })
}

/// Runs the executable with arguments and an open standard input, and returns its exit status, standard output and
/// standard error. The test fails when the process does not exit within the timeout.
fn run_to_exit(arguments: &[&str], directory: Option<&Path>) -> (ExitStatus, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sas-language-server"));
    command.args(arguments).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    command.env_remove("SAS_LANGUAGE_SERVER_SETTINGS");
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    let mut child = command.spawn().unwrap();
    // Standard input stays open, so a process that reads it does not exit.
    let stdin = child.stdin.take();
    let status = wait_for_exit(&mut child).unwrap_or_else(|| {
        let _ = child.kill();
        panic!("sas-language-server {arguments:?} did not exit within {TIMEOUT:?} with standard input open");
    });
    drop(stdin);
    let mut stdout = String::new();
    child.stdout.take().unwrap().read_to_string(&mut stdout).unwrap();
    let mut stderr = String::new();
    child.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    (status, stdout, stderr)
}

/// Waits up to the timeout for a child to exit and returns its status, or None when it is still running.
fn wait_for_exit(child: &mut Child) -> Option<ExitStatus> {
    let started = Instant::now();
    while started.elapsed() < TIMEOUT {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        thread::sleep(Duration::from_millis(20));
    }
    None
}

/// An MCP server process with newline-delimited JSON-RPC on its standard input and output.
struct Mcp {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    stderr: Receiver<String>,
    next_id: i64,
}

impl Mcp {
    /// Starts `--mcp` with one `--root` per root.
    fn start(roots: &[&Path]) -> Mcp {
        Mcp::start_with(roots, &[], None)
    }

    /// Starts `--mcp` with roots, environment variables and an optional working directory. Without roots the
    /// command line has no `--root`.
    fn start_with(roots: &[&Path], environment: &[(&str, &str)], directory: Option<&Path>) -> Mcp {
        let mut arguments = vec!["--mcp".to_string()];
        for root in roots {
            arguments.push("--root".to_string());
            arguments.push(root.to_string_lossy().into_owned());
        }
        Mcp::spawn(&arguments, environment, directory)
    }

    fn spawn(arguments: &[String], environment: &[(&str, &str)], directory: Option<&Path>) -> Mcp {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sas-language-server"));
        command.args(arguments).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        command.env_remove("SAS_LANGUAGE_SERVER_SETTINGS");
        for (name, value) in environment {
            command.env(name, value);
        }
        if let Some(directory) = directory {
            command.current_dir(directory);
        }
        let mut child = command.spawn().unwrap();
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

    /// Writes one line to standard input.
    fn send_line(&mut self, line: &str) {
        self.send_bytes(line.as_bytes());
    }

    /// Writes bytes, which need not be UTF-8, and a line break to standard input.
    fn send_bytes(&mut self, bytes: &[u8]) {
        let stdin = self.stdin.as_mut().expect("standard input is open");
        stdin.write_all(bytes).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    }

    /// Writes one JSON value as a line.
    fn send(&mut self, message: &Value) {
        self.send_line(&serde_json::to_string(message).unwrap());
    }

    /// Reads the next line of standard output, checks that it is a JSON-RPC 2.0 response and returns it.
    fn receive(&mut self) -> Value {
        let line = match self.lines.recv_timeout(TIMEOUT) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => panic!("the server wrote no line within {TIMEOUT:?}"),
            Err(RecvTimeoutError::Disconnected) => {
                let status = wait_for_exit(&mut self.child);
                let stderr = self.stderr.recv_timeout(TIMEOUT).unwrap_or_default();
                panic!("the server closed standard output, exit status {status:?}, standard error:\n{stderr}")
            }
        };
        check_response_line(&line)
    }

    /// Sends a request with a new number ID and returns the response with that ID.
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let response = self.receive();
        assert_eq!(response["id"], id, "the response answers another request: {response}");
        response
    }

    /// Sends a request and returns its result, failing on an error response.
    fn result(&mut self, method: &str, params: Value) -> Value {
        let response = self.request(method, params);
        assert!(response.get("error").is_none(), "{method} failed: {response}");
        response["result"].clone()
    }

    /// Calls a tool with arguments written as JSON text, which can hold numbers that `serde_json` cannot, and returns
    /// the result of `tools/call`.
    fn call_text(&mut self, tool: &str, arguments: &str) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send_line(&format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{tool}","arguments":{arguments}}}}}"#
        ));
        let response = self.receive();
        assert_eq!(response["id"], id, "the response answers another request: {response}");
        assert!(response.get("error").is_none(), "{tool} failed: {response}");
        response["result"].clone()
    }

    /// Calls a tool and returns the result of `tools/call`.
    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.result("tools/call", json!({ "name": tool, "arguments": arguments }))
    }

    /// Calls a tool that succeeds and returns `structuredContent.result` after checking the shape of the result.
    fn ok(&mut self, tool: &str, arguments: Value) -> Value {
        let result = self.call(tool, arguments.clone());
        assert_eq!(result["isError"], false, "{tool} {arguments} failed: {result}");
        let structured = result["structuredContent"].as_object().expect("structuredContent is an object");
        assert_eq!(structured.len(), 1, "structuredContent has only the key result: {result}");
        let content = result["content"].as_array().expect("content is an array");
        assert_eq!(content.len(), 1, "content holds one item: {result}");
        assert_eq!(content[0]["type"], "text");
        let text: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).expect("the text is JSON");
        assert_eq!(text, result["structuredContent"], "the text equals structuredContent");
        structured["result"].clone()
    }

    /// Calls a tool that fails and returns the text of its result.
    fn error(&mut self, tool: &str, arguments: Value) -> String {
        let result = self.call(tool, arguments.clone());
        assert_eq!(result["isError"], true, "{tool} {arguments} did not fail: {result}");
        assert!(result.get("structuredContent").is_none(), "a failed call has no structuredContent: {result}");
        let content = result["content"].as_array().expect("content is an array");
        assert_eq!(content.len(), 1, "content holds one item: {result}");
        assert_eq!(content[0]["type"], "text");
        content[0]["text"].as_str().unwrap().to_string()
    }

    /// Closes standard input and expects exit code 0 within the timeout. Every line that the server wrote after the
    /// last response must also be a JSON-RPC response.
    fn finish(mut self) -> String {
        drop(self.stdin.take());
        let status = wait_for_exit(&mut self.child).unwrap_or_else(|| {
            let _ = self.child.kill();
            panic!("the server did not exit within {TIMEOUT:?} after standard input closed");
        });
        while let Ok(line) = self.lines.recv_timeout(Duration::from_millis(200)) {
            check_response_line(&line);
        }
        let stderr = self.stderr.recv_timeout(TIMEOUT).unwrap_or_default();
        assert_eq!(status.code(), Some(0), "exit status after standard input closed, standard error:\n{stderr}");
        stderr
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

/// Checks that a line of standard output is one JSON-RPC 2.0 response and returns it.
fn check_response_line(line: &str) -> Value {
    let message: Value =
        serde_json::from_str(line).unwrap_or_else(|error| panic!("standard output line is not JSON ({error}): {line}"));
    assert_eq!(message["jsonrpc"], "2.0", "{line}");
    assert!(message.get("id").is_some(), "a response has an id: {line}");
    assert!(message.get("method").is_none(), "the server sends no requests or notifications: {line}");
    assert_ne!(message.get("result").is_some(), message.get("error").is_some(), "result or error: {line}");
    message
}

/// The position arguments of a tool.
fn at(file: &Path, line: u32, character: u32, encoding: &str) -> Value {
    json!({ "file": file.to_string_lossy(), "line": line, "character": character, "encoding": encoding })
}

/// Adds keys to an object of arguments.
fn with(mut arguments: Value, extra: Value) -> Value {
    for (key, value) in extra.as_object().unwrap() {
        arguments[key] = value.clone();
    }
    arguments
}

// Command line, section 1 of the specification.

#[test]
fn prints_the_usage_text_for_help() {
    for flag in ["--help", "-h"] {
        let (status, stdout, _) = run_to_exit(&[flag], None);
        assert_eq!(status.code(), Some(0), "{flag}");
        assert_eq!(stdout.trim_end(), USAGE, "{flag}");
    }
    // The arguments are read in order, so --help after --mcp prints the usage text.
    let (status, stdout, _) = run_to_exit(&["--mcp", "--help"], None);
    assert_eq!(status.code(), Some(0));
    assert_eq!(stdout.trim_end(), USAGE);
}

#[test]
fn prints_the_version() {
    for flag in ["--version", "-V"] {
        let (status, stdout, _) = run_to_exit(&[flag], None);
        assert_eq!(status.code(), Some(0), "{flag}");
        assert_eq!(stdout.trim_end(), format!("sas-language-server {}", env!("CARGO_PKG_VERSION")), "{flag}");
    }
}

#[test]
fn rejects_invalid_argument_combinations_with_exit_code_2() {
    let root = temporary_directory("usage-errors");
    let file = root.join("file.sas");
    fs::write(&file, "%put hello;\n").unwrap();
    let missing = root.join("missing");
    let root_text = root.to_string_lossy().into_owned();
    let file_text = file.to_string_lossy().into_owned();
    let missing_text = missing.to_string_lossy().into_owned();
    let cases: [Vec<&str>; 8] = [
        vec!["--legacy-tools"],
        vec!["--root", &root_text],
        vec!["--stdio", "--root", &root_text],
        vec!["--mcp", "--stdio"],
        vec!["--stdio", "--mcp"],
        vec!["--mcp", "--root"],
        vec!["--mcp", "--root", &file_text],
        vec!["--mcp", "--root", &missing_text],
    ];
    for arguments in cases {
        let (status, stdout, stderr) = run_to_exit(&arguments, None);
        assert_eq!(status.code(), Some(2), "{arguments:?}");
        assert!(stdout.is_empty(), "{arguments:?} wrote to standard output: {stdout}");
        assert!(stderr.contains(USAGE), "{arguments:?} does not write the usage text to standard error: {stderr}");
    }
    // A usage error before --help ends the process first.
    let (status, _, stderr) = run_to_exit(&["--mcp", "--stdio", "--help"], None);
    assert_eq!(status.code(), Some(2));
    assert!(stderr.contains(USAGE));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn exits_with_code_0_when_standard_input_closes() {
    let root = temporary_directory("exit");
    let mcp = Mcp::start(&[&root]);
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn answers_the_request_in_progress_before_it_exits() {
    let root = fixtures("exit-after-request");
    let mut mcp = Mcp::start(&[&root]);
    mcp.send(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "sas_diagnostics", "arguments": { "file": "main.sas" } } }));
    drop(mcp.stdin.take());
    let response = mcp.receive();
    assert_eq!(response["id"], 1);
    assert_eq!(response["result"]["isError"], false, "{response}");
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

// Protocol, section 2 of the specification.

#[test]
fn negotiates_the_protocol_version() {
    let root = temporary_directory("initialize");
    let mut mcp = Mcp::start(&[&root]);
    for version in ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"] {
        let result = mcp.result(
            "initialize",
            json!({ "protocolVersion": version, "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } }),
        );
        assert_eq!(result["protocolVersion"], version);
    }
    for params in [
        json!({ "protocolVersion": "1999-01-01", "capabilities": {} }),
        json!({ "capabilities": {} }),
        json!({ "protocolVersion": 20250618, "capabilities": {} }),
    ] {
        let result = mcp.result("initialize", params.clone());
        assert_eq!(result["protocolVersion"], "2025-11-25", "{params}");
    }
    let result = mcp.result("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {} }));
    assert_eq!(result["serverInfo"], json!({ "name": "sas-language-server", "version": env!("CARGO_PKG_VERSION") }));
    assert_eq!(result["capabilities"], json!({ "tools": {} }));
    assert!(!result["instructions"].as_str().expect("instructions is a string").trim().is_empty());
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn echoes_ids_and_answers_ping() {
    let root = temporary_directory("ping");
    let mut mcp = Mcp::start(&[&root]);
    mcp.send_line(r#"{"jsonrpc":"2.0","id":"abc-1","method":"ping"}"#);
    assert_eq!(mcp.receive(), json!({ "jsonrpc": "2.0", "id": "abc-1", "result": {} }));
    mcp.send_line(r#"{"jsonrpc":"2.0","id":42,"method":"ping","params":{}}"#);
    assert_eq!(mcp.receive(), json!({ "jsonrpc": "2.0", "id": 42, "result": {} }));
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn answers_unknown_methods_with_method_not_found() {
    let root = temporary_directory("unknown-method");
    let mut mcp = Mcp::start(&[&root]);
    for method in ["server/discover", "resources/list", "prompts/list", "textDocument/hover"] {
        let response = mcp.request(method, json!({}));
        assert_eq!(response["error"]["code"], -32601, "{method}");
        assert_eq!(response["error"]["message"], format!("Method not found: {method}"));
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn answers_malformed_messages_with_json_rpc_errors() {
    let root = temporary_directory("malformed");
    let mut mcp = Mcp::start(&[&root]);

    mcp.send_line("{not json");
    let response = mcp.receive();
    assert_eq!(response["id"], Value::Null);
    assert_eq!(response["error"]["code"], -32700);

    mcp.send_line(r#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","id":2,"method":"ping"}]"#);
    let response = mcp.receive();
    assert_eq!(response["id"], Value::Null);
    assert_eq!(response["error"]["code"], -32600);

    mcp.send_line(r#"{"jsonrpc":"2.0","id":7}"#);
    let response = mcp.receive();
    assert_eq!(response["id"], 7);
    assert_eq!(response["error"]["code"], -32600);

    mcp.send_line(r#"{"jsonrpc":"2.0","id":8,"method":5}"#);
    let response = mcp.receive();
    assert_eq!(response["id"], 8);
    assert_eq!(response["error"]["code"], -32600);

    mcp.send_line(r#"{"jsonrpc":"1.0","id":"old","method":"ping"}"#);
    let response = mcp.receive();
    assert_eq!(response["id"], "old");
    assert_eq!(response["error"]["code"], -32600);

    mcp.send_line(r#"{"id":9,"method":"ping"}"#);
    let response = mcp.receive();
    assert_eq!(response["id"], 9);
    assert_eq!(response["error"]["code"], -32600);

    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn ignores_notifications_responses_and_blank_lines() {
    let root = temporary_directory("notifications");
    let mut mcp = Mcp::start(&[&root]);
    mcp.send_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    mcp.send_line(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}"#);
    mcp.send_line(r#"{"jsonrpc":"2.0","method":"some/unknownNotification"}"#);
    mcp.send_line(r#"{"jsonrpc":"2.0","id":99,"result":{}}"#);
    mcp.send_line(r#"{"jsonrpc":"2.0","id":98,"error":{"code":-1,"message":"no"}}"#);
    mcp.send_line("");
    mcp.send_line("   \t ");
    // A line that ends with a carriage return is parsed without it.
    mcp.send_line("{\"jsonrpc\":\"2.0\",\"id\":\"crlf\",\"method\":\"ping\"}\r");
    assert_eq!(mcp.receive(), json!({ "jsonrpc": "2.0", "id": "crlf", "result": {} }));
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn answers_requests_in_order() {
    let root = fixtures("order");
    let mut mcp = Mcp::start(&[&root]);
    let lines = [
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"sas_diagnostics","arguments":{"file":"main.sas"}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"server/discover"}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"sas_folding_ranges","arguments":{"file":"macros.sas"}}}"#,
    ];
    for line in lines {
        mcp.send_line(line);
    }
    for id in 1..=5 {
        assert_eq!(mcp.receive()["id"], id);
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn writes_only_json_rpc_to_standard_output_with_debug_logs() {
    let root = fixtures("debug-log");
    let mut mcp = Mcp::start_with(&[&root], &[("SAS_LANGUAGE_SERVER_LOG", "debug")], None);
    mcp.result("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {} }));
    mcp.send_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    mcp.result("tools/list", json!({}));
    for (encoding, _) in ENCODINGS {
        mcp.ok("sas_diagnostics", json!({ "file": "main.sas", "encoding": encoding }));
        mcp.ok("sas_definition", at(&root.join("main.sas"), 4, 13, encoding));
    }
    // finish checks every remaining line of standard output.
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn lists_the_11_tools_of_the_agent_surface() {
    let root = temporary_directory("agent-tools-list");
    let mut mcp = Mcp::start(&[&root]);
    let result = mcp.result("tools/list", json!({}));
    let tools = result["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    assert_eq!(names, AGENT_TOOLS);
    for tool in tools {
        assert_eq!(tool["annotations"]["readOnlyHint"], true, "{tool}");
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
        check_schema_keywords(tool["name"].as_str().unwrap(), &tool["inputSchema"]);
        assert!(tool["inputSchema"]["properties"].get("encoding").is_none(), "{tool}");
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn lists_the_25_tools_with_the_legacy_flag() {
    let root = temporary_directory("tools-list");
    let arguments = ["--mcp", "--legacy-tools", "--root", &root.to_string_lossy()].map(str::to_string);
    let mut mcp = Mcp::spawn(&arguments, &[], None);
    // tools/list is answered without initialize, and a cursor is ignored.
    let result = mcp.result("tools/list", json!({ "cursor": "anything" }));
    assert!(result.get("nextCursor").is_none(), "{result}");
    let tools = result["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    assert_eq!(names, AGENT_TOOLS.iter().chain(&TOOLS).copied().collect::<Vec<_>>());
    let tools = &tools[AGENT_TOOLS.len()..];
    for (index, tool) in tools.iter().enumerate() {
        let name = TOOLS[index];
        assert!(!tool["title"].as_str().expect("title").trim().is_empty(), "{name}");
        let description = tool["description"].as_str().expect("description");
        assert!(!description.trim().is_empty(), "{name}");
        if let Some(method) = METHODS.get(index) {
            assert!(description.contains(method), "the description of {name} does not name {method}");
        }
        assert_eq!(tool["annotations"]["readOnlyHint"], true, "{name}");
        assert!(tool.get("outputSchema").is_none(), "{name} has an outputSchema");
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object", "{name}");
        check_schema_keywords(name, schema);
        let encoding = &schema["properties"]["encoding"];
        assert_eq!(encoding["enum"], json!(["utf-16", "utf-8"]), "{name}");
        assert_eq!(encoding["default"], "utf-16", "{name}");
        assert!(!required(schema).contains(&"encoding".to_string()), "{name} requires encoding");
    }

    // The semantic token tools list the token types and then the token modifiers of the legend in src/semantic.rs.
    let types = "keyword,function,method,macro,variable,parameter,property,string,number,comment,operator,type,namespace,enumMember,label";
    let modifiers = "declaration,defaultLibrary,readonly";
    for name in ["sas_semantic_tokens", "sas_semantic_tokens_delta", "sas_semantic_tokens_range"] {
        let description = tools.iter().find(|tool| tool["name"] == name).unwrap()["description"].as_str().unwrap();
        // The lists are compared with or without a space after each comma.
        let compact = description.replace(", ", ",");
        let types_at =
            compact.find(types).unwrap_or_else(|| panic!("{name} does not list the token types: {description}"));
        let modifiers_at = compact
            .find(modifiers)
            .unwrap_or_else(|| panic!("{name} does not list the token modifiers: {description}"));
        assert!(types_at < modifiers_at, "{name} lists the modifiers before the types: {description}");
    }

    let schema_of = |name: &str| tools.iter().find(|tool| tool["name"] == name).unwrap()["inputSchema"].clone();
    let sorted = |mut names: Vec<&str>| {
        names.sort_unstable();
        names.into_iter().map(String::from).collect::<Vec<_>>()
    };
    let position = ["file", "line", "character"];
    for name in ["sas_hover", "sas_definition", "sas_prepare_rename", "sas_selection_ranges"] {
        assert_eq!(sorted_required(&schema_of(name)), sorted(position.to_vec()), "{name}");
    }
    let hover = schema_of("sas_hover");
    for key in ["line", "character"] {
        assert_eq!(hover["properties"][key]["type"], "integer");
        assert_eq!(hover["properties"][key]["minimum"], 0);
    }
    assert_eq!(hover["properties"]["file"]["type"], "string");
    assert_eq!(sorted_required(&schema_of("sas_rename")), sorted(vec!["file", "line", "character", "new_name"]));
    assert_eq!(schema_of("sas_references")["properties"]["include_declaration"]["default"], true);
    assert_eq!(sorted_required(&schema_of("sas_document_symbols")), sorted(vec!["file"]));
    assert_eq!(sorted_required(&schema_of("sas_diagnostics")), sorted(vec!["file"]));
    assert_eq!(schema_of("sas_workspace_symbols")["properties"]["query"]["default"], "");
    let format = schema_of("sas_format_document");
    assert_eq!(format["properties"]["tab_size"]["minimum"], 1);
    for name in ["sas_format_document", "sas_format_range", "sas_format_on_type"] {
        assert_eq!(schema_of(name)["properties"]["tab_size"]["maximum"], 64, "{name}");
    }
    assert_eq!(format["properties"]["tab_size"]["default"], 4);
    assert_eq!(format["properties"]["insert_spaces"]["default"], true);
    assert_eq!(schema_of("sas_format_on_type")["properties"]["ch"]["default"], ";");
    let range_arguments = vec!["file", "start_line", "start_character", "end_line", "end_character"];
    for name in ["sas_format_range", "sas_code_actions", "sas_inlay_hints", "sas_semantic_tokens_range"] {
        assert_eq!(sorted_required(&schema_of(name)), sorted(range_arguments.clone()), "{name}");
    }
    assert_eq!(schema_of("sas_code_actions")["properties"]["diagnostics"]["default"], json!([]));
    for name in ["sas_incoming_calls", "sas_outgoing_calls"] {
        assert_eq!(sorted_required(&schema_of(name)), sorted(vec!["item"]), "{name}");
    }
    assert_eq!(sorted_required(&schema_of("sas_semantic_tokens_delta")), sorted(vec!["file", "previous_result_id"]));
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

/// The `required` array of a schema.
fn required(schema: &Value) -> Vec<String> {
    schema["required"]
        .as_array()
        .map(|names| names.iter().map(|name| name.as_str().unwrap().to_string()).collect())
        .unwrap_or_default()
}

fn sorted_required(schema: &Value) -> Vec<String> {
    let mut names = required(schema);
    names.sort_unstable();
    names
}

/// Fails when a schema or a nested schema uses a keyword outside the list of section 2.4.
fn check_schema_keywords(tool: &str, schema: &Value) {
    const KEYWORDS: [&str; 9] =
        ["type", "properties", "required", "items", "enum", "minimum", "maximum", "default", "description"];
    let Some(object) = schema.as_object() else { return };
    for (key, value) in object {
        assert!(KEYWORDS.contains(&key.as_str()), "{tool} uses the schema keyword {key}");
        match key.as_str() {
            "properties" => {
                for property in value.as_object().expect("properties is an object").values() {
                    check_schema_keywords(tool, property);
                }
            }
            "items" => check_schema_keywords(tool, value),
            _ => {}
        }
    }
}

// Errors, sections 2.5 and 6 of the specification.

#[test]
fn answers_invalid_tool_calls_with_protocol_errors() {
    let root = fixtures("protocol-errors");
    let mut mcp = Mcp::start(&[&root]);
    let response = mcp.request("tools/call", json!({ "name": "sas_nope", "arguments": {} }));
    assert_eq!(response["error"]["code"], -32602);
    assert_eq!(response["error"]["message"], "Unknown tool: sas_nope");

    for params in [
        json!([]),
        json!("sas_hover"),
        json!({ "arguments": {} }),
        json!({ "name": 4, "arguments": {} }),
        json!({ "name": "sas_diagnostics", "arguments": "main.sas" }),
        json!({ "name": "sas_diagnostics", "arguments": ["main.sas"] }),
    ] {
        let response = mcp.request("tools/call", params.clone());
        assert_eq!(response["error"]["code"], -32602, "{params}");
        let message = response["error"]["message"].as_str().unwrap();
        assert!(message.starts_with("Invalid params"), "{params}: {message}");
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reports_invalid_arguments_as_tool_errors() {
    let root = fixtures("argument-errors");
    let main = root.join("main.sas");
    let mut mcp = Mcp::start(&[&root]);
    let file = main.to_string_lossy().into_owned();

    let missing = [
        ("sas_hover", json!({ "line": 0, "character": 0 }), "file"),
        ("sas_hover", json!({ "file": file, "character": 0 }), "line"),
        ("sas_hover", json!({ "file": file, "line": 0 }), "character"),
        ("sas_rename", json!({ "file": file, "line": 8, "character": 12 }), "new_name"),
        ("sas_incoming_calls", json!({}), "item"),
        ("sas_semantic_tokens_delta", json!({ "file": file }), "previous_result_id"),
        (
            "sas_format_range",
            json!({ "file": file, "start_line": 0, "start_character": 0, "end_line": 1 }),
            "end_character",
        ),
        ("sas_diagnostics", json!({}), "file"),
    ];
    for (tool, arguments, argument) in missing {
        let text = mcp.error(tool, arguments);
        assert!(text.starts_with(&format!("Invalid arguments: `{argument}`")), "{tool}: {text}");
        assert!(text.contains("is required"), "{tool}: {text}");
    }

    let wrong = [
        ("sas_hover", json!({ "file": file, "line": "3", "character": 0 }), "line"),
        ("sas_hover", json!({ "file": file, "line": -1, "character": 0 }), "line"),
        ("sas_hover", json!({ "file": file, "line": 0, "character": 1.5 }), "character"),
        ("sas_hover", json!({ "file": 7, "line": 0, "character": 0 }), "file"),
        (
            "sas_references",
            json!({ "file": file, "line": 8, "character": 12, "include_declaration": "yes" }),
            "include_declaration",
        ),
        ("sas_format_document", json!({ "file": file, "tab_size": 0 }), "tab_size"),
        ("sas_format_document", json!({ "file": file, "insert_spaces": 1 }), "insert_spaces"),
        ("sas_workspace_symbols", json!({ "query": 5 }), "query"),
        ("sas_incoming_calls", json!({ "item": "report" }), "item"),
        (
            "sas_code_actions",
            json!({ "file": file, "start_line": 0, "start_character": 0, "end_line": 0, "end_character": 1, "diagnostics": {} }),
            "diagnostics",
        ),
    ];
    for (tool, arguments, argument) in wrong {
        let text = mcp.error(tool, arguments.clone());
        assert!(text.starts_with(&format!("Invalid arguments: `{argument}`")), "{tool} {arguments}: {text}");
    }

    for encoding in [json!("utf-32"), json!("UTF8"), json!(16)] {
        let text = mcp.error("sas_hover", with(at(&main, 0, 0, "utf-16"), json!({ "encoding": encoding })));
        assert!(text.starts_with("Invalid arguments: `encoding`"), "{text}");
        assert!(text.contains("utf-16") && text.contains("utf-8"), "{text}");
    }

    // Unknown arguments are ignored.
    mcp.ok("sas_hover", with(at(&main, 8, 12, "utf-16"), json!({ "unknown": true })));
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reports_missing_files_and_positions_outside_the_document() {
    let root = fixtures("file-errors");
    let main = root.join("main.sas");
    fs::create_dir_all(root.join("folder.sas")).unwrap();
    fs::write(root.join("one.sas"), "%let a = 1;\n").unwrap();
    let mut mcp = Mcp::start(&[&root]);

    let missing = root.join("missing.sas");
    let text = mcp.error("sas_diagnostics", json!({ "file": missing.to_string_lossy() }));
    assert!(text.starts_with(&format!("File not found: {}", missing.display())), "{text}");
    let text = mcp.error("sas_hover", at(&missing, 0, 0, "utf-16"));
    assert!(text.starts_with(&format!("File not found: {}", missing.display())), "{text}");
    // A relative file is reported with its absolute path.
    let text = mcp.error("sas_document_symbols", json!({ "file": "missing.sas" }));
    assert!(text.starts_with(&format!("File not found: {}", missing.display())), "{text}");
    let folder = root.join("folder.sas");
    let text = mcp.error("sas_document_symbols", json!({ "file": folder.to_string_lossy() }));
    assert!(text.starts_with(&format!("File not found: {}", folder.display())), "{text}");

    for (encoding, _) in ENCODINGS {
        // main.sas has 13 lines, so line 12 after the final line break is valid and line 13 is not.
        mcp.ok("sas_hover", at(&main, 12, 0, encoding));
        let text = mcp.error("sas_hover", at(&main, 20, 0, encoding));
        assert!(text.starts_with("Position outside the document: "), "{text}");
        assert!(text.contains("20") && text.contains("13"), "{text}");
        let text = mcp.error("sas_hover", at(&main, 13, 0, encoding));
        assert!(text.starts_with("Position outside the document: "), "{text}");
        // A character beyond the end of its line is clamped.
        mcp.ok("sas_hover", at(&main, 0, 999, encoding));
        mcp.ok("sas_definition", at(&main, 2, 500, encoding));

        let range = |start_line: u32, end_line: u32| json!({ "file": main.to_string_lossy(), "start_line": start_line, "start_character": 0, "end_line": end_line, "end_character": 0, "encoding": encoding });
        let text = mcp.error("sas_format_range", range(0, 20));
        assert!(text.starts_with("Position outside the document: ") && text.contains("20"), "{text}");
        let text = mcp.error("sas_inlay_hints", range(17, 18));
        assert!(text.starts_with("Position outside the document: "), "{text}");
        assert!((text.contains("17") || text.contains("18")) && text.contains("13"), "{text}");
        mcp.ok("sas_inlay_hints", range(0, 12));
    }

    // The text "%let a = 1;\n" has 2 lines, so line 1 is valid and line 3 is not.
    let one = root.join("one.sas");
    mcp.ok("sas_hover", at(&one, 1, 0, "utf-16"));
    let text = mcp.error("sas_hover", at(&one, 3, 0, "utf-16"));
    assert!(text.starts_with("Position outside the document: "), "{text}");
    assert!(text.contains('3') && text.contains('2'), "{text}");
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reports_lsp_errors_as_tool_errors() {
    let root = fixtures("lsp-errors");
    let main = root.join("main.sas");
    let mut mcp = Mcp::start(&[&root]);
    for (encoding, _) in ENCODINGS {
        // Line 3 of main.sas starts with white space before `set`.
        assert_eq!(mcp.error("sas_prepare_rename", at(&main, 3, 0, encoding)), "There is no symbol at the cursor.");
        let text = mcp.error("sas_rename", with(at(&main, 3, 0, encoding), json!({ "new_name": "Summary" })));
        assert_eq!(text, "There is no symbol at the cursor.");
    }
    let text = mcp.error("sas_rename", with(at(&main, 8, 12, "utf-16"), json!({ "new_name": "1bad" })));
    assert!(!text.is_empty());
    let text = mcp.error("sas_rename", with(at(&main, 8, 15, "utf-8"), json!({ "new_name": "1bad" })));
    assert!(!text.is_empty());
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

// Cross-file results on the fixtures, section 7.1 of the specification. Each pair holds the UTF-16 value and the
// UTF-8 value. `/* é😀 */ ` is 10 UTF-16 code units and 13 bytes, and `/* Übersicht */ ` is 16 code units and 17
// bytes.

#[test]
fn resolves_definitions_across_files_in_both_encodings() {
    let root = fixtures("definition");
    let main = root.join("main.sas");
    let macros = root.join("macros.sas");
    let mut mcp = Mcp::start(&[&root]);
    for (encoding, index) in ENCODINGS {
        // %REPORT in main.sas resolves to the name of `%macro Report` in macros.sas.
        let report_column = [12, 15][index];
        let definition = mcp.ok("sas_definition", at(&main, 8, report_column, encoding));
        let name = [(17, 23), (20, 26)][index];
        assert_eq!(definition, json!([location(&macros, (0, name.0), (0, name.1))]), "{encoding}");

        // %report in macros.sas, on an ASCII line, resolves to the same definition.
        let definition = mcp.ok("sas_definition", at(&macros, 5, 5, encoding));
        assert_eq!(definition, json!([location(&macros, (0, name.0), (0, name.1))]), "{encoding}");

        // &cutoff in main.sas resolves to the %let of macros.sas.
        let definition = mcp.ok("sas_definition", at(&main, 4, 13, encoding));
        let cutoff = [(15, 21), (18, 24)][index];
        assert_eq!(definition, json!([location(&macros, (3, cutoff.0), (3, cutoff.1))]), "{encoding}");

        // x of %let x in main.sas resolves to itself.
        let x = [15, 18][index];
        let definition = mcp.ok("sas_definition", at(&main, 1, x, encoding));
        let definition = definition.as_array().expect("one location");
        assert_eq!(definition.len(), 1, "{encoding}");
        assert_eq!(definition[0]["uri"], uri(&main));
        assert_eq!(definition[0]["range"]["start"], json!({ "line": 1, "character": x }), "{encoding}");
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn finds_references_across_files_in_both_encodings() {
    let root = fixtures("references");
    let main = root.join("main.sas");
    let macros = root.join("macros.sas");
    let mut mcp = Mcp::start(&[&root]);
    for (encoding, index) in ENCODINGS {
        let name = [(17, 23), (20, 26)][index];
        // `%REPORT` starts after the prefix, so its name is at 11 to 17 in UTF-16 and 14 to 20 in UTF-8.
        let call = [(11, 17), (14, 20)][index];
        let expected = json!([
            location(&macros, (0, name.0), (0, name.1)),
            location(&macros, (2, 6), (2, 12)),
            location(&macros, (5, 3), (5, 9)),
            location(&main, (8, call.0), (8, call.1)),
        ]);
        let column = [12, 15][index];
        let references =
            mcp.ok("sas_references", with(at(&main, 8, column, encoding), json!({ "include_declaration": true })));
        assert_eq!(references, expected, "{encoding}");
        // include_declaration is true by default.
        assert_eq!(mcp.ok("sas_references", at(&main, 8, column, encoding)), expected, "{encoding}");
        // The name after %mend in macros.sas is the same macro.
        let from_mend = mcp.ok("sas_references", at(&macros, 2, 8, encoding));
        assert_eq!(from_mend, expected, "{encoding}");

        let without =
            mcp.ok("sas_references", with(at(&main, 8, column, encoding), json!({ "include_declaration": false })));
        let without = without.as_array().unwrap();
        assert!(!without.contains(&location(&macros, (0, name.0), (0, name.1))), "{encoding}: {without:?}");
        assert!(without.contains(&location(&main, (8, call.0), (8, call.1))), "{encoding}: {without:?}");
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn renames_across_files_in_both_encodings() {
    let root = fixtures("rename");
    let main = root.join("main.sas");
    let macros = root.join("macros.sas");
    let mut mcp = Mcp::start(&[&root]);
    for (encoding, index) in ENCODINGS {
        let name = [(17, 23), (20, 26)][index];
        let call = [(11, 17), (14, 20)][index];
        let edit = |start: (u32, u32), end: (u32, u32)| json!({ "range": range(start, end), "newText": "Summary" });
        let column = [12, 15][index];
        let rename = mcp.ok("sas_rename", with(at(&main, 8, column, encoding), json!({ "new_name": "Summary" })));
        let changes = rename["changes"].as_object().expect("the edit has changes");
        assert_eq!(changes.len(), 2, "{encoding}: {rename}");
        let mut macro_edits = changes[&uri(&macros)].as_array().unwrap().clone();
        macro_edits.sort_by_key(|edit| edit["range"]["start"]["line"].as_u64());
        assert_eq!(
            macro_edits,
            vec![edit((0, name.0), (0, name.1)), edit((2, 6), (2, 12)), edit((5, 3), (5, 9))],
            "{encoding}"
        );
        assert_eq!(changes[&uri(&main)], json!([edit((8, call.0), (8, call.1))]), "{encoding}");

        // The lower case call in macros.sas renames the same four names.
        let rename = mcp.ok("sas_rename", with(at(&macros, 5, 4, encoding), json!({ "new_name": "Summary" })));
        let changes = rename["changes"].as_object().unwrap();
        assert_eq!(changes[&uri(&macros)].as_array().unwrap().len(), 3, "{encoding}");
        assert_eq!(changes[&uri(&main)].as_array().unwrap().len(), 1, "{encoding}");
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn answers_the_other_rows_of_the_fixture_table() {
    let root = fixtures("fixture-table");
    let main = root.join("main.sas");
    let macros = root.join("macros.sas");
    let mut mcp = Mcp::start(&[&root]);
    for (encoding, index) in ENCODINGS {
        let diagnostics = mcp.ok("sas_diagnostics", json!({ "file": main.to_string_lossy(), "encoding": encoding }));
        let list = diagnostics.as_array().unwrap();
        assert_eq!(list.len(), 1, "{encoding}: {diagnostics}");
        assert_eq!(list[0]["severity"], 1);
        assert_eq!(list[0]["range"]["start"], json!({ "line": 10, "character": 12 }), "{encoding}");
        assert_eq!(mcp.ok("sas_diagnostics", json!({ "file": "macros.sas", "encoding": encoding })), json!([]));

        let diagnostic_range = &list[0]["range"];
        let actions = mcp.ok(
            "sas_code_actions",
            json!({
                "file": "main.sas",
                "start_line": diagnostic_range["start"]["line"],
                "start_character": diagnostic_range["start"]["character"],
                "end_line": diagnostic_range["end"]["line"],
                "end_character": diagnostic_range["end"]["character"],
                "diagnostics": diagnostics,
                "encoding": encoding,
            }),
        );
        assert_eq!(actions[0]["title"], "Insert `)`", "{encoding}: {actions}");

        let links = mcp.ok("sas_document_links", json!({ "file": "main.sas", "encoding": encoding }));
        let links = links.as_array().unwrap();
        assert_eq!(links.len(), 1, "{encoding}");
        let link = [(26, 36), (27, 37)][index];
        assert_eq!(links[0]["range"], range((0, link.0), (0, link.1)), "{encoding}");
        assert_eq!(links[0]["target"], uri(&macros));

        let hints = mcp.ok(
            "sas_inlay_hints",
            json!({ "file": "main.sas", "start_line": 0, "start_character": 0, "end_line": 12, "end_character": 0, "encoding": encoding }),
        );
        let hint = [18, 21][index];
        assert!(
            hints
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["label"] == "ds:" && item["position"] == json!({ "line": 8, "character": hint })),
            "{encoding}: {hints}"
        );

        let column = [12, 15][index];
        let items = mcp.ok("sas_prepare_call_hierarchy", at(&main, 8, column, encoding));
        let items = items.as_array().unwrap();
        assert_eq!(items.len(), 1, "{encoding}");
        assert_eq!(items[0]["name"], "%Report");
        assert_eq!(items[0]["uri"], uri(&macros));
        let incoming = mcp.ok("sas_incoming_calls", json!({ "item": items[0], "encoding": encoding }));
        let incoming = incoming.as_array().unwrap();
        assert_eq!(incoming.len(), 2, "{encoding}: {incoming:?}");
        let wrapper = incoming.iter().find(|call| call["from"]["name"] == "%Wrapper").expect("a call from %Wrapper");
        assert_eq!(wrapper["from"]["uri"], uri(&macros));
        assert_eq!(wrapper["fromRanges"], json!([range((5, 3), (5, 9))]), "{encoding}");
        assert!(incoming.iter().any(|call| call["from"]["name"] == "main.sas"), "{encoding}: {incoming:?}");
        let outgoing = mcp.ok("sas_outgoing_calls", json!({ "item": wrapper["from"], "encoding": encoding }));
        let outgoing = outgoing.as_array().unwrap();
        assert_eq!(outgoing.len(), 1, "{encoding}");
        assert_eq!(outgoing[0]["to"]["name"], "%Report");

        let symbols = mcp.ok("sas_workspace_symbols", json!({ "query": "REPORT", "encoding": encoding }));
        assert!(symbols.as_array().unwrap().iter().any(|symbol| symbol["name"] == "%Report"), "{symbols}");

        let folds = mcp.ok("sas_folding_ranges", json!({ "file": "main.sas", "encoding": encoding }));
        assert!(!folds.as_array().unwrap().is_empty());
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn numbers_semantic_token_results_per_encoding() {
    let root = fixtures("semantic-tokens");
    let main = root.join("main.sas");
    let mut mcp = Mcp::start(&[&root]);
    for (encoding, _) in ENCODINGS {
        // The counter of each encoding starts at 1 and grows by one for every full or delta result.
        let full = mcp.ok("sas_semantic_tokens", json!({ "file": main.to_string_lossy(), "encoding": encoding }));
        assert_eq!(full["resultId"], "1", "{encoding}");
        assert!(!full["data"].as_array().unwrap().is_empty());
        let delta = mcp.ok(
            "sas_semantic_tokens_delta",
            json!({ "file": main.to_string_lossy(), "previous_result_id": "1", "encoding": encoding }),
        );
        assert_eq!(delta["resultId"], "2", "{encoding}");
        assert_eq!(delta["edits"], json!([]), "{encoding}");
        // An ID that is not the last one gives the full tokens.
        let stale = mcp.ok(
            "sas_semantic_tokens_delta",
            json!({ "file": main.to_string_lossy(), "previous_result_id": "1", "encoding": encoding }),
        );
        assert_eq!(stale["resultId"], "3", "{encoding}");
        assert_eq!(stale["data"], full["data"], "{encoding}");
        // The range result has no ID and does not move the counter.
        mcp.ok(
            "sas_semantic_tokens_range",
            json!({ "file": "main.sas", "start_line": 0, "start_character": 0, "end_line": 5, "end_character": 0, "encoding": encoding }),
        );
        let next = mcp.ok("sas_semantic_tokens", json!({ "file": "main.sas", "encoding": encoding }));
        assert_eq!(next["resultId"], "4", "{encoding}");
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

// Files and refresh, section 4 of the specification.

#[test]
fn accepts_relative_paths_and_file_uris() {
    let root = fixtures("file-forms");
    let main = root.join("main.sas");
    let mut mcp = Mcp::start(&[&root]);
    for (encoding, index) in ENCODINGS {
        let column = [12, 15][index];
        let absolute = mcp.ok("sas_definition", at(&main, 8, column, encoding));
        let relative = mcp
            .ok("sas_definition", json!({ "file": "main.sas", "line": 8, "character": column, "encoding": encoding }));
        let from_uri = mcp
            .ok("sas_definition", json!({ "file": uri(&main), "line": 8, "character": column, "encoding": encoding }));
        assert_eq!(relative, absolute, "{encoding}");
        assert_eq!(from_uri, absolute, "{encoding}");
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn uses_the_current_directory_as_the_root() {
    let root = fixtures("current-directory");
    for arguments in [vec!["--mcp".to_string()], vec!["--mcp".to_string(), "--root".to_string(), ".".to_string()]] {
        let mut mcp = Mcp::spawn(&arguments, &[], Some(&root));
        let definition = mcp.ok("sas_definition", json!({ "file": "main.sas", "line": 8, "character": 12 }));
        let target = definition[0]["uri"].as_str().unwrap_or_default();
        assert!(target.ends_with("/macros.sas"), "{arguments:?}: {definition}");
        assert_eq!(definition[0]["range"], range((0, 17), (0, 23)), "{arguments:?}");
        mcp.finish();
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reads_every_root_and_joins_relative_files_to_the_first() {
    let first = fixtures("roots-first");
    let second = temporary_directory("roots-second");
    fs::write(second.join("library.sas"), "%macro Helper;\n%mend Helper;\n").unwrap();
    fs::write(first.join("uses.sas"), "%helper\n").unwrap();
    let mut mcp = Mcp::start(&[&first, &second]);
    let definition = mcp.ok("sas_definition", json!({ "file": "uses.sas", "line": 0, "character": 2 }));
    // `%macro ` is 7 characters, so Helper is at 7 to 13.
    assert_eq!(definition, json!([location(&second.join("library.sas"), (0, 7), (0, 13))]));
    mcp.finish();
    fs::remove_dir_all(first).unwrap();
    fs::remove_dir_all(second).unwrap();
}

#[test]
fn sees_an_edit_on_disk_in_another_file() {
    let root = fixtures("refresh-closed");
    let main = root.join("main.sas");
    let macros = root.join("macros.sas");
    let mut mcp = Mcp::start(&[&root]);
    for (encoding, index) in ENCODINGS {
        let name = [(17, 23), (20, 26)][index];
        let column = [12, 15][index];
        fs::write(&macros, MACROS).unwrap();
        let before = mcp.ok("sas_definition", at(&main, 8, column, encoding));
        assert_eq!(before, json!([location(&macros, (0, name.0), (0, name.1))]), "{encoding}");
        fs::write(&macros, format!("* moved;\n{MACROS}")).unwrap();
        let after = mcp.ok("sas_definition", at(&main, 8, column, encoding));
        assert_eq!(after, json!([location(&macros, (1, name.0), (1, name.1))]), "{encoding}");
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn sees_an_edit_on_disk_in_an_open_document() {
    let root = fixtures("refresh-open");
    let main = root.join("main.sas");
    let macros = root.join("macros.sas");
    let mut mcp = Mcp::start(&[&root]);
    for (encoding, index) in ENCODINGS {
        let name = [(17, 23), (20, 26)][index];
        let column = [12, 15][index];
        fs::write(&macros, MACROS).unwrap();
        mcp.ok("sas_document_symbols", json!({ "file": "macros.sas", "encoding": encoding }));
        let before = mcp.ok("sas_definition", at(&main, 8, column, encoding));
        assert_eq!(before, json!([location(&macros, (0, name.0), (0, name.1))]), "{encoding}");
        fs::write(&macros, format!("* moved;\n{MACROS}")).unwrap();
        let after = mcp.ok("sas_definition", at(&main, 8, column, encoding));
        assert_eq!(after, json!([location(&macros, (1, name.0), (1, name.1))]), "{encoding}");
        // An edit of the file of the call itself is also seen.
        fs::write(&macros, MACROS).unwrap();
        let symbols = mcp.ok("sas_document_symbols", json!({ "file": "macros.sas", "encoding": encoding }));
        assert!(!symbols.to_string().to_lowercase().contains("appended"));
        fs::write(&macros, format!("{MACROS}%macro Appended;\n%mend Appended;\n")).unwrap();
        let symbols = mcp.ok("sas_document_symbols", json!({ "file": "macros.sas", "encoding": encoding }));
        assert!(symbols.to_string().to_lowercase().contains("appended"), "{encoding}: {symbols}");
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn sees_a_new_file_and_a_deleted_file() {
    let root = fixtures("refresh-new");
    let main = root.join("main.sas");
    let extra = root.join("extra.sas");
    let mut mcp = Mcp::start(&[&root]);
    let references = mcp.ok("sas_references", at(&main, 8, 12, "utf-16"));
    assert_eq!(references.as_array().unwrap().len(), 4);
    fs::write(&extra, "%report(x)\n").unwrap();
    let references = mcp.ok("sas_references", at(&main, 8, 12, "utf-16"));
    assert!(references.as_array().unwrap().contains(&location(&extra, (0, 1), (0, 7))), "{references}");
    assert_eq!(references.as_array().unwrap().len(), 5, "{references}");

    // A deleted open document is closed, so its definition disappears and a call on it reports the missing file.
    mcp.ok("sas_document_symbols", json!({ "file": "macros.sas" }));
    fs::remove_file(root.join("macros.sas")).unwrap();
    assert_eq!(mcp.ok("sas_definition", at(&main, 8, 12, "utf-16")), Value::Null);
    let text = mcp.error("sas_document_symbols", json!({ "file": "macros.sas" }));
    assert!(text.starts_with("File not found: "), "{text}");
    let references = mcp.ok("sas_references", at(&extra, 0, 3, "utf-16"));
    assert!(!references.to_string().contains("macros.sas"), "{references}");
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

/// Makes `link` in a directory a junction, or a symbolic link on other systems, that points to another directory.
fn link_directory(link: &Path, target: &Path) {
    #[cfg(windows)]
    {
        let status =
            Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).stdout(Stdio::null()).status();
        assert!(status.unwrap().success(), "mklink failed");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[test]
fn refuses_every_path_outside_the_roots() {
    let root = fixtures("outside-root");
    let outside = temporary_directory("outside-root-other");
    let name = outside.file_name().unwrap().to_string_lossy().into_owned();
    let existing = outside.join("main.sas");
    fs::write(&existing, "%macro Secret;\n%mend Secret;\n").unwrap();
    link_directory(&root.join("link"), &outside);
    // Each entry is a path of an existing file and one of a file that does not exist.
    let paths = [
        existing.to_string_lossy().into_owned(),
        outside.join("missing.sas").to_string_lossy().into_owned(),
        format!("../{name}/main.sas"),
        format!("../{name}/missing.sas"),
        uri(&existing),
        uri(&outside.join("missing.sas")),
        format!("{}/%2e%2e/{name}/main.sas", uri(&root)),
        format!("{}/%2e%2e/{name}/missing.sas", uri(&root)),
        "link/main.sas".to_string(),
        "link/missing.sas".to_string(),
    ];
    let mut mcp = Mcp::start(&[&root]);
    for path in &paths {
        let at = json!({ "file": path, "line": 1, "column": 1 });
        let calls = [
            ("validate_sas", json!({ "file": path })),
            ("validate_sas", json!({ "code": "data a; run;", "context_file": path })),
            ("diagnose", json!({ "file": path })),
            ("outline", json!({ "file": path })),
            ("references", at.clone()),
            ("explain_at", at.clone()),
            ("find_symbol", at),
            ("sas_document_symbols", json!({ "file": path })),
            ("sas_diagnostics", json!({ "file": path })),
        ];
        for (tool, arguments) in calls {
            assert_eq!(mcp.error(tool, arguments), format!("Path is outside the workspace roots: {path}"), "{tool}");
        }
    }
    // The URI of a call hierarchy item is confined too.
    for path in [&existing, &outside.join("missing.sas"), &root.join("link").join("main.sas")] {
        let item = json!({
            "name": "%Secret", "kind": 12, "uri": uri(path),
            "range": range((0, 0), (0, 1)), "selectionRange": range((0, 0), (0, 1)),
        });
        for tool in ["sas_incoming_calls", "sas_outgoing_calls"] {
            let message = mcp.error(tool, json!({ "item": item.clone() }));
            assert_eq!(message, format!("Path is outside the workspace roots: {}", uri(path)), "{tool}");
        }
    }
    // Nothing of the outside directory is indexed, also not through the link.
    let symbols = mcp.ok("sas_workspace_symbols", json!({ "query": "Secret" }));
    assert_eq!(symbols, json!([]));
    let diagnosed = mcp.ok("diagnose", json!({}));
    assert!(!diagnosed.to_string().contains("link"), "{diagnosed}");
    mcp.finish();
    // The link goes first, so that removing the root does not reach the files that it points to.
    fs::remove_dir(root.join("link")).or_else(|_| fs::remove_file(root.join("link"))).unwrap();
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn changes_no_file_on_disk() {
    let root = fixtures("no-writes");
    let main = root.join("main.sas");
    let macros = root.join("macros.sas");
    let listing = |root: &Path| {
        let mut names: Vec<String> = fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort_unstable();
        names
    };
    let snapshot = |paths: &[&Path]| -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
        paths
            .iter()
            .map(|path| {
                (path.to_path_buf(), (fs::read(path).unwrap(), fs::metadata(path).unwrap().modified().unwrap()))
            })
            .collect()
    };
    let files_before = snapshot(&[&main, &macros]);
    let listing_before = listing(&root);

    let mut mcp = Mcp::start(&[&root]);
    for (encoding, index) in ENCODINGS {
        let column = [12, 15][index];
        let position = at(&main, 8, column, encoding);
        let file = json!({ "file": "main.sas", "encoding": encoding });
        let whole = json!({ "file": "main.sas", "start_line": 0, "start_character": 0, "end_line": 12, "end_character": 0, "encoding": encoding });
        mcp.ok("sas_hover", position.clone());
        mcp.ok("sas_completion", position.clone());
        mcp.ok("sas_signature_help", with(at(&main, 8, column + 8, encoding), json!({})));
        mcp.ok("sas_definition", position.clone());
        mcp.ok("sas_references", position.clone());
        mcp.ok("sas_document_highlight", position.clone());
        mcp.ok("sas_document_symbols", file.clone());
        mcp.ok("sas_document_links", file.clone());
        mcp.ok("sas_workspace_symbols", json!({ "query": "report", "encoding": encoding }));
        let diagnostics = mcp.ok("sas_diagnostics", file.clone());
        mcp.ok("sas_code_actions", with(whole.clone(), json!({ "diagnostics": diagnostics })));
        mcp.ok("sas_format_document", with(file.clone(), json!({ "tab_size": 2, "insert_spaces": true })));
        mcp.ok("sas_format_range", whole.clone());
        mcp.ok("sas_format_on_type", with(at(&main, 3, 20, encoding), json!({ "ch": ";" })));
        mcp.ok("sas_prepare_rename", position.clone());
        mcp.ok("sas_rename", with(position.clone(), json!({ "new_name": "Summary" })));
        mcp.ok("sas_folding_ranges", file.clone());
        mcp.ok("sas_selection_ranges", position.clone());
        let items = mcp.ok("sas_prepare_call_hierarchy", position.clone());
        mcp.ok("sas_incoming_calls", json!({ "item": items[0], "encoding": encoding }));
        mcp.ok("sas_outgoing_calls", json!({ "item": items[0], "encoding": encoding }));
        mcp.ok("sas_inlay_hints", whole.clone());
        let tokens = mcp.ok("sas_semantic_tokens", file.clone());
        mcp.ok("sas_semantic_tokens_delta", with(file.clone(), json!({ "previous_result_id": tokens["resultId"] })));
        mcp.ok("sas_semantic_tokens_range", whole.clone());
        mcp.ok("sas_rename", with(at(&macros, 5, 4, encoding), json!({ "new_name": "Other" })));
        mcp.ok("sas_format_document", json!({ "file": "macros.sas", "encoding": encoding }));
    }
    mcp.finish();

    assert_eq!(snapshot(&[&main, &macros]), files_before, "a fixture file changed");
    assert_eq!(listing(&root), listing_before, "a file was created or removed in the root");
    fs::remove_dir_all(root).unwrap();
}

// Amendments of sections 2.2, 4.2, 4.3 and 5 of the specification.

#[test]
fn answers_requests_with_an_invalid_id_type_with_id_null() {
    let root = fixtures("invalid-id");
    let mut mcp = Mcp::start(&[&root]);
    for id in ["null", "true", "1.5", "{}", "[1]"] {
        for request in [
            format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"ping"}}"#),
            format!(
                r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"sas_diagnostics","arguments":{{"file":"main.sas"}}}}}}"#
            ),
        ] {
            mcp.send_line(&request);
            let response = mcp.receive();
            assert_eq!(response["id"], Value::Null, "{request}: {response}");
            assert_eq!(response["error"]["code"], -32600, "{request}: {response}");
        }
    }
    // The server keeps running.
    mcp.send_line(r#"{"jsonrpc":"2.0","id":5,"method":"ping"}"#);
    assert_eq!(mcp.receive(), json!({ "jsonrpc": "2.0", "id": 5, "result": {} }));
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn answers_a_line_that_is_not_utf8_with_a_parse_error() {
    let root = temporary_directory("invalid-utf8");
    let mut mcp = Mcp::start(&[&root]);
    // The byte 0xFF never occurs in UTF-8. It stands inside the method name of an otherwise valid request.
    mcp.send_bytes(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"pi\xFFng\"}");
    let response = mcp.receive();
    assert_eq!(response["id"], Value::Null, "{response}");
    assert_eq!(response["error"]["code"], -32700, "{response}");
    mcp.send_bytes(b"{\"jsonrpc\":\"2.0\",\"id\":\"s\xC3\",\"method\":\"ping\"}");
    let response = mcp.receive();
    assert_eq!(response["id"], Value::Null, "{response}");
    assert_eq!(response["error"]["code"], -32700, "{response}");
    mcp.send_line(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#);
    assert_eq!(mcp.receive(), json!({ "jsonrpc": "2.0", "id": 2, "result": {} }));
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn clamps_characters_and_rejects_lines_beyond_32_bits() {
    let root = fixtures("beyond-32-bits");
    let main = root.join("main.sas");
    let mut mcp = Mcp::start(&[&root]);
    let beyond: u64 = 4_294_967_296;
    // A character beyond 32 bits gives the result of the same tool at the largest 32-bit character.
    for (encoding, _) in ENCODINGS {
        for tool in ["sas_hover", "sas_selection_ranges", "sas_definition"] {
            let file = main.to_string_lossy();
            let clamped = mcp.ok(tool, json!({ "file": file, "line": 0, "character": beyond, "encoding": encoding }));
            let largest = mcp.ok(tool, json!({ "file": file, "line": 0, "character": u32::MAX, "encoding": encoding }));
            assert_eq!(clamped, largest, "{tool} in {encoding}");
        }
        for line in [beyond, 4_294_967_295] {
            let text = mcp.error(
                "sas_hover",
                json!({ "file": main.to_string_lossy(), "line": line, "character": 0, "encoding": encoding }),
            );
            assert!(text.starts_with("Position outside the document: "), "{line}: {text}");
        }
        let range = json!({ "file": "main.sas", "start_line": 0, "start_character": 0, "end_line": beyond, "end_character": 0, "encoding": encoding });
        let text = mcp.error("sas_inlay_hints", range);
        assert!(text.starts_with("Position outside the document: "), "{text}");
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

/// Returns a path whose drive letter is upper case or lower case.
#[cfg(windows)]
fn with_drive_case(path: &Path, upper: bool) -> PathBuf {
    let text = path.to_string_lossy();
    let mut characters = text.chars();
    let drive = characters.next().expect("the path has a drive letter");
    assert_eq!(characters.next(), Some(':'), "{text} starts with a drive letter");
    let drive = if upper { drive.to_ascii_uppercase() } else { drive.to_ascii_lowercase() };
    PathBuf::from(format!("{drive}{}", &text[1..]))
}

/// Returns the sorted URIs of every location of a result, of the keys of `changes` and of the workspace symbols.
#[cfg(windows)]
fn uris_of(value: &Value) -> Vec<String> {
    let mut uris = Vec::new();
    match value {
        Value::Object(object) => {
            for (key, inner) in object {
                if key == "uri" || key == "target" {
                    uris.push(inner.as_str().unwrap_or_default().to_string());
                } else if key == "changes" {
                    uris.extend(inner.as_object().unwrap().keys().cloned());
                    for edits in inner.as_object().unwrap().values() {
                        uris.extend(uris_of(edits));
                    }
                } else {
                    uris.extend(uris_of(inner));
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| uris.extend(uris_of(item))),
        _ => {}
    }
    uris.sort_unstable();
    uris.dedup();
    uris
}

#[cfg(windows)]
#[test]
fn keeps_one_uri_per_file_whatever_the_drive_letter_case() {
    let base = fixtures("drive-case");
    for (root_upper, file_upper) in [(false, true), (true, false)] {
        let root = with_drive_case(&base, root_upper);
        let file_root = with_drive_case(&base, file_upper);
        let listed_macros = uri(&root.join("macros.sas"));
        let listed_main = uri(&root.join("main.sas"));
        let mut mcp = Mcp::start(&[&root]);
        for (encoding, index) in ENCODINGS {
            let column = [12, 15][index];
            let position = at(&file_root.join("main.sas"), 8, column, encoding);

            let references = mcp.ok("sas_references", position.clone());
            assert_eq!(references.as_array().unwrap().len(), 4, "{encoding}: {references}");
            assert_eq!(uris_of(&references), [listed_macros.clone(), listed_main.clone()], "{encoding}");

            let rename = mcp.ok("sas_rename", with(position.clone(), json!({ "new_name": "Summary" })));
            let changes = rename["changes"].as_object().unwrap();
            assert_eq!(changes.len(), 2, "{encoding}: {rename}");
            assert_eq!(changes[&listed_macros].as_array().unwrap().len(), 3, "{encoding}: {rename}");
            assert_eq!(changes[&listed_main].as_array().unwrap().len(), 1, "{encoding}: {rename}");

            mcp.ok(
                "sas_document_symbols",
                json!({ "file": file_root.join("macros.sas").to_string_lossy(), "encoding": encoding }),
            );
            let symbols = mcp.ok("sas_workspace_symbols", json!({ "query": "REPORT", "encoding": encoding }));
            let reports: Vec<&Value> =
                symbols.as_array().unwrap().iter().filter(|symbol| symbol["name"] == "%Report").collect();
            assert_eq!(reports.len(), 1, "{encoding}: {symbols}");
            assert_eq!(reports[0]["location"]["uri"], listed_macros, "{encoding}");

            let definition = mcp.ok("sas_definition", position);
            assert_eq!(uris_of(&definition), std::slice::from_ref(&listed_macros), "{encoding}");
        }
        mcp.finish();
    }
    fs::remove_dir_all(base).unwrap();
}

#[cfg(windows)]
#[test]
fn keeps_one_uri_per_file_whatever_the_file_name_case() {
    let root = fixtures("name-case");
    let listed_macros = uri(&root.join("macros.sas"));
    let mut mcp = Mcp::start(&[&root]);
    for (encoding, index) in ENCODINGS {
        mcp.ok("sas_document_symbols", json!({ "file": "MACROS.SAS", "encoding": encoding }));
        mcp.ok("sas_diagnostics", json!({ "file": "Macros.Sas", "encoding": encoding }));
        let symbols = mcp.ok("sas_workspace_symbols", json!({ "query": "Report", "encoding": encoding }));
        let reports: Vec<&Value> =
            symbols.as_array().unwrap().iter().filter(|symbol| symbol["name"] == "%Report").collect();
        assert_eq!(reports.len(), 1, "{encoding}: {symbols}");
        assert_eq!(reports[0]["location"]["uri"], listed_macros, "{encoding}");

        let column = [12, 15][index];
        let references = mcp.ok("sas_references", at(&root.join("main.sas"), 8, column, encoding));
        assert_eq!(references.as_array().unwrap().len(), 4, "{encoding}: {references}");
        let macros_references: Vec<&Value> =
            references.as_array().unwrap().iter().filter(|location| location["uri"] == listed_macros).collect();
        assert_eq!(macros_references.len(), 3, "{encoding}: {references}");

        // Both spellings name one document, so a delta against the result of the other spelling answers with edits, not full data.
        let full = mcp.ok("sas_semantic_tokens", json!({ "file": "macros.sas", "encoding": encoding }));
        let delta = mcp.ok(
            "sas_semantic_tokens_delta",
            json!({ "file": "MACROS.SAS", "previous_result_id": full["resultId"], "encoding": encoding }),
        );
        assert_eq!(delta["edits"], json!([]), "{encoding}: {delta}");
        assert!(delta.get("data").is_none(), "{encoding}: {delta}");
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn reads_again_a_file_that_could_not_be_read() {
    use std::os::windows::fs::OpenOptionsExt;

    let root = fixtures("read-failure");
    let locked = root.join("locked.sas");
    fs::write(&locked, "%macro Locked;\n%mend Locked;\n").unwrap();
    let before = fs::metadata(&locked).unwrap();
    // A handle without sharing makes every other open fail while the metadata stays readable.
    // A virus scanner or the indexer can hold a new file for a moment, so the exclusive open is tried for 2 seconds.
    let started = Instant::now();
    let lock = loop {
        match fs::OpenOptions::new().read(true).share_mode(0).open(&locked) {
            Ok(lock) => break lock,
            Err(_) if started.elapsed() < Duration::from_secs(2) => thread::sleep(Duration::from_millis(50)),
            Err(error) => panic!("{} cannot be opened without sharing within 2 seconds: {error}", locked.display()),
        }
    };
    assert!(fs::read(&locked).is_err(), "the lock does not prevent reading");
    assert!(fs::metadata(&locked).is_ok(), "the lock prevents reading the metadata");

    let mut mcp = Mcp::start(&[&root]);
    let has_locked = |symbols: &Value| {
        symbols
            .as_array()
            .unwrap()
            .iter()
            .any(|symbol| symbol["name"].as_str().unwrap_or("").eq_ignore_ascii_case("%Locked"))
    };
    let first = mcp.call("sas_workspace_symbols", json!({ "query": "Locked" }));
    if first["isError"] == false {
        assert!(!has_locked(&first["structuredContent"]["result"]), "a file that cannot be read has symbols: {first}");
    }

    drop(lock);
    let after = fs::metadata(&locked).unwrap();
    assert_eq!(after.len(), before.len());
    assert_eq!(after.modified().unwrap(), before.modified().unwrap(), "releasing the lock changed the file");
    let second = mcp.ok("sas_workspace_symbols", json!({ "query": "Locked" }));
    assert!(has_locked(&second), "the file is not read again after the lock is released: {second}");
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

// Amendments of sections 3.2, 4.2, 4.3 and 5 of the specification in the third review round.

#[test]
fn limits_the_tab_size_to_64() {
    let root = fixtures("tab-size");
    let mut mcp = Mcp::start(&[&root]);
    let whole =
        json!({ "file": "main.sas", "start_line": 0, "start_character": 0, "end_line": 12, "end_character": 0 });
    let calls = [
        ("sas_format_document", json!({ "file": "main.sas" })),
        ("sas_format_range", whole),
        ("sas_format_on_type", json!({ "file": "main.sas", "line": 3, "character": 20 })),
    ];
    for (tool, arguments) in calls {
        let text = mcp.error(tool, with(arguments.clone(), json!({ "tab_size": 65 })));
        assert!(text.starts_with("Invalid arguments: `tab_size`"), "{tool}: {text}");
        mcp.ok(tool, with(arguments.clone(), json!({ "tab_size": 64 })));
        mcp.ok(tool, with(arguments, json!({ "tab_size": 1 })));
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reads_integers_without_a_fractional_part_and_beyond_64_bits() {
    let root = fixtures("integer-forms");
    let main = root.join("main.sas");
    let file = serde_json::to_string(&main.to_string_lossy()).unwrap();
    let mut mcp = Mcp::start(&[&root]);
    // `x` of `%let x` is at 1:15 in UTF-16 and 1:18 in UTF-8.
    for (encoding, index) in ENCODINGS {
        let x = [15, 18][index];
        let plain = mcp.ok("sas_definition", at(&main, 1, x, encoding));
        let text = format!(r#"{{"file":{file},"line":1.0,"character":{x}.0,"encoding":"{encoding}"}}"#);
        let result = mcp.call_text("sas_definition", &text);
        assert_eq!(result["isError"], false, "{encoding}: {result}");
        assert_eq!(result["structuredContent"]["result"], plain, "{encoding}");

        let text = format!(
            r#"{{"file":{file},"start_line":0.0,"start_character":0,"end_line":12.0,"end_character":0.0,"encoding":"{encoding}"}}"#
        );
        let result = mcp.call_text("sas_inlay_hints", &text);
        assert_eq!(result["isError"], false, "{encoding}: {result}");

        // A character beyond 64 bits gives the result of the same tool at the largest 32-bit character.
        for tool in ["sas_hover", "sas_selection_ranges", "sas_definition"] {
            let largest = mcp.ok(tool, at(&main, 0, u32::MAX, encoding));
            let text =
                format!(r#"{{"file":{file},"line":0,"character":18446744073709551616,"encoding":"{encoding}"}}"#);
            let clamped = mcp.call_text(tool, &text);
            assert_eq!(clamped["isError"], false, "{tool} in {encoding}: {clamped}");
            assert_eq!(clamped["structuredContent"]["result"], largest, "{tool} in {encoding}");
        }

        let text = format!(r#"{{"file":{file},"line":18446744073709551616,"character":0,"encoding":"{encoding}"}}"#);
        let result = mcp.call_text("sas_hover", &text);
        assert_eq!(result["isError"], true, "{encoding}: {result}");
        let message = result["content"][0]["text"].as_str().unwrap();
        assert!(message.starts_with("Position outside the document: "), "{encoding}: {message}");
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

/// Opens a file without sharing, retrying for 2 seconds because a virus scanner or the indexer can hold a new file
/// for a moment.
#[cfg(windows)]
fn lock_file(path: &Path) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt;

    let started = Instant::now();
    loop {
        match fs::OpenOptions::new().read(true).share_mode(0).open(path) {
            Ok(lock) => return lock,
            Err(_) if started.elapsed() < Duration::from_secs(2) => thread::sleep(Duration::from_millis(50)),
            Err(error) => panic!("{} cannot be opened without sharing within 2 seconds: {error}", path.display()),
        }
    }
}

#[cfg(windows)]
#[test]
fn reads_again_an_open_document_whose_reload_failed() {
    let root = fixtures("reload-failure-root");
    // A hidden directory is not indexed, so only the open document knows the file.
    let hidden = root.join(".hidden");
    fs::create_dir(&hidden).unwrap();
    let other = hidden.join("other.sas");
    fs::write(&other, "%macro First;\n%mend First;\n").unwrap();
    let names = |symbols: &Value| -> Vec<String> {
        symbols.as_array().unwrap().iter().map(|symbol| symbol["name"].as_str().unwrap_or("").to_lowercase()).collect()
    };
    let mut mcp = Mcp::start(&[&root]);
    mcp.ok("sas_document_symbols", json!({ "file": other.to_string_lossy() }));
    let symbols = mcp.ok("sas_workspace_symbols", json!({ "query": "" }));
    assert!(names(&symbols).contains(&"%first".to_string()), "{symbols}");

    fs::write(&other, "%macro First;\n%mend First;\n%macro Second;\n%mend Second;\n").unwrap();
    let changed = fs::metadata(&other).unwrap();
    let lock = lock_file(&other);
    assert!(fs::read(&other).is_err(), "the lock does not prevent reading");
    // The failed reload keeps the previous text of the open document.
    let during = mcp.call("sas_workspace_symbols", json!({ "query": "" }));
    if during["isError"] == false {
        let found = names(&during["structuredContent"]["result"]);
        assert!(found.contains(&"%first".to_string()), "{during}");
        assert!(!found.contains(&"%second".to_string()), "{during}");
    }
    drop(lock);
    let released = fs::metadata(&other).unwrap();
    assert_eq!(released.len(), changed.len());
    assert_eq!(released.modified().unwrap(), changed.modified().unwrap(), "releasing the lock changed the file");

    // The call does not name the file, so only the refresh of the open documents can read it again.
    let symbols = mcp.ok("sas_workspace_symbols", json!({ "query": "" }));
    assert!(names(&symbols).contains(&"%second".to_string()), "the open document was not read again: {symbols}");
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn keeps_the_include_spelling_in_document_link_targets() {
    let root = fixtures("include-case");
    let caller = root.join("caller.sas");
    fs::write(&caller, "%include 'MACROS.SAS';\n%report(x)\n").unwrap();
    let mut mcp = Mcp::start(&[&root]);
    for (encoding, _) in ENCODINGS {
        let links = mcp.ok("sas_document_links", json!({ "file": "caller.sas", "encoding": encoding }));
        let links = links.as_array().unwrap();
        assert_eq!(links.len(), 1, "{encoding}: {links:?}");
        let target = links[0]["target"].as_str().unwrap();
        assert!(target.ends_with("/MACROS.SAS"), "{encoding}: the target does not keep the %include text: {target}");
        // `%macro Report` is at 0:17 to 0:23 in UTF-16, and the name of the definition keeps the listed spelling.
        let definition = mcp.ok("sas_definition", at(&caller, 1, 2, encoding));
        let name = [(17, 23), (20, 26)][if encoding == "utf-8" { 1 } else { 0 }];
        assert_eq!(definition, json!([location(&root.join("macros.sas"), (0, name.0), (0, name.1))]), "{encoding}");
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

/// Windows compares file names with a simple upper case mapping per character, so `AΣ-.sas` and `aσ-.sas` are one file.
#[cfg(windows)]
#[test]
fn compares_file_names_with_a_per_character_upper_case_mapping() {
    let root = temporary_directory("sigma-case");
    let first = root.join("AΣ-.sas");
    fs::write(
        &first,
        "%macro Sigma;
%mend Sigma;
%SIGMA
",
    )
    .unwrap();
    let listed = uri(&first);
    let other = root.join("aσ-.sas");
    let mut mcp = Mcp::start(&[&root]);
    for (encoding, _) in ENCODINGS {
        for file in [&first, &other] {
            let references = mcp.ok("sas_references", at(file, 2, 2, encoding));
            let references = references.as_array().unwrap();
            assert_eq!(references.len(), 3, "{encoding} {}: {references:?}", file.display());
            for location in references {
                assert_eq!(location["uri"], listed, "{encoding} {}: {references:?}", file.display());
            }
        }
    }
    mcp.finish();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn ignores_a_settings_value_that_is_not_a_json_object() {
    let root = temporary_directory("settings-array");
    fs::write(
        root.join("vars.sas"),
        "%put &outside;
",
    )
    .unwrap();
    let mut mcp = Mcp::start_with(&[&root], &[("SAS_LANGUAGE_SERVER_SETTINGS", r#"[[],["outside"]]"#)], None);
    // The defaults report the undefined macro variable on line 0.
    let result = mcp.ok("sas_diagnostics", json!({ "file": "vars.sas" }));
    assert_eq!(result.as_array().unwrap().len(), 1, "{result}");
    assert_eq!(result[0]["range"]["start"]["line"], 0);
    let stderr = mcp.finish();
    assert!(!stderr.trim().is_empty(), "no warning on standard error");
    fs::remove_dir_all(root).unwrap();
}

// Settings, section 4.4 of the specification.

#[test]
fn reads_settings_from_the_environment() {
    let root = temporary_directory("settings");
    let file = root.join("vars.sas");
    fs::write(&file, "%put &outside;\n").unwrap();
    // The `build` directory is skipped when the root is read, so its macro is found only as an autocall macro.
    fs::create_dir_all(root.join("build")).unwrap();
    fs::write(root.join("build").join("automac.sas"), "%macro automac;\n%mend automac;\n").unwrap();
    fs::write(root.join("calls.sas"), "%automac\n").unwrap();
    let diagnostics = |environment: &[(&str, &str)]| {
        let mut mcp = Mcp::start_with(&[&root], environment, None);
        let result = mcp.ok("sas_diagnostics", json!({ "file": "vars.sas" }));
        let definition = mcp.ok("sas_definition", json!({ "file": "calls.sas", "line": 0, "character": 2 }));
        let stderr = mcp.finish();
        (result, definition, stderr)
    };

    // Without the variable, &outside is an undefined macro variable and there is no autocall directory.
    let (result, definition, _) = diagnostics(&[]);
    assert_eq!(result.as_array().unwrap().len(), 1, "{result}");
    assert_eq!(result[0]["range"]["start"]["line"], 0);
    assert_eq!(definition, Value::Null);
    let (result, _, _) = diagnostics(&[("SAS_LANGUAGE_SERVER_SETTINGS", "")]);
    assert_eq!(result.as_array().unwrap().len(), 1, "{result}");

    let (result, _, _) = diagnostics(&[("SAS_LANGUAGE_SERVER_SETTINGS", r#"{"macroVariables":["outside"]}"#)]);
    assert_eq!(result, json!([]));
    let nested = r#"{"sasLanguageServer":{"diagnostics":{"undefinedMacroVariables":false}}}"#;
    let (result, _, _) = diagnostics(&[("SAS_LANGUAGE_SERVER_SETTINGS", nested)]);
    assert_eq!(result, json!([]));

    // A relative autocall directory is resolved against the first root.
    let (_, definition, _) = diagnostics(&[("SAS_LANGUAGE_SERVER_SETTINGS", r#"{"autocall":["build"]}"#)]);
    // `%macro ` is 7 characters, so automac is at 7 to 14.
    assert_eq!(definition, json!([location(&root.join("build").join("automac.sas"), (0, 7), (0, 14))]));

    // A value that is not valid JSON gives the default settings and a warning.
    let (result, definition, stderr) = diagnostics(&[("SAS_LANGUAGE_SERVER_SETTINGS", "{not json")]);
    assert_eq!(result.as_array().unwrap().len(), 1, "{result}");
    assert_eq!(definition, Value::Null);
    assert!(!stderr.trim().is_empty(), "no warning on standard error");
    fs::remove_dir_all(root).unwrap();
}
