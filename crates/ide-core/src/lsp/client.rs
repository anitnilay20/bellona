//! A language server client: JSON-RPC over a server's stdin and stdout.
//!
//! A reader thread routes what the server sends: responses complete their requests'
//! futures, notifications go to a channel, and the server's own requests
//! (`workspace/configuration` and friends) are answered right there. A writer thread
//! sends. No async runtime: requests are plain futures, awaitable on any executor.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::io::{BufReader, Read, Write};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Weak, mpsc};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use futures::channel::{mpsc as async_mpsc, oneshot};
use lsp_types::*;
use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::transport::{read_message, write_message};
use crate::config::ServerSettings;
use crate::text::path_to_uri;

/// The method of the notification sent when the server's output ends (it exited or
/// crashed). Not part of LSP.
pub const EXITED: &str = "gpui-ide/exited";

/// Lines of the server's stderr kept, for saying why it failed.
const STDERR_LINES: usize = 40;

/// A notification from the server.
#[derive(Clone, Debug)]
pub struct ServerNotification {
    pub method: String,
    pub params: Value,
}

impl ServerNotification {
    /// The params as `N`'s type, when this is an `N`.
    pub fn parse<N: lsp_types::notification::Notification>(&self) -> Option<N::Params> {
        (self.method == N::METHOD)
            .then(|| serde_json::from_value(self.params.clone()).ok())
            .flatten()
    }
}

type Reply = oneshot::Sender<Result<Value>>;

/// How to start a server.
#[derive(Clone, Debug)]
pub struct Spawn {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Its working folder (the project root).
    pub cwd: PathBuf,
    /// Its `PATH` (see [`crate::env::server_path_var`]).
    pub path_var: Option<String>,
}

pub struct LanguageServer {
    name: String,
    outgoing: mpsc::Sender<Vec<u8>>,
    pending: Arc<Mutex<HashMap<i64, Reply>>>,
    next_id: AtomicI64,
    capabilities: Mutex<ServerCapabilities>,
    utf16: AtomicBool,
    settings: Arc<Mutex<ServerSettings>>,
    child: Mutex<Option<Child>>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    exited: Arc<AtomicBool>,
}

