//! The `check` command, which checks files from the command line or from the hook of a coding agent, as
//! `docs/validation/CONTRACT.md` describes it.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use lsp_types::{DiagnosticSeverity, Url};
use serde_json::{Map, Value, json};

use crate::diagnostics::{self, Finding, Questions};
use crate::document::Document;
use crate::language::Dialect;
use crate::roots::{self, Roots};
use crate::settings::Settings;
use crate::text::Encoding;
use crate::validate::{finding_json, index_answers, reported, severity_name, summary};
use crate::workspace::{Workspace, is_source_file, source_files, spelling_key};

/// The agents whose hook input `--hook` reads.
#[derive(Clone, Copy, PartialEq)]
enum Agent {
    Claude,
    Codex,
    Copilot,
    Antigravity,
}

struct Options {
    roots: Vec<PathBuf>,
    json: bool,
    fail_on: DiagnosticSeverity,
    include_info: bool,
    hook: Option<Agent>,
    files: Vec<OsString>,
}

/// The largest hook input that is read.
const INPUT_LIMIT: u64 = 64 << 20;

/// Runs `check` with the arguments after the word `check`. A usage error gives the message.
pub fn run(arguments: Vec<OsString>) -> Result<ExitCode, String> {
    // A hook never fails because of its own problems, because exit code 2 tells the agent that the edit is wrong.
    if arguments.iter().any(|argument| argument == "--hook") {
        panic::set_hook(Box::new(|_| {}));
        let code = panic::catch_unwind(AssertUnwindSafe(|| {
            parse(arguments).ok().and_then(|options| Some(hook(&options, options.hook?)))
        }));
        return Ok(code.ok().flatten().unwrap_or(ExitCode::SUCCESS));
    }
    let options = parse(arguments)?;
    Ok(command(&options))
}

fn parse(arguments: Vec<OsString>) -> Result<Options, String> {
    let mut options = Options {
        roots: Vec::new(),
        json: false,
        fail_on: DiagnosticSeverity::WARNING,
        include_info: false,
        hook: None,
        files: Vec::new(),
    };
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        let mut value = |name: &str| {
            let value = arguments.next().ok_or_else(|| format!("{name} needs a value"))?;
            Ok::<OsString, String>(value)
        };
        match argument.to_string_lossy().as_ref() {
            "--root" => {
                let directory = value("--root")?;
                let path = std::path::absolute(&directory).ok().filter(|path| path.is_dir());
                options.roots.push(path.ok_or_else(|| format!("--root {}: not a directory", directory.display()))?);
            }
            "--format" => {
                options.json = match value("--format")?.to_str() {
                    Some("text") => false,
                    Some("json") => true,
                    _ => return Err("--format takes text or json".to_string()),
                };
            }
            "--fail-on" => {
                options.fail_on = match value("--fail-on")?.to_str() {
                    Some("error") => DiagnosticSeverity::ERROR,
                    Some("warning") => DiagnosticSeverity::WARNING,
                    _ => return Err("--fail-on takes error or warning".to_string()),
                };
            }
            "--include-info" => options.include_info = true,
            "--hook" => {
                options.hook = Some(match value("--hook")?.to_str() {
                    Some("claude") => Agent::Claude,
                    Some("codex") => Agent::Codex,
                    Some("copilot") => Agent::Copilot,
                    Some("antigravity") => Agent::Antigravity,
                    _ => return Err("--hook takes claude, codex, copilot or antigravity".to_string()),
                });
            }
            other if other.starts_with('-') => return Err(format!("unknown argument {other}")),
            _ => options.files.push(argument),
        }
    }
    if options.roots.is_empty() {
        let current = std::env::current_dir().map_err(|error| format!("the current directory: {error}"))?;
        options.roots.push(current);
    }
    Ok(options)
}

/// A file to check.
struct Target {
    given: String,
    document: Document,
    path: PathBuf,
}

