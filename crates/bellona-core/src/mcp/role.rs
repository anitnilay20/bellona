//! Connections from Bellona's own agents (the orchestrator and its coordinators): each
//! sees only its role's Command Center tools, and every call says who made it.

use super::*;
use orchestrator_core::agent::{Caller, ToolOutput, tools as cc_tools};

impl McpServer {
    /// [`Self::handle_line_from`] for `role`, as its bridge named it (see [`ROLE_HELLO`]).
    pub fn handle_line_role(
        &self,
        line: &str,
        role: &Caller,
        caller: Option<&str>,
    ) -> Option<String> {
        let req: JsonRpcRequest = match serde_json::from_str(line.trim()) {
            Ok(r) => r,
            Err(_) => return self.handle_line_from(line, None, caller),
        };
        req.id.as_ref()?;
        let id = req.id.clone().unwrap_or(Value::Null);
        let allowed = role.role.tools();
        let resp = match req.method.as_str() {
            "initialize" => {
                let mut resp = self.handle_request_from(&req, None, caller);
                if let Some(result) = resp.result.as_mut() {
                    result["instructions"] = json!(role_instructions(role));
                }
                resp
            }
            "tools/list" => {
                let tools: Vec<Value> = if self.orchestrator_dispatch.is_some() {
                    listed(cc_tools::list())
                        .into_iter()
                        .chain(listed(cc_tools::role_list()))
                        .filter(|t| t["name"].as_str().is_some_and(|n| allowed.contains(&n)))
                        .collect()
                } else {
                    Vec::new()
                };
                JsonRpcResponse {
                    jsonrpc: "2.0",
                    id,
                    result: Some(json!({ "tools": tools })),
                    error: None,
                }
            }
            "tools/call" => {
                let params = req.params.clone().unwrap_or_else(|| json!({}));
                let name =
                    orchestrator_core::agent::canonical_tool(params["name"].as_str().unwrap_or(""));
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let out = if !allowed.contains(&name) {
                    ToolOutput::error(format!(
                        "{name} isn't one of your tools as the {}.",
                        role.role.as_str()
                    ))
                } else {
                    self.call_as(role, name, &args)
                };
                JsonRpcResponse {
                    jsonrpc: "2.0",
                    id,
                    result: Some(out.to_json()),
                    error: None,
                }
            }
            _ => self.handle_request_from(&req, None, caller),
        };
        serde_json::to_string(&resp).ok()
    }

    /// Runs a Command Center tool for `role`: who is calling comes from the connection.
    pub(super) fn call_as(&self, role: &Caller, name: &str, args: &Value) -> ToolOutput {
        let Some(dispatch) = &self.orchestrator_dispatch else {
            return ToolOutput::error("The Command Center isn't attached.");
        };
        match cc_tools::parse(name, args) {
            Err(err) => ToolOutput::error(err),
            Ok(cmd) => dispatch(cmd.from_caller(role)).recv().unwrap_or_else(|_| {
                ToolOutput::error("The Command Center closed before answering.")
            }),
        }
    }
}
