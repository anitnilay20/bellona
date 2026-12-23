//! Agents speaking the Agent Client Protocol (ACP) over stdio: JSON-RPC 2.0, one message
//! per line. The chat is the client:
//!
//! - It sends `initialize` (protocol version 1; it can read and write text files, and has
//!   no terminals), then `session/new` with the project folder and the host's MCP
//!   servers, then `session/prompt` for each message (its reply ends the turn) and
//!   `session/cancel` to stop one.
//! - The agent sends `session/update` notifications: message and thought chunks, tool
//!   calls and their updates (with diffs), its plan, its slash commands, its mode. They
//!   become the chat's events; tool calls get the chat's tool names by their `kind`
//!   (`execute` → `Bash`, `read` → `Read`, a diff → `Edit` or `Write`, …).
//! - The agent asks `session/request_permission` (answered from the chat's permission
//!   prompt, with the agent's own options), and `fs/read_text_file` /
//!   `fs/write_text_file` (answered here).

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use futures::channel::{mpsc, oneshot};
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::child::{self, Blocks, Tail, Tx};
use super::codex::content_text;
use super::event::{
    AgentEvent, Block, ImageData, Init, NoticeKind, PermissionAnswer, PermissionRequest,
    SlashCommand, UserBlock,
};
use super::{Agent, AgentOptions, AgentUpdate, Reply, Updates, reply_now};

type Callback = Box<dyn FnOnce(Result<Value, String>) + Send>;

struct Acp {
    inner: Arc<Inner>,
}

struct Inner {
    options: AgentOptions,
    tx: Tx,
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Child>,
    next_id: AtomicU64,
    waiting: Mutex<HashMap<u64, Callback>>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    session: Option<String>,
    default_model: Option<String>,
    pending_model: Option<String>,
    init_reply: Option<Result<Value, String>>,
    init_waiters: Vec<oneshot::Sender<Result<Value, String>>>,
    /// Why the session couldn't start.
    failed: Option<String>,
    /// Messages sent before the session started.
    queued: Vec<Vec<Value>>,
    /// The agent takes images.
    images: bool,
    turn: u64,
    started: Option<Instant>,
    blocks: Option<Blocks>,
    tools: HashMap<String, Tool>,
    /// Permission requests waiting for the user: the JSON-RPC id and the options.
    permissions: HashMap<String, (Value, Vec<Value>)>,
}

/// A tool call as the agent described it so far, and as last shown.
#[derive(Default)]
struct Tool {
    title: String,
    kind: String,
    status: String,
    raw_input: Value,
    raw_output: Value,
    content: Vec<Value>,
    locations: Vec<Value>,
    shown: Option<(String, Value)>,
    done: bool,
}

impl Tool {
    /// Takes the fields an update sets.
    fn merge(&mut self, u: &Value) {
        let s = |k: &str| u.get(k).and_then(Value::as_str).map(str::to_string);
        if let Some(v) = s("title") {
            self.title = v;
        }
        if let Some(v) = s("kind") {
            self.kind = v;
        }
        if let Some(v) = s("status") {
            self.status = v;
        }
        if let Some(v) = u.get("rawInput").filter(|v| !v.is_null()) {
            self.raw_input = v.clone();
        }
        if let Some(v) = u.get("rawOutput").filter(|v| !v.is_null()) {
            self.raw_output = v.clone();
        }
        if let Some(v) = u.get("content").and_then(Value::as_array) {
            self.content = v.clone();
        }
        if let Some(v) = u.get("locations").and_then(Value::as_array) {
            self.locations = v.clone();
        }
    }

    fn path(&self) -> Option<String> {
        self.locations
            .iter()
            .find_map(|l| l.get("path").and_then(Value::as_str))
            .or_else(|| {
                ["file_path", "path", "abs_path", "filePath", "absolute_path"]
                    .iter()
                    .find_map(|k| self.raw_input.get(*k).and_then(Value::as_str))
            })
            .map(str::to_string)
    }

    fn raw(&self, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|k| match self.raw_input.get(*k) {
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            Some(Value::Array(parts)) => Some(
                parts
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            _ => None,
        })
    }

