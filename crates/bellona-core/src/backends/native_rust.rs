use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use tokio::process::Command;
use tokio::sync::mpsc;

use super::{BackendKind, BoxFuture, WorkerBackend, WorkerEvent, WorkerTaskSpec};
use crate::compressor::{FilterRule, compress_command_output};
use crate::mcp::{JsonRpcRequest, McpServer};
use crate::sandbox::generate_macos_seatbelt_profile;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum LlmProvider {
    Anthropic { model: String },
    OpenAi { model: String },
    Gemini { model: String },
    Ollama { endpoint: String, model: String },
}

/// Bellona's built-in Rust LLM/tool-calling runtime.
/// Supports Anthropic, OpenAI, Gemini, and Ollama (or OpenAI-compatible endpoints)
/// with worktree-confined file/command tools and optional `McpServer` coordination.
pub struct NativeRustBackend {
    pub provider: LlmProvider,
    pub max_turns: usize,
    pub api_key: Option<String>,
    pub endpoint_override: Option<String>,
    pub mcp_server: Option<Arc<McpServer>>,
}

impl NativeRustBackend {
    pub fn new(provider: LlmProvider) -> Self {
        Self {
            provider,
            max_turns: 8,
            api_key: None,
            endpoint_override: None,
            mcp_server: None,
        }
    }

    pub fn with_max_turns(mut self, max_turns: usize) -> Self {
        self.max_turns = max_turns.max(1);
        self
    }

    pub fn with_api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = Some(key.into());
        self
    }

    pub fn with_endpoint_override(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint_override = Some(endpoint.into());
        self
    }

    pub fn with_mcp(mut self, mcp: Arc<McpServer>) -> Self {
        self.mcp_server = Some(mcp);
        self
    }

    fn resolve_api_key(&self) -> Result<String> {
        if let Some(k) = &self.api_key {
            return Ok(k.clone());
        }
        let (keychain_account, env_var, optional) = match &self.provider {
            LlmProvider::Anthropic { .. } => ("anthropic_api_key", "ANTHROPIC_API_KEY", false),
            LlmProvider::OpenAi { .. } => ("openai_api_key", "OPENAI_API_KEY", false),
            LlmProvider::Gemini { .. } => ("gemini_api_key", "GEMINI_API_KEY", false),
            LlmProvider::Ollama { .. } => ("ollama_api_key", "OLLAMA_API_KEY", true),
        };

        if let Ok(entry) = keyring::Entry::new("bellona", keychain_account)
            && let Ok(secret) = entry.get_password()
            && !secret.trim().is_empty()
        {
            return Ok(secret);
        }

        if let Ok(val) = std::env::var(env_var)
            && !val.trim().is_empty()
        {
            return Ok(val);
        }

        if optional {
            return Ok(String::new());
        }

        Err(anyhow!(
            "Missing API key for {:?}: set {env_var} or store '{keychain_account}' in OS Keychain",
            self.provider
        ))
    }
}

#[derive(Debug, Clone)]
struct ToolCall {
    id: String,
    name: String,
    arguments: Value,
}

#[derive(Debug, Clone)]
struct ModelTurn {
    text: String,
    tool_calls: Vec<ToolCall>,
}

