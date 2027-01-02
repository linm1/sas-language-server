//! The harness of the SAS034 tests, which runs `check`, `--mcp` and the language server.
//!
//! In a marked program each name that SAS034 reports stands between `«` and `»`. The marks are removed before the
//! program is checked, and the expected ranges come from their places.

// Each test binary that includes this module uses a part of it.
#![allow(dead_code)]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use sas_language_server::server::Server;
use serde_json::{Value, json};

#[path = "mcp_child.rs"]
mod mcp_child;

pub const HINT: &str = "Correct the option name, or add it to the procedureOptions setting when SAS accepts it.";

pub const REVIEWED: [&str; 27] = [
    "append",
    "compare",
    "contents",
    "corr",
    "datasets",
    "format",
    "freq",
    "genmod",
    "glm",
    "lifetest",
    "logistic",
    "means",
    "mixed",
    "phreg",
    "print",
    "printto",
    "rank",
    "reg",
    "report",
    "sgpanel",
    "sgplot",
    "sgrender",
    "sort",
    "summary",
    "tabulate",
    "transpose",
    "univariate",
];

/// The first program of the specification of SAS034.
pub const FIRST: &str = "proc print data=sashelp.class zzbogus=1; run;";

#[derive(Clone, Copy, PartialEq)]
pub enum Units {
    Utf8,
    Utf16,
}

/// A name that SAS034 has to report, with its zero-based line and its columns in the units of the caller.
pub struct Mark {
    pub name: String,
    pub procedure: String,
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

/// Returns a marked program without its marks, and the marks in the order of the program.
pub fn unmark(marked: &str, units: Units) -> (String, Vec<Mark>) {
    let width = |text: &str| match units {
        Units::Utf8 => text.len(),
        Units::Utf16 => text.encode_utf16().count(),
    };
    let mut program = String::new();
    let mut marks = Vec::new();
    let mut open = 0;
    for character in marked.chars() {
        match character {
            '«' => open = program.len(),
            '»' => {
                let before = &program[..open];
                let line_start = before.rfind('\n').map_or(0, |at| at + 1);
                let statement = before.to_ascii_lowercase().rfind("proc ").expect("a mark follows PROC");
                let procedure = program[statement + 5..].split([' ', ';']).next().unwrap().to_ascii_uppercase();
                marks.push(Mark {
                    name: program[open..].to_string(),
                    procedure,
                    line: before.matches('\n').count(),
                    start: width(&program[line_start..open]),
                    end: width(&program[line_start..]),
                });
            }
            other => program.push(other),
        }
    }
    (program, marks)
}

impl Mark {
    fn message(&self) -> String {
        format!("PROC {} has no option {}", self.procedure, self.name)
    }

    /// The finding of `check` and `validate_sas`, which count from 1.
    pub fn finding(&self) -> Value {
        json!({
            "rule": "SAS034", "severity": "warning",
            "line": self.line + 1, "column": self.start + 1, "end_line": self.line + 1, "end_column": self.end + 1,
            "message": self.message(), "hint": HINT,
        })
    }

    pub fn range(&self) -> Value {
        json!({
            "start": { "line": self.line, "character": self.start },
            "end": { "line": self.line, "character": self.end },
        })
    }
}

/// Writes the files of a workspace into a new temporary directory and returns the directory.
pub fn tree(name: &str, files: &[(String, String)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sas-procedure-options-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    for (file, text) in files {
        fs::write(root.join(file), text).unwrap();
    }
    root
}

/// Runs the executable in a directory, with the settings variable when `settings` is given, and returns the exit code,
/// standard output and standard error.
pub fn run(root: &Path, arguments: &[&str], input: &str, settings: Option<&Value>) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sas-language-server"));
    command.env_remove("SAS_LANGUAGE_SERVER_SETTINGS");
    if let Some(settings) = settings {
        command.env("SAS_LANGUAGE_SERVER_SETTINGS", settings.to_string());
    }
    let mut child = command
        .args(arguments)
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let output = child.wait_with_output().unwrap();
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    (output.status.code().unwrap(), text(output.stdout), text(output.stderr))
}

/// Runs `check` once over one file for each program and returns the findings of each file.
pub fn check<P: AsRef<str>>(name: &str, settings: Option<&Value>, programs: &[P]) -> Vec<Vec<Value>> {
    let files: Vec<(String, String)> = programs
        .iter()
        .enumerate()
        .map(|(index, program)| (format!("p{index}.sas"), format!("{}\n", program.as_ref())))
        .collect();
    let root = tree(name, &files);
    let mut arguments = vec!["check", "--format", "json"];
    arguments.extend(files.iter().map(|(file, _)| file.as_str()));
    let (_, stdout, stderr) = run(&root, &arguments, "", settings);
    let report: Value = serde_json::from_str(&stdout).unwrap_or_else(|error| panic!("{error}: {stdout}{stderr}"));
    fs::remove_dir_all(root).unwrap();
    let found: Vec<Vec<Value>> =
        report["files"].as_array().unwrap().iter().map(|file| file["findings"].as_array().unwrap().clone()).collect();
    assert_eq!(found.len(), programs.len(), "{stdout}");
    found
}

pub fn of_rule(findings: &[Value], rule: &str) -> Vec<Value> {
    findings.iter().filter(|finding| finding["rule"] == rule).cloned().collect()
}

/// Checks that each marked program has a SAS034 finding for each of its marks and for nothing else. The programs have
/// no syntax error, so a program without marks is not silent because of one.
pub fn verify(name: &str, settings: Option<&Value>, marked: &[&str]) {
    let (programs, marks): (Vec<String>, Vec<Vec<Mark>>) =
        marked.iter().map(|program| unmark(program, Units::Utf16)).unzip();
    let mut wrong = Vec::new();
    for ((findings, program), marks) in check(name, settings, &programs).iter().zip(&programs).zip(&marks) {
        let syntax = ["SAS001", "SAS002", "SAS003"].map(|rule| of_rule(findings, rule)).concat();
        assert!(syntax.is_empty(), "{program}: {syntax:?}");
        let expected: Vec<Value> = marks.iter().map(Mark::finding).collect();
        let found = of_rule(findings, "SAS034");
        if found != expected {
            wrong.push(format!("{program}\n  expected {}\n  found {}", json!(expected), json!(found)));
        }
    }
    assert!(wrong.is_empty(), "{} programs differ:\n{}", wrong.len(), wrong.join("\n"));
}

pub struct Mcp {
    child: Child,
    output: BufReader<ChildStdout>,
}

impl Mcp {
    pub fn start(root: &Path, settings: Option<&Value>) -> Mcp {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sas-language-server"));
        command.arg("--mcp").arg("--root").arg(root).env_remove("SAS_LANGUAGE_SERVER_SETTINGS");
        if let Some(settings) = settings {
            command.env("SAS_LANGUAGE_SERVER_SETTINGS", settings.to_string());
        }
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Mcp { child, output }
    }