    /// The chat's tool name and input for this call.
    fn canonical(&self) -> (String, Value) {
        let diffs: Vec<&Value> = self
            .content
            .iter()
            .filter(|c| c.get("type").and_then(Value::as_str) == Some("diff"))
            .collect();
        if let Some(first) = diffs.first() {
            let path = first.get("path").and_then(Value::as_str).unwrap_or("");
            let new = first.get("newText").and_then(Value::as_str).unwrap_or("");
            let same_file = diffs
                .iter()
                .all(|d| d.get("path").and_then(Value::as_str) == Some(path));
            return match first.get("oldText").and_then(Value::as_str) {
                None => ("Write".into(), json!({ "file_path": path, "content": new })),
                Some(_) if diffs.len() > 1 && same_file => {
                    let edits: Vec<Value> = diffs
                        .iter()
                        .map(|d| {
                            json!({
                                "old_string": d.get("oldText").and_then(Value::as_str).unwrap_or(""),
                                "new_string": d.get("newText").and_then(Value::as_str).unwrap_or(""),
                            })
                        })
                        .collect();
                    (
                        "MultiEdit".into(),
                        json!({ "file_path": path, "edits": edits }),
                    )
                }
                Some(old) => (
                    "Edit".into(),
                    json!({ "file_path": path, "old_string": old, "new_string": new }),
                ),
            };
        }
        let title = self.title.clone();
        match self.kind.as_str() {
            "execute" => {
                let command = self
                    .raw(&["command", "cmd"])
                    .unwrap_or_else(|| title.clone());
                let mut input = json!({ "command": command });
                if let Some(d) = self.raw(&["description"]) {
                    input["description"] = Value::String(d);
                }
                ("Bash".into(), input)
            }
            "read" if self.path().is_some() => {
                let mut input = json!({ "file_path": self.path() });
                for k in ["offset", "limit"] {
                    if let Some(n) = self.raw_input.get(k).and_then(Value::as_u64) {
                        input[k] = n.into();
                    }
                }
                ("Read".into(), input)
            }
            "edit" | "delete" if self.path().is_some() => (
                "FileChange".into(),
                json!({
                    "file_path": self.path(),
                    "kind": if self.kind == "delete" { "delete" } else { "update" },
                }),
            ),
            "search" => {
                let pattern = self
                    .raw(&["pattern", "query", "regex", "glob"])
                    .unwrap_or_else(|| title.clone());
                let mut input = json!({ "pattern": pattern });
                if let Some(p) = self.raw(&["path"]) {
                    input["path"] = Value::String(p);
                }
                ("Grep".into(), input)
            }
            "fetch" => match self.raw(&["url"]) {
                Some(url) => ("WebFetch".into(), json!({ "url": url })),
                None => (
                    "WebSearch".into(),
                    json!({ "query": self.raw(&["query"]).unwrap_or(title) }),
                ),
            },
            _ => {
                let name = if title.is_empty() {
                    "Tool".to_string()
                } else {
                    title
                };
                let input = if self.raw_input.is_object() {
                    self.raw_input.clone()
                } else {
                    json!({})
                };
                (name, input)
            }
        }
    }

    /// What the call returned, as text.
    fn output(&self) -> String {
        let text: Vec<String> = self
            .content
            .iter()
            .filter(|c| c.get("type").and_then(Value::as_str) == Some("content"))
            .filter_map(|c| c.get("content"))
            .filter_map(|c| c.get("text").and_then(Value::as_str).map(str::to_string))
            .collect();
        if !text.is_empty() {
            return text.join("\n");
        }
        match &self.raw_output {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            v => ["output", "stdout", "content", "result"]
                .iter()
                .find_map(|k| v.get(*k).and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| content_text(v)),
        }
    }
}

pub(super) fn spawn(options: &AgentOptions) -> Result<(Arc<dyn Agent>, Updates)> {
    if options.program.is_none() {
        return Err(anyhow!("The agent has no program."));
    }
    let mut command = child::command(options, "")?;
    command.args(&options.extra_args);
    let mut command = child::placed(command, options)?;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut process = command
        .spawn()
        .with_context(|| format!("couldn't start {}", options.display_name()))?;
    let stdout = process.stdout.take().context("no stdout")?;
    let stderr = process.stderr.take().context("no stderr")?;
    let stdin = process.stdin.take();
    let (tx, rx) = mpsc::unbounded();
    child::forward_stderr(stderr, tx.clone(), Tail::default());
    let inner = Arc::new(Inner {
        options: options.clone(),
        tx,
        stdin: Mutex::new(stdin),
        child: Mutex::new(process),
        next_id: AtomicU64::new(1),
        waiting: Mutex::default(),
        state: Mutex::default(),
    });
    // The reader holds the agent weakly: dropping the chat's handle stops it.
    let weak = Arc::downgrade(&inner);
    std::thread::Builder::new()
        .name("acp-stdout".into())
        .spawn(move || {
            let mut reader = BufReader::with_capacity(1 << 16, stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                let Some(inner) = weak.upgrade() else { break };
                inner.receive(message);
            }
            if let Some(inner) = weak.upgrade() {
                let stop_err = format!("{} stopped", inner.options.display_name());
                let waiting: Vec<Callback> = inner.waiting.lock().drain().map(|(_, c)| c).collect();
                for callback in waiting {
                    callback(Err(stop_err.clone()));
                }
                let init_waiters: Vec<_> = {
                    let mut st = inner.state.lock();
                    if st.init_reply.is_none() {
                        st.init_reply = Some(Err(stop_err.clone()));
                    }
                    std::mem::take(&mut st.init_waiters)
                };
                for waiter in init_waiters {
                    let _ = waiter.send(Err(stop_err.clone()));
                }
                let code = inner.child.lock().wait().ok().and_then(|s| s.code());
                let _ = inner.tx.unbounded_send(AgentUpdate::Exited(code));
            }
        })?;
    let handshake = inner.clone();
    std::thread::Builder::new()
        .name("acp-handshake".into())
        .spawn(move || handshake.handshake())?;
    Ok((Arc::new(Acp { inner }), rx))
}

