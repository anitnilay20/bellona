//! Unified multi-provider streaming protocol (`AgentStreamEvent`) normalizing
//! events from Claude (`stream-json`), Codex (`exec`), Gemini, CodeRabbit (`--agent` NDJSON),
//! and Ollama.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::backends::WorkerEvent;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamProvider {
    Claude,
    Codex,
    Gemini,
    CodeRabbit,
    Ollama,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentStreamEvent {
    TurnStarted {
        provider: StreamProvider,
        session_id: Option<String>,
    },
    ToolCall {
        provider: StreamProvider,
        tool_name: String,
        arguments: Option<String>,
        output: Option<String>,
    },
    DiffDelta {
        provider: StreamProvider,
        path: String,
        patch: String,
    },
    TextDelta {
        provider: StreamProvider,
        text: String,
    },
    TurnCompleted {
        provider: StreamProvider,
        summary: Option<String>,
    },
    Error {
        provider: StreamProvider,
        message: String,
    },
}

impl From<WorkerEvent> for AgentStreamEvent {
    fn from(ev: WorkerEvent) -> Self {
        let provider = StreamProvider::Claude;
        match ev {
            WorkerEvent::Started { external_id, .. } => Self::TurnStarted {
                provider,
                session_id: external_id,
            },
            WorkerEvent::PtyLine(text) => Self::TextDelta { provider, text },
            WorkerEvent::CompressedSummary { summary, .. } => Self::TurnCompleted {
                provider,
                summary: Some(summary),
            },
            WorkerEvent::NeedsAnswer { question, .. } => Self::TextDelta {
                provider,
                text: question,
            },
            WorkerEvent::Completed { summary } => Self::TurnCompleted {
                provider,
                summary: Some(summary),
            },
            WorkerEvent::Failed { error } => Self::Error {
                provider,
                message: error,
            },
        }
    }
}

/// Normalizes a single NDJSON / text line from any supported provider into `AgentStreamEvent`s.
pub fn parse_stream_line(provider: StreamProvider, line: &str) -> Vec<AgentStreamEvent> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        if let Some(rest) = trimmed.strip_prefix("diff --git ") {
            return vec![AgentStreamEvent::DiffDelta {
                provider,
                path: rest.to_string(),
                patch: trimmed.to_string(),
            }];
        }
        return vec![AgentStreamEvent::TextDelta {
            provider,
            text: trimmed.to_string(),
        }];
    };

    match provider {
        StreamProvider::Claude => parse_claude_json(provider, &val),
        StreamProvider::Codex => parse_codex_json(provider, &val),
        StreamProvider::Gemini => parse_gemini_json(provider, &val),
        StreamProvider::CodeRabbit => parse_coderabbit_json(provider, &val),
        StreamProvider::Ollama => parse_ollama_json(provider, &val),
    }
}

