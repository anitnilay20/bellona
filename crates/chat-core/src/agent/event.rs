//! What every agent backend reports, in one shape: the chat draws only these.
//!
//! A backend turns its agent's own output (Claude Code's stream-json, ACP updates,
//! Codex's JSONL, CodeRabbit's NDJSON, a plain program's stdout) into [`AgentEvent`]s.
//! Tool calls use the chat's tool names and inputs (`Bash` with `command`, `Read`,
//! `Edit` and `Write` with `file_path`, `Grep`, `WebFetch`, `TodoWrite`, …; see
//! [`crate::tools`]), so every agent's calls get the same cards and diffs.

use serde_json::Value;

pub use crate::transcript::NoticeKind;

/// One thing an agent reported.
#[derive(Clone, Debug, PartialEq)]
pub enum AgentEvent {
    /// A session started (or its settings changed).
    SessionStarted(Init),
    /// `requesting` while waiting for the model, `compacting`; a permission mode change.
    Status {
        status: Option<String>,
        permission_mode: Option<String>,
    },
    /// Estimated thinking tokens so far in the current message.
    ThinkingTokens(u64),
    /// A short description of what the agent is doing (`None` when done).
    Activity(Option<String>),
    /// The conversation was compacted.
    Compacted,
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
    MessageEnd {
        message_id: String,
        stop_reason: Option<String>,
        usage: Usage,
    },
    /// Finished content blocks of a message. A tool call already shown (same id) is
    /// updated: its name and input.
    Message {
        message_id: String,
        model: Option<String>,
        blocks: Vec<Block>,
        parent: Option<String>,
        error: Option<String>,
    },
    /// Tool results, or text from a subagent or a command.
    UserMessage {
        blocks: Vec<UserBlock>,
        parent: Option<String>,
        /// Structured details of a single tool result (Bash's stdout and stderr, an
        /// edit's patch, …).
        details: Option<Value>,
        meta: bool,
        /// The message's id in the session (what rewinding goes back to).
        uuid: Option<String>,
        /// The agent echoing a message the chat sent.
        replay: bool,
    },
    /// The end of a turn.
    TurnEnd(TurnResult),
    /// The agent asks to run a tool.
    Permission {
        request_id: String,
        request: PermissionRequest,
    },
    /// The agent no longer needs the answer to a permission request.
    PermissionCancelled { request_id: String },
    /// A note from the backend.
    Notice { kind: NoticeKind, text: String },
    /// The slash commands the agent offers now.
    Commands(Vec<SlashCommand>),
    /// A usage-window reading, as the agent sends it (Claude Code's `rate_limit_info`:
    /// `status`, `utilization`, `resetsAt`, `rateLimitType`).
    RateLimit(Value),
    /// Anything else, by type.
    Other(String),
}

/// What `system/init` says about the session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Init {
    pub session_id: String,
    pub model: String,
    pub cwd: String,
    pub permission_mode: String,
    pub tools: Vec<String>,
    pub slash_commands: Vec<String>,
    pub mcp_servers: Vec<(String, String)>,
    pub version: String,
}

/// A content block of an assistant message.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Text(String),
    Thinking(String),
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    /// Server tools, redacted thinking, …: shown by type only.
    Other(String),
}

/// A streamed piece of a block.
#[derive(Clone, Debug, PartialEq)]
pub enum Delta {
    Text(String),
    Thinking(String),
    /// Part of a tool call's input, as JSON text.
    InputJson(String),
    Other,
}

/// A content block of a user message.
#[derive(Clone, Debug, PartialEq)]
pub enum UserBlock {
    Text(String),
    ToolResult {
        tool_use_id: String,
        content: String,
        is_error: bool,
        images: usize,
    },
    Image,
}

/// Token counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub cache_creation_input_tokens: u64,
}

impl Usage {
    pub(crate) fn parse(v: &Value) -> Self {
        let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
        Usage {
            input_tokens: n("input_tokens"),
            output_tokens: n("output_tokens"),
            cache_read_input_tokens: n("cache_read_input_tokens"),
            cache_creation_input_tokens: n("cache_creation_input_tokens"),
        }
    }

    /// Everything the model read: the context's size.
    pub fn context(&self) -> u64 {
        self.input_tokens + self.cache_read_input_tokens + self.cache_creation_input_tokens
    }
}

/// The end of a turn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TurnResult {
    /// `success`, `error_during_execution` (also after an interrupt), `error_max_turns`, …
    pub subtype: String,
    pub is_error: bool,
    /// The final text, on success.
    pub result: Option<String>,
    pub session_id: String,
    pub cost_usd: f64,
    pub duration_ms: u64,
    pub num_turns: u64,
    pub usage: Usage,
    /// Tool calls the user denied during the turn.
    pub denials: usize,
}

/// Permission to run a tool.
#[derive(Clone, Debug, PartialEq)]
pub struct PermissionRequest {
    pub tool_name: String,
    pub display_name: Option<String>,
    pub input: Value,
    /// Claude Code's description of the call ("Delete main.rs in the working directory").
    pub description: Option<String>,
    /// Rules Claude Code proposes for "always allow" (sent back as `updatedPermissions`).
    pub suggestions: Vec<Value>,
    pub tool_use_id: Option<String>,
    /// Why it asks, when Claude Code says (a path outside the project, …).
    pub reason: Option<String>,
}

/// An image to send with a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageData {
    /// `image/png`, `image/jpeg`, `image/gif` or `image/webp`.
    pub media_type: String,
    /// Base64.
    pub data: String,
}

/// The answer to a permission request.
#[derive(Clone, Debug, PartialEq)]
pub enum PermissionAnswer {
    /// Run it, with this input (the original, or edited: AskUserQuestion's answers go
    /// here). `remember` holds rules from the request's suggestions to keep.
    Allow { input: Value, remember: Vec<Value> },
    /// Don't. The message goes to the model; `interrupt` also ends the turn.
    Deny { message: String, interrupt: bool },
}
/// The permission decision actually sent to the agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionOutcome {
    Allowed,
    Denied,
    Cancelled,
}

impl PermissionOutcome {
    pub(super) fn selected(answer: &PermissionAnswer) -> Self {
        match answer {
            PermissionAnswer::Allow { .. } => Self::Allowed,
            PermissionAnswer::Deny { .. } => Self::Denied,
        }
    }
}

/// A slash command an agent offers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlashCommand {
    /// Without the slash.
    pub name: String,
    pub description: String,
    pub argument_hint: String,
}