impl Inner {
    fn name(&self) -> String {
        self.options.display_name()
    }

    fn write(&self, message: &Value) -> Result<()> {
        let mut stdin = self.stdin.lock();
        let stdin = stdin
            .as_mut()
            .ok_or_else(|| anyhow!("{} isn't running", self.name()))?;
        let mut line = serde_json::to_string(message)?;
        line.push('\n');
        stdin.write_all(line.as_bytes())?;
        stdin.flush()?;
        Ok(())
    }

    fn request(&self, method: &str, params: Value, callback: Callback) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.waiting.lock().insert(id, callback);
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if let Err(e) = self.write(&message)
            && let Some(callback) = self.waiting.lock().remove(&id)
        {
            callback(Err(e.to_string()));
        }
    }

    fn reply(&self, method: &str, params: Value) -> Reply {
        let (tx, rx) = oneshot::channel();
        self.request(
            method,
            params,
            Box::new(move |r| {
                let _ = tx.send(r);
            }),
        );
        rx
    }

    /// Waits for the answer (the handshake runs on its own thread).
    fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.request(
            method,
            params,
            Box::new(move |r| {
                let _ = tx.send(r);
            }),
        );
        rx.recv_timeout(timeout)
            .unwrap_or_else(|_| Err(format!("{method}: no answer")))
    }

    fn notify(&self, method: &str, params: Value) {
        let _ = self.write(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn respond(&self, id: &Value, result: Result<Value, (i64, String)>) {
        let message = match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
            }
        };
        let _ = self.write(&message);
    }

    fn send(&self, event: AgentEvent) {
        child::send(&self.tx, event);
    }

    fn handshake(self: Arc<Self>) {
        let init = self.call(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": true, "writeTextFile": true },
                    "terminal": false,
                },
                "clientInfo": { "name": "bellona", "title": "Bellona", "version": env!("CARGO_PKG_VERSION") },
            }),
            Duration::from_secs(60),
        );
        let init = match init {
            Ok(v) => v,
            Err(e) => {
                return self.fail(format!("{} didn't start an ACP session: {e}", self.name()));
            }
        };
        let caps = init
            .get("agentCapabilities")
            .cloned()
            .unwrap_or(Value::Null);
        let images = caps
            .pointer("/promptCapabilities/image")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let version = init
            .pointer("/agentInfo/version")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let cwd = self.options.cwd.to_string_lossy().into_owned();
        let session = self.call(
            "session/new",
            json!({ "cwd": cwd, "mcpServers": mcp_servers(self.options.mcp_config.as_deref()) }),
            Duration::from_secs(120),
        );
        let session = match session {
            Ok(v) => v,
            Err(e) => {
                let signed_out = e.to_lowercase().contains("auth");
                return self.fail(if signed_out {
                    format!(
                        "{} needs you to sign in. Sign in from a terminal, then reconnect. ({e})",
                        self.name()
                    )
                } else {
                    format!("{} didn't start a session: {e}", self.name())
                });
            }
        };
        let Some(id) = session.get("sessionId").and_then(Value::as_str) else {
            return self.fail(format!(
                "{} didn't say which session it started.",
                self.name()
            ));
        };
        let mode = session
            .pointer("/modes/currentModeId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let mut model = session
            .pointer("/models/currentModelId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let init_json = parse_acp_init_models(&session);
        let (queued, init_waiters, wanted_model) = {
            let mut state = self.state.lock();
            state.session = Some(id.to_string());
            state.images = images;
            state.default_model = (!model.is_empty()).then(|| model.clone());
            state.init_reply = Some(Ok(init_json.clone()));
            let waiters = std::mem::take(&mut state.init_waiters);
            let wanted = state
                .pending_model
                .take()
                .or_else(|| self.options.model.clone());
            (std::mem::take(&mut state.queued), waiters, wanted)
        };
        for waiter in init_waiters {
            let _ = waiter.send(Ok(init_json.clone()));
        }
        if let Some(wanted) =
            wanted_model.filter(|m| !m.is_empty() && m != "default" && m != &model)
            && self
                .call(
                    "session/set_model",
                    json!({ "sessionId": id, "modelId": wanted }),
                    Duration::from_secs(15),
                )
                .is_ok()
        {
            model = wanted;
        }
        self.send(AgentEvent::SessionStarted(Init {
            session_id: id.to_string(),
            model,
            cwd,
            permission_mode: mode,
            version,
            ..Init::default()
        }));
        for prompt in queued {
            self.prompt(prompt);
        }
    }

    fn fail(&self, message: String) {
        let waiters: Vec<_> = {
            let mut state = self.state.lock();
            state.failed = Some(message.clone());
            state.init_reply = Some(Err(message.clone()));
            std::mem::take(&mut state.init_waiters)
        };
        for waiter in waiters {
            let _ = waiter.send(Err(message.clone()));
        }
        child::notice(&self.tx, NoticeKind::Error, message);
        let _ = self.child.lock().kill();
    }

    fn prompt(self: &Arc<Self>, prompt: Vec<Value>) {
        let session = {
            let mut state = self.state.lock();
            state.turn += 1;
            state.started = Some(Instant::now());
            state.blocks = None;
            state.session.clone().unwrap_or_default()
        };
        let this = Arc::downgrade(self);
        self.request(
            "session/prompt",
            json!({ "sessionId": session, "prompt": prompt }),
            Box::new(move |result| {
                if let Some(this) = this.upgrade() {
                    this.turn_ended(result);
                }
            }),
        );
    }

    fn turn_ended(&self, result: Result<Value, String>) {
        let started = {
            let mut state = self.state.lock();
            if let Some(mut blocks) = state.blocks.take() {
                blocks.close(&self.tx);
            }
            state.started.take().unwrap_or_else(Instant::now)
        };
        let mut end = child::result(started, None);
        match result {
            Ok(v) => {
                let reason = v
                    .get("stopReason")
                    .and_then(Value::as_str)
                    .unwrap_or("end_turn");
                end.subtype = reason.to_string();
                let error = match reason {
                    "refusal" => Some(format!("{} declined to continue.", self.name())),
                    "max_tokens" => Some("Stopped: the reply hit its length limit.".to_string()),
                    "max_turn_requests" => Some("Stopped: the turn limit was reached.".to_string()),
                    _ => None,
                };
                end.is_error = error.is_some();
                end.result = error;
            }
            Err(e) => {
                end.is_error = true;
                end.subtype = "error_during_execution".into();
                end.result = Some(e);
            }
        }
        self.send(AgentEvent::TurnEnd(end));
    }

    fn receive(self: &Arc<Self>, message: Value) {
        let method = message.get("method").and_then(Value::as_str);
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match (method, message.get("id")) {
            (Some(method), Some(id)) => self.handle_request(id.clone(), method, params),
            (Some("session/update"), None) => {
                if let Some(update) = params.get("update") {
                    self.update(update);
                }
            }
            (Some(_), None) => {}
            (None, Some(id)) => {
                let Some(id) = id.as_u64() else { return };
                let Some(callback) = self.waiting.lock().remove(&id) else {
                    return;
                };
                let result = match message.get("error") {
                    Some(error) => {
                        let text = error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("error")
                            .to_string();
                        let detail = error.get("data").map(|d| match d {
                            Value::String(s) => s.clone(),
                            d => d.to_string(),
                        });
                        Err(match detail {
                            Some(d) if !d.is_empty() && d != "null" => format!("{text}: {d}"),
                            _ => text,
                        })
                    }
                    None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                callback(result);
            }
            (None, None) => {}
        }
    }

    fn handle_request(&self, id: Value, method: &str, params: Value) {
        match method {
            "session/request_permission" => self.ask_permission(id, &params),
            "fs/read_text_file" => {
                let path = params.get("path").and_then(Value::as_str).unwrap_or("");
                match std::fs::read_to_string(path) {
                    Ok(text) => {
                        let line = params.get("line").and_then(Value::as_u64);
                        let limit = params.get("limit").and_then(Value::as_u64);
                        let text = if line.is_some() || limit.is_some() {
                            let skip = line.unwrap_or(1).saturating_sub(1) as usize;
                            let take = limit.map_or(usize::MAX, |l| l as usize);
                            text.lines()
                                .skip(skip)
                                .take(take)
                                .collect::<Vec<_>>()
                                .join("\n")
                        } else {
                            text
                        };
                        self.respond(&id, Ok(json!({ "content": text })));
                    }
                    Err(e) => self.respond(&id, Err((-32002, format!("{path}: {e}")))),
                }
            }
            "fs/write_text_file" => {
                let path = params.get("path").and_then(Value::as_str).unwrap_or("");
                let content = params.get("content").and_then(Value::as_str).unwrap_or("");
                let written = std::path::Path::new(path)
                    .parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|_| std::fs::write(path, content));
                match written {
                    Ok(()) => self.respond(&id, Ok(Value::Null)),
                    Err(e) => self.respond(&id, Err((-32603, format!("{path}: {e}")))),
                }
            }
            _ => self.respond(&id, Err((-32601, format!("{method} isn't supported")))),
        }
    }

    /// Shows a tool call, or updates it if its name or input changed.
    fn show_tool(&self, state: &mut State, id: &str) {
        let Some(tool) = state.tools.get_mut(id) else {
            return;
        };
        let shown = tool.canonical();
        if tool.shown.as_ref() == Some(&shown) {
            return;
        }
        tool.shown = Some(shown.clone());
        if let Some(blocks) = state.blocks.as_mut() {
            blocks.close(&self.tx);
        }
        self.send(AgentEvent::Message {
            message_id: id.to_string(),
            model: None,
            blocks: vec![Block::ToolUse {
                id: id.to_string(),
                name: shown.0,
                input: shown.1,
            }],
            parent: None,
            error: None,
        });
    }

    fn finish_tool(&self, state: &mut State, id: &str) {
        let Some(tool) = state.tools.get_mut(id) else {
            return;
        };
        if tool.done || !matches!(tool.status.as_str(), "completed" | "failed") {
            return;
        }
        tool.done = true;
        self.send(AgentEvent::UserMessage {
            blocks: vec![UserBlock::ToolResult {
                tool_use_id: id.to_string(),
                content: tool.output(),
                is_error: tool.status == "failed",
                images: 0,
            }],
            parent: None,
            details: None,
            meta: false,
            uuid: None,
            replay: false,
        });
    }

    fn update(&self, update: &Value) {
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("");
        let mut state = self.state.lock();
        let turn = state.turn;
        match kind {
            "agent_message_chunk" | "agent_thought_chunk" => {
                let content = update.get("content").cloned().unwrap_or(Value::Null);
                let Some(text) = content.get("text").and_then(Value::as_str) else {
                    return;
                };
                let blocks = state
                    .blocks
                    .get_or_insert_with(|| Blocks::new(format!("acp-{turn}")));
                if kind == "agent_message_chunk" {
                    blocks.text(&self.tx, text);
                } else {
                    blocks.thinking(&self.tx, text);
                }
            }
            "tool_call" | "tool_call_update" => {
                let Some(id) = update.get("toolCallId").and_then(Value::as_str) else {
                    return;
                };
                let id = id.to_string();
                let tool = state.tools.entry(id.clone()).or_default();
                tool.merge(update);
                self.show_tool(&mut state, &id);
                self.finish_tool(&mut state, &id);
            }
            "plan" => {
                let todos: Vec<Value> = update
                    .get("entries")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|e| {
                        let text = e.get("content").and_then(Value::as_str).unwrap_or("");
                        json!({
                            "content": text,
                            "activeForm": text,
                            "status": e.get("status").and_then(Value::as_str).unwrap_or("pending"),
                        })
                    })
                    .collect();
                let id = format!("acp-plan-{turn}");
                let tool = state.tools.entry(id.clone()).or_default();
                tool.title = "Plan".into();
                let first = tool.shown.is_none();
                tool.shown = Some(("TodoWrite".into(), json!({ "todos": todos })));
                self.send(AgentEvent::Message {
                    message_id: id.clone(),
                    model: None,
                    blocks: vec![Block::ToolUse {
                        id: id.clone(),
                        name: "TodoWrite".into(),
                        input: json!({ "todos": todos }),
                    }],
                    parent: None,
                    error: None,
                });
                if first {
                    self.send(AgentEvent::UserMessage {
                        blocks: vec![UserBlock::ToolResult {
                            tool_use_id: id,
                            content: String::new(),
                            is_error: false,
                            images: 0,
                        }],
                        parent: None,
                        details: None,
                        meta: false,
                        uuid: None,
                        replay: false,
                    });
                }
            }
            "available_commands_update" => {
                let commands = update
                    .get("availableCommands")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|c| SlashCommand {
                        name: c
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        description: c
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        argument_hint: c
                            .pointer("/input/hint")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    })
                    .filter(|c| !c.name.is_empty())
                    .collect();
                self.send(AgentEvent::Commands(commands));
            }
            "current_mode_update" => {
                let mode = update.get("currentModeId").and_then(Value::as_str);
                self.send(AgentEvent::Status {
                    status: None,
                    permission_mode: mode.map(str::to_string),
                });
            }
            _ => {}
        }
    }

    fn ask_permission(&self, id: Value, params: &Value) {
        let call = params.get("toolCall").cloned().unwrap_or(Value::Null);
        let options: Vec<Value> = params
            .get("options")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let tool_id = call
            .get("toolCallId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let request_id = id.to_string();
        let mut state = self.state.lock();
        let (name, input, title) = {
            let tool = state.tools.entry(tool_id.clone()).or_default();
            tool.merge(&call);
            let (name, input) = tool.canonical();
            (name, input, tool.title.clone())
        };
        self.show_tool(&mut state, &tool_id);
        let always = options
            .iter()
            .find(|o| o.get("kind").and_then(Value::as_str) == Some("allow_always"))
            .and_then(|o| o.get("optionId"))
            .map(|id| json!({ "acp_option": id }));
        state.permissions.insert(request_id.clone(), (id, options));
        drop(state);
        self.send(AgentEvent::Permission {
            request_id,
            request: PermissionRequest {
                tool_name: name,
                display_name: None,
                input,
                description: (!title.is_empty()).then_some(title),
                suggestions: always.into_iter().collect(),
                tool_use_id: (!tool_id.is_empty()).then_some(tool_id),
                reason: None,
            },
        });
    }
}

