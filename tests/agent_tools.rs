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
        Mcp::serve(root.clone(), &[root], None)
    }

    /// Starts a server on roots, with the settings variable when `settings` is given. `base` is removed at the end.
    fn serve(base: PathBuf, roots: &[PathBuf], settings: Option<&str>) -> Mcp {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sas-language-server"));
        command.arg("--mcp").env_remove("SAS_LANGUAGE_SERVER_SETTINGS");
        for root in roots {
            command.arg("--root").arg(root);
        }
        if let Some(settings) = settings {
            command.env("SAS_LANGUAGE_SERVER_SETTINGS", settings);
        }
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Mcp { child, input, output, root: base }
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
    let files = [("a.sas", "%put &nowhere;\n"), ("hint.sas", "%macro m; %local unused; %mend m;\n")];
    let mut mcp = Mcp::start("info", &files);
    // SAS006 is a warning, so it is reported with and without `include_info`.
    for arguments in [json!({ "file": "a.sas" }), json!({ "file": "a.sas", "include_info": true })] {
        let result = mcp.ok("validate_sas", arguments.clone());
        assert_eq!(places(&result), [place("SAS006", 1, 7)], "{arguments}");
        assert_eq!(result["findings"][0]["severity"], "warning");
        assert_eq!(
            (result["findings"][0]["end_line"].as_u64(), result["findings"][0]["end_column"].as_u64()),
            (Some(1), Some(14))
        );
        assert_eq!(result["summary"], json!({ "errors": 0, "warnings": 1, "info": 0 }), "{arguments}");
        assert_eq!(result["valid"], true);
    }
    // SAS007 is a hint, which only `include_info` adds.
    assert_eq!(places(&mcp.ok("validate_sas", json!({ "file": "hint.sas" }))), []);
    let result = mcp.ok("validate_sas", json!({ "file": "hint.sas", "include_info": true }));
    assert_eq!(result["findings"].as_array().unwrap().len(), 1, "{result}");
    assert_eq!(result["findings"][0]["rule"], "SAS007");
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
fn check_spec_returns_the_json_of_spec() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/spec");
    let read = |name: &str| fs::read_to_string(fixture.join(name)).unwrap().replace("\r\n", "\n");
    let program = read("full.sas");
    let changed = program.replace("AVAL num ADT", "AVAL char ADT");
    let base =
        tree("check-spec", &[("root/good.sas", &program), ("root/bad.sas", &changed), ("outside.sas", &program)]);
    let root = base.join("root");
    for folder in ["root/spec", "root/partial", "root/newer", "outside-spec"] {
        fs::create_dir_all(base.join(folder)).unwrap();
        for entry in fs::read_dir(fixture.join("full")).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), base.join(folder).join(entry.file_name())).unwrap();
        }
    }
    fs::remove_file(root.join("partial/rules.json")).unwrap();
    fs::write(root.join("newer/specdata.json"), "{\"schema\": 2}").unwrap();
    let mut mcp = Mcp::serve(base.clone(), std::slice::from_ref(&root), None);
    let result = mcp.ok("check_spec", json!({ "file": "good.sas", "spec_dir": "spec" }));
    assert_eq!(result["differences"], json!([]), "{result}");
    assert_eq!((&result["count"], &result["not_checked"]), (&json!(0), &json!([])));
    let result = mcp.ok("check_spec", json!({ "file": "bad.sas", "spec_dir": "partial" }));
    let expected = json!([{ "area": "VARIABLE", "row": 15, "line": 6, "message": "AVAL type char, spec num" }]);
    assert_eq!(result["differences"], expected, "{result}");
    assert_eq!((&result["count"], &result["not_checked"]), (&json!(1), &json!(["rules"])));
    assert!(result["program"].as_str().unwrap().ends_with("bad.sas"), "{result}");
    assert!(result["spec"].as_str().unwrap().ends_with("partial"), "{result}");
    let output = Command::new(env!("CARGO_BIN_EXE_sas-language-server"))
        .args(["spec", "--format", "json", "bad.sas", "partial"])
        .current_dir(&root)
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    for key in ["differences", "not_checked", "count"] {
        assert_eq!(result[key], report[key], "{key}");
    }
    for (file, spec_dir, given) in [
        ("../outside.sas", "spec", "../outside.sas"),
        ("../missing.sas", "spec", "../missing.sas"),
        ("good.sas", "../outside-spec", "../outside-spec"),
        ("good.sas", "../no-spec", "../no-spec"),
    ] {
        let message = mcp.error("check_spec", json!({ "file": file, "spec_dir": spec_dir }));
        assert_eq!(message, format!("Path is outside the workspace roots: {given}"));
    }
    for arguments in [json!({}), json!({ "file": "good.sas" }), json!({ "spec_dir": "spec" })] {
        assert!(mcp.error("check_spec", arguments).starts_with("Invalid arguments: "));
    }
    let missing = mcp.error("check_spec", json!({ "file": "none.sas", "spec_dir": "spec" }));
    assert!(missing.starts_with("File not found: "), "{missing}");
    let newer = mcp.error("check_spec", json!({ "file": "good.sas", "spec_dir": "newer" }));
    assert!(newer.to_lowercase().contains("schema"), "{newer}");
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

