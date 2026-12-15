//! The Model Context Protocol mode, which offers the features of the language server as tools on standard input and
//! output.
//!
//! Each message is one JSON-RPC 2.0 object on one line. The server answers requests in order, sends no requests or
//! notifications, and exits when standard input ends. Logs go to standard error.

mod arguments;
mod documents;
mod session;
mod tools;

use std::io::{self, BufRead, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::time::Instant;

use serde_json::{Map, Value, json};

use crate::logging;
use crate::settings::Settings;
use session::Session;

/// The protocol versions that `initialize` accepts. The last one is the latest.
const PROTOCOL_VERSIONS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

/// The environment variable that holds the settings in the format of the LSP initialization options.
const SETTINGS_VARIABLE: &str = "SAS_LANGUAGE_SERVER_SETTINGS";

/// The `instructions` of the result of `initialize`.
const INSTRUCTIONS: &str = "Tools for SAS, DS2 and CASL programs from sas-language-server. Lines and characters are \
0-based. The encoding argument selects the unit of every character offset in the arguments and the results, utf-16 \
code units by default or utf-8 bytes. A file is an absolute path, a path relative to the first workspace root or a \
file: URI. The tools read the files on disk at every call. No tool changes a file. Rename, formatting and code \
actions return edits that the agent applies itself.";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// The code and the message of a JSON-RPC error.
type Failure = (i64, String);

/// Reads messages from standard input and writes the responses to standard output until standard input ends.
pub fn serve(roots: Vec<PathBuf>) -> io::Result<()> {
    let settings = settings_from_environment();
    logging::info(format_args!("MCP server started with roots {roots:?} and settings {settings:?}"));
    let mut session = Session::new(roots, settings);
    let mut input = io::stdin().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        if let Some(response) = handle_line(&mut session, &line) {
            let mut output = io::stdout().lock();
            writeln!(output, "{response}")?;
            output.flush()?;
        }
    }
}

/// Reads the settings from the environment. An unset or empty variable gives the default settings, and a value that
/// is not a JSON object or does not decode gives the default settings and a warning.
fn settings_from_environment() -> Settings {
    let Some(text) = std::env::var_os(SETTINGS_VARIABLE) else { return Settings::default() };
    let text = text.to_string_lossy();
    if text.trim().is_empty() {
        return Settings::default();
    }
    let decoded = serde_json::from_str::<Value>(&text).map_err(|error| error.to_string()).and_then(|value| {
        if value.is_object() {
            Settings::decode(&value).map_err(|error| error.to_string())
        } else {
            Err("the value is not a JSON object".to_string())
        }
    });
    decoded.unwrap_or_else(|error| {
        logging::warn(format_args!("{SETTINGS_VARIABLE} is ignored because it does not decode: {error}"));
        Settings::default()
    })
}

/// Returns the response to one line of input, or nothing for a blank line, a notification or a response.
fn handle_line(session: &mut Session, line: &[u8]) -> Option<Value> {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let Ok(text) = std::str::from_utf8(line) else {
        return Some(error(Value::Null, PARSE_ERROR, "Parse error: the line is not valid UTF-8"));
    };
    if text.trim().is_empty() {
        return None;
    }
    let message = match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(message)) => message,
        Ok(_) => return Some(error(Value::Null, INVALID_REQUEST, "Invalid Request: a message is one JSON object")),
        Err(parse) => return Some(error(Value::Null, PARSE_ERROR, &format!("Parse error: {parse}"))),
    };
    let has_method = message.contains_key("method");
    if message.contains_key("id") && !has_method && (message.contains_key("result") || message.contains_key("error")) {
        return None;
    }
    if has_method && message.get("id").is_some_and(|id| !is_valid_id(id)) {
        return Some(error(Value::Null, INVALID_REQUEST, "Invalid Request: id must be a string or an integer"));
    }
    let id = message.get("id").cloned().unwrap_or(Value::Null);
    let method = message.get("method").and_then(Value::as_str);
    let Some(method) = method.filter(|_| message.get("jsonrpc").and_then(Value::as_str) == Some("2.0")) else {
        return Some(error(id, INVALID_REQUEST, "Invalid Request: jsonrpc must be \"2.0\" and method a string"));
    };
    if !message.contains_key("id") {
        return None;
    }
    let started = Instant::now();
    let response = match dispatch(session, method, message.get("params")) {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, text)) => error(id, code, &text),
    };
    logging::debug(format_args!("{method} in {:.1} ms", started.elapsed().as_secs_f64() * 1000.0));
    Some(response)
}

/// Returns true when a request ID is a string or an integer.
fn is_valid_id(id: &Value) -> bool {
    id.is_string() || id.is_i64() || id.is_u64()
}

/// Returns an error response.
fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// Returns the result of a request or its error.
fn dispatch(session: &mut Session, method: &str, params: Option<&Value>) -> Result<Value, Failure> {
    match method {
        "initialize" => Ok(initialize(params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(tools::list()),
        "tools/call" => call(session, params),
        _ => Err((METHOD_NOT_FOUND, format!("Method not found: {method}"))),
    }
}

/// Returns the result of `initialize`, which echoes an accepted protocol version and offers the latest otherwise.
fn initialize(params: Option<&Value>) -> Value {
    let requested = params.and_then(|params| params.get("protocolVersion")).and_then(Value::as_str);
    let latest = PROTOCOL_VERSIONS[PROTOCOL_VERSIONS.len() - 1];
    let version = requested.filter(|version| PROTOCOL_VERSIONS.contains(version)).unwrap_or(latest);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": "sas-language-server", "version": env!("CARGO_PKG_VERSION") },
        "instructions": INSTRUCTIONS,
    })
}

/// Returns the result of `tools/call`. Invalid params and unknown tools are protocol errors, and every other failure
/// is a result with `isError`.
fn call(session: &mut Session, params: Option<&Value>) -> Result<Value, Failure> {
    let invalid = |text: &str| (INVALID_PARAMS, format!("Invalid params: {text}"));
    let Some(Value::Object(params)) = params else { return Err(invalid("params must be an object")) };
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err(invalid("name must be a string"));
    };
    let empty = Map::new();
    let arguments = match params.get("arguments") {
        None => &empty,
        Some(Value::Object(arguments)) => arguments,
        Some(_) => return Err(invalid("arguments must be an object")),
    };
    let Some(tool) = tools::find(name) else { return Err((INVALID_PARAMS, format!("Unknown tool: {name}"))) };
    let outcome = catch_unwind(AssertUnwindSafe(|| session.call(tool, arguments))).unwrap_or_else(|payload| {
        let message = panic_message(payload.as_ref());
        logging::error(format_args!("{name} failed: {message}"));
        Err(format!("Internal error: {message}"))
    });
    Ok(match outcome {
        Ok(result) => {
            let structured = json!({ "result": result });
            let text = structured.to_string();
            json!({ "content": [{ "type": "text", "text": text }], "structuredContent": structured, "isError": false })
        }
        Err(text) => json!({ "content": [{ "type": "text", "text": text }], "isError": true }),
    })
}

/// Returns the message of a panic payload.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| text.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_string())
}
