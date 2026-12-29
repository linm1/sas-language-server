//! Study evaluation harness for `docs/study/SPEC.md` section 7.2.
//!
//! Runs against a real or synthetic study when `SAS_STUDY_EVAL` names a JSON configuration file and passes with a note
//! on standard error when `SAS_STUDY_EVAL` is unset.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(120);
const BATCH: usize = 30;
const MAX_ARG_CHARS: usize = 20_000;

const SEED_CLASSES: [&str; 4] = ["spec_variable", "codelist_value", "catalog_keyword", "catalog_required"];

const WHERE_KEYWORDS: [&str; 25] = [
    "AND", "OR", "NOT", "IN", "EQ", "NE", "GT", "LT", "GE", "LE", "LIKE", "BETWEEN", "IS", "NULL", "MISSING",
    "CONTAINS", "SAME", "ALSO", "KEEP", "DROP", "WHERE", "RENAME", "OBS", "FIRSTOBS", "END",
];

const COMP_PREV_KEYWORDS: [&str; 10] = ["IF", "WHERE", "WHEN", "ON", "HAVING", "AND", "OR", "NOT", "WHILE", "UNTIL"];

const COMP_NEXT_KEYWORDS: [&str; 22] = [
    "AND",
    "OR",
    "THEN",
    "ELSE",
    "DO",
    "WHEN",
    "END",
    "GROUP",
    "ORDER",
    "HAVING",
    "ON",
    "WHERE",
    "LEFT",
    "RIGHT",
    "INNER",
    "FULL",
    "CROSS",
    "JOIN",
    "OUTER",
    "UNION",
    "EXCEPT",
    "INTERSECT",
];

#[derive(Deserialize)]
struct EvalConfig {
    root: String,
    #[serde(default)]
    programs: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    settings: Value,
    #[serde(default)]
    known: Vec<KnownFinding>,
}

#[derive(Deserialize)]
struct KnownFinding {
    file: String,
    line: usize,
    rule: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Finding {
    rule: String,
    severity: String,
    line: usize,
    column: usize,
    end_line: usize,
    end_column: usize,
    message: String,
    hint: String,
}

impl Finding {
    fn to_json(&self) -> Value {
        json!({
            "rule": self.rule,
            "severity": self.severity,
            "line": self.line,
            "column": self.column,
            "end_line": self.end_line,
            "end_column": self.end_column,
            "message": self.message,
            "hint": self.hint,
        })
    }
}

/// Column adjustment for baseline findings on the edited line after a line-preserving mutation.
#[derive(Clone, Debug, PartialEq, Eq)]
struct EditShift {
    end_line: usize,
    end_col: usize,
    col_delta: isize,
}

impl EditShift {
    fn from_span(text: &str, start: usize, end: usize, replacement: &str) -> EditShift {
        let (start_line, start_col) = line_col_utf16(text, start);
        let (end_line, end_col) = line_col_utf16(text, end);
        let col_delta = if start_line == end_line {
            replacement.encode_utf16().count() as isize - (end_col - start_col) as isize
        } else {
            let rep_tail = replacement.rsplit('\n').next().unwrap_or("").encode_utf16().count() as isize;
            rep_tail - (end_col - 1) as isize
        };
        EditShift { end_line, end_col, col_delta }
    }

    fn shift_col(&self, line: usize, col: usize) -> usize {
        if line == self.end_line && col >= self.end_col { (col as isize + self.col_delta).max(1) as usize } else { col }
    }
}

#[derive(Clone, Debug)]
struct Seed {
    class: &'static str,
    file: String,
    anchor_line: usize,
    mutated_line: usize,
    call_line: Option<usize>,
    expected_rule: &'static str,
    edit: EditShift,
    text: String,
}

struct SeedScore {
    detected: bool,
    new_findings: Vec<(Finding, bool)>,
}

#[derive(Clone)]
struct SpecInfo {
    spec_enabled: bool,
    datasets: BTreeMap<String, BTreeSet<String>>,
    dataset_librefs: BTreeMap<String, Option<BTreeSet<String>>>,
    codelists: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
    variable_notes: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

impl Default for SpecInfo {
    fn default() -> Self {
        Self {
            spec_enabled: true,
            datasets: BTreeMap::new(),
            dataset_librefs: BTreeMap::new(),
            codelists: BTreeMap::new(),
            variable_notes: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Default)]
struct CatalogMacro {
    params: BTreeMap<String, bool>,
    prefix_params: BTreeSet<String>,
}

#[derive(Default)]
struct CatalogInfo {
    macros: BTreeMap<String, CatalogMacro>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharKind {
    Code,
    Comment,
    SingleQuote,
    DoubleQuote,
}

#[derive(Debug, PartialEq, Eq)]
enum PrevToken {
    StmtStart,
    AllowedOpenParen,
    Keyword(String),
    Other,
}

#[derive(Debug, PartialEq, Eq)]
enum NextToken {
    StmtEnd,
    CloseParen,
    Word(String),
    Other,
}

fn manifest() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn normalize_rel(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_string()
}

fn is_excluded(rel: &str, is_dir: bool, excludes: &[String]) -> bool {
    excludes.iter().any(|ex| {
        if ex.ends_with('/') {
            let candidate = if is_dir { format!("{rel}/") } else { rel.to_string() };
            candidate.starts_with(ex) || candidate.contains(&format!("/{ex}"))
        } else {
            rel == ex || rel.starts_with(&format!("{ex}/"))
        }
    })
}

fn collect_sas_files(dir: &Path, root: &Path, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == ".git" || name == "target" {
                continue;
            }
            collect_sas_files(&path, root, out);
        } else if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("sas"))
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push(normalize_rel(&rel.to_string_lossy()));
        }
    }
}

fn discover_programs(root: &Path, config: &EvalConfig) -> Vec<String> {
    let mut raw = Vec::new();
    if config.programs.is_empty() {
        collect_sas_files(root, root, &mut raw);
    } else {
        for item in &config.programs {
            let full = root.join(item);
            if full.is_dir() {
                collect_sas_files(&full, root, &mut raw);
            } else {
                raw.push(normalize_rel(item));
            }
        }
    }
    let excludes: Vec<String> = config.exclude.iter().map(|e| normalize_rel(e)).collect();
    let mut unique = BTreeSet::new();
    for prog in raw {
        if !is_excluded(&prog, false, &excludes) {
            unique.insert(prog);
        }
    }
    unique.into_iter().collect()
}

fn resolve_path(root: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() { path.to_path_buf() } else { root.join(path) }
}

fn settings_body(settings: &Value) -> &Value {
    settings.get("sasLanguageServer").filter(|v| v.is_object()).unwrap_or(settings)
}

fn diagnostics_spec_enabled(settings: &Value) -> bool {
    settings_body(settings).get("diagnostics").and_then(|d| d.get("spec")).and_then(Value::as_bool).unwrap_or(true)
}

fn absolutize_settings_map(root: &Path, obj: &mut serde_json::Map<String, Value>) {
    if let Some(workbooks) = obj.get_mut("specWorkbooks").and_then(Value::as_array_mut) {
        for item in workbooks {
            if let Some(s) = item.as_str() {
                *item = Value::String(resolve_path(root, s).to_string_lossy().into_owned());
            } else if let Some(entry) = item.as_object_mut()
                && let Some(s) = entry.get("path").and_then(Value::as_str)
            {
                entry.insert("path".to_string(), Value::String(resolve_path(root, s).to_string_lossy().into_owned()));
            }
        }
    }
    for key in ["macroCatalogs", "autocall"] {
        if let Some(arr) = obj.get_mut(key).and_then(Value::as_array_mut) {
            for item in arr {
                if let Some(s) = item.as_str() {
                    *item = Value::String(resolve_path(root, s).to_string_lossy().into_owned());
                }
            }
        }
    }
}

/// Rewrites relative paths inside `settings` against `root` so worker copies read the same workbooks and catalogues.
fn absolutize_settings(root: &Path, settings: &Value) -> Value {
    let mut out = if settings.is_object() { settings.clone() } else { json!({}) };
    if let Some(obj) = out.as_object_mut() {
        absolutize_settings_map(root, obj);
        if let Some(nested) = obj.get_mut("sasLanguageServer").and_then(Value::as_object_mut) {
            absolutize_settings_map(root, nested);
        }
    }
    out
}

fn workbook_paths(root: &Path, settings: &Value) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for item in settings_body(settings)["specWorkbooks"].as_array().into_iter().flatten() {
        if let Some(s) = item.as_str() {
            paths.push(resolve_path(root, s));
        } else if let Some(s) = item.get("path").and_then(Value::as_str) {
            paths.push(resolve_path(root, s));
        }
    }
    paths
}

fn workbook_item_librefs(item: &Value) -> Option<BTreeSet<String>> {
    let librefs = item.get("librefs").and_then(Value::as_array)?;
    let set = librefs.iter().filter_map(Value::as_str).map(str::to_ascii_uppercase).collect();
    Some(set)
}

fn run_check_bin(bin: &Path, root: &Path, settings: &str, files: &[String]) -> Result<Value, String> {
    let mut child = Command::new(bin)
        .args(["check", "--root", ".", "--format", "json", "--fail-on", "warning"])
        .args(files)
        .current_dir(root)
        .env("SAS_LANGUAGE_SERVER_SETTINGS", settings)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    let read = |mut stream: Box<dyn Read + Send>| {
        thread::spawn(move || {
            let mut text = String::new();
            let _ = stream.read_to_string(&mut text);
            text
        })
    };
    let stdout = read(Box::new(child.stdout.take().unwrap()));
    let stderr = read(Box::new(child.stderr.take().unwrap()));
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        if start.elapsed() > TIMEOUT {
            let _ = child.kill();
            return Err(format!("no exit within {TIMEOUT:?}"));
        }
        thread::sleep(Duration::from_millis(2));
    };
    let (stdout, stderr) = (stdout.join().unwrap_or_default(), stderr.join().unwrap_or_default());
    match (status.code(), serde_json::from_str::<Value>(&stdout)) {
        (Some(0 | 1), Ok(report)) if report["files"].is_array() => Ok(report),
        (code, _) => Err(format!("exit {code:?}, stderr: {stderr}, stdout: {stdout}")),
    }
}

fn parse_finding(f: &Value) -> Finding {
    Finding {
        rule: f["rule"].as_str().unwrap_or("").to_string(),
        severity: f["severity"].as_str().unwrap_or("").to_string(),
        line: f["line"].as_u64().unwrap_or(0) as usize,
        column: f["column"].as_u64().unwrap_or(0) as usize,
        end_line: f["end_line"].as_u64().unwrap_or(0) as usize,
        end_column: f["end_column"].as_u64().unwrap_or(0) as usize,
        message: f["message"].as_str().unwrap_or("").to_string(),
        hint: f["hint"].as_str().unwrap_or("").to_string(),
    }
}

fn check_batched(bin: &Path, root: &Path, settings: &str, files: &[String]) -> BTreeMap<String, Vec<Finding>> {
    let mut all = BTreeMap::new();
    let mut from = 0;
    while from < files.len() {
        let mut chars = 0;
        let count = files[from..]
            .iter()
            .take_while(|name| {
                chars += name.len() + 1;
                chars < MAX_ARG_CHARS
            })
            .count()
            .max(1);
        let to = (from + count).min(files.len());
        let report = run_check_bin(bin, root, settings, &files[from..to])
            .unwrap_or_else(|error| panic!("check failed on files {from}..{to}: {error}"));
        for file in report["files"].as_array().into_iter().flatten() {
            let path = normalize_rel(file["path"].as_str().unwrap_or(""));
            let list = file["findings"].as_array().into_iter().flatten().map(parse_finding).collect();
            all.insert(path, list);
        }
        from = to;
    }
    all
}

#[path = "support/mcp_child.rs"]
mod mcp_child;

struct McpClient {
    child: Child,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
}

impl McpClient {
    fn start(bin: &Path, root: &Path, settings: &str) -> McpClient {
        let mut child = Command::new(bin)
            .arg("--mcp")
            .arg("--root")
            .arg(root)
            .env("SAS_LANGUAGE_SERVER_SETTINGS", settings)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        McpClient { child, stdout, next_id: 0 }
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Result<(Value, usize), String> {
        self.next_id += 1;
        let id = self.next_id;
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        });
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{req}").map_err(|error| error.to_string())?;
        stdin.flush().map_err(|error| error.to_string())?;
        let mut line = String::new();
        let read_bytes = self.stdout.read_line(&mut line).map_err(|error| error.to_string())?;
        if read_bytes == 0 {
            return Err(format!("MCP server closed stdout during {name}"));
        }
        let parsed: Value = serde_json::from_str(&line).map_err(|error| format!("invalid MCP JSON: {error}"))?;
        if let Some(error) = parsed.get("error") {
            return Err(format!("JSON-RPC error during {name}: {error}"));
        }
        let result = parsed["result"].clone();
        let bytes = result["content"][0]["text"].as_str().map(str::len).unwrap_or(line.len());
        Ok((result, bytes))
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        mcp_child::finish(&mut self.child);
    }
}

