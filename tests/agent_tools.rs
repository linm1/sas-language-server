//! Calls the agent tools of `sas-language-server --mcp`, which count lines and columns from 1 with columns in UTF-16
//! code units.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

struct Mcp {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    root: PathBuf,
}

impl Mcp {
    fn start(name: &str, files: &[(&str, &str)]) -> Mcp {
        let root = std::env::temp_dir().join(format!("sas-agent-tools-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        for (file, text) in files {
            fs::write(root.join(file), text).unwrap();
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_sas-language-server"))
            .args(["--mcp", "--root"])
            .arg(&root)
            .env_remove("SAS_LANGUAGE_SERVER_SETTINGS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Mcp { child, input, output, root }
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let request = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        });
        writeln!(self.input, "{request}").unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()["result"].clone()
    }

    fn ok(&mut self, tool: &str, arguments: Value) -> Value {
        let result = self.call(tool, arguments.clone());
        assert_eq!(result["isError"], false, "{tool} {arguments}: {result}");
        result["structuredContent"]["result"].clone()
    }

    fn error(&mut self, tool: &str, arguments: Value) -> String {
        let result = self.call(tool, arguments.clone());
        assert_eq!(result["isError"], true, "{tool} {arguments}: {result}");
        result["content"][0]["text"].as_str().unwrap().to_string()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Returns the rule, line and column of each finding of a result.
fn places(result: &Value) -> Vec<(String, u64, u64)> {
    result["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| {
            let number = |key: &str| finding[key].as_u64().unwrap();
            (finding["rule"].as_str().unwrap().to_string(), number("line"), number("column"))
        })
        .collect()
}

fn place(rule: &str, line: u64, column: u64) -> (String, u64, u64) {
    (rule.to_string(), line, column)
}

#[test]
fn validates_a_file_and_code_without_a_file() {
    let mut mcp = Mcp::start("plain", &[("bad.sas", "/* é😀 */ proc sort data=a; run;\n")]);
    let result = mcp.ok("validate_sas", json!({ "file": "bad.sas" }));
    assert_eq!(result["valid"], false);
    assert_eq!(result["summary"], json!({ "errors": 1, "warnings": 0, "info": 0 }));
    assert_eq!(places(&result), [place("SAS010", 1, 16)]);
    let finding = &result["findings"][0];
    assert_eq!(finding["severity"], "error");
    assert!(!finding["hint"].as_str().unwrap().is_empty());
    assert_eq!((finding["end_line"].as_u64(), finding["end_column"].as_u64()), (Some(1), Some(20)));
    let result = mcp.ok("validate_sas", json!({ "code": "data a; x = 1; run;" }));
    assert_eq!(result, json!({ "valid": true, "summary": { "errors": 0, "warnings": 0, "info": 0 }, "findings": [] }));
    let result = mcp.ok("validate_sas", json!({ "code": "data a;\n  x = 1;\nrun;\nproc sort data=a; run;" }));
    assert_eq!(places(&result), [place("SAS010", 4, 6)]);
}

#[test]
fn reports_a_missing_token_at_the_end_of_code_without_a_line_break() {
    let context = "data a;\n  set b;\nrun;\n";
    let mut mcp = Mcp::start("missing-token", &[("context.sas", context)]);
    for arguments in [
        json!({ "code": "data a; x = (1 + 2" }),
        json!({ "code": "data a; x = (1 + 2\n\n" }),
        json!({ "code": "data a; x = (1 + 2", "context_file": "context.sas" }),
    ] {
        let result = mcp.ok("validate_sas", arguments.clone());
        assert_eq!(result["valid"], false, "{arguments}: {result}");
        assert!(places(&result).iter().all(|(_, line, _)| *line == 1), "{arguments}: {result}");
    }
}

#[test]
fn places_code_in_a_context_and_reports_only_what_is_in_the_code() {
    let context = "proc sort data=x; run;\n%let studyid = 1;\ndata a; set b; run;\n";
    let mut mcp = Mcp::start("context", &[("context.sas", context)]);
    let code = "data c;\n  y = '&studyid';\nrun;";
    for at_line in [None, Some(3), Some(4)] {
        let mut arguments = json!({ "code": code, "context_file": "context.sas" });
        if let Some(at_line) = at_line {
            arguments["at_line"] = json!(at_line);
        }
        // The SAS010 of the context is left out, and the lines count from the first line of the code.
        let result = mcp.ok("validate_sas", arguments);
        assert_eq!(places(&result), [place("SAS025", 2, 8)], "{at_line:?}");
        assert_eq!(result["valid"], true);
    }
    // Without a context the variable is still known, because a file of the workspace defines it.
    assert_eq!(places(&mcp.ok("validate_sas", json!({ "code": code }))), [place("SAS025", 2, 8)]);
    let unknown = mcp.ok("validate_sas", json!({ "code": "%put '&nowhere';" }));
    assert_eq!(places(&unknown), []);
    // The context on disk and its own result are as before.
    assert_eq!(places(&mcp.ok("validate_sas", json!({ "file": "context.sas" }))), [place("SAS010", 1, 6)]);
    assert_eq!(fs::read_to_string(mcp.root.join("context.sas")).unwrap(), context);
    let arguments = json!({ "code": code, "context_file": "context.sas", "at_line": 5 });
    assert!(mcp.error("validate_sas", arguments).contains("`at_line`"));
}

#[test]
fn includes_information_only_when_asked_and_rejects_other_arguments() {
    let mut mcp = Mcp::start("info", &[("a.sas", "%put &nowhere;\n")]);
    assert_eq!(places(&mcp.ok("validate_sas", json!({ "file": "a.sas" }))), []);
    let result = mcp.ok("validate_sas", json!({ "file": "a.sas", "include_info": true }));
    assert_eq!(places(&result), [place("SAS006", 1, 7)]);
    assert_eq!(result["summary"]["info"], 1);
    for arguments in [
        json!({}),
        json!({ "file": "a.sas", "code": "x" }),
        json!({ "file": "a.sas", "context_file": "a.sas" }),
        json!({ "file": "a.sas", "at_line": 1 }),
        json!({ "code": "x", "at_line": 1 }),
    ] {
        assert!(mcp.error("validate_sas", arguments.clone()).starts_with("Invalid arguments: "), "{arguments}");
    }
    assert!(mcp.error("validate_sas", json!({ "file": "none.sas" })).starts_with("File not found: "));
}

#[test]
fn diagnoses_every_file_of_the_workspace() {
    let files = [("bad.sas", "proc sort data=a; run;\n"), ("good.sas", "data a; run;\n")];
    let mut mcp = Mcp::start("diagnose", &files);
    let result = mcp.ok("diagnose", json!({}));
    assert_eq!(result["files"].as_array().unwrap().len(), 1, "{result}");
    assert_eq!(result["files"][0]["file"], "bad.sas");
    assert_eq!((result["files"][0]["errors"].as_u64(), result["files"][0]["warnings"].as_u64()), (Some(1), Some(0)));
    assert_eq!(places(&result["files"][0]), [place("SAS010", 1, 6)]);
    assert_eq!(mcp.ok("diagnose", json!({ "file": "good.sas" }))["valid"], true);
}

#[test]
fn navigates_with_one_based_positions() {
    let files =
        [("macros.sas", "/* é😀 */ %macro Report(ds); %mend Report;\n"), ("main.sas", "/* é😀 */ %report(a)\n")];
    let mut mcp = Mcp::start("navigate", &files);
    // `%macro ` begins in column 11 and the name in column 18.
    let definition = json!({ "file": "macros.sas", "line": 1, "column": 18, "end_line": 1, "end_column": 24 });
    let at_call = json!({ "file": "main.sas", "line": 1, "column": 12 });
    assert_eq!(mcp.ok("find_symbol", at_call.clone()), json!([definition]));
    let found = mcp.ok("find_symbol", json!({ "query": "report" }));
    assert_eq!(found[0]["file"], "macros.sas", "{found}");
    assert_eq!(found[0]["line"], 1);
    let references = mcp.ok("references", at_call.clone());
    let files: Vec<&str> = references.as_array().unwrap().iter().map(|item| item["file"].as_str().unwrap()).collect();
    assert!(files.contains(&"main.sas") && files.contains(&"macros.sas"), "{references}");
    let mut arguments = at_call.clone();
    arguments["new_name"] = json!("listing");
    let edits = mcp.ok("rename_edits", arguments);
    assert_eq!(edits[1]["file"], "main.sas", "{edits}");
    assert_eq!(edits[1]["edits"][0]["new_text"], "listing");
    assert_eq!(edits[1]["edits"][0]["column"], 12);
    let outline = mcp.ok("outline", json!({ "file": "macros.sas" }));
    assert_eq!((outline[0]["line"].as_u64(), outline[0]["column"].as_u64()), (Some(1), Some(11)), "{outline}");
    let explained = mcp.ok("explain_at", at_call);
    assert!(explained["text"].as_str().unwrap().to_lowercase().contains("report"), "{explained}");
    assert!(mcp.error("find_symbol", json!({ "file": "main.sas" })).starts_with("Invalid arguments: "));
    assert!(Path::new(&mcp.root).join("main.sas").exists());
}
