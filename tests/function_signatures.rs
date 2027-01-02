//! Signature help, hover and completion of the functions that the server knows by name and parameters only, as the
//! section "Signatures of functions" of `docs/validation/PROCEDURE_OPTIONS.md` describes them. The expected values
//! come from that section.

use std::fs;
use std::path::PathBuf;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use lsp_types::Url;
use sas_language_server::server::Server;
use serde_json::{Value, json};

/// The number of functions of the list of the server. They have a description.
const LISTED: usize = 174;
/// The number of functions that the server knows by name and parameters only. They have no description.
const ADDED: usize = 530;

const FUNCTION: u64 = 3;
const VARIABLE: u64 = 6;
const SNIPPET: u64 = 2;

/// The signatures of the table of the specification with their parameters.
const ROWS: [(&str, &str, &[&str]); 11] = [
    (
        "ipmt",
        "IPMT(rate, period, number-of-periods, principal-amount <, future-amount <, type>>)",
        &["rate", "period", "number-of-periods", "principal-amount", "future-amount", "type"],
    ),
    ("anyupper", "ANYUPPER(string <, start>)", &["string", "start"]),
    ("roundz", "ROUNDZ(argument <, rounding-unit>)", &["argument", "rounding-unit"]),
    ("prxparen", "PRXPAREN(regular-expression-id)", &["regular-expression-id"]),
    ("whichc", "WHICHC(string, value...)", &["string", "value..."]),
    ("allcomb", "ALLCOMB(count, k, variable...)", &["count", "k", "variable..."]),
    (
        "pmt",
        "PMT(rate, number-of-periods, principal-amount <, future-amount <, type>>)",
        &["rate", "number-of-periods", "principal-amount", "future-amount", "type"],
    ),
    (
        "fopen",
        "FOPEN(fileref <, open-mode <, record-length <, record-format>>>)",
        &["fileref", "open-mode", "record-length", "record-format"],
    ),
    ("iqr", "IQR(value...)", &["value..."]),
    ("geomean", "GEOMEAN(argument...)", &["argument..."]),
    ("sysmsg", "SYSMSG()", &[]),
];
/// The rows of the table that have their name only, with what hover shows.
const NAME_ONLY: [(&str, &str); 3] = [("gitfn_pull", "GITFN_PULL"), ("setlocale", "SETLOCALE"), ("avg", "AVG")];
/// The number of the added functions that at least have parameters or `()`.
const WITH_PARAMETERS: usize = 400;
/// The markup tags of the syntax texts of the source. Closing tags and entities also fail on `/` and `&`.
const TAGS: [&str; 2] = ["<i>", "<sub>"];

/// A language server session with one open document.
struct Session {
    connection: Connection,
    thread: Option<JoinHandle<Result<(), String>>>,
    next_id: i32,
    root: PathBuf,
    uri: String,
    text: String,
    utf8: bool,
    diagnostics: Vec<Value>,
}

impl Session {
    /// A UTF-16 session whose document is `main.sas` with this text.
    fn open(name: &str, text: &str) -> Session {
        Session::start(name, &[], text, "utf-16")
    }

    /// Writes the files into a new workspace, starts a server on it and opens `main.sas`.
    fn start(name: &str, files: &[(&str, &str)], text: &str, encoding: &str) -> Session {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("function-signatures-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        for (file, content) in files {
            fs::write(root.join(file), content).unwrap();
        }
        let root_uri = Url::from_file_path(&root).unwrap();
        let uri = Url::from_file_path(root.join("main.sas")).unwrap().to_string();

        let (server, client) = Connection::memory();
        let thread = thread::spawn(move || Server::serve(&server).map_err(|error| error.to_string()));
        let mut session = Session {
            connection: client,
            thread: Some(thread),
            next_id: 0,
            root,
            uri: uri.clone(),
            text: text.to_string(),
            utf8: encoding == "utf-8",
            diagnostics: Vec::new(),
        };
        let initialize = session.request(
            "initialize",
            json!({
                "capabilities": { "general": { "positionEncodings": [encoding] }, "window": { "workDoneProgress": true } },
                "workspaceFolders": [{ "uri": root_uri, "name": "root" }],
            }),
        );
        assert_eq!(initialize["capabilities"]["positionEncoding"], encoding);
        session.notify("initialized", json!({}));
        session.wait_for_index();
        session.notify(
            "textDocument/didOpen",
            json!({ "textDocument": { "uri": uri, "languageId": "sas", "version": 1, "text": text } }),
        );
        session.diagnostics = session.published();
        session
    }

