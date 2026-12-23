use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::broker::CoreEngine;
use crate::hierarchy::{Domain, HierarchyEvent};
use crate::state::{DependencyContractRecord, WorkerTimelineRecord};

#[derive(Debug, Clone, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: Option<Value>,
    pub method: String,
    pub params: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: &'static str,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Value>,
}

/// Built-in Rust MCP Server (JSON-RPC 2.0 over stdio) exposing Bellona's
/// hierarchical coordination tools to Claude Code, Codex CLI, Gemini CLI, and NativeRust Workers.
pub struct McpServer {
    engine: Arc<CoreEngine>,
    browser_dispatch: Option<browser_core::agent::Dispatch>,
    terminal_dispatch: Option<terminal_core::agent::Dispatch>,
    ide_dispatch: Option<ide_core::agent::Dispatch>,
    orchestrator_dispatch: Option<orchestrator_core::agent::Dispatch>,
    instructions: Option<String>,
    for_workers: bool,
}

/// The worker on the other end of a connection to a workers' socket, as its bridge
/// announced it (see [`worker_hello`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkerScope {
    pub task_id: String,
    pub domain: String,
}

/// The notification a worker's bridge sends first, naming the worker.
pub const WORKER_HELLO: &str = "bellona/worker";

/// The line a worker's bridge sends before anything else.
pub fn worker_hello(scope: &WorkerScope) -> String {
    json!({
        "jsonrpc": "2.0",
        "method": WORKER_HELLO,
        "params": { "task_id": scope.task_id, "domain": scope.domain },
    })
    .to_string()
}

/// The notification a bridge may send first, naming who is on the other end
/// ("Chat · Claude Code"), so what they do in the browser can say so.
pub const CALLER_HELLO: &str = "bellona/caller";

/// The line a bridge sends to name its caller.
pub fn caller_hello(name: &str) -> String {
    json!({ "jsonrpc": "2.0", "method": CALLER_HELLO, "params": { "name": name } }).to_string()
}

/// The notification a bridge sends first when its caller may only read: the
/// orchestrator's and coordinators' answers. Such a connection sees only the Command
/// Center's read-only tools.
pub const READ_ONLY_HELLO: &str = "bellona/read-only";

/// The line a read-only bridge sends before anything else.
pub fn read_only_hello() -> String {
    json!({ "jsonrpc": "2.0", "method": READ_ONLY_HELLO }).to_string()
}

fn is_read_only_hello(line: &str) -> bool {
    serde_json::from_str::<Value>(line.trim()).is_ok_and(|v| {
        v.get("method").and_then(Value::as_str) == Some(READ_ONLY_HELLO) && v.get("id").is_none()
    })
}

/// What a read-only caller is told when it connects.
const READ_ONLY_INSTRUCTIONS: &str = "Bellona's Command Center, read only: what waits on the \
user (list_needs), how a quest is going (quest_status), the coordinators (list_coordinators, \
coordinator_brief) and where workers can run (list_environments). You can't change anything \
here: say what you found, and for changes tell the user to ask for them as a task.";

fn read_caller_hello(line: &str) -> Option<String> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    if v.get("method")?.as_str()? != CALLER_HELLO || v.get("id").is_some() {
        return None;
    }
    let name = v.get("params")?.get("name")?.as_str()?.trim();
    (!name.is_empty()).then(|| name.chars().take(80).collect())
}

/// The client's own name from an `initialize` request (`"claude-code"`), for callers
/// whose bridge didn't name them.
fn client_name(line: &str) -> Option<String> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    if v.get("method")?.as_str()? != "initialize" {
        return None;
    }
    let name = v.pointer("/params/clientInfo/name")?.as_str()?.trim();
    (!name.is_empty()).then(|| name.chars().take(80).collect())
}