/// Reads a file that is inside the roots.
fn target(roots: &Roots, given: &str) -> Result<Target, String> {
    let path = std::path::absolute(given).map_err(|error| format!("{given}: {error}"))?;
    if !roots.contains(&path) {
        return Err(roots::outside(given));
    }
    let bytes = std::fs::read(&path).map_err(|error| format!("{given}: {error}"))?;
    let uri = Url::from_file_path(&path).map_err(|()| format!("{given}: not a path of a file"))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let document = Document::new(uri, Dialect::from_path(&path), 0, text, Encoding::Utf16);
    Ok(Target { given: given.to_string(), document, path })
}

/// Returns the findings of each target, with the files of the workspace indexed that they need.
fn check(roots: Roots, settings: Settings, targets: &[Target], include_info: bool) -> Vec<Vec<Finding>> {
    let mut workspace = Workspace::new(Encoding::Utf16);
    workspace.settings = settings;
    workspace.roots = roots;
    let mut questions = Questions::default();
    for target in targets {
        questions.extend(diagnostics::questions(&workspace.settings, &target.document, include_info));
    }
    if !questions.is_empty() {
        let directories = workspace.roots.directories();
        let mut files: Vec<PathBuf> = directories.iter().flat_map(|root| source_files(root, true)).collect();
        for directory in workspace.settings.autocall_directories(directories) {
            files.extend(source_files(&directory, false));
        }
        // A target that the listing spells in another way keeps its own spelling, so that it is one file.
        for file in &mut files {
            if let Some(target) = targets.iter().find(|target| spelling_key(&target.path) == spelling_key(file)) {
                file.clone_from(&target.path);
            }
        }
        index_answers(&mut workspace, &files, &questions);
    }
    targets.iter().map(|target| reported(diagnostics::findings(&workspace, &target.document), include_info)).collect()
}

fn lines(path: &str, findings: &[Finding]) -> String {
    findings
        .iter()
        .map(|finding| {
            format!(
                "{path}:{}:{}: {} {} {} (hint: {})\n",
                finding.range.start.line + 1,
                finding.range.start.character + 1,
                severity_name(finding),
                finding.rule,
                finding.message,
                finding.hint
            )
        })
        .collect()
}

/// Writes to standard output and ignores a reader that has gone away.
fn write_out(text: &str) {
    let _ = io::stdout().write_all(text.as_bytes());
}

fn command(options: &Options) -> ExitCode {
    let roots = Roots::new(&options.roots);
    let mut targets = Vec::new();
    let mut failed = false;
    for file in &options.files {
        match target(&roots, &file.to_string_lossy()) {
            Ok(target) => targets.push(target),
            Err(message) => {
                eprintln!("sas-language-server: {message}");
                failed = true;
            }
        }
    }
    if failed {
        return ExitCode::from(2);
    }
    let found = check(roots, Settings::from_environment(), &targets, options.include_info);
    if options.json {
        let files: Vec<Value> = targets
            .iter()
            .zip(&found)
            .map(|(target, findings)| {
                json!({ "path": target.given, "findings": findings.iter().map(finding_json).collect::<Vec<_>>() })
            })
            .collect();
        write_out(&format!("{}\n", json!({ "files": files, "summary": summary(found.iter().flatten()) })));
    } else {
        for (target, findings) in targets.iter().zip(&found) {
            write_out(&lines(&target.given, findings));
        }
    }
    // LSP severities count down from error, so a finding at or above the threshold is not greater than it.
    let failing = found.iter().flatten().any(|finding| finding.severity() <= options.fail_on);
    if failing { ExitCode::from(1) } else { ExitCode::SUCCESS }
}

/// Returns the paths of the `*** Add File:`, `*** Update File:` and `*** Move to:` lines of a patch.
fn patch_paths(patch: &str, paths: &mut Vec<String>) {
    for line in patch.lines() {
        for marker in ["*** Add File: ", "*** Update File: ", "*** Move to: "] {
            if let Some(path) = line.trim_start().strip_prefix(marker) {
                paths.push(path.trim().to_string());
            }
        }
    }
}