    fn receive(&self) -> Message {
        self.connection.receiver.recv_timeout(Duration::from_secs(10)).expect("the server sends a message")
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = RequestId::from(self.next_id);
        self.connection.sender.send(Message::Request(Request::new(id.clone(), method.to_string(), params))).unwrap();
        loop {
            match self.receive() {
                Message::Response(response) if response.id == id => {
                    assert!(response.error.is_none(), "{method} failed: {:?}", response.error);
                    return response.result.unwrap_or(Value::Null);
                }
                _ => {}
            }
        }
    }

    fn notify(&self, method: &str, params: Value) {
        self.connection.sender.send(Message::Notification(Notification::new(method.to_string(), params))).unwrap();
    }

    /// Answers the requests of the server until it reports the end of the workspace indexing.
    fn wait_for_index(&self) {
        loop {
            match self.receive() {
                Message::Request(request) => {
                    let response = Response::new_ok(request.id, Value::Null);
                    self.connection.sender.send(Message::Response(response)).unwrap();
                }
                Message::Notification(notification)
                    if notification.method == "$/progress" && notification.params["value"]["kind"] == "end" =>
                {
                    return;
                }
                _ => {}
            }
        }
    }

    /// The diagnostics of the next publishDiagnostics notification of the open document.
    fn published(&self) -> Vec<Value> {
        loop {
            match self.receive() {
                Message::Notification(notification)
                    if notification.method == "textDocument/publishDiagnostics"
                        && notification.params["uri"] == self.uri.as_str() =>
                {
                    return notification.params["diagnostics"].as_array().cloned().unwrap_or_default();
                }
                _ => {}
            }
        }
    }

    /// The length of a text in the units of the positions of the session.
    fn units(&self, text: &str) -> usize {
        if self.utf8 { text.len() } else { text.encode_utf16().count() }
    }

    /// The position right after the only occurrence of a text.
    fn after(&self, needle: &str) -> Value {
        let found: Vec<usize> = self.text.match_indices(needle).map(|(at, _)| at).collect();
        assert_eq!(found.len(), 1, "`{needle}` occurs {} times", found.len());
        let before = &self.text[..found[0] + needle.len()];
        let line_start = before.rfind('\n').map_or(0, |at| at + 1);
        json!({ "line": before.matches('\n').count(), "character": self.units(&before[line_start..]) })
    }

    fn at(&mut self, method: &str, position: Value) -> Value {
        let params = json!({ "textDocument": { "uri": self.uri }, "position": position });
        self.request(method, params)
    }

    /// The label, the parameters and the active parameter of the signature help at the end of a text, and `None`
    /// without a signature.
    fn signature(&mut self, needle: &str) -> Option<(String, Vec<String>, u64)> {
        let position = self.after(needle);
        let help = self.at("textDocument/signatureHelp", position);
        let active = help["activeSignature"].as_u64().unwrap_or(0) as usize;
        let signature = help["signatures"].as_array()?.get(active)?;
        let label = signature["label"].as_str().expect("a signature has a label").to_string();
        // A parameter label is a text or the UTF-16 offsets of a part of the signature label.
        let units: Vec<u16> = label.encode_utf16().collect();
        let parameters = signature["parameters"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|parameter| match &parameter["label"] {
                Value::String(text) => text.clone(),
                offsets => {
                    let at = |i: usize| offsets[i].as_u64().expect("an offset") as usize;
                    String::from_utf16(&units[at(0)..at(1)]).expect("the offsets are inside the label")
                }
            })
            .collect();
        let parameter = signature["activeParameter"].as_u64().or_else(|| help["activeParameter"].as_u64());
        Some((label, parameters, parameter.unwrap_or(0)))
    }

