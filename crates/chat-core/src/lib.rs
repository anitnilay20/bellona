//! The UI-free parts: agent backends behind one interface ([`agent`]), Claude Code's
//! stream-json protocol, the transcript model, saved sessions, and how tool calls read.
//! No GPUI; tested on its own.

pub mod agent;
pub mod changes;
pub mod dictation;
pub mod env;
pub mod environment;
pub mod files;
pub mod history;
pub mod markdown_edit;
pub mod markdown_marks;
pub mod notify;
pub mod plugins;
pub mod process;
pub mod protocol;
pub mod tools;
pub mod transcript;

pub use agent::{
    Agent, AgentEvent, AgentKind, AgentUpdate, Capabilities, CustomCommand, ExtraCommands,
    SlashCommand, Updates,
};
pub use environment::Environment;
pub use process::{AgentOptions, AgentProcess, ProcessEvent};
pub use protocol::{Event, ImageData, PermissionAnswer, PermissionRequest};
pub use transcript::{
    Entry, NoticeKind, PendingPermission, Todo, ToolCall, ToolOutput, ToolState, Transcript,
};