/// Extracts the ACP `session/new` model list into the `initialize` JSON format expected by `ChatView`.
fn parse_acp_init_models(session: &Value) -> Value {
    let current_model = session
        .pointer("/models/currentModelId")
        .and_then(Value::as_str)
        .unwrap_or("");
    let efforts: Vec<String> = session
        .get("configOptions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|opt| {
            opt.get("category").and_then(Value::as_str) == Some("thought_level")
                || opt.get("id").and_then(Value::as_str) == Some("thought_level")
        })
        .and_then(|opt| opt.get("options"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|o| o.get("value").and_then(Value::as_str).map(str::to_string))
        .collect();

    let mut raw_models: Vec<(String, String, String)> = session
        .pointer("/models/availableModels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m.get("modelId").and_then(Value::as_str)?.trim().to_string();
            if id.is_empty() {
                return None;
            }
            let name = m
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let desc = m
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Some((id, name, desc))
        })
        .collect();

    if raw_models.is_empty() {
        raw_models = session
            .get("configOptions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|opt| {
                opt.get("category").and_then(Value::as_str) == Some("model")
                    || opt.get("id").and_then(Value::as_str) == Some("model")
            })
            .and_then(|opt| opt.get("options"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|o| {
                let id = o.get("value").and_then(Value::as_str)?.trim().to_string();
                if id.is_empty() {
                    return None;
                }
                let name = o
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(&id)
                    .to_string();
                let desc = o
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                Some((id, name, desc))
            })
            .collect();
    }

    if raw_models.is_empty() {
        return json!({});
    }

    let current_name = raw_models
        .iter()
        .find(|(id, _, _)| id == current_model)
        .map(|(_, name, _)| name.as_str())
        .unwrap_or("");
    let default_desc = if current_name.is_empty() {
        "Agent default".to_string()
    } else {
        format!("{current_name} · Agent default")
    };

    let mut out = Vec::with_capacity(raw_models.len() + 1);
    out.push(json!({
        "value": "default",
        "displayName": "Default (recommended)",
        "description": default_desc,
        "resolvedModel": (!current_model.is_empty()).then_some(current_model),
        "supportedEffortLevels": efforts,
    }));
    for (id, name, desc) in raw_models {
        out.push(json!({
            "value": id,
            "displayName": name,
            "description": desc,
            "resolvedModel": id,
            "supportedEffortLevels": efforts,
        }));
    }
    json!({ "models": out })
}