    /// The Markdown of the hover text at the end of a text, without white space at its ends.
    fn hover(&mut self, needle: &str) -> Option<String> {
        let position = self.after(needle);
        let hover = self.at("textDocument/hover", position);
        hover["contents"]["value"].as_str().map(|value| value.trim().to_string())
    }

    fn completion(&mut self, needle: &str) -> Vec<Value> {
        let position = self.after(needle);
        let result = self.at("textDocument/completion", position);
        let items = if result.is_array() { &result } else { &result["items"] };
        items.as_array().expect("completion gives a list").clone()
    }

    fn close(mut self) {
        self.request("shutdown", Value::Null);
        self.notify("exit", Value::Null);
        self.thread.take().unwrap().join().unwrap().unwrap();
        fs::remove_dir_all(&self.root).unwrap();
    }
}

fn code_block(signature: &str) -> Option<String> {
    Some(format!("```sas\n{signature}\n```"))
}

/// Whether a signature is the name and its parameters in parentheses, with the allowed characters only, brackets in
/// pairs and no markup.
fn well_formed(name: &str, signature: &str) -> bool {
    let Some(mut rest) = signature.strip_prefix(name) else { return false };
    if !rest.starts_with('(') || !rest.ends_with(')') || TAGS.iter().any(|tag| rest.contains(tag)) {
        return false;
    }
    let mut open = Vec::new();
    // `...` is allowed only directly after a parameter name.
    let mut in_name = false;
    while let Some(c) = rest.chars().next() {
        if in_name && rest.starts_with("...") {
            rest = &rest[3..];
            in_name = false;
            continue;
        }
        rest = &rest[c.len_utf8()..];
        in_name = c.is_ascii_alphanumeric() || c == '_' || c == '-';
        match c {
            '(' | '<' => open.push(c),
            ')' if open.pop() == Some('(') => {}
            '>' if open.pop() == Some('<') => {}
            ',' | ' ' => {}
            _ if in_name => {}
            _ => return false,
        }
    }
    open.is_empty()
}

/// The label and the active parameter of a signature of the table.
fn row(name: &str, active: u64) -> Option<(String, Vec<String>, u64)> {
    let (_, label, parameters) = ROWS.iter().find(|row| row.0 == name).expect("a row of the table");
    Some((label.to_string(), parameters.iter().map(|p| p.to_string()).collect(), active))
}

/// The only completion item of the kind of a function with a label. A variable may have the same label.
fn function<'a>(items: &'a [Value], label: &str) -> &'a Value {
    let found: Vec<&Value> = items
        .iter()
        .filter(|item| item["label"].as_str().is_some_and(|text| text.eq_ignore_ascii_case(label)))
        .filter(|item| item["kind"] == FUNCTION)
        .collect();
    assert_eq!(found.len(), 1, "one function `{label}`: {found:?}");
    assert_eq!(found[0]["label"], label, "the letter case of the label");
    found[0]
}

fn inserted(item: &Value) -> &str {
    item["textEdit"]["newText"].as_str().or_else(|| item["insertText"].as_str()).unwrap_or("")
}

fn documentation(item: &Value) -> &str {
    item["documentation"].as_str().or_else(|| item["documentation"]["value"].as_str()).unwrap_or("")
}