/// Returns a new directory with the files, whose folders are created.
fn tree(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let base = std::env::temp_dir().join(format!("sas-agent-tools-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    for (file, text) in files {
        let path = base.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    base
}

/// Makes `link` a junction, or a symbolic link elsewhere, to the directory `target`, replacing an earlier link.
fn link(link: &Path, target: &Path) {
    #[cfg(windows)]
    {
        let _ = fs::remove_dir(link);
        let made = Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).output().unwrap();
        assert!(made.status.success(), "{made:?}");
    }
    #[cfg(unix)]
    {
        let _ = fs::remove_file(link);
        std::os::unix::fs::symlink(target, link).unwrap();
    }
}

/// A file outside every root, longer than the files inside, so that its stamp differs from theirs.
const SECRET: &str = "%let secret_variable = 1;\ndata secretlib.secret_table; run;\n%macro secret_macro; %mend;\n\
                      proc sort data=a; run;\n";

#[test]
fn closes_a_document_whose_junction_now_leads_outside_the_roots() {
    let base = tree("retarget", &[("root/inner/x.sas", "data a; run;\n"), ("outside/x.sas", SECRET)]);
    let root = base.join("root");
    link(&root.join("link"), &root.join("inner"));
    let mut mcp = Mcp::serve(base.clone(), std::slice::from_ref(&root), None);
    mcp.ok("sas_document_symbols", json!({ "file": "link/x.sas" }));
    link(&root.join("link"), &base.join("outside"));
    assert_eq!(mcp.ok("sas_workspace_symbols", json!({ "query": "secret" })), json!([]));
    assert!(mcp.error("sas_hover", json!({ "file": "link/x.sas", "line": 0, "character": 0 })).contains("outside"));
}

#[test]
fn does_not_read_a_root_that_was_retargeted_to_an_outside_folder() {
    let base = tree("root-retarget", &[("inner/x.sas", "data a; run;\n"), ("outside/y.sas", SECRET)]);
    let root = base.join("root");
    link(&root, &base.join("inner"));
    let mut mcp = Mcp::serve(base.clone(), std::slice::from_ref(&root), None);
    mcp.ok("sas_workspace_symbols", json!({ "query": "" }));
    assert_eq!(mcp.ok("diagnose", json!({})), json!({ "files": [] }));
    link(&root, &base.join("outside"));
    assert_eq!(mcp.ok("sas_workspace_symbols", json!({ "query": "secret" })), json!([]));
    assert_eq!(mcp.ok("find_symbol", json!({ "query": "secret" })), json!([]));
    assert_eq!(mcp.ok("diagnose", json!({})), json!({ "files": [] }));
}

#[test]
fn does_not_trust_a_root_retargeted_before_the_first_call() {
    let base = tree("root-retarget-early", &[("inner/x.sas", "data a; run;\n"), ("outside/y.sas", SECRET)]);
    let root = base.join("root");
    link(&root, &base.join("inner"));
    let mut mcp = Mcp::serve(base.clone(), std::slice::from_ref(&root), None);
    // A call that fails its argument check waits for the start of the server without creating a state.
    mcp.error("validate_sas", json!({}));
    link(&root, &base.join("outside"));
    assert_eq!(mcp.ok("diagnose", json!({})), json!({ "files": [] }));
    assert_eq!(mcp.ok("find_symbol", json!({ "query": "secret" })), json!([]));
}

#[test]
fn an_autocall_folder_outside_the_roots_gives_macro_definitions_only() {
    let calls = "%secret_macro(q=1)\n%put &secret_variable;\nfootnote '&secret_variable';\n";
    let base = tree("autocall-outside", &[("root/calls.sas", calls), ("autocall/secret_macro.sas", SECRET)]);
    let settings = json!({ "autocall": [base.join("autocall")] }).to_string();
    let mut mcp = Mcp::serve(base.clone(), &[base.join("root")], Some(&settings));
    let result = mcp.ok("validate_sas", json!({ "file": "calls.sas" }));
    assert_eq!(places(&result), [place("SAS027", 1, 15), place("SAS006", 2, 7)], "{result}");
    assert_eq!(mcp.ok("find_symbol", json!({ "query": "secret" })), json!([]));
    assert_eq!(mcp.ok("find_symbol", json!({ "file": "calls.sas", "line": 1, "column": 3 })), json!([]));
    assert_eq!(mcp.ok("sas_workspace_symbols", json!({ "query": "secret_table" })), json!([]));
    assert_eq!(
        mcp.ok("sas_workspace_symbols", json!({ "query": "secret_variable" }))
            .as_array()
            .unwrap()
            .iter()
            .filter(|symbol| symbol["location"]["uri"].as_str().unwrap().contains("autocall/"))
            .count(),
        0
    );
}

#[test]
fn leaves_out_an_autocall_folder_that_a_link_inside_a_root_leads_to() {
    let base = tree("autocall-link", &[("root/a.sas", "data a; run;\n"), ("autocall/secret_macro.sas", SECRET)]);
    let root = base.join("root");
    link(&root.join("link"), &base.join("autocall"));
    let mut mcp = Mcp::serve(base.clone(), std::slice::from_ref(&root), Some(r#"{"autocall":["link"]}"#));
    assert_eq!(mcp.ok("diagnose", json!({})), json!({ "files": [] }));
    assert_eq!(mcp.ok("find_symbol", json!({ "query": "secret" })), json!([]));
}

#[test]
fn diagnoses_the_files_of_every_root_with_relative_paths() {
    let bad = "proc sort data=a; run;\n";
    let base = tree("two-roots", &[("one/a.sas", bad), ("two/sub/b.sas", bad)]);
    let mut mcp = Mcp::serve(base.clone(), &[base.join("one"), base.join("two")], None);
    let result = mcp.ok("diagnose", json!({}));
    let files: Vec<&str> =
        result["files"].as_array().unwrap().iter().map(|file| file["file"].as_str().unwrap()).collect();
    assert_eq!(files, ["a.sas", "sub/b.sas"]);
}

#[test]
fn diagnose_names_a_shadowed_file_of_the_second_root_by_its_absolute_path() {
    let base = tree("shadowed", &[("one/build.sas", "data a; run;\n"), ("two/build.sas", "proc sort data=a; run;\n")]);
    let mut mcp = Mcp::serve(base.clone(), &[base.join("one"), base.join("two")], None);
    let file = mcp.ok("diagnose", json!({}))["files"][0]["file"].as_str().unwrap().to_string();
    assert!(file.ends_with("two/build.sas") && file != "build.sas", "{file}");
    assert_eq!(mcp.ok("validate_sas", json!({ "file": file }))["valid"], false);
}

#[test]
fn takes_back_a_relative_path_of_the_second_root() {
    let bad = "proc sort data=a; run;\n";
    let base = tree("second-root", &[("one/a.sas", "data a; run;\n"), ("two/sub/b.sas", bad)]);
    let mut mcp = Mcp::serve(base.clone(), &[base.join("one"), base.join("two")], None);
    let result = mcp.ok("validate_sas", json!({ "file": "sub/b.sas" }));
    assert_eq!(result["valid"], false, "{result}");
    assert_eq!(mcp.ok("outline", json!({ "file": "sub/b.sas" })).as_array().map(Vec::len), Some(1));
}

#[test]
fn renames_and_references_leave_out_an_autocall_folder_outside_the_roots() {
    let calls = "%secret_macro(q=1)\n";
    let base = tree("rename-outside", &[("root/calls.sas", calls), ("autocall/secret_macro.sas", SECRET)]);
    let settings = json!({ "autocall": [base.join("autocall")] }).to_string();
    let mut mcp = Mcp::serve(base.clone(), &[base.join("root")], Some(&settings));
    let position = json!({ "file": "calls.sas", "line": 1, "column": 3 });
    let mut rename = position.clone();
    rename["new_name"] = json!("other_macro");
    let result = mcp.ok("references", position);
    let outside = result.as_array().unwrap().iter().filter(|item| item["file"].as_str().unwrap().contains("autocall"));
    assert_eq!(outside.count(), 0, "{result}");
    assert!(mcp.error("rename_edits", rename).contains("outside the workspace roots"));
}

#[test]
fn an_error_after_200_warnings_makes_a_result_invalid() {
    let text = "data a; goto x; run;\n".repeat(250) + "proc sort data=a; run;\n";
    let mut mcp = Mcp::start("truncated", &[("many.sas", &text), ("good.sas", "data a; run;\n")]);
    let result = mcp.ok("validate_sas", json!({ "file": "many.sas" }));
    assert_eq!(result["valid"], false);
    assert_eq!(result["summary"], json!({ "errors": 1, "warnings": 250, "info": 0 }));
    assert_eq!(result["truncated"], true);
    assert_eq!(places(&result).len(), 200);
    assert_eq!(places(&result).last(), Some(&place("SAS010", 251, 6)));
    let entry = &mcp.ok("diagnose", json!({}))["files"][0];
    assert_eq!((entry["errors"].as_u64(), entry["warnings"].as_u64()), (Some(1), Some(250)));
    assert_eq!(entry["truncated"], true);
    assert_eq!(mcp.ok("validate_sas", json!({ "file": "good.sas" })).get("truncated"), None);
}
