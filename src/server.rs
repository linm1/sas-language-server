//! The LSP message loop: capabilities, document synchronisation, workspace indexing and the dispatch of requests.

use std::collections::{HashMap, VecDeque};
use std::error::Error;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, select};
use lsp_server::{Connection, ErrorCode, Message, Notification, Request, RequestId, Response, ResponseError};
use lsp_types::notification::{
    Cancel, DidChangeConfiguration, DidChangeTextDocument, DidChangeWatchedFiles, DidChangeWorkspaceFolders,
    DidCloseTextDocument, DidOpenTextDocument, Notification as _, Progress, PublishDiagnostics, ShowMessage,
};
use lsp_types::request::{
    CallHierarchyIncomingCalls, CallHierarchyOutgoingCalls, CallHierarchyPrepare, CodeActionRequest, Completion,
    DocumentHighlightRequest, DocumentLinkRequest, DocumentSymbolRequest, FoldingRangeRequest, Formatting,
    GotoDefinition, HoverRequest, InlayHintRequest, OnTypeFormatting, PrepareRenameRequest, RangeFormatting,
    References, RegisterCapability, Rename, Request as _, SelectionRangeRequest, SemanticTokensFullDeltaRequest,
    SemanticTokensFullRequest, SemanticTokensRangeRequest, SignatureHelpRequest, WorkDoneProgressCreate,
    WorkspaceSymbolRequest,
};
use lsp_types::{
    CallHierarchyServerCapability, CodeActionProviderCapability, CompletionOptions,
    DidChangeWatchedFilesRegistrationOptions, DocumentLinkOptions, DocumentOnTypeFormattingOptions, FileChangeType,
    FileSystemWatcher, FoldingRangeProviderCapability, GlobPattern, GotoDefinitionResponse, HoverProviderCapability,
    InitializeParams, MessageType, NumberOrString, OneOf, PositionEncodingKind, ProgressParams, ProgressParamsValue,
    PublishDiagnosticsParams, Range, Registration, RegistrationParams, RenameOptions, SelectionRangeProviderCapability,
    SemanticToken, SemanticTokens, SemanticTokensDelta, SemanticTokensEdit, SemanticTokensFullDeltaResult,
    SemanticTokensFullOptions, SemanticTokensOptions, SemanticTokensRangeResult, SemanticTokensResult,
    SemanticTokensServerCapabilities, ServerCapabilities, ServerInfo, ShowMessageParams, SignatureHelpOptions,
    TextDocumentSyncCapability, TextDocumentSyncKind, Url, WorkDoneProgress, WorkDoneProgressBegin,
    WorkDoneProgressCreateParams, WorkDoneProgressEnd, WorkDoneProgressOptions, WorkDoneProgressReport,
    WorkspaceFoldersServerCapabilities, WorkspaceServerCapabilities,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::analysis::FileSymbols;
use crate::document::Document;
use crate::language::Dialect;
use crate::roots::Roots;
use crate::settings::Settings;
use crate::text::Encoding;
use crate::workspace::{Workspace, is_skipped, is_source_file, read_symbols, source_files};
use crate::{
    completion, diagnostics, formatting, hierarchy, hover, inlay, links, logging, navigation, semantic, signature,
    structure,
};

type Failure = Box<dyn Error + Send + Sync>;

/// The token of the progress of the workspace indexing, which is also the ID of the request that creates it.
const INDEX_PROGRESS: &str = "sas-language-server/index";

/// The number of files that an indexing thread parses before it sends their symbols.
const INDEX_BATCH: usize = 50;

/// The result of an indexing thread.
enum Indexed {
    /// The symbols of a group of files.
    Files(Vec<(Url, FileSymbols)>),
    /// The thread has finished after reading a number of files.
    Done { files: usize, elapsed: Duration },
}

/// The directories that an indexing thread reads, each with a flag that says whether its subdirectories are read.
type IndexJob = Vec<(PathBuf, bool)>;

/// The state of the server between messages.
pub struct Server {
    workspace: Workspace,
    roots: Vec<PathBuf>,
    /// The autocall directories of the settings as absolute paths.
    autocall: Vec<PathBuf>,
    dynamic_watchers: bool,
    /// True when no request may look at a file outside the roots, as in the MCP mode.
    confined: bool,
    /// True when the client shows work done progress that the server starts.
    progress: bool,
    /// Tells the first indexing thread whether the client created the progress token.
    progress_ready: Option<Sender<bool>>,
    indexed_sender: Sender<Indexed>,
    indexed_receiver: Receiver<Indexed>,
    /// The messages that were read from the connection and are not handled yet.
    queue: VecDeque<Message>,
    /// The last semantic tokens sent for each document, with their result ID.
    semantic: HashMap<Url, (String, Vec<SemanticToken>)>,
    next_result: u64,
}

impl Server {
    /// Returns the position encoding to use, UTF-8 when the client offers it and UTF-16 otherwise.
    pub fn negotiate_encoding(params: &InitializeParams) -> Encoding {
        let offered = params.capabilities.general.as_ref().and_then(|general| general.position_encodings.as_ref());
        if offered.is_some_and(|encodings| encodings.contains(&PositionEncodingKind::UTF8)) {
            Encoding::Utf8
        } else {
            Encoding::Utf16
        }
    }

    /// Returns the capabilities that the server announces.
    pub fn capabilities(encoding: Encoding) -> ServerCapabilities {
        ServerCapabilities {
            position_encoding: Some(match encoding {
                Encoding::Utf8 => PositionEncodingKind::UTF8,
                Encoding::Utf16 => PositionEncodingKind::UTF16,
            }),
            text_document_sync: Some(TextDocumentSyncCapability::Kind(TextDocumentSyncKind::INCREMENTAL)),
            hover_provider: Some(HoverProviderCapability::Simple(true)),
            completion_provider: Some(CompletionOptions {
                trigger_characters: Some(vec!["%".to_string(), "&".to_string(), ".".to_string()]),
                ..CompletionOptions::default()
            }),
            signature_help_provider: Some(SignatureHelpOptions {
                trigger_characters: Some(vec!["(".to_string(), ",".to_string()]),
                retrigger_characters: None,
                work_done_progress_options: WorkDoneProgressOptions::default(),
            }),
            definition_provider: Some(OneOf::Left(true)),
            references_provider: Some(OneOf::Left(true)),
            document_highlight_provider: Some(OneOf::Left(true)),
            document_symbol_provider: Some(OneOf::Left(true)),
            document_link_provider: Some(DocumentLinkOptions {
                resolve_provider: Some(false),
                work_done_progress_options: WorkDoneProgressOptions::default(),
            }),
            workspace_symbol_provider: Some(OneOf::Left(true)),
            code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
            document_formatting_provider: Some(OneOf::Left(true)),
            document_range_formatting_provider: Some(OneOf::Left(true)),
            document_on_type_formatting_provider: Some(DocumentOnTypeFormattingOptions {
                first_trigger_character: ";".to_string(),
                more_trigger_character: None,
            }),
            rename_provider: Some(OneOf::Right(RenameOptions {
                prepare_provider: Some(true),
                work_done_progress_options: WorkDoneProgressOptions::default(),
            })),
            folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
            selection_range_provider: Some(SelectionRangeProviderCapability::Simple(true)),
            call_hierarchy_provider: Some(CallHierarchyServerCapability::Simple(true)),
            inlay_hint_provider: Some(OneOf::Left(true)),
            semantic_tokens_provider: Some(SemanticTokensServerCapabilities::SemanticTokensOptions(
                SemanticTokensOptions {
                    legend: semantic::legend(),
                    full: Some(SemanticTokensFullOptions::Delta { delta: Some(true) }),
                    range: Some(true),
                    work_done_progress_options: WorkDoneProgressOptions::default(),
                },
            )),
            workspace: Some(WorkspaceServerCapabilities {
                workspace_folders: Some(WorkspaceFoldersServerCapabilities {
                    supported: Some(true),
                    change_notifications: Some(OneOf::Left(true)),
                }),
                file_operations: None,
            }),
            ..ServerCapabilities::default()
        }
    }

    /// Creates the server from the parameters of the initialize request.
    pub fn new(params: &InitializeParams, encoding: Encoding) -> Server {
        let mut roots = Vec::new();
        if let Some(folders) = &params.workspace_folders {
            roots.extend(folders.iter().filter_map(|folder| folder.uri.to_file_path().ok()));
        }
        #[allow(deprecated)]
        if roots.is_empty()
            && let Some(root) = params.root_uri.as_ref().and_then(|uri| uri.to_file_path().ok())
        {
            roots.push(root);
        }
        let dynamic_watchers = params
            .capabilities
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.did_change_watched_files.as_ref())
            .and_then(|watched| watched.dynamic_registration)
            .unwrap_or(false);
        let progress =
            params.capabilities.window.as_ref().and_then(|window| window.work_done_progress).unwrap_or(false);
        let mut workspace = Workspace::new(encoding);
        workspace.settings = Settings::from_value(params.initialization_options.as_ref());
        workspace.roots = Roots::new(&roots);
        let autocall = workspace.settings.autocall_directories(&roots);
        let (indexed_sender, indexed_receiver) = crossbeam_channel::unbounded();
        Server {
            workspace,
            roots,
            autocall,
            dynamic_watchers,
            confined: false,
            progress,
            progress_ready: None,
            indexed_sender,
            indexed_receiver,
            queue: VecDeque::new(),
            semantic: HashMap::new(),
            next_result: 0,
        }
    }

    /// Creates a server for the MCP mode from its workspace roots and settings. The server starts no thread and
    /// reads no file. The MCP mode reads the files of the roots and of the autocall directories into the workspace.
    /// The roots are the ones the session checked at its start, so that a root retargeted later is not trusted.
    pub fn for_agent(roots: &Roots, settings: Settings, encoding: Encoding) -> Server {
        let mut server = Server::new(&InitializeParams::default(), encoding);
        server.autocall = settings.autocall_directories(roots.directories());
        server.workspace.roots = roots.clone();
        server.roots = roots.directories().to_vec();
        server.confined = true;
        server.workspace.settings = settings;
        server
    }

    /// Returns the workspace folders.
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Returns the autocall directories of the settings as absolute paths.
    pub fn autocall_directories(&self) -> &[PathBuf] {
        &self.autocall
    }

    /// Returns the open documents and the indexed files.
    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// Returns the open documents and the indexed files for a change.
    pub fn workspace_mut(&mut self) -> &mut Workspace {
        &mut self.workspace
    }

    /// Removes an open document and the last semantic tokens of its URI.
    pub fn close_document(&mut self, uri: &Url) {
        self.workspace.open.remove(uri);
        self.semantic.remove(uri);
    }

    /// Runs the initialize handshake on a connection and then the message loop until the client sends exit.
    pub fn serve(connection: &Connection) -> Result<(), Failure> {
        let (id, value) = connection.initialize_start()?;
        let params: InitializeParams = serde_json::from_value(value)?;
        let encoding = Server::negotiate_encoding(&params);
        let result = serde_json::json!({
            "capabilities": Server::capabilities(encoding),
            "serverInfo": ServerInfo { name: "sas-language-server".to_string(), version: Some(env!("CARGO_PKG_VERSION").to_string()) },
        });
        connection.initialize_finish(id, result)?;
        let mut server = Server::new(&params, encoding);
        logging::info(format_args!(
            "started with {:?} positions, workspace folders {:?} and autocall directories {:?}",
            encoding, server.roots, server.autocall
        ));
        server.start(connection)?;
        server.run(connection)
    }

    /// Starts indexing the workspace folders and the autocall directories and registers the file watcher.
    fn start(&mut self, connection: &Connection) -> Result<(), Failure> {
        let mut job: IndexJob = self.roots.iter().map(|root| (root.clone(), true)).collect();
        job.extend(self.autocall.iter().map(|directory| (directory.clone(), false)));
        if self.progress {
            let params = WorkDoneProgressCreateParams { token: NumberOrString::String(INDEX_PROGRESS.to_string()) };
            let request = Request::new(
                RequestId::from(INDEX_PROGRESS.to_string()),
                WorkDoneProgressCreate::METHOD.to_string(),
                params,
            );
            connection.sender.send(Message::Request(request))?;
            let (ready_sender, ready_receiver) = crossbeam_channel::bounded(1);
            self.progress_ready = Some(ready_sender);
            self.spawn_indexer(connection, job, Some(ready_receiver));
        } else {
            self.spawn_indexer(connection, job, None);
        }
        if self.dynamic_watchers {
            let options = DidChangeWatchedFilesRegistrationOptions {
                watchers: vec![FileSystemWatcher {
                    glob_pattern: GlobPattern::String("**/*.{sas,ds2,casl,SAS,DS2,CASL}".to_string()),
                    kind: None,
                }],
            };
            let params = RegistrationParams {
                registrations: vec![Registration {
                    id: "sas-files".to_string(),
                    method: DidChangeWatchedFiles::METHOD.to_string(),
                    register_options: Some(serde_json::to_value(options)?),
                }],
            };
            let request = Request::new(
                RequestId::from("register-sas-files".to_string()),
                RegisterCapability::METHOD.to_string(),
                params,
            );
            connection.sender.send(Message::Request(request))?;
        }
        Ok(())
    }

    /// Starts a thread that parses the source files of directories and sends their symbols to the message loop.
    ///
    /// The thread reports its progress when `ready` receives true, which happens when the client has created the
    /// progress token. The thread does not wait for the token before it parses, so a client that never answers the
    /// request that creates the token gets its files indexed without progress.
    fn spawn_indexer(&self, connection: &Connection, job: IndexJob, ready: Option<Receiver<bool>>) {
        let results = self.indexed_sender.clone();
        let mut progress = ProgressReporter { sender: connection.sender.clone(), ready, enabled: None, begun: false };
        let encoding = self.workspace.encoding;
        thread::spawn(move || {
            let started = Instant::now();
            let paths: Vec<PathBuf> =
                job.iter().flat_map(|(directory, recursive)| source_files(directory, *recursive)).collect();
            let total = paths.len();
            for (index, batch) in paths.chunks(INDEX_BATCH).enumerate() {
                let symbols: Vec<(Url, FileSymbols)> = batch
                    .iter()
                    .filter_map(|path| {
                        catch_unwind(AssertUnwindSafe(|| read_symbols(path, encoding))).unwrap_or_else(|_| {
                            logging::error(format_args!("parsing {} failed", path.display()));
                            None
                        })
                    })
                    .collect();
                if results.send(Indexed::Files(symbols)).is_err() {
                    return;
                }
                let done = ((index + 1) * INDEX_BATCH).min(total);
                progress.report(format!("{done}/{total} files"), (done * 100 / total.max(1)) as u32, false);
            }
            let _ = results.send(Indexed::Done { files: total, elapsed: started.elapsed() });
            progress.end(format!("{total} files"));
        });
    }

    /// Returns the next message, applying the results of indexing threads while it waits. It returns nothing when the
    /// connection is closed.
    fn next_message(&mut self, connection: &Connection) -> Result<Option<Message>, Failure> {
        loop {
            if let Some(message) = self.queue.pop_front() {
                return Ok(Some(message));
            }
            select! {
                recv(connection.receiver) -> message => return Ok(message.ok()),
                recv(self.indexed_receiver) -> indexed => {
                    if let Ok(indexed) = indexed {
                        self.apply_index(connection, indexed)?;
                    }
                }
            }
        }
    }

    /// Adds the symbols of an indexing thread to the workspace and publishes the diagnostics again when it finishes.
    fn apply_index(&mut self, connection: &Connection, indexed: Indexed) -> Result<(), Failure> {
        match indexed {
            Indexed::Files(files) => {
                let current: Vec<(Url, FileSymbols)> = files
                    .into_iter()
                    .filter(|(uri, _)| uri.to_file_path().is_ok_and(|path| self.is_indexed_path(&path)))
                    .collect();
                self.workspace.indexed.extend(current);
            }
            Indexed::Done { files, elapsed } => {
                logging::info(format_args!("indexed {files} files in {:.2} s", elapsed.as_secs_f64()));
                self.publish_all(connection)?;
            }
        }
        Ok(())
    }

    /// Moves the messages that are waiting on the connection to the queue.
    fn drain(&mut self, connection: &Connection) {
        while let Ok(message) = connection.receiver.try_recv() {
            self.queue.push_back(message);
        }
    }

    /// Removes a waiting cancel notification for a request ID and returns true when there was one.
    fn take_cancel(&mut self, id: &RequestId) -> bool {
        let position = self.queue.iter().position(|message| match message {
            Message::Notification(notification) if notification.method == Cancel::METHOD => {
                serde_json::from_value::<lsp_types::CancelParams>(notification.params.clone())
                    .is_ok_and(|params| request_id(params.id) == *id)
            }
            _ => false,
        });
        position.and_then(|position| self.queue.remove(position)).is_some()
    }

    /// Handles messages until the client sends shutdown and exit.
    ///
    /// The didChange notifications that are already waiting are applied together and followed by one parse of each
    /// changed document. A request whose cancel notification is already waiting is answered with an error without
    /// being handled.
    fn run(&mut self, connection: &Connection) -> Result<(), Failure> {
        while let Some(message) = self.next_message(connection)? {
            match message {
                Message::Notification(notification) if notification.method == DidChangeTextDocument::METHOD => {
                    let mut changed = Vec::new();
                    self.edit(notification, &mut changed)?;
                    self.drain(connection);
                    while let Some(Message::Notification(next)) = self.queue.front()
                        && next.method == DidChangeTextDocument::METHOD
                    {
                        if let Some(Message::Notification(next)) = self.queue.pop_front() {
                            self.edit(next, &mut changed)?;
                        }
                    }
                    for uri in changed {
                        self.reparse(connection, &uri)?;
                    }
                    self.publish_all(connection)?;
                }
                Message::Request(request) => {
                    if connection.handle_shutdown(&request)? {
                        return Ok(());
                    }
                    self.drain(connection);
                    let response = if self.take_cancel(&request.id) {
                        logging::debug(format_args!("{} {} cancelled", request.method, request.id));
                        Response::new_err(
                            request.id,
                            ErrorCode::RequestCanceled as i32,
                            "The request was cancelled".to_string(),
                        )
                    } else {
                        self.answer(request)
                    };
                    connection.sender.send(Message::Response(response))?;
                }
                Message::Notification(notification) => {
                    let method = notification.method.clone();
                    let started = Instant::now();
                    match catch_unwind(AssertUnwindSafe(|| self.handle_notification(connection, notification))) {
                        Ok(result) => result?,
                        Err(payload) => logging::error(format_args!("{method} failed: {}", panic_message(&payload))),
                    }
                    logging::debug(format_args!("{method} in {:.1} ms", started.elapsed().as_secs_f64() * 1000.0));
                }
                Message::Response(response) => {
                    if response.id == RequestId::from(INDEX_PROGRESS.to_string())
                        && let Some(ready) = self.progress_ready.take()
                    {
                        let _ = ready.send(response.error.is_none());
                    }
                }
            }
        }
        Ok(())
    }

    /// Returns the response to a request, or an internal error response when the handler panics.
    fn answer(&mut self, request: Request) -> Response {
        let id = request.id.clone();
        let method = request.method.clone();
        let started = Instant::now();
        let response = match catch_unwind(AssertUnwindSafe(|| self.handle_request(request))) {
            Ok(response) => response,
            Err(payload) => {
                let message = panic_message(&payload);
                logging::error(format_args!("{method} failed: {message}"));
                Response::new_err(id, ErrorCode::InternalError as i32, format!("{method} failed: {message}"))
            }
        };
        logging::debug(format_args!("{method} in {:.1} ms", started.elapsed().as_secs_f64() * 1000.0));
        response
    }

    /// Parses a document again after its edits. A document whose parse panics is closed and the client is asked to
    /// open it again.
    fn reparse(&mut self, connection: &Connection, uri: &Url) -> Result<(), Failure> {
        let Some(document) = self.workspace.open.get_mut(uri) else { return Ok(()) };
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| document.reparse())) {
            logging::error(format_args!("parsing {uri} failed: {}", panic_message(&payload)));
            self.workspace.open.remove(uri);
            let params = ShowMessageParams {
                typ: MessageType::ERROR,
                message: format!("The SAS language server failed on {uri}. Close and open the file to continue."),
            };
            connection
                .sender
                .send(Message::Notification(Notification::new(ShowMessage::METHOD.to_string(), params)))?;
        }
        Ok(())
    }

    /// Applies a didChange notification to its document without parsing and records the document as changed.
    fn edit(&mut self, notification: Notification, changed: &mut Vec<Url>) -> Result<(), Failure> {
        let params: lsp_types::DidChangeTextDocumentParams = serde_json::from_value(notification.params)?;
        let uri = params.text_document.uri;
        if let Some(document) = self.workspace.open.get_mut(&uri) {
            document.edit(params.text_document.version, params.content_changes);
            if !changed.contains(&uri) {
                changed.push(uri);
            }
        }
        Ok(())
    }

    /// Returns the response to a request.
    pub fn handle_request(&mut self, request: Request) -> Response {
        let id = request.id.clone();
        let method = request.method.clone();
        let workspace = &self.workspace;
        let result: Result<serde_json::Value, ResponseError> = match method.as_str() {
            HoverRequest::METHOD => with_document(workspace, request, |document, params: lsp_types::HoverParams| {
                hover::hover(workspace, document, params.text_document_position_params.position)
            }),
            Completion::METHOD => with_document(workspace, request, |document, params: lsp_types::CompletionParams| {
                completion::complete(workspace, document, params.text_document_position.position)
            }),
            SignatureHelpRequest::METHOD => {
                with_document(workspace, request, |document, params: lsp_types::SignatureHelpParams| {
                    signature::signature_help(workspace, document, params.text_document_position_params.position)
                })
            }
            GotoDefinition::METHOD => {
                with_document(workspace, request, |document, params: lsp_types::GotoDefinitionParams| {
                    let locations =
                        navigation::definition(workspace, document, params.text_document_position_params.position);
                    (!locations.is_empty()).then_some(GotoDefinitionResponse::Array(locations))
                })
            }
            References::METHOD => with_document(workspace, request, |document, params: lsp_types::ReferenceParams| {
                navigation::references(
                    workspace,
                    document,
                    params.text_document_position.position,
                    params.context.include_declaration,
                )
            }),
            DocumentHighlightRequest::METHOD => {
                with_document(workspace, request, |document, params: lsp_types::DocumentHighlightParams| {
                    navigation::highlights(document, params.text_document_position_params.position)
                })
            }
            DocumentSymbolRequest::METHOD => {
                with_document(workspace, request, |document, _: lsp_types::DocumentSymbolParams| {
                    lsp_types::DocumentSymbolResponse::Nested(structure::document_symbols(document))
                })
            }
            WorkspaceSymbolRequest::METHOD => parse_params(request).map(|params: lsp_types::WorkspaceSymbolParams| {
                to_value(navigation::workspace_symbols(workspace, &params.query))
            }),
            DocumentLinkRequest::METHOD => {
                with_document(workspace, request, |document, _: lsp_types::DocumentLinkParams| {
                    links::document_links(document, self.confined.then_some(&self.workspace.roots))
                })
            }
            FoldingRangeRequest::METHOD => {
                with_document(workspace, request, |document, _: lsp_types::FoldingRangeParams| {
                    structure::folding_ranges(document)
                })
            }
            SelectionRangeRequest::METHOD => {
                with_document(workspace, request, |document, params: lsp_types::SelectionRangeParams| {
                    structure::selection_ranges(document, &params.positions)
                })
            }
            SemanticTokensFullRequest::METHOD => {
                let semantic_results = &mut self.semantic;
                let next_result = &mut self.next_result;
                with_document(workspace, request, |document, _: lsp_types::SemanticTokensParams| {
                    let data = semantic::tokens(document, None);
                    *next_result += 1;
                    let result_id = next_result.to_string();
                    semantic_results.insert(document.uri.clone(), (result_id.clone(), data.clone()));
                    SemanticTokensResult::Tokens(SemanticTokens { result_id: Some(result_id), data })
                })
            }
            SemanticTokensFullDeltaRequest::METHOD => {
                let semantic_results = &mut self.semantic;
                let next_result = &mut self.next_result;
                with_document(workspace, request, |document, params: lsp_types::SemanticTokensDeltaParams| {
                    let data = semantic::tokens(document, None);
                    *next_result += 1;
                    let result_id = next_result.to_string();
                    let previous = semantic_results.insert(document.uri.clone(), (result_id.clone(), data.clone()));
                    match previous {
                        Some((previous_id, previous)) if previous_id == params.previous_result_id => {
                            SemanticTokensFullDeltaResult::TokensDelta(SemanticTokensDelta {
                                result_id: Some(result_id),
                                edits: token_edits(&previous, &data),
                            })
                        }
                        _ => SemanticTokensFullDeltaResult::Tokens(SemanticTokens { result_id: Some(result_id), data }),
                    }
                })
            }
            SemanticTokensRangeRequest::METHOD => {
                with_document(workspace, request, |document, params: lsp_types::SemanticTokensRangeParams| {
                    SemanticTokensRangeResult::Tokens(SemanticTokens {
                        result_id: None,
                        data: semantic::tokens(document, Some(params.range)),
                    })
                })
            }
            Formatting::METHOD => {
                with_document(workspace, request, |document, params: lsp_types::DocumentFormattingParams| {
                    formatting::format(document, &params.options, None)
                })
            }
            RangeFormatting::METHOD => {
                with_document(workspace, request, |document, params: lsp_types::DocumentRangeFormattingParams| {
                    formatting::format(document, &params.options, Some(params.range))
                })
            }
            OnTypeFormatting::METHOD => {
                with_document(workspace, request, |document, params: lsp_types::DocumentOnTypeFormattingParams| {
                    let line = params.text_document_position.position.line;
                    let range = Range::new(lsp_types::Position::new(line, 0), lsp_types::Position::new(line, 0));
                    formatting::format(document, &params.options, Some(range))
                })
            }
            CodeActionRequest::METHOD => {
                with_document(workspace, request, |document, params: lsp_types::CodeActionParams| {
                    diagnostics::code_actions(document, params.range, &params.context.diagnostics)
                })
            }
            PrepareRenameRequest::METHOD => {
                try_with_document(workspace, request, |document, params: lsp_types::TextDocumentPositionParams| {
                    navigation::prepare_rename(workspace, document, params.position).map(Some)
                })
            }
            Rename::METHOD => try_with_document(workspace, request, |document, params: lsp_types::RenameParams| {
                navigation::rename(workspace, document, params.text_document_position.position, &params.new_name)
                    .map(Some)
            }),
            InlayHintRequest::METHOD => {
                with_document(workspace, request, |document, params: lsp_types::InlayHintParams| {
                    inlay::inlay_hints(workspace, document, params.range)
                })
            }
            CallHierarchyPrepare::METHOD => {
                with_document(workspace, request, |document, params: lsp_types::CallHierarchyPrepareParams| {
                    hierarchy::prepare(workspace, document, params.text_document_position_params.position)
                })
            }
            CallHierarchyIncomingCalls::METHOD => {
                parse_params(request).map(|params: lsp_types::CallHierarchyIncomingCallsParams| {
                    to_value(hierarchy::incoming(workspace, &params.item))
                })
            }
            CallHierarchyOutgoingCalls::METHOD => {
                parse_params(request).map(|params: lsp_types::CallHierarchyOutgoingCallsParams| {
                    to_value(hierarchy::outgoing(workspace, &params.item))
                })
            }
            _ => Err(ResponseError {
                code: ErrorCode::MethodNotFound as i32,
                message: format!("Unknown method {method}"),
                data: None,
            }),
        };
        match result {
            Ok(value) => Response { id, result: Some(value), error: None },
            Err(error) => Response { id, result: None, error: Some(error) },
        }
    }

    /// Handles a notification.
    pub fn handle_notification(&mut self, connection: &Connection, notification: Notification) -> Result<(), Failure> {
        match notification.method.as_str() {
            DidOpenTextDocument::METHOD => {
                let params: lsp_types::DidOpenTextDocumentParams = serde_json::from_value(notification.params)?;
                let item = params.text_document;
                let dialect = Dialect::from_language_id(&item.language_id).unwrap_or_else(|| {
                    item.uri.to_file_path().map(|path| Dialect::from_path(&path)).unwrap_or(Dialect::Sas)
                });
                let document =
                    Document::new(item.uri.clone(), dialect, item.version, item.text, self.workspace.encoding);
                self.workspace.open.insert(item.uri.clone(), document);
                self.publish_all(connection)?;
            }
            DidChangeTextDocument::METHOD => {
                let mut changed = Vec::new();
                self.edit(notification, &mut changed)?;
                for uri in changed {
                    self.reparse(connection, &uri)?;
                }
                self.publish_all(connection)?;
            }
            DidCloseTextDocument::METHOD => {
                let params: lsp_types::DidCloseTextDocumentParams = serde_json::from_value(notification.params)?;
                let uri = params.text_document.uri;
                self.workspace.open.remove(&uri);
                self.semantic.remove(&uri);
                if let Ok(path) = uri.to_file_path()
                    && self.is_indexed_path(&path)
                {
                    self.workspace.index_file(&path);
                }
                send_diagnostics(connection, uri, Vec::new(), None)?;
                self.publish_all(connection)?;
            }
            DidChangeWatchedFiles::METHOD => {
                let params: lsp_types::DidChangeWatchedFilesParams = serde_json::from_value(notification.params)?;
                for change in params.changes {
                    if change.typ == FileChangeType::DELETED {
                        self.workspace.indexed.remove(&change.uri);
                    } else if let Ok(path) = change.uri.to_file_path()
                        && is_source_file(&path)
                        && self.is_indexed_path(&path)
                        && !self.roots.iter().any(|root| is_skipped(root, &path))
                    {
                        self.workspace.index_file(&path);
                    }
                }
                self.publish_all(connection)?;
            }
            DidChangeWorkspaceFolders::METHOD => {
                let params: lsp_types::DidChangeWorkspaceFoldersParams = serde_json::from_value(notification.params)?;
                for removed in params.event.removed {
                    if let Ok(root) = removed.uri.to_file_path() {
                        self.roots.retain(|existing| *existing != root);
                        self.forget(|path| path.starts_with(&root));
                    }
                }
                let mut job = Vec::new();
                for added in params.event.added {
                    if let Ok(root) = added.uri.to_file_path() {
                        job.push((root.clone(), true));
                        self.roots.push(root);
                    }
                }
                self.workspace.roots = Roots::new(&self.roots);
                if !job.is_empty() {
                    self.spawn_indexer(connection, job, None);
                }
                self.publish_all(connection)?;
            }
            DidChangeConfiguration::METHOD => {
                let params: lsp_types::DidChangeConfigurationParams = serde_json::from_value(notification.params)?;
                if params.settings.is_object() {
                    self.apply_settings(connection, Settings::from_value(Some(&params.settings)));
                }
                self.publish_all(connection)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Replaces the settings and indexes the autocall directories that are new.
    fn apply_settings(&mut self, connection: &Connection, settings: Settings) {
        let autocall = settings.autocall_directories(&self.roots);
        let removed: Vec<PathBuf> =
            self.autocall.iter().filter(|directory| !autocall.contains(directory)).cloned().collect();
        let added: IndexJob = autocall
            .iter()
            .filter(|directory| !self.autocall.contains(directory))
            .map(|directory| (directory.clone(), false))
            .collect();
        self.workspace.settings = settings;
        self.autocall = autocall;
        let roots = self.roots.clone();
        for directory in removed {
            self.forget(|path| {
                path.parent() == Some(directory.as_path()) && !roots.iter().any(|root| path.starts_with(root))
            });
        }
        if !added.is_empty() {
            self.spawn_indexer(connection, added, None);
        }
        logging::info(format_args!("settings changed, autocall directories {:?}", self.autocall));
    }

    /// Returns true when a file is in a workspace folder or directly in an autocall directory.
    fn is_indexed_path(&self, path: &Path) -> bool {
        self.roots.iter().any(|root| path.starts_with(root))
            || path.parent().is_some_and(|parent| self.autocall.iter().any(|directory| directory == parent))
    }

    /// Removes the indexed files whose paths match a condition.
    fn forget(&mut self, condition: impl Fn(&Path) -> bool) {
        self.workspace.indexed.retain(|uri, _| uri.to_file_path().map(|path| !condition(&path)).unwrap_or(true));
    }

    /// Sends the diagnostics of every open document, which depend on the definitions of the whole workspace.
    fn publish_all(&self, connection: &Connection) -> Result<(), Failure> {
        for (uri, document) in &self.workspace.open {
            let found = catch_unwind(AssertUnwindSafe(|| diagnostics::diagnostics(&self.workspace, document)));
            match found {
                Ok(found) => send_diagnostics(connection, uri.clone(), found, Some(document.version))?,
                Err(payload) => {
                    logging::error(format_args!("diagnostics of {uri} failed: {}", panic_message(&payload)))
                }
            }
        }
        Ok(())
    }
}

/// The work done progress of an indexing thread.
struct ProgressReporter {
    sender: Sender<Message>,
    /// Receives whether the client created the progress token, or nothing when no token was requested.
    ready: Option<Receiver<bool>>,
    /// True or false once the answer of the client is known.
    enabled: Option<bool>,
    begun: bool,
}

/// The longest time that an indexing thread waits at its end for the client to create the progress token.
const PROGRESS_WAIT: Duration = Duration::from_secs(2);

impl ProgressReporter {
    /// Returns true when the progress token exists. The answer of the client is awaited for at most `PROGRESS_WAIT`
    /// when `wait` is true and is only checked otherwise.
    fn enabled(&mut self, wait: bool) -> bool {
        if self.enabled.is_none() {
            let Some(ready) = &self.ready else { return false };
            let answer = if wait { ready.recv_timeout(PROGRESS_WAIT).ok() } else { ready.try_recv().ok() };
            match answer {
                Some(created) => self.enabled = Some(created),
                None if wait => self.enabled = Some(false),
                None => return false,
            }
        }
        self.enabled == Some(true)
    }

    fn send(&self, value: WorkDoneProgress) {
        let params = ProgressParams {
            token: NumberOrString::String(INDEX_PROGRESS.to_string()),
            value: ProgressParamsValue::WorkDone(value),
        };
        let _ = self.sender.send(Message::Notification(Notification::new(Progress::METHOD.to_string(), params)));
    }

    /// Sends a report, and the begin notification before the first one.
    fn report(&mut self, message: String, percentage: u32, wait: bool) {
        if !self.enabled(wait) {
            return;
        }
        if !self.begun {
            self.begun = true;
            self.send(WorkDoneProgress::Begin(WorkDoneProgressBegin {
                title: "Indexing SAS files".to_string(),
                cancellable: Some(false),
                message: None,
                percentage: Some(0),
            }));
        }
        self.send(WorkDoneProgress::Report(WorkDoneProgressReport {
            cancellable: Some(false),
            message: Some(message),
            percentage: Some(percentage),
        }));
    }

    /// Sends the end notification, after a begin notification when none was sent.
    fn end(&mut self, message: String) {
        self.report(message.clone(), 100, true);
        if self.begun {
            self.send(WorkDoneProgress::End(WorkDoneProgressEnd { message: Some(message) }));
        }
    }
}

/// Returns the edits that turn one token list into another, as one edit of the part between the common start and
/// the common end. The positions of the edit count the integers of the encoded tokens, five per token.
fn token_edits(previous: &[SemanticToken], current: &[SemanticToken]) -> Vec<SemanticTokensEdit> {
    let prefix = previous.iter().zip(current).take_while(|(left, right)| left == right).count();
    let suffix = previous[prefix..]
        .iter()
        .rev()
        .zip(current[prefix..].iter().rev())
        .take_while(|(left, right)| left == right)
        .count();
    let deleted = previous.len() - prefix - suffix;
    let inserted = &current[prefix..current.len() - suffix];
    if deleted == 0 && inserted.is_empty() {
        return Vec::new();
    }
    vec![SemanticTokensEdit {
        start: (prefix * 5) as u32,
        delete_count: (deleted * 5) as u32,
        data: Some(inserted.to_vec()),
    }]
}

/// Returns the request ID of an ID in the parameters of a notification.
fn request_id(id: NumberOrString) -> RequestId {
    match id {
        NumberOrString::Number(number) => RequestId::from(number),
        NumberOrString::String(text) => RequestId::from(text),
    }
}

/// Returns the message of a panic payload.
fn panic_message(payload: &Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| text.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_string())
}

/// Sends a publishDiagnostics notification.
fn send_diagnostics(
    connection: &Connection,
    uri: Url,
    diagnostics: Vec<lsp_types::Diagnostic>,
    version: Option<i32>,
) -> Result<(), Failure> {
    let params = PublishDiagnosticsParams { uri, diagnostics, version };
    connection.sender.send(Message::Notification(Notification::new(PublishDiagnostics::METHOD.to_string(), params)))?;
    Ok(())
}

/// The parameters of requests that name a text document.
trait DocumentParams {
    fn uri(&self) -> &Url;
}

macro_rules! document_params {
    ($($type:ty => |$params:ident| $uri:expr;)*) => {
        $(impl DocumentParams for $type {
            fn uri(&self) -> &Url {
                let $params = self;
                &$uri
            }
        })*
    };
}

document_params! {
    lsp_types::HoverParams => |params| params.text_document_position_params.text_document.uri;
    lsp_types::CompletionParams => |params| params.text_document_position.text_document.uri;
    lsp_types::SignatureHelpParams => |params| params.text_document_position_params.text_document.uri;
    lsp_types::GotoDefinitionParams => |params| params.text_document_position_params.text_document.uri;
    lsp_types::ReferenceParams => |params| params.text_document_position.text_document.uri;
    lsp_types::DocumentHighlightParams => |params| params.text_document_position_params.text_document.uri;
    lsp_types::DocumentSymbolParams => |params| params.text_document.uri;
    lsp_types::FoldingRangeParams => |params| params.text_document.uri;
    lsp_types::DocumentLinkParams => |params| params.text_document.uri;
    lsp_types::SelectionRangeParams => |params| params.text_document.uri;
    lsp_types::SemanticTokensParams => |params| params.text_document.uri;
    lsp_types::SemanticTokensDeltaParams => |params| params.text_document.uri;
    lsp_types::SemanticTokensRangeParams => |params| params.text_document.uri;
    lsp_types::DocumentFormattingParams => |params| params.text_document.uri;
    lsp_types::DocumentRangeFormattingParams => |params| params.text_document.uri;
    lsp_types::DocumentOnTypeFormattingParams => |params| params.text_document_position.text_document.uri;
    lsp_types::CodeActionParams => |params| params.text_document.uri;
    lsp_types::TextDocumentPositionParams => |params| params.text_document.uri;
    lsp_types::RenameParams => |params| params.text_document_position.text_document.uri;
    lsp_types::InlayHintParams => |params| params.text_document.uri;
    lsp_types::CallHierarchyPrepareParams => |params| params.text_document_position_params.text_document.uri;
}

/// Decodes the parameters of a request.
fn parse_params<P: DeserializeOwned>(request: Request) -> Result<P, ResponseError> {
    serde_json::from_value(request.params).map_err(|error| ResponseError {
        code: ErrorCode::InvalidParams as i32,
        message: error.to_string(),
        data: None,
    })
}

/// Runs a handler on the open document of a request. A document that is not open gives a null result.
fn with_document<P, R>(
    workspace: &Workspace,
    request: Request,
    handler: impl FnOnce(&Document, P) -> R,
) -> Result<serde_json::Value, ResponseError>
where
    P: DeserializeOwned + DocumentParams,
    R: Serialize,
{
    try_with_document(workspace, request, |document, params| Ok::<R, String>(handler(document, params)))
}

/// Runs a handler that can fail on the open document of a request.
fn try_with_document<P, R>(
    workspace: &Workspace,
    request: Request,
    handler: impl FnOnce(&Document, P) -> Result<R, String>,
) -> Result<serde_json::Value, ResponseError>
where
    P: DeserializeOwned + DocumentParams,
    R: Serialize,
{
    let params: P = parse_params(request)?;
    let Some(document) = workspace.open.get(params.uri()) else { return Ok(serde_json::Value::Null) };
    handler(document, params).map(to_value).map_err(|message| ResponseError {
        code: ErrorCode::RequestFailed as i32,
        message,
        data: None,
    })
}

/// Serialises a result.
fn to_value<R: Serialize>(result: R) -> serde_json::Value {
    serde_json::to_value(result).expect("LSP results serialise to JSON")
}

#[cfg(test)]
mod tests {
    use super::{Server, token_edits};
    use crate::text::Encoding;
    use lsp_server::{Message, Notification, RequestId};
    use lsp_types::{InitializeParams, SemanticToken};
    use serde_json::json;

    #[test]
    fn finds_waiting_cancel_notifications() {
        let mut server = Server::new(&InitializeParams::default(), Encoding::Utf16);
        let cancel = |id: serde_json::Value| {
            Message::Notification(Notification::new("$/cancelRequest".to_string(), json!({ "id": id })))
        };
        server.queue.push_back(cancel(json!(7)));
        server.queue.push_back(cancel(json!("x")));
        assert!(!server.take_cancel(&RequestId::from(8)));
        assert!(server.take_cancel(&RequestId::from(7)));
        assert!(server.take_cancel(&RequestId::from("x".to_string())));
        assert!(server.queue.is_empty());
    }

    fn token(start: u32) -> SemanticToken {
        SemanticToken { delta_line: 0, delta_start: start, length: 1, token_type: 0, token_modifiers_bitset: 0 }
    }

    #[test]
    fn computes_one_edit_between_common_ends() {
        let previous = [token(1), token(2), token(3), token(4)];
        let current = [token(1), token(9), token(9), token(4)];
        let edits = token_edits(&previous, &current);
        assert_eq!(edits.len(), 1);
        assert_eq!((edits[0].start, edits[0].delete_count), (5, 10));
        assert_eq!(edits[0].data.as_ref().unwrap().len(), 2);
        assert!(token_edits(&previous, &previous).is_empty());
    }
}