const CALLS: &str = "data a;
  v1 = ipmt(r, n, p, a, f, t);
  v2 = anyupper(s, 2);
  v3 = roundz(x, 0.1);
  v4 = prxparen(id);
  v5 = whichc(s, 'a', 'b', 'c');
  v6 = allcomb(j, 3, e1, e2, e3, e4);
  v7 = gitfn_pull(repository);
  v8 = pmt(r, n, p, f, t);
  v9 = fopen(f, 'i', 80, 'b');
  v10 = iqr(a1, a2, a3);
  v11 = geomean(g1, g2, g3);
  v12 = sysmsg();
  v13 = setlocale('en_US');
  v14 = avg(z);
run;
";

#[test]
fn signature_help_gives_each_signature_of_the_table_and_the_active_parameter() {
    let mut session = Session::open("table", CALLS);
    let cases: [(&str, &str, u64); 25] = [
        ("ipmt(", "ipmt", 0),
        ("ipmt(r, ", "ipmt", 1),
        ("ipmt(r, n, p, a, ", "ipmt", 4),
        ("ipmt(r, n, p, a, f, ", "ipmt", 5),
        ("anyupper(", "anyupper", 0),
        ("anyupper(s, ", "anyupper", 1),
        ("roundz(x, ", "roundz", 1),
        ("prxparen(", "prxparen", 0),
        // A repeated parameter stays active for every further argument.
        ("whichc(", "whichc", 0),
        ("whichc(s, ", "whichc", 1),
        ("whichc(s, 'a', ", "whichc", 1),
        ("whichc(s, 'a', 'b', ", "whichc", 1),
        ("allcomb(j, ", "allcomb", 1),
        ("allcomb(j, 3, ", "allcomb", 2),
        ("allcomb(j, 3, e1, ", "allcomb", 2),
        ("allcomb(j, 3, e1, e2, e3, ", "allcomb", 2),
        // `pmt(` is also a part of `ipmt(`.
        ("= pmt(", "pmt", 0),
        ("= pmt(r, n, p, ", "pmt", 3),
        ("= pmt(r, n, p, f, ", "pmt", 4),
        ("fopen(f, 'i', ", "fopen", 2),
        ("fopen(f, 'i', 80, ", "fopen", 3),
        ("iqr(", "iqr", 0),
        ("iqr(a1, a2, ", "iqr", 0),
        ("geomean(g1, g2, ", "geomean", 0),
        ("sysmsg(", "sysmsg", 0),
    ];
    for (needle, name, active) in cases {
        assert_eq!(session.signature(needle), row(name, active), "{needle}");
    }
    for (name, _, _) in ROWS {
        let position = session.after(&format!("= {name}("));
        let help = session.at("textDocument/signatureHelp", position);
        assert_eq!(documentation(&help["signatures"][0]), "", "{name} has no description");
    }
    for (name, _) in NAME_ONLY {
        assert_eq!(session.signature(&format!("{name}(")), None, "{name} has its name only");
    }
    session.close();
}

#[test]
fn signature_help_follows_the_innermost_call() {
    let text = "data a;
  y = roundz(ipmt(rate, 1, n, amount), unit);
  z = substr(s, anyupper(t, 2), 3);
run;
";
    let mut session = Session::open("nested", text);
    assert_eq!(session.signature("ipmt(rate, "), row("ipmt", 1));
    assert_eq!(session.signature("amount), "), row("roundz", 1));
    assert_eq!(session.signature("anyupper(t, "), row("anyupper", 1));
    let substr = session.signature("anyupper(t, 2), ").map(|help| (help.0, help.2));
    assert_eq!(substr, Some(("SUBSTR(string, position <, length>)".to_string(), 2)));
    session.close();
}

#[test]
fn hover_shows_the_signature_in_a_sas_code_block() {
    let mut session = Session::open("hover", CALLS);
    for (name, label, _) in ROWS {
        let needle = format!("= {}", &name[..2]);
        assert_eq!(session.hover(&needle), code_block(label), "{name}");
    }
    for (name, shown) in NAME_ONLY {
        assert_eq!(session.hover(&format!("= {}", &name[..2])), code_block(shown), "{name}");
    }
    session.close();
}

