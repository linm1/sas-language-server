//! Checks SAS022 for a MERGE in a DATA step that calls a macro defined in another file of the workspace, through
//! `validate_sas` of `sas-language-server --mcp` and through the diagnostics of the Language Server Protocol.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use lsp_types::Url;
use sas_language_server::server::Server;
use serde_json::{Value, json};

const M_DT: &str = "%macro m_dt(dtc=, dt=, flg=);\n  &dt = input(&dtc, ?? yymmdd10.);\n  %if %length(&flg) > 0 %then %do;\n    &flg = \"D\";\n  %end;\n  format &dt date9.;\n%mend m_dt;\n";

const X: &str = "data x;\n  merge a b;\n  %M_DT(dtc=aestdtc, dt=astdt);\nrun;\n";

const MESSAGE: &str = "MERGE of several data sets without a BY statement joins the observations by position";

const TIMEOUT: Duration = Duration::from_secs(30);

/// Writes the files of a workspace into a new temporary directory and returns the directory.
fn tree(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sas-validate-cross-file-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for (file, text) in files {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    root
}

struct Mcp {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Mcp {
    fn start(root: &Path) -> Mcp {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sas-language-server"))
            .arg("--mcp")
            .arg("--root")
            .arg(root)
            .env_remove("SAS_LANGUAGE_SERVER_SETTINGS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Mcp { child, input, output }
    }

    fn ok(&mut self, tool: &str, arguments: Value) -> Value {
        let request = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        });
        writeln!(self.input, "{request}").unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let result = serde_json::from_str::<Value>(&line).unwrap()["result"].clone();
        assert_eq!(result["isError"], false, "{tool} {arguments}: {result}");
        result["structuredContent"]["result"].clone()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The findings of a rule in a `validate_sas` result.
fn rule_findings(result: &Value, rule: &str) -> Vec<Value> {
    result["findings"].as_array().unwrap().iter().filter(|finding| finding["rule"] == rule).cloned().collect()
}

#[test]
fn validate_sas_reports_merge_without_by_when_the_macro_file_is_only_on_disk() {
    let root = tree("disk", &[("macros/m_dt.sas", M_DT), ("adam/x.sas", X)]);
    let mut mcp = Mcp::start(&root);
    let result = mcp.ok("validate_sas", json!({ "file": "adam/x.sas" }));
    let found = rule_findings(&result, "SAS022");
    assert_eq!(found.len(), 1, "{result}");
    let finding = &found[0];
    assert_eq!(finding["severity"], "warning");
    assert_eq!(finding["line"], 2);
    assert_eq!(finding["column"], 3);
    assert_eq!(finding["end_line"], 2);
    assert_eq!(finding["end_column"], 8);
    assert_eq!(finding["message"], MESSAGE);
    assert!(finding["hint"].as_str().unwrap().contains("MERGENOBY"), "{finding}");
    assert_eq!(result["findings"].as_array().unwrap().len(), 1, "{result}");
    drop(mcp);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn validate_sas_has_no_finding_when_the_macro_file_on_disk_can_write_by() {
    let definition = M_DT.replace("format &dt date9.;", "by usubjid;");
    let root = tree("disk-by", &[("macros/m_dt.sas", &definition), ("adam/x.sas", X)]);
    let mut mcp = Mcp::start(&root);
    let result = mcp.ok("validate_sas", json!({ "file": "adam/x.sas" }));
    assert_eq!(rule_findings(&result, "SAS022"), Vec::<Value>::new(), "{result}");
    drop(mcp);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn validate_sas_has_no_finding_when_no_file_defines_the_macro() {
    let root = tree("disk-none", &[("adam/x.sas", X)]);
    let mut mcp = Mcp::start(&root);
    let result = mcp.ok("validate_sas", json!({ "file": "adam/x.sas" }));
    assert_eq!(rule_findings(&result, "SAS022"), Vec::<Value>::new(), "{result}");
    drop(mcp);
    fs::remove_dir_all(root).unwrap();
}

/// `Server::serve` on an in-memory connection.
struct Lsp {
    connection: Connection,
    thread: Option<JoinHandle<Result<(), String>>>,
    next_id: i32,
    /// The diagnostics of the last publishDiagnostics notification of each URI.
    diagnostics: std::collections::HashMap<String, Vec<Value>>,
}

impl Lsp {
    /// Initializes the server with the root as the workspace folder, waits for the indexing and opens the files.
    fn start(root: &Path, open: &[&Path]) -> Lsp {
        let (server, client) = Connection::memory();
        let thread = thread::spawn(move || Server::serve(&server).map_err(|error| error.to_string()));
        let mut lsp = Lsp { connection: client, thread: Some(thread), next_id: 0, diagnostics: Default::default() };
        let root_uri = Url::from_file_path(root).unwrap();
        let capabilities = json!({ "window": { "workDoneProgress": true } });
        let response = lsp.request(
            "initialize",
            json!({ "capabilities": capabilities, "workspaceFolders": [{ "uri": root_uri, "name": "root" }] }),
        );
        assert!(response.error.is_none());
        lsp.notify("initialized", json!({}));
        loop {
            let message = lsp.connection.receiver.recv_timeout(TIMEOUT).expect("the server indexes");
            if lsp.handle(message) {
                break;
            }
        }
        for path in open {
            let text = fs::read_to_string(path).unwrap();
            let uri = Url::from_file_path(path).unwrap();
            lsp.notify(
                "textDocument/didOpen",
                json!({ "textDocument": { "uri": uri, "languageId": "sas", "version": 1, "text": text } }),
            );
        }
        // The diagnostics of the didOpen notifications arrive before the answer to this request.
        assert!(lsp.request("textDocument/unknown", json!({})).error.is_some());
        lsp
    }

    fn notify(&self, method: &str, params: Value) {
        self.connection.sender.send(Message::Notification(Notification::new(method.to_string(), params))).unwrap();
    }

    /// Answers requests and records diagnostics. Returns true for the end of the indexing progress.
    fn handle(&mut self, message: Message) -> bool {
        match message {
            Message::Request(request) => {
                self.connection.sender.send(Message::Response(Response::new_ok(request.id, Value::Null))).unwrap();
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

    /// The diagnostics of a rule that were last published for a file.
    fn rule_diagnostics(&self, path: &Path, rule: &str) -> Vec<Value> {
        let uri = Url::from_file_path(path).unwrap().to_string();
        let published = self.diagnostics.get(&uri).unwrap_or_else(|| panic!("no diagnostics for {uri}"));
        published.iter().filter(|diagnostic| diagnostic["code"] == rule).cloned().collect()
    }

    fn finish(mut self) {
        assert!(self.request("shutdown", Value::Null).error.is_none());
        self.notify("exit", Value::Null);
        self.thread.take().unwrap().join().unwrap().unwrap();
    }
}

#[test]
fn the_lsp_diagnostics_give_the_same_finding_whether_the_macro_file_is_open_or_on_disk() {
    let root = tree("lsp", &[("macros/m_dt.sas", M_DT), ("adam/x.sas", X)]);
    let x = root.join("adam").join("x.sas");
    let macros = root.join("macros").join("m_dt.sas");
    let expected = json!({ "start": { "line": 1, "character": 2 }, "end": { "line": 1, "character": 7 } });
    for open in [vec![x.as_path()], vec![macros.as_path(), x.as_path()]] {
        let lsp = Lsp::start(&root, &open);
        let found = lsp.rule_diagnostics(&x, "SAS022");
        assert_eq!(found.len(), 1, "open {open:?}: {found:?}");
        assert_eq!(found[0]["range"], expected);
        assert_eq!(found[0]["message"], MESSAGE);
        assert_eq!(found[0]["severity"], 2);
        lsp.finish();
    }
    fs::remove_dir_all(root).unwrap();
}