/// A client's name as people know it (`"claude-code"` → `"Claude Code"`).
fn client_display(client: &str) -> String {
    match client {
        "claude-code" => "Claude Code".into(),
        "codex-mcp-client" | "codex" => "Codex".into(),
        "gemini-cli-mcp-client" | "gemini-cli" => "Gemini".into(),
        other => other
            .split(['-', '_'])
            .filter(|w| !w.is_empty() && *w != "mcp" && *w != "client")
            .map(|w| {
                let mut c = w.chars();
                c.next()
                    .map(|f| f.to_uppercase().chain(c).collect::<String>())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// "Chat · Claude Code": the bridge's name for the caller and its client's.
fn caller_name(label: Option<&str>, client: Option<&str>) -> Option<String> {
    let client = client.map(client_display).filter(|c| !c.is_empty());
    match (label, client) {
        (Some(l), Some(c)) => Some(format!("{l} · {c}")),
        (Some(l), None) => Some(l.to_string()),
        (None, c) => c,
    }
}

fn read_worker_hello(line: &str) -> Option<WorkerScope> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    if v.get("method")?.as_str()? != WORKER_HELLO || v.get("id").is_some() {
        return None;
    }
    let p = v.get("params")?;
    Some(WorkerScope {
        task_id: p.get("task_id")?.as_str()?.to_string(),
        domain: p
            .get("domain")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}

/// Bellona's own tools a worker may call; its task and area are filled in.
const WORKER_TOOLS: &[&str] = &[
    "bellona_heartbeat",
    "bellona_submit_evidence",
    "bellona_request_lease",
    "bellona_request_dependency",
    "bellona_ask_decision",
];

/// What a worker is told when it connects.
fn worker_instructions(scope: Option<&WorkerScope>) -> String {
    let who = match scope {
        Some(s) if !s.domain.is_empty() => format!("task {} in the {} area", s.task_id, s.domain),
        Some(s) => format!("task {}", s.task_id),
        None => "a task".to_string(),
    };
    format!(
        "You're a Bellona worker on {who}. You work in your own git worktree, and Bellona \
reviews and merges what you change there: use your own file and shell tools for code. \
These tools report to the user's Command Center; your task and area are filled in for you.\n\
- bellona_heartbeat: a one-line progress update at each milestone.\n\
- bellona_submit_evidence: once you've run the tests or checks, whether they passed and what you ran.\n\
- bellona_request_lease: before you must change a file outside your area.\n\
- bellona_request_dependency: when another area has to change something for you.\n\
- bellona_ask_decision: when only the user can choose, instead of guessing; when you need \
them to do something you can't (sign in somewhere, run a command on their machine, look at \
something); and when your checks failed and you can't fix it. Don't only say it in your \
reply: ask, saying exactly what they need to do. The question goes to their Inbox; end your turn saying what you're waiting for, and their answer comes \
back as your next message."
    )
}

/// What a worker is told once its question is in the Inbox.
const WORKER_ASKED: &str = "Your question is in the user's Inbox. End your turn now, saying \
what you're waiting for. Their answer comes back as your next message, and you continue \
from there.";

impl McpServer {
    pub fn new(engine: Arc<CoreEngine>) -> Self {
        Self {
            engine,
            browser_dispatch: None,
            terminal_dispatch: None,
            ide_dispatch: None,
            orchestrator_dispatch: None,
            instructions: None,
            for_workers: false,
        }
    }

    /// Serves workers instead of the user's own agents: each connection is one worker
    /// (named by its bridge's [`worker_hello`]) and gets only the browser and Bellona's
    /// reporting tools. The IDE's and terminal's tools stay out: they act on the user's
    /// checkout and terminals, outside the worker's worktree.
    pub fn for_workers(mut self) -> Self {
        self.for_workers = true;
        self
    }

    /// Guidance every agent gets when it connects (MCP `instructions`), such as how to use
    /// the browser.
    pub fn with_instructions(mut self, instructions: impl Into<String>) -> Self {
        let instructions = instructions.into();
        self.instructions = (!instructions.trim().is_empty()).then_some(instructions);
        self
    }

    pub fn with_browser_dispatch(mut self, dispatch: browser_core::agent::Dispatch) -> Self {
        self.browser_dispatch = Some(dispatch);
        self
    }

    pub fn with_terminal_dispatch(mut self, dispatch: terminal_core::agent::Dispatch) -> Self {
        self.terminal_dispatch = Some(dispatch);
        self
    }

    /// The IDE's tools (`list_projects`, `read_file`, `search`, `get_diagnostics`, `hover`,
    /// `find_definition`, `open_file`, `edit_file`, `write_file`, `save_file`). The IDE
    /// applies its own permission setting: edits can wait for the user to allow them.
    pub fn with_ide_dispatch(mut self, dispatch: ide_core::agent::Dispatch) -> Self {
        self.ide_dispatch = Some(dispatch);
        self
    }

    /// The Command Center's tools: `list_needs`, `quest_status`, `coordinator_brief` (read
    /// only) and `create_coordinator`. Never on the workers' server.
    pub fn with_orchestrator_dispatch(
        mut self,
        dispatch: orchestrator_core::agent::Dispatch,
    ) -> Self {
        self.orchestrator_dispatch = Some(dispatch);
        self
    }

    /// Parse and process a single newline-delimited JSON-RPC 2.0 line.
    /// Returns `None` for JSON-RPC notifications (requests without an `id`).
    pub fn handle_line(&self, line: &str) -> Option<String> {
        self.handle_line_as(line, None)
    }

    /// [`Self::handle_line`] for a connection from `worker`.
    pub fn handle_line_as(&self, line: &str, worker: Option<&WorkerScope>) -> Option<String> {
        self.handle_line_from(line, worker, None)
    }

    /// [`Self::handle_line_from`] for a caller that may only read (see
    /// [`READ_ONLY_HELLO`]): it lists and calls only the Command Center's read-only tools.
    pub fn handle_line_read_only(&self, line: &str, caller: Option<&str>) -> Option<String> {
        use orchestrator_core::agent::READ_ONLY_TOOLS;
        let req: JsonRpcRequest = match serde_json::from_str(line.trim()) {
            Ok(r) => r,
            Err(_) => return self.handle_line_from(line, None, caller),
        };
        req.id.as_ref()?;
        let id = req.id.clone().unwrap_or(Value::Null);
        let mut resp = match req.method.as_str() {
            "tools/call" => {
                let name = req
                    .params
                    .as_ref()
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !READ_ONLY_TOOLS.contains(&name) || self.orchestrator_dispatch.is_none() {
                    JsonRpcResponse {
                        jsonrpc: "2.0",
                        id,
                        result: Some(tool_error(format!(
                            "{name} isn't available here: this connection only reads. Tell \
                             the user to ask for the change as a task."
                        ))),
                        error: None,
                    }
                } else {
                    self.handle_request_from(&req, None, caller)
                }
            }
            _ => self.handle_request_from(&req, None, caller),
        };
        if let Some(result) = resp.result.as_mut() {
            match req.method.as_str() {
                "initialize" => result["instructions"] = json!(READ_ONLY_INSTRUCTIONS),
                "tools/list" => {
                    if let Some(tools) = result.get_mut("tools").and_then(Value::as_array_mut) {
                        tools.retain(|t| {
                            t["name"]
                                .as_str()
                                .is_some_and(|n| READ_ONLY_TOOLS.contains(&n))
                        });
                    }
                }
                _ => {}
            }
        }
        serde_json::to_string(&resp).ok()
    }

    /// Whether `worker` is a setup coordinator's: it gets the Command Center's tools that
    /// change Bellona's setup ([`orchestrator_core::agent::SETUP_TOOLS`]).
    fn setup_worker(&self, worker: Option<&WorkerScope>) -> bool {
        self.orchestrator_dispatch.is_some()
            && worker.is_some_and(|w| orchestrator_core::coordinators::is_setup_id(&w.domain))
    }

    /// [`Self::handle_line_as`], naming the caller (see [`CALLER_HELLO`]).
    pub fn handle_line_from(
        &self,
        line: &str,
        worker: Option<&WorkerScope>,
        caller: Option<&str>,
    ) -> Option<String> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }
        let req: JsonRpcRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(e) => {
                let err_resp = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(json!({ "code": -32700, "message": format!("Parse error: {e}") })),
                };
                return serde_json::to_string(&err_resp).ok();
            }
        };

        // JSON-RPC notifications have no `id` and expect no response.
        req.id.as_ref()?;

        let resp = self.handle_request_from(&req, worker, caller);
        serde_json::to_string(&resp).ok()
    }

    pub fn handle_request(&self, req: &JsonRpcRequest) -> JsonRpcResponse {
        self.handle_request_as(req, None)
    }

    /// [`Self::handle_request`] for a connection from `worker`. On a workers' socket
    /// ([`Self::for_workers`]) the tools are the worker's.
    pub fn handle_request_as(
        &self,
        req: &JsonRpcRequest,
        worker: Option<&WorkerScope>,
    ) -> JsonRpcResponse {
        self.handle_request_from(req, worker, None)
    }

    /// [`Self::handle_request_as`], naming the caller (see [`CALLER_HELLO`]).
    pub fn handle_request_from(
        &self,
        req: &JsonRpcRequest,
        worker: Option<&WorkerScope>,
        caller: Option<&str>,
    ) -> JsonRpcResponse {
        if self.for_workers {
            return self.handle_worker_request(req, worker, caller);
        }
        let id = req.id.clone().unwrap_or(Value::Null);
        match req.method.as_str() {
            "initialize" => {
                let mut result = json!({
                    "protocolVersion": "2024-11-05",
                    "serverInfo": { "name": "bellona-mcp", "version": "0.1.0" },
                    "capabilities": { "tools": {} }
                });
                if let Some(text) = &self.instructions {
                    result["instructions"] = json!(text);
                }
                JsonRpcResponse {
                    jsonrpc: "2.0",
                    id,
                    result: Some(result),
                    error: None,
                }
            }
            "tools/list" => {
                let mut tools = vec![
                    json!({
                        "name": "bellona_heartbeat",
                        "description": "Report live progress from a Worker up to its Coordinator.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "task_id": { "type": "string" },
                                "summary": { "type": "string" }
                            },
                            "required": ["task_id", "summary"]
                        }
                    }),
                    json!({
                        "name": "bellona_request_dependency",
                        "description": "Raise a cross-domain DependencyRequest through the Coordinator RPC broker.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "source_domain": { "type": "string" },
                                "target_domain": { "type": "string" },
                                "reason": { "type": "string" }
                            },
                            "required": ["source_domain", "target_domain", "reason"]
                        }
                    }),
                    json!({
                        "name": "bellona_propose_contract",
                        "description": "Propose an interface diff for a pending cross-coordinator DependencyRequest.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "contract_id": { "type": "string" },
                                "interface_diff": { "type": "string" }
                            },
                            "required": ["contract_id", "interface_diff"]
                        }
                    }),
                    json!({
                        "name": "bellona_approve_contract",
                        "description": "Approve or reject a proposed cross-coordinator DependencyContract.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "contract_id": { "type": "string" },
                                "approved": { "type": "boolean" }
                            },
                            "required": ["contract_id", "approved"]
                        }
                    }),
                    json!({
                        "name": "bellona_request_lease",
                        "description": "Request a temporary path-scoped write lease for a protected root/shared file.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "task_id": { "type": "string" },
                                "path_pattern": { "type": "string" }
                            },
                            "required": ["task_id", "path_pattern"]
                        }
                    }),
                    json!({
                        "name": "bellona_submit_evidence",
                        "description": "Submit verification results for an Evidence Card.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "task_id": { "type": "string" },
                                "tests_passed": { "type": "boolean" },
                                "summary": { "type": "string" }
                            },
                            "required": ["task_id", "tests_passed", "summary"]
                        }
                    }),
                    json!({
                        "name": "bellona_ask_decision",
                        "description": "Pause on ambiguity and surface a structured DecisionGate question (free-text or multiple-choice) to the user or Coordinator.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "task_id": { "type": "string" },
                                "domain": { "type": "string" },
                                "question": { "type": "string" },
                                "options": { "type": "array", "items": { "type": "string" } }
                            },
                            "required": ["task_id", "domain", "question"]
                        }
                    }),
                ];
                // Each crate lists its tools as `{ "tools": [...] }`.
                tools.extend(listed(browser_core::agent::tools::list()));
                tools.extend(listed(ide_core::agent::tools::list()));
                tools.extend(listed(terminal_core::agent::tools::list()));
                if self.orchestrator_dispatch.is_some() {
                    tools.extend(listed(orchestrator_core::agent::tools::list()));
                }
                // `wait_for` is both the browser's and the terminal's: list it once (a call
                // with a `terminal` argument goes to the terminal).
                let mut seen = std::collections::HashSet::new();
                tools.retain(|t| seen.insert(t["name"].as_str().unwrap_or_default().to_string()));
                JsonRpcResponse {
                    jsonrpc: "2.0",
                    id,
                    result: Some(json!({ "tools": tools })),
                    error: None,
                }
            }
            "tools/call" => self.handle_tool_call(id, req.params.as_ref(), caller),
            other => JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: None,
                error: Some(
                    json!({ "code": -32601, "message": format!("Method not found: {other}") }),
                ),
            },
        }
    }

    fn handle_worker_request(
        &self,
        req: &JsonRpcRequest,
        worker: Option<&WorkerScope>,
        caller: Option<&str>,
    ) -> JsonRpcResponse {
        let id = req.id.clone().unwrap_or(Value::Null);
        let ok = |result: Value| JsonRpcResponse {
            jsonrpc: "2.0",
            id: id.clone(),
            result: Some(result),
            error: None,
        };
        match req.method.as_str() {
            "initialize" => {
                let mut text = worker_instructions(worker);
                if self.browser_dispatch.is_some()
                    && let Some(guide) = &self.instructions
                {
                    text.push_str("\n\n");
                    text.push_str(guide);
                }
                ok(json!({
                    "protocolVersion": "2024-11-05",
                    "serverInfo": { "name": "bellona-mcp", "version": "0.1.0" },
                    "capabilities": { "tools": {} },
                    "instructions": text,
                }))
            }
            "tools/list" => {
                // The user's own tool list, filtered.
                let all = McpServer::new(self.engine.clone()).handle_request(req);
                let browser = self.browser_tool_names();
                let tools: Vec<Value> = all
                    .result
                    .and_then(|r| r.get("tools").cloned())
                    .and_then(|t| t.as_array().cloned())
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|mut t| {
                        let name = t["name"].as_str()?.to_string();
                        if WORKER_TOOLS.contains(&name.as_str()) {
                            // Filled in from the connection: not the worker's to give.
                            if let Some(req) = t["inputSchema"]["required"].as_array_mut() {
                                req.retain(|r| {
                                    !matches!(
                                        r.as_str(),
                                        Some("task_id" | "domain" | "source_domain")
                                    )
                                });
                            }
                            if let Some(props) = t["inputSchema"]["properties"].as_object_mut() {
                                props.remove("task_id");
                            }
                            Some(t)
                        } else if browser.contains(&name) {
                            Some(t)
                        } else {
                            None
                        }
                    })
                    .collect();
                let mut tools = tools;
                if self.setup_worker(worker) {
                    tools.extend(
                        listed(orchestrator_core::agent::tools::list())
                            .into_iter()
                            .filter(|t| {
                                t["name"].as_str().is_some_and(|n| {
                                    orchestrator_core::agent::SETUP_TOOLS.contains(&n)
                                })
                            }),
                    );
                }
                ok(json!({ "tools": tools }))
            }
            "tools/call" => {
                let name = req
                    .params
                    .as_ref()
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let browser_tool = self.browser_tool_names().iter().any(|t| t == name);
                if self.setup_worker(worker)
                    && orchestrator_core::agent::SETUP_TOOLS.contains(&name)
                {
                    return self.handle_tool_call(id, req.params.as_ref(), caller);
                }
                if !WORKER_TOOLS.contains(&name) && !browser_tool {
                    return ok(tool_error(format!(
                        "{name} isn't available to workers. Use your own file and shell tools \
                         in your worktree."
                    )));
                }
                let mut params = req.params.clone().unwrap_or_else(|| json!({}));
                if WORKER_TOOLS.contains(&name) {
                    let Some(worker) = worker else {
                        return ok(tool_error(
                            "This connection didn't say which worker it is. Connect through \
                             Bellona's worker bridge.",
                        ));
                    };
                    let args = &mut params["arguments"];
                    if !args.is_object() {
                        *args = json!({});
                    }
                    args["task_id"] = json!(worker.task_id);
                    for key in ["domain", "source_domain"] {
                        if args
                            .get(key)
                            .and_then(Value::as_str)
                            .is_none_or(str::is_empty)
                        {
                            args[key] = json!(worker.domain);
                        }
                    }
                    // A worker's question pauses it: the answer comes back as its next message.
                    if name == "bellona_ask_decision" {
                        let question = args
                            .get("question")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        if question.is_empty() {
                            return ok(tool_error("Ask something: `question` is empty."));
                        }
                        let options: Vec<String> = args
                            .get("options")
                            .and_then(Value::as_array)
                            .map(|o| {
                                o.iter()
                                    .filter_map(|x| x.as_str().map(String::from))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let domain = args["domain"].as_str().unwrap_or(&worker.domain);
                        return match self.engine.raise_decision_gate(
                            &worker.task_id,
                            domain,
                            &question,
                            options,
                        ) {
                            Ok(_) => {
                                ok(json!({ "content": [{ "type": "text", "text": WORKER_ASKED }] }))
                            }
                            Err(e) => ok(tool_error(format!("Bellona couldn't ask: {e}"))),
                        };
                    }
                }
                self.handle_tool_call(id, Some(&params), caller)
            }
            "ping" => ok(json!({})),
            other => JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: None,
                error: Some(
                    json!({ "code": -32601, "message": format!("Method not found: {other}") }),
                ),
            },
        }
    }

    /// Records what a worker reported: under its own quest, on its own timeline, and to
    /// the Command Center as it happens.
    fn worker_report(
        &self,
        task_id: &str,
        kind: &str,
        payload: Value,
        summary: &str,
        passed: Option<bool>,
    ) {
        let store = &self.engine.store;
        let worker = store
            .list_workers()
            .ok()
            .and_then(|ws| ws.into_iter().find(|w| w.task_id == task_id));
        let epic = worker
            .as_ref()
            .map_or(self.engine.active_epic_id.clone(), |w| w.epic_id.clone());
        let _ = store.record_event(
            &epic,
            &Uuid::new_v4().to_string(),
            kind,
            &payload.to_string(),
        );
        let Some(worker) = worker else {
            return;
        };
        let _ = store.append_worker_timeline(&WorkerTimelineRecord {
            task_id: task_id.to_string(),
            domain: worker.coordinator_id.clone(),
            backend: "worker".into(),
            kind: match passed {
                None => "progress",
                Some(true) => "checks_passed",
                Some(false) => "checks_failed",
            }
            .into(),
            message: summary.to_string(),
        });
        if let Ok(task_id) = Uuid::parse_str(task_id) {
            self.engine.bus.publish(HierarchyEvent::WorkerReported {
                task_id,
                summary: summary.to_string(),
                passed,
            });
        }
    }

    /// The browser's tools, when the browser is attached.
    fn browser_tool_names(&self) -> Vec<String> {
        if self.browser_dispatch.is_none() {
            return Vec::new();
        }
        listed(browser_core::agent::tools::list())
            .iter()
            .filter_map(|t| t["name"].as_str().map(String::from))
            .collect()
    }

    fn handle_tool_call(
        &self,
        id: Value,
        params: Option<&Value>,
        caller: Option<&str>,
    ) -> JsonRpcResponse {
        let Some(p) = params else {
            return JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: None,
                error: Some(json!({ "code": -32602, "message": "Missing params" })),
            };
        };

        let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let args = p.get("arguments").cloned().unwrap_or_else(|| json!({}));

        match name {
            "bellona_heartbeat" => {
                let task_id = args
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                let summary = args.get("summary").and_then(|v| v.as_str()).unwrap_or("");
                self.worker_report(
                    task_id,
                    "McpHeartbeat",
                    json!({ "task_id": task_id, "summary": summary }),
                    summary,
                    None,
                );
                ok_tool_result(id, format!("Heartbeat recorded for {task_id}"))
            }
            "bellona_request_dependency" => {
                let src = args
                    .get("source_domain")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                let dst = args
                    .get("target_domain")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                let reason = args.get("reason").and_then(|v| v.as_str()).unwrap_or("");
                let cid = Uuid::new_v4();
                let _ = self
                    .engine
                    .store
                    .upsert_dependency_contract(&DependencyContractRecord {
                        contract_id: cid.to_string(),
                        source_coordinator: src.to_string(),
                        target_coordinator: dst.to_string(),
                        requested_interface: reason.to_string(),
                        interface_diff: None,
                        status: "pending".to_string(),
                    });
                let _ = self.engine.store.record_event(
                    &self.engine.active_epic_id,
                    &cid.to_string(),
                    "DependencyRequest",
                    &json!({ "from": src, "to": dst, "reason": reason }).to_string(),
                );
                self.engine.bus.publish(HierarchyEvent::DependencyRequest {
                    from_task: cid,
                    from_domain: Domain::Custom(src.into()),
                    target_domain: Domain::Custom(dst.into()),
                    reason: reason.into(),
                });
                ok_tool_result(
                    id,
                    format!("DependencyRequest({cid}) routed from {src} -> {dst}"),
                )
            }
            "bellona_propose_contract" => {
                let contract_id = args
                    .get("contract_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let diff = args
                    .get("interface_diff")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let _ = self.engine.store.set_dependency_contract_status(
                    contract_id,
                    "proposed",
                    Some(diff),
                );
                ok_tool_result(id, format!("ContractProposal recorded for {contract_id}"))
            }
            "bellona_approve_contract" => {
                let contract_id = args
                    .get("contract_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let approved = args
                    .get("approved")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let status = if approved { "approved" } else { "rejected" };
                let _ = self
                    .engine
                    .store
                    .set_dependency_contract_status(contract_id, status, None);
                ok_tool_result(id, format!("Contract {contract_id} marked {status}"))
            }
            "bellona_ask_decision" => {
                let task_id = args
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                let domain = args
                    .get("domain")
                    .and_then(|v| v.as_str())
                    .unwrap_or("workspace");
                let question = args.get("question").and_then(|v| v.as_str()).unwrap_or("");
                let options: Vec<String> = args
                    .get("options")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                match self
                    .engine
                    .raise_decision_gate(task_id, domain, question, options)
                {
                    Ok(gate) => ok_tool_result(
                        id,
                        format!("DecisionGate({}) raised for {task_id}", gate.gate_id),
                    ),
                    Err(e) => ok_tool_result(id, format!("Failed to raise DecisionGate: {e}")),
                }
            }
            "bellona_request_lease" => {
                let task_id = args
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                let path = args
                    .get("path_pattern")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let lease_id = format!("lease-{}", Uuid::new_v4());
                let _ = self.engine.store.record_path_lease(
                    &lease_id,
                    &self.engine.active_epic_id,
                    path,
                    task_id,
                    "granted",
                );
                ok_tool_result(id, format!("PathLeaseGrant({lease_id}) for {path}"))
            }
            "bellona_submit_evidence" => {
                let task_id = args
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                let passed = args
                    .get("tests_passed")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let summary = args.get("summary").and_then(|v| v.as_str()).unwrap_or("");
                // The checks show on the worker; its run's end, not this, sets its status.
                self.worker_report(
                    task_id,
                    "EvidenceSubmitted",
                    json!({ "task_id": task_id, "passed": passed, "summary": summary }),
                    summary,
                    Some(passed),
                );
                ok_tool_result(
                    id,
                    format!("Evidence recorded for {task_id} (passed={passed})"),
                )
            }
            other if self.orchestrator_dispatch.is_some() && is_orchestrator_tool(other) => {
                use orchestrator_core::agent::ToolOutput;
                let out = match (
                    orchestrator_core::agent::tools::parse(other, &args),
                    &self.orchestrator_dispatch,
                ) {
                    (Err(err), _) => ToolOutput::error(err),
                    (Ok(_), None) => ToolOutput::error("The Command Center isn't attached."),
                    (Ok(cmd), Some(dispatch)) => dispatch(cmd).recv().unwrap_or_else(|_| {
                        ToolOutput::error("The Command Center closed before answering.")
                    }),
                };
                JsonRpcResponse {
                    jsonrpc: "2.0",
                    id,
                    result: Some(out.to_json()),
                    error: None,
                }
            }
            other if is_ide_tool(other) => {
                use ide_core::agent::ToolOutput;
                let out = match (
                    ide_core::agent::tools::parse(other, &args),
                    &self.ide_dispatch,
                ) {
                    (Err(err), _) => ToolOutput::error(err),
                    (Ok(_), None) => ToolOutput::error("The IDE is not attached in this session."),
                    (Ok(cmd), Some(dispatch)) => dispatch(cmd)
                        .recv()
                        .unwrap_or_else(|_| ToolOutput::error("The IDE closed before answering.")),
                };
                JsonRpcResponse {
                    jsonrpc: "2.0",
                    id,
                    result: Some(out.to_json()),
                    error: None,
                }
            }
            other => {
                let prefer_terminal = args.get("terminal").is_some();
                if prefer_terminal && let Ok(cmd) = terminal_core::agent::tools::parse(other, &args)
                {
                    if let Some(dispatch) = &self.terminal_dispatch {
                        let rx = dispatch(cmd);
                        let out = rx.recv().unwrap_or_else(|_| {
                            terminal_core::agent::tools::ToolOutput::error(
                                "Terminal closed before answering.",
                            )
                        });
                        return JsonRpcResponse {
                            jsonrpc: "2.0",
                            id,
                            result: Some(out.to_json()),
                            error: None,
                        };
                    }
                    return JsonRpcResponse {
                        jsonrpc: "2.0",
                        id,
                        result: Some(
                            terminal_core::agent::tools::ToolOutput::error(
                                "Terminal panel is not attached in this session.",
                            )
                            .to_json(),
                        ),
                        error: None,
                    };
                }
                if let Ok(mut cmd) = browser_core::agent::tools::parse(other, &args) {
                    if let Some(who) = caller {
                        cmd.set_by(who);
                    }
                    if let Some(dispatch) = &self.browser_dispatch {
                        let rx = dispatch(cmd);
                        let out = rx.recv().unwrap_or_else(|_| {
                            browser_core::agent::tools::ToolOutput::error(
                                "Browser closed before answering.",
                            )
                        });
                        return JsonRpcResponse {
                            jsonrpc: "2.0",
                            id,
                            result: Some(out.to_json()),
                            error: None,
                        };
                    }
                    return JsonRpcResponse {
                        jsonrpc: "2.0",
                        id,
                        result: Some(
                            browser_core::agent::tools::ToolOutput::error(
                                "Browser panel is not attached in this session.",
                            )
                            .to_json(),
                        ),
                        error: None,
                    };
                }
                if let Ok(cmd) = terminal_core::agent::tools::parse(other, &args) {
                    if let Some(dispatch) = &self.terminal_dispatch {
                        let rx = dispatch(cmd);
                        let out = rx.recv().unwrap_or_else(|_| {
                            terminal_core::agent::tools::ToolOutput::error(
                                "Terminal closed before answering.",
                            )
                        });
                        return JsonRpcResponse {
                            jsonrpc: "2.0",
                            id,
                            result: Some(out.to_json()),
                            error: None,
                        };
                    }
                    return JsonRpcResponse {
                        jsonrpc: "2.0",
                        id,
                        result: Some(
                            terminal_core::agent::tools::ToolOutput::error(
                                "Terminal panel is not attached in this session.",
                            )
                            .to_json(),
                        ),
                        error: None,
                    };
                }
                JsonRpcResponse {
                    jsonrpc: "2.0",
                    id,
                    result: None,
                    error: Some(
                        json!({ "code": -32602, "message": format!("Unknown tool: {other}") }),
                    ),
                }
            }
        }
    }

    /// Bind a Unix domain socket and serve newline-delimited JSON-RPC 2.0 MCP requests
    /// concurrently in the background until the returned `McpSocketHandle` is dropped.
    pub fn serve_unix_socket(
        self: Arc<Self>,
        socket_path: impl AsRef<Path>,
    ) -> Result<McpSocketHandle> {
        let path = socket_path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if path.exists() {
            let _ = std::fs::remove_file(&path);
        }

        let listener = UnixListener::bind(&path)?;
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let server = self.clone();
        let path_clone = path.clone();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        break;
                    }
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((stream, _)) => {
                                let srv = server.clone();
                                tokio::spawn(async move {
                                    let _ = handle_unix_client(srv, stream).await;
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
            let _ = std::fs::remove_file(&path_clone);
        });

        Ok(McpSocketHandle {
            socket_path: path,
            shutdown_tx: Some(shutdown_tx),
        })
    }

    /// Serve newline-delimited JSON-RPC 2.0 MCP requests over stdin/stdout.
    pub async fn serve_stdio(self: Arc<Self>) -> Result<()> {
        let stdin = BufReader::new(tokio::io::stdin());
        let mut stdout = tokio::io::stdout();
        let mut lines = stdin.lines();
        while let Some(line) = lines.next_line().await? {
            if let Some(resp) = self.handle_line(&line) {
                stdout.write_all(resp.as_bytes()).await?;
                stdout.write_all(b"\n").await?;
                stdout.flush().await?;
            }
        }
        Ok(())
    }
}