#[test]
fn letter_case_does_not_matter() {
    let text = "data a;
  v1 = IPMT(R, N, P, A);
  v2 = AnyUpper(s);
  v3 = GitFn_Pull(repository);
  X = IP
run;
";
    let mut session = Session::open("case", text);
    assert_eq!(session.signature("IPMT(R, "), row("ipmt", 1));
    assert_eq!(session.signature("AnyUpper("), row("anyupper", 0));
    assert_eq!(session.hover("v1 = IP"), code_block(ROWS[0].1));
    assert_eq!(session.hover("= Any"), code_block(ROWS[1].1));
    assert_eq!(session.hover("= Git"), code_block("GITFN_PULL"));
    let items = session.completion("X = IP");
    assert_eq!(inserted(function(&items, "ipmt")), "ipmt($0)");
    session.close();
}

#[test]
fn completion_offers_each_new_function_with_its_signature() {
    let mut session = Session::open("completion", "data a;\n  x = ip\nrun;\n");
    let items = session.completion("x = ip");
    let signatures = ROWS.iter().map(|&(name, label, _)| (name, label)).chain(NAME_ONLY);
    for (name, signature) in signatures {
        let item = function(&items, name);
        assert_eq!(inserted(item), format!("{name}($0)"));
        assert_eq!(item["insertTextFormat"], SNIPPET, "{item}");
        assert_eq!(item["detail"], signature);
        assert_eq!(documentation(item), "", "{name} has no description");
    }

    let functions: Vec<&Value> = items.iter().filter(|item| item["kind"] == FUNCTION).collect();
    let (listed, added): (Vec<&Value>, Vec<&Value>) =
        functions.into_iter().partition(|item| !documentation(item).is_empty());
    assert_eq!((listed.len(), added.len()), (LISTED, ADDED), "functions with and without a description");
    for item in added {
        let label = item["label"].as_str().unwrap();
        let (name, detail) = (label.to_ascii_uppercase(), item["detail"].as_str().unwrap_or(""));
        assert_eq!(label, label.to_ascii_lowercase());
        assert_eq!(inserted(item), format!("{label}($0)"));
        assert_eq!(item["insertTextFormat"], SNIPPET, "{item}");
        let signature = detail.starts_with(&format!("{name}(")) && detail.ends_with(')');
        assert!(detail == name || signature, "{label}: {detail}");
    }
    session.close();
}

/// The test of the check that the sweep over the new functions makes on each signature.
#[test]
fn the_check_of_a_signature_rejects_markup_and_unpaired_brackets() {
    for (name, label, _) in ROWS {
        assert!(well_formed(&name.to_ascii_uppercase(), label), "{label}");
    }
    assert!(well_formed("F", "F(variable(s) <, x-2_...>)"));
    let wrong = [
        "F",
        "G(a)",
        "F(a) b",
        "F(a <, b>",
        "F(a <, b)>",
        "F(<i>a)",
        "F(a<sub>1)",
        "F(a</i>)",
        "F(a &lt;, b&gt;)",
        "F(*a*)",
        "F(a | b)",
        "F(a.b)",
        "F(a, ...)",
    ];
    for signature in wrong {
        assert!(!well_formed("F", signature), "{signature}");
    }
}

