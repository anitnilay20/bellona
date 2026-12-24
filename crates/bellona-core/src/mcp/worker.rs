//! Requests from workers and their reports.

use super::*;

impl McpServer {
    /// Whether `worker` is a setup coordinator's: it gets the Command Center's tools that
    /// change Bellona's setup ([`orchestrator_core::agent::SETUP_TOOLS`]).
    pub(super) fn setup_worker(&self, worker: Option<&WorkerScope>) -> bool {
        self.orchestrator_dispatch.is_some()
            && worker.is_some_and(|w| orchestrator_core::coordinators::is_setup_id(&w.domain))
    }

    pub(super) fn handle_worker_request(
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
                // Every worker reads the settings its task must follow.
                if self.orchestrator_dispatch.is_some() {
                    tools.extend(
                        listed(orchestrator_core::agent::tools::role_list())
                            .into_iter()
                            .filter(|t| {
                                t["name"].as_str().is_some_and(|n| {
                                    orchestrator_core::agent::WORKER_ROLE_TOOLS.contains(&n)
                                })
                            }),
                    );
                }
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
                let name = orchestrator_core::agent::canonical_tool(
                    req.params
                        .as_ref()
                        .and_then(|p| p.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                );
                let browser_tool = self.browser_tool_names().iter().any(|t| t == name);
                if self.setup_worker(worker)
                    && orchestrator_core::agent::SETUP_TOOLS.contains(&name)
                {
                    return self.handle_tool_call(id, req.params.as_ref(), caller);
                }
                if orchestrator_core::agent::WORKER_ROLE_TOOLS.contains(&name)
                    && self.orchestrator_dispatch.is_some()
                {
                    let Some(worker) = worker else {
                        return ok(tool_error(
                            "This connection didn't say which worker it is. Connect through \
                             Bellona's worker bridge.",
                        ));
                    };
                    let args = req
                        .params
                        .as_ref()
                        .and_then(|p| p.get("arguments"))
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    let me = orchestrator_core::agent::Caller::worker(
                        worker.domain.clone(),
                        worker.task_id.clone(),
                    );
                    return ok(self.call_as(&me, name, &args).to_json());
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
    pub(super) fn worker_report(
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
}