impl LanguageServer {
    /// Starts a server process. Its notifications arrive on the returned channel, ending
    /// with [`EXITED`].
    pub fn spawn(
        name: &str,
        spawn: &Spawn,
        settings: ServerSettings,
    ) -> std::io::Result<(Arc<Self>, async_mpsc::UnboundedReceiver<ServerNotification>)> {
        let mut command = Command::new(&spawn.program);
        command
            .args(&spawn.args)
            .current_dir(&spawn.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(path) = &spawn.path_var {
            command.env("PATH", path);
        }
        let mut child = command.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("no stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("no stdout"))?;
        let stderr = child.stderr.take();
        let (server, notifications) =
            Self::from_io(name, Box::new(stdout), Box::new(stdin), settings);
        if let Some(stderr) = stderr {
            let lines = server.stderr.clone();
            std::thread::Builder::new()
                .name(format!("{name} stderr"))
                .spawn(move || {
                    use std::io::BufRead as _;
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        let mut lines = lines.lock();
                        if lines.len() == STDERR_LINES {
                            lines.pop_front();
                        }
                        lines.push_back(line);
                    }
                })?;
        }
        *server.child.lock() = Some(child);
        Ok((server, notifications))
    }

    /// A server over any pair of streams (a process's pipes, or a test's fake server).
    pub fn from_io(
        name: &str,
        reader: Box<dyn Read + Send>,
        writer: Box<dyn Write + Send>,
        settings: ServerSettings,
    ) -> (Arc<Self>, async_mpsc::UnboundedReceiver<ServerNotification>) {
        let (outgoing, outgoing_rx) = mpsc::channel::<Vec<u8>>();
        let (notify_tx, notify_rx) = async_mpsc::unbounded();
        let server = Arc::new(Self {
            name: name.to_string(),
            outgoing: outgoing.clone(),
            pending: Arc::default(),
            next_id: AtomicI64::new(1),
            capabilities: Mutex::new(ServerCapabilities::default()),
            utf16: AtomicBool::new(true),
            settings: Arc::new(Mutex::new(settings)),
            child: Mutex::new(None),
            stderr: Arc::default(),
            exited: Arc::default(),
        });

        let mut writer = writer;
        let _ = std::thread::Builder::new()
            .name(format!("{name} writer"))
            .spawn(move || {
                while let Ok(body) = outgoing_rx.recv() {
                    if write_message(&mut writer, &body).is_err() {
                        break;
                    }
                }
            });

        let pending = server.pending.clone();
        let settings = server.settings.clone();
        let exited = server.exited.clone();
        let label = name.to_string();
        let _ = std::thread::Builder::new()
            .name(format!("{name} reader"))
            .spawn(move || {
                let mut reader = BufReader::new(reader);
                while let Ok(Some(body)) = read_message(&mut reader) {
                    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
                        continue;
                    };
                    route(message, &pending, &outgoing, &notify_tx, &settings);
                }
                exited.store(true, Ordering::SeqCst);
                for (_, reply) in pending.lock().drain() {
                    let _ = reply.send(Err(anyhow!("{label} stopped")));
                }
                let _ = notify_tx.unbounded_send(ServerNotification {
                    method: EXITED.into(),
                    params: Value::Null,
                });
            });
        (server, notify_rx)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn has_exited(&self) -> bool {
        self.exited.load(Ordering::SeqCst)
    }

    /// The last lines the server wrote to stderr.
    pub fn stderr_tail(&self) -> Vec<String> {
        self.stderr.lock().iter().cloned().collect()
    }

    /// Replaces the settings `workspace/configuration` is answered from, and tells the
    /// server they changed.
    pub fn set_settings(&self, settings: ServerSettings) {
        let all = settings.settings.clone().unwrap_or(Value::Null);
        *self.settings.lock() = settings;
        let _ = self.notify::<notification::DidChangeConfiguration>(DidChangeConfigurationParams {
            settings: all,
        });
    }

    /// Sends a request; the future resolves with the result. Dropping it unanswered sends
    /// `$/cancelRequest`.
    pub fn request<R: lsp_types::request::Request>(
        self: &Arc<Self>,
        params: R::Params,
    ) -> RequestFuture<R::Result> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        if self.has_exited() {
            let _ = tx.send(Err(anyhow!("{} stopped", self.name)));
        } else {
            self.pending.lock().insert(id, tx);
            let body = json!({"jsonrpc": "2.0", "id": id, "method": R::METHOD, "params": params});
            if self.outgoing.send(body.to_string().into_bytes()).is_err()
                && let Some(tx) = self.pending.lock().remove(&id)
            {
                let _ = tx.send(Err(anyhow!("{} stopped", self.name)));
            }
        }
        RequestFuture {
            id,
            rx,
            server: Arc::downgrade(self),
            done: false,
            _result: PhantomData,
        }
    }

    /// Sends a notification.
    pub fn notify<N: lsp_types::notification::Notification>(
        &self,
        params: N::Params,
    ) -> Result<()> {
        let body = json!({"jsonrpc": "2.0", "method": N::METHOD, "params": params});
        self.outgoing
            .send(body.to_string().into_bytes())
            .map_err(|_| anyhow!("{} stopped", self.name))
    }

