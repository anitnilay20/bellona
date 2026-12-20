//! The conversation as the screen shows it, built from any backend's [`AgentEvent`]s.
//!
//! [`Transcript::apply`] folds each event in:
//!
//! - Streamed blocks (`BlockStart`/`BlockDelta`) appear as they arrive; the finished
//!   `Assistant` block that follows replaces the streamed text (it's authoritative, and
//!   covers runs without `--include-partial-messages`).
//! - Tool calls are matched to their results by id, and to permission requests by
//!   `tool_use_id`.
//! - What subagents do (events with a `parent_tool_use_id`) nests inside the tool call
//!   that started them.
//! - A `Result` ends the turn: streaming stops, unfinished tool calls are marked
//!   interrupted, and a [`Entry::TurnEnd`] records time and cost.
//!
//! Changed top-level entries are tracked so a view can re-measure only those
//! ([`Transcript::take_dirty`]).

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::Value;

use super::agent::event::{
    AgentEvent, Block, Delta, Init, PermissionOutcome, PermissionRequest, TurnResult, UserBlock,
};

/// One item of the conversation.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum Entry {
    /// Something the user sent. `uuid` is its id in the session, once Claude Code has
    /// said it (rewinding needs it).
    User {
        text: String,
        images: usize,
        uuid: Option<String>,
    },
    /// The agent's text (markdown).
    Text {
        text: String,
        streaming: bool,
    },
    /// The agent's thinking (a summary, or empty when Claude Code doesn't show it).
    Thinking {
        text: String,
        streaming: bool,
    },
    Tool(ToolCall),
    /// A note from the app or Claude Code: an error, "interrupted", "compacted".
    Notice {
        kind: NoticeKind,
        text: String,
    },
    /// The end of a turn.
    TurnEnd(TurnEnd),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Warning,
    Error,
}

/// The end of a turn.
#[derive(Clone, Debug, PartialEq)]
pub struct TurnEnd {
    pub duration_ms: u64,
    /// What this turn cost.
    pub cost_usd: f64,
    pub interrupted: bool,
    pub is_error: bool,
}

/// A tool call, its result, and (for subagents) what happened inside it.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// The input (`Null` until it's complete; see `input_json`).
    pub input: Value,
    /// The input as streamed so far.
    pub input_json: String,
    pub state: ToolState,
    pub output: Option<ToolOutput>,
    /// A subagent's own text, thinking and tool calls.
    pub children: Vec<Entry>,
}

impl ToolCall {
    /// The input, or as much of it as can be read while it streams.
    pub fn input_or_partial(&self) -> Value {
        if !self.input.is_null() && self.input != Value::Object(Default::default()) {
            return self.input.clone();
        }
        partial_json(&self.input_json).unwrap_or(Value::Null)
    }

    pub fn is_finished(&self) -> bool {
        matches!(
            self.state,
            ToolState::Done | ToolState::Failed | ToolState::Denied | ToolState::Interrupted
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolState {
    /// The model is still writing the input.
    Streaming,
    Running,
    /// Waiting for the user's permission.
    Waiting,
    Done,
    Failed,
    Denied,
    /// The turn ended without a result.
    Interrupted,
}

/// What a tool returned.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolOutput {
    pub text: String,
    pub is_error: bool,
    pub images: usize,
    /// Claude Code's structured result (`tool_use_result`): Bash's stdout and stderr, an
    /// edit's patch, …
    pub details: Option<Value>,
}

/// A permission request waiting for the user.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingPermission {
    pub request_id: String,
    pub request: PermissionRequest,
}

/// A todo from the agent's TodoWrite list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Todo {
    pub content: String,
    /// `pending`, `in_progress` or `completed`.
    pub status: String,
    pub active_form: Option<String>,
}

/// What Claude Code said about the session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionInfo {
    pub init: Init,
    /// The permission mode (from `init`, then status changes).
    pub permission_mode: String,
    /// Tokens in the context after the last request.
    pub context_tokens: u64,
}

/// Where an entry lives: top level, or inside a subagent's tool call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Loc {
    top: usize,
    child: Option<usize>,
}

