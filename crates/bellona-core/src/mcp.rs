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

mod hello;
mod role;
mod socket;
mod tools;
mod worker;

pub use hello::*;
pub use socket::*;
use tools::*;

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

    /// The Command Center's tools: `list_needs`, `quest_status`, `mate_brief` (read only)
    /// and `create_mate`. Never on the workers' server.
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
                let name = orchestrator_core::agent::canonical_tool(name);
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
}

#[cfg(test)]
mod tests;
