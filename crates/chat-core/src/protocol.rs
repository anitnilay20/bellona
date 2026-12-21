//! Claude Code's stream-json protocol: what `claude -p --output-format stream-json
//! --input-format stream-json` writes (one JSON object per line), parsed into [`Event`]s,
//! and the lines written back to it.
//!
//! Parsing is deliberately tolerant. Claude Code adds fields and event types often, so
//! lines are read as JSON values and only the fields used here are picked out; anything
//! unknown becomes [`Event::Other`] rather than an error.
//!
//! The shapes, as seen from Claude Code 2.1:
//!
//! - `system` lines: `init` (session id, model, tools, permission mode), `status`
//!   (`requesting`, a permission mode change), `thinking_tokens`, `task_summary` (a short
//!   description of what's happening), `compact_boundary`, hook events.
//! - `stream_event` lines (with `--include-partial-messages`): the Messages API's stream
//!   events (`message_start`, `content_block_start`/`delta`/`stop`, `message_delta`).
//! - `assistant` lines: a finished content block (one block per line, sharing the message
//!   id).
//! - `user` lines: tool results (with a `tool_use_result` holding structured details), and
//!   messages of subagents.
//! - `result`: the end of a turn, with cost, duration and usage.
//! - `control_request` / `control_response` / `control_cancel_request`: the control
//!   channel, both ways. Claude Code asks `can_use_tool` when a tool needs permission;
//!   the host sends `initialize`, `interrupt`, `set_permission_mode` and `set_model`.

use serde_json::{Value, json};

pub use crate::agent::event::{
    Block, Delta, ImageData, Init, PermissionAnswer, PermissionRequest, TurnResult, Usage,
    UserBlock,
};

/// A parsed line.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// `system/init`: sent when a session starts, and again after a model change.
    Init(Init),
    /// `system/status`: `requesting` while waiting for the model; a permission mode change.
    Status {
        status: Option<String>,
        permission_mode: Option<String>,
    },
    /// Estimated thinking tokens so far in the current message.
    ThinkingTokens(u64),
    /// A short description of what the agent is doing (`None` when done).
    TaskSummary(Option<String>),
    /// The conversation was compacted.
    CompactBoundary,
    /// A message started streaming.
    MessageStart {
        message_id: String,
        model: Option<String>,
        parent: Option<String>,
    },
    /// A content block started streaming.
    BlockStart {
        message_id: String,
        index: usize,
        block: Block,
        parent: Option<String>,
    },
    /// More of a streaming block.
    BlockDelta {
        message_id: String,
        index: usize,
        delta: Delta,
    },
    /// A streaming block ended.
    BlockStop { message_id: String, index: usize },
    /// The message's stop reason and usage.
    MessageDelta {
        message_id: String,
        stop_reason: Option<String>,
        usage: Usage,
    },
    /// A finished assistant content block (or several).
    Assistant {
        message_id: String,
        model: Option<String>,
        blocks: Vec<Block>,
        parent: Option<String>,
        error: Option<String>,
    },
    /// Tool results, or text from a subagent or a command.
    User {
        blocks: Vec<UserBlock>,
        parent: Option<String>,
        tool_use_result: Option<Value>,
        meta: bool,
        /// The message's id in the session (what rewinding goes back to).
        uuid: Option<String>,
        /// Claude Code echoing a message the host sent (`--replay-user-messages`).
        replay: bool,
    },
    /// The end of a turn.
    Result(TurnResult),
    /// Rate limit information.
    RateLimit(Value),
    /// A request from Claude Code (permission to use a tool, …).
    ControlRequest {
        request_id: String,
        request: ControlRequest,
    },
    /// The answer to one of the host's requests.
    ControlResponse {
        request_id: String,
        result: Result<Value, String>,
    },
    /// Claude Code no longer needs the answer to a request it sent.
    ControlCancel { request_id: String },
    /// Anything else, by type (and subtype).
    Other(String),
}

/// A request from Claude Code.
#[derive(Clone, Debug, PartialEq)]
pub enum ControlRequest {
    CanUseTool(PermissionRequest),
    /// Some other request, by subtype (answered with an error).
    Other(String),
}