#[derive(Default)]
pub struct Transcript {
    entries: Vec<Entry>,
    /// Streaming blocks by (message id, index).
    live: HashMap<(String, usize), Loc>,
    /// Blocks created while streaming, per message, in order: finished blocks are matched
    /// against these.
    streamed: HashMap<String, Vec<Loc>>,
    confirmed: HashSet<Loc>,
    tools: HashMap<String, Loc>,
    pending: Vec<PendingPermission>,
    todos: Vec<Todo>,
    info: SessionInfo,
    busy: bool,
    interrupting: bool,
    activity: Option<String>,
    thinking_tokens: u64,
    /// The cost Claude Code reported last (it adds up over the process's life).
    process_cost: f64,
    /// The cost of earlier processes of this session.
    earlier_cost: f64,
    /// Building from a saved transcript: user text is the user's, not a note.
    history: bool,
    dirty: BTreeSet<usize>,
}

impl Transcript {
    pub fn new() -> Self {
        Self::default()
    }

    /// A transcript rebuilt from saved events (see [`super::history`]).
    pub fn from_history(events: impl IntoIterator<Item = impl Into<AgentEvent>>) -> Self {
        let mut t = Self {
            history: true,
            ..Self::default()
        };
        for event in events {
            t.apply(event);
        }
        t.finish_turn(false);
        t.history = false;
        t.busy = false;
        t.pending.clear();
        t.dirty.clear();
        t
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn pending(&self) -> &[PendingPermission] {
        &self.pending
    }

    pub fn todos(&self) -> &[Todo] {
        &self.todos
    }

    pub fn info(&self) -> &SessionInfo {
        &self.info
    }

    /// Whether the agent is working on a turn.
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    /// What the agent says it's doing ("Listing files in the working directory").
    pub fn activity(&self) -> Option<&str> {
        self.activity.as_deref()
    }

    pub fn thinking_tokens(&self) -> u64 {
        self.thinking_tokens
    }

    /// The session's cost so far.
    pub fn cost_usd(&self) -> f64 {
        self.earlier_cost + self.process_cost
    }

    /// Top-level entries changed or added since the last call, in order.
    pub fn take_dirty(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.dirty).into_iter().collect()
    }

    /// The user sent a message.
    pub fn push_user(&mut self, text: impl Into<String>, images: usize) {
        self.push(Entry::User {
            text: text.into(),
            images,
            uuid: None,
        });
        self.busy = true;
        self.interrupting = false;
    }

    /// A message the user sent before this chat showed it (or from another chat on the
    /// same agent): shown like one sent here, without starting a turn.
    pub fn push_user_sent(&mut self, text: impl Into<String>) {
        self.push(Entry::User {
            text: text.into(),
            images: 0,
            uuid: None,
        });
    }

    /// A message sent later (it waited for the last turn to end) started a turn.
    pub fn set_busy(&mut self) {
        self.busy = true;
        self.interrupting = false;
    }

    pub fn push_notice(&mut self, kind: NoticeKind, text: impl Into<String>) {
        self.push(Entry::Notice {
            kind,
            text: text.into(),
        });
    }

    /// The user asked to stop the turn.
    pub fn interrupting(&mut self) {
        self.interrupting = true;
    }

    /// The agent process ended (or a new one starts for this session): its reported
    /// cost starts again from zero.
    pub fn process_ended(&mut self) {
        self.earlier_cost += self.process_cost;
        self.process_cost = 0.0;
        if self.busy {
            self.finish_turn(true);
        }
        self.busy = false;
        self.pending.clear();
    }

    /// The user answered a permission request.
    pub fn answered(&mut self, request_id: &str, allowed: bool) {
        self.record_permission_outcome(
            request_id,
            if allowed {
                PermissionOutcome::Allowed
            } else {
                PermissionOutcome::Denied
            },
        );
    }

    /// Removes the pending question and records the decision the backend sent.
    pub fn record_permission_outcome(&mut self, request_id: &str, outcome: PermissionOutcome) {
        let Some(ix) = self.pending.iter().position(|p| p.request_id == request_id) else {
            return;
        };
        let pending = self.pending.remove(ix);
        if let Some(id) = &pending.request.tool_use_id {
            self.update_tool(id, |t| {
                t.state = match outcome {
                    PermissionOutcome::Allowed => ToolState::Running,
                    PermissionOutcome::Denied => ToolState::Denied,
                    PermissionOutcome::Cancelled => ToolState::Interrupted,
                }
            });
        }
    }

