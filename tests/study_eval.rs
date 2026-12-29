//! Study evaluation harness for `docs/study/SPEC.md` section 7.2.
//!
//! Runs against a real or synthetic study when `SAS_STUDY_EVAL` names a JSON configuration file and passes with a note
//! on standard error when `SAS_STUDY_EVAL` is unset.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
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
    message: String,
}

#[derive(Clone, Debug)]
struct Seed {
    class: &'static str,
    file: String,
    line: usize,
    expected_rule: &'static str,
    text: String,
}

#[derive(Default, Clone)]
struct SpecInfo {
    datasets: BTreeMap<String, BTreeSet<String>>,
    codelists: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
    allowed_librefs: Option<BTreeSet<String>>,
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

fn manifest() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn normalize_rel(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_string()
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
        let excluded = excludes.iter().any(|ex| {
            if ex.ends_with('/') {
                prog.starts_with(ex) || prog.contains(&format!("/{ex}"))
            } else {
                prog == *ex || prog.starts_with(&format!("{ex}/"))
            }
        });
        if !excluded {
            unique.insert(prog);
        }
    }
    unique.into_iter().collect()
}

fn resolve_path(root: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() { path.to_path_buf() } else { root.join(path) }
}

/// Rewrites relative paths inside `settings` against `root` so worker copies read the same workbooks and catalogues.
fn absolutize_settings(root: &Path, settings: &Value) -> Value {
    let mut out = if settings.is_object() { settings.clone() } else { json!({}) };
    if let Some(workbooks) = out.get_mut("specWorkbooks").and_then(Value::as_array_mut) {
        for item in workbooks {
            if let Some(s) = item.as_str() {
                *item = Value::String(resolve_path(root, s).to_string_lossy().into_owned());
            } else if let Some(obj) = item.as_object_mut()
                && let Some(s) = obj.get("path").and_then(Value::as_str)
            {
                obj.insert("path".to_string(), Value::String(resolve_path(root, s).to_string_lossy().into_owned()));
            }
        }
    }
    for key in ["macroCatalogs", "autocall"] {
        if let Some(arr) = out.get_mut(key).and_then(Value::as_array_mut) {
            for item in arr {
                if let Some(s) = item.as_str() {
                    *item = Value::String(resolve_path(root, s).to_string_lossy().into_owned());
                }
            }
        }
    }
    out
}

fn workbook_paths(root: &Path, settings: &Value) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for item in settings["specWorkbooks"].as_array().into_iter().flatten() {
        if let Some(s) = item.as_str() {
            paths.push(resolve_path(root, s));
        } else if let Some(s) = item.get("path").and_then(Value::as_str) {
            paths.push(resolve_path(root, s));
        }
    }
    paths
}

fn allowed_librefs_from_settings(settings: &Value) -> Option<BTreeSet<String>> {
    let workbooks = settings["specWorkbooks"].as_array()?;
    if workbooks.is_empty() {
        return None;
    }
    let mut union = BTreeSet::new();
    for item in workbooks {
        let librefs = item.get("librefs").and_then(Value::as_array)?;
        if librefs.is_empty() {
            return None;
        }
        for lib in librefs {
            if let Some(s) = lib.as_str() {
                union.insert(s.to_ascii_uppercase());
            }
        }
    }
    Some(union)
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
            let list = file["findings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|f| matches!(f["severity"].as_str(), Some("error" | "warning")))
                .map(|f| Finding {
                    rule: f["rule"].as_str().unwrap_or("").to_string(),
                    severity: f["severity"].as_str().unwrap_or("").to_string(),
                    line: f["line"].as_u64().unwrap_or(0) as usize,
                    column: f["column"].as_u64().unwrap_or(0) as usize,
                    message: f["message"].as_str().unwrap_or("").to_string(),
                })
                .collect();
            all.insert(path, list);
        }
        from = to;
    }
    all
}