/// Parses one line of output. `None` for blank lines and lines that aren't JSON objects
/// (Claude Code writes nothing else to stdout, but a wrapper script might).
pub fn parse_line(line: &str) -> Option<Event> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    v.is_object().then(|| parse_value(&v))
}

fn str_of(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Parses a line already read as JSON (also used for saved transcripts, which share the
/// `user`/`assistant` shapes).
pub fn parse_value(v: &Value) -> Event {
    let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
    let parent = str_of(v, "parent_tool_use_id");
    match kind {
        "system" => parse_system(v),
        "stream_event" => parse_stream_event(v, parent),
        "assistant" => {
            let message = v.get("message").cloned().unwrap_or(Value::Null);
            let blocks = message
                .get("content")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(parse_block).collect())
                .unwrap_or_default();
            // API errors arrive as assistant messages flagged `isApiErrorMessage` (saved
            // transcripts) or with an `error` field.
            let error = match v.get("error") {
                Some(Value::String(e)) => Some(e.clone()),
                Some(Value::Object(_)) => Some(v["error"].to_string()),
                _ if v.get("isApiErrorMessage").and_then(Value::as_bool) == Some(true) => Some(
                    message
                        .get("content")
                        .and_then(Value::as_array)
                        .and_then(|a| a.iter().find_map(|b| b.get("text").and_then(Value::as_str)))
                        .unwrap_or("API error")
                        .to_string(),
                ),
                _ => None,
            };
            Event::Assistant {
                message_id: str_of(&message, "id").unwrap_or_default(),
                model: str_of(&message, "model"),
                blocks,
                parent,
                error,
            }
        }
        "user" => {
            let message = v.get("message").cloned().unwrap_or(Value::Null);
            let blocks = match message.get("content") {
                Some(Value::String(s)) => vec![UserBlock::Text(s.clone())],
                Some(Value::Array(a)) => a.iter().filter_map(parse_user_block).collect(),
                _ => Vec::new(),
            };
            Event::User {
                blocks,
                parent,
                tool_use_result: v
                    .get("tool_use_result")
                    .or_else(|| v.get("toolUseResult"))
                    .cloned(),
                meta: v.get("isMeta").and_then(Value::as_bool).unwrap_or(false)
                    || v.get("isCompactSummary")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                uuid: str_of(v, "uuid"),
                replay: v.get("isReplay").and_then(Value::as_bool).unwrap_or(false),
            }
        }
        "result" => Event::Result(TurnResult {
            subtype: str_of(v, "subtype").unwrap_or_default(),
            is_error: v.get("is_error").and_then(Value::as_bool).unwrap_or(false),
            result: str_of(v, "result"),
            session_id: str_of(v, "session_id").unwrap_or_default(),
            cost_usd: v
                .get("total_cost_usd")
                .and_then(Value::as_f64)
                .unwrap_or(0.0),
            duration_ms: v.get("duration_ms").and_then(Value::as_u64).unwrap_or(0),
            num_turns: v.get("num_turns").and_then(Value::as_u64).unwrap_or(0),
            usage: v.get("usage").map(Usage::parse).unwrap_or_default(),
            denials: v
                .get("permission_denials")
                .and_then(Value::as_array)
                .map_or(0, Vec::len),
        }),
        "rate_limit_event" => {
            Event::RateLimit(v.get("rate_limit_info").cloned().unwrap_or(Value::Null))
        }
        "control_request" => {
            let request = v.get("request").cloned().unwrap_or(Value::Null);
            let subtype = str_of(&request, "subtype").unwrap_or_default();
            let request = if subtype == "can_use_tool" {
                ControlRequest::CanUseTool(PermissionRequest {
                    tool_name: str_of(&request, "tool_name").unwrap_or_default(),
                    display_name: str_of(&request, "display_name"),
                    input: request.get("input").cloned().unwrap_or(Value::Null),
                    description: str_of(&request, "description"),
                    suggestions: request
                        .get("permission_suggestions")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                    tool_use_id: str_of(&request, "tool_use_id"),
                    reason: str_of(&request, "decision_reason")
                        .or_else(|| str_of(&request, "blocked_path")),
                })
            } else {
                ControlRequest::Other(subtype)
            };
            Event::ControlRequest {
                request_id: str_of(v, "request_id").unwrap_or_default(),
                request,
            }
        }
        "control_response" => {
            let response = v.get("response").cloned().unwrap_or(Value::Null);
            let request_id = str_of(&response, "request_id").unwrap_or_default();
            let result = if str_of(&response, "subtype").as_deref() == Some("error") {
                Err(str_of(&response, "error").unwrap_or_else(|| "error".into()))
            } else {
                Ok(response.get("response").cloned().unwrap_or(Value::Null))
            };
            Event::ControlResponse { request_id, result }
        }
        "control_cancel_request" => Event::ControlCancel {
            request_id: str_of(v, "request_id").unwrap_or_default(),
        },
        other => Event::Other(other.to_string()),
    }
}

fn parse_system(v: &Value) -> Event {
    match v.get("subtype").and_then(Value::as_str).unwrap_or("") {
        "init" => Event::Init(Init {
            session_id: str_of(v, "session_id").unwrap_or_default(),
            model: str_of(v, "model").unwrap_or_default(),
            cwd: str_of(v, "cwd").unwrap_or_default(),
            permission_mode: str_of(v, "permissionMode").unwrap_or_default(),
            tools: strings(v, "tools"),
            slash_commands: strings(v, "slash_commands"),
            mcp_servers: v
                .get("mcp_servers")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|s| {
                            (
                                str_of(s, "name").unwrap_or_default(),
                                str_of(s, "status").unwrap_or_default(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
            version: str_of(v, "claude_code_version").unwrap_or_default(),
        }),
        "status" => Event::Status {
            status: str_of(v, "status"),
            permission_mode: str_of(v, "permissionMode"),
        },
        "thinking_tokens" => Event::ThinkingTokens(
            v.get("estimated_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        ),
        "task_summary" => Event::TaskSummary(str_of(v, "detail")),
        "compact_boundary" => Event::CompactBoundary,
        other => Event::Other(format!("system/{other}")),
    }
}

fn parse_stream_event(v: &Value, parent: Option<String>) -> Event {
    let event = v.get("event").cloned().unwrap_or(Value::Null);
    let message_id = str_of(v, "api_message_id")
        .or_else(|| event.get("message").and_then(|m| str_of(m, "id")))
        .unwrap_or_default();
    let index = event.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
    match event.get("type").and_then(Value::as_str).unwrap_or("") {
        "message_start" => Event::MessageStart {
            model: event.get("message").and_then(|m| str_of(m, "model")),
            message_id,
            parent,
        },
        "content_block_start" => Event::BlockStart {
            message_id,
            index,
            block: event
                .get("content_block")
                .map(parse_block)
                .unwrap_or(Block::Other(String::new())),
            parent,
        },
        "content_block_delta" => {
            let d = event.get("delta").cloned().unwrap_or(Value::Null);
            let delta = match d.get("type").and_then(Value::as_str).unwrap_or("") {
                "text_delta" => Delta::Text(str_of(&d, "text").unwrap_or_default()),
                "thinking_delta" => Delta::Thinking(str_of(&d, "thinking").unwrap_or_default()),
                "input_json_delta" => {
                    Delta::InputJson(str_of(&d, "partial_json").unwrap_or_default())
                }
                _ => Delta::Other,
            };
            Event::BlockDelta {
                message_id,
                index,
                delta,
            }
        }
        "content_block_stop" => Event::BlockStop { message_id, index },
        "message_delta" => Event::MessageDelta {
            message_id,
            stop_reason: event.get("delta").and_then(|d| str_of(d, "stop_reason")),
            usage: event.get("usage").map(Usage::parse).unwrap_or_default(),
        },
        other => Event::Other(format!("stream_event/{other}")),
    }
}

fn parse_block(b: &Value) -> Block {
    match b.get("type").and_then(Value::as_str).unwrap_or("") {
        "text" => Block::Text(str_of(b, "text").unwrap_or_default()),
        "thinking" => Block::Thinking(str_of(b, "thinking").unwrap_or_default()),
        "tool_use" | "server_tool_use" | "mcp_tool_use" => Block::ToolUse {
            id: str_of(b, "id").unwrap_or_default(),
            name: str_of(b, "name").unwrap_or_default(),
            input: b.get("input").cloned().unwrap_or(Value::Null),
        },
        other => Block::Other(other.to_string()),
    }
}

fn parse_user_block(b: &Value) -> Option<UserBlock> {
    match b.get("type").and_then(Value::as_str)? {
        "text" => Some(UserBlock::Text(str_of(b, "text").unwrap_or_default())),
        "image" => Some(UserBlock::Image),
        "tool_result" => {
            let (content, images) = match b.get("content") {
                Some(Value::String(s)) => (s.clone(), 0),
                Some(Value::Array(parts)) => {
                    let texts: Vec<&str> = parts
                        .iter()
                        .filter_map(|p| p.get("text").and_then(Value::as_str))
                        .collect();
                    let images = parts
                        .iter()
                        .filter(|p| p.get("type").and_then(Value::as_str) == Some("image"))
                        .count();
                    (texts.join("\n"), images)
                }
                _ => (String::new(), 0),
            };
            Some(UserBlock::ToolResult {
                tool_use_id: str_of(b, "tool_use_id").unwrap_or_default(),
                content,
                is_error: b.get("is_error").and_then(Value::as_bool).unwrap_or(false),
                images,
            })
        }
        _ => None,
    }
}

// Lines to Claude Code.

/// A user message.
pub fn user_message(text: &str, images: &[ImageData]) -> Value {
    let content = if images.is_empty() {
        Value::String(text.to_string())
    } else {
        let mut blocks: Vec<Value> = images
            .iter()
            .map(|i| json!({"type": "image", "source": {"type": "base64", "media_type": i.media_type, "data": i.data}}))
            .collect();
        if !text.is_empty() {
            blocks.push(json!({"type": "text", "text": text}));
        }
        Value::Array(blocks)
    };
    json!({"type": "user", "message": {"role": "user", "content": content}, "parent_tool_use_id": null, "session_id": ""})
}

/// A control request from the host (`initialize`, `interrupt`, `set_permission_mode`
/// with `mode`, `set_model` with `model`).
pub fn control_request(request_id: &str, subtype: &str, fields: Value) -> Value {
    let mut request = json!({"subtype": subtype});
    if let (Some(r), Value::Object(f)) = (request.as_object_mut(), fields) {
        r.extend(f);
    }
    json!({"type": "control_request", "request_id": request_id, "request": request})
}

/// A successful control response with `response` as its payload.
pub fn control_response(request_id: &str, response: Value) -> Value {
    json!({"type": "control_response", "response": {"subtype": "success", "request_id": request_id, "response": response}})
}

/// An error control response (for requests the host doesn't handle).
pub fn control_error(request_id: &str, error: &str) -> Value {
    json!({"type": "control_response", "response": {"subtype": "error", "request_id": request_id, "error": error}})
}

/// The response payload for a permission answer.
pub fn permission_response(answer: &PermissionAnswer) -> Value {
    match answer {
        PermissionAnswer::Allow { input, remember } => {
            let mut r = json!({"behavior": "allow", "updatedInput": input});
            if !remember.is_empty() {
                r["updatedPermissions"] = Value::Array(remember.clone());
            }
            r
        }
        PermissionAnswer::Deny { message, interrupt } => {
            let mut r = json!({"behavior": "deny", "message": message});
            if *interrupt {
                r["interrupt"] = Value::Bool(true);
            }
            r
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_readings_reach_the_app() {
        let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","utilization":0.93,"resetsAt":1767225600,"rateLimitType":"five_hour"},"session_id":"s"}"#;
        let event = parse_line(line).expect("parsed");
        let crate::agent::AgentEvent::RateLimit(info) = crate::agent::AgentEvent::from(event)
        else {
            panic!("not a rate limit");
        };
        assert_eq!(info["utilization"], 0.93);
        assert_eq!(info["resetsAt"], 1767225600);
    }

    #[test]
    fn parses_stream_events() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"command\": \"ls"}},"parent_tool_use_id":null,"api_message_id":"msg_1"}"#;
        assert_eq!(
            parse_line(line),
            Some(Event::BlockDelta {
                message_id: "msg_1".into(),
                index: 1,
                delta: Delta::InputJson("{\"command\": \"ls".into())
            })
        );
        let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"Read","input":{}}},"api_message_id":"msg_1"}"#;
        assert!(matches!(
            parse_line(start),
            Some(Event::BlockStart {
                block: Block::ToolUse { .. },
                index: 0,
                ..
            })
        ));
    }

    #[test]
    fn parses_tool_results_and_permission_requests() {
        let user = r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_1","type":"tool_result","content":[{"type":"text","text":"a"},{"type":"text","text":"b"}],"is_error":true}]},"parent_tool_use_id":null,"tool_use_result":{"stdout":"a"}}"#;
        let Some(Event::User {
            blocks,
            tool_use_result,
            ..
        }) = parse_line(user)
        else {
            panic!()
        };
        assert_eq!(
            blocks,
            [UserBlock::ToolResult {
                tool_use_id: "toolu_1".into(),
                content: "a\nb".into(),
                is_error: true,
                images: 0
            }]
        );
        assert_eq!(tool_use_result, Some(json!({"stdout": "a"})));

        let req = r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"rm x"},"description":"Delete x","permission_suggestions":[{"type":"addRules"}],"tool_use_id":"toolu_2"}}"#;
        let Some(Event::ControlRequest {
            request_id,
            request: ControlRequest::CanUseTool(p),
        }) = parse_line(req)
        else {
            panic!()
        };
        assert_eq!(request_id, "r1");
        assert_eq!(
            (
                p.tool_name.as_str(),
                p.description.as_deref(),
                p.suggestions.len()
            ),
            ("Bash", Some("Delete x"), 1)
        );
    }

    #[test]
    fn parses_results_and_control_responses() {
        let r = r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s","total_cost_usd":0.25,"duration_ms":1200,"num_turns":3,"usage":{"input_tokens":4,"output_tokens":9},"permission_denials":[{}]}"#;
        let Some(Event::Result(t)) = parse_line(r) else {
            panic!()
        };
        assert_eq!(
            (t.cost_usd, t.duration_ms, t.usage.output_tokens, t.denials),
            (0.25, 1200, 9, 1)
        );
        let ok = r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_2","response":{"mode":"acceptEdits"}}}"#;
        assert_eq!(
            parse_line(ok),
            Some(Event::ControlResponse {
                request_id: "req_2".into(),
                result: Ok(json!({"mode": "acceptEdits"}))
            })
        );
        let err = r#"{"type":"control_response","response":{"subtype":"error","request_id":"req_3","error":"nope"}}"#;
        assert_eq!(
            parse_line(err),
            Some(Event::ControlResponse {
                request_id: "req_3".into(),
                result: Err("nope".into())
            })
        );
        assert_eq!(parse_line("not json"), None);
        assert_eq!(
            parse_line(r#"{"type":"brand_new"}"#),
            Some(Event::Other("brand_new".into()))
        );
    }

    #[test]
    fn writes_messages_and_answers() {
        let m = user_message(
            "hi",
            &[ImageData {
                media_type: "image/png".into(),
                data: "AAAA".into(),
            }],
        );
        assert_eq!(
            m["message"]["content"][0]["source"]["media_type"],
            "image/png"
        );
        assert_eq!(m["message"]["content"][1]["text"], "hi");
        assert_eq!(user_message("hi", &[])["message"]["content"], "hi");
        let c = control_request("req_1", "set_model", json!({"model": "opus"}));
        assert_eq!(
            c["request"],
            json!({"subtype": "set_model", "model": "opus"})
        );
        let allow = permission_response(&PermissionAnswer::Allow {
            input: json!({"a": 1}),
            remember: vec![json!({"type": "setMode"})],
        });
        assert_eq!(
            allow,
            json!({"behavior": "allow", "updatedInput": {"a": 1}, "updatedPermissions": [{"type": "setMode"}]})
        );
        let deny = permission_response(&PermissionAnswer::Deny {
            message: "no".into(),
            interrupt: true,
        });
        assert_eq!(
            deny,
            json!({"behavior": "deny", "message": "no", "interrupt": true})
        );
    }
}