    fn push(&mut self, entry: Entry) -> Loc {
        self.entries.push(entry);
        let top = self.entries.len() - 1;
        self.dirty.insert(top);
        Loc { top, child: None }
    }

    /// Adds an entry at the top level, or inside the subagent tool call `parent`.
    fn push_under(&mut self, parent: Option<&str>, entry: Entry) -> Loc {
        if let Some(parent) = parent
            && let Some(&loc) = self.tools.get(parent)
            && loc.child.is_none()
            && let Some(Entry::Tool(tool)) = self.entries.get_mut(loc.top)
        {
            tool.children.push(entry);
            self.dirty.insert(loc.top);
            return Loc {
                top: loc.top,
                child: Some(tool.children.len() - 1),
            };
        }
        self.push(entry)
    }

    fn entry_mut(&mut self, loc: Loc) -> Option<&mut Entry> {
        self.dirty.insert(loc.top);
        let top = self.entries.get_mut(loc.top)?;
        match (loc.child, top) {
            (None, top) => Some(top),
            (Some(i), Entry::Tool(tool)) => tool.children.get_mut(i),
            _ => None,
        }
    }

    fn update_tool(&mut self, id: &str, f: impl FnOnce(&mut ToolCall)) {
        if let Some(&loc) = self.tools.get(id)
            && let Some(Entry::Tool(tool)) = self.entry_mut(loc)
        {
            f(tool);
        }
    }