impl WorkerBackend for NativeRustBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::NativeRust
    }

    fn run_task<'a>(
        &'a self,
        spec: WorkerTaskSpec,
        tx: mpsc::Sender<WorkerEvent>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let _ = tx
                .send(WorkerEvent::Started {
                    backend: BackendKind::NativeRust,
                    external_id: Some(spec.task_id.to_string()),
                })
                .await;

            let api_key = match self.resolve_api_key() {
                Ok(k) => k,
                Err(e) => {
                    let msg = e.to_string();
                    let _ = tx.send(WorkerEvent::Failed { error: msg.clone() }).await;
                    return Err(e);
                }
            };

            let client = reqwest::Client::new();
            let system_prompt = format!(
                "You are a Bellona Worker assigned to domain '{}' (task_id: {}). \
                 Work strictly inside the repository worktree. Use tools to inspect/edit files, \
                 run tests, and coordinate via bellona_* tools when needed.",
                spec.domain, spec.task_id
            );

            let mut messages = vec![json!({
                "role": "user",
                "content": spec.prompt
            })];

            let mut final_summary = String::new();
            for turn_idx in 0..self.max_turns {
                let _ = tx
                    .send(WorkerEvent::PtyLine(format!(
                        "[bellona-rust-loop] Turn {}/{} ({:?})",
                        turn_idx + 1,
                        self.max_turns,
                        self.provider
                    )))
                    .await;

                let turn = match self
                    .call_provider(&client, &api_key, &system_prompt, &messages)
                    .await
                {
                    Ok(t) => t,
                    Err(e) => {
                        let msg = e.to_string();
                        let _ = tx.send(WorkerEvent::Failed { error: msg.clone() }).await;
                        return Err(e);
                    }
                };

                if !turn.text.is_empty() {
                    let _ = tx.send(WorkerEvent::PtyLine(turn.text.clone())).await;
                    final_summary = turn.text.clone();
                }

                if turn.tool_calls.is_empty() {
                    let _ = tx
                        .send(WorkerEvent::Completed {
                            summary: if final_summary.is_empty() {
                                format!("Completed domain '{}' task {}", spec.domain, spec.task_id)
                            } else {
                                final_summary
                            },
                        })
                        .await;
                    return Ok(());
                }

                // Append assistant turn + execute each tool call
                messages.push(format_assistant_turn(&self.provider, &turn));
                let mut tool_results = Vec::with_capacity(turn.tool_calls.len());

                for tc in &turn.tool_calls {
                    let _ = tx
                        .send(WorkerEvent::PtyLine(format!(
                            "[tool] {} {}",
                            tc.name, tc.arguments
                        )))
                        .await;

                    let output = execute_tool(
                        &spec,
                        self.mcp_server.as_deref(),
                        &tc.name,
                        &tc.arguments,
                        &tx,
                    )
                    .await
                    .unwrap_or_else(|e| format!("tool error: {e}"));

                    tool_results.push((tc.id.clone(), tc.name.clone(), output));
                }

                append_tool_results(&self.provider, &mut messages, tool_results);
            }

            let summary = format!(
                "Reached max_turns ({}) for domain '{}': {}",
                self.max_turns, spec.domain, final_summary
            );
            let _ = tx.send(WorkerEvent::Completed { summary }).await;
            Ok(())
        })
    }
}

impl NativeRustBackend {
    async fn call_provider(
        &self,
        client: &reqwest::Client,
        api_key: &str,
        system_prompt: &str,
        messages: &[Value],
    ) -> Result<ModelTurn> {
        let tools = tool_definitions();
        match &self.provider {
            LlmProvider::Anthropic { model } => {
                let url = self
                    .endpoint_override
                    .as_deref()
                    .unwrap_or("https://api.anthropic.com/v1/messages");
                let body = json!({
                    "model": model,
                    "max_tokens": 4096,
                    "system": system_prompt,
                    "messages": messages,
                    "tools": tools.iter().map(|t| json!({
                        "name": t["name"],
                        "description": t["description"],
                        "input_schema": t["parameters"],
                    })).collect::<Vec<_>>()
                });
                let resp = client
                    .post(url)
                    .header("x-api-key", api_key)
                    .header("anthropic-version", "2023-06-01")
                    .json(&body)
                    .send()
                    .await?
                    .error_for_status()?
                    .json::<Value>()
                    .await?;
                parse_anthropic_turn(&resp)
            }
            LlmProvider::OpenAi { model } => {
                let url = self
                    .endpoint_override
                    .as_deref()
                    .unwrap_or("https://api.openai.com/v1/chat/completions");
                call_openai_compat(client, url, api_key, model, system_prompt, messages, &tools)
                    .await
            }
            LlmProvider::Ollama { endpoint, model } => {
                let default_url = format!("{}/v1/chat/completions", endpoint.trim_end_matches('/'));
                let url = self.endpoint_override.as_deref().unwrap_or(&default_url);
                call_openai_compat(client, url, api_key, model, system_prompt, messages, &tools)
                    .await
            }
            LlmProvider::Gemini { model } => {
                let default_url = format!(
                    "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent?key={api_key}"
                );
                let url = self.endpoint_override.as_deref().unwrap_or(&default_url);
                let contents: Vec<Value> = messages
                    .iter()
                    .map(|m| {
                        let role = match m["role"].as_str().unwrap_or("user") {
                            "assistant" => "model",
                            _ => "user",
                        };
                        if let Some(parts) = m.get("parts") {
                            json!({ "role": role, "parts": parts })
                        } else {
                            json!({
                                "role": role,
                                "parts": [{ "text": m["content"].as_str().unwrap_or("") }]
                            })
                        }
                    })
                    .collect();
                let body = json!({
                    "systemInstruction": { "parts": [{ "text": system_prompt }] },
                    "contents": contents,
                    "tools": [{ "functionDeclarations": tools }]
                });
                let resp = client
                    .post(url)
                    .json(&body)
                    .send()
                    .await?
                    .error_for_status()?
                    .json::<Value>()
                    .await?;
                parse_gemini_turn(&resp)
            }
        }
    }
}