/// The host's MCP servers (`--mcp-config` JSON: `{"mcpServers": {name: {command, args,
/// env}}}`) as ACP's list of stdio servers.
fn mcp_servers(config: Option<&str>) -> Value {
    let Some(config) = config.and_then(|c| serde_json::from_str::<Value>(c).ok()) else {
        return json!([]);
    };
    let servers = config
        .get("mcpServers")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(name, s)| {
            let command = s.get("command")?.as_str()?;
            let env: Vec<Value> = s
                .get("env")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .map(|(k, v)| json!({ "name": k, "value": v.as_str().unwrap_or("") }))
                .collect();
            Some(json!({
                "name": name,
                "command": command,
                "args": s.get("args").cloned().unwrap_or_else(|| json!([])),
                "env": env,
            }))
        })
        .collect();
    Value::Array(servers)
}

/// The option an answer picks.
fn pick_option(options: &[Value], answer: &PermissionAnswer) -> Option<Value> {
    let (kind, requested_id) = match answer {
        PermissionAnswer::Allow { remember, .. } if !remember.is_empty() => {
            let id = remember
                .iter()
                .find_map(|r| r.get("acp_option")?.as_str())?;
            ("allow_always", Some(id))
        }
        PermissionAnswer::Allow { .. } => ("allow_once", None),
        PermissionAnswer::Deny { .. } => ("reject_once", None),
    };
    options.iter().find_map(|option| {
        let id = option.get("optionId")?.as_str()?;
        (option.get("kind")?.as_str()? == kind && requested_id.is_none_or(|wanted| wanted == id))
            .then(|| Value::from(id))
    })
}