/// Handle for a running `McpServer` Unix socket listener. Stops the listener and removes
/// the socket file when dropped.
pub struct McpSocketHandle {
    pub socket_path: PathBuf,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl Drop for McpSocketHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

async fn handle_unix_client(server: Arc<McpServer>, stream: UnixStream) -> Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    // On a workers' socket, the bridge names its worker first.
    let mut worker = None;
    // Who is on the other end: as its bridge named it, and as its client calls itself.
    let mut label: Option<String> = None;
    let mut client: Option<String> = None;
    let mut caller: Option<String> = None;
    // A read-only caller (the orchestrator's answers) sees only read-only tools.
    let mut read_only = false;
    while let Some(line) = lines.next_line().await? {
        if !server.for_workers && is_read_only_hello(&line) {
            read_only = true;
            continue;
        }
        if server.for_workers
            && let Some(scope) = read_worker_hello(&line)
        {
            worker = Some(scope);
            continue;
        }
        if let Some(name) = read_caller_hello(&line) {
            label = Some(name);
            caller = caller_name(label.as_deref(), client.as_deref());
            continue;
        }
        if let Some(name) = client_name(&line) {
            client = Some(name);
            caller = caller_name(label.as_deref(), client.as_deref());
        }
        // Tool calls can wait on the user (a browser page, an IDE edit): off the reactor.
        let srv = server.clone();
        let scope = worker.clone();
        let who = caller.clone();
        let reply = tokio::task::spawn_blocking(move || {
            if read_only {
                srv.handle_line_read_only(&line, who.as_deref())
            } else {
                srv.handle_line_from(&line, scope.as_ref(), who.as_deref())
            }
        })
        .await
        .ok()
        .flatten();
        if let Some(resp) = reply {
            writer.write_all(resp.as_bytes()).await?;
            writer.write_all(b"\n").await?;
            writer.flush().await?;
        }
    }
    Ok(())
}

