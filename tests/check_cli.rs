//! Runs `sas-language-server check` as a child process, with files on the command line and with sample hook input of
//! each agent on standard input.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

/// A PROC SORT without BY, which is SAS010, an error.
const BAD: &str = "/* é😀 */ proc sort data=a; run;\n";
const GOOD: &str = "data a; x = 1; run;\n";
/// An ODS destination that is never closed, which is SAS023, a warning.
const WARNING: &str = "ods rtf file='report.rtf';\n";

/// A new temporary directory with a root that holds `bad.sas`, `good.sas` and `warning.sas`, and beside the root a
/// file `outside.sas` with an error.
fn fixtures(name: &str) -> (PathBuf, PathBuf) {
    let base = std::env::temp_dir().join(format!("sas-check-cli-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let root = base.join("root");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("bad.sas"), BAD).unwrap();
    fs::write(root.join("good.sas"), GOOD).unwrap();
    fs::write(root.join("warning.sas"), WARNING).unwrap();
    fs::write(base.join("outside.sas"), BAD).unwrap();
    (base, root)
}

/// Runs the executable in a directory with standard input, and returns the exit code, standard output and standard
/// error.
fn run(directory: &Path, arguments: &[&str], input: &str) -> (i32, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_sas-language-server"))
        .args(arguments)
        .current_dir(directory)
        .env_remove("SAS_LANGUAGE_SERVER_SETTINGS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A process that does not read its input can close the pipe before the write ends.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let output = child.wait_with_output().unwrap();
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    (output.status.code().unwrap(), text(output.stdout), text(output.stderr))
}

fn silent() -> (i32, String, String) {
    (0, String::new(), String::new())
}

#[test]
fn reports_findings_as_text_with_one_based_utf16_columns() {
    let (base, root) = fixtures("text");
    let (code, stdout, stderr) = run(&root, &["check", "bad.sas", "good.sas"], "");
    assert_eq!((code, stderr.as_str()), (1, ""));
    assert!(stdout.starts_with("bad.sas:1:16: error SAS010 "), "{stdout}");
    assert!(stdout.contains(" (hint: "), "{stdout}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert_eq!(run(&root, &["check", "good.sas"], ""), silent());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn reports_json_with_every_file_and_follows_the_threshold() {
    let (base, root) = fixtures("json");
    let (code, stdout, _) = run(&root, &["check", "--format", "json", "warning.sas", "good.sas"], "");
    assert_eq!(code, 1);
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["files"][0]["path"], "warning.sas");
    assert_eq!(report["files"][0]["findings"][0]["rule"], "SAS023");
    assert_eq!(report["files"][0]["findings"][0]["severity"], "warning");
    assert_eq!(report["files"][1], json!({ "path": "good.sas", "findings": [] }));
    assert_eq!(report["summary"], json!({ "errors": 0, "warnings": 1, "info": 0 }));
    assert_eq!(run(&root, &["check", "--fail-on", "error", "warning.sas"], "").0, 0);
    assert_eq!(run(&root, &["check", "--fail-on", "error", "bad.sas"], "").0, 1);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn exits_with_2_for_a_usage_error_or_a_file_that_it_cannot_read() {
    let (base, root) = fixtures("usage");
    for arguments in [
        vec!["check", "--format", "xml", "good.sas"],
        vec!["check", "--unknown"],
        vec!["check", "--root", "missing-directory", "good.sas"],
        vec!["check", "missing.sas"],
    ] {
        let (code, stdout, stderr) = run(&root, &arguments, "");
        assert_eq!(code, 2, "{arguments:?}");
        assert!(stdout.is_empty() && !stderr.is_empty(), "{arguments:?}: {stdout}{stderr}");
    }
    // A file outside the roots gives the same message whether it exists or not.
    for path in ["../outside.sas", "../missing.sas"] {
        let (code, _, stderr) = run(&root, &["check", path], "");
        assert_eq!(code, 2);
        assert_eq!(stderr, format!("sas-language-server: Path is outside the workspace roots: {path}\n"));
    }
    // A root given on the command line replaces the current directory.
    let (code, stdout, _) = run(&base, &["check", "--root", "root", "root/bad.sas"], "");
    assert_eq!(code, 1, "{stdout}");
    assert_eq!(run(&base, &["check", "--root", "root", "outside.sas"], "").0, 2);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn resolves_macros_of_other_files_and_leaves_out_info_unless_asked() {
    let (base, root) = fixtures("workspace");
    fs::write(root.join("macros.sas"), "%macro report(ds); %mend report;\n").unwrap();
    fs::write(root.join("call.sas"), "%report(dat=a)\n%nowhere(1)\n").unwrap();
    let (_, stdout, _) = run(&root, &["check", "call.sas"], "");
    assert!(stdout.contains("SAS027"), "{stdout}");
    assert!(!stdout.contains("SAS026"), "{stdout}");
    let (_, stdout, _) = run(&root, &["check", "--include-info", "call.sas"], "");
    assert!(stdout.contains("call.sas:2:1: info SAS026 "), "{stdout}");
    fs::remove_dir_all(base).unwrap();
}

/// The hook input of Claude Code after an edit.
fn claude_input(root: &Path, file: &Path) -> String {
    json!({
        "session_id": "abc123", "cwd": root, "hook_event_name": "PostToolUse", "tool_name": "Edit",
        "tool_input": { "file_path": file, "old_string": "a", "new_string": "b" },
        "tool_response": { "filePath": file, "success": true },
    })
    .to_string()
}

#[test]
fn claude_hook_reports_findings_on_standard_error_with_exit_code_2() {
    let (base, root) = fixtures("claude");
    let arguments = ["check", "--hook", "claude"];
    let (code, stdout, stderr) = run(&root, &arguments, &claude_input(&root, &root.join("bad.sas")));
    assert_eq!((code, stdout.as_str()), (2, ""));
    assert!(stderr.contains("bad.sas:1:16: error SAS010 "), "{stderr}");
    assert_eq!(run(&root, &arguments, &claude_input(&root, &root.join("good.sas"))), silent());
    // VS Code can run this hook with its own camelCase input.
    let camel = json!({ "toolName": "editFiles", "toolArgs": { "filePath": root.join("bad.sas") } }).to_string();
    assert_eq!(run(&root, &arguments, &camel), silent());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn codex_hook_checks_the_files_of_a_patch() {
    let (base, root) = fixtures("codex");
    let patch = "*** Begin Patch\n*** Update File: good.sas\n@@\n-a\n+b\n*** Add File: bad.sas\n+x\n\
                 *** Update File: notes.md\n*** Update File: old.sas\n*** Move to: warning.sas\n*** End Patch\n";
    let input = json!({
        "session_id": "s", "hook_event_name": "PostToolUse", "tool_name": "apply_patch",
        "tool_input": { "command": patch }, "tool_response": "Success",
    });
    let (code, stdout, stderr) = run(&root, &["check", "--hook", "codex"], &input.to_string());
    assert_eq!((code, stdout.as_str()), (2, ""));
    assert!(stderr.contains("bad.sas:1:16: error SAS010 "), "{stderr}");
    assert!(stderr.contains("warning.sas:1:1: warning SAS023 "), "{stderr}");
    assert!(!stderr.contains("good.sas"), "{stderr}");
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn copilot_hook_returns_additional_context() {
    let (base, root) = fixtures("copilot");
    let file = root.join("bad.sas");
    let inputs = [
        json!({ "timestamp": 1, "cwd": root, "toolName": "edit", "toolArgs": json!({ "path": file }).to_string() }),
        json!({ "toolName": "edit", "toolArgs": { "filePath": file } }),
        json!({ "hook_event_name": "PostToolUse", "tool_name": "editFiles", "tool_input": { "file_path": file } }),
        json!({ "toolName": "apply_patch", "toolArgs": "*** Begin Patch\n*** Update File: bad.sas\n*** End Patch" }),
        json!({ "toolName": "apply_patch", "tool_input": { "input": "*** Add File: bad.sas\n+x" } }),
    ];
    for input in inputs {
        let (code, stdout, stderr) = run(&root, &["check", "--hook", "copilot"], &input.to_string());
        assert_eq!((code, stderr.as_str()), (0, ""), "{input}");
        let output: Value = serde_json::from_str(&stdout).unwrap_or_else(|error| panic!("{input}: {error}"));
        assert!(output["additionalContext"].as_str().unwrap().contains("error SAS010 "), "{input}: {output}");
    }
    let good = json!({ "toolName": "edit", "toolArgs": { "path": root.join("good.sas") } }).to_string();
    assert_eq!(run(&root, &["check", "--hook", "copilot"], &good), silent());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn antigravity_hook_appends_findings_to_the_result() {
    let (base, root) = fixtures("antigravity");
    let arguments = ["check", "--hook", "antigravity"];
    for key in ["Path", "path"] {
        let input = json!({
            "toolCall": { "name": "write_file", "args": { key: root.join("bad.sas") } },
            "result": "Wrote the file.",
        });
        let (code, stdout, stderr) = run(&root, &arguments, &input.to_string());
        assert_eq!((code, stderr.as_str()), (0, ""));
        let output: Value = serde_json::from_str(&stdout).unwrap();
        let text = output["overwriteResult"].as_str().unwrap();
        assert!(text.starts_with("Wrote the file.\n\n"), "{text}");
        assert!(text.contains("error SAS010 "), "{text}");
    }
    let good = json!({ "toolCall": { "name": "edit_file", "args": { "Path": root.join("good.sas") } } }).to_string();
    assert_eq!(run(&root, &arguments, &good), (0, "{}\n".to_string(), String::new()));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn hooks_say_nothing_about_their_own_problems() {
    let (base, root) = fixtures("hook-problems");
    let outside = claude_input(&root, &base.join("outside.sas"));
    let traversal = claude_input(&root, Path::new("../outside.sas"));
    let missing = claude_input(&root, &root.join("missing.sas"));
    let not_sas = claude_input(&root, &root.join("notes.md"));
    let bad = claude_input(&root, &root.join("bad.sas"));
    for input in ["", "not json", "[1,2]", "{}", &outside, &traversal, &missing, &not_sas] {
        assert_eq!(run(&root, &["check", "--hook", "claude"], input), silent(), "{input}");
    }
    for arguments in [
        vec!["check", "--hook"],
        vec!["check", "--hook", "unknown"],
        vec!["check", "--hook", "claude", "--root", "missing-directory"],
        vec!["check", "--hook", "claude", "--unknown"],
    ] {
        assert_eq!(run(&root, &arguments, &bad), silent(), "{arguments:?}");
    }
    fs::remove_dir_all(base).unwrap();
}