/// Resolves one or more comma-separated codelist names for a variable against the `codelists` map.
fn resolve_variable_codelists(cl_field: &str, codelists: &serde_json::Map<String, Value>) -> BTreeSet<String> {
    let collect_key = |name: &str, out: &mut BTreeSet<String>| {
        let entries = codelists
            .get(name)
            .and_then(Value::as_array)
            .or_else(|| codelists.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).and_then(|(_, v)| v.as_array()));
        for entry in entries.into_iter().flatten() {
            if let Some(code) = entry["code"].as_str() {
                out.insert(code.trim_end().to_string());
            }
        }
    };

    let mut codes = BTreeSet::new();
    collect_key(cl_field.trim(), &mut codes);
    if !codes.is_empty() {
        return codes;
    }
    for part in cl_field.split(", ") {
        let trimmed = part.trim();
        if !trimmed.is_empty() {
            collect_key(trimmed, &mut codes);
        }
    }
    codes
}

/// Loads datasets, defining workbook librefs, variables, codelists and variable notes through `spec_lookup`.
fn load_spec_info(bin: &Path, root: &Path, settings: &Value) -> SpecInfo {
    let mut info = SpecInfo { spec_enabled: diagnostics_spec_enabled(settings), ..SpecInfo::default() };

    // Determine which workbook defines each dataset first so each dataset takes only its defining workbook's librefs.
    for item in settings_body(settings)["specWorkbooks"].as_array().into_iter().flatten() {
        let wb_librefs = workbook_item_librefs(item);
        let single_settings = json!({ "specWorkbooks": [item] }).to_string();
        let mut single_mcp = McpClient::start(bin, root, &single_settings);
        if let Ok((list_res, _)) = single_mcp.call_tool("spec_lookup", json!({}))
            && list_res["isError"] == false
        {
            for ds in list_res["structuredContent"]["result"]["datasets"].as_array().into_iter().flatten() {
                if let Some(ds_name) = ds["name"].as_str() {
                    info.dataset_librefs.entry(ds_name.to_ascii_uppercase()).or_insert_with(|| wb_librefs.clone());
                }
            }
        }
    }

    let settings_str = settings.to_string();
    let mut mcp = McpClient::start(bin, root, &settings_str);
    let Ok((list_res, _)) = mcp.call_tool("spec_lookup", json!({})) else {
        return info;
    };
    if list_res["isError"] != false {
        return info;
    }
    let datasets = list_res["structuredContent"]["result"]["datasets"].as_array().cloned().unwrap_or_default();
    for ds in datasets {
        let Some(ds_name) = ds["name"].as_str() else { continue };
        let ds_upper = ds_name.to_ascii_uppercase();
        let Ok((ds_res, _)) = mcp.call_tool("spec_lookup", json!({ "dataset": ds_name })) else {
            continue;
        };
        if ds_res["isError"] != false {
            continue;
        }
        let body = &ds_res["structuredContent"]["result"];
        let mut vars = BTreeSet::new();
        let mut cl_map = BTreeMap::new();
        let mut notes_map = BTreeMap::new();
        let codelists = body["codelists"].as_object();
        for var in body["variables"].as_array().into_iter().flatten() {
            let Some(vname) = var["name"].as_str() else { continue };
            let vupper = vname.to_ascii_uppercase();
            vars.insert(vupper.clone());
            let notes: Vec<_> = ["derivation", "mapping"]
                .into_iter()
                .filter_map(|field| var[field].as_str().map(String::from))
                .collect();
            if !notes.is_empty() {
                notes_map.insert(vupper.clone(), notes);
            }
            if let Some(cl_field) = var["codelist"].as_str()
                && let Some(cl_obj) = codelists
            {
                let codes = resolve_variable_codelists(cl_field, cl_obj);
                if !codes.is_empty() {
                    cl_map.insert(vupper, codes);
                }
            }
        }
        info.datasets.insert(ds_upper.clone(), vars);
        info.variable_notes.insert(ds_upper.clone(), notes_map);
        info.codelists.insert(ds_upper, cl_map);
    }
    info
}

/// Scans `.sas` files for `%macro name` definitions so catalogue mutators skip macros overridden in workspace or autocall.
fn find_defined_macros(roots: &[PathBuf]) -> BTreeSet<String> {
    let mut defined = BTreeSet::new();
    for dir in roots {
        let mut files = Vec::new();
        collect_sas_files(dir, dir, &mut files);
        for rel in files {
            let Ok(text) = fs::read_to_string(dir.join(&rel)) else { continue };
            let kinds = classify_sas(&text);
            let bytes = text.as_bytes();
            let mut i = 0;
            while i + 6 < bytes.len() {
                if kinds[i] == CharKind::Code
                    && bytes[i] == b'%'
                    && text[i..].len() >= 6
                    && text[i..i + 6].eq_ignore_ascii_case("%macro")
                    && (i + 6 == bytes.len() || !is_ident_char(bytes[i + 6]))
                {
                    let mut j = i + 6;
                    while j < bytes.len() && (bytes[j].is_ascii_whitespace() || kinds[j] == CharKind::Comment) {
                        j += 1;
                    }
                    let start = j;
                    while j < bytes.len() && kinds[j] == CharKind::Code && is_ident_char(bytes[j]) {
                        j += 1;
                    }
                    if j > start {
                        defined.insert(text[start..j].to_ascii_uppercase());
                    }
                    i = j;
                } else {
                    i += 1;
                }
            }
        }
    }
    defined
}