/// Bridge stdin/stdout to a running Bellona MCP Unix socket so external CLI agents
/// (`claude`, `codex`, `gemini`) can connect via standard MCP stdio transport.
pub async fn bridge_stdio_to_unix(socket_path: &Path) -> Result<()> {
    bridge_stdio_to_unix_as(socket_path, None).await
}

/// [`bridge_stdio_to_unix`] for a worker: names it to the workers' socket first.
pub async fn bridge_stdio_to_unix_as(
    socket_path: &Path,
    worker: Option<&WorkerScope>,
) -> Result<()> {
    bridge_stdio_to_unix_named(socket_path, worker, None).await
}

/// [`bridge_stdio_to_unix_as`], naming the caller too (see [`CALLER_HELLO`]).
pub async fn bridge_stdio_to_unix_named(
    socket_path: &Path,
    worker: Option<&WorkerScope>,
    caller: Option<&str>,
) -> Result<()> {
    bridge_stdio_to_unix_scoped(socket_path, worker, caller, false).await
}

/// [`bridge_stdio_to_unix_named`], for a caller that may only read when `read_only`
/// (see [`READ_ONLY_HELLO`]).
pub async fn bridge_stdio_to_unix_scoped(
    socket_path: &Path,
    worker: Option<&WorkerScope>,
    caller: Option<&str>,
    read_only: bool,
) -> Result<()> {
    let stream = UnixStream::connect(socket_path).await?;
    let (sock_read, mut sock_write) = stream.into_split();
    if read_only {
        sock_write.write_all(read_only_hello().as_bytes()).await?;
        sock_write.write_all(b"\n").await?;
        sock_write.flush().await?;
    }
    if let Some(name) = caller.filter(|n| !n.trim().is_empty()) {
        sock_write.write_all(caller_hello(name).as_bytes()).await?;
        sock_write.write_all(b"\n").await?;
        sock_write.flush().await?;
    }
    if let Some(worker) = worker {
        sock_write
            .write_all(worker_hello(worker).as_bytes())
            .await?;
        sock_write.write_all(b"\n").await?;
        sock_write.flush().await?;
    }

    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    let to_sock = tokio::spawn(async move {
        while let Ok(Some(line)) = stdin.next_line().await {
            if sock_write.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if sock_write.write_all(b"\n").await.is_err() {
                break;
            }
            let _ = sock_write.flush().await;
        }
    });

    let mut sock_lines = BufReader::new(sock_read).lines();
    let mut stdout = tokio::io::stdout();
    let from_sock = tokio::spawn(async move {
        while let Ok(Some(line)) = sock_lines.next_line().await {
            if stdout.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if stdout.write_all(b"\n").await.is_err() {
                break;
            }
            let _ = stdout.flush().await;
        }
    });

    let _ = tokio::try_join!(to_sock, from_sock);
    Ok(())
}