/// Hover and signature help show for each new function what completion shows as its detail. At least
/// `WITH_PARAMETERS` of them have a signature, and each signature has the form of the specification.
#[test]
fn every_new_function_has_the_same_signature_in_hover_and_signature_help() {
    let mut listing = Session::open("all-names", "data a;\n  x = ip\nrun;\n");
    let added: Vec<(String, String)> = listing
        .completion("x = ip")
        .iter()
        .filter(|item| item["kind"] == FUNCTION && documentation(item).is_empty())
        .map(|item| (item["label"].as_str().unwrap().to_string(), item["detail"].as_str().unwrap_or("").to_string()))
        .collect();
    listing.close();
    assert_eq!(added.len(), ADDED);

    let calls: String = added.iter().enumerate().map(|(i, (name, _))| format!("  v{i} = {name}(1);\n")).collect();
    let mut session = Session::open("all-calls", &format!("data a;\n{calls}run;\n"));
    let (mut wrong, mut with_parameters) = (Vec::new(), 0);
    for (i, (name, detail)) in added.iter().enumerate() {
        let needle = format!("v{i} = {name}(");
        let help = session.signature(&needle).map(|help| help.0);
        let expected = (*detail != name.to_ascii_uppercase()).then(|| detail.clone());
        if let Some(label) = &help {
            with_parameters += 1;
            if !well_formed(&name.to_ascii_uppercase(), label) {
                wrong.push(format!("{name}: signature {label:?} is not well formed"));
            }
        }
        if help != expected {
            wrong.push(format!("{name}: signature help {help:?}, detail {detail}"));
        }
        let hover = session.hover(&format!("v{i} = {}", &name[..1]));
        if hover != code_block(detail) {
            wrong.push(format!("{name}: hover {hover:?}, detail {detail}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(with_parameters >= WITH_PARAMETERS, "only {with_parameters} new functions have a signature");
    session.close();
}

#[test]
fn functions_of_the_list_are_unchanged() {
    let text = "data a;
  x = substr(s, 2, 3);
  y = anyupper(s);
  z = su
run;
";
    let mut session = Session::open("listed", text);
    let substr = "SUBSTR(string, position <, length>)";
    let parameters = ["string", "position", "length"].map(String::from).to_vec();
    assert_eq!(session.signature("substr(s, "), Some((substr.to_string(), parameters, 1)));
    let hover = session.hover("= sub").expect("SUBSTR has a hover text");
    let block = code_block(substr).unwrap();
    assert!(hover.starts_with(&block) && hover.len() > block.len(), "the description follows the signature: {hover}");
    let items = session.completion("z = su");
    let item = function(&items, "substr");
    assert_eq!(item["detail"], substr);
    assert!(!documentation(item).is_empty(), "{item}");
    assert_eq!(function(&items, "anyupper")["detail"], ROWS[1].1);
    session.close();
}

#[test]
fn a_function_of_proc_fcmp_keeps_its_own_signature() {
    let definitions = "proc fcmp outlib=work.funcs.math;
  function RoundZ(first, second);
    return (first + second);
  endsub;
run;
";
    let text = "data a;
  x = roundz(1, 2);
  y = anyupper(s);
run;
";
    let mut session = Session::start("fcmp", &[("funcs.sas", definitions)], text, "utf-16");
    let (label, parameters, active) = session.signature("roundz(1, ").expect("the FCMP function has a signature");
    assert_eq!((parameters, active), (vec!["first".to_string(), "second".to_string()], 1), "{label}");
    assert!(!label.contains("rounding-unit"), "{label}");
    assert_eq!(session.signature("anyupper("), row("anyupper", 0));
    session.close();
}

#[test]
fn a_variable_with_the_name_of_a_function_is_offered_next_to_the_function() {
    let text = "data a;
  Roundz = 1;
  y = ro
run;
";
    let mut session = Session::open("variable", text);
    let items = session.completion("y = ro");
    let variable = items.iter().any(|item| {
        item["label"].as_str().is_some_and(|label| label.eq_ignore_ascii_case("roundz")) && item["kind"] == VARIABLE
    });
    assert!(variable, "the variable Roundz is offered");
    assert_eq!(function(&items, "roundz")["detail"], ROWS[2].1);
    session.close();
}

/// A PROC FCMP function with the name of an added function.
const FCMP: &str = "proc fcmp outlib=work.f.p;
  function RoundZ(first, second);
    return (first + second);
  endsub;
run;
";

/// The kinds of the completion items named `roundz` in any letter case, in ascending order. A function among them has
/// to show the parameters of the PROC FCMP function.
fn roundz_kinds(items: &[Value]) -> Vec<u64> {
    let named = |item: &&Value| item["label"].as_str().is_some_and(|label| label.eq_ignore_ascii_case("roundz"));
    let mut kinds = Vec::new();
    for item in items.iter().filter(named) {
        if item["kind"] == FUNCTION {
            let detail = item["detail"].as_str().unwrap_or("");
            let own = detail.contains("first") && detail.contains("second") && !detail.contains("rounding-unit");
            assert!(own, "{item}");
        }
        kinds.push(item["kind"].as_u64().expect("an item has a kind"));
    }
    kinds.sort_unstable();
    kinds
}

/// The name in a call is not a variable, so only a variable of the program is offered next to the function.
#[test]
fn the_name_in_a_call_adds_no_variable_next_to_the_function() {
    let cases: [(&str, &str, &[u64]); 2] =
        [("called", "", &[FUNCTION]), ("assigned", "  RoundZ = 1;\n", &[FUNCTION, VARIABLE])];
    for (name, assignment, expected) in cases {
        let text = format!("data a;\n{assignment}  x = roundz(1, 2);\n  y = ro\nrun;\n");
        let mut session = Session::start(&format!("call-{name}"), &[("funcs.sas", FCMP)], &text, "utf-16");
        assert_eq!(roundz_kinds(&session.completion("y = ro")), expected, "{text}");
        session.close();
    }
}

#[test]
fn the_name_after_function_in_proc_fcmp_adds_no_variable() {
    let text = "proc fcmp outlib=work.f.p;
  function RoundZ(first, second);
    y = ro
  endsub;
run;
";
    let mut session = Session::open("fcmp-body", text);
    assert_eq!(roundz_kinds(&session.completion("y = ro")), [FUNCTION]);
    session.close();
}

#[test]
fn a_call_of_an_added_function_adds_no_variable() {
    let mut session = Session::open("call-only", "data a;\n  x = roundz(1, 2);\n  y = ro\nrun;\n");
    let items = session.completion("y = ro");
    assert_eq!(function(&items, "roundz")["detail"], ROWS[2].1);
    let named = |item: &&Value| item["label"].as_str().is_some_and(|label| label.eq_ignore_ascii_case("roundz"));
    assert_eq!(items.iter().filter(named).count(), 1, "the function only");
    session.close();
}

/// A subroutine is called with CALL, so the test does not say whether completion offers it in an expression.
#[test]
fn the_name_after_subroutine_in_proc_fcmp_adds_no_variable() {
    let text = "proc fcmp outlib=work.f.p;
  subroutine RoundZ(first, second);
    y = ro
  endsub;
run;
";
    let mut session = Session::open("subroutine-body", text);
    let items = session.completion("y = ro");
    // Completion gives items here, so the absence of the variable says something.
    function(&items, "substr");
    let variable = items.iter().any(|item| {
        item["label"].as_str().is_some_and(|label| label.eq_ignore_ascii_case("roundz")) && item["kind"] == VARIABLE
    });
    assert!(!variable, "the name of the subroutine is not a variable");
    session.close();
}

/// A name in a call is not a variable, also where completion offers variables but no functions. `arr(1)` has the form
/// of a call and is an element of the array `arr`.
#[test]
fn the_names_of_calls_are_not_variables_at_the_start_of_a_statement() {
    let definitions = "proc fcmp outlib=work.f.p;
  function MyFun(a);
    return (a);
  endsub;
  subroutine mysub(a);
    outargs a;
    a = a + 1;
  endsub;
run;
";
    let text = "data a;
  array arr(3);
  val = myfun(1);
  call mysub(val);
  call symputx(\"k\", val);
  rc = h.definekey(\"k\");
  h.definedone();
  arr(1) = 2;
  my = 0;
run;
";
    let mut session = Session::start("statement", &[("funcs.sas", definitions)], text, "utf-16");
    let items = session.completion("\n  my");
    let variable = |name: &str| {
        items.iter().any(|item| {
            item["label"].as_str().is_some_and(|label| label.eq_ignore_ascii_case(name)) && item["kind"] == VARIABLE
        })
    };
    let called: Vec<&str> =
        ["myfun", "mysub", "symputx", "definekey", "definedone"].into_iter().filter(|name| variable(name)).collect();
    let missing: Vec<&str> = ["val", "rc", "arr"].into_iter().filter(|name| !variable(name)).collect();
    assert_eq!((called, missing), (vec![], vec![]), "called names that are variables, and missing variables");
    session.close();
}

/// The name of a PROC IML module is not a variable, also in a macro, after START and FINISH, and after RUN with a
/// comment before the name. RoundZ is also the name of an added function, which stays offered.
#[test]
fn the_names_of_proc_iml_modules_are_not_variables() {
    let programs = [
        "%macro m;
proc iml;
  start RoundZ(value);
    return(value);
  finish RoundZ;
  zz = 1;
quit;
%mend m;
",
        "%macro m;
proc iml;
  x = 2;
  run /* comment */ RoundZ;
  zz = 1;
quit;
%mend m;
",
    ];
    for (i, text) in programs.into_iter().enumerate() {
        let mut session = Session::open(&format!("iml-{i}"), text);
        let items = session.completion("zz = ");
        let offered = |name: &str, kind: u64| {
            items.iter().any(|item| {
                item["label"].as_str().is_some_and(|label| label.eq_ignore_ascii_case(name)) && item["kind"] == kind
            })
        };
        assert!(offered("roundz", FUNCTION), "the function is offered: {text}");
        assert!(!offered("roundz", VARIABLE), "the module is not a variable: {text}");
        assert!(offered("zz", VARIABLE) || offered("value", VARIABLE), "variables are offered: {text}");
        session.close();
    }
}

/// `é` is two bytes and one UTF-16 code unit, and `😀` is four bytes and two units. A position that is read in the
/// wrong encoding lands in another argument or outside the call.
#[test]
fn positions_after_text_outside_ascii_follow_the_encoding_of_the_session() {
    let calls = "data a;
  x = 'é😀é😀é😀' || ipmt(r,n,p,a,f,t);
  /* é😀é😀 */ y = anyupper(s,2);
run;
";
    let partial = "data a;
  x = 'é😀é😀é😀' || ip
run;
";
    for encoding in ["utf-8", "utf-16"] {
        let mut session = Session::start(&format!("calls-{encoding}"), &[], calls, encoding);
        assert_eq!(session.signature("ipmt(r,"), row("ipmt", 1), "{encoding}");
        assert_eq!(session.signature("ipmt(r,n,p,"), row("ipmt", 3), "{encoding}");
        assert_eq!(session.signature("anyupper(s,"), row("anyupper", 1), "{encoding}");
        assert_eq!(session.hover("|| ip"), code_block(ROWS[0].1), "{encoding}");
        session.close();

        let mut session = Session::start(&format!("partial-{encoding}"), &[], partial, encoding);
        let end = session.after("|| ip");
        let items = session.completion("|| ip");
        let item = function(&items, "ipmt");
        assert_eq!(inserted(item), "ipmt($0)", "{encoding}");
        let start = session.after("|| ");
        assert_eq!(item["textEdit"]["range"], json!({ "start": start, "end": end }), "{encoding}");
        session.close();
    }
}

/// No rule uses the functions. The sort without BY shows that the document is checked.
#[test]
fn a_call_of_an_unknown_function_gives_no_finding() {
    let text = "data a;
  x = zznotafunction(1);
  y = ipmt(1);
  z = gitfn_pull(1, 2, 3, 4, 5);
run;
proc sort data=a; run;
";
    let mut session = Session::open("unknown", text);
    let codes: Vec<&Value> = session.diagnostics.iter().map(|diagnostic| &diagnostic["code"]).collect();
    assert_eq!(codes, ["SAS010"], "{:?}", session.diagnostics);
    assert_eq!(session.hover("y = ip"), code_block(ROWS[0].1));
    session.close();
}
