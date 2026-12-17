//! Checks findings that depend on macros defined in another folder of the workspace, through `validate_sas` and
//! `diagnose` of `sas-language-server --mcp` and through the diagnostics of the Language Server Protocol. These are
//! SAS022 for a MERGE in a DATA step that calls a macro, SAS006 for macro variables that macro calls define, and
//! SAS026 for a call of a macro that no file defines.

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
        Mcp::start_with(root, None)
    }

    /// Starts a server on a root, with the settings variable when `settings` is given.
    fn start_with(root: &Path, settings: Option<&str>) -> Mcp {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sas-language-server"));
        command.arg("--mcp").arg("--root").arg(root).env_remove("SAS_LANGUAGE_SERVER_SETTINGS");
        if let Some(settings) = settings {
            command.env("SAS_LANGUAGE_SERVER_SETTINGS", settings);
        }
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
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

const M_COUNT: &str = "%macro m_count(data=, mvar=nobs);\n  %global &mvar;\n  proc sql noprint;\n    select count(*) into :&mvar trimmed from &data;\n  quit;\n%mend m_count;\n";

const M_META: &str = "%macro m_meta(prefix=bign);\n  data _null_;\n    set adsl;\n    call symputx(cats(\"&prefix\", trtn), n, \"G\");\n  run;\n%mend m_meta;\n";

const CALLS: &str = "%m_count(data=adsl, mvar=N1);\n%m_meta(prefix=nm);\n%m_count(data=adsl);\n";

const PUT: &str = "%put &n1 &nm1 &NM12 &nobs &n2 &bign1;\n";

/// Text before the `%PUT` of the second program. It is 10 UTF-16 code units and 13 bytes long.
const WIDE: &str = "/* é😀 */ ";

const T2: &str = "%m_cnt(data=adsl);\n%m_count(data=adsl, mvar=n1);\n";

const SAS026_MESSAGE: &str = "No file of the workspace or the autocall folders defines the macro %m_cnt";

/// The workspace of the specification, with `tlf/u.sas` as `tlf/t.sas` with `WIDE` before the `%PUT`.
fn macro_call_tree(name: &str) -> PathBuf {
    let t = format!("{CALLS}{PUT}");
    let u = format!("{CALLS}{WIDE}{PUT}");
    let files = [("macros/m_count.sas", M_COUNT), ("macros/m_meta.sas", M_META), ("tlf/t.sas", t.as_str())];
    let files = [&files[..], &[("tlf/u.sas", u.as_str()), ("tlf/t2.sas", T2)]].concat();
    tree(name, &files)
}

/// The rule, severity, line, column, end line and end column of each finding of a result.
fn spans(result: &Value) -> Vec<(String, String, u64, u64, u64, u64)> {
    let findings = result["findings"].as_array().unwrap_or_else(|| panic!("no findings in {result}"));
    findings
        .iter()
        .map(|finding| {
            let text = |key: &str| finding[key].as_str().unwrap().to_string();
            let number = |key: &str| finding[key].as_u64().unwrap();
            (text("rule"), text("severity"), number("line"), number("column"), number("end_line"), number("end_column"))
        })
        .collect()
}

fn span(rule: &str, line: u64, column: u64, end_column: u64) -> (String, String, u64, u64, u64, u64) {
    (rule.to_string(), "warning".to_string(), line, column, line, end_column)
}

#[test]
fn validate_sas_reports_only_the_macro_variables_that_no_macro_call_defines() {
    let root = macro_call_tree("macro-call-mcp");
    let mut mcp = Mcp::start(&root);
    // `&n2` covers columns 28 to 30 and `&bign1` 32 to 37 without the `&`. `WIDE` moves both by 10.
    let expected = [("tlf/t.sas", 0), ("tlf/u.sas", 10)];
    for (file, shift) in expected {
        for arguments in [json!({ "file": file }), json!({ "file": file, "include_info": true })] {
            let result = mcp.ok("validate_sas", arguments.clone());
            let wanted = [span("SAS006", 4, 28 + shift, 30 + shift), span("SAS006", 4, 32 + shift, 37 + shift)];
            assert_eq!(spans(&result), wanted, "{arguments}: {result}");
            assert_eq!(result["summary"], json!({ "errors": 0, "warnings": 2, "info": 0 }), "{arguments}");
            assert_eq!(result["valid"], true);
        }
    }
    drop(mcp);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn validate_sas_reports_a_call_of_an_undefined_macro_as_a_warning() {
    let root = macro_call_tree("sas026-mcp");
    let mut mcp = Mcp::start(&root);
    let result = mcp.ok("validate_sas", json!({ "file": "tlf/t2.sas" }));
    assert_eq!(spans(&result), [span("SAS026", 1, 1, 7)], "{result}");
    assert_eq!(result["findings"][0]["message"], SAS026_MESSAGE);
    assert!(!result["findings"][0]["hint"].as_str().unwrap().is_empty());
    assert_eq!(result["summary"], json!({ "errors": 0, "warnings": 1, "info": 0 }));
    drop(mcp);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn diagnose_reports_sas006_and_sas026_as_warnings_of_the_workspace() {
    let root = macro_call_tree("macro-call-diagnose");
    let mut mcp = Mcp::start(&root);
    let result = mcp.ok("diagnose", json!({}));
    let files = result["files"].as_array().unwrap();
    let mut names: Vec<&str> = files.iter().map(|file| file["file"].as_str().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["tlf/t.sas", "tlf/t2.sas", "tlf/u.sas"], "{result}");
    let file = |name: &str| files.iter().find(|file| file["file"] == name).unwrap();
    assert_eq!((file("tlf/t.sas")["errors"].as_u64(), file("tlf/t.sas")["warnings"].as_u64()), (Some(0), Some(2)));
    assert_eq!(spans(file("tlf/t.sas")), [span("SAS006", 4, 28, 30), span("SAS006", 4, 32, 37)]);
    assert_eq!(spans(file("tlf/u.sas")), [span("SAS006", 4, 38, 40), span("SAS006", 4, 42, 47)]);
    assert_eq!((file("tlf/t2.sas")["errors"].as_u64(), file("tlf/t2.sas")["warnings"].as_u64()), (Some(0), Some(1)));
    assert_eq!(spans(file("tlf/t2.sas")), [span("SAS026", 1, 1, 7)]);
    assert_eq!(file("tlf/t2.sas")["findings"][0]["message"], SAS026_MESSAGE);
    let single = mcp.ok("diagnose", json!({ "file": "tlf/t.sas" }));
    assert_eq!(spans(&single), [span("SAS006", 4, 28, 30), span("SAS006", 4, 32, 37)], "{single}");
    drop(mcp);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_undefined_macro_variables_setting_turns_sas006_off() {
    let root = macro_call_tree("macro-call-off");
    let settings = json!({ "diagnostics": { "undefinedMacroVariables": false } }).to_string();
    let mut mcp = Mcp::start_with(&root, Some(&settings));
    for file in ["tlf/t.sas", "tlf/u.sas"] {
        let result = mcp.ok("validate_sas", json!({ "file": file, "include_info": true }));
        assert_eq!(spans(&result), [], "{file}: {result}");
    }
    let result = mcp.ok("diagnose", json!({}));
    let files: Vec<&str> =
        result["files"].as_array().unwrap().iter().map(|file| file["file"].as_str().unwrap()).collect();
    assert_eq!(files, ["tlf/t2.sas"], "{result}");
    drop(mcp);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_lsp_diagnostics_report_sas006_and_sas026_as_warnings_with_utf16_ranges() {
    let root = macro_call_tree("macro-call-lsp");
    let tlf = root.join("tlf");
    let (t, u, t2) = (tlf.join("t.sas"), tlf.join("u.sas"), tlf.join("t2.sas"));
    let range = |line: u32, start: u32, end: u32| json!({ "start": { "line": line, "character": start }, "end": { "line": line, "character": end } });
    let lsp = Lsp::start(&root, &[t.as_path(), u.as_path(), t2.as_path()]);
    // The LSP counts from 0, so the columns 28 to 30 and 32 to 37 are characters 27 to 29 and 31 to 36.
    for (path, shift) in [(&t, 0), (&u, 10)] {
        let found = lsp.rule_diagnostics(path, "SAS006");
        let ranges: Vec<&Value> = found.iter().map(|diagnostic| &diagnostic["range"]).collect();
        assert_eq!(
            ranges,
            [&range(3, 27 + shift, 29 + shift), &range(3, 31 + shift, 36 + shift)],
            "{path:?}: {found:?}"
        );
        assert!(found.iter().all(|diagnostic| diagnostic["severity"] == 2), "{found:?}");
    }
    let found = lsp.rule_diagnostics(&t2, "SAS026");
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["range"], range(0, 0, 6));
    assert_eq!(found[0]["severity"], 2);
    assert_eq!(found[0]["message"], SAS026_MESSAGE);
    assert_eq!(lsp.rule_diagnostics(&t2, "SAS006"), Vec::<Value>::new());
    lsp.finish();
    fs::remove_dir_all(root).unwrap();
}
