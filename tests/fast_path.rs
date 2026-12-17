//! Compares the findings of `validate_sas` in a running MCP server and of `check`, which index as little as they can,
//! with the findings against a fresh index of every file of the workspace. The workspaces are the grammar fixtures in
//! `tests/fixtures/grammar`, or `test/fixtures` of the tree-sitter-sas repository that `TREE_SITTER_SAS_DIR` names,
//! and a workspace whose files change between calls.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use lsp_types::Url;
use sas_language_server::diagnostics;
use sas_language_server::document::Document;
use sas_language_server::language::Dialect;
use sas_language_server::roots::Roots;
use sas_language_server::text::Encoding;
use sas_language_server::validate::{finding_json, reported};
use sas_language_server::workspace::{Workspace, parallel, read_symbols, source_files};
use serde_json::{Value, json};

struct Mcp {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Mcp {
    fn start(root: &Path) -> Mcp {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sas-language-server"))
            .args(["--mcp", "--root"])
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

    /// Returns the findings of `validate_sas` on a file.
    fn validate(&mut self, file: &str, include_info: bool) -> Value {
        self.findings(json!({ "file": file, "include_info": include_info }))
    }

    /// Returns the findings of `validate_sas` with any arguments.
    fn findings(&mut self, arguments: Value) -> Value {
        let request = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "validate_sas", "arguments": arguments },
        });
        writeln!(self.input, "{request}").unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        let result = &response["result"];
        assert_eq!(result["isError"], false, "{arguments}: {response}");
        result["structuredContent"]["result"]["findings"].clone()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Returns the findings of each file of a workspace against an index of all its files, without and with information.
fn full(root: &Path, files: &[PathBuf]) -> Vec<[Value; 2]> {
    let mut workspace = Workspace::new(Encoding::Utf16);
    workspace.roots = Roots::new(&[root.to_path_buf()]);
    workspace.indexed = files.iter().filter_map(|path| read_symbols(path, Encoding::Utf16)).collect();
    files
        .iter()
        .map(|path| {
            let text = String::from_utf8_lossy(&fs::read(path).unwrap()).into_owned();
            let uri = Url::from_file_path(path).unwrap();
            let document = Document::new(uri, Dialect::from_path(path), 0, text, Encoding::Utf16);
            [false, true].map(|include_info| {
                let found = reported(diagnostics::findings(&workspace, &document), include_info);
                found.iter().map(finding_json).collect()
            })
        })
        .collect()
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/")
}

/// Returns the findings of `check` on one file.
fn check(root: &Path, file: &str, include_info: bool) -> Value {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sas-language-server"));
    command.args(["check", "--format", "json", file]).current_dir(root).env_remove("SAS_LANGUAGE_SERVER_SETTINGS");
    if include_info {
        command.arg("--include-info");
    }
    let output = command.output().unwrap();
    let report: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{file}: {error}: {}", String::from_utf8_lossy(&output.stderr)));
    report["files"][0]["findings"].clone()
}

#[test]
fn agrees_with_a_full_index_on_every_fixture() {
    let fixtures = std::env::var_os("TREE_SITTER_SAS_DIR")
        .map(|repository| PathBuf::from(repository).join("test/fixtures"))
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/grammar"));
    let root = std::path::absolute(fixtures).unwrap();
    let files = source_files(&root, true);
    assert!(!files.is_empty(), "no files below {}", root.display());
    let expected = full(&root, &files);
    let mut mcp = Mcp::start(&root);
    // The second pass is answered from what the first one kept.
    for pass in 0..2 {
        for (path, expected) in files.iter().zip(&expected) {
            let file = relative(&root, path);
            for include_info in [false, true] {
                assert_eq!(mcp.validate(&file, include_info), expected[usize::from(include_info)], "{pass} {file}");
            }
            assert_eq!(mcp.validate(&file, true), expected[1], "{pass} {file} again");
        }
    }
    let cases: Vec<(String, &[Value; 2])> = files.iter().map(|path| relative(&root, path)).zip(&expected).collect();
    parallel(&cases, |(file, expected)| {
        for include_info in [false, true] {
            assert_eq!(check(&root, file, include_info), expected[usize::from(include_info)], "check {file}");
        }
    });
}

#[test]
fn sees_a_change_in_another_file() {
    let root = std::env::temp_dir().join(format!("sas-fast-path-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let definitions = root.join("definitions.sas");
    let main = root.join("main.sas");
    fs::write(&main, "title 'é &studyid';\n%report(x)\n%put &other;\n").unwrap();
    let mut mcp = Mcp::start(&root);
    let mut seen: Vec<[Value; 2]> = Vec::new();
    for text in [
        "%let nothing = 1;\n",
        "%let studyid = 1;\n%let other = 2;\n",
        "%macro report(ds); %mend;\n",
        "%let nothing = 22;\n",
    ] {
        fs::write(&definitions, text).unwrap();
        let files = [definitions.clone(), main.clone()];
        let expected = full(&root, &files)[1].clone();
        for include_info in [false, true, false, true] {
            let index = usize::from(include_info);
            assert_eq!(mcp.validate("main.sas", include_info), expected[index], "{text}");
            assert_eq!(check(&root, "main.sas", include_info), expected[index], "check {text}");
        }
        seen.push(expected);
    }
    // The changes of the other file change the findings, so the comparisons above would catch a stale index.
    assert_ne!(seen[0][0], seen[1][0]);
    assert_ne!(seen[1][1], seen[2][1]);
    drop(mcp);
    fs::remove_dir_all(root).unwrap();
}

/// Returns the findings of a repeated call in a running server after checking them against those of a new server,
/// which has nothing to reuse.
fn repeated(mcp: &mut Mcp, root: &Path, arguments: &Value) -> Value {
    let expected = Mcp::start(root).findings(arguments.clone());
    for call in 0..2 {
        assert_eq!(mcp.findings(arguments.clone()), expected, "call {call} of {arguments}");
    }
    expected
}

#[test]
fn a_kept_result_follows_includes_code_and_context() {
    let root = std::env::temp_dir().join(format!("sas-kept-result-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let included = root.join("setup.sas");
    let definitions = root.join("definitions.sas");
    let context = root.join("context.sas");
    fs::write(root.join("main.sas"), "%include \"setup.sas\";\n").unwrap();
    fs::write(&definitions, "%macro report(ds); %mend;\n").unwrap();
    fs::write(&context, "data a; run;\n").unwrap();
    let mut mcp = Mcp::start(&root);

    let main = json!({ "file": "main.sas" });
    let missing = repeated(&mut mcp, &root, &main);
    fs::write(&included, "").unwrap();
    let present = repeated(&mut mcp, &root, &main);
    assert_ne!(missing, present);
    fs::remove_file(&included).unwrap();
    assert_eq!(repeated(&mut mcp, &root, &main), missing);

    let code = json!({ "code": "%report(dsn=a)\n%include \"setup.sas\";\n", "context_file": "context.sas" });
    let first = repeated(&mut mcp, &root, &code);
    fs::write(&included, "").unwrap();
    let second = repeated(&mut mcp, &root, &code);
    assert_ne!(first, second);
    fs::write(&definitions, "%macro report(dsn); %mend;\n").unwrap();
    let third = repeated(&mut mcp, &root, &code);
    assert_ne!(second, third);
    fs::write(&context, "%macro report(other); %mend;\n").unwrap();
    repeated(&mut mcp, &root, &code);

    // The same combined text, once with the line in the context and once with it in the code.
    fs::write(&context, "proc sort data=a; run;\n").unwrap();
    let in_context = json!({ "code": "data b; run;\n", "context_file": "context.sas" });
    let before = repeated(&mut mcp, &root, &in_context);
    fs::write(&context, "").unwrap();
    let in_code = json!({ "code": "proc sort data=a; run;\ndata b; run;\n", "context_file": "context.sas" });
    assert_ne!(repeated(&mut mcp, &root, &in_code), before);

    drop(mcp);
    fs::remove_dir_all(root).unwrap();
}
