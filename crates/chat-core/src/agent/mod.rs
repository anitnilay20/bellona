//! Agent backends: one interface for every coding agent the chat can drive.
//!
//! [`spawn`] starts the backend [`AgentOptions::kind`] names and returns it as an
//! [`Agent`], with a channel of [`AgentUpdate`]s. Every backend reports the same
//! [`AgentEvent`]s, so the chat draws Claude Code, ACP agents, Codex, CodeRabbit and plain
//! programs the same way. What a backend can't do is in its [`Capabilities`]; the chat
//! hides those controls, and the [`Agent`] methods for them answer with an error.
//!
//! - [`AgentKind::Claude`]: Claude Code in stream-json mode (one process per
//!   conversation; permission prompts, models, rewinding, plugins, saved sessions).
//! - [`AgentKind::Acp`]: any agent speaking the Agent Client Protocol over stdio
//!   (JSON-RPC: streamed text and thinking, tool calls with diffs, permission prompts).
//! - [`AgentKind::Codex`]: `codex exec --json`, one run per message, continued with
//!   `codex exec resume`.
//! - [`AgentKind::CodeRabbit`]: CodeRabbit's cloud Coding Agent through
//!   `coderabbit code … --agent`.
//! - [`AgentKind::Cli`]: any other program, run once per message with the message as
//!   its last argument (or in place of `{prompt}`); its output shows as text.
//!
//! Slash commands come from the agent ([`AgentEvent::Commands`]): Claude Code's from its
//! `initialize` reply, an ACP agent's from `available_commands_update`, Codex's are
//! `/review` and its skills, and CodeRabbit's run its task commands (`/ask`, `/plan`,
//! `/goal`, `/push`). Commands configured for an agent and skills from configured
//! folders come on top ([`ExtraCommands`]).

mod acp;
mod child;
mod claude;
mod cli;
mod coderabbit;
mod codex;
pub mod event;
mod extra;
mod skills;

use std::sync::Arc;

use anyhow::Result;
use futures::channel::{mpsc, oneshot};
use serde_json::Value;

pub use event::*;
pub use extra::{CustomCommand, ExtraCommands};

pub use crate::process::AgentOptions;

/// The answer to a request to the agent.
pub type Reply = oneshot::Receiver<Result<Value, String>>;

/// A message that starts with a slash command: its name and the rest (trimmed).
pub(super) fn slash_command(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start().strip_prefix('/')?;
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    let name = &text[..end];
    (!name.is_empty() && !name.contains('/')).then(|| (name, text[end..].trim()))
}

/// A [`Reply`] that's already answered.
pub fn reply_now(result: Result<Value, String>) -> Reply {
    let (tx, rx) = oneshot::channel();
    let _ = tx.send(result);
    rx
}

/// The reply of a backend that can't do `what`.
pub fn unsupported(what: &str) -> Reply {
    reply_now(Err(format!("{what} isn't available with this agent")))
}

/// Which backend drives the agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AgentKind {
    #[default]
    Claude,
    Acp,
    Codex,
    CodeRabbit,
    Cli,
}

/// What a backend can do. The chat shows only the controls for these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// The model picker (models come from [`Agent::initialize`]).
    pub models: bool,
    /// The effort picker.
    pub effort: bool,
    /// Claude Code's permission modes (Ask, Accept edits, Plan, Bypass).
    pub permission_modes: bool,
    /// Saved conversations on disk: the Conversations list, resuming and forking.
    pub saved_sessions: bool,
    /// Editing a sent message and putting files back ([`Agent::rewind_files`]).
    pub rewind: bool,
    /// Plugins and MCP servers ([`Agent::mcp_status`], …).
    pub plugins: bool,
    /// How full the context is ([`Agent::context_usage`]).
    pub context_usage: bool,
    /// Images in messages.
    pub images: bool,
    /// Running over SSH or in the cloud (the environment picker).
    pub environments: bool,
    /// More folders for the agent (`--add-dir`).
    pub add_dirs: bool,
    /// Keeps the conversation between messages (a plain program doesn't).
    pub remembers: bool,
    /// Messages can be sent while it works (they queue in the agent).
    pub queue_while_busy: bool,
}

