//! A worker in the chat: what its agent says, from the start and as it happens, and
//! what the user writes to it.
//!
//! Each worker run tees its agent's updates here ([`began`], [`update`], [`ended`]).
//! The chat attaches with [`connect`]: it gets everything so far, then each update as
//! it comes. What the user sends goes through the runtime (`message_worker`), so a
//! running worker gets it when its turn ends and a finished one runs again in its
//! worktree. After a restart nothing is kept here: the chat starts from what the worker
//! reported (its timeline) instead.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use chat_ui::chat_core::agent::{
    Agent, AgentEvent, AgentKind, AgentUpdate, Block, Capabilities, Reply, TurnResult, Updates,
    UserBlock, reply_now,
};
use chat_ui::chat_core::protocol::ImageData;
use chat_ui::chat_core::transcript::NoticeKind;
use futures::channel::mpsc;
use orchestrator_ui::orchestrator_core::model::{WorkerLine, WorkerLineKind};

/// The most updates kept per worker; past it, the oldest half goes.
const KEEP: usize = 40_000;

/// The worker itself, as a sender.
const WORKER: u64 = 0;

/// Sends what the user wrote to the worker.
pub(crate) type SendToWorker = Arc<dyn Fn(&str) -> anyhow::Result<()> + Send + Sync>;

#[derive(Default)]
struct Hub {
    /// Everything shown so far, with who sent it.
    log: Vec<(u64, AgentUpdate)>,
    /// The chats showing it.
    watchers: Vec<(u64, mpsc::UnboundedSender<AgentUpdate>)>,
    /// The running agent (to stop its turn).
    agent: Option<Arc<dyn Agent>>,
    /// A turn is under way.
    busy: bool,
    /// The last turn failed (its error is shown).
    failed: bool,
}

static HUBS: LazyLock<Mutex<HashMap<String, Hub>>> = LazyLock::new(Default::default);
static NEXT: AtomicU64 = AtomicU64::new(WORKER + 1);

fn with<R>(task: &str, f: impl FnOnce(&mut Hub) -> R) -> R {
    let mut hubs = HUBS.lock().unwrap_or_else(PoisonError::into_inner);
    f(hubs.entry(task.to_string()).or_default())
}

/// Whether the chat shows it: what changes the conversation. Questions for permission
/// are the worker's rules' (and the Inbox's) to answer; the session, usage and command
/// list are the worker's own.
fn shown(update: &AgentUpdate) -> bool {
    match update {
        AgentUpdate::Event(event) => !matches!(
            event,
            AgentEvent::Permission { .. }
                | AgentEvent::PermissionCancelled { .. }
                | AgentEvent::RateLimit(_)
                | AgentEvent::Commands(_)
                | AgentEvent::SessionStarted(_)
        ),
        // Its end isn't the chat's: it can still be written to.
        AgentUpdate::Stderr(_) | AgentUpdate::Exited(_) => false,
    }
}

fn publish(task: &str, from: u64, update: AgentUpdate) {
    if !shown(&update) {
        return;
    }
    with(task, |hub| {
        if let AgentUpdate::Event(event) = &update {
            match event {
                AgentEvent::MessageStart { .. } => hub.busy = true,
                AgentEvent::Status { status, .. } if status.as_deref() == Some("requesting") => {
                    hub.busy = true
                }
                AgentEvent::TurnEnd(result) => {
                    hub.busy = false;
                    hub.failed = result.is_error;
                }
                AgentEvent::UserMessage { .. } => hub.failed = false,
                _ => {}
            }
        }
        hub.watchers
            .retain(|(id, tx)| *id == from || tx.unbounded_send(update.clone()).is_ok());
        hub.log.push((from, update));
        if hub.log.len() > KEEP {
            hub.log.drain(..KEEP / 2);
            hub.log.insert(
                0,
                (
                    WORKER,
                    notice(NoticeKind::Info, "Earlier output isn't shown."),
                ),
            );
        }
    });
}

fn notice(kind: NoticeKind, text: impl Into<String>) -> AgentUpdate {
    AgentUpdate::Event(AgentEvent::Notice {
        kind,
        text: text.into(),
    })
}

fn user(text: impl Into<String>) -> AgentUpdate {
    AgentUpdate::Event(AgentEvent::UserMessage {
        blocks: vec![UserBlock::Text(text.into())],
        parent: None,
        details: None,
        meta: false,
        uuid: None,
        replay: false,
    })
}

fn turn_end(subtype: &str, error: Option<String>) -> AgentUpdate {
    AgentUpdate::Event(AgentEvent::TurnEnd(TurnResult {
        subtype: subtype.into(),
        is_error: error.is_some(),
        result: error,
        ..TurnResult::default()
    }))
}

// The worker's side.

/// A run of the worker started with `prompt` (shown the first time; a later run
/// continues what's shown).
pub(super) fn began(task: &str, agent: Arc<dyn Agent>, prompt: &str) {
    let first = with(task, |hub| {
        hub.agent = Some(agent);
        hub.log.is_empty()
    });
    if first {
        publish(task, WORKER, user(prompt));
    } else {
        publish(
            task,
            WORKER,
            notice(NoticeKind::Info, "Picking up again in its worktree."),
        );
    }
}