struct McpClient {
    child: Child,
    stdin: ChildStdin,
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
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        McpClient { child, stdin, stdout, next_id: 0 }
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> (Value, usize) {
        self.next_id += 1;
        let id = self.next_id;
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        });
        writeln!(self.stdin, "{req}").unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let parsed: Value = serde_json::from_str(&line).unwrap();
        let result = parsed["result"].clone();
        let bytes = result["content"][0]["text"].as_str().map(str::len).unwrap_or(line.len());
        (result, bytes)
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Loads workbook datasets, variables and codelists through `spec_lookup`.
fn load_spec_info(bin: &Path, root: &Path, settings: &Value) -> SpecInfo {
    let settings_str = settings.to_string();
    let mut info = SpecInfo { allowed_librefs: allowed_librefs_from_settings(settings), ..SpecInfo::default() };
    let mut mcp = McpClient::start(bin, root, &settings_str);
    let (list_res, _) = mcp.call_tool("spec_lookup", json!({}));
    if list_res["isError"] != false {
        return info;
    }
    let datasets = list_res["structuredContent"]["result"]["datasets"].as_array().cloned().unwrap_or_default();
    for ds in datasets {
        let Some(ds_name) = ds["name"].as_str() else { continue };
        let ds_upper = ds_name.to_ascii_uppercase();
        let (ds_res, _) = mcp.call_tool("spec_lookup", json!({ "dataset": ds_name }));
        if ds_res["isError"] != false {
            continue;
        }
        let body = &ds_res["structuredContent"]["result"];
        let mut vars = BTreeSet::new();
        let mut cl_map = BTreeMap::new();
        let codelists = &body["codelists"];
        for var in body["variables"].as_array().into_iter().flatten() {
            let Some(vname) = var["name"].as_str() else { continue };
            let vupper = vname.to_ascii_uppercase();
            vars.insert(vupper.clone());
            if let Some(cl_name) = var["codelist"].as_str()
                && let Some(entries) = codelists[cl_name].as_array()
            {
                let mut codes = BTreeSet::new();
                for entry in entries {
                    if let Some(code) = entry["code"].as_str() {
                        codes.insert(code.trim_end().to_string());
                    }
                }
                if !codes.is_empty() {
                    cl_map.insert(vupper, codes);
                }
            }
        }
        info.datasets.insert(ds_upper.clone(), vars);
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
    let mut defined_roots = vec![root.to_path_buf()];
    for item in settings["autocall"].as_array().into_iter().flatten() {
        if let Some(s) = item.as_str() {
            defined_roots.push(resolve_path(root, s));
        }
    }
    let workspace_macros = find_defined_macros(&defined_roots);
    let mut info = CatalogInfo::default();
    for item in settings["macroCatalogs"].as_array().into_iter().flatten() {
        let Some(raw) = item.as_str() else { continue };
        let path = resolve_path(root, raw);
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let Ok(parsed) = serde_json::from_str::<Value>(&text) else { continue };
        if parsed["schema"].as_u64() != Some(1) {
            continue;
        }
        for mac in parsed["macros"].as_array().into_iter().flatten() {
            let Some(name) = mac["name"].as_str() else { continue };
            if name.is_empty() {
                continue;
            }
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

fn is_spec_libref(lib_upper: &str, allowed: &Option<BTreeSet<String>>) -> bool {
    if matches!(lib_upper, "WORK" | "SASHELP" | "SASUSER") {
        return false;
    }
    match allowed {
        Some(set) => set.contains(lib_upper),
        None => true,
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
    (start..end)
        .any(|i| matches!(kinds[i], CharKind::Code | CharKind::DoubleQuote) && (bytes[i] == b'&' || bytes[i] == b'%'))
}

fn make_replacement_seed(
    class: &'static str,
    file: &str,
    expected_rule: &'static str,
    text: &str,
    anchor_line: usize,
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
    Some(Seed { class, file: file.to_string(), line: anchor_line, expected_rule, text: mutated })
}

/// Generates `spec_variable` seeds that expect SAS040.
fn seed_spec_variables(file: &str, text: &str, kinds: &[CharKind], spec: &SpecInfo) -> Vec<Seed> {
    if spec.datasets.is_empty() {
        return Vec::new();
    }
    let bytes = text.as_bytes();
    let mut seeds = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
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
                || (word == "DATA" && after_word < bytes.len() && bytes[after_word] == b'='));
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
        if !is_spec_libref(&lib_upper, &spec.allowed_librefs) {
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
        let Some(opt_close) = find_matching_paren(bytes, kinds, opt_open) else {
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
                            line,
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
                                line,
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

/// Finds workbook datasets that a program targets or spec-references and returns the union of codelists per variable.
fn program_codelists(text: &str, kinds: &[CharKind], spec: &SpecInfo) -> BTreeMap<String, BTreeSet<String>> {
    let bytes = text.as_bytes();
    let mut referenced = BTreeSet::new();
    let mut i = 0;
    while i < bytes.len() {
        if kinds[i] != CharKind::Code || !is_ident_start(bytes[i]) {
            i += 1;
            continue;
        }
        let Some((wstart, wend)) = read_ident(text, kinds, i) else {
            i += 1;
            continue;
        };
        let word = text[wstart..wend].to_ascii_uppercase();
        if wend < bytes.len()
            && kinds[wend] == CharKind::Code
            && bytes[wend] == b'.'
            && let Some((dstart, dend)) = read_ident(text, kinds, wend + 1)
        {
            let ds_upper = text[dstart..dend].to_ascii_uppercase();
            if spec.datasets.contains_key(&ds_upper) && is_spec_libref(&word, &spec.allowed_librefs) {
                referenced.insert(ds_upper);
            }
            i = dend;
            continue;
        }
        if matches!(word.as_str(), "DATA" | "OUT" | "TABLE") {
            let mut cursor = skip_ws_and_comments(bytes, kinds, wend);
            if word == "OUT" {
                if cursor < bytes.len() && kinds[cursor] == CharKind::Code && bytes[cursor] == b'=' {
                    cursor = skip_ws_and_comments(bytes, kinds, cursor + 1);
                } else {
                    i = wend;
                    continue;
                }
            }
            if let Some((n1s, n1e)) = read_ident(text, kinds, cursor) {
                if n1e < bytes.len() && kinds[n1e] == CharKind::Code && bytes[n1e] == b'.' {
                    if let Some((n2s, n2e)) = read_ident(text, kinds, n1e + 1) {
                        let ds_upper = text[n2s..n2e].to_ascii_uppercase();
                        if spec.datasets.contains_key(&ds_upper) {
                            referenced.insert(ds_upper);
                        }
                    }
                } else {
                    let ds_upper = text[n1s..n1e].to_ascii_uppercase();
                    if spec.datasets.contains_key(&ds_upper) {
                        referenced.insert(ds_upper);
                    }
                }
            }
        }
        i = wend;
    }

    let mut union: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for ds in referenced {
        if let Some(vars) = spec.codelists.get(&ds) {
            for (var, codes) in vars {
                union.entry(var.clone()).or_default().extend(codes.iter().cloned());
            }
        }
    }
    union
}

fn mutate_quoted_code(raw_inner: &str, allowed_codes: &BTreeSet<String>) -> Option<String> {
    if raw_inner.contains('\n') || raw_inner.contains('&') || raw_inner.contains('%') {
        return None;
    }
    let trimmed = raw_inner.trim_end();
    if trimmed.is_empty() || !allowed_codes.contains(trimmed) {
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
        if !allowed_codes.contains(mutated.trim_end()) {
            return Some(mutated);
        }
    }
    None
}

/// Generates `codelist_value` seeds that expect SAS041.
fn seed_codelist_values(file: &str, text: &str, kinds: &[CharKind], spec: &SpecInfo) -> Vec<Seed> {
    let codelists = program_codelists(text, kinds, spec);
    if codelists.is_empty() {
        return Vec::new();
    }
    let bytes = text.as_bytes();
    let mut seeds = Vec::new();
    let mut stmt_start = 0;
    while stmt_start < bytes.len() {
        let mut stmt_end = stmt_start;
        while stmt_end < bytes.len() && !(kinds[stmt_end] == CharKind::Code && bytes[stmt_end] == b';') {
            stmt_end += 1;
        }
        if !has_macro_trigger(bytes, kinds, stmt_start, stmt_end) {
            let first = skip_ws_and_comments(bytes, kinds, stmt_start);
            let skip_stmt = read_ident(text, kinds, first).is_some_and(|(s, e)| {
                matches!(
                    text[s..e].to_ascii_uppercase().as_str(),
                    "LABEL" | "FORMAT" | "LENGTH" | "ATTRIB" | "TITLE" | "FOOTNOTE" | "ODS" | "FILENAME" | "LIBNAME"
                )
            });
            if !skip_stmt {
                let mut i = first;
                while i < stmt_end {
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
                    let after_v = skip_ws_and_comments(bytes, kinds, vend);
                    if after_v >= stmt_end {
                        i = vend;
                        continue;
                    }
                    // Handle `V in ('A', 'B')` and `V not in ('A', 'B')`.
                    if let Some((os, oe)) = read_ident(text, kinds, after_v) {
                        let op_word = text[os..oe].to_ascii_uppercase();
                        let in_after = if op_word == "IN" {
                            Some(oe)
                        } else if op_word == "NOT" {
                            let next = skip_ws_and_comments(bytes, kinds, oe);
                            read_ident(text, kinds, next).and_then(|(ns, ne)| {
                                if text[ns..ne].eq_ignore_ascii_case("IN") { Some(ne) } else { None }
                            })
                        } else {
                            None
                        };
                        if let Some(after_in) = in_after {
                            let open = skip_ws_and_comments(bytes, kinds, after_in);
                            if open < stmt_end
                                && kinds[open] == CharKind::Code
                                && bytes[open] == b'('
                                && let Some(close) = find_matching_paren(bytes, kinds, open)
                                && close < stmt_end
                            {
                                let mut q = open + 1;
                                while q < close {
                                    if matches!(kinds[q], CharKind::SingleQuote | CharKind::DoubleQuote) {
                                        let qkind = kinds[q];
                                        let mut qend = q + 1;
                                        while qend < close && kinds[qend] == qkind {
                                            qend += 1;
                                        }
                                        if qend >= q + 2 {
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
                                                    line,
                                                    (q + 1, qend - 1),
                                                    &mutated,
                                                ) {
                                                    seeds.push(seed);
                                                }
                                            }
                                        }
                                        q = qend;
                                    } else {
                                        q += 1;
                                    }
                                }
                                i = close + 1;
                                continue;
                            }
                        }
                    }

                    let op_end = if bytes[after_v] == b'=' {
                        Some(after_v + 1)
                    } else if after_v + 1 < stmt_end
                        && matches!(bytes[after_v], b'^' | b'~')
                        && bytes[after_v + 1] == b'='
                    {
                        Some(after_v + 2)
                    } else if let Some((os, oe)) = read_ident(text, kinds, after_v) {
                        if matches!(text[os..oe].to_ascii_uppercase().as_str(), "EQ" | "NE") { Some(oe) } else { None }
                    } else {
                        None
                    };
                    if let Some(after_op) = op_end {
                        let qstart = skip_ws_and_comments(bytes, kinds, after_op);
                        if qstart < stmt_end && matches!(kinds[qstart], CharKind::SingleQuote | CharKind::DoubleQuote) {
                            let qkind = kinds[qstart];
                            let mut qend = qstart + 1;
                            while qend < stmt_end && kinds[qend] == qkind {
                                qend += 1;
                            }
                            let after_q = skip_ws_and_comments(bytes, kinds, qend);
                            let followed_by_concat = after_q + 1 < stmt_end
                                && kinds[after_q] == CharKind::Code
                                && bytes[after_q] == b'|'
                                && bytes[after_q + 1] == b'|';
                            if qend >= qstart + 2 && !followed_by_concat {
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
                                        line,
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
    if kinds[s] == CharKind::Code && (bytes[s] == b'&' || bytes[s] == b'%') {
        return true;
    }
    false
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

        // Count how often each keyword appears so we never mutate duplicated keywords.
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
                if let Some(seed) =
                    make_replacement_seed("catalog_keyword", file, "SAS027", text, kw_line, (*ks, *ke), &mutated_kw)
                {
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
                    seeds.push(Seed {
                        class: "catalog_required",
                        file: file.to_string(),
                        line: call_line,
                        expected_rule: "SAS033",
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

fn copy_sas_tree(src: &Path, dst: &Path) {
    let mut files = Vec::new();
    collect_sas_files(src, src, &mut files);
    for rel in files {
        let from = src.join(&rel);
        let to = dst.join(&rel);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::copy(from, to).unwrap();
    }
}

fn new_findings(mutated: &[Finding], clean: &[Finding]) -> Vec<Finding> {
    let mut remaining = clean.to_vec();
    mutated
        .iter()
        .filter(|f| match remaining.iter().position(|c| c.rule == f.rule && c.line == f.line) {
            Some(pos) => {
                remaining.swap_remove(pos);
                false
            }
            None => true,
        })
        .cloned()
        .collect()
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
    let programs = discover_programs(&root, &config);
    assert!(!programs.is_empty(), "no programs found under {}", root.display());

    let bin = PathBuf::from(env!("CARGO_BIN_EXE_sas-language-server"));
    let abs_settings = absolutize_settings(&root, &config.settings);
    let abs_settings_str = abs_settings.to_string();

    // Clean run on every program with the study settings.
    let clean = check_batched(&bin, &root, &abs_settings_str, &programs);
    let known_set: BTreeSet<(String, usize, String)> =
        config.known.iter().map(|k| (normalize_rel(&k.file), k.line, k.rule.clone())).collect();

    let mut false_findings_by_program: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut total_false_findings = 0usize;
    let mut clean_records = Vec::new();
    for prog in &programs {
        let found = clean.get(prog).cloned().unwrap_or_default();
        for f in &found {
            let is_known = known_set.contains(&(prog.clone(), f.line, f.rule.clone()));
            let rec = json!({
                "file": prog,
                "line": f.line,
                "column": f.column,
                "rule": f.rule,
                "severity": f.severity,
                "message": f.message,
                "known": is_known,
            });
            clean_records.push(rec.clone());
            if !is_known {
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
    let catalog_info = load_catalog_info(&root, &abs_settings);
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

    // Plan and run mutants as siblings inside isolated worker copies of the `.sas` tree.
    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("study-eval-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    let defines_macro =
        |seed: &Seed| sources.get(&seed.file).is_some_and(|text| text.to_ascii_lowercase().contains("%macro"));
    let (alone, shared): (Vec<usize>, Vec<usize>) = (0..seeds.len()).partition(|&idx| defines_macro(&seeds[idx]));
    let mut runs: Vec<Vec<(usize, String)>> = alone.iter().map(|&idx| vec![(idx, seeds[idx].file.clone())]).collect();
    let sibling_name = |&idx: &usize| {
        let stem = seeds[idx].file.trim_end_matches(".sas");
        (idx, format!("{stem}__se{idx}.sas"))
    };
    runs.extend(shared.chunks(BATCH).map(|chunk| chunk.iter().map(sibling_name).collect()));

    let mut seed_results: Vec<Vec<Finding>> = vec![Vec::new(); seeds.len()];
    if !runs.is_empty() {
        let next = AtomicUsize::new(0);
        let workers = thread::available_parallelism().map_or(2, usize::from).min(runs.len());
        thread::scope(|scope| {
            let (runs, next, bin, root, work, abs_settings_str, seeds, sources) =
                (&runs, &next, &bin, &root, &work, &abs_settings_str, &seeds, &sources);
            let handles: Vec<_> = (0..workers)
                .map(|worker| {
                    scope.spawn(move || {
                        let worker_root = work.join(format!("w{worker}"));
                        copy_sas_tree(root, &worker_root);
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
                                match sources.get(rel) {
                                    Some(orig) => fs::write(worker_root.join(rel), orig).unwrap(),
                                    None => {
                                        let _ = fs::remove_file(worker_root.join(rel));
                                    }
                                }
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
        let added = new_findings(found, base);
        let is_match = |f: &Finding| f.rule == seed.expected_rule && (seed.line..=seed.line + 2).contains(&f.line);
        let matched = added.iter().filter(|f| is_match(f)).count();
        let detected = matched > 0;
        new_total += added.len();
        matched_total += matched;
        let entry = per_class.entry(seed.class).or_default();
        entry.0 += 1;
        entry.1 += usize::from(detected);
        seed_records.push(json!({
            "class": seed.class,
            "file": seed.file,
            "line": seed.line,
            "expected_rule": seed.expected_rule,
            "detected": detected,
            "new_findings": added.iter().map(|f| json!({
                "rule": f.rule,
                "line": f.line,
                "column": f.column,
                "message": f.message,
                "matched": is_match(f),
            })).collect::<Vec<_>>(),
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

    let mut check_times_ms = Vec::new();
    for prog in &programs {
        let start = Instant::now();
        let _ = run_check_bin(&timing_bin, &root, &abs_settings_str, std::slice::from_ref(prog));
        check_times_ms.push(start.elapsed().as_secs_f64() * 1000.0);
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
        let _ = mcp.call_tool("spec_lookup", json!({}));
        for ds in spec_info.datasets.keys() {
            let start = Instant::now();
            let (res, bytes) = mcp.call_tool("spec_lookup", json!({ "dataset": ds }));
            if res["isError"] == false {
                lookup_times_ms.push(start.elapsed().as_secs_f64() * 1000.0);
                lookup_bytes.insert(ds.clone(), bytes);
            }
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
    assert!(failures.is_empty(), "{}\nreport written to {}", failures.join("\n"), report_path.display());
}

#[test]
fn mutators_are_conservative_and_preserve_line_counts() {
    let mut spec = SpecInfo::default();
    spec.datasets.insert("ADSL".to_string(), ["USUBJID", "ARMCD", "SAFFL"].into_iter().map(String::from).collect());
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
  if ARMCD in ('TRT', 'PBO') then SAFFL = 'Y';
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

    let spec_var_seeds: Vec<&Seed> = seeds.iter().filter(|s| s.class == "spec_variable").collect();
    assert!(spec_var_seeds.len() >= 2, "expected KEEP= and WHERE= seeds: {spec_var_seeds:?}");
    assert!(spec_var_seeds.iter().all(|s| s.expected_rule == "SAS040" && s.line == 2));
    let cl_seeds: Vec<&Seed> = seeds.iter().filter(|s| s.class == "codelist_value").collect();
    assert!(cl_seeds.len() >= 3, "expected IN (...) and assignment codelist seeds: {cl_seeds:?}");
    assert!(cl_seeds.iter().all(|s| s.expected_rule == "SAS041"));
    // Only `excludeVars` is mutated for `catalog_keyword`, never required `dataIn` or prefix param `codeOutPrefix`.
    let kw_seeds: Vec<&Seed> = seeds.iter().filter(|s| s.class == "catalog_keyword").collect();
    assert!(kw_seeds.iter().all(|s| !s.text.contains("codeOutPrefi") || s.text.contains("codeOutPrefix=")));
    assert!(kw_seeds.iter().any(|s| s.line == 6 && s.expected_rule == "SAS027"));
    // Only the first call without bare `&all_args` produces a `catalog_required` seed anchored on call line 4.
    let req_seeds: Vec<&Seed> = seeds.iter().filter(|s| s.class == "catalog_required").collect();
    assert_eq!(req_seeds.len(), 1, "{req_seeds:?}");
    assert_eq!(req_seeds[0].line, 4);
    assert_eq!(req_seeds[0].expected_rule, "SAS033");
}
