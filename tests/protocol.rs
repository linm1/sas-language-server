//! Runs the server on an in-memory connection and checks the responses to a session of requests.

use std::fs;
use std::thread;
use std::time::Duration;

use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use lsp_types::Url;
use sas_language_server::server::Server;
use serde_json::{Value, json};

/// A client that talks to a server thread.
struct Client {
    connection: Connection,
    next_id: i32,
}

impl Client {
    fn request(&mut self, method: &str, params: Value) -> Response {
        self.next_id += 1;
        let id = RequestId::from(self.next_id);
        self.connection.sender.send(Message::Request(Request::new(id.clone(), method.to_string(), params))).unwrap();
        loop {
            match self.connection.receiver.recv_timeout(Duration::from_secs(10)).expect("the server answers") {
                Message::Response(response) if response.id == id => return response,
                _ => {}
            }
        }
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let response = self.request(method, params);
        assert!(response.error.is_none(), "{method} failed: {:?}", response.error);
        response.result.unwrap_or(Value::Null)
    }

    fn notify(&self, method: &str, params: Value) {
        self.connection.sender.send(Message::Notification(Notification::new(method.to_string(), params))).unwrap();
    }

    /// Answers the requests of the server until it reports the end of the workspace indexing.
    fn wait_for_index(&self) {
        loop {
            match self.connection.receiver.recv_timeout(Duration::from_secs(10)).expect("the server indexes") {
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

    /// Returns the diagnostics of the publishDiagnostics notification for a URI and a document version.
    fn diagnostics_of_version(&self, uri: &str, version: i64) -> Vec<Value> {
        loop {
            match self.connection.receiver.recv_timeout(Duration::from_secs(10)).expect("the server publishes") {
                Message::Notification(notification)
                    if notification.method == "textDocument/publishDiagnostics"
                        && notification.params["uri"] == uri
                        && notification.params["version"] == version =>
                {
                    return notification.params["diagnostics"].as_array().cloned().unwrap_or_default();
                }
                _ => {}
            }
        }
    }

    /// Returns the next publishDiagnostics notification for a URI.
    fn diagnostics(&self, uri: &str) -> Vec<Value> {
        loop {
            match self.connection.receiver.recv_timeout(Duration::from_secs(10)).expect("the server publishes") {
                Message::Notification(notification)
                    if notification.method == "textDocument/publishDiagnostics"
                        && notification.params["uri"] == uri =>
                {
                    return notification.params["diagnostics"].as_array().cloned().unwrap_or_default();
                }
                _ => {}
            }
        }
    }
}

#[test]
fn answers_a_session_of_requests() {
    let root = std::env::temp_dir().join(format!("sas-language-server-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("macros.sas"),
        "/* Prints the first rows. */\n%macro peek(ds, n=5);\n  proc print data=&ds(obs=&n); run;\n%mend peek;\n",
    )
    .unwrap();
    let root_uri = Url::from_file_path(&root).unwrap();
    let main_uri = Url::from_file_path(root.join("main.sas")).unwrap().to_string();

    let (server, client) = Connection::memory();
    let thread = thread::spawn(move || Server::serve(&server).map_err(|error| error.to_string()));
    let mut client = Client { connection: client, next_id: 0 };

    let initialize = client.result(
        "initialize",
        json!({ "capabilities": { "general": { "positionEncodings": ["utf-8", "utf-16"] }, "window": { "workDoneProgress": true } }, "initializationOptions": { "macroVariables": ["outside"] }, "rootUri": root_uri, "workspaceFolders": [{ "uri": root_uri, "name": "root" }] }),
    );
    assert_eq!(initialize["capabilities"]["positionEncoding"], "utf-8");
    assert_eq!(initialize["serverInfo"]["name"], "sas-language-server");
    client.notify("initialized", json!({}));
    client.wait_for_index();

    let text = "%let lib = work;\ndata &lib..out;\n  set sashelp.class;\n  bmi = weight / height**2;\nrun;\n%peek(out, n=3)\n%put &outside;\ndata bad;\n  x = (1 + 2;\nrun;\n";
    client.notify(
        "textDocument/didOpen",
        json!({ "textDocument": { "uri": main_uri, "languageId": "sas", "version": 1, "text": text } }),
    );
    let diagnostics = client.diagnostics(&main_uri);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0]["range"]["start"]["line"], 8);

    let at = |line: u32, character: u32| json!({ "textDocument": { "uri": main_uri }, "position": { "line": line, "character": character } });

    let definition = client.result("textDocument/definition", at(5, 2));
    assert!(definition[0]["uri"].as_str().unwrap().ends_with("macros.sas"));
    assert_eq!(definition[0]["range"]["start"]["line"], 1);

    let hover = client.result("textDocument/hover", at(5, 2));
    assert!(hover["contents"]["value"].as_str().unwrap().contains("Prints the first rows."));

    let completion = client.result("textDocument/completion", at(5, 1));
    let labels: Vec<&str> = completion.as_array().unwrap().iter().map(|item| item["label"].as_str().unwrap()).collect();
    assert!(labels.contains(&"%peek"));

    let signature = client.result("textDocument/signatureHelp", at(5, 12));
    assert_eq!(signature["signatures"][0]["label"], "%peek(ds, n=5)");
    assert_eq!(signature["activeParameter"], 1);

    let symbols = client.result("textDocument/documentSymbol", json!({ "textDocument": { "uri": main_uri } }));
    assert!(symbols.as_array().unwrap().iter().any(|symbol| symbol["name"] == "DATA &lib..out"));

    let workspace_symbols = client.result("workspace/symbol", json!({ "query": "peek" }));
    assert_eq!(workspace_symbols[0]["name"], "%peek");

    let references = client.result("textDocument/references", json!({ "textDocument": { "uri": main_uri }, "position": { "line": 1, "character": 7 }, "context": { "includeDeclaration": true } }));
    assert_eq!(references.as_array().unwrap().len(), 2);

    let rename = client.result(
        "textDocument/rename",
        json!({ "textDocument": { "uri": main_uri }, "position": { "line": 0, "character": 6 }, "newName": "library" }),
    );
    assert_eq!(rename["changes"][&main_uri].as_array().unwrap().len(), 2);

    let tokens = client.result("textDocument/semanticTokens/full", json!({ "textDocument": { "uri": main_uri } }));
    assert!(tokens["data"].as_array().unwrap().len() > 20);
    let delta = client.result(
        "textDocument/semanticTokens/full/delta",
        json!({ "textDocument": { "uri": main_uri }, "previousResultId": tokens["resultId"] }),
    );
    assert_eq!(delta["edits"], json!([]));

    let hints = client.result(
        "textDocument/inlayHint",
        json!({ "textDocument": { "uri": main_uri }, "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 9, "character": 0 } } }),
    );
    assert_eq!(hints[0]["label"], "ds:");

    let items = client.result("textDocument/prepareCallHierarchy", at(5, 2));
    assert_eq!(items[0]["name"], "%peek");
    let callers = client.result("callHierarchy/incomingCalls", json!({ "item": items[0] }));
    assert_eq!(callers[0]["from"]["name"], "main.sas");

    let typed = client.result(
        "textDocument/onTypeFormatting",
        json!({ "textDocument": { "uri": main_uri }, "position": { "line": 3, "character": 26 }, "ch": ";", "options": { "tabSize": 2, "insertSpaces": true } }),
    );
    assert!(typed.as_array().unwrap().is_empty(), "{typed}");

    let folds = client.result("textDocument/foldingRange", json!({ "textDocument": { "uri": main_uri } }));
    assert!(!folds.as_array().unwrap().is_empty());

    let actions = client.result("textDocument/codeAction", json!({ "textDocument": { "uri": main_uri }, "range": diagnostics[0]["range"], "context": { "diagnostics": diagnostics } }));
    assert_eq!(actions[0]["title"], "Insert `)`");

    client.notify("textDocument/didChange", json!({
        "textDocument": { "uri": main_uri, "version": 2 },
        "contentChanges": [{ "range": { "start": { "line": 8, "character": 12 }, "end": { "line": 8, "character": 12 } }, "text": ")" }],
    }));
    assert!(client.diagnostics(&main_uri).is_empty());

    for (version, text) in [(3, "("), (4, "("), (5, "x")] {
        client.notify("textDocument/didChange", json!({
            "textDocument": { "uri": main_uri, "version": version },
            "contentChanges": [{ "range": { "start": { "line": 10, "character": 0 }, "end": { "line": 10, "character": 0 } }, "text": text }],
        }));
    }
    assert!(!client.diagnostics_of_version(&main_uri, 5).is_empty());
    client.notify("textDocument/didChange", json!({
        "textDocument": { "uri": main_uri, "version": 6 },
        "contentChanges": [{ "range": { "start": { "line": 10, "character": 0 }, "end": { "line": 10, "character": 3 } }, "text": "" }],
    }));
    assert!(client.diagnostics_of_version(&main_uri, 6).is_empty());

    let formatting = client.result(
        "textDocument/formatting",
        json!({ "textDocument": { "uri": main_uri }, "options": { "tabSize": 2, "insertSpaces": true } }),
    );
    assert!(formatting.as_array().unwrap().is_empty(), "{formatting}");

    let unknown = client.request("textDocument/unknown", json!({}));
    assert!(unknown.error.is_some());

    client.result("shutdown", Value::Null);
    client.notify("exit", Value::Null);
    thread.join().unwrap().unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn resolves_autocall_macros_and_follows_settings() {
    let base = std::env::temp_dir().join(format!("sas-language-server-autocall-{}", std::process::id()));
    let root = base.join("project");
    let autocall = base.join("autocall");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(autocall.join("nested")).unwrap();
    fs::write(autocall.join("report.sas"), "%macro report(ds);\n  proc print data=&ds; run;\n%mend report;\n").unwrap();
    fs::write(autocall.join("nested").join("hidden.sas"), "%macro hidden; %mend hidden;\n").unwrap();
    let root_uri = Url::from_file_path(&root).unwrap();
    let main_uri = Url::from_file_path(root.join("main.sas")).unwrap().to_string();

    let (server, client) = Connection::memory();
    let thread = thread::spawn(move || Server::serve(&server).map_err(|error| error.to_string()));
    let mut client = Client { connection: client, next_id: 0 };
    client.result(
        "initialize",
        json!({
            "capabilities": { "window": { "workDoneProgress": true } },
            "initializationOptions": { "sasLanguageServer": { "autocall": [autocall.to_string_lossy()] } },
            "workspaceFolders": [{ "uri": root_uri, "name": "project" }],
        }),
    );
    client.notify("initialized", json!({}));
    client.wait_for_index();

    let text = "%report(sashelp.class)\n%hidden\n%put &undefined;\n";
    client.notify(
        "textDocument/didOpen",
        json!({ "textDocument": { "uri": main_uri, "languageId": "sas", "version": 1, "text": text } }),
    );
    let diagnostics = client.diagnostics(&main_uri);
    let codes: Vec<&str> = diagnostics.iter().map(|diagnostic| diagnostic["code"].as_str().unwrap()).collect();
    assert_eq!(codes, ["SAS026", "SAS006"], "{diagnostics:?}");
    assert!(diagnostics.iter().all(|diagnostic| diagnostic["severity"] == 2), "{diagnostics:?}");
    let at = |line: u32| json!({ "textDocument": { "uri": main_uri }, "position": { "line": line, "character": 2 } });
    let definition = client.result("textDocument/definition", at(0));
    assert!(definition[0]["uri"].as_str().unwrap().ends_with("autocall/report.sas"));
    assert_eq!(client.result("textDocument/definition", at(1)), Value::Null);

    client.notify(
        "workspace/didChangeConfiguration",
        json!({ "settings": { "sasLanguageServer": { "autocall": [], "diagnostics": { "undefinedMacroVariables": false } } } }),
    );
    let diagnostics = client.diagnostics(&main_uri);
    assert!(diagnostics.iter().all(|diagnostic| diagnostic["code"] == "SAS026"), "{diagnostics:?}");
    assert_eq!(diagnostics.len(), 2);
    assert_eq!(client.result("textDocument/definition", at(0)), Value::Null);

    client.result("shutdown", Value::Null);
    client.notify("exit", Value::Null);
    thread.join().unwrap().unwrap();
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn indexes_when_the_client_never_creates_the_progress_token() {
    let root = std::env::temp_dir().join(format!("sas-language-server-silent-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("macros.sas"), "%macro peek; %mend peek;\n").unwrap();
    let root_uri = Url::from_file_path(&root).unwrap();
    let main_uri = Url::from_file_path(root.join("main.sas")).unwrap().to_string();

    let (server, client) = Connection::memory();
    let thread = thread::spawn(move || Server::serve(&server).map_err(|error| error.to_string()));
    let mut client = Client { connection: client, next_id: 0 };
    client.result(
        "initialize",
        json!({ "capabilities": { "window": { "workDoneProgress": true } }, "workspaceFolders": [{ "uri": root_uri, "name": "root" }] }),
    );
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({ "textDocument": { "uri": main_uri, "languageId": "sas", "version": 1, "text": "%peek\n" } }),
    );
    let at = json!({ "textDocument": { "uri": main_uri }, "position": { "line": 0, "character": 2 } });
    let started = std::time::Instant::now();
    while client.result("textDocument/definition", at.clone()) == Value::Null {
        assert!(started.elapsed() < Duration::from_secs(10), "the workspace was not indexed");
        thread::sleep(Duration::from_millis(20));
    }

    client.result("shutdown", Value::Null);
    client.notify("exit", Value::Null);
    thread.join().unwrap().unwrap();
    fs::remove_dir_all(root).unwrap();
}