    pub fn ok(&mut self, tool: &str, arguments: Value) -> Value {
        let request = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        });
        writeln!(self.child.stdin.as_mut().unwrap(), "{request}").unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let result = serde_json::from_str::<Value>(&line).unwrap()["result"].clone();
        assert_eq!(result["isError"], false, "{tool} {arguments}: {result}");
        result["structuredContent"]["result"].clone()
    }

    /// The findings of a rule that `validate_sas` returns for code.
    pub fn findings(&mut self, code: &str, rule: &str) -> Vec<Value> {
        let result = self.ok("validate_sas", json!({ "code": code }));
        of_rule(result["findings"].as_array().unwrap(), rule)
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        mcp_child::finish(&mut self.child);
    }
}

pub const URI: &str = "file:///procedure-options.sas";

/// `Server::serve` on an in-memory connection without a workspace folder.
pub struct Lsp {
    connection: Connection,
    thread: Option<JoinHandle<Result<(), String>>>,
    next_id: i32,
    /// The last published diagnostics of `URI`.
    diagnostics: Option<Vec<Value>>,
}

impl Lsp {
    pub fn start(encoding: &str, settings: Value) -> Lsp {
        let (server, client) = Connection::memory();
        let thread = thread::spawn(move || Server::serve(&server).map_err(|error| error.to_string()));
        let mut lsp = Lsp { connection: client, thread: Some(thread), next_id: 0, diagnostics: None };
        let initialize = lsp.request(
            "initialize",
            json!({
                "capabilities": { "general": { "positionEncodings": [encoding] } },
                "initializationOptions": settings,
            }),
        );
        assert_eq!(initialize.result.unwrap()["capabilities"]["positionEncoding"], encoding);
        lsp.notify("initialized", json!({}));
        lsp
    }

    fn notify(&self, method: &str, params: Value) {
        self.connection.sender.send(Message::Notification(Notification::new(method.to_string(), params))).unwrap();
    }

    pub fn request(&mut self, method: &str, params: Value) -> Response {
        self.next_id += 1;
        let id = RequestId::from(self.next_id);
        self.connection.sender.send(Message::Request(Request::new(id.clone(), method.to_string(), params))).unwrap();
        loop {
            match self.connection.receiver.recv_timeout(Duration::from_secs(30)).expect("the server answers") {
                Message::Response(response) if response.id == id => return response,
                Message::Request(request) => {
                    self.connection.sender.send(Message::Response(Response::new_ok(request.id, Value::Null))).unwrap();
                }
                Message::Notification(notification)
                    if notification.method == "textDocument/publishDiagnostics"
                        && notification.params["uri"] == URI =>
                {
                    self.diagnostics = Some(notification.params["diagnostics"].as_array().unwrap().clone());
                }
                _ => {}
            }
        }
    }

    /// Returns the diagnostics of a rule that were published after the notifications that were sent.
    pub fn published(&mut self, rule: &str) -> Vec<Value> {
        // The diagnostics of a notification arrive before the answer to a request that follows it.
        assert!(self.request("textDocument/unknown", json!({})).error.is_some());
        let diagnostics = self.diagnostics.as_ref().expect("the server publishes diagnostics");
        diagnostics.iter().filter(|diagnostic| diagnostic["code"] == rule).cloned().collect()
    }

    pub fn open(&mut self, text: &str) {
        self.diagnostics = None;
        self.notify(
            "textDocument/didOpen",
            json!({ "textDocument": { "uri": URI, "languageId": "sas", "version": 1, "text": text } }),
        );
    }

    pub fn configure(&mut self, settings: Value) {
        self.diagnostics = None;
        self.notify("workspace/didChangeConfiguration", json!({ "settings": { "sasLanguageServer": settings } }));
    }

    pub fn finish(mut self) {
        assert!(self.request("shutdown", Value::Null).error.is_none());
        self.notify("exit", Value::Null);
        self.thread.take().unwrap().join().unwrap().unwrap();
    }
}

/// Reads a file of the repository when the test runs.
pub fn repository(file: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{file}: {error}"))
}

pub fn options_table() -> Value {
    serde_json::from_str(&repository("data/procedures/options.json")).unwrap()
}