fn permission_response(
    options: &[Value],
    answer: &PermissionAnswer,
) -> (Value, super::PermissionOutcome) {
    use super::PermissionOutcome;
    match pick_option(options, answer) {
        Some(id) => (
            json!({"outcome": {"outcome": "selected", "optionId": id}}),
            PermissionOutcome::selected(answer),
        ),
        None => (
            json!({"outcome": {"outcome": "cancelled"}}),
            PermissionOutcome::Cancelled,
        ),
    }
}

impl Agent for Acp {
    fn initialize(&self) -> Reply {
        let mut state = self.inner.state.lock();
        if let Some(reply) = &state.init_reply {
            return reply_now(reply.clone());
        }
        let (tx, rx) = oneshot::channel();
        state.init_waiters.push(tx);
        rx
    }

    fn send_user(&self, text: &str, images: &[ImageData]) -> Result<()> {
        let inner = &self.inner;
        let mut prompt = Vec::new();
        let mut state = inner.state.lock();
        if let Some(failed) = &state.failed {
            return Err(anyhow!("{failed}"));
        }
        if !images.is_empty() {
            if state.images || state.session.is_none() {
                prompt.extend(
                    images.iter().map(
                        |i| json!({"type": "image", "mimeType": i.media_type, "data": i.data}),
                    ),
                );
            } else {
                child::notice(
                    &inner.tx,
                    NoticeKind::Warning,
                    format!("{} doesn't take images: sent the text only.", inner.name()),
                );
            }
        }
        if !text.is_empty() {
            prompt.push(json!({"type": "text", "text": text}));
        }
        if state.session.is_none() {
            state.queued.push(prompt);
            return Ok(());
        }
        drop(state);
        inner.prompt(prompt);
        Ok(())
    }