/// What the worker's agent said.
pub(super) fn update(task: &str, update: &AgentUpdate) {
    publish(task, WORKER, update.clone());
}

/// A note about the run ("Continuing with the user's answer.").
pub(super) fn note(task: &str, text: &str) {
    publish(task, WORKER, notice(NoticeKind::Info, text));
}

/// The run ended: `Err` with why it failed.
pub(super) fn ended(task: &str, outcome: Result<(), String>) {
    let (busy, failed) = with(task, |hub| {
        hub.agent = None;
        (hub.busy, hub.failed)
    });
    match outcome {
        // A turn cut off: it ends with the error.
        Err(error) if busy => publish(
            task,
            WORKER,
            turn_end("error_during_execution", Some(error)),
        ),
        Err(error) if !failed => publish(task, WORKER, notice(NoticeKind::Error, error)),
        Err(_) => {}
        Ok(()) if busy => publish(task, WORKER, turn_end("success", None)),
        Ok(()) => {}
    }
    publish(
        task,
        WORKER,
        notice(
            NoticeKind::Info,
            "This agent stopped. Write here to have it pick up again in its worktree.",
        ),
    );
}

// The chat's side.

/// What the chat offers for a worker: no models, modes or saved conversations of its
/// own; messages can go while it works (they wait for its turn to end).
pub(crate) fn capabilities() -> Capabilities {
    Capabilities {
        remembers: true,
        queue_while_busy: true,
        ..AgentKind::Cli.capabilities()
    }
}

/// Attaches a chat to the worker `task`: its updates so far (or `earlier`, what it
/// reported, when this run of the app has none), then as they come. `send` delivers
/// what the user writes.
pub(crate) fn connect(
    task: &str,
    earlier: impl FnOnce() -> Vec<AgentUpdate>,
    send: SendToWorker,
) -> (Arc<dyn Agent>, Updates) {
    if with(task, |hub| hub.log.is_empty()) {
        let seed = earlier();
        with(task, |hub| {
            if hub.log.is_empty() {
                hub.log = seed.into_iter().map(|u| (WORKER, u)).collect();
            }
        });
    }
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::unbounded();
    with(task, |hub| {
        for (_, update) in &hub.log {
            let _ = tx.unbounded_send(update.clone());
        }
        hub.watchers.push((id, tx.clone()));
    });
    let chat = WorkerChat {
        task: task.to_string(),
        id,
        send,
        own: tx,
    };
    (Arc::new(chat), rx)
}

/// What the worker reported, as the chat shows it (for a worker this run of the app
/// didn't see).
pub(crate) fn from_history(lines: &[WorkerLine]) -> Vec<AgentUpdate> {
    if lines.is_empty() {
        return Vec::new();
    }
    let mut out = vec![notice(
        NoticeKind::Info,
        "From what this worker reported (its whole conversation shows for runs since \
         Bellona started).",
    )];
    let mut text = String::new();
    let flush = |text: &mut String, out: &mut Vec<AgentUpdate>, n: usize| {
        if !text.is_empty() {
            out.push(AgentUpdate::Event(AgentEvent::Message {
                message_id: format!("worker-history-{n}"),
                model: None,
                blocks: vec![Block::Text(std::mem::take(text))],
                parent: None,
                error: None,
            }));
        }
    };
    for (n, line) in lines.iter().enumerate() {
        if line.kind == WorkerLineKind::Output {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&line.text);
            continue;
        }
        flush(&mut text, &mut out, n);
        out.push(match line.kind {
            WorkerLineKind::User => user(line.text.clone()),
            WorkerLineKind::Answer => {
                notice(NoticeKind::Info, format!("You answered: {}", line.text))
            }
            WorkerLineKind::Progress => {
                notice(NoticeKind::Info, format!("Progress: {}", line.text))
            }
            WorkerLineKind::ChecksPassed => {
                notice(NoticeKind::Info, format!("Checks passed: {}", line.text))
            }
            WorkerLineKind::ChecksFailed => {
                notice(NoticeKind::Warning, format!("Checks failed: {}", line.text))
            }
            WorkerLineKind::Failed => notice(NoticeKind::Error, line.text.clone()),
            _ => notice(NoticeKind::Info, line.text.clone()),
        });
    }
    flush(&mut text, &mut out, lines.len());
    out
}

/// A chat's line to a worker.
struct WorkerChat {
    task: String,
    id: u64,
    send: SendToWorker,
    /// This chat's own updates (for what only it should see).
    own: mpsc::UnboundedSender<AgentUpdate>,
}