fn load_catalog_info(root: &Path, settings: &Value) -> CatalogInfo {
    let body = settings_body(settings);
    let mut defined_roots = vec![root.to_path_buf()];
    for item in body["autocall"].as_array().into_iter().flatten() {
        if let Some(s) = item.as_str() {
            defined_roots.push(resolve_path(root, s));
        }
    }
    let workspace_macros = find_defined_macros(&defined_roots);
    let mut info = CatalogInfo::default();
    for item in body["macroCatalogs"].as_array().into_iter().flatten() {
        let Some(raw) = item.as_str() else { continue };
        let path = resolve_path(root, raw);
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let Ok(parsed) = serde_json::from_str::<Value>(&text) else { continue };
        if parsed["schema"].as_u64() != Some(1) {
            continue;
        }
        let Some(macros_arr) = parsed.get("macros").and_then(Value::as_array) else { continue };
        // A catalogue with any macro lacking a non-empty name is unusable as a whole.
        let all_named = macros_arr
            .iter()
            .all(|mac| mac.get("name").and_then(Value::as_str).is_some_and(|name| !name.trim().is_empty()));
        if !all_named {
            continue;
        }
        for mac in macros_arr {
            let name = mac["name"].as_str().unwrap().trim();
            let upper = name.to_ascii_uppercase();
            if workspace_macros.contains(&upper) || info.macros.contains_key(&upper) {
                continue;
            }
            let mut entry = CatalogMacro::default();
            for param in mac["parameters"].as_array().into_iter().flatten() {
                if let Some(pname) = param["name"].as_str() {
                    let required = param["required"].as_bool().unwrap_or(false);
                    entry.params.insert(pname.to_ascii_uppercase(), required);
                }
            }
            for created in mac["creates"].as_array().into_iter().flatten() {
                if let Some(pfx) = created["prefix_parameter"].as_str() {
                    entry.prefix_params.insert(pfx.to_ascii_uppercase());
                }
            }
            info.macros.insert(upper, entry);
        }
    }
    info
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_valid_sas_ident(s: &str) -> bool {
    let bytes = s.as_bytes();
    !bytes.is_empty() && is_ident_start(bytes[0]) && bytes[1..].iter().all(|&b| is_ident_char(b))
}

/// Classifies every byte of a SAS source into code, comment or quoted string.
fn classify_sas(text: &str) -> Vec<CharKind> {
    let bytes = text.as_bytes();
    let mut kinds = vec![CharKind::Code; bytes.len()];
    let mut i = 0;
    let mut at_stmt_start = true;
    while i < bytes.len() {
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            kinds[i] = CharKind::Comment;
            kinds[i + 1] = CharKind::Comment;
            i += 2;
            while i < bytes.len() {
                kinds[i] = CharKind::Comment;
                if bytes[i] == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    kinds[i + 1] = CharKind::Comment;
                    i += 2;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'%' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            while i < bytes.len() {
                kinds[i] = CharKind::Comment;
                let end = bytes[i] == b';';
                i += 1;
                if end {
                    break;
                }
            }
            continue;
        }
        if at_stmt_start && bytes[i] == b'*' {
            while i < bytes.len() {
                kinds[i] = CharKind::Comment;
                let end = bytes[i] == b';';
                i += 1;
                if end {
                    break;
                }
            }
            at_stmt_start = true;
            continue;
        }
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let quote = bytes[i];
            let kind = if quote == b'\'' { CharKind::SingleQuote } else { CharKind::DoubleQuote };
            kinds[i] = kind;
            i += 1;
            while i < bytes.len() {
                kinds[i] = kind;
                if bytes[i] == quote {
                    if i + 1 < bytes.len() && bytes[i + 1] == quote {
                        kinds[i + 1] = kind;
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            at_stmt_start = false;
            continue;
        }
        if bytes[i] == b';' {
            at_stmt_start = true;
        } else if !bytes[i].is_ascii_whitespace() {
            at_stmt_start = false;
        }
        i += 1;
    }
    kinds
}

fn line_of_offset(text: &str, offset: usize) -> usize {
    text[..offset].bytes().filter(|&b| b == b'\n').count() + 1
}

fn line_col_utf16(text: &str, offset: usize) -> (usize, usize) {
    let prefix = &text[..offset];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let line_start = prefix.rfind('\n').map_or(0, |idx| idx + 1);
    let col = text[line_start..offset].encode_utf16().count() + 1;
    (line, col)
}

/// Replaces the last ASCII letter of an identifier with a different ASCII letter of the same case.
fn mutate_last_letter(ident: &str, forbidden: &BTreeSet<String>) -> Option<String> {
    let bytes = ident.as_bytes();
    if bytes.len() < 3 || !bytes[bytes.len() - 1].is_ascii_alphabetic() {
        return None;
    }
    let last = bytes[bytes.len() - 1];
    let is_upper = last.is_ascii_uppercase();
    let candidates: &[u8] = if is_upper { b"ZQXKJV" } else { b"zqxkjv" };
    for &ch in candidates {
        if ch.eq_ignore_ascii_case(&last) {
            continue;
        }
        let mut out = ident[..ident.len() - 1].to_string();
        out.push(ch as char);
        let upper = out.to_ascii_uppercase();
        if !forbidden.contains(&upper) && !WHERE_KEYWORDS.contains(&upper.as_str()) {
            return Some(out);
        }
    }
    None
}

fn is_spec_libref_for_dataset(ds_upper: &str, lib_upper: &str, spec: &SpecInfo) -> bool {
    if matches!(lib_upper, "WORK" | "SASHELP" | "SASUSER") {
        return false;
    }
    match spec.dataset_librefs.get(ds_upper) {
        Some(Some(allowed)) => allowed.contains(lib_upper),
        Some(None) | None => true,
    }
}

fn find_matching_paren(bytes: &[u8], kinds: &[CharKind], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        if kinds[i] == CharKind::Code {
            if bytes[i] == b'(' {
                depth += 1;
            } else if bytes[i] == b')' {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
        i += 1;
    }
    None
}

fn skip_ws_and_comments(bytes: &[u8], kinds: &[CharKind], mut i: usize) -> usize {
    while i < bytes.len()
        && (kinds[i] == CharKind::Comment || (kinds[i] == CharKind::Code && bytes[i].is_ascii_whitespace()))
    {
        i += 1;
    }
    i
}

fn skip_ws_and_comments_back(bytes: &[u8], kinds: &[CharKind], floor: usize, mut i: usize) -> Option<usize> {
    while i > floor {
        i -= 1;
        if kinds[i] == CharKind::Comment || (kinds[i] == CharKind::Code && bytes[i].is_ascii_whitespace()) {
            continue;
        }
        return Some(i);
    }
    None
}

fn read_ident(text: &str, kinds: &[CharKind], start: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    if start >= bytes.len() || kinds[start] != CharKind::Code || !is_ident_start(bytes[start]) {
        return None;
    }
    let mut end = start + 1;
    while end < bytes.len() && kinds[end] == CharKind::Code && is_ident_char(bytes[end]) {
        end += 1;
    }
    Some((start, end))
}

fn has_macro_trigger(bytes: &[u8], kinds: &[CharKind], start: usize, end: usize) -> bool {
    (start..end.saturating_sub(1)).any(|i| {
        matches!(kinds[i], CharKind::Code | CharKind::DoubleQuote)
            && match bytes[i] {
                b'&' => is_ident_start(bytes[i + 1]) || bytes[i + 1] == b'&',
                b'%' => is_ident_start(bytes[i + 1]),
                _ => false,
            }
    })
}

struct SeedLocation {
    anchor_line: usize,
    mutated_line: usize,
    call_line: Option<usize>,
}

fn make_replacement_seed(
    class: &'static str,
    file: &str,
    expected_rule: &'static str,
    text: &str,
    location: SeedLocation,
    span: (usize, usize),
    replacement: &str,
) -> Option<Seed> {
    let (start, end) = span;
    if text[start..end].contains('\n') || replacement.contains('\n') {
        return None;
    }
    let mut mutated = String::with_capacity(text.len() + replacement.len());
    mutated.push_str(&text[..start]);
    mutated.push_str(replacement);
    mutated.push_str(&text[end..]);
    if mutated == text || mutated.lines().count() != text.lines().count() {
        return None;
    }
    let edit = EditShift::from_span(text, start, end, replacement);
    Some(Seed {
        class,
        file: file.to_string(),
        anchor_line: location.anchor_line,
        mutated_line: location.mutated_line,
        call_line: location.call_line,
        expected_rule,
        edit,
        text: mutated,
    })
}

/// Resolves a name when its only `%LET` is outside a macro and assigns a literal SAS dataset name.
fn collect_single_lets(text: &str, kinds: &[CharKind]) -> BTreeMap<String, String> {
    let bytes = text.as_bytes();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut values: BTreeMap<String, String> = BTreeMap::new();
    let mut macro_depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        if kinds[i] == CharKind::Code
            && bytes[i] == b'%'
            && let Some((ns, ne)) = read_ident(text, kinds, i + 1)
        {
            let word = text[ns..ne].to_ascii_uppercase();
            if word == "MACRO" {
                macro_depth += 1;
                i = ne;
                continue;
            }
            if word == "MEND" {
                macro_depth = macro_depth.saturating_sub(1);
                i = ne;
                continue;
            }
            if word == "LET" {
                let name_start = skip_ws_and_comments(bytes, kinds, ne);
                if let Some((vs, ve)) = read_ident(text, kinds, name_start) {
                    let var_upper = text[vs..ve].to_ascii_uppercase();
                    let eq = skip_ws_and_comments(bytes, kinds, ve);
                    if eq < bytes.len() && kinds[eq] == CharKind::Code && bytes[eq] == b'=' {
                        let mut end = eq + 1;
                        let mut raw = String::new();
                        while end < bytes.len() && !(kinds[end] == CharKind::Code && bytes[end] == b';') {
                            if kinds[end] != CharKind::Comment {
                                raw.push(bytes[end] as char);
                            }
                            end += 1;
                        }
                        *counts.entry(var_upper.clone()).or_default() += 1;
                        if macro_depth == 0 {
                            values.insert(var_upper, raw.trim().to_string());
                        }
                        i = end;
                        continue;
                    }
                }
            }
            i = ne;
            continue;
        }
        i += 1;
    }

    let mut resolved = BTreeMap::new();
    for (name, count) in counts {
        if count != 1 {
            continue;
        }
        let Some(val) = values.get(&name) else {
            continue;
        };
        if val.contains('&') || val.contains('%') {
            continue;
        }
        let valid = match val.split_once('.') {
            Some((a, b)) => !b.contains('.') && is_valid_sas_ident(a) && is_valid_sas_ident(b),
            None => is_valid_sas_ident(val),
        };
        if valid {
            resolved.insert(name, val.clone());
        }
    }
    resolved
}

/// Reads a one-level or two-level dataset name starting at `start` and resolves single top-level `%LET` references.
fn read_dataset_name(
    text: &str,
    kinds: &[CharKind],
    start: usize,
    limit: usize,
    lets: &BTreeMap<String, String>,
) -> Option<(Option<String>, String, usize)> {
    let bytes = text.as_bytes();
    if start >= limit || kinds[start] != CharKind::Code {
        return None;
    }
    if !(is_ident_start(bytes[start]) || bytes[start] == b'&') {
        return None;
    }
    let mut end = start;
    while end < limit
        && kinds[end] == CharKind::Code
        && (is_ident_char(bytes[end]) || bytes[end] == b'.' || bytes[end] == b'&' || bytes[end] == b'%')
    {
        end += 1;
    }
    let raw = &text[start..end];
    if raw.contains('%') {
        return None;
    }
    let mut expanded = String::with_capacity(raw.len());
    let rbytes = raw.as_bytes();
    let mut i = 0;
    while i < rbytes.len() {
        if rbytes[i] == b'&' {
            let mut j = i + 1;
            if j < rbytes.len() && is_ident_start(rbytes[j]) {
                j += 1;
                while j < rbytes.len() && is_ident_char(rbytes[j]) {
                    j += 1;
                }
                let var_name = raw[i + 1..j].to_ascii_uppercase();
                let val = lets.get(&var_name)?;
                expanded.push_str(val);
                if j < rbytes.len() && rbytes[j] == b'.' {
                    j += 1;
                }
                i = j;
                continue;
            }
            return None;
        }
        expanded.push(rbytes[i] as char);
        i += 1;
    }
    if expanded.contains('&') || expanded.contains('%') {
        return None;
    }
    match expanded.split_once('.') {
        Some((lib, ds)) if !ds.contains('.') && is_valid_sas_ident(lib) && is_valid_sas_ident(ds) => {
            Some((Some(lib.to_ascii_uppercase()), ds.to_ascii_uppercase(), end))
        }
        None if is_valid_sas_ident(&expanded) => Some((None, expanded.to_ascii_uppercase(), end)),
        _ => None,
    }
}

/// Yields statement bounds and whether the statement can name datasets in procedure options.
fn reference_statements<'a>(text: &'a str, kinds: &'a [CharKind]) -> impl Iterator<Item = (usize, usize, bool)> + 'a {
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut proc_options = None;
    let mut in_sql = false;
    bytes
        .iter()
        .zip(kinds)
        .enumerate()
        .filter_map(|(i, (&byte, &kind))| (byte == b';' && kind == CharKind::Code).then_some(i))
        .chain(std::iter::once(bytes.len()))
        .filter_map(move |end| {
            let first = skip_ws_and_comments(bytes, kinds, start);
            start = end + 1;
            let (first, word_end) = read_ident(text, kinds, first)?;
            let word = &text[first..word_end];
            let after = skip_ws_and_comments(bytes, kinds, word_end);
            if word.eq_ignore_ascii_case("PROC") {
                let name = read_ident(text, kinds, after).map(|(s, e)| text[s..e].to_ascii_uppercase());
                in_sql = name.as_deref() == Some("SQL");
                proc_options = name.as_deref().map(|name| !matches!(name, "DATASETS" | "COPY"));
                return (proc_options != Some(false)).then_some((first, end, true));
            }
            if (word.eq_ignore_ascii_case("DATA") && (after >= end || bytes[after] != b'='))
                || word.eq_ignore_ascii_case("QUIT")
            {
                proc_options = None;
                in_sql = false;
            } else if word.eq_ignore_ascii_case("RUN") && proc_options == Some(true) {
                proc_options = None;
            }
            // shortcut: skips the whole SQL statement, split into clauses if more seed coverage is needed
            if in_sql && has_macro_trigger(bytes, kinds, first, end) {
                return None;
            }
            (proc_options != Some(false)).then_some((first, end, proc_options == Some(true)))
        })
}

/// Generates `spec_variable` seeds that expect SAS040.
fn seed_spec_variables(file: &str, text: &str, kinds: &[CharKind], spec: &SpecInfo) -> Vec<Seed> {
    if !spec.spec_enabled || spec.datasets.is_empty() {
        return Vec::new();
    }
    let bytes = text.as_bytes();
    let mut seeds = Vec::new();
    let mut statements = reference_statements(text, kinds);
    let mut stmt_end = 0;
    let mut proc_options = false;
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        if i >= stmt_end {
            let Some((start, end, options)) = statements.next() else { break };
            (i, stmt_end, proc_options, depth) = (start, end, options, 0);
        }
        if kinds[i] == CharKind::Code {
            match bytes[i] {
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        if kinds[i] != CharKind::Code || !is_ident_start(bytes[i]) {
            i += 1;
            continue;
        }
        let Some((wstart, wend)) = read_ident(text, kinds, i) else {
            i += 1;
            continue;
        };
        let word = text[wstart..wend].to_ascii_uppercase();
        let prev_is_dot = wstart > 0 && bytes[wstart - 1] == b'.';
        let after_word = skip_ws_and_comments(bytes, kinds, wend);
        let is_read_context = !prev_is_dot
            && (matches!(word.as_str(), "SET" | "MERGE" | "UPDATE" | "MODIFY" | "FROM" | "JOIN")
                || (proc_options
                    && depth == 0
                    && word == "DATA"
                    && after_word < stmt_end
                    && bytes[after_word] == b'='));
        if !is_read_context {
            i = wend;
            continue;
        }
        let mut cursor = after_word;
        if word == "DATA" {
            cursor = skip_ws_and_comments(bytes, kinds, cursor + 1);
        }
        let Some((lstart, lend)) = read_ident(text, kinds, cursor) else {
            i = wend;
            continue;
        };
        if lend >= bytes.len() || kinds[lend] != CharKind::Code || bytes[lend] != b'.' {
            i = wend;
            continue;
        }
        let Some((dstart, dend)) = read_ident(text, kinds, lend + 1) else {
            i = wend;
            continue;
        };
        let lib_upper = text[lstart..lend].to_ascii_uppercase();
        let ds_upper = text[dstart..dend].to_ascii_uppercase();
        if !is_spec_libref_for_dataset(&ds_upper, &lib_upper, spec) {
            i = dend;
            continue;
        }
        let Some(ds_vars) = spec.datasets.get(&ds_upper) else {
            i = dend;
            continue;
        };
        let opt_open = skip_ws_and_comments(bytes, kinds, dend);
        if opt_open >= bytes.len() || kinds[opt_open] != CharKind::Code || bytes[opt_open] != b'(' {
            i = dend;
            continue;
        }
        let Some(opt_close) = find_matching_paren(&bytes[..stmt_end], kinds, opt_open) else {
            i = dend;
            continue;
        };
        if has_macro_trigger(bytes, kinds, opt_open, opt_close + 1) {
            i = opt_close + 1;
            continue;
        }
        // Scan dataset options inside the parentheses for KEEP=, DROP= and WHERE=(...).
        let mut j = opt_open + 1;
        while j < opt_close {
            if kinds[j] != CharKind::Code || !is_ident_start(bytes[j]) {
                j += 1;
                continue;
            }
            let Some((ostart, oend)) = read_ident(text, kinds, j) else {
                j += 1;
                continue;
            };
            let opt_name = text[ostart..oend].to_ascii_uppercase();
            let eq_pos = skip_ws_and_comments(bytes, kinds, oend);
            if eq_pos >= opt_close || kinds[eq_pos] != CharKind::Code || bytes[eq_pos] != b'=' {
                j = oend;
                continue;
            }
            let val_pos = skip_ws_and_comments(bytes, kinds, eq_pos + 1);
            if opt_name == "WHERE"
                && val_pos < opt_close
                && kinds[val_pos] == CharKind::Code
                && bytes[val_pos] == b'('
                && let Some(val_close) = find_matching_paren(bytes, kinds, val_pos)
                && val_close < opt_close
            {
                let mut k = val_pos + 1;
                while k < val_close {
                    if kinds[k] != CharKind::Code || !is_ident_start(bytes[k]) {
                        k += 1;
                        continue;
                    }
                    let Some((vstart, vend)) = read_ident(text, kinds, k) else {
                        k += 1;
                        continue;
                    };
                    let preceded_by_dot = vstart > 0 && bytes[vstart - 1] == b'.';
                    let after_v = skip_ws_and_comments(bytes, kinds, vend);
                    let followed_by_paren = after_v < val_close && bytes[after_v] == b'(';
                    let v_upper = text[vstart..vend].to_ascii_uppercase();
                    if !preceded_by_dot
                        && !followed_by_paren
                        && !WHERE_KEYWORDS.contains(&v_upper.as_str())
                        && ds_vars.contains(&v_upper)
                        && let Some(mutated_name) = mutate_last_letter(&text[vstart..vend], ds_vars)
                    {
                        let line = line_of_offset(text, vstart);
                        if let Some(seed) = make_replacement_seed(
                            "spec_variable",
                            file,
                            "SAS040",
                            text,
                            SeedLocation { anchor_line: line, mutated_line: line, call_line: None },
                            (vstart, vend),
                            &mutated_name,
                        ) {
                            seeds.push(seed);
                        }
                    }
                    k = vend;
                }
                j = val_close + 1;
                continue;
            } else if matches!(opt_name.as_str(), "KEEP" | "DROP") {
                // Collect variable identifiers until the next dataset option or the closing parenthesis.
                let mut k = val_pos;
                let mut candidates = Vec::new();
                let mut skip_list = false;
                while k < opt_close {
                    k = skip_ws_and_comments(bytes, kinds, k);
                    if k >= opt_close {
                        break;
                    }
                    if kinds[k] == CharKind::Code && matches!(bytes[k], b'-' | b':') {
                        skip_list = true;
                        k += 1;
                        continue;
                    }
                    if let Some((vstart, vend)) = read_ident(text, kinds, k) {
                        let after_v = skip_ws_and_comments(bytes, kinds, vend);
                        if after_v < opt_close && kinds[after_v] == CharKind::Code && bytes[after_v] == b'=' {
                            // Reached the start of the next dataset option.
                            break;
                        }
                        if after_v < opt_close
                            && kinds[after_v] == CharKind::Code
                            && matches!(bytes[after_v], b'-' | b':')
                        {
                            skip_list = true;
                        }
                        candidates.push((vstart, vend));
                        k = vend;
                    } else {
                        skip_list = true;
                        break;
                    }
                }
                if !skip_list {
                    for (vstart, vend) in candidates {
                        let v_upper = text[vstart..vend].to_ascii_uppercase();
                        if !WHERE_KEYWORDS.contains(&v_upper.as_str())
                            && ds_vars.contains(&v_upper)
                            && let Some(mutated_name) = mutate_last_letter(&text[vstart..vend], ds_vars)
                        {
                            let line = line_of_offset(text, vstart);
                            if let Some(seed) = make_replacement_seed(
                                "spec_variable",
                                file,
                                "SAS040",
                                text,
                                SeedLocation { anchor_line: line, mutated_line: line, call_line: None },
                                (vstart, vend),
                                &mutated_name,
                            ) {
                                seeds.push(seed);
                            }
                        }
                    }
                }
                j = k;
                continue;
            }
            j = oend;
        }
        i = opt_close + 1;
    }
    seeds
}

#[derive(Default)]
struct CodelistValues<'a> {
    codes: BTreeSet<String>,
    notes: Vec<&'a str>,
}

/// Finds workbook datasets that a program targets or spec-references and collects their codelists and notes.
fn program_codelists<'a>(text: &str, kinds: &[CharKind], spec: &'a SpecInfo) -> BTreeMap<String, CodelistValues<'a>> {
    let bytes = text.as_bytes();
    let lets = collect_single_lets(text, kinds);
    let mut referenced = BTreeSet::new();

    for (first, stmt_end, proc_options) in reference_statements(text, kinds) {
        if let Some((fs, fe)) = read_ident(text, kinds, first) {
            let first_word = text[fs..fe].to_ascii_uppercase();
            let after_first = skip_ws_and_comments(bytes, kinds, fe);

            if first_word == "DATA" && (after_first >= stmt_end || bytes[after_first] != b'=') {
                // DATA statement outputs are targets regardless of libref.
                let mut cur = after_first;
                while cur < stmt_end {
                    cur = skip_ws_and_comments(bytes, kinds, cur);
                    if cur >= stmt_end || (kinds[cur] == CharKind::Code && bytes[cur] == b'/') {
                        break;
                    }
                    if kinds[cur] == CharKind::Code && bytes[cur] == b'(' {
                        if let Some(close) = find_matching_paren(bytes, kinds, cur) {
                            cur = close + 1;
                            continue;
                        }
                        break;
                    }
                    if let Some((_, ds, end)) = read_dataset_name(text, kinds, cur, stmt_end, &lets) {
                        let after = skip_ws_and_comments(bytes, kinds, end);
                        if after < stmt_end && kinds[after] == CharKind::Code && bytes[after] == b'=' {
                            // Skip DATA statement option such as `pgm=`.
                            cur = after + 1;
                            continue;
                        }
                        if spec.datasets.contains_key(&ds) {
                            referenced.insert(ds);
                        }
                        cur = end;
                    } else {
                        cur += 1;
                    }
                }
            } else if matches!(first_word.as_str(), "SET" | "MERGE" | "UPDATE" | "MODIFY") {
                // DATA step input statements list one or more datasets before any statement option.
                let mut cur = after_first;
                while cur < stmt_end {
                    cur = skip_ws_and_comments(bytes, kinds, cur);
                    if cur >= stmt_end {
                        break;
                    }
                    if kinds[cur] == CharKind::Code && bytes[cur] == b'(' {
                        if let Some(close) = find_matching_paren(bytes, kinds, cur) {
                            cur = close + 1;
                            continue;
                        }
                        break;
                    }
                    if let Some((lib, ds, end)) = read_dataset_name(text, kinds, cur, stmt_end, &lets) {
                        let after = skip_ws_and_comments(bytes, kinds, end);
                        if after < stmt_end && kinds[after] == CharKind::Code && bytes[after] == b'=' {
                            // Skip SET/MERGE statement options such as `end=eof` or `nobs=n`.
                            let val_start = skip_ws_and_comments(bytes, kinds, after + 1);
                            cur = read_ident(text, kinds, val_start).map_or(val_start, |(_, ve)| ve);
                            continue;
                        }
                        if let Some(lib_upper) = lib
                            && spec.datasets.contains_key(&ds)
                            && is_spec_libref_for_dataset(&ds, &lib_upper, spec)
                        {
                            referenced.insert(ds);
                        }
                        cur = end;
                    } else {
                        cur += 1;
                    }
                }
            } else {
                // Scan PROC statements and SQL queries for CREATE TABLE, FROM, JOIN, DATA=, BASE=, COMPARE= and OUT=.
                let mut depth = 0usize;
                let mut i = first;
                while i < stmt_end {
                    if kinds[i] == CharKind::Code {
                        match bytes[i] {
                            b'(' => depth += 1,
                            b')' => depth = depth.saturating_sub(1),
                            _ => {}
                        }
                    }
                    if kinds[i] != CharKind::Code || !is_ident_start(bytes[i]) {
                        i += 1;
                        continue;
                    }
                    let Some((ws, we)) = read_ident(text, kinds, i) else {
                        i += 1;
                        continue;
                    };
                    let prev_is_dot = ws > first && bytes[ws - 1] == b'.';
                    if prev_is_dot {
                        i = we;
                        continue;
                    }
                    let word = text[ws..we].to_ascii_uppercase();
                    let after = skip_ws_and_comments(bytes, kinds, we);

                    if word == "CREATE" {
                        if let Some((ts, te)) = read_ident(text, kinds, after)
                            && text[ts..te].eq_ignore_ascii_case("TABLE")
                        {
                            let ds_pos = skip_ws_and_comments(bytes, kinds, te);
                            if let Some((_, ds, end)) = read_dataset_name(text, kinds, ds_pos, stmt_end, &lets) {
                                if spec.datasets.contains_key(&ds) {
                                    referenced.insert(ds);
                                }
                                i = end;
                                continue;
                            }
                        }
                    } else if matches!(word.as_str(), "FROM" | "JOIN") {
                        if let Some((lib, ds, end)) = read_dataset_name(text, kinds, after, stmt_end, &lets) {
                            if let Some(lib_upper) = lib
                                && spec.datasets.contains_key(&ds)
                                && is_spec_libref_for_dataset(&ds, &lib_upper, spec)
                            {
                                referenced.insert(ds);
                            }
                            i = end;
                            continue;
                        }
                    } else if proc_options
                        && depth == 0
                        && matches!(word.as_str(), "DATA" | "BASE" | "COMPARE")
                        && after < stmt_end
                        && kinds[after] == CharKind::Code
                        && bytes[after] == b'='
                    {
                        let ds_pos = skip_ws_and_comments(bytes, kinds, after + 1);
                        if let Some((lib, ds, end)) = read_dataset_name(text, kinds, ds_pos, stmt_end, &lets) {
                            if let Some(lib_upper) = lib
                                && spec.datasets.contains_key(&ds)
                                && is_spec_libref_for_dataset(&ds, &lib_upper, spec)
                            {
                                referenced.insert(ds);
                            }
                            i = end;
                            continue;
                        }
                    } else if proc_options
                        && depth == 0
                        && word == "OUT"
                        && after < stmt_end
                        && kinds[after] == CharKind::Code
                        && bytes[after] == b'='
                    {
                        let ds_pos = skip_ws_and_comments(bytes, kinds, after + 1);
                        if let Some((_, ds, end)) = read_dataset_name(text, kinds, ds_pos, stmt_end, &lets) {
                            if spec.datasets.contains_key(&ds) {
                                referenced.insert(ds);
                            }
                            i = end;
                            continue;
                        }
                    }
                    i = we;
                }
            }
        }
    }

    let mut union: BTreeMap<String, CodelistValues<'_>> = BTreeMap::new();
    for ds in referenced {
        if let Some(vars) = spec.codelists.get(&ds) {
            for (var, codes) in vars {
                union.entry(var.clone()).or_default().codes.extend(codes.iter().cloned());
            }
        }
        if let Some(vars) = spec.variable_notes.get(&ds) {
            for (var, notes) in vars {
                union.entry(var.clone()).or_default().notes.extend(notes.iter().map(String::as_str));
            }
        }
    }
    union.retain(|_, values| !values.codes.is_empty());
    union
}

fn mutate_quoted_code(raw_inner: &str, allowed: &CodelistValues<'_>) -> Option<String> {
    if raw_inner.contains('\n') || raw_inner.contains('&') || raw_inner.contains('%') {
        return None;
    }
    let trimmed = raw_inner.trim_end();
    if trimmed.is_empty() || !allowed.codes.contains(trimmed) {
        return None;
    }
    let bytes = raw_inner.as_bytes();
    let pos = (0..trimmed.len()).rev().find(|&idx| bytes[idx].is_ascii_alphabetic())?;
    let orig = bytes[pos];
    let candidates: &[u8] = if orig.is_ascii_uppercase() { b"ZQXKJV" } else { b"zqxkjv" };
    for &ch in candidates {
        if ch == orig {
            continue;
        }
        let mut out = bytes.to_vec();
        out[pos] = ch;
        let mutated = String::from_utf8(out).ok()?;
        let value = mutated.trim_end();
        let quoted = [format!("'{value}'"), format!("\"{value}\"")];
        if !allowed.codes.contains(value)
            && !allowed.notes.iter().any(|note| quoted.iter().any(|quote| note.contains(quote.as_str())))
        {
            return Some(mutated);
        }
    }
    None
}

/// Classifies the token immediately before `pos` within `stmt_start..pos`.
fn prev_token_before(text: &str, kinds: &[CharKind], stmt_start: usize, pos: usize) -> PrevToken {
    let bytes = text.as_bytes();
    let Some(p) = skip_ws_and_comments_back(bytes, kinds, stmt_start, pos) else {
        return PrevToken::StmtStart;
    };
    if kinds[p] != CharKind::Code {
        return PrevToken::Other;
    }
    if bytes[p] == b'(' {
        let Some(before_paren) = skip_ws_and_comments_back(bytes, kinds, stmt_start, p) else {
            return PrevToken::AllowedOpenParen;
        };
        if kinds[before_paren] != CharKind::Code {
            return PrevToken::Other;
        }
        if bytes[before_paren] == b'(' {
            return PrevToken::AllowedOpenParen;
        }
        if bytes[before_paren] == b'=' {
            if let Some(before_eq) = skip_ws_and_comments_back(bytes, kinds, stmt_start, before_paren)
                && kinds[before_eq] == CharKind::Code
                && is_ident_char(bytes[before_eq])
            {
                let mut start = before_eq;
                while start > stmt_start && kinds[start - 1] == CharKind::Code && is_ident_char(bytes[start - 1]) {
                    start -= 1;
                }
                let prev_dot = start > stmt_start && bytes[start - 1] == b'.';
                if !prev_dot && text[start..=before_eq].eq_ignore_ascii_case("WHERE") {
                    return PrevToken::AllowedOpenParen;
                }
            }
            return PrevToken::Other;
        }
        if is_ident_char(bytes[before_paren]) {
            let mut start = before_paren;
            while start > stmt_start && kinds[start - 1] == CharKind::Code && is_ident_char(bytes[start - 1]) {
                start -= 1;
            }
            let prev_dot = start > stmt_start && bytes[start - 1] == b'.';
            let word = text[start..=before_paren].to_ascii_uppercase();
            if !prev_dot && COMP_PREV_KEYWORDS.contains(&word.as_str()) {
                return PrevToken::AllowedOpenParen;
            }
        }
        return PrevToken::Other;
    }
    if is_ident_char(bytes[p]) {
        let mut start = p;
        while start > stmt_start && kinds[start - 1] == CharKind::Code && is_ident_char(bytes[start - 1]) {
            start -= 1;
        }
        let prev_dot = start > stmt_start && bytes[start - 1] == b'.';
        if !prev_dot && is_ident_start(bytes[start]) {
            return PrevToken::Keyword(text[start..=p].to_ascii_uppercase());
        }
    }
    PrevToken::Other
}

/// Classifies the token immediately after `pos` within `pos..stmt_end`.
fn next_token_after(text: &str, kinds: &[CharKind], pos: usize, stmt_end: usize) -> NextToken {
    let bytes = text.as_bytes();
    let p = skip_ws_and_comments(bytes, kinds, pos);
    if p >= stmt_end {
        return NextToken::StmtEnd;
    }
    if kinds[p] != CharKind::Code {
        return NextToken::Other;
    }
    if bytes[p] == b')' {
        return NextToken::CloseParen;
    }
    if let Some((ns, ne)) = read_ident(text, kinds, p) {
        return NextToken::Word(text[ns..ne].to_ascii_uppercase());
    }
    NextToken::Other
}

fn is_valid_comp_next(next: &NextToken) -> bool {
    matches!(next, NextToken::StmtEnd | NextToken::CloseParen)
        || matches!(next, NextToken::Word(word) if COMP_NEXT_KEYWORDS.contains(&word.as_str()))
}

/// Checks that `open..close` contains only quoted string literals and optional commas.
fn collect_pure_quoted_in_list(
    bytes: &[u8],
    kinds: &[CharKind],
    open: usize,
    close: usize,
) -> Option<Vec<(usize, usize)>> {
    let mut quotes = Vec::new();
    let mut q = open + 1;
    while q < close {
        q = skip_ws_and_comments(bytes, kinds, q);
        if q >= close {
            break;
        }
        if kinds[q] == CharKind::Code && bytes[q] == b',' {
            q += 1;
            continue;
        }
        if matches!(kinds[q], CharKind::SingleQuote | CharKind::DoubleQuote) {
            let qkind = kinds[q];
            let mut qend = q + 1;
            while qend < close && kinds[qend] == qkind {
                qend += 1;
            }
            if qend < q + 2 {
                return None;
            }
            quotes.push((q, qend));
            q = qend;
            continue;
        }
        // Any operator, identifier, number or nested expression inside IN (...) disqualifies the list.
        return None;
    }
    if quotes.is_empty() { None } else { Some(quotes) }
}

fn negates_group(text: &str, kinds: &[CharKind], stmt_start: usize, open: usize) -> bool {
    let bytes = text.as_bytes();
    let Some(prev) = skip_ws_and_comments_back(bytes, kinds, stmt_start, open) else { return false };
    kinds[prev] == CharKind::Code
        && (matches!(bytes[prev], b'^' | b'~')
            || bytes[..=prev].ends_with("¬".as_bytes())
            || matches!(prev_token_before(text, kinds, stmt_start, open), PrevToken::Keyword(word) if word == "NOT"))
}

/// Finds the IF condition whose immediate action is DELETE.
fn delete_condition(text: &str, kinds: &[CharKind], start: usize, end: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let delete_end = skip_ws_and_comments_back(bytes, kinds, start, end)? + 1;
    let delete_start = delete_end.checked_sub("DELETE".len())?;
    if delete_start < start || !bytes[delete_start..delete_end].eq_ignore_ascii_case(b"DELETE") {
        return None;
    }

    let mut condition = None;
    let mut i = start;
    while i < delete_start {
        if kinds[i] == CharKind::Code && bytes[i] == b'(' {
            i = find_matching_paren(bytes, kinds, i)? + 1;
        } else if let Some((word, after)) = read_ident(text, kinds, i) {
            if text[word..after].eq_ignore_ascii_case("IF") && condition.is_none() {
                condition = Some(word);
            } else if text[word..after].eq_ignore_ascii_case("THEN") {
                if skip_ws_and_comments(bytes, kinds, after) == delete_start {
                    return condition.map(|begin| (begin, word));
                }
                condition = None;
            }
            i = after;
        } else {
            i += 1;
        }
    }
    None
}

/// Generates `codelist_value` seeds that expect SAS041.
fn seed_codelist_values(file: &str, text: &str, kinds: &[CharKind], spec: &SpecInfo) -> Vec<Seed> {
    if !spec.spec_enabled || spec.datasets.is_empty() {
        return Vec::new();
    }
    let codelists = program_codelists(text, kinds, spec);
    if codelists.is_empty() {
        return Vec::new();
    }
    let bytes = text.as_bytes();
    let mut seeds = Vec::new();
    let mut in_data_step = false;
    let mut stmt_start = 0;
    while stmt_start < bytes.len() {
        let mut stmt_end = stmt_start;
        while stmt_end < bytes.len() && !(kinds[stmt_end] == CharKind::Code && bytes[stmt_end] == b';') {
            stmt_end += 1;
        }
        let first = skip_ws_and_comments(bytes, kinds, stmt_start);
        let first_word = read_ident(text, kinds, first).map(|(s, e)| (text[s..e].to_ascii_uppercase(), e));
        if let Some((ref word, fe)) = first_word {
            let after_first = skip_ws_and_comments(bytes, kinds, fe);
            if word == "DATA" && (after_first >= stmt_end || bytes[after_first] != b'=') {
                in_data_step = true;
            } else if matches!(word.as_str(), "PROC" | "RUN" | "QUIT" | "DATALINES" | "CARDS" | "DATALINES4" | "CARDS4")
            {
                in_data_step = false;
            }
        } else if first < stmt_end
            && kinds[first] == CharKind::Code
            && bytes[first] == b'%'
            && let Some((ms, me)) = read_ident(text, kinds, first + 1)
            && matches!(text[ms..me].to_ascii_uppercase().as_str(), "MACRO" | "MEND")
        {
            in_data_step = false;
        }

        if !has_macro_trigger(bytes, kinds, stmt_start, stmt_end) {
            let skip_stmt = first_word.as_ref().is_some_and(|(w, _)| {
                matches!(
                    w.as_str(),
                    "LABEL" | "FORMAT" | "LENGTH" | "ATTRIB" | "TITLE" | "FOOTNOTE" | "ODS" | "FILENAME" | "LIBNAME"
                )
            });
            if !skip_stmt {
                let excluded_condition = if in_data_step
                    && first_word
                        .as_ref()
                        .is_some_and(|(word, _)| matches!(word.as_str(), "IF" | "ELSE" | "WHEN" | "OTHERWISE"))
                {
                    delete_condition(text, kinds, first, stmt_end)
                } else {
                    None
                };
                let mut i = first;
                while i < stmt_end {
                    if let Some((start, end)) = excluded_condition
                        && (start..end).contains(&i)
                    {
                        i = end;
                        continue;
                    }
                    if kinds[i] == CharKind::Code && bytes[i] == b'(' && negates_group(text, kinds, stmt_start, i) {
                        i = find_matching_paren(bytes, kinds, i).map_or(stmt_end, |close| close + 1);
                        continue;
                    }
                    if kinds[i] != CharKind::Code || !is_ident_start(bytes[i]) {
                        i += 1;
                        continue;
                    }
                    let Some((vstart, vend)) = read_ident(text, kinds, i) else {
                        i += 1;
                        continue;
                    };
                    let var_upper = text[vstart..vend].to_ascii_uppercase();
                    if !codelists.contains_key(&var_upper) {
                        i = vend;
                        continue;
                    }

                    // Determine whether this is `V` or `alias.V` and find the start of the variable expression.
                    let (lhs_start, is_aliased) =
                        if vstart > stmt_start && kinds[vstart - 1] == CharKind::Code && bytes[vstart - 1] == b'.' {
                            let dot = vstart - 1;
                            if dot > stmt_start && kinds[dot - 1] == CharKind::Code && is_ident_char(bytes[dot - 1]) {
                                let mut astart = dot - 1;
                                while astart > stmt_start
                                    && kinds[astart - 1] == CharKind::Code
                                    && is_ident_char(bytes[astart - 1])
                                {
                                    astart -= 1;
                                }
                                let alias_prev_dot = astart > stmt_start && bytes[astart - 1] == b'.';
                                let alias = text[astart..dot].to_ascii_uppercase();
                                if alias_prev_dot
                                    || !is_ident_start(bytes[astart])
                                    || matches!(alias.as_str(), "FIRST" | "LAST")
                                {
                                    i = vend;
                                    continue;
                                }
                                (astart, true)
                            } else {
                                i = vend;
                                continue;
                            }
                        } else {
                            (vstart, false)
                        };

                    let prev = prev_token_before(text, kinds, stmt_start, lhs_start);
                    let is_assign_ctx = in_data_step
                        && !is_aliased
                        && (prev == PrevToken::StmtStart
                            || matches!(&prev, PrevToken::Keyword(k) if matches!(k.as_str(), "THEN" | "ELSE")));
                    let is_comp_ctx = prev == PrevToken::AllowedOpenParen
                        || matches!(&prev, PrevToken::Keyword(k) if COMP_PREV_KEYWORDS.contains(&k.as_str()));
                    if !is_assign_ctx && !is_comp_ctx {
                        i = vend;
                        continue;
                    }

                    let after_v = skip_ws_and_comments(bytes, kinds, vend);
                    if after_v >= stmt_end {
                        i = vend;
                        continue;
                    }

                    // Handle `V in ('A', 'B')` in comparison contexts.
                    if is_comp_ctx
                        && let Some((os, after_in)) = read_ident(text, kinds, after_v)
                        && text[os..after_in].eq_ignore_ascii_case("IN")
                    {
                        let open = skip_ws_and_comments(bytes, kinds, after_in);
                        if open < stmt_end
                            && kinds[open] == CharKind::Code
                            && bytes[open] == b'('
                            && let Some(close) = find_matching_paren(bytes, kinds, open)
                            && close < stmt_end
                        {
                            let after_close = next_token_after(text, kinds, close + 1, stmt_end);
                            if is_valid_comp_next(&after_close)
                                && let Some(quotes) = collect_pure_quoted_in_list(bytes, kinds, open, close)
                            {
                                for (q, qend) in quotes {
                                    let inner = &text[q + 1..qend - 1];
                                    if !inner.as_bytes().contains(&bytes[q])
                                        && let Some(mutated) = mutate_quoted_code(inner, &codelists[&var_upper])
                                    {
                                        let line = line_of_offset(text, q);
                                        if let Some(seed) = make_replacement_seed(
                                            "codelist_value",
                                            file,
                                            "SAS041",
                                            text,
                                            SeedLocation { anchor_line: line, mutated_line: line, call_line: None },
                                            (q + 1, qend - 1),
                                            &mutated,
                                        ) {
                                            seeds.push(seed);
                                        }
                                    }
                                }
                            }
                            i = close + 1;
                            continue;
                        }
                    }

                    // Handle `=` and `EQ` comparisons and `V = 'const';` DATA step assignments.
                    let equals = bytes[after_v] == b'=';
                    let op_end = if equals {
                        Some(after_v + 1)
                    } else {
                        read_ident(text, kinds, after_v)
                            .filter(|&(os, oe)| text[os..oe].eq_ignore_ascii_case("EQ"))
                            .map(|(_, after_eq)| after_eq)
                    };

                    if let Some(after_op) = op_end {
                        let qstart = skip_ws_and_comments(bytes, kinds, after_op);
                        if qstart < stmt_end && matches!(kinds[qstart], CharKind::SingleQuote | CharKind::DoubleQuote) {
                            let qkind = kinds[qstart];
                            let mut qend = qstart + 1;
                            while qend < stmt_end && kinds[qend] == qkind {
                                qend += 1;
                            }
                            let next = next_token_after(text, kinds, qend, stmt_end);
                            let rhs_valid = if is_comp_ctx {
                                is_valid_comp_next(&next)
                            } else {
                                is_assign_ctx && equals && next == NextToken::StmtEnd
                            };
                            if qend >= qstart + 2 && rhs_valid {
                                let inner = &text[qstart + 1..qend - 1];
                                let quote_byte = bytes[qstart];
                                if !inner.as_bytes().contains(&quote_byte)
                                    && let Some(mutated_inner) = mutate_quoted_code(inner, &codelists[&var_upper])
                                {
                                    let line = line_of_offset(text, qstart);
                                    if let Some(seed) = make_replacement_seed(
                                        "codelist_value",
                                        file,
                                        "SAS041",
                                        text,
                                        SeedLocation { anchor_line: line, mutated_line: line, call_line: None },
                                        (qstart + 1, qend - 1),
                                        &mutated_inner,
                                    ) {
                                        seeds.push(seed);
                                    }
                                }
                            }
                            i = qend;
                            continue;
                        }
                    }
                    i = vend;
                }
            }
        }
        stmt_start = stmt_end + 1;
    }
    seeds
}

/// Splits top-level comma-separated arguments inside `open..close` of a macro call.
fn split_macro_args(bytes: &[u8], kinds: &[CharKind], open: usize, close: usize) -> Vec<(usize, usize)> {
    let mut args = Vec::new();
    let mut depth = 0usize;
    let mut start = open + 1;
    let mut i = open + 1;
    while i < close {
        if kinds[i] == CharKind::Code {
            match bytes[i] {
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                b',' if depth == 0 => {
                    args.push((start, i));
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    args.push((start, close));
    args
}

/// Finds the top-level `=` byte offset inside an argument span, if present.
fn find_top_level_eq(bytes: &[u8], kinds: &[CharKind], start: usize, end: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = start;
    while i < end {
        if kinds[i] == CharKind::Code {
            match bytes[i] {
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                b'=' if depth == 0 => return Some(i),
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn is_bare_macro_expansion_arg(text: &str, kinds: &[CharKind], start: usize, end: usize) -> bool {
    let bytes = text.as_bytes();
    let s = skip_ws_and_comments(bytes, kinds, start);
    if s >= end {
        return false;
    }
    kinds[s] == CharKind::Code && (bytes[s] == b'&' || bytes[s] == b'%')
}

/// Generates `catalog_keyword` (SAS027) and `catalog_required` (SAS033) seeds.
fn seed_catalog_calls(file: &str, text: &str, kinds: &[CharKind], catalog: &CatalogInfo) -> Vec<Seed> {
    if catalog.macros.is_empty() {
        return Vec::new();
    }
    let bytes = text.as_bytes();
    let mut seeds = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if kinds[i] != CharKind::Code || bytes[i] != b'%' {
            i += 1;
            continue;
        }
        let Some((nstart, nend)) = read_ident(text, kinds, i + 1) else {
            i += 1;
            continue;
        };
        let mac_upper = text[nstart..nend].to_ascii_uppercase();
        let Some(mac_info) = catalog.macros.get(&mac_upper) else {
            i = nend;
            continue;
        };
        let open = skip_ws_and_comments(bytes, kinds, nend);
        if open >= bytes.len() || kinds[open] != CharKind::Code || bytes[open] != b'(' {
            i = nend;
            continue;
        }
        let Some(close) = find_matching_paren(bytes, kinds, open) else {
            i = nend;
            continue;
        };
        let call_line = line_of_offset(text, i);
        let args = split_macro_args(bytes, kinds, open, close);
        let has_bare_expansion = args.iter().any(|&(s, e)| {
            find_top_level_eq(bytes, kinds, s, e).is_none() && is_bare_macro_expansion_arg(text, kinds, s, e)
        });
        let all_param_names: BTreeSet<String> = mac_info.params.keys().cloned().collect();

        // Count how often each keyword appears so duplicated keywords are never mutated.
        let mut kw_counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut parsed_args = Vec::new();
        for &(as_, ae) in &args {
            if let Some(eq) = find_top_level_eq(bytes, kinds, as_, ae) {
                let kstart = skip_ws_and_comments(bytes, kinds, as_);
                if let Some((ks, ke)) = read_ident(text, kinds, kstart) {
                    let after_k = skip_ws_and_comments(bytes, kinds, ke);
                    if after_k == eq {
                        let kupper = text[ks..ke].to_ascii_uppercase();
                        *kw_counts.entry(kupper.clone()).or_default() += 1;
                        parsed_args.push(Some((ks, ke, eq, kupper)));
                        continue;
                    }
                }
            }
            parsed_args.push(None);
        }

        for (idx, (arg_span, parsed)) in args.iter().zip(&parsed_args).enumerate() {
            let Some((ks, ke, eq, kupper)) = parsed else { continue };
            let Some(&is_required) = mac_info.params.get(kupper) else { continue };
            if mac_info.prefix_params.contains(kupper) {
                continue;
            }

            // Mutate a non-required keyword name so only SAS027 fires.
            if !is_required && let Some(mutated_kw) = mutate_last_letter(&text[*ks..*ke], &all_param_names) {
                let kw_line = line_of_offset(text, *ks);
                if let Some(seed) = make_replacement_seed(
                    "catalog_keyword",
                    file,
                    "SAS027",
                    text,
                    SeedLocation { anchor_line: kw_line, mutated_line: kw_line, call_line: Some(call_line) },
                    (*ks, *ke),
                    &mutated_kw,
                ) {
                    seeds.push(seed);
                }
            }

            // Remove a required keyword argument when the call keeps other arguments.
            let val_non_empty = !text[*eq + 1..arg_span.1].trim().is_empty();
            let positional_after = parsed_args[idx + 1..].iter().any(Option::is_none);
            if is_required
                && val_non_empty
                && args.len() >= 2
                && !has_bare_expansion
                && !positional_after
                && kw_counts.get(kupper).copied().unwrap_or(0) == 1
            {
                let (rm_start, rm_end) =
                    if idx + 1 < args.len() { (arg_span.0, arg_span.1 + 1) } else { (arg_span.0 - 1, arg_span.1) };
                let preserved_newlines: String = text[rm_start..rm_end].chars().filter(|&c| c == '\n').collect();
                let mut mutated = String::with_capacity(text.len());
                mutated.push_str(&text[..rm_start]);
                mutated.push_str(&preserved_newlines);
                mutated.push_str(&text[rm_end..]);
                if mutated != text && mutated.lines().count() == text.lines().count() {
                    let mutated_line = line_of_offset(text, *ks);
                    let edit = EditShift::from_span(text, rm_start, rm_end, &preserved_newlines);
                    seeds.push(Seed {
                        class: "catalog_required",
                        file: file.to_string(),
                        anchor_line: call_line,
                        mutated_line,
                        call_line: Some(call_line),
                        expected_rule: "SAS033",
                        edit,
                        text: mutated,
                    });
                }
            }
        }
        i = close + 1;
    }
    seeds
}

fn generate_seeds(file: &str, text: &str, spec: &SpecInfo, catalog: &CatalogInfo) -> Vec<Seed> {
    let kinds = classify_sas(text);
    let mut seeds = Vec::new();
    seeds.extend(seed_spec_variables(file, text, &kinds, spec));
    seeds.extend(seed_codelist_values(file, text, &kinds, spec));
    seeds.extend(seed_catalog_calls(file, text, &kinds, catalog));
    seeds
}

/// Copies the whole root directory tree while honoring `exclude` and skipping `.git` and `target`.
fn copy_root_tree(src: &Path, dst: &Path, excludes: &[String]) {
    copy_root_dir(src, src, dst, excludes);
}

fn copy_root_dir(dir: &Path, root: &Path, dst: &Path, excludes: &[String]) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let Ok(rel_path) = path.strip_prefix(root) else { continue };
        let rel = normalize_rel(&rel_path.to_string_lossy());
        let is_dir = path.is_dir();
        if is_dir {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == ".git" || name == "target" || is_excluded(&rel, true, excludes) {
                continue;
            }
            fs::create_dir_all(dst.join(rel_path)).unwrap();
            copy_root_dir(&path, root, dst, excludes);
        } else if path.is_file() && !is_excluded(&rel, false, excludes) {
            let to = dst.join(rel_path);
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::copy(&path, &to).unwrap();
        }
    }
}

/// Builds a sibling relative path next to `rel` for mutant `idx`.
fn sibling_rel_path(rel: &str, idx: usize) -> String {
    let path = Path::new(rel);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("mutant");
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("sas");
    let name = format!("{stem}__se{idx}.{ext}");
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => normalize_rel(&parent.join(name).to_string_lossy()),
        _ => name,
    }
}

fn baseline_matches(mutated: &Finding, clean: &Finding, shift: &EditShift) -> bool {
    mutated.rule == clean.rule
        && mutated.message == clean.message
        && mutated.line == clean.line
        && mutated.column == shift.shift_col(clean.line, clean.column)
        && mutated.end_line == clean.end_line
        && mutated.end_column == shift.shift_col(clean.end_line, clean.end_column)
}

/// Returns findings present on the mutant that do not match any baseline finding after shifting positions for the edit.
fn new_findings(mutated: &[Finding], clean: &[Finding], shift: &EditShift) -> Vec<Finding> {
    let mut remaining = clean.to_vec();
    mutated
        .iter()
        .filter(|f| match remaining.iter().position(|c| baseline_matches(f, c, shift)) {
            Some(pos) => {
                remaining.swap_remove(pos);
                false
            }
            None => true,
        })
        .cloned()
        .collect()
}

/// Scores one seed against its mutant findings, crediting at most one finding on the anchor line or two lines below.
fn score_seed(seed: &Seed, mutated: &[Finding], clean: &[Finding]) -> SeedScore {
    let added = new_findings(mutated, clean, &seed.edit);
    let matched_index = added
        .iter()
        .position(|f| f.rule == seed.expected_rule && (seed.anchor_line..=seed.anchor_line + 2).contains(&f.line));
    let new_findings = added.into_iter().enumerate().map(|(idx, f)| (f, matched_index == Some(idx))).collect();
    SeedScore { detected: matched_index.is_some(), new_findings }
}

fn median_ms(samples: &[f64]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 { sorted[mid] } else { (sorted[mid - 1] + sorted[mid]) / 2.0 }
}

fn max_ms(samples: &[f64]) -> f64 {
    samples.iter().copied().fold(0.0_f64, f64::max)
}

#[test]
fn study_eval() {
    let Ok(config_path) = std::env::var("SAS_STUDY_EVAL") else {
        eprintln!("study_eval skipped: SAS_STUDY_EVAL is not set");
        return;
    };
    if config_path.trim().is_empty() {
        eprintln!("study_eval skipped: SAS_STUDY_EVAL is empty");
        return;
    }

    let config_text = fs::read_to_string(&config_path)
        .unwrap_or_else(|error| panic!("failed to read SAS_STUDY_EVAL file {config_path}: {error}"));
    let config: EvalConfig = serde_json::from_str(&config_text)
        .unwrap_or_else(|error| panic!("invalid SAS_STUDY_EVAL JSON in {config_path}: {error}"));

    let root = PathBuf::from(&config.root);
    assert!(root.is_dir(), "study root does not exist: {}", root.display());
    let excludes: Vec<String> = config.exclude.iter().map(|e| normalize_rel(e)).collect();
    let programs = discover_programs(&root, &config);
    assert!(!programs.is_empty(), "no programs found under {}", root.display());

    let bin = PathBuf::from(env!("CARGO_BIN_EXE_sas-language-server"));
    let abs_settings = absolutize_settings(&root, &config.settings);
    let abs_settings_str = abs_settings.to_string();

    // Clean run on every program with the study settings, in a copy of the root without the excluded folders, so
    // that the clean run and the mutants see the same workspace.
    let clean_root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("study-eval-clean-{}", std::process::id()));
    let _ = fs::remove_dir_all(&clean_root);
    copy_root_tree(&root, &clean_root, &excludes);
    let clean = check_batched(&bin, &clean_root, &abs_settings_str, &programs);
    let known_set: BTreeSet<(String, usize, String)> =
        config.known.iter().map(|k| (normalize_rel(&k.file), k.line, k.rule.clone())).collect();

    let mut false_findings_by_program: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut total_false_findings = 0usize;
    let mut clean_records = Vec::new();
    for prog in &programs {
        let found = clean.get(prog).cloned().unwrap_or_default();
        for f in &found {
            let is_error_or_warning = matches!(f.severity.as_str(), "error" | "warning");
            let is_known = known_set.contains(&(prog.clone(), f.line, f.rule.clone()));
            let mut rec = f.to_json();
            if let Some(obj) = rec.as_object_mut() {
                obj.insert("file".to_string(), Value::String(prog.clone()));
                obj.insert("known".to_string(), Value::Bool(is_known));
            }
            clean_records.push(rec.clone());
            if is_error_or_warning && !is_known {
                total_false_findings += 1;
                false_findings_by_program.entry(prog.clone()).or_default().push(rec);
            }
        }
    }

    println!("False findings per program ({total_false_findings} total):");
    for prog in &programs {
        if let Some(items) = false_findings_by_program.get(prog) {
            println!("  {prog}: {}", items.len());
            for item in items {
                println!("    line {} {}: {}", item["line"], item["rule"], item["message"]);
            }
        }
    }

    // Seed generation from workbook metadata and catalogue JSON.
    let spec_info = load_spec_info(&bin, &root, &abs_settings);
    let catalog_info = load_catalog_info(&clean_root, &abs_settings);
    let mut sources: BTreeMap<String, String> = BTreeMap::new();
    let mut seeds = Vec::new();
    for prog in &programs {
        let text = fs::read_to_string(root.join(prog)).unwrap();
        let has_syntax_error = clean.get(prog).is_some_and(|list| {
            list.iter().any(|f| matches!(f.rule.as_str(), "SAS001" | "SAS002" | "SAS003" | "SAS008"))
        });
        if !has_syntax_error {
            seeds.extend(generate_seeds(prog, &text, &spec_info, &catalog_info));
        }
        sources.insert(prog.clone(), text);
    }

    // Write every mutant as a sibling of its program in worker copies of the whole root folder.
    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("study-eval-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    let defines_macro =
        |seed: &Seed| sources.get(&seed.file).is_some_and(|text| text.to_ascii_lowercase().contains("%macro"));
    let (alone, shared): (Vec<usize>, Vec<usize>) = (0..seeds.len()).partition(|&idx| defines_macro(&seeds[idx]));
    let sibling_entry = |&idx: &usize| (idx, sibling_rel_path(&seeds[idx].file, idx));
    let mut runs: Vec<Vec<(usize, String)>> = alone.iter().map(|idx| vec![sibling_entry(idx)]).collect();
    runs.extend(shared.chunks(BATCH).map(|chunk| chunk.iter().map(sibling_entry).collect()));

    let mut seed_results: Vec<Vec<Finding>> = vec![Vec::new(); seeds.len()];
    if !runs.is_empty() {
        let next = AtomicUsize::new(0);
        let workers = thread::available_parallelism().map_or(2, usize::from).min(runs.len());
        thread::scope(|scope| {
            let (runs, next, bin, root, work, abs_settings_str, seeds, excludes) =
                (&runs, &next, &bin, &root, &work, &abs_settings_str, &seeds, &excludes);
            let handles: Vec<_> = (0..workers)
                .map(|worker| {
                    scope.spawn(move || {
                        let worker_root = work.join(format!("w{worker}"));
                        copy_root_tree(root, &worker_root, excludes);
                        let mut local = Vec::new();
                        while let Some(batch) = runs.get(next.fetch_add(1, Ordering::Relaxed)) {
                            let mut batch_files = Vec::with_capacity(batch.len());
                            for (idx, rel) in batch {
                                let dest = worker_root.join(rel);
                                if let Some(parent) = dest.parent() {
                                    fs::create_dir_all(parent).unwrap();
                                }
                                fs::write(&dest, &seeds[*idx].text).unwrap();
                                batch_files.push(rel.clone());
                            }
                            let found_map = check_batched(bin, &worker_root, abs_settings_str, &batch_files);
                            for (idx, rel) in batch {
                                let found = found_map.get(rel).cloned().unwrap_or_default();
                                local.push((*idx, found));
                                let _ = fs::remove_file(worker_root.join(rel));
                            }
                        }
                        local
                    })
                })
                .collect();
            for handle in handles {
                for (idx, found) in handle.join().expect("study_eval worker panicked") {
                    seed_results[idx] = found;
                }
            }
        });
    }
    let _ = fs::remove_dir_all(&work);

    // Score seeded run per class and overall precision.
    let mut per_class: BTreeMap<&str, (usize, usize)> = SEED_CLASSES.iter().map(|&c| (c, (0, 0))).collect();
    let mut new_total = 0usize;
    let mut matched_total = 0usize;
    let mut seed_records = Vec::new();
    for (seed, found) in seeds.iter().zip(&seed_results) {
        let base = clean.get(&seed.file).map_or(&[][..], Vec::as_slice);
        let score = score_seed(seed, found, base);
        new_total += score.new_findings.len();
        matched_total += usize::from(score.detected);
        let entry = per_class.entry(seed.class).or_default();
        entry.0 += 1;
        entry.1 += usize::from(score.detected);
        seed_records.push(json!({
            "class": seed.class,
            "file": seed.file,
            "anchor_line": seed.anchor_line,
            "mutated_line": seed.mutated_line,
            "call_line": seed.call_line,
            "expected_rule": seed.expected_rule,
            "detected": score.detected,
            "findings": found.iter().map(Finding::to_json).collect::<Vec<_>>(),
            "new_findings": score.new_findings.iter().map(|(f, matched)| {
                let mut obj = f.to_json();
                if let Some(map) = obj.as_object_mut() {
                    map.insert("matched".to_string(), Value::Bool(*matched));
                }
                obj
            }).collect::<Vec<_>>(),
        }));
    }
    let precision = if new_total == 0 { 1.0 } else { matched_total as f64 / new_total as f64 };

    println!("Seeded evaluation by class:");
    println!("  {:<20} {:>6} {:>10} {:>8}", "class", "seeds", "detected", "recall");
    for class in SEED_CLASSES {
        let (count, detected) = per_class[class];
        let recall = if count == 0 { 0.0 } else { detected as f64 / count as f64 };
        println!("  {class:<20} {count:>6} {detected:>10} {recall:>8.3}");
    }
    println!("Seeded precision: {precision:.4} ({matched_total}/{new_total})");

    // Timing with release binary when present.
    let release_name = if cfg!(windows) { "sas-language-server.exe" } else { "sas-language-server" };
    let release_bin = manifest().join("target/release").join(release_name);
    let timing_bin = if release_bin.is_file() { release_bin.clone() } else { bin.clone() };
    let using_release = release_bin.is_file();

    let mut timing_failures = Vec::new();
    let mut check_times_ms = Vec::new();
    for prog in &programs {
        let start = Instant::now();
        match run_check_bin(&timing_bin, &root, &abs_settings_str, std::slice::from_ref(prog)) {
            Ok(_) => check_times_ms.push(start.elapsed().as_secs_f64() * 1000.0),
            Err(error) => timing_failures.push(format!("timed check failed for {prog}: {error}")),
        }
    }

    let mut workbook_bytes: BTreeMap<String, u64> = BTreeMap::new();
    let mut total_workbook_bytes = 0u64;
    for path in workbook_paths(&root, &abs_settings) {
        let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        total_workbook_bytes += size;
        workbook_bytes.insert(path.to_string_lossy().into_owned(), size);
    }

    let mut lookup_times_ms = Vec::new();
    let mut lookup_bytes: BTreeMap<String, usize> = BTreeMap::new();
    if !spec_info.datasets.is_empty() {
        let mut mcp = McpClient::start(&timing_bin, &root, &abs_settings_str);
        // Cold call warms the workbook cache.
        match mcp.call_tool("spec_lookup", json!({})) {
            Ok((res, _)) if res["isError"] == false => {
                for ds in spec_info.datasets.keys() {
                    let start = Instant::now();
                    match mcp.call_tool("spec_lookup", json!({ "dataset": ds })) {
                        Ok((res, bytes)) if res["isError"] == false => {
                            lookup_times_ms.push(start.elapsed().as_secs_f64() * 1000.0);
                            lookup_bytes.insert(ds.clone(), bytes);
                        }
                        Ok((res, _)) => timing_failures.push(format!("timed spec_lookup failed for {ds}: {res}")),
                        Err(error) => {
                            timing_failures.push(format!("timed spec_lookup transport failed for {ds}: {error}"))
                        }
                    }
                }
            }
            Ok((res, _)) => timing_failures.push(format!("warm-up spec_lookup failed: {res}")),
            Err(error) => timing_failures.push(format!("warm-up spec_lookup transport failed: {error}")),
        }
    }

    println!(
        "Timing ({}): check median {:.1} ms, max {:.1} ms; warm spec_lookup median {:.1} ms, max {:.1} ms",
        if using_release { "release" } else { "debug fallback" },
        median_ms(&check_times_ms),
        max_ms(&check_times_ms),
        median_ms(&lookup_times_ms),
        max_ms(&lookup_times_ms)
    );
    println!("Workbook bytes: {total_workbook_bytes} total ({workbook_bytes:?})");
    println!("spec_lookup result bytes: {lookup_bytes:?}");

    let report_path = manifest().join("target/study-eval.json");
    fs::create_dir_all(report_path.parent().unwrap()).unwrap();
    let report = json!({
        "root": root,
        "programs": programs,
        "clean_findings": clean_records,
        "false_findings": false_findings_by_program,
        "precision": precision,
        "classes": SEED_CLASSES.iter().map(|&c| {
            let (count, detected) = per_class[c];
            let recall = if count == 0 { 0.0 } else { detected as f64 / count as f64 };
            json!({ "class": c, "seeds": count, "detected": detected, "recall": recall })
        }).collect::<Vec<_>>(),
        "seeds": seed_records,
        "timings": {
            "binary": if using_release { "release" } else { "debug" },
            "check_ms": { "median": median_ms(&check_times_ms), "max": max_ms(&check_times_ms), "samples": check_times_ms },
            "spec_lookup_warm_ms": { "median": median_ms(&lookup_times_ms), "max": max_ms(&lookup_times_ms), "samples": lookup_times_ms },
            "workbook_bytes": workbook_bytes,
            "total_workbook_bytes": total_workbook_bytes,
            "spec_lookup_bytes": lookup_bytes,
            "failures": timing_failures,
        }
    });
    fs::write(&report_path, serde_json::to_string_pretty(&report).unwrap()).unwrap();

    let mut failures = Vec::new();
    if total_false_findings > 0 {
        failures.push(format!("{total_false_findings} false finding(s) on clean run"));
    }
    for class in SEED_CLASSES {
        let (count, detected) = per_class[class];
        if count >= 5 {
            let recall = detected as f64 / count as f64;
            if recall < 0.95 {
                failures.push(format!("class {class} recall {recall:.3} ({detected}/{count}) is below 0.95"));
            }
        }
    }
    if matched_total != new_total {
        failures.push(format!("seeded precision {precision:.4} ({matched_total}/{new_total}) is below 1.0"));
    }
    failures.extend(timing_failures);
    assert!(failures.is_empty(), "{}\nreport written to {}", failures.join("\n"), report_path.display());
}

#[test]
fn mutators_are_conservative_and_preserve_line_counts() {
    let mut spec = SpecInfo::default();
    spec.datasets.insert("DM".to_string(), ["USUBJID", "ARMCD"].into_iter().map(String::from).collect());
    spec.datasets.insert("ADSL".to_string(), ["USUBJID", "ARMCD", "SAFFL"].into_iter().map(String::from).collect());
    spec.dataset_librefs.insert("DM".to_string(), Some(["SDTM".to_string()].into_iter().collect()));
    spec.dataset_librefs.insert("ADSL".to_string(), Some(["ADAM".to_string()].into_iter().collect()));
    let mut adsl_cl = BTreeMap::new();
    adsl_cl.insert("SAFFL".to_string(), ["Y", "N"].into_iter().map(String::from).collect());
    adsl_cl.insert("ARMCD".to_string(), ["TRT", "PBO"].into_iter().map(String::from).collect());
    spec.codelists.insert("ADSL".to_string(), adsl_cl);

    let mut catalog = CatalogInfo::default();
    let mut trim = CatalogMacro::default();
    trim.params.insert("DATAIN".to_string(), true);
    trim.params.insert("EXCLUDEVARS".to_string(), false);
    trim.params.insert("CODEOUTPREFIX".to_string(), false);
    trim.prefix_params.insert("CODEOUTPREFIX".to_string());
    catalog.macros.insert("MXTRIMLEN".to_string(), trim);

    let program = "\
data work.adsl;
  set adam.adsl(keep=USUBJID ARMCD where=(ARMCD = 'TRT'));
  set adam.dm(keep=USUBJID);
  set sdtm.dm(keep=USUBJID);
  if ARMCD in ('TRT', 'PBO') then SAFFL = 'Y';
  if 'A' || ARMCD = 'TRT' then SAFFL = 'N';
  if ARMCD = 'TRT' || 'B' then output;
  if ARMCD in ('TRT' || 'B') then output;
  %mxTrimLen(
    dataIn=work.adsl,
    excludeVars=USUBJID,
    codeOutPrefix=ae_
  )
  %mxTrimLen(&all_args, excludeVars=USUBJID)
run;
";
    let seeds = generate_seeds("adam/qc_adsl.sas", program, &spec, &catalog);
    let expected_lines = program.lines().count();
    for seed in &seeds {
        assert_eq!(seed.text.lines().count(), expected_lines, "line count changed for {}", seed.class);
        assert_ne!(seed.text, program);
    }

    // Per-dataset librefs allow adam.adsl (line 2) and sdtm.dm (line 4), and skip adam.dm (line 3).
    let spec_var_seeds: Vec<&Seed> = seeds.iter().filter(|s| s.class == "spec_variable").collect();
    assert!(spec_var_seeds.iter().all(|s| s.expected_rule == "SAS040"));
    assert!(spec_var_seeds.iter().any(|s| s.anchor_line == 2));
    assert!(spec_var_seeds.iter().any(|s| s.anchor_line == 4));
    assert!(spec_var_seeds.iter().all(|s| s.anchor_line != 3), "adam.dm must not be seeded: {spec_var_seeds:?}");

    // Codelist seeds cover line 2, line 5 and only SAFFL='N' on line 6, skipping concatenations on lines 6, 7 and 8.
    let cl_seeds: Vec<&Seed> = seeds.iter().filter(|s| s.class == "codelist_value").collect();
    assert!(cl_seeds.iter().all(|s| s.expected_rule == "SAS041"));
    assert!(cl_seeds.iter().any(|s| s.anchor_line == 2));
    assert_eq!(cl_seeds.iter().filter(|s| s.anchor_line == 5).count(), 3, "{cl_seeds:?}");
    let line6_cl: Vec<&Seed> = cl_seeds.iter().copied().filter(|s| s.anchor_line == 6).collect();
    assert_eq!(line6_cl.len(), 1, "concatenation on line 6 must be skipped, only SAFFL='N' seeded: {line6_cl:?}");
    assert!(line6_cl[0].text.contains("'A' || ARMCD = 'TRT'"), "LHS concat must stay untouched: {}", line6_cl[0].text);
    assert!(cl_seeds.iter().all(|s| s.anchor_line != 7 && s.anchor_line != 8), "RHS/IN concat skipped: {cl_seeds:?}");

    for (assignments, expected_count) in [
        ("%let src=adam.adsl;", 1),
        ("%macro m; %let src=adam.adsl; %mend;", 0),
        ("%let src=adam.adsl; %macro m; %let SRC=work.x; %mend;", 0),
        ("%macro m; %let SRC=work.x; %mend; %let src=adam.adsl;", 0),
    ] {
        let program = format!("{assignments}\ndata scratch;\nset &src;\nif ARMCD = 'TRT' then output;\nrun;");
        let seeds = generate_seeds("scratch.sas", &program, &spec, &catalog);
        assert_eq!(
            seeds.iter().filter(|seed| seed.class == "codelist_value").count(),
            expected_count,
            "{assignments}: {seeds:?}",
        );
    }

    for statement in [
        "if ARMCD ^= 'TRT' then output;",
        "if ARMCD ~= 'TRT' then output;",
        "if ARMCD ¬= 'TRT' then output;",
        "if ARMCD ne 'TRT' then output;",
        "if ARMCD not in ('TRT') then output;",
        "if not /* filter */ (ARMCD = 'TRT') then output;",
        "if ^(ARMCD in ('TRT') or (ARMCD = 'PBO')) then output;",
        "if ~(ARMCD = 'TRT' or ARMCD = 'PBO') then output;",
        "if ¬(ARMCD = 'TRT' or ARMCD = 'PBO') then output;",
        "if ARMCD = 'TRT' then /* filter */ delete;",
        "else if (ARMCD in ('TRT') or ARMCD = 'PBO')\nthen delete;",
    ] {
        let program = format!("data adsl;\n{statement}\nrun;\n");
        let seeds = generate_seeds("adsl.sas", &program, &spec, &catalog);
        assert!(seeds.iter().all(|seed| seed.class != "codelist_value"), "{statement}: {seeds:?}");
    }

    for statement in [
        "if ARMCD = 'TRT' then output;",
        "if ARMCD eq 'TRT' then delete_flag = 1;",
        "if ARMCD in ('TRT') then output;",
        "if not (ARMCD = 'PBO') or ARMCD = 'TRT' then output;",
        "if ARMCD = 'TRT' then if ARMCD in ('PBO') then delete;",
    ] {
        let program = format!("data adsl;\n{statement}\nrun;\n");
        let seeds = generate_seeds("adsl.sas", &program, &spec, &catalog);
        let values: Vec<_> = seeds.iter().filter(|seed| seed.class == "codelist_value").collect();
        assert_eq!(values.len(), 1, "{statement}: {values:?}");
        assert!(values[0].text.contains("'TRZ'"), "{statement}: {values:?}");
    }

    // Only `excludeVars` is mutated for `catalog_keyword`, never required `dataIn` or prefix param `codeOutPrefix`.
    let kw_seeds: Vec<&Seed> = seeds.iter().filter(|s| s.class == "catalog_keyword").collect();
    assert!(kw_seeds.iter().all(|s| !s.text.contains("codeOutPrefi") || s.text.contains("codeOutPrefix=")));
    assert!(kw_seeds.iter().any(|s| s.anchor_line == 11 && s.mutated_line == 11 && s.call_line == Some(9)));

    // Only the first call without bare `&all_args` produces a `catalog_required` seed recording both call and edit lines.
    let req_seeds: Vec<&Seed> = seeds.iter().filter(|s| s.class == "catalog_required").collect();
    assert_eq!(req_seeds.len(), 1, "{req_seeds:?}");
    assert_eq!(req_seeds[0].anchor_line, 9);
    assert_eq!(req_seeds[0].call_line, Some(9));
    assert_eq!(req_seeds[0].mutated_line, 10);
    assert_eq!(req_seeds[0].expected_rule, "SAS033");

    // When `diagnostics.spec` is false, workbook rules produce zero seeds while catalogue seeds remain.
    assert!(diagnostics_spec_enabled(&json!({})));
    assert!(!diagnostics_spec_enabled(&json!({ "diagnostics": { "spec": false } })));
    assert!(!diagnostics_spec_enabled(&json!({ "sasLanguageServer": { "diagnostics": { "spec": false } } })));
    let mut disabled_spec = spec.clone();
    disabled_spec.spec_enabled = false;
    let disabled_seeds = generate_seeds("adam/qc_adsl.sas", program, &disabled_spec, &catalog);
    assert!(disabled_seeds.iter().all(|s| s.class != "spec_variable" && s.class != "codelist_value"));
    assert!(disabled_seeds.iter().any(|s| s.class == "catalog_keyword"));
    assert!(disabled_seeds.iter().any(|s| s.class == "catalog_required"));
}

#[test]
fn mutators_only_seed_dataset_references_from_supported_proc_options() {
    let mut spec = SpecInfo::default();
    spec.datasets.insert("DM".into(), ["STUDYID", "FLAG"].into_iter().map(String::from).collect());
    spec.dataset_librefs.insert("DM".into(), Some(["CLIN".into()].into_iter().collect()));
    spec.codelists.insert("DM".into(), BTreeMap::from([("FLAG".into(), BTreeSet::from(["A".into()]))]));
    let catalog = CatalogInfo::default();

    for program in [
        "proc copy in=work out=dm; quit; data scratch; flag='A'; run;",
        "proc datasets lib=work data=clin.dm(keep=flag); quit;",
        "proc datasets library=work; append base=work.scratch data=clin.dm(keep=studyid flag); run; quit;",
        "proc datasets library=work; append base=work.scratch data=clin.dm; run; quit;
data scratch; flag='A'; run;",
        "proc copy in=work out=work; select scratch / data=clin.dm(keep=flag); run; quit;
data scratch; flag='A'; run;",
        "proc sort data=work.scratch(where=(data=clin.dm(keep=flag))); by flag; run;",
        "proc sort data=work.scratch(rename=(out=dm)); by flag; run;
data scratch; flag='A'; run;",
        "proc sort data=work.scratch(where=(out=dm)); by flag; run;
data scratch; flag='A'; run;",
    ] {
        let seeds = generate_seeds("scratch.sas", program, &spec, &catalog);
        assert!(seeds.is_empty(), "{program}: {seeds:?}");
    }

    let program = "proc datasets library=work; quit;
proc sort data=clin.dm(keep=flag) out=scratch; by flag; run;
data scratch; flag='A'; run;";
    let seeds = generate_seeds("scratch.sas", program, &spec, &catalog);
    assert_eq!(seeds.iter().map(|seed| seed.expected_rule).collect::<Vec<_>>(), ["SAS040", "SAS041"], "{seeds:?}");
}

#[test]
fn mutators_skip_sql_references_in_macro_bearing_clauses() {
    let mut spec = SpecInfo::default();
    spec.datasets.insert("DM".into(), BTreeSet::from(["FLAG".into()]));
    spec.codelists.insert("DM".into(), BTreeMap::from([("FLAG".into(), BTreeSet::from(["A".into()]))]));
    let catalog = CatalogInfo::default();

    for source in ["&extra", "&&extra", "%extra()", "work.extra as &extra_alias"] {
        let program = format!(
            "proc sql; select * from clin.dm(keep=flag) a, {source}; quit;\n\
                               data scratch; flag='A'; run;"
        );
        let seeds = generate_seeds("scratch.sas", &program, &spec, &catalog);
        assert!(seeds.is_empty(), "{program}: {seeds:?}");
    }

    let program = "proc sql; select * from clin.dm(keep=flag where=(flag='A' & flag ne '&literal')) a
                   where a.flag ne \"Signs & Symptoms (%)\"; quit;";
    let seeds = generate_seeds("scratch.sas", program, &spec, &catalog);
    assert!(seeds.iter().any(|seed| seed.class == "spec_variable"), "{seeds:?}");
}

#[test]
fn codelist_seeds_avoid_values_quoted_in_workbook_notes() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let path = root.join(format!("study-eval-notes-{}.xlsx", std::process::id()));
    let mut workbook = rust_xlsxwriter::Workbook::new();
    let variables = workbook.add_worksheet().set_name("Variable Metadata").unwrap();
    variables
        .write_row(
            0,
            0,
            [
                "Dataset Name",
                "Variable Name",
                "Codelist",
                "Source / Derivation / Comment",
                "Comments / Mapping instructions",
            ],
        )
        .unwrap();
    variables.write_row(1, 0, ["ADSL", "ARMCD", "ARM", "Use 'TRZ' for derived values"]).unwrap();
    variables.write_row(2, 0, ["DM", "ARMCD", "", "", "Map to \"PBZ\""]).unwrap();
    let codes = workbook.add_worksheet().set_name("Codelist").unwrap();
    codes.write_row(0, 0, ["Codelist Name", "Code"]).unwrap();
    codes.write_row(1, 0, ["ARM", "TRT"]).unwrap();
    codes.write_row(2, 0, ["ARM", "PBO"]).unwrap();
    workbook.save(&path).unwrap();

    let bin = Path::new(env!("CARGO_BIN_EXE_sas-language-server"));
    let settings = json!({ "specWorkbooks": [{ "path": path, "librefs": ["SDTM"] }] });
    let spec = load_spec_info(bin, root, &settings);
    fs::remove_file(path).unwrap();

    let program = "data adsl; set sdtm.dm; if ARMCD in ('TRT', 'PBO'); run;";
    let seeds = generate_seeds("adsl.sas", program, &spec, &CatalogInfo::default());
    let values: Vec<_> = seeds.iter().filter(|seed| seed.class == "codelist_value").collect();
    assert_eq!(values.len(), 2, "{values:?}");
    assert!(values.iter().any(|seed| seed.text.contains("'TRQ', 'PBO'")), "{values:?}");
    assert!(values.iter().any(|seed| seed.text.contains("'TRT', 'PBQ'")), "{values:?}");
}

#[test]
fn codelist_resolver_and_sql_dataset_detection_handle_aliases_and_multiple_codelists() {
    // Multiple codelist names joined with `, ` must be resolved per spec section 1 and 6.1.
    let codelists = json!({
        "CL_TRT": [{ "code": "TRT ", "decode": "Treatment" }],
        "CL_PBO": [{ "code": "PBO", "decode": "Placebo" }]
    });
    let resolved = resolve_variable_codelists("CL_TRT, CL_PBO", codelists.as_object().unwrap());
    assert_eq!(resolved, ["TRT", "PBO"].into_iter().map(String::from).collect());

    let mut spec = SpecInfo::default();
    spec.datasets.insert("ADSL".to_string(), ["USUBJID", "ARMCD"].into_iter().map(String::from).collect());
    spec.dataset_librefs.insert("ADSL".to_string(), Some(["ADAM".to_string()].into_iter().collect()));
    let mut adsl_cl = BTreeMap::new();
    adsl_cl.insert("ARMCD".to_string(), resolved);
    spec.codelists.insert("ADSL".to_string(), adsl_cl);

    // `a.adsl` in a SELECT list is an alias.column reference, not a spec dataset reference.
    let sql_alias_only = "proc sql;\n  select a.adsl from work.other a where ARMCD = 'TRT';\nquit;\n";
    let alias_seeds = generate_seeds("sql_alias.sas", sql_alias_only, &spec, &CatalogInfo::default());
    assert!(alias_seeds.is_empty(), "alias.column must not be treated as a dataset: {alias_seeds:?}");

    // `from adam.adsl a` is a spec reference, so `a.ARMCD = 'TRT'` is seeded.
    let sql_spec_ref = "proc sql;\n  select a.USUBJID from adam.adsl a where a.ARMCD = 'TRT';\nquit;\n";
    let ref_seeds = generate_seeds("sql_ref.sas", sql_spec_ref, &spec, &CatalogInfo::default());
    assert_eq!(ref_seeds.len(), 1, "{ref_seeds:?}");
    assert_eq!(ref_seeds[0].class, "codelist_value");
    assert_eq!(ref_seeds[0].anchor_line, 2);
}

#[test]
fn nameless_catalog_entry_rejects_whole_file_and_root_copy_honors_excludes() {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("study-eval-self-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let src = base.join("study");
    fs::create_dir_all(src.join("adam")).unwrap();
    fs::create_dir_all(src.join("meta")).unwrap();
    fs::create_dir_all(src.join("pool")).unwrap();

    fs::write(
        src.join("meta/bad.json"),
        json!({
            "schema": 1,
            "macros": [
                { "name": "mxBeforeBad", "parameters": [{ "name": "ds", "required": true }] },
                { "description": "missing name" }
            ]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        src.join("meta/good.json"),
        json!({
            "schema": 1,
            "macros": [
                { "name": "mxValid", "parameters": [{ "name": "ds", "required": true }] }
            ]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(src.join("adam/qc_adsl.sas"), "%macro helper; %mend;\n").unwrap();
    fs::write(src.join("adam/common.inc"), "/* included file */\n").unwrap();
    fs::write(src.join("meta/notes.txt"), "metadata\n").unwrap();
    fs::write(src.join("pool/ignored.sas"), "data work.x; run;\n").unwrap();
    fs::write(src.join("pool/ignored.dat"), "raw\n").unwrap();

    let settings = json!({ "macroCatalogs": ["meta/bad.json", "meta/good.json"] });
    let catalog = load_catalog_info(&src, &settings);
    assert!(!catalog.macros.contains_key("MXBEFOREBAD"), "nameless entry must reject whole catalogue file");
    assert!(catalog.macros.contains_key("MXVALID"), "valid catalogue file must still load");

    let dst = base.join("copy");
    copy_root_tree(&src, &dst, &["pool/".to_string()]);
    assert!(dst.join("adam/qc_adsl.sas").is_file());
    assert!(dst.join("adam/common.inc").is_file());
    assert!(dst.join("meta/notes.txt").is_file());
    assert!(!dst.join("pool/ignored.sas").exists());
    assert!(!dst.join("pool/ignored.dat").exists());
    assert_eq!(sibling_rel_path("adam/qc_adsl.sas", 2), "adam/qc_adsl__se2.sas");
    assert_eq!(sibling_rel_path("QC_ADSL.SAS", 0), "QC_ADSL__se0.SAS");

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn baseline_shift_and_single_credit_precision_scoring() {
    let original = "%mxTrimLen(dataIn=work.a, bogus=1)\n";
    let rm_start = "%mxTrimLen(".len();
    let rm_end = "%mxTrimLen(dataIn=work.a,".len();
    let shift = EditShift::from_span(original, rm_start, rm_end, "");

    let make_finding = |rule: &str, line: usize, col: usize, end_col: usize, msg: &str| Finding {
        rule: rule.to_string(),
        severity: "warning".to_string(),
        line,
        column: col,
        end_line: line,
        end_column: end_col,
        message: msg.to_string(),
        hint: "fix".to_string(),
    };

    // Baseline SAS027 on `bogus` was at columns 27..32 and shifts to 13..18 after removing 14 bytes.
    let baseline = vec![make_finding("SAS027", 1, 27, 32, "Unknown parameter bogus")];
    let mutated = vec![
        make_finding("SAS027", 1, 13, 18, "Unknown parameter bogus"),
        make_finding("SAS027", 1, 13, 18, "Different message on same line"),
        make_finding("SAS033", 1, 1, 11, "Missing required parameter dataIn"),
        make_finding("SAS033", 2, 1, 11, "Extra SAS033 in window"),
    ];

    let seed = Seed {
        class: "catalog_required",
        file: "main.sas".to_string(),
        anchor_line: 1,
        mutated_line: 1,
        call_line: Some(1),
        expected_rule: "SAS033",
        edit: shift,
        text: "%mxTrimLen( bogus=1)\n".to_string(),
    };

    let score = score_seed(&seed, &mutated, &baseline);
    assert!(score.detected);
    // Shifted baseline SAS027 is subtracted while the different message and both SAS033 findings remain.
    assert_eq!(score.new_findings.len(), 3, "{:?}", score.new_findings);
    let credited = score.new_findings.iter().filter(|(_, matched)| *matched).count();
    assert_eq!(credited, 1, "at most one finding may be credited per seed: {:?}", score.new_findings);

    // Scoring uses `anchor_line` (call line), not `mutated_line`.
    let multiline_seed = Seed {
        class: "catalog_required",
        file: "main.sas".to_string(),
        anchor_line: 4,
        mutated_line: 6,
        call_line: Some(4),
        expected_rule: "SAS033",
        edit: EditShift { end_line: 6, end_col: 1, col_delta: 0 },
        text: String::new(),
    };
    let on_call_line = vec![make_finding("SAS033", 4, 1, 11, "Missing required parameter dataIn")];
    assert!(score_seed(&multiline_seed, &on_call_line, &[]).detected);
    let past_call_window = vec![make_finding("SAS033", 7, 1, 11, "Missing required parameter dataIn")];
    assert!(!score_seed(&multiline_seed, &past_call_window, &[]).detected);
}