fn parse_claude_json(provider: StreamProvider, val: &Value) -> Vec<AgentStreamEvent> {
    let kind = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match kind {
        "system" => vec![AgentStreamEvent::TurnStarted {
            provider,
            session_id: val
                .get("session_id")
                .and_then(|v| v.as_str())
                .map(str::to_string),
        }],
        "assistant" => {
            let mut out = Vec::new();
            if let Some(content) = val
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_array())
            {
                for item in content {
                    match item.get("type").and_then(|t| t.as_str()) {
                        Some("tool_use") => out.push(AgentStreamEvent::ToolCall {
                            provider,
                            tool_name: item
                                .get("name")
                                .and_then(|n| n.as_str())
                                .unwrap_or("tool")
                                .to_string(),
                            arguments: item.get("input").map(|i| i.to_string()),
                            output: None,
                        }),
                        Some("text") => {
                            if let Some(text) = item.get("text").and_then(|t| t.as_str()) {
                                out.push(AgentStreamEvent::TextDelta {
                                    provider,
                                    text: text.to_string(),
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
            out
        }
        "result" => vec![AgentStreamEvent::TurnCompleted {
            provider,
            summary: val
                .get("result")
                .and_then(|v| v.as_str())
                .map(str::to_string),
        }],
        "error" => vec![AgentStreamEvent::Error {
            provider,
            message: val
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(|m| m.as_str())
                .unwrap_or("Claude stream error")
                .to_string(),
        }],
        _ => Vec::new(),
    }
}

fn parse_codex_json(provider: StreamProvider, val: &Value) -> Vec<AgentStreamEvent> {
    let kind = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match kind {
        "thread.started" | "turn.started" => vec![AgentStreamEvent::TurnStarted {
            provider,
            session_id: val
                .get("thread_id")
                .and_then(|v| v.as_str())
                .map(str::to_string),
        }],
        "item.completed" => {
            let item = val.get("item").unwrap_or(&Value::Null);
            let item_type = item.get("type").and_then(|t| t.as_str()).unwrap_or("");
            match item_type {
                "command_execution" | "mcp_tool_call" => vec![AgentStreamEvent::ToolCall {
                    provider,
                    tool_name: item
                        .get("command")
                        .or_else(|| item.get("tool"))
                        .and_then(|v| v.as_str())
                        .unwrap_or(item_type)
                        .to_string(),
                    arguments: None,
                    output: item
                        .get("aggregated_output")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                }],
                "file_change" => vec![AgentStreamEvent::DiffDelta {
                    provider,
                    path: item
                        .get("path")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    patch: item
                        .get("diff")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                }],
                "agent_message" => vec![AgentStreamEvent::TextDelta {
                    provider,
                    text: item
                        .get("text")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                }],
                _ => Vec::new(),
            }
        }
        "turn.completed" => vec![AgentStreamEvent::TurnCompleted {
            provider,
            summary: None,
        }],
        "error" | "turn.failed" => vec![AgentStreamEvent::Error {
            provider,
            message: val
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("Codex error")
                .to_string(),
        }],
        _ => Vec::new(),
    }
}

fn parse_gemini_json(provider: StreamProvider, val: &Value) -> Vec<AgentStreamEvent> {
    let kind = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match kind {
        "init" => vec![AgentStreamEvent::TurnStarted {
            provider,
            session_id: val
                .get("session_id")
                .and_then(|v| v.as_str())
                .map(str::to_string),
        }],
        "tool_use" => vec![AgentStreamEvent::ToolCall {
            provider,
            tool_name: val
                .get("tool_name")
                .and_then(|v| v.as_str())
                .unwrap_or("tool")
                .to_string(),
            arguments: val.get("parameters").map(|p| p.to_string()),
            output: None,
        }],
        "message" => vec![AgentStreamEvent::TextDelta {
            provider,
            text: val
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        }],
        "result" => vec![AgentStreamEvent::TurnCompleted {
            provider,
            summary: val
                .get("status")
                .and_then(|v| v.as_str())
                .map(str::to_string),
        }],
        "error" => vec![AgentStreamEvent::Error {
            provider,
            message: val
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("Gemini error")
                .to_string(),
        }],
        _ => Vec::new(),
    }
}

fn parse_coderabbit_json(provider: StreamProvider, val: &Value) -> Vec<AgentStreamEvent> {
    let kind = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match kind {
        "comment" | "finding" => {
            let file = val
                .get("file")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let body = val
                .get("body")
                .or_else(|| val.get("message"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if let Some(patch) = val.get("patch").and_then(|v| v.as_str()) {
                vec![AgentStreamEvent::DiffDelta {
                    provider,
                    path: file,
                    patch: patch.to_string(),
                }]
            } else {
                vec![AgentStreamEvent::TextDelta {
                    provider,
                    text: if file.is_empty() {
                        body
                    } else {
                        format!("{file}: {body}")
                    },
                }]
            }
        }
        "summary" | "done" => vec![AgentStreamEvent::TurnCompleted {
            provider,
            summary: val
                .get("message")
                .and_then(|v| v.as_str())
                .map(str::to_string),
        }],
        "error" => vec![AgentStreamEvent::Error {
            provider,
            message: val
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("CodeRabbit error")
                .to_string(),
        }],
        _ => Vec::new(),
    }
}

fn parse_ollama_json(provider: StreamProvider, val: &Value) -> Vec<AgentStreamEvent> {
    if let Some(err) = val.get("error").and_then(|v| v.as_str()) {
        return vec![AgentStreamEvent::Error {
            provider,
            message: err.to_string(),
        }];
    }
    let mut out = Vec::new();
    if let Some(text) = val
        .get("message")
        .and_then(|m| m.get("content"))
        .or_else(|| val.get("response"))
        .and_then(|v| v.as_str())
        && !text.is_empty()
    {
        out.push(AgentStreamEvent::TextDelta {
            provider,
            text: text.to_string(),
        });
    }
    if let Some(calls) = val
        .get("message")
        .and_then(|m| m.get("tool_calls"))
        .and_then(|v| v.as_array())
    {
        for c in calls {
            let fn_obj = c.get("function").unwrap_or(&Value::Null);
            out.push(AgentStreamEvent::ToolCall {
                provider,
                tool_name: fn_obj
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("tool")
                    .to_string(),
                arguments: fn_obj.get("arguments").map(|a| a.to_string()),
                output: None,
            });
        }
    }
    if val.get("done").and_then(|v| v.as_bool()) == Some(true) {
        out.push(AgentStreamEvent::TurnCompleted {
            provider,
            summary: None,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_all_five_providers() {
        assert!(matches!(
            parse_stream_line(
                StreamProvider::Claude,
                r#"{"type":"system","session_id":"s1"}"#
            )[0],
            AgentStreamEvent::TurnStarted {
                provider: StreamProvider::Claude,
                ..
            }
        ));
        assert!(matches!(
            parse_stream_line(
                StreamProvider::Codex,
                r#"{"type":"item.completed","item":{"type":"file_change","path":"src/lib.rs","diff":"+hi"}}"#
            )[0],
            AgentStreamEvent::DiffDelta {
                provider: StreamProvider::Codex,
                ..
            }
        ));
        assert!(matches!(
            parse_stream_line(
                StreamProvider::Gemini,
                r#"{"type":"tool_use","tool_name":"read_file","parameters":{"path":"a.rs"}}"#
            )[0],
            AgentStreamEvent::ToolCall {
                provider: StreamProvider::Gemini,
                ..
            }
        ));
        assert!(matches!(
            parse_stream_line(
                StreamProvider::CodeRabbit,
                r#"{"type":"finding","file":"a.rs","patch":"-1\n+2"}"#
            )[0],
            AgentStreamEvent::DiffDelta {
                provider: StreamProvider::CodeRabbit,
                ..
            }
        ));
        let ollama = parse_stream_line(
            StreamProvider::Ollama,
            r#"{"message":{"content":"hello"},"done":true}"#,
        );
        assert_eq!(ollama.len(), 2);
        assert!(matches!(ollama[1], AgentStreamEvent::TurnCompleted { .. }));
    }
}
