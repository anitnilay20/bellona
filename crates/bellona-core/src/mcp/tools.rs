//! Tool calls and their results.

use super::*;

impl McpServer {
    /// The browser's tools, when the browser is attached.
    pub(super) fn browser_tool_names(&self) -> Vec<String> {
        if self.browser_dispatch.is_none() {
            return Vec::new();
        }
        listed(browser_core::agent::tools::list())
            .iter()
            .filter_map(|t| t["name"].as_str().map(String::from))
            .collect()
    }

    pub(super) fn handle_tool_call(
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
}

/// One of the IDE's tools (their names are distinct from the browser's and terminal's).
pub(super) fn is_ide_tool(name: &str) -> bool {
    listed(ide_core::agent::tools::list())
        .iter()
        .any(|t| t["name"] == name)
}

/// One of the Command Center's tools.
pub(super) fn is_orchestrator_tool(name: &str) -> bool {
    let name = orchestrator_core::agent::canonical_tool(name);
    listed(orchestrator_core::agent::tools::list())
        .iter()
        .any(|t| t["name"] == name)
}

/// The tools in a crate's `tools::list()` (`{ "tools": [...] }`).
pub(super) fn listed(list: Value) -> Vec<Value> {
    match list {
        Value::Object(mut map) => match map.remove("tools") {
            Some(Value::Array(tools)) => tools,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// A tool result the agent reads as an error.
pub(super) fn tool_error(text: impl Into<String>) -> Value {
    json!({ "content": [{ "type": "text", "text": text.into() }], "isError": true })
}

pub(super) fn ok_tool_result(id: Value, text: String) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0",
        id,
        result: Some(json!({
            "content": [{ "type": "text", "text": text }]
        })),
        error: None,
    }
}