impl AgentKind {
    pub fn capabilities(self) -> Capabilities {
        let none = Capabilities {
            models: false,
            effort: false,
            permission_modes: false,
            saved_sessions: false,
            rewind: false,
            plugins: false,
            context_usage: false,
            images: false,
            environments: false,
            add_dirs: false,
            remembers: true,
            queue_while_busy: false,
        };
        match self {
            AgentKind::Claude => Capabilities {
                models: true,
                effort: true,
                permission_modes: true,
                saved_sessions: true,
                rewind: true,
                plugins: true,
                context_usage: true,
                images: true,
                environments: true,
                add_dirs: true,
                remembers: true,
                queue_while_busy: true,
            },
            AgentKind::Acp => Capabilities {
                models: true,
                effort: true,
                permission_modes: true,
                saved_sessions: true,
                images: true,
                environments: true,
                ..none
            },
            AgentKind::Codex => Capabilities {
                models: true,
                effort: true,
                permission_modes: true,
                saved_sessions: true,
                environments: true,
                ..none
            },
            AgentKind::CodeRabbit => none,
            AgentKind::Cli => Capabilities {
                remembers: false,
                ..none
            },
        }
    }

    /// What to call the agent when nothing else names it.
    pub fn default_name(self) -> &'static str {
        match self {
            AgentKind::Claude => "Claude Code",
            AgentKind::Acp => "The agent",
            AgentKind::Codex => "Codex",
            AgentKind::CodeRabbit => "CodeRabbit",
            AgentKind::Cli => "The agent",
        }
    }
}

/// What a running agent says.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum AgentUpdate {
    Event(AgentEvent),
    /// A line the agent wrote on stderr.
    Stderr(String),
    /// The agent ended (with its exit code, if it had one).
    Exited(Option<i32>),
}

/// The updates of a running agent.
pub type Updates = mpsc::UnboundedReceiver<AgentUpdate>;

/// A running agent. Dropping it stops the agent.
pub trait Agent: Send + Sync {
    /// Sends a message.
    fn send_user(&self, text: &str, images: &[ImageData]) -> Result<()>;

    /// Asks what the agent offers: `models` (`value`, `displayName`, `description`,
    /// `supportedEffortLevels`) and `commands` (`name`, `description`, `argumentHint`).
    fn initialize(&self) -> Reply {
        reply_now(Ok(Value::Object(Default::default())))
    }

    /// Stops the current turn.
    fn interrupt(&self) -> Reply;

    /// Answers an [`AgentEvent::Permission`] request.
    fn answer(&self, request_id: &str, answer: &PermissionAnswer) -> Result<()> {
        let _ = (request_id, answer);
        Err(anyhow::anyhow!("This agent doesn't ask for permission"))
    }

    /// Reports the decision sent when the backend can only offer certain scopes.
    fn answer_with_outcome(
        &self,
        request_id: &str,
        answer: &PermissionAnswer,
    ) -> Result<PermissionOutcome> {
        self.answer(request_id, answer)?;
        Ok(PermissionOutcome::selected(answer))
    }

    fn set_permission_mode(&self, mode: &str) -> Reply {
        let _ = mode;
        unsupported("Changing the permission mode")
    }

    fn set_model(&self, model: &str) -> Reply {
        let _ = model;
        unsupported("Changing the model")
    }

    /// Puts files back the way they were before the user message `uuid` (with
    /// `dry_run`, only says what would change).
    fn rewind_files(&self, uuid: &str, dry_run: bool) -> Reply {
        let _ = (uuid, dry_run);
        unsupported("Going back")
    }

    /// Removes the user message `uuid` and everything after it.
    fn rewind_conversation(&self, uuid: &str) -> Reply {
        let _ = uuid;
        unsupported("Going back")
    }

    fn context_usage(&self) -> Reply {
        unsupported("Context usage")
    }

    fn mcp_status(&self) -> Reply {
        unsupported("MCP servers")
    }

    fn mcp_toggle(&self, server: &str, enabled: bool) -> Reply {
        let _ = (server, enabled);
        unsupported("MCP servers")
    }

    fn mcp_reconnect(&self, server: &str) -> Reply {
        let _ = server;
        unsupported("MCP servers")
    }

    fn reload_plugins(&self) -> Reply {
        unsupported("Plugins")
    }

    /// Stops the agent.
    fn kill(&self);
}

/// Starts the agent `options.kind` names.
pub fn spawn(options: &AgentOptions) -> Result<(Arc<dyn Agent>, Updates)> {
    match options.kind {
        AgentKind::Claude => claude::spawn(options),
        AgentKind::Acp => acp::spawn(options),
        AgentKind::Codex => codex::spawn(options),
        AgentKind::CodeRabbit => coderabbit::spawn(options),
        AgentKind::Cli => cli::spawn(options),
    }
}