    fn interrupt(&self) -> Reply {
        let inner = &self.inner;
        let (session, waiting) = {
            let mut state = inner.state.lock();
            let waiting: Vec<(String, Value)> = state
                .permissions
                .drain()
                .map(|(rid, (id, _))| (rid, id))
                .collect();
            (state.session.clone(), waiting)
        };
        // Questions still open are answered "cancelled", as the protocol asks.
        for (request_id, id) in waiting {
            inner.respond(&id, Ok(json!({"outcome": {"outcome": "cancelled"}})));
            inner.send(AgentEvent::PermissionCancelled { request_id });
        }
        if let Some(session) = session {
            inner.notify("session/cancel", json!({ "sessionId": session }));
        }
        reply_now(Ok(Value::Null))
    }

    fn answer(&self, request_id: &str, answer: &PermissionAnswer) -> Result<()> {
        self.answer_with_outcome(request_id, answer).map(|_| ())
    }

    fn answer_with_outcome(
        &self,
        request_id: &str,
        answer: &PermissionAnswer,
    ) -> Result<super::PermissionOutcome> {
        let inner = &self.inner;
        let Some((id, options)) = inner.state.lock().permissions.remove(request_id) else {
            return Err(anyhow!("That question was already answered"));
        };
        let (response, outcome) = permission_response(&options, answer);
        inner.write(&json!({"jsonrpc": "2.0", "id": id, "result": response}))?;
        if let PermissionAnswer::Deny {
            interrupt: true, ..
        } = answer
        {
            drop(self.interrupt());
        }
        Ok(outcome)
    }

    fn set_permission_mode(&self, mode: &str) -> Reply {
        let session = self.inner.state.lock().session.clone();
        match session {
            Some(session) => self.inner.reply(
                "session/set_mode",
                json!({ "sessionId": session, "modeId": mode }),
            ),
            None => reply_now(Err("The session hasn't started yet".into())),
        }
    }

    fn set_model(&self, model: &str) -> Reply {
        let mut state = self.inner.state.lock();
        if let Some(session) = state.session.clone() {
            let target = if model == "default" {
                state.default_model.clone().unwrap_or_default()
            } else {
                model.to_string()
            };
            drop(state);
            if target.is_empty() {
                reply_now(Ok(Value::Null))
            } else {
                self.inner.reply(
                    "session/set_model",
                    json!({ "sessionId": session, "modelId": target }),
                )
            }
        } else {
            state.pending_model = Some(model.to_string());
            reply_now(Ok(Value::Null))
        }
    }

    fn kill(&self) {
        self.inner.stdin.lock().take();
        let _ = self.inner.child.lock().kill();
    }
}

impl Drop for Acp {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_tool_calls_to_chat_tools() {
        let mut t = Tool::default();
        t.merge(&json!({"title": "Run tests", "kind": "execute", "rawInput": {"command": ["cargo", "test"]}}));
        assert_eq!(
            t.canonical(),
            ("Bash".into(), json!({"command": "cargo test"}))
        );

        let mut t = Tool::default();
        t.merge(&json!({"title": "Edit main.rs", "kind": "edit", "content": [{"type": "diff", "path": "/p/main.rs", "oldText": "a", "newText": "b"}]}));
        assert_eq!(
            t.canonical(),
            (
                "Edit".into(),
                json!({"file_path": "/p/main.rs", "old_string": "a", "new_string": "b"})
            )
        );

        let mut t = Tool::default();
        t.merge(&json!({"kind": "edit", "content": [{"type": "diff", "path": "/p/new.rs", "newText": "fn main() {}"}]}));
        assert_eq!(t.canonical().0, "Write");

        let mut t = Tool::default();
        t.merge(&json!({"title": "Read file", "kind": "read", "locations": [{"path": "/p/a.rs"}]}));
        assert_eq!(
            t.canonical(),
            ("Read".into(), json!({"file_path": "/p/a.rs"}))
        );