/// Adds the patch paths of every string of a value.
fn patch_paths_of_strings(value: &Value, paths: &mut Vec<String>) {
    match value {
        Value::String(text) => patch_paths(text, paths),
        Value::Array(items) => items.iter().for_each(|item| patch_paths_of_strings(item, paths)),
        Value::Object(entries) => entries.values().for_each(|item| patch_paths_of_strings(item, paths)),
        _ => {}
    }
}

/// Returns the paths that the hook input of an agent names.
fn hook_paths(agent: Agent, input: &Value) -> Vec<String> {
    let mut paths = Vec::new();
    let text = |value: &Value| value.as_str().map(str::to_string);
    match agent {
        Agent::Claude => paths.extend(text(&input["tool_input"]["file_path"])),
        Agent::Codex => patch_paths_of_strings(&input["tool_input"], &mut paths),
        Agent::Copilot => {
            for arguments in [&input["toolArgs"], &input["tool_input"]] {
                // The arguments can arrive as an object or as the JSON text of one.
                let parsed = match arguments {
                    Value::String(json) => serde_json::from_str::<Value>(json).unwrap_or_else(|_| arguments.clone()),
                    _ => arguments.clone(),
                };
                if let Value::String(patch) = &parsed {
                    patch_paths(patch, &mut paths);
                }
                for field in ["filePath", "file_path", "path"] {
                    paths.extend(text(&parsed[field]));
                }
                if let Value::String(patch) = &parsed["input"] {
                    patch_paths(patch, &mut paths);
                }
            }
        }
        Agent::Antigravity => {
            let arguments = &input["toolCall"]["args"];
            paths.extend(text(&arguments["Path"]).or_else(|| text(&arguments["path"])));
        }
    }
    let mut seen = std::collections::HashSet::new();
    paths.retain(|path| is_source_file(Path::new(path)) && seen.insert(path.clone()));
    paths
}

fn hook(options: &Options, agent: Agent) -> ExitCode {
    let mut bytes = Vec::new();
    if io::stdin().lock().take(INPUT_LIMIT).read_to_end(&mut bytes).is_err() {
        return ExitCode::SUCCESS;
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let Ok(input) = serde_json::from_slice::<Value>(bytes) else { return ExitCode::SUCCESS };
    let roots = Roots::new(&options.roots);
    // A path that is outside the roots or cannot be read is not checked.
    let targets: Vec<Target> = hook_paths(agent, &input).iter().filter_map(|path| target(&roots, path).ok()).collect();
    if targets.is_empty() {
        return ExitCode::SUCCESS;
    }
    let found = check(roots, Settings::from_environment(), &targets, false);
    let text: String = targets.iter().zip(&found).map(|(target, findings)| lines(&target.given, findings)).collect();
    match agent {
        Agent::Claude | Agent::Codex if !text.is_empty() => {
            let _ = io::stderr().write_all(text.as_bytes());
            return ExitCode::from(2);
        }
        Agent::Claude | Agent::Codex => {}
        Agent::Copilot if !text.is_empty() => write_out(&format!("{}\n", json!({ "additionalContext": text }))),
        Agent::Copilot => {}
        Agent::Antigravity => {
            let mut output = Map::new();
            if !text.is_empty() {
                let result = [&input["result"], &input["toolCall"]["result"]]
                    .into_iter()
                    .find(|result| !result.is_null())
                    .map(|result| result.as_str().map_or_else(|| result.to_string(), str::to_string));
                let result = result.map(|result| format!("{result}\n\n")).unwrap_or_default();
                output.insert("overwriteResult".to_string(), Value::from(format!("{result}{text}")));
            }
            write_out(&format!("{}\n", Value::Object(output)));
        }
    }
    ExitCode::SUCCESS
}
