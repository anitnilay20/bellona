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
use crate::hierarchy::{Domain, HierarchyEvent, WorkerStatus};
use crate::state::DependencyContractRecord;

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
}

impl McpServer {
    pub fn new(engine: Arc<CoreEngine>) -> Self {
        Self {
            engine,
            browser_dispatch: None,
            terminal_dispatch: None,
            ide_dispatch: None,
        }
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

    /// Parse and process a single newline-delimited JSON-RPC 2.0 line.
    /// Returns `None` for JSON-RPC notifications (requests without an `id`).
    pub fn handle_line(&self, line: &str) -> Option<String> {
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

        let resp = self.handle_request(&req);
        serde_json::to_string(&resp).ok()
    }

    pub fn handle_request(&self, req: &JsonRpcRequest) -> JsonRpcResponse {
        let id = req.id.clone().unwrap_or(Value::Null);
        match req.method.as_str() {
            "initialize" => JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: Some(json!({
                    "protocolVersion": "2024-11-05",
                    "serverInfo": { "name": "bellona-mcp", "version": "0.1.0" },
                    "capabilities": { "tools": {} }
                })),
                error: None,
            },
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
            "tools/call" => self.handle_tool_call(id, req.params.as_ref()),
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

    fn handle_tool_call(&self, id: Value, params: Option<&Value>) -> JsonRpcResponse {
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
                let _ = self.engine.store.record_event(
                    &self.engine.active_epic_id,
                    &Uuid::new_v4().to_string(),
                    "McpHeartbeat",
                    &json!({ "task_id": task_id, "summary": summary }).to_string(),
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
                let _ = self.engine.store.record_event(
                    &self.engine.active_epic_id,
                    &Uuid::new_v4().to_string(),
                    "EvidenceSubmitted",
                    &json!({ "task_id": task_id, "passed": passed, "summary": summary })
                        .to_string(),
                );
                if let Ok(uuid) = Uuid::parse_str(task_id) {
                    self.engine
                        .bus
                        .publish(HierarchyEvent::WorkerStatusChanged {
                            task_id: uuid,
                            status: if passed {
                                WorkerStatus::WaitingApproval
                            } else {
                                WorkerStatus::ConflictDetected
                            },
                        });
                }
                ok_tool_result(
                    id,
                    format!("Evidence recorded for {task_id} (passed={passed})"),
                )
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
                if let Ok(cmd) = browser_core::agent::tools::parse(other, &args) {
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
    while let Some(line) = lines.next_line().await? {
        if let Some(resp) = server.handle_line(&line) {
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
    let stream = UnixStream::connect(socket_path).await?;
    let (sock_read, mut sock_write) = stream.into_split();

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