async fn call_openai_compat(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
    model: &str,
    system_prompt: &str,
    messages: &[Value],
    tools: &[Value],
) -> Result<ModelTurn> {
    let mut full_msgs = vec![json!({ "role": "system", "content": system_prompt })];
    full_msgs.extend_from_slice(messages);
    let openai_tools: Vec<Value> = tools
        .iter()
        .map(|t| json!({ "type": "function", "function": t }))
        .collect();
    let body = json!({
        "model": model,
        "messages": full_msgs,
        "tools": openai_tools
    });
    let mut req = client.post(url).json(&body);
    if !api_key.is_empty() {
        req = req.bearer_auth(api_key);
    }
    let resp = req
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    parse_openai_turn(&resp)
}

fn parse_anthropic_turn(resp: &Value) -> Result<ModelTurn> {
    let content = resp["content"]
        .as_array()
        .ok_or_else(|| anyhow!("Anthropic response missing content array: {resp}"))?;
    let mut text_parts = Vec::new();
    let mut tool_calls = Vec::new();
    for block in content {
        match block["type"].as_str() {
            Some("text") => {
                if let Some(t) = block["text"].as_str() {
                    text_parts.push(t.to_string());
                }
            }
            Some("tool_use") => {
                tool_calls.push(ToolCall {
                    id: block["id"].as_str().unwrap_or("call").to_string(),
                    name: block["name"].as_str().unwrap_or("").to_string(),
                    arguments: block["input"].clone(),
                });
            }
            _ => {}
        }
    }
    Ok(ModelTurn {
        text: text_parts.join("\n"),
        tool_calls,
    })
}

fn parse_openai_turn(resp: &Value) -> Result<ModelTurn> {
    let msg = resp["choices"]
        .as_array()
        .and_then(|c| c.first())
        .and_then(|c| c.get("message"))
        .ok_or_else(|| anyhow!("OpenAI response missing choices[0].message: {resp}"))?;
    let text = msg["content"].as_str().unwrap_or("").to_string();
    let mut tool_calls = Vec::new();
    if let Some(arr) = msg["tool_calls"].as_array() {
        for tc in arr {
            let arg_str = tc["function"]["arguments"].as_str().unwrap_or("{}");
            let arguments = serde_json::from_str(arg_str).unwrap_or_else(|_| json!({}));
            tool_calls.push(ToolCall {
                id: tc["id"].as_str().unwrap_or("call").to_string(),
                name: tc["function"]["name"].as_str().unwrap_or("").to_string(),
                arguments,
            });
        }
    }
    Ok(ModelTurn { text, tool_calls })
}

fn parse_gemini_turn(resp: &Value) -> Result<ModelTurn> {
    let parts = resp["candidates"]
        .as_array()
        .and_then(|c| c.first())
        .and_then(|c| c["content"]["parts"].as_array())
        .ok_or_else(|| anyhow!("Gemini response missing candidates[0].content.parts: {resp}"))?;
    let mut text_parts = Vec::new();
    let mut tool_calls = Vec::new();
    for (idx, part) in parts.iter().enumerate() {
        if let Some(t) = part["text"].as_str() {
            text_parts.push(t.to_string());
        }
        if let Some(fc) = part.get("functionCall") {
            tool_calls.push(ToolCall {
                id: format!("gemini-call-{idx}"),
                name: fc["name"].as_str().unwrap_or("").to_string(),
                arguments: fc["args"].clone(),
            });
        }
    }
    Ok(ModelTurn {
        text: text_parts.join("\n"),
        tool_calls,
    })
}

