//! Claude Code as a backend: [`AgentProcess`] (stream-json) with its events translated
//! into [`AgentEvent`]s. Control requests the chat doesn't handle are declined here.

use std::sync::Arc;

use anyhow::Result;
use futures::StreamExt as _;
use futures::channel::mpsc;

use super::event::{AgentEvent, ImageData, PermissionAnswer};
use super::{Agent, AgentOptions, AgentUpdate, Reply, Updates};
use crate::process::{AgentProcess, ProcessEvent};
use crate::protocol::{ControlRequest, Event};

struct Claude {
    process: Arc<AgentProcess>,
}

pub(super) fn spawn(options: &AgentOptions) -> Result<(Arc<dyn Agent>, Updates)> {
    let (process, mut events) = AgentProcess::spawn(options)?;
    let process = Arc::new(process);
    let weak = Arc::downgrade(&process);
    let (tx, rx) = mpsc::unbounded();
    std::thread::Builder::new()
        .name("claude-events".into())
        .spawn(move || {
            futures::executor::block_on(async move {
                while let Some(event) = events.next().await {
                    let update = match event {
                        ProcessEvent::Event(Event::ControlRequest {
                            request_id,
                            request: ControlRequest::Other(subtype),
                        }) => {
                            if let Some(p) = weak.upgrade() {
                                let _ = p.refuse(
                                    &request_id,
                                    &format!("{subtype} isn't supported by this app"),
                                );
                            }
                            continue;
                        }
                        ProcessEvent::Event(event) => match AgentEvent::from(event) {
                            AgentEvent::Other(_) => continue,
                            event => AgentUpdate::Event(event),
                        },
                        ProcessEvent::Stderr(line) => AgentUpdate::Stderr(line),
                        ProcessEvent::Exited(code) => AgentUpdate::Exited(code),
                    };
                    if tx.unbounded_send(update).is_err() {
                        break;
                    }
                }
            })
        })?;
    Ok((Arc::new(Claude { process }), rx))
}

impl Agent for Claude {
    fn send_user(&self, text: &str, images: &[ImageData]) -> Result<()> {
        self.process.send_user(text, images)
    }

    fn initialize(&self) -> Reply {
        self.process.initialize()
    }

    fn interrupt(&self) -> Reply {
        self.process.interrupt()
    }

    fn answer(&self, request_id: &str, answer: &PermissionAnswer) -> Result<()> {
        self.process.answer(request_id, answer)
    }

    fn set_permission_mode(&self, mode: &str) -> Reply {
        self.process.set_permission_mode(mode)
    }

    fn set_model(&self, model: &str) -> Reply {
        self.process.set_model(model)
    }

    fn rewind_files(&self, uuid: &str, dry_run: bool) -> Reply {
        self.process.rewind_files(uuid, dry_run)
    }

    fn rewind_conversation(&self, uuid: &str) -> Reply {
        self.process.rewind_conversation(uuid)
    }

    fn context_usage(&self) -> Reply {
        self.process.context_usage()
    }

    fn mcp_status(&self) -> Reply {
        self.process.mcp_status()
    }

    fn mcp_toggle(&self, server: &str, enabled: bool) -> Reply {
        self.process.mcp_toggle(server, enabled)
    }

    fn mcp_reconnect(&self, server: &str) -> Reply {
        self.process.mcp_reconnect(server)
    }

    fn reload_plugins(&self) -> Reply {
        self.process.reload_plugins()
    }

    fn kill(&self) {
        self.process.kill();
    }
}

/// Claude Code's events, in the chat's shape. Control plumbing (responses, rate limits,
/// requests other than permissions) becomes [`AgentEvent::Other`].
impl From<Event> for AgentEvent {
    fn from(event: Event) -> Self {
        match event {
            Event::Init(init) => AgentEvent::SessionStarted(init),
            Event::Status {
                status,
                permission_mode,
            } => AgentEvent::Status {
                status,
                permission_mode,
            },
            Event::ThinkingTokens(n) => AgentEvent::ThinkingTokens(n),
            Event::TaskSummary(s) => AgentEvent::Activity(s),
            Event::CompactBoundary => AgentEvent::Compacted,
            Event::MessageStart {
                message_id,
                model,
                parent,
            } => AgentEvent::MessageStart {
                message_id,
                model,
                parent,
            },
            Event::BlockStart {
                message_id,
                index,
                block,
                parent,
            } => AgentEvent::BlockStart {
                message_id,
                index,
                block,
                parent,
            },
            Event::BlockDelta {
                message_id,
                index,
                delta,
            } => AgentEvent::BlockDelta {
                message_id,
                index,
                delta,
            },
            Event::BlockStop { message_id, index } => AgentEvent::BlockStop { message_id, index },
            Event::MessageDelta {
                message_id,
                stop_reason,
                usage,
            } => AgentEvent::MessageEnd {
                message_id,
                stop_reason,
                usage,
            },
            Event::Assistant {
                message_id,
                model,
                blocks,
                parent,
                error,
            } => AgentEvent::Message {
                message_id,
                model,
                blocks,
                parent,
                error,
            },
            Event::User {
                blocks,
                parent,
                tool_use_result,
                meta,
                uuid,
                replay,
            } => AgentEvent::UserMessage {
                blocks,
                parent,
                details: tool_use_result,
                meta,
                uuid,
                replay,
            },
            Event::Result(result) => AgentEvent::TurnEnd(result),
            Event::ControlRequest {
                request_id,
                request: ControlRequest::CanUseTool(request),
            } => AgentEvent::Permission {
                request_id,
                request,
            },
            Event::ControlCancel { request_id } => AgentEvent::PermissionCancelled { request_id },
            Event::ControlRequest {
                request: ControlRequest::Other(subtype),
                ..
            } => AgentEvent::Other(subtype),
            Event::ControlResponse { .. } => AgentEvent::Other("control_response".into()),
            Event::RateLimit(_) => AgentEvent::Other("rate_limit".into()),
            Event::Other(kind) => AgentEvent::Other(kind),
        }
    }
}