    /// The `initialize` handshake, for a project at `root`.
    pub async fn initialize(self: &Arc<Self>, root: &Path) -> Result<InitializeResult> {
        let uri = path_to_uri(root);
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "root".into());
        let initialization_options = self.settings.lock().initialization_options.clone();
        #[allow(deprecated)]
        let params = InitializeParams {
            process_id: Some(std::process::id()),
            root_uri: Some(uri.clone()),
            initialization_options,
            capabilities: client_capabilities(),
            workspace_folders: Some(vec![WorkspaceFolder { uri, name }]),
            client_info: Some(ClientInfo {
                name: "gpui-ide".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
            ..Default::default()
        };
        let result = self.request::<request::Initialize>(params).await?;
        let utf16 =
            result.capabilities.position_encoding.as_ref() != Some(&PositionEncodingKind::UTF32);
        self.utf16.store(utf16, Ordering::Relaxed);
        *self.capabilities.lock() = result.capabilities.clone();
        self.notify::<notification::Initialized>(InitializedParams {})?;
        Ok(result)
    }

    pub fn capabilities(&self) -> ServerCapabilities {
        self.capabilities.lock().clone()
    }

    /// Positions are UTF-16 columns (LSP's default) rather than characters.
    pub fn uses_utf16(&self) -> bool {
        self.utf16.load(Ordering::Relaxed)
    }

    /// How the server wants document changes.
    pub fn sync_kind(&self) -> TextDocumentSyncKind {
        match &self.capabilities.lock().text_document_sync {
            Some(TextDocumentSyncCapability::Kind(kind)) => *kind,
            Some(TextDocumentSyncCapability::Options(options)) => {
                options.change.unwrap_or(TextDocumentSyncKind::NONE)
            }
            None => TextDocumentSyncKind::NONE,
        }
    }

    /// Whether the server wants `didSave`, and with the text.
    pub fn save_options(&self) -> Option<bool> {
        match &self.capabilities.lock().text_document_sync {
            Some(TextDocumentSyncCapability::Options(options)) => match &options.save {
                Some(TextDocumentSyncSaveOptions::Supported(true)) => Some(false),
                Some(TextDocumentSyncSaveOptions::SaveOptions(save)) => {
                    Some(save.include_text.unwrap_or(false))
                }
                _ => None,
            },
            _ => None,
        }
    }

    pub fn completion_triggers(&self) -> Option<Vec<String>> {
        let caps = self.capabilities.lock();
        let options = caps.completion_provider.as_ref()?;
        Some(options.trigger_characters.clone().unwrap_or_default())
    }

    pub fn supports_hover(&self) -> bool {
        match &self.capabilities.lock().hover_provider {
            Some(HoverProviderCapability::Simple(on)) => *on,
            Some(HoverProviderCapability::Options(_)) => true,
            None => false,
        }
    }

    pub fn supports_definition(&self) -> bool {
        match &self.capabilities.lock().definition_provider {
            Some(OneOf::Left(on)) => *on,
            Some(OneOf::Right(_)) => true,
            None => false,
        }
    }

    /// `shutdown`, then `exit`, then kills the process if it's still there a second
    /// later. Returns at once (the waiting happens on a thread).
    pub fn stop(self: &Arc<Self>) {
        let server = self.clone();
        let _ = std::thread::Builder::new()
            .name(format!("{} stop", self.name))
            .spawn(move || {
                if !server.has_exited() {
                    let mut reply = server.request::<request::Shutdown>(());
                    let deadline = Instant::now() + Duration::from_secs(2);
                    while Instant::now() < deadline {
                        match reply.rx.try_recv() {
                            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                            _ => break,
                        }
                    }
                    reply.done = true;
                    let _ = server.notify::<notification::Exit>(());
                }
                let child = server.child.lock().take();
                if let Some(mut child) = child {
                    let deadline = Instant::now() + Duration::from_secs(1);
                    while Instant::now() < deadline {
                        if let Ok(Some(_)) = child.try_wait() {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                }
            });
    }
}

impl std::fmt::Debug for LanguageServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanguageServer")
            .field("name", &self.name)
            .field("exited", &self.has_exited())
            .finish()
    }
}

impl Drop for LanguageServer {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.lock().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Handles one message from the server.
fn route(
    message: Value,
    pending: &Mutex<HashMap<i64, Reply>>,
    outgoing: &mpsc::Sender<Vec<u8>>,
    notifications: &async_mpsc::UnboundedSender<ServerNotification>,
    settings: &Mutex<ServerSettings>,
) {
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_string);
    let id = message.get("id").cloned().filter(|id| !id.is_null());
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    match (method, id) {
        // A request from the server: answer it.
        (Some(method), Some(id)) => {
            let result = answer(&method, &params, settings);
            let body = json!({"jsonrpc": "2.0", "id": id, "result": result});
            let _ = outgoing.send(body.to_string().into_bytes());
        }
        (Some(method), None) => {
            let _ = notifications.unbounded_send(ServerNotification { method, params });
        }
        (None, Some(id)) => {
            let Some(id) = id.as_i64() else { return };
            let Some(reply) = pending.lock().remove(&id) else {
                return;
            };
            let result = match message.get("error") {
                Some(error) => Err(anyhow!(
                    "{}",
                    error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("the server reported an error")
                )),
                None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
            };
            let _ = reply.send(result);
        }
        (None, None) => {}
    }
}

/// What the client answers to the server's requests.
fn answer(method: &str, params: &Value, settings: &Mutex<ServerSettings>) -> Value {
    match method {
        "workspace/configuration" => {
            let settings = settings.lock();
            let items = params
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            Value::Array(
                items
                    .iter()
                    .map(|item| settings.section(item.get("section").and_then(Value::as_str)))
                    .collect(),
            )
        }
        // The editor can't apply workspace-wide edits yet.
        "workspace/applyEdit" => json!({"applied": false}),
        // registerCapability, workDoneProgress/create, showMessageRequest, …: acknowledged.
        _ => Value::Null,
    }
}

/// What the client tells servers it supports.
fn client_capabilities() -> ClientCapabilities {
    let markup = Some(vec![MarkupKind::Markdown, MarkupKind::PlainText]);
    ClientCapabilities {
        workspace: Some(WorkspaceClientCapabilities {
            configuration: Some(true),
            workspace_folders: Some(true),
            did_change_configuration: Some(DynamicRegistrationClientCapabilities {
                dynamic_registration: Some(false),
            }),
            ..Default::default()
        }),
        text_document: Some(TextDocumentClientCapabilities {
            synchronization: Some(TextDocumentSyncClientCapabilities {
                did_save: Some(true),
                ..Default::default()
            }),
            completion: Some(CompletionClientCapabilities {
                completion_item: Some(CompletionItemCapability {
                    // The editor inserts plain text; snippets are flattened anyway.
                    snippet_support: Some(false),
                    documentation_format: markup.clone(),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            hover: Some(HoverClientCapabilities {
                content_format: markup,
                ..Default::default()
            }),
            definition: Some(GotoCapability {
                link_support: Some(true),
                ..Default::default()
            }),
            publish_diagnostics: Some(PublishDiagnosticsClientCapabilities::default()),
            ..Default::default()
        }),
        window: Some(WindowClientCapabilities {
            work_done_progress: Some(true),
            ..Default::default()
        }),
        general: Some(GeneralClientCapabilities {
            // Characters (UTF-32) are what the editor counts; UTF-16 is converted.
            position_encodings: Some(vec![
                PositionEncodingKind::UTF32,
                PositionEncodingKind::UTF16,
            ]),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// A request in flight. Resolves with the result, or an error when the server answers
/// with one or stops.
pub struct RequestFuture<T> {
    id: i64,
    rx: oneshot::Receiver<Result<Value>>,
    server: Weak<LanguageServer>,
    done: bool,
    _result: PhantomData<fn() -> T>,
}

impl<T: DeserializeOwned> Future for RequestFuture<T> {
    type Output = Result<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match Pin::new(&mut self.rx).poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(result) => {
                self.done = true;
                let value = result.map_err(|_| anyhow!("the server stopped"))??;
                Poll::Ready(
                    serde_json::from_value(value)
                        .map_err(|err| anyhow!("unexpected answer: {err}")),
                )
            }
        }
    }
}

impl<T> Drop for RequestFuture<T> {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        if let Some(server) = self.server.upgrade()
            && server.pending.lock().remove(&self.id).is_some()
        {
            let _ = server.notify::<notification::Cancel>(CancelParams {
                id: NumberOrString::Number(self.id as i32),
            });
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::net::UnixStream;

    use futures::StreamExt as _;
    use futures::executor::block_on;

    use super::*;

    /// A fake server on the other end of a socket: answers `initialize` and `hover`,
    /// asks for configuration, publishes diagnostics, and records what it got.
    fn fake_server(stream: UnixStream, seen: Arc<Mutex<Vec<Value>>>) {
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            let send =
                |w: &mut UnixStream, v: Value| write_message(w, v.to_string().as_bytes()).unwrap();
            while let Ok(Some(body)) = read_message(&mut reader) {
                let message: Value = serde_json::from_slice(&body).unwrap();
                seen.lock().push(message.clone());
                let id = message.get("id").cloned();
                match message.get("method").and_then(Value::as_str) {
                    Some("initialize") => send(
                        &mut writer,
                        json!({"jsonrpc": "2.0", "id": id, "result": {"capabilities": {
                            "positionEncoding": "utf-32",
                            "textDocumentSync": {"openClose": true, "change": 2, "save": {"includeText": true}},
                            "completionProvider": {"triggerCharacters": [".", ":"]},
                            "hoverProvider": true
                        }}}),
                    ),
                    Some("initialized") => {
                        send(
                            &mut writer,
                            json!({"jsonrpc": "2.0", "id": 900, "method": "workspace/configuration",
                            "params": {"items": [{"section": "fake.check"}, {}]}}),
                        );
                        send(
                            &mut writer,
                            json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
                            "params": {"uri": "file:///x.rs", "diagnostics": [{"range": {"start": {"line": 0, "character": 1}, "end": {"line": 0, "character": 2}}, "message": "oops"}]}}),
                        );
                    }
                    Some("textDocument/hover") => send(
                        &mut writer,
                        json!({"jsonrpc": "2.0", "id": id, "result": {"contents": {"kind": "markdown", "value": "**fn x()**"}}}),
                    ),
                    Some("textDocument/definition") => {} // Never answered.
                    Some("shutdown") => send(
                        &mut writer,
                        json!({"jsonrpc": "2.0", "id": id, "result": null}),
                    ),
                    Some("exit") => return,
                    _ => {}
                }
            }
        });
    }

    #[test]
    fn talks_to_a_server() {
        let (client_end, server_end) = UnixStream::pair().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        fake_server(server_end, seen.clone());
        let settings = ServerSettings {
            settings: Some(json!({"fake": {"check": "clippy"}})),
            ..Default::default()
        };
        let (server, mut notifications) = LanguageServer::from_io(
            "fake",
            Box::new(client_end.try_clone().unwrap()),
            Box::new(client_end),
            settings,
        );

        let result = block_on(server.initialize(Path::new("/tmp/project"))).unwrap();
        assert!(result.capabilities.hover_provider.is_some());
        assert!(!server.uses_utf16());
        assert_eq!(server.sync_kind(), TextDocumentSyncKind::INCREMENTAL);
        assert_eq!(server.save_options(), Some(true));
        assert_eq!(
            server.completion_triggers(),
            Some(vec![".".to_string(), ":".to_string()])
        );
        assert!(server.supports_hover() && !server.supports_definition());

        // Notifications arrive in order.
        let diagnostics = block_on(notifications.next()).unwrap();
        let params = diagnostics
            .parse::<notification::PublishDiagnostics>()
            .unwrap();
        assert_eq!(params.diagnostics[0].message, "oops");

        let position = TextDocumentPositionParams {
            text_document: TextDocumentIdentifier {
                uri: path_to_uri(Path::new("/x.rs")),
            },
            position: Position::new(0, 1),
        };
        let hover = block_on(server.request::<request::HoverRequest>(HoverParams {
            text_document_position_params: position.clone(),
            work_done_progress_params: Default::default(),
        }))
        .unwrap()
        .unwrap();
        assert!(matches!(hover.contents, HoverContents::Markup(m) if m.value == "**fn x()**"));

        // A request dropped unanswered is cancelled.
        drop(
            server.request::<request::GotoDefinition>(GotoDefinitionParams {
                text_document_position_params: position,
                work_done_progress_params: Default::default(),
                partial_result_params: Default::default(),
            }),
        );

        server.stop();
        let exited = block_on(notifications.next()).unwrap();
        assert_eq!(exited.method, EXITED);
        assert!(server.has_exited());
        let failed = block_on(server.request::<request::HoverRequest>(HoverParams {
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier {
                    uri: path_to_uri(Path::new("/x.rs")),
                },
                position: Position::new(0, 0),
            },
            work_done_progress_params: Default::default(),
        }));
        assert!(failed.is_err());

        let seen = seen.lock();
        let methods: Vec<&str> = seen
            .iter()
            .filter_map(|m| m.get("method").and_then(Value::as_str))
            .collect();
        assert_eq!(
            methods,
            [
                "initialize",
                "initialized",
                "textDocument/hover",
                "textDocument/definition",
                "$/cancelRequest",
                "shutdown",
                "exit"
            ]
        );
        // The configuration request was answered by section.
        let answer = seen
            .iter()
            .find(|m| m.get("id") == Some(&json!(900)))
            .unwrap();
        assert_eq!(
            answer["result"],
            json!(["clippy", {"fake": {"check": "clippy"}}])
        );
        let init = &seen[0]["params"];
        assert_eq!(
            init["capabilities"]["general"]["positionEncodings"],
            json!(["utf-32", "utf-16"])
        );
        assert_eq!(
            init["workspaceFolders"][0]["uri"],
            json!("file:///tmp/project")
        );
    }
}