fn format_assistant_turn(provider: &LlmProvider, turn: &ModelTurn) -> Value {
    match provider {
        LlmProvider::Anthropic { .. } => {
            let mut blocks = Vec::new();
            if !turn.text.is_empty() {
                blocks.push(json!({ "type": "text", "text": turn.text }));
            }
            for tc in &turn.tool_calls {
                blocks.push(json!({
                    "type": "tool_use",
                    "id": tc.id,
                    "name": tc.name,
                    "input": tc.arguments
                }));
            }
            json!({ "role": "assistant", "content": blocks })
        }
        LlmProvider::OpenAi { .. } | LlmProvider::Ollama { .. } => {
            let tcs: Vec<Value> = turn
                .tool_calls
                .iter()
                .map(|tc| {
                    json!({
                        "id": tc.id,
                        "type": "function",
                        "function": {
                            "name": tc.name,
                            "arguments": tc.arguments.to_string()
                        }
                    })
                })
                .collect();
            json!({ "role": "assistant", "content": turn.text, "tool_calls": tcs })
        }
        LlmProvider::Gemini { .. } => {
            let mut parts = Vec::new();
            if !turn.text.is_empty() {
                parts.push(json!({ "text": turn.text }));
            }
            for tc in &turn.tool_calls {
                parts.push(json!({
                    "functionCall": { "name": tc.name, "args": tc.arguments }
                }));
            }
            json!({ "role": "assistant", "parts": parts })
        }
    }
}

fn append_tool_results(
    provider: &LlmProvider,
    messages: &mut Vec<Value>,
    results: Vec<(String, String, String)>,
) {
    match provider {
        LlmProvider::Anthropic { .. } => {
            let blocks: Vec<Value> = results
                .into_iter()
                .map(|(id, _, out)| {
                    json!({
                        "type": "tool_result",
                        "tool_use_id": id,
                        "content": out
                    })
                })
                .collect();
            messages.push(json!({ "role": "user", "content": blocks }));
        }
        LlmProvider::OpenAi { .. } | LlmProvider::Ollama { .. } => {
            for (id, _, out) in results {
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": id,
                    "content": out
                }));
            }
        }
        LlmProvider::Gemini { .. } => {
            let parts: Vec<Value> = results
                .into_iter()
                .map(|(_, name, out)| {
                    json!({
                        "functionResponse": {
                            "name": name,
                            "response": { "output": out }
                        }
                    })
                })
                .collect();
            messages.push(json!({ "role": "user", "parts": parts }));
        }
    }
}

fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "read_file",
            "description": "Read a UTF-8 file relative to the worker's worktree.",
            "parameters": {
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }
        }),
        json!({
            "name": "write_file",
            "description": "Write a UTF-8 file relative to the worker's worktree.",
            "parameters": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["path", "content"]
            }
        }),
        json!({
            "name": "list_files",
            "description": "List relative file paths inside a directory of the worktree.",
            "parameters": {
                "type": "object",
                "properties": { "dir": { "type": "string" } }
            }
        }),
        json!({
            "name": "run_command",
            "description": "Execute a shell command inside the worktree (sandboxed & output-compressed).",
            "parameters": {
                "type": "object",
                "properties": { "command": { "type": "string" } },
                "required": ["command"]
            }
        }),
        json!({
            "name": "bellona_heartbeat",
            "description": "Report live progress from a Worker up to its Coordinator.",
            "parameters": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "summary": { "type": "string" }
                },
                "required": ["task_id", "summary"]
            }
        }),
        json!({
            "name": "bellona_request_lease",
            "description": "Request a temporary path-scoped write lease for a protected shared file.",
            "parameters": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "path_pattern": { "type": "string" }
                },
                "required": ["task_id", "path_pattern"]
            }
        }),
    ]
}

fn resolve_worktree_path(root: &Path, rel: &str) -> Result<PathBuf> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return Err(anyhow!("Absolute path not permitted: {rel}"));
    }
    let mut clean = PathBuf::new();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(c) => clean.push(c),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(anyhow!("Path escapes worktree: {rel}"));
            }
        }
    }
    Ok(root.join(clean))
}