        let mut t = Tool::default();
        t.merge(&json!({"title": "Thinking about it", "kind": "think"}));
        assert_eq!(t.canonical(), ("Thinking about it".into(), json!({})));

        t.merge(&json!({"status": "completed", "content": [{"type": "content", "content": {"type": "text", "text": "ok"}}]}));
        assert_eq!(t.output(), "ok");
    }

    #[test]
    fn picks_permission_options() {
        let options = vec![
            json!({"optionId": "a1", "name": "Allow", "kind": "allow_once"}),
            json!({"optionId": "a2", "name": "Always", "kind": "allow_always"}),
            json!({"optionId": "r1", "name": "Reject", "kind": "reject_once"}),
        ];
        let allow = PermissionAnswer::Allow {
            input: Value::Null,
            remember: vec![],
        };
        assert_eq!(pick_option(&options, &allow), Some(json!("a1")));
        let always = PermissionAnswer::Allow {
            input: Value::Null,
            remember: vec![json!({"acp_option": "a2"})],
        };
        assert_eq!(pick_option(&options, &always), Some(json!("a2")));
        let deny = PermissionAnswer::Deny {
            message: String::new(),
            interrupt: false,
        };
        assert_eq!(pick_option(&options, &deny), Some(json!("r1")));

        let persistent_only = vec![
            json!({"optionId": "a2", "kind": "allow_always"}),
            json!({"optionId": "r2", "kind": "reject_always"}),
        ];
        assert_eq!(pick_option(&persistent_only, &allow), None);
        assert_eq!(pick_option(&persistent_only, &deny), None);
        assert_eq!(pick_option(&persistent_only, &always), Some(json!("a2")));

        // A remembered ID must still be an offered persistent approval.
        for id in ["missing", "a1", "r1"] {
            let stale = PermissionAnswer::Allow {
                input: Value::Null,
                remember: vec![json!({"acp_option": id})],
            };
            assert_eq!(pick_option(&options, &stale), None);
        }
    }

    #[test]
    fn unsupported_scope_cancels_the_request_in_the_protocol_and_transcript() {
        use crate::{Entry, ToolState, Transcript, protocol::parse_line};
        let options = [json!({"optionId":"always", "kind":"allow_always"})];
        let answer = PermissionAnswer::Allow {
            input: Value::Null,
            remember: Vec::new(),
        };
        let (wire, outcome) = permission_response(&options, &answer);
        assert_eq!(wire, json!({"outcome":{"outcome":"cancelled"}}));

        let mut transcript = Transcript::new();
        for event in include_str!("../../tests/fixtures/denied.jsonl")
            .lines()
            .filter_map(parse_line)
        {
            transcript.apply(event);
        }
        let request_id = transcript.pending()[0].request_id.clone();
        transcript.record_permission_outcome(&request_id, outcome);
        assert!(transcript.pending().is_empty());
        let Entry::Tool(tool) = &transcript.entries()[0] else {
            panic!("expected tool call")
        };
        assert_eq!(tool.state, ToolState::Interrupted);
    }

    #[test]
    fn passes_mcp_servers() {
        let config = r#"{"mcpServers":{"bellona":{"command":"/bin/bellona","args":["--mcp-bridge","/s"],"env":{"A":"1"}}}}"#;
        assert_eq!(
            mcp_servers(Some(config)),
            json!([{"name": "bellona", "command": "/bin/bellona", "args": ["--mcp-bridge", "/s"], "env": [{"name": "A", "value": "1"}]}])
        );
    }

    #[test]
    fn extracts_acp_available_models_and_thinking_levels() {
        let session = json!({
            "sessionId": "s1",
            "models": {
                "currentModelId": "gemini-4-neon-high",
                "availableModels": [
                    { "modelId": "gemini-4-neon-high", "name": "Gemini Neon (High)" },
                    { "modelId": "claude-sonnet-5-5-high", "name": "Claude Sonnet 5.5 (High)" }
                ]
            },
            "configOptions": [
                {
                    "id": "thought_level",
                    "category": "thought_level",
                    "options": [
                        { "value": "low", "name": "Low" },
                        { "value": "high", "name": "High" }
                    ]
                }
            ]
        });
        let init = parse_acp_init_models(&session);
        let models = init.get("models").and_then(Value::as_array).unwrap();
        assert_eq!(models.len(), 3);
        assert_eq!(models[0]["value"], "default");
        assert_eq!(models[0]["resolvedModel"], "gemini-4-neon-high");
        assert_eq!(
            models[0]["description"],
            "Gemini Neon (High) · Agent default"
        );
        assert_eq!(models[1]["value"], "gemini-4-neon-high");
        assert_eq!(models[2]["value"], "claude-sonnet-5-5-high");
        assert_eq!(models[1]["supportedEffortLevels"], json!(["low", "high"]));
    }
}
