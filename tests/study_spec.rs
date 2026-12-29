//! Study-mode contract tests through the check CLI, the MCP agent tools and LSP.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

#[path = "study_spec/recheck.rs"]
mod recheck;
#[path = "study_spec/review_a.rs"]
mod review_a;
#[path = "study_spec/review_b.rs"]
mod review_b;
#[path = "study_spec/rules.rs"]
mod rules;
#[path = "study_spec/tools.rs"]
mod tools;
#[path = "study_spec/workbook.rs"]
mod workbook;

const SETTINGS: &str = "SAS_LANGUAGE_SERVER_SETTINGS";

struct Workspace {
    base: PathBuf,
    root: PathBuf,
}

impl Workspace {
    fn new(name: &str) -> Self {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("study-spec-{}-{name}", std::process::id()));
        let root = base.join("root");
        fs::create_dir_all(&root).unwrap();
        Self { base, root }
    }

    fn with_workbook(name: &str) -> Self {
        let workspace = Self::new(name);
        workbook::study(&workspace.root.join("study.xlsx"));
        workspace
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.root.join(name), text).unwrap();
    }

    fn command(&self, settings: &Value) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sas-language-server"));
        command.current_dir(&self.base).env(SETTINGS, settings.to_string());
        command
    }

    fn check(&self, settings: Value, files: &[&str]) -> (i32, Value, String) {
        let output = self
            .command(&settings)
            .args(["check", "--format", "json", "--root"])
            .arg(&self.root)
            .args(files.iter().map(|file| self.root.join(file)))
            .output()
            .unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        let status = output.status.code().unwrap();
        assert_ne!(status, 2, "check could not run: {stderr}");
        let report = serde_json::from_slice(&output.stdout).unwrap();
        (status, report, stderr)
    }

    fn mcp(&self, settings: Value) -> Mcp {
        let stderr = File::create(self.base.join("mcp.stderr")).unwrap();
        let mut child = self
            .command(&settings)
            .arg("--mcp")
            .arg("--root")
            .arg(&self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Mcp { child, input, output }
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

struct Mcp {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Mcp {
    fn request(&mut self, method: &str, params: Value) -> Value {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(self.input, "{request}").unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).expect("MCP JSON-RPC response");
        assert_eq!(response["id"], 1, "{response}");
        assert!(response.get("error").is_none(), "{request}: {response}");
        response["result"].clone()
    }

    fn call(&mut self, tool: &str, arguments: &Value) -> Value {
        self.request("tools/call", json!({"name": tool, "arguments": arguments}))
    }

    fn ok(&mut self, tool: &str, arguments: Value) -> Value {
        let result = self.call(tool, &arguments);
        assert_eq!(result["isError"], false, "{tool} {arguments}: {result}");
        result["structuredContent"]["result"].clone()
    }

    fn error(&mut self, tool: &str, arguments: Value) -> String {
        let result = self.call(tool, &arguments);
        assert_eq!(result["isError"], true, "{tool} {arguments}: {result}");
        result["content"][0]["text"].as_str().unwrap().to_owned()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn study_settings() -> Value {
    json!({"specWorkbooks": ["study.xlsx"]})
}

type ExpectedFinding<'a> = (&'a str, u64, u64, &'a [&'a str]);

fn assert_findings(result: &Value, expected: &[ExpectedFinding<'_>]) {
    let mut findings: Vec<_> = result["findings"]
        .as_array()
        .expect("findings array")
        .iter()
        .filter(|finding| {
            matches!(finding["rule"].as_str(), Some("SAS040" | "SAS041" | "SAS042" | "SAS043" | "SAS044"))
        })
        .collect();
    let position = |finding: &Value| (finding["line"].as_u64().unwrap(), finding["column"].as_u64().unwrap());
    findings.sort_by_key(|finding| position(finding));
    let actual: Vec<_> = findings
        .iter()
        .map(|finding| {
            let (line, column) = position(finding);
            (finding["rule"].as_str().unwrap(), line, column)
        })
        .collect();
    let mut expected = expected.to_vec();
    expected.sort_by_key(|&(_, line, column, _)| (line, column));
    let positions: Vec<_> = expected.iter().map(|&(rule, line, column, _)| (rule, line, column)).collect();
    assert_eq!(actual, positions, "{result}");
    for (finding, (_, _, _, names)) in findings.iter().zip(expected) {
        assert_eq!(finding["severity"], "warning", "{finding}");
        assert!(finding["hint"].as_str().is_some_and(|hint| !hint.trim().is_empty()), "{finding}");
        assert!(finding["end_line"].as_u64().is_some(), "{finding}");
        assert!(finding["end_column"].as_u64().is_some(), "{finding}");
        let message = finding["message"].as_str().unwrap();
        for name in names {
            assert!(message.contains(name), "{name} is missing from {message}");
        }
    }
}