impl Agent for WorkerChat {
    fn send_user(&self, text: &str, _images: &[ImageData]) -> anyhow::Result<()> {
        match (self.send)(text) {
            // The chat shows it already; other chats (and later ones) see it too.
            Ok(()) => publish(&self.task, self.id, user(text)),
            // Its turn ends with why.
            Err(e) => {
                let _ = self
                    .own
                    .unbounded_send(turn_end("error_during_execution", Some(format!("{e:#}"))));
            }
        }
        Ok(())
    }

    /// Stops the worker's turn, when it's running.
    fn interrupt(&self) -> Reply {
        match with(&self.task, |hub| hub.agent.clone()) {
            Some(agent) => agent.interrupt(),
            None => {
                let _ = self.own.unbounded_send(turn_end("interrupted", None));
                reply_now(Ok(serde_json::Value::Null))
            }
        }
    }

    /// Leaves the worker running.
    fn kill(&self) {
        with(&self.task, |hub| {
            hub.watchers.retain(|(id, _)| *id != self.id)
        });
    }
}

impl Drop for WorkerChat {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(update: &AgentUpdate) -> Option<String> {
        match update {
            AgentUpdate::Event(AgentEvent::UserMessage { blocks, .. }) => match &blocks[0] {
                UserBlock::Text(t) => Some(format!("user: {t}")),
                _ => None,
            },
            AgentUpdate::Event(AgentEvent::Notice { text, .. }) => Some(format!("note: {text}")),
            AgentUpdate::Event(AgentEvent::TurnEnd(r)) => Some(format!("end: {}", r.is_error)),
            _ => None,
        }
    }

    fn drain(rx: &mut Updates) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(u) = rx.try_recv() {
            out.extend(text_of(&u));
        }
        out
    }

    #[test]
    fn a_chat_sees_the_worker_from_the_start_and_then_as_it_goes() {
        let task = "test-worker-chat-1";
        let sent = Arc::new(Mutex::new(Vec::new()));
        let send: SendToWorker = {
            let sent = sent.clone();
            Arc::new(move |t: &str| {
                sent.lock().unwrap().push(t.to_string());
                Ok(())
            })
        };
        let (agent, _) = connect(task, Vec::new, send.clone());
        drop(agent);
        began(task, Arc::new(Idle), "Fix the port");
        update(task, &AgentUpdate::Stderr("noise".into()));
        update(task, &turn_end("success", None));
        // A chat opened now gets what came before.
        let (agent, mut rx) = connect(task, || panic!("it has updates"), send);
        assert_eq!(drain(&mut rx), ["user: Fix the port", "end: false"]);
        // What it sends goes to the worker, and isn't echoed back to it.
        agent.send_user("Also the docs", &[]).unwrap();
        assert_eq!(*sent.lock().unwrap(), ["Also the docs"]);
        assert!(drain(&mut rx).is_empty());
        ended(task, Ok(()));
        let shown = drain(&mut rx);
        assert_eq!(shown.len(), 1);
        assert!(shown[0].starts_with("note: This agent stopped"));
        // A later chat sees the message too, and a new run continues.
        let (_other, mut rx2) = connect(task, Vec::new, Arc::new(|_: &str| Ok(())));
        assert!(drain(&mut rx2).contains(&"user: Also the docs".to_string()));
        began(task, Arc::new(Idle), "a long continuation prompt");
        assert_eq!(drain(&mut rx), ["note: Picking up again in its worktree."]);
    }

    #[test]
    fn a_message_that_cant_go_ends_the_turn_with_why() {
        let task = "test-worker-chat-2";
        let (agent, mut rx) = connect(
            task,
            Vec::new,
            Arc::new(|_: &str| Err(anyhow::anyhow!("Its worktree is gone"))),
        );
        agent.send_user("hello", &[]).unwrap();
        assert_eq!(drain(&mut rx), ["end: true"]);
        // Nothing reached other chats.
        let (_other, mut rx2) = connect(task, Vec::new, Arc::new(|_: &str| Ok(())));
        assert!(drain(&mut rx2).is_empty());
    }

    #[test]
    fn a_worker_seen_before_this_run_shows_what_it_reported() {
        let line = |kind, text: &str| WorkerLine {
            at: 0,
            kind,
            text: text.into(),
        };
        let shown = from_history(&[
            line(WorkerLineKind::Started, "Worker started"),
            line(WorkerLineKind::Output, "Looking at it."),
            line(WorkerLineKind::Output, "Done."),
            line(WorkerLineKind::User, "thanks"),
        ]);
        assert_eq!(shown.len(), 4);
        assert!(matches!(
            &shown[2],
            AgentUpdate::Event(AgentEvent::Message { blocks, .. })
                if blocks == &vec![Block::Text("Looking at it.\nDone.".into())]
        ));
        assert_eq!(text_of(&shown[3]).unwrap(), "user: thanks");
        assert!(from_history(&[]).is_empty());
    }

    struct Idle;
    impl Agent for Idle {
        fn send_user(&self, _: &str, _: &[ImageData]) -> anyhow::Result<()> {
            Ok(())
        }
        fn interrupt(&self) -> Reply {
            reply_now(Ok(serde_json::Value::Null))
        }
        fn kill(&self) {}
    }
}