    /// Folds one event in. Returns whether anything visible changed.
    pub fn apply(&mut self, event: impl Into<AgentEvent>) -> bool {
        match event.into() {
            AgentEvent::SessionStarted(init) => {
                self.info.permission_mode = init.permission_mode.clone();
                self.info.init = init;
            }
            AgentEvent::Status {
                status,
                permission_mode,
            } => {
                if let Some(mode) = permission_mode {
                    self.info.permission_mode = mode;
                }
                match status.as_deref() {
                    Some("requesting") => self.busy = true,
                    Some("compacting") => {
                        self.busy = true;
                        self.activity = Some("Compacting the conversation".into());
                    }
                    _ => {}
                }
            }
            AgentEvent::ThinkingTokens(n) => self.thinking_tokens = n,
            AgentEvent::Activity(detail) => self.activity = detail,
            AgentEvent::Compacted => self.push_notice(NoticeKind::Info, "Conversation compacted"),
            AgentEvent::MessageStart { parent, .. } => {
                if parent.is_none() {
                    self.thinking_tokens = 0;
                }
                self.busy = true;
            }
            AgentEvent::BlockStart {
                message_id,
                index,
                block,
                parent,
            } => {
                let entry = match block {
                    Block::Text(text) => Entry::Text {
                        text,
                        streaming: true,
                    },
                    Block::Thinking(text) => Entry::Thinking {
                        text,
                        streaming: true,
                    },
                    Block::ToolUse { id, name, input } => Entry::Tool(ToolCall {
                        id: id.clone(),
                        name,
                        input: if input == Value::Object(Default::default()) {
                            Value::Null
                        } else {
                            input
                        },
                        input_json: String::new(),
                        state: ToolState::Streaming,
                        output: None,
                        children: Vec::new(),
                    }),
                    Block::Other(_) => return false,
                };
                let tool_id = match &entry {
                    Entry::Tool(t) => Some(t.id.clone()),
                    _ => None,
                };
                let loc = self.push_under(parent.as_deref(), entry);
                if let Some(id) = tool_id {
                    self.tools.insert(id, loc);
                }
                self.live.insert((message_id.clone(), index), loc);
                self.streamed.entry(message_id).or_default().push(loc);
            }
            AgentEvent::BlockDelta {
                message_id,
                index,
                delta,
            } => {
                let Some(&loc) = self.live.get(&(message_id, index)) else {
                    return false;
                };
                match (self.entry_mut(loc), delta) {
                    (Some(Entry::Text { text, .. }), Delta::Text(d)) => text.push_str(&d),
                    (Some(Entry::Thinking { text, .. }), Delta::Thinking(d)) => text.push_str(&d),
                    (Some(Entry::Tool(tool)), Delta::InputJson(d)) => tool.input_json.push_str(&d),
                    _ => return false,
                }
            }
            AgentEvent::BlockStop { message_id, index } => {
                let Some(loc) = self.live.remove(&(message_id, index)) else {
                    return false;
                };
                match self.entry_mut(loc) {
                    Some(Entry::Text { streaming, .. } | Entry::Thinking { streaming, .. }) => {
                        *streaming = false
                    }
                    Some(Entry::Tool(tool)) => {
                        if tool.input.is_null()
                            && let Ok(input) = serde_json::from_str(&tool.input_json)
                        {
                            tool.input = input;
                        }
                        if tool.state == ToolState::Streaming {
                            tool.state = ToolState::Running;
                        }
                    }
                    _ => {}
                }
            }
            AgentEvent::MessageEnd { usage, .. } => {
                if usage.context() > 0 {
                    self.info.context_tokens = usage.context() + usage.output_tokens;
                }
                return false;
            }
            AgentEvent::Message {
                message_id,
                blocks,
                parent,
                error,
                ..
            } => {
                if let Some(error) = error {
                    self.push_notice(NoticeKind::Error, error);
                    return true;
                }
                for block in blocks {
                    self.finish_block(&message_id, parent.as_deref(), block);
                }
            }
            AgentEvent::UserMessage {
                blocks,
                parent,
                details: tool_use_result,
                meta,
                uuid,
                replay,
            } => {
                if meta {
                    return false;
                }
                // A message we sent, echoed with its id.
                if replay && !self.history {
                    let text: String = blocks
                        .iter()
                        .filter_map(|b| {
                            if let UserBlock::Text(t) = b {
                                Some(t.as_str())
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    return self.assign_uuid(text.trim(), uuid);
                }
                let results = blocks
                    .iter()
                    .filter(|b| matches!(b, UserBlock::ToolResult { .. }))
                    .count();
                let images = blocks
                    .iter()
                    .filter(|b| matches!(b, UserBlock::Image))
                    .count();
                let mut texts = Vec::new();
                for block in blocks {
                    match block {
                        UserBlock::ToolResult {
                            tool_use_id,
                            content,
                            is_error,
                            images,
                        } => {
                            let details = if results == 1 {
                                tool_use_result.clone()
                            } else {
                                None
                            };
                            self.update_tool(&tool_use_id, |t| {
                                t.state = match (t.state, is_error) {
                                    (ToolState::Denied, _) => ToolState::Denied,
                                    (_, true) => ToolState::Failed,
                                    (_, false) => ToolState::Done,
                                };
                                t.output = Some(ToolOutput {
                                    text: content,
                                    is_error,
                                    images,
                                    details,
                                });
                            });
                        }
                        UserBlock::Text(text) => texts.push(text),
                        UserBlock::Image => {}
                    }
                }
                // A subagent's prompt (already shown as the tool call's input).
                if parent.is_some() || (texts.is_empty() && images == 0) {
                    return results > 0;
                }
                let text = texts.join("\n");
                if let Some(mut entry) = classify_user_text(&text, images, self.history) {
                    if let Entry::User { uuid: id, .. } = &mut entry {
                        *id = uuid;
                        self.finish_turn(false);
                    }
                    self.push(entry);
                }
            }
            AgentEvent::TurnEnd(result) => self.end_turn(result),
            AgentEvent::Permission {
                request_id,
                request,
            } => {
                if let Some(id) = &request.tool_use_id {
                    self.update_tool(id, |t| t.state = ToolState::Waiting);
                }
                self.pending.push(PendingPermission {
                    request_id,
                    request,
                });
            }
            AgentEvent::PermissionCancelled { request_id } => {
                if let Some(ix) = self.pending.iter().position(|p| p.request_id == request_id) {
                    let pending = self.pending.remove(ix);
                    if let Some(id) = &pending.request.tool_use_id {
                        self.update_tool(id, |t| t.state = ToolState::Running);
                    }
                }
            }
            AgentEvent::Notice { kind, text } => self.push_notice(kind, text),
            AgentEvent::Commands(_) | AgentEvent::RateLimit(_) | AgentEvent::Other(_) => {
                return false;
            }
        }
        true
    }

    /// Gives the user message Claude Code echoed its id: the oldest one without an id,
    /// preferring one with the same text.
    fn assign_uuid(&mut self, text: &str, uuid: Option<String>) -> bool {
        let Some(uuid) = uuid else { return false };
        let waiting: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| matches!(e, Entry::User { uuid: None, .. }).then_some(i))
            .collect();
        let same = waiting
            .iter()
            .copied()
            .find(|&i| matches!(&self.entries[i], Entry::User { text: t, .. } if t.trim() == text));
        let Some(ix) = same.or(waiting.first().copied()) else {
            return false;
        };
        if let Entry::User { uuid: id, .. } = &mut self.entries[ix] {
            *id = Some(uuid);
        }
        self.dirty.insert(ix);
        true
    }

    /// Removes entry `ix` and everything after it (after rewinding the conversation).
    pub fn truncate(&mut self, ix: usize) {
        if ix >= self.entries.len() {
            return;
        }
        self.entries.truncate(ix);
        self.live.retain(|_, loc| loc.top < ix);
        self.streamed.retain(|_, locs| {
            locs.retain(|loc| loc.top < ix);
            !locs.is_empty()
        });
        self.confirmed.retain(|loc| loc.top < ix);
        self.tools.retain(|_, loc| loc.top < ix);
        self.dirty.retain(|&i| i < ix);
        self.pending.clear();
        self.busy = false;
        self.activity = None;
        // The task list as of the last TodoWrite still kept.
        self.todos = self
            .entries
            .iter()
            .rev()
            .find_map(|e| match e {
                Entry::Tool(t) if t.name == "TodoWrite" => Some(parse_todos(&t.input)),
                _ => None,
            })
            .unwrap_or_default();
    }

    /// A finished assistant block: confirms the streamed one, or adds it.
    fn finish_block(&mut self, message_id: &str, parent: Option<&str>, block: Block) {
        match block {
            Block::ToolUse { id, name, input } => {
                if self.tools.contains_key(&id) {
                    self.update_tool(&id, |t| {
                        t.input = input.clone();
                        // Backends without streamed input name a call as it gets clearer.
                        t.name = name.clone();
                        if t.state == ToolState::Streaming {
                            t.state = ToolState::Running;
                        }
                    });
                } else {
                    let loc = self.push_under(
                        parent,
                        Entry::Tool(ToolCall {
                            id: id.clone(),
                            name: name.clone(),
                            input: input.clone(),
                            input_json: String::new(),
                            state: if self.history {
                                ToolState::Done
                            } else {
                                ToolState::Running
                            },
                            output: None,
                            children: Vec::new(),
                        }),
                    );
                    self.tools.insert(id, loc);
                }
                if name == "TodoWrite" && parent.is_none() {
                    self.todos = parse_todos(&input);
                }
            }
            Block::Text(final_text) => self.confirm(message_id, parent, final_text, false),
            Block::Thinking(final_text) => self.confirm(message_id, parent, final_text, true),
            Block::Other(_) => {}
        }
    }

    fn confirm(
        &mut self,
        message_id: &str,
        parent: Option<&str>,
        final_text: String,
        thinking: bool,
    ) {
        let candidates = self.streamed.get(message_id).cloned().unwrap_or_default();
        let found = candidates.into_iter().find(|loc| {
            !self.confirmed.contains(loc)
                && matches!(
                    (thinking, self.peek(*loc)),
                    (false, Some(Entry::Text { .. })) | (true, Some(Entry::Thinking { .. }))
                )
        });
        match found {
            Some(loc) => {
                self.confirmed.insert(loc);
                if let Some(Entry::Text { text, streaming } | Entry::Thinking { text, streaming }) =
                    self.entry_mut(loc)
                {
                    // Claude Code may omit thinking text in the finished block that it
                    // streamed as a summary: keep what streamed then.
                    if !final_text.is_empty() {
                        *text = final_text;
                    }
                    *streaming = false;
                }
            }
            None => {
                // Thinking with nothing to show isn't worth a line.
                if thinking && final_text.is_empty() {
                    return;
                }
                let entry = if thinking {
                    Entry::Thinking {
                        text: final_text,
                        streaming: false,
                    }
                } else {
                    Entry::Text {
                        text: final_text,
                        streaming: false,
                    }
                };
                let loc = self.push_under(parent, entry);
                self.confirmed.insert(loc);
            }
        }
    }

    fn peek(&self, loc: Loc) -> Option<&Entry> {
        let top = self.entries.get(loc.top)?;
        match (loc.child, top) {
            (None, top) => Some(top),
            (Some(i), Entry::Tool(tool)) => tool.children.get(i),
            _ => None,
        }
    }

    fn end_turn(&mut self, result: TurnResult) {
        let interrupted = self.interrupting;
        self.finish_turn(interrupted);
        let cost = (result.cost_usd - self.process_cost).max(0.0);
        if result.cost_usd > 0.0 {
            self.process_cost = result.cost_usd;
        }
        if result.is_error && !interrupted {
            let text = match result.subtype.as_str() {
                "error_max_turns" => "Stopped: the turn limit was reached.".to_string(),
                "error_max_budget_usd" => "Stopped: the budget was reached.".to_string(),
                _ => result
                    .result
                    .clone()
                    .filter(|r| !r.is_empty())
                    .unwrap_or_else(|| format!("The turn failed ({}).", result.subtype)),
            };
            self.push_notice(NoticeKind::Error, text);
        }
        self.push(Entry::TurnEnd(TurnEnd {
            duration_ms: result.duration_ms,
            cost_usd: cost,
            interrupted,
            is_error: result.is_error,
        }));
        self.busy = false;
        self.interrupting = false;
        self.activity = None;
        self.thinking_tokens = 0;
        self.pending.clear();
    }

    /// Stops streaming and marks unfinished tool calls.
    fn finish_turn(&mut self, interrupted: bool) {
        let unfinished = if interrupted || !self.history {
            ToolState::Interrupted
        } else {
            ToolState::Done
        };
        for (top, entry) in self.entries.iter_mut().enumerate() {
            let mut changed = false;
            finish_entry(entry, unfinished, &mut changed);
            if changed {
                self.dirty.insert(top);
            }
        }
        self.live.clear();
    }
}

fn finish_entry(entry: &mut Entry, unfinished: ToolState, changed: &mut bool) {
    match entry {
        Entry::Text { streaming, .. } | Entry::Thinking { streaming, .. } if *streaming => {
            *streaming = false;
            *changed = true;
        }
        Entry::Tool(tool) => {
            if !tool.is_finished() {
                tool.state = unfinished;
                *changed = true;
            }
            for child in &mut tool.children {
                finish_entry(child, unfinished, changed);
            }
        }
        _ => {}
    }
}

/// What to show for user text that didn't come from the composer: the user's own
/// messages in a saved transcript, commands, command output, interruptions.
fn classify_user_text(text: &str, images: usize, history: bool) -> Option<Entry> {
    let trimmed = text.trim();
    if trimmed.starts_with("[Request interrupted by user") {
        // Live, the turn's end line says "Interrupted"; saved sessions have no turn ends.
        return history.then(|| Entry::Notice {
            kind: NoticeKind::Warning,
            text: "Interrupted".into(),
        });
    }
    if let Some(name) = tag(trimmed, "command-name") {
        let args = tag(trimmed, "command-args").unwrap_or_default();
        let name = if name.starts_with('/') {
            name
        } else {
            format!("/{name}")
        };
        return Some(Entry::User {
            text: format!("{name} {args}").trim_end().to_string(),
            images: 0,
            uuid: None,
        });
    }
    for out in [
        "local-command-stdout",
        "local-command-stderr",
        "bash-stdout",
        "bash-stderr",
    ] {
        if let Some(body) = tag(trimmed, out) {
            let body = strip_ansi(&body);
            return (!body.trim().is_empty()).then(|| Entry::Notice {
                kind: NoticeKind::Info,
                text: body.trim().to_string(),
            });
        }
    }
    if trimmed.starts_with("<local-command-caveat>") || trimmed.starts_with("<system-reminder>") {
        return None;
    }
    if history {
        return Some(Entry::User {
            text: text.to_string(),
            images,
            uuid: None,
        });
    }
    (!trimmed.is_empty()).then(|| Entry::Notice {
        kind: NoticeKind::Info,
        text: trimmed.to_string(),
    })
}

/// The text inside `<name>…</name>`.
fn tag(text: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = text.find(&open)? + open.len();
    let end = start + text[start..].find(&close)?;
    Some(text[start..end].to_string())
}

/// Removes terminal color codes.
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

pub fn parse_todos(input: &Value) -> Vec<Todo> {
    input
        .get("todos")
        .and_then(Value::as_array)
        .map(|todos| {
            todos
                .iter()
                .map(|t| Todo {
                    content: t
                        .get("content")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    status: t
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("pending")
                        .to_string(),
                    active_form: t
                        .get("activeForm")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Reads JSON that may be cut off (a tool input while it streams): closes open strings,
/// arrays and objects. `None` when even that doesn't parse.
pub fn partial_json(text: &str) -> Option<Value> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str(text) {
        return Some(v);
    }
    let mut closers = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    for c in text.chars() {
        if in_string {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => closers.push('}'),
            '[' => closers.push(']'),
            '}' | ']' => {
                closers.pop();
            }
            _ => {}
        }
    }
    let mut fixed = text.to_string();
    if escaped {
        fixed.pop();
    }
    if in_string {
        fixed.push('"');
    }
    // A dangling key or separator: `{"a": "b", "c` closes to `{"a": "b", "c"}` which
    // doesn't parse; drop back to the last complete value.
    for _ in 0..3 {
        let mut attempt = fixed.trim_end().trim_end_matches([',', ':']).to_string();
        for closer in closers.iter().rev() {
            attempt.push(*closer);
        }
        if let Ok(v) = serde_json::from_str(&attempt) {
            return Some(v);
        }
        match fixed.rfind([',', '{', '[']) {
            Some(i) if i > 0 => fixed.truncate(if fixed.as_bytes()[i] == b',' {
                i
            } else {
                i + 1
            }),
            _ => break,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::protocol::parse_line;
    use super::*;
    use serde_json::json;

    fn run(lines: &str) -> Transcript {
        let mut t = Transcript::new();
        for line in lines.lines() {
            if let Some(e) = parse_line(line) {
                t.apply(e);
            }
        }
        t
    }

    #[test]
    fn closes_partial_json() {
        assert_eq!(
            partial_json(r#"{"command": "ls -l"#),
            Some(json!({"command": "ls -l"}))
        );
        assert_eq!(partial_json(r#"{"a": [1, 2"#), Some(json!({"a": [1, 2]})));
        assert_eq!(partial_json(r#"{"a": "b", "c"#), Some(json!({"a": "b"})));
        assert_eq!(partial_json(r#"{"a": "b", "c":"#), Some(json!({"a": "b"})));
        assert_eq!(partial_json(r#"{"a": "x\"#), Some(json!({"a": "x"})));
        assert_eq!(partial_json(""), None);
    }

    #[test]
    fn builds_a_turn_from_the_recorded_stream() {
        let t = run(include_str!("../tests/fixtures/read_and_ls.jsonl"));
        let kinds: Vec<&str> = t
            .entries()
            .iter()
            .map(|e| match e {
                Entry::Tool(tool) => tool.name.as_str(),
                Entry::Text { .. } => "text",
                Entry::TurnEnd(_) => "end",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["Read", "Bash", "text", "end"]);
        let Entry::Tool(read) = &t.entries()[0] else {
            panic!()
        };
        assert_eq!(read.state, ToolState::Done);
        assert_eq!(read.input["file_path"], "/project/main.rs");
        assert!(read.output.as_ref().unwrap().details.is_some());
        let Entry::Tool(bash) = &t.entries()[1] else {
            panic!()
        };
        assert_eq!(bash.input["command"], "ls");
        assert_eq!(
            bash.output.as_ref().unwrap().text,
            "err1.txt\nmain.rs\nout1.jsonl"
        );
        let Entry::Text { text, streaming } = &t.entries()[2] else {
            panic!()
        };
        assert!(text.starts_with("Read `main.rs`") && !streaming);
        assert!(!t.is_busy());
        assert!((t.cost_usd() - 0.0093).abs() < 0.001);
        assert_eq!(t.info().init.model, "claude-haiku-5-5");
    }

    #[test]
    fn streams_text_then_confirms_it() {
        let mut t = Transcript::new();
        t.push_user("hi", 0);
        let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}},"api_message_id":"m1"}"#;
        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hel"}},"api_message_id":"m1"}"#;
        for l in [start, delta] {
            t.apply(parse_line(l).unwrap());
        }
        assert_eq!(
            t.entries()[1],
            Entry::Text {
                text: "Hel".into(),
                streaming: true
            }
        );
        assert_eq!(t.take_dirty(), [0, 1]);
        let fin = r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"Hello"}]}}"#;
        t.apply(parse_line(fin).unwrap());
        assert_eq!(
            t.entries()[1],
            Entry::Text {
                text: "Hello".into(),
                streaming: false
            }
        );
        assert_eq!(t.entries().len(), 2);
        assert_eq!(t.take_dirty(), [1]);
    }

    #[test]
    fn tracks_permission_requests() {
        let mut t = run(include_str!("../tests/fixtures/denied.jsonl"));
        // The fixture ends mid-turn, while the request waits.
        assert_eq!(t.pending().len(), 1);
        let Entry::Tool(tool) = &t.entries()[0] else {
            panic!()
        };
        assert_eq!(tool.state, ToolState::Waiting);
        let id = t.pending()[0].request_id.clone();
        t.answered(&id, false);
        assert!(t.pending().is_empty());
        let Entry::Tool(tool) = &t.entries()[0] else {
            panic!()
        };
        assert_eq!(tool.state, ToolState::Denied);
    }

    #[test]
    fn nests_subagent_work_and_marks_interrupted_calls() {
        let mut t = Transcript::new();
        let lines = [
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"task1","name":"Task","input":{"description":"Look around","prompt":"..."}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"..."}]},"parent_tool_use_id":"task1"}"#,
            r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"tool_use","id":"g1","name":"Grep","input":{"pattern":"fn"}}]},"parent_tool_use_id":"task1"}"#,
            r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"found it"}]},"parent_tool_use_id":"task1"}"#,
        ];
        for l in lines {
            t.apply(parse_line(l).unwrap());
        }
        assert_eq!(t.entries().len(), 1);
        let Entry::Tool(task) = &t.entries()[0] else {
            panic!()
        };
        assert_eq!(task.children.len(), 2);
        t.interrupting();
        t.apply(parse_line(r#"{"type":"result","subtype":"error_during_execution","is_error":true,"duration_ms":10,"total_cost_usd":0.5}"#).unwrap());
        let Entry::Tool(task) = &t.entries()[0] else {
            panic!()
        };
        assert_eq!(task.state, ToolState::Interrupted);
        let Entry::Tool(grep) = &task.children[0] else {
            panic!()
        };
        assert_eq!(grep.state, ToolState::Interrupted);
        let Some(Entry::TurnEnd(end)) = t.entries().last() else {
            panic!()
        };
        assert!(end.interrupted);
        assert_eq!(end.cost_usd, 0.5);
        // No error notice for an interruption the user asked for.
        assert!(!t.entries().iter().any(|e| matches!(
            e,
            Entry::Notice {
                kind: NoticeKind::Error,
                ..
            }
        )));
    }

    #[test]
    fn classifies_user_text() {
        assert_eq!(
            classify_user_text(
                "<command-name>/compact</command-name><command-args>keep it short</command-args>",
                0,
                true
            ),
            Some(Entry::User {
                text: "/compact keep it short".into(),
                images: 0,
                uuid: None
            })
        );
        assert_eq!(
            classify_user_text(
                "<local-command-stdout>\u{1b}[2mDone\u{1b}[22m</local-command-stdout>",
                0,
                false
            ),
            Some(Entry::Notice {
                kind: NoticeKind::Info,
                text: "Done".into()
            })
        );
        assert_eq!(
            classify_user_text("[Request interrupted by user]", 0, true),
            Some(Entry::Notice {
                kind: NoticeKind::Warning,
                text: "Interrupted".into()
            })
        );
        assert_eq!(
            classify_user_text("[Request interrupted by user]", 0, false),
            None
        );
        assert_eq!(
            classify_user_text("<system-reminder>x</system-reminder>", 0, true),
            None
        );
        assert_eq!(
            classify_user_text("fix it", 1, true),
            Some(Entry::User {
                text: "fix it".into(),
                images: 1,
                uuid: None
            })
        );
    }

    #[test]
    fn keeps_the_latest_todos() {
        let t = run(
            r#"{"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"t1","name":"TodoWrite","input":{"todos":[{"content":"Read","status":"completed","activeForm":"Reading"},{"content":"Fix","status":"in_progress"}]}}]}}"#,
        );
        assert_eq!(t.todos().len(), 2);
        assert_eq!(t.todos()[1].status, "in_progress");
    }
}