/// One of the IDE's tools (their names are distinct from the browser's and terminal's).
fn is_ide_tool(name: &str) -> bool {
    listed(ide_core::agent::tools::list())
        .iter()
        .any(|t| t["name"] == name)
}

/// One of the Command Center's tools.
fn is_orchestrator_tool(name: &str) -> bool {
    listed(orchestrator_core::agent::tools::list())
        .iter()
        .any(|t| t["name"] == name)
}

/// The tools in a crate's `tools::list()` (`{ "tools": [...] }`).
fn listed(list: Value) -> Vec<Value> {
    match list {
        Value::Object(mut map) => match map.remove("tools") {
            Some(Value::Array(tools)) => tools,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// A tool result the agent reads as an error.
fn tool_error(text: impl Into<String>) -> Value {
    json!({ "content": [{ "type": "text", "text": text.into() }], "isError": true })
}

fn ok_tool_result(id: Value, text: String) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0",
        id,
        result: Some(json!({
            "content": [{ "type": "text", "text": text }]
        })),
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::StateStore;

    #[test]
    fn mcp_lists_tools_and_routes_dependency_request() {
        let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
        let mcp = McpServer::new(engine.clone());
        let mut rx = engine.bus.subscribe();

        let list_req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "tools/list".into(),
            params: None,
        };
        let list_resp = mcp.handle_request(&list_req);
        let tools = list_resp.result.unwrap()["tools"]
            .as_array()
            .unwrap()
            .clone();
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        // Bellona's four, then the browser's, the IDE's and the terminal's.
        assert!(names.contains(&"bellona_heartbeat"));
        assert!(names.contains(&"navigate"));
        assert!(names.contains(&"get_diagnostics"));
        assert!(names.contains(&"run_command"));
        assert_eq!(names.iter().filter(|n| **n == "wait_for").count(), 1);

        let call_req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(2)),
            method: "tools/call".into(),
            params: Some(json!({
                "name": "bellona_request_dependency",
                "arguments": {
                    "source_domain": "bellona-ui",
                    "target_domain": "bellona-core",
                    "reason": "Need MergeTreePreview field"
                }
            })),
        };
        let call_resp = mcp.handle_request(&call_req);
        assert!(call_resp.error.is_none());

        let ev = rx.try_recv().unwrap();
        assert!(matches!(ev, HierarchyEvent::DependencyRequest { .. }));
    }

    // Keep StateStore import referenced cleanly in test module
    #[allow(dead_code)]
    fn _unused(_: &StateStore) {}

    #[test]
    fn mcp_routes_ide_tools_to_the_ide() {
        let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
        let call = |mcp: &McpServer, name: &str, args: Value| {
            let req = JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(7)),
                method: "tools/call".into(),
                params: Some(json!({ "name": name, "arguments": args })),
            };
            mcp.handle_request(&req).result.unwrap()
        };

        // No IDE attached: a tool error, not "Unknown tool".
        let detached = McpServer::new(engine.clone());
        let out = call(&detached, "read_file", json!({ "path": "/tmp/a.rs" }));
        assert_eq!(out["isError"], true);
        assert!(out.to_string().contains("not attached"));

        let dispatch: ide_core::agent::Dispatch = Arc::new(|command| {
            let (tx, rx) = std::sync::mpsc::channel();
            let text = match command {
                ide_core::agent::Command::ReadFile { path, .. } => format!("read {path}"),
                _ => "other".to_string(),
            };
            tx.send(ide_core::agent::ToolOutput::text(text)).unwrap();
            rx
        });
        let attached = McpServer::new(engine).with_ide_dispatch(dispatch);
        let out = call(&attached, "read_file", json!({ "path": "/tmp/a.rs" }));
        assert!(out.to_string().contains("read /tmp/a.rs"), "{out}");
        // Bad arguments come back as the IDE's own message.
        let out = call(&attached, "read_file", json!({}));
        assert_eq!(out["isError"], true);
    }

    #[test]
    fn a_page_an_agent_opens_says_who_asked_and_why() {
        let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
        let dispatch: browser_core::agent::Dispatch = Arc::new(|command| {
            let (tx, rx) = std::sync::mpsc::channel();
            let text = match command {
                browser_core::agent::Command::NewTab { by, reason, .. } => {
                    format!("{by:?} / {reason:?}")
                }
                _ => "other".to_string(),
            };
            tx.send(browser_core::agent::ToolOutput::text(text))
                .unwrap();
            rx
        });
        let mcp = McpServer::new(engine).with_browser_dispatch(dispatch);
        let line = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "new_tab", "arguments": {
                "url": "http://localhost:3000", "reason": "to check the sign-in page" } },
        })
        .to_string();
        let who = caller_name(Some("Chat"), Some("claude-code"));
        assert_eq!(who.as_deref(), Some("Chat · Claude Code"));
        let out = mcp.handle_line_from(&line, None, who.as_deref()).unwrap();
        assert!(
            out.contains(r#"Some(\"Chat · Claude Code\") / Some(\"to check the sign-in page\")"#),
            "{out}"
        );
        assert_eq!(
            read_caller_hello(&caller_hello("Chat")).as_deref(),
            Some("Chat")
        );
        assert_eq!(
            caller_name(None, Some("codex-mcp-client")).as_deref(),
            Some("Codex")
        );
    }

    #[test]
    fn the_command_centers_tools_create_coordinators_through_the_app() {
        let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
        let listed = |mcp: &McpServer| {
            let req = JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "tools/list".into(),
                params: None,
            };
            mcp.handle_request(&req).result.unwrap().to_string()
        };
        // Not attached: not listed.
        assert!(!listed(&McpServer::new(engine.clone())).contains("create_coordinator"));

        let dispatch: orchestrator_core::agent::Dispatch = Arc::new(|command| {
            let (tx, rx) = std::sync::mpsc::channel();
            let text = match command {
                orchestrator_core::agent::Command::CreateCoordinator(d) => {
                    format!("created {} for {}", d.title, d.scope.join(", "))
                }
                _ => "other".to_string(),
            };
            tx.send(orchestrator_core::agent::ToolOutput::text(text))
                .unwrap();
            rx
        });
        let mcp = McpServer::new(engine).with_orchestrator_dispatch(dispatch);
        assert!(listed(&mcp).contains("create_coordinator"));
        let req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(2)),
            method: "tools/call".into(),
            params: Some(json!({ "name": "create_coordinator", "arguments": {
                "name": "payments", "folders": ["services/payments/**"],
            }})),
        };
        let out = mcp.handle_request(&req).result.unwrap();
        assert!(
            out.to_string()
                .contains("created payments for services/payments/**"),
            "{out}"
        );
    }

    #[test]
    fn read_only_callers_and_setup_workers_get_their_own_tools() {
        let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
        let dispatch = || -> orchestrator_core::agent::Dispatch {
            Arc::new(|command| {
                let (tx, rx) = std::sync::mpsc::channel();
                tx.send(orchestrator_core::agent::ToolOutput::text(format!(
                    "ran {command:?}"
                )))
                .unwrap();
                rx
            })
        };
        let line = |id: u32, method: &str, params: Value| {
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
        };
        let mcp = McpServer::new(engine.clone()).with_orchestrator_dispatch(dispatch());
        assert!(is_read_only_hello(&read_only_hello()));

        // Read only: only the Command Center's read tools are listed or run.
        let list = mcp
            .handle_line_read_only(&line(1, "tools/list", json!({})), None)
            .unwrap();
        assert!(list.contains("list_coordinators") && list.contains("list_needs"));
        assert!(!list.contains("create_coordinator") && !list.contains("bellona_heartbeat"));
        let call = |name: &str| {
            mcp.handle_line_read_only(
                &line(2, "tools/call", json!({ "name": name, "arguments": {} })),
                None,
            )
            .unwrap()
        };
        assert!(call("list_environments").contains("ran ListEnvironments"));
        let refused = call("create_coordinator");
        assert!(
            refused.contains("only reads") && !refused.contains("ran "),
            "{refused}"
        );
        let init = mcp
            .handle_line_read_only(&line(3, "initialize", json!({})), None)
            .unwrap();
        assert!(init.contains("read only"));

        // Workers: the setup coordinator's may change Bellona's setup; others may not.
        let workers = McpServer::new(engine)
            .with_orchestrator_dispatch(dispatch())
            .for_workers();
        let scope = |domain: &str| WorkerScope {
            task_id: "t1".into(),
            domain: domain.into(),
        };
        let tools = |domain: &str| {
            workers
                .handle_line_as(&line(4, "tools/list", json!({})), Some(&scope(domain)))
                .unwrap()
        };
        assert!(tools("setup").contains("add_environment"));
        assert!(!tools("web").contains("add_environment"));
        let add = |domain: &str| {
            workers
                .handle_line_as(
                    &line(
                        5,
                        "tools/call",
                        json!({ "name": "add_environment", "arguments": {
                            "name": "sso-box", "host": "sso.lan",
                        }}),
                    ),
                    Some(&scope(domain)),
                )
                .unwrap()
        };
        assert!(add("setup").contains("ran AddEnvironment"));
        assert!(add("web").contains("isn't available to workers"));
    }

    #[tokio::test]
    async fn a_workers_socket_scopes_each_worker_to_its_own_tools() {
        let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
        let browser: browser_core::agent::Dispatch = Arc::new(|command| {
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = tx.send(browser_core::agent::ToolOutput::text(format!(
                "{command:?}"
            )));
            rx
        });
        let mcp = Arc::new(
            McpServer::new(engine.clone())
                .for_workers()
                .with_browser_dispatch(browser)
                .with_instructions("Browser guide."),
        );
        let sock = PathBuf::from(format!(
            "/tmp/bln-wk-{}.sock",
            &Uuid::new_v4().to_string()[..8]
        ));
        let _handle = mcp.serve_unix_socket(&sock).unwrap();

        let stream = UnixStream::connect(&sock).await.unwrap();
        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();
        let mut ask = async |body: Value| {
            writer.write_all(body.to_string().as_bytes()).await.unwrap();
            writer.write_all(b"\n").await.unwrap();
            writer.flush().await.unwrap();
            if body.get("id").is_none() {
                return Value::Null;
            }
            serde_json::from_str::<Value>(&lines.next_line().await.unwrap().unwrap()).unwrap()
        };
        // What the worker's bridge sends first.
        let scope = WorkerScope {
            task_id: "task-7".into(),
            domain: "api".into(),
        };
        let hello: Value = serde_json::from_str(&worker_hello(&scope)).unwrap();
        ask(hello).await;

        let init = ask(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}})).await;
        let text = init["result"]["instructions"].as_str().unwrap();
        assert!(text.contains("task task-7 in the api area"), "{text}");
        assert!(text.ends_with("Browser guide."));

        let list = ask(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).await;
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"bellona_heartbeat") && names.contains(&"read_page"));
        // Not the user's IDE or terminal, nor the coordinators' contract tools.
        for gone in [
            "edit_file",
            "write_file",
            "run_command",
            "bellona_approve_contract",
        ] {
            assert!(!names.contains(&gone), "{gone} is listed");
        }
        let heartbeat = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "bellona_heartbeat")
            .unwrap();
        assert_eq!(heartbeat["inputSchema"]["required"], json!(["summary"]));

        // Its task is filled in, whatever it says.
        let out = ask(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
            "name":"bellona_heartbeat","arguments":{"task_id":"someone-else","summary":"tests pass"}}}))
        .await;
        assert!(
            out.to_string().contains("Heartbeat recorded for task-7"),
            "{out}"
        );
        let out = ask(
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{
            "name":"navigate","arguments":{"url":"localhost:3000"}}}),
        )
        .await;
        assert!(out.to_string().contains("Navigate"), "{out}");
        let out = ask(
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{
            "name":"write_file","arguments":{"path":"/x","content":""}}}),
        )
        .await;
        assert_eq!(out["result"]["isError"], true);
        assert!(out.to_string().contains("isn't available to workers"));

        // Its question waits in the Inbox, and it's told to end its turn for the answer.
        let out = ask(json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{
            "name":"bellona_ask_decision","arguments":{"question":"Which port?","options":["3000","8080"]}}}))
        .await;
        assert!(out.to_string().contains("End your turn now"), "{out}");
        let gates = engine.store.list_open_decision_gates().unwrap();
        assert_eq!(gates.len(), 1);
        assert_eq!(
            (gates[0].task_id.as_str(), gates[0].domain.as_str()),
            ("task-7", "api")
        );
        assert_eq!(gates[0].options, vec!["3000", "8080"]);
    }

    #[test]
    fn a_workers_reports_land_on_its_own_task_and_reach_the_command_center() {
        use crate::state::WorkerRecord;
        let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
        let task = Uuid::new_v4().to_string();
        engine
            .store
            .upsert_worker(&WorkerRecord {
                task_id: task.clone(),
                epic_id: "epic-login".into(),
                coordinator_id: "web".into(),
                code: "worker-1".into(),
                title: "Login".into(),
                backend: "fake".into(),
                model: "default".into(),
                worktree_path: "/wt".into(),
                status: "running".into(),
                is_conflict: false,
                additions: 0,
                deletions: 0,
            })
            .unwrap();
        let mut bus = engine.bus.subscribe();
        let server = McpServer::new(engine.clone()).for_workers();
        let scope = WorkerScope {
            task_id: task.clone(),
            domain: "web".into(),
        };
        let call = |name: &str, arguments: Value| {
            server.handle_request_as(
                &JsonRpcRequest {
                    jsonrpc: "2.0".into(),
                    id: Some(json!(1)),
                    method: "tools/call".into(),
                    params: Some(json!({ "name": name, "arguments": arguments })),
                },
                Some(&scope),
            )
        };
        call("bellona_heartbeat", json!({ "summary": "Form wired" }));
        call(
            "bellona_submit_evidence",
            json!({ "tests_passed": true, "summary": "npm test: 41 passed" }),
        );
        call(
            "bellona_heartbeat",
            json!({ "summary": "Polishing errors" }),
        );

        let (progress, checks) = engine.store.latest_worker_reports(&task).unwrap();
        assert_eq!(progress.as_deref(), Some("Polishing errors"));
        assert_eq!(checks, Some((true, "npm test: 41 passed".into())));
        let mut seen = Vec::new();
        while let Ok(event) = bus.try_recv() {
            if let HierarchyEvent::WorkerReported {
                summary, passed, ..
            } = event
            {
                seen.push((summary, passed));
            }
        }
        assert_eq!(
            seen,
            vec![
                ("Form wired".into(), None),
                ("npm test: 41 passed".into(), Some(true)),
                ("Polishing errors".into(), None),
            ]
        );
        // Not a status change: the run's end decides that.
        assert!(
            engine
                .store
                .list_workers()
                .unwrap()
                .iter()
                .all(|w| w.status == "running")
        );
    }

    #[test]
    fn initialize_carries_instructions_only_when_set() {
        let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
        let init = |server: &McpServer| {
            server
                .handle_request(&JsonRpcRequest {
                    jsonrpc: "2.0".into(),
                    id: Some(json!(1)),
                    method: "initialize".into(),
                    params: None,
                })
                .result
                .unwrap()
        };
        assert!(
            init(&McpServer::new(engine.clone()))
                .get("instructions")
                .is_none()
        );
        let guided = McpServer::new(engine).with_instructions("Use read_page first.");
        assert_eq!(init(&guided)["instructions"], "Use read_page first.");
    }

    #[tokio::test]
    async fn mcp_unix_socket_serves_initialize_and_lease_calls() {
        let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
        let mcp = Arc::new(McpServer::new(engine.clone()));
        let short_id = &Uuid::new_v4().to_string()[..8];
        let sock_path = PathBuf::from(format!("/tmp/bln-mcp-{short_id}.sock"));
        let _handle = mcp.serve_unix_socket(&sock_path).unwrap();

        let stream = UnixStream::connect(&sock_path).await.unwrap();
        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();

        // 1. initialize
        writer
            .write_all(br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
            .await
            .unwrap();
        writer.write_all(b"\n").await.unwrap();
        writer.flush().await.unwrap();
        let init_line = lines.next_line().await.unwrap().unwrap();
        let init_json: Value = serde_json::from_str(&init_line).unwrap();
        assert_eq!(init_json["result"]["serverInfo"]["name"], "bellona-mcp");

        // 2. notification (no id -> no response expected)
        writer
            .write_all(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .await
            .unwrap();
        writer.write_all(b"\n").await.unwrap();

        // 3. tools/call bellona_request_lease
        writer
            .write_all(
                br#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"bellona_request_lease","arguments":{"task_id":"worker-1","path_pattern":"Cargo.toml"}}}"#,
            )
            .await
            .unwrap();
        writer.write_all(b"\n").await.unwrap();
        writer.flush().await.unwrap();

        let lease_line = lines.next_line().await.unwrap().unwrap();
        let lease_json: Value = serde_json::from_str(&lease_line).unwrap();
        assert_eq!(lease_json["id"], 2);
        let text = lease_json["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("PathLeaseGrant"));
    }
}