async fn execute_tool(
    spec: &WorkerTaskSpec,
    mcp: Option<&McpServer>,
    name: &str,
    args: &Value,
    tx: &mpsc::Sender<WorkerEvent>,
) -> Result<String> {
    match name {
        "read_file" => {
            let rel = args["path"].as_str().context("missing path")?;
            let p = resolve_worktree_path(&spec.worktree_path, rel)?;
            Ok(tokio::fs::read_to_string(&p).await?)
        }
        "write_file" => {
            let rel = args["path"].as_str().context("missing path")?;
            let content = args["content"].as_str().context("missing content")?;
            let p = resolve_worktree_path(&spec.worktree_path, rel)?;
            if let Some(parent) = p.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(&p, content).await?;
            Ok(format!("Wrote {} bytes to {rel}", content.len()))
        }
        "list_files" => {
            let rel = args["dir"].as_str().unwrap_or(".");
            let base = resolve_worktree_path(&spec.worktree_path, rel)?;
            let mut entries = tokio::fs::read_dir(&base).await?;
            let mut names = Vec::new();
            while let Some(ent) = entries.next_entry().await? {
                let fname = ent.file_name().to_string_lossy().to_string();
                if fname != ".git" && fname != "target" {
                    names.push(fname);
                }
            }
            names.sort();
            Ok(names.join("\n"))
        }
        "run_command" => {
            let cmd_str = args["command"].as_str().context("missing command")?;
            let out = if spec.use_sandbox && cfg!(target_os = "macos") {
                let profile = generate_macos_seatbelt_profile(&spec.worktree_path);
                Command::new("sandbox-exec")
                    .args(["-p", &profile, "sh", "-c", cmd_str])
                    .current_dir(&spec.worktree_path)
                    .output()
                    .await?
            } else {
                Command::new("sh")
                    .args(["-c", cmd_str])
                    .current_dir(&spec.worktree_path)
                    .output()
                    .await?
            };

            let combined = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let compressed = compress_command_output(&combined, &FilterRule::default());
            if compressed.estimated_tokens_saved > 0 {
                let _ = tx
                    .send(WorkerEvent::CompressedSummary {
                        summary: compressed.compressed.clone(),
                        tokens_saved: compressed.estimated_tokens_saved,
                    })
                    .await;
            }
            Ok(format!(
                "exit={}\n{}",
                out.status.code().unwrap_or(-1),
                compressed.compressed
            ))
        }
        "bellona_heartbeat"
        | "bellona_request_lease"
        | "bellona_request_dependency"
        | "bellona_submit_evidence" => {
            if let Some(srv) = mcp {
                let resp = srv.handle_request(&JsonRpcRequest {
                    jsonrpc: "2.0".into(),
                    id: Some(json!(1)),
                    method: "tools/call".into(),
                    params: Some(json!({ "name": name, "arguments": args })),
                });
                Ok(resp
                    .result
                    .as_ref()
                    .and_then(|r| r["content"][0]["text"].as_str().map(String::from))
                    .unwrap_or_else(|| format!("{resp:?}")))
            } else {
                Ok(format!("MCP not attached; skipped {name}"))
            }
        }
        other => Err(anyhow!("Unknown tool: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use uuid::Uuid;

    #[tokio::test]
    async fn native_rust_backend_runs_multi_turn_tool_loop() {
        let tmp_dir = std::env::temp_dir().join(format!("bellona-native-loop-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir).unwrap();

        // Local mock OpenAI-compatible HTTP server:
        // Turn 1 -> tool_call write_file("hello.txt", "world")
        // Turn 2 -> final completion text
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let turn_counter = Arc::new(AtomicUsize::new(0));
        let counter_clone = turn_counter.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let c = counter_clone.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let _ = sock.read(&mut buf).await;
                    let idx = c.fetch_add(1, Ordering::SeqCst);
                    let body = if idx == 0 {
                        json!({
                            "choices": [{
                                "message": {
                                    "role": "assistant",
                                    "content": "",
                                    "tool_calls": [{
                                        "id": "call_1",
                                        "type": "function",
                                        "function": {
                                            "name": "write_file",
                                            "arguments": "{\"path\":\"hello.txt\",\"content\":\"bellona-ok\"}"
                                        }
                                    }]
                                }
                            }]
                        })
                    } else {
                        json!({
                            "choices": [{
                                "message": {
                                    "role": "assistant",
                                    "content": "Wrote hello.txt cleanly."
                                }
                            }]
                        })
                    };
                    let body_str = body.to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body_str.len(),
                        body_str
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let backend = NativeRustBackend::new(LlmProvider::OpenAi {
            model: "gpt-test".into(),
        })
        .with_api_key("test-key")
        .with_endpoint_override(format!("http://{addr}/v1/chat/completions"));

        let spec = WorkerTaskSpec {
            task_id: Uuid::new_v4(),
            epic_id: "epic-1".into(),
            domain: "core".into(),
            worktree_path: tmp_dir.clone(),
            prompt: "Write hello.txt".into(),
            command_override: None,
            use_sandbox: false,
            approval: Default::default(),
        };

        let (tx, mut rx) = mpsc::channel(32);
        backend.run_task(spec, tx).await.unwrap();

        let mut completed = false;
        while let Some(ev) = rx.recv().await {
            if let WorkerEvent::Completed { summary } = ev {
                assert!(summary.contains("Wrote hello.txt cleanly."));
                completed = true;
            }
        }
        assert!(completed);
        assert_eq!(
            std::fs::read_to_string(tmp_dir.join("hello.txt")).unwrap(),
            "bellona-ok"
        );
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
