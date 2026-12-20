//! Workers run by the user's onboarded agents, whatever they are: Claude Code, any ACP
//! agent (Antigravity, Gemini, codex-acp, …), Codex or a plain program. Each runs through
//! the same agent layer as the chat (`chat_core::agent`), in the worker's worktree, on one
//! prompt.
//!
//! The worker's approval mode holds it the same way for every agent: each permission ask
//! the agent sends goes to the [`PermissionGate`], which answers from the mode or waits
//! for the user's answer in the Inbox. The agent's own mode is set only so that it asks:
//! Claude Code runs in its default mode (plan for read-only, bypass for full access).
//! Agents that can't ask are held back by what their own settings allow: Codex runs
//! read-only unless the mode allows edits, and a plain program runs only on full access.

use std::path::PathBuf;
use std::sync::Arc;

use bellona_core::ApprovalMode;
use bellona_core::backends::{BackendKind, BoxFuture, WorkerBackend, WorkerEvent, WorkerTaskSpec};
use bellona_core::permission::{Decision, PermissionGate};
use chat_ui::chat_core::agent::{
    self as chat_agent, AgentEvent, AgentKind, AgentUpdate, Block, Delta,
};
use chat_ui::chat_core::{AgentOptions, PermissionAnswer};
use futures::StreamExt;
use tokio::sync::mpsc;

/// An agent's text, cut into lines.
#[derive(Default)]
struct Lines {
    partial: String,
    ready: Vec<String>,
    messages: std::collections::HashSet<String>,
}

impl Lines {
    fn push(&mut self, message: &str, text: &str) {
        self.messages.insert(message.to_string());
        self.partial.push_str(text);
        while let Some(at) = self.partial.find('\n') {
            let line: String = self.partial.drain(..=at).collect();
            self.ready.push(line.trim_end().to_string());
        }
    }

    fn flush(&mut self) {
        if !self.partial.trim().is_empty() {
            self.ready.push(std::mem::take(&mut self.partial));
        }
        self.partial.clear();
    }

    fn streamed(&self, message: &str) -> bool {
        self.messages.contains(message)
    }
}

/// A worker backend for one onboarded agent.
pub(crate) struct AgentWorker {
    /// How the chat starts this agent (its folder is set per worker).
    pub options: AgentOptions,
    /// The project's state store, where asks wait for the user.
    pub store: PathBuf,
    /// The coordinator's globs: edits inside them are in scope.
    pub globs: Vec<String>,
    /// The project's workers' MCP socket: Bellona's tools for this worker.
    pub mcp: Option<PathBuf>,
}

/// The `--mcp-config` that connects one worker to the workers' socket, through this
/// app's bridge (which names the worker to it).
pub(crate) fn worker_mcp_config(
    exe: &std::path::Path,
    socket: &std::path::Path,
    task_id: &str,
    domain: &str,
) -> String {
    serde_json::json!({
        "mcpServers": {
            "bellona": {
                "type": "stdio",
                "command": exe,
                "args": ["--mcp-bridge", socket, "--worker", task_id, "--domain", domain],
            }
        }
    })
    .to_string()
}

/// The agent's own permission mode for a worker in `mode`, or why it can't run in it.
pub(crate) fn agent_mode(
    kind: AgentKind,
    name: &str,
    mode: ApprovalMode,
) -> Result<Option<String>, String> {
    use ApprovalMode::*;
    let m = |s: &str| Ok(Some(s.to_string()));
    match (kind, mode) {
        (AgentKind::Claude, ReadOnlyPlan) => m("plan"),
        (AgentKind::Claude, FullAccess) => m("bypassPermissions"),
        (AgentKind::Claude, _) => m("default"),
        // ACP agents ask in their own default mode; the gate answers.
        (AgentKind::Acp, _) => Ok(None),
        // `codex exec` can't ask: what it may do is its sandbox.
        (AgentKind::Codex, ReadOnlyPlan | AskOnWriteShell) => m("plan"),
        (AgentKind::Codex, ScopedAutoApprove) => m("acceptEdits"),
        (AgentKind::Codex, FullAccess) => m("bypassPermissions"),
        (AgentKind::Cli | AgentKind::CodeRabbit, FullAccess) => Ok(None),
        (AgentKind::Cli | AgentKind::CodeRabbit, _) => Err(format!(
            "{name} can't ask before it acts, so Bellona runs it only on full access. Raise \
             this coordinator's approval mode, or route the work to an agent that asks."
        )),
    }
}

impl WorkerBackend for AgentWorker {
    fn kind(&self) -> BackendKind {
        BackendKind::LocalCli
    }

    fn label(&self) -> String {
        self.options
            .program
            .as_ref()
            .map(|p| p.display().to_string())
            .or_else(|| self.options.name.clone())
            .unwrap_or_else(|| self.options.kind.default_name().to_string())
    }

    fn run_task<'a>(
        &'a self,
        spec: WorkerTaskSpec,
        tx: mpsc::Sender<WorkerEvent>,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let _ = tx
                .send(WorkerEvent::Started {
                    backend: BackendKind::LocalCli,
                    external_id: None,
                })
                .await;
            let name = self
                .options
                .name
                .clone()
                .unwrap_or_else(|| self.options.kind.default_name().to_string());
            let mut options = self.options.clone();
            options.cwd = spec.worktree_path.clone();
            options.permission_mode =
                agent_mode(options.kind, &name, spec.approval).map_err(anyhow::Error::msg)?;
            // Bellona's tools: the browser and reporting back, scoped to this worker.
            if let Some(socket) = &self.mcp
                && let Ok(exe) = std::env::current_exe()
            {
                options.mcp_config = Some(worker_mcp_config(
                    &exe,
                    socket,
                    &spec.task_id.to_string(),
                    &spec.domain,
                ));
            }
            let gate = Arc::new(PermissionGate::open(
                &self.store,
                &spec.task_id.to_string(),
                &spec.domain,
                self.globs.clone(),
                spec.approval,
                &spec.worktree_path,
            )?);

            let (agent, mut updates) = chat_agent::spawn(&options)?;
            agent.send_user(&spec.prompt, &[])?;
            let mut end = None;
            // Text streams in pieces; it goes out a line at a time.
            let mut text = Lines::default();
            while let Some(update) = updates.next().await {
                match update {
                    AgentUpdate::Event(AgentEvent::BlockStart {
                        message_id,
                        block: Block::Text(t),
                        ..
                    }) => text.push(&message_id, &t),
                    AgentUpdate::Event(AgentEvent::BlockDelta {
                        message_id,
                        delta: Delta::Text(t),
                        ..
                    }) => text.push(&message_id, &t),
                    AgentUpdate::Event(AgentEvent::BlockStop { .. }) => text.flush(),
                    // Finished messages that didn't stream.
                    AgentUpdate::Event(AgentEvent::Message {
                        message_id, blocks, ..
                    }) if !text.streamed(&message_id) => {
                        for block in blocks {
                            if let Block::Text(t) = block {
                                text.push(&message_id, &t);
                                text.flush();
                            }
                        }
                    }
                    // Asks can wait on the user: answer each off the runtime.
                    AgentUpdate::Event(AgentEvent::Permission {
                        request_id,
                        request,
                    }) => {
                        let (gate, agent) = (gate.clone(), agent.clone());
                        tokio::task::spawn_blocking(move || {
                            let answer = match gate.decide(&request.tool_name, &request.input) {
                                Decision::Allow => PermissionAnswer::Allow {
                                    input: request.input,
                                    remember: Vec::new(),
                                },
                                Decision::Deny(message) => PermissionAnswer::Deny {
                                    message,
                                    interrupt: false,
                                },
                            };
                            let _ = agent.answer(&request_id, &answer);
                        });
                    }
                    AgentUpdate::Event(AgentEvent::TurnEnd(result)) => {
                        end = Some(result);
                        text.flush();
                        break;
                    }
                    AgentUpdate::Stderr(line) => {
                        let _ = tx.send(WorkerEvent::PtyLine(line)).await;
                    }
                    AgentUpdate::Exited(_) => break,
                    AgentUpdate::Event(_) => {}
                }
                for line in text.ready.drain(..) {
                    let _ = tx.send(WorkerEvent::PtyLine(line)).await;
                }
            }
            text.flush();
            for line in text.ready.drain(..) {
                let _ = tx.send(WorkerEvent::PtyLine(line)).await;
            }
            agent.kill();
            let event = match end {
                Some(r) if !r.is_error => WorkerEvent::Completed {
                    summary: r.result.unwrap_or_else(|| format!("{name} finished")),
                },
                Some(r) => WorkerEvent::Failed {
                    error: r
                        .result
                        .unwrap_or_else(|| format!("{name} stopped: {}", r.subtype)),
                },
                None => WorkerEvent::Failed {
                    error: format!("{name} exited before finishing"),
                },
            };
            let _ = tx.send(event).await;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_reaches_the_workers_socket_through_the_bridge_as_itself() {
        let config = worker_mcp_config(
            std::path::Path::new("/Apps/Bellona"),
            std::path::Path::new("/p/.bellona/workers.sock"),
            "task-7",
            "api",
        );
        let v: serde_json::Value = serde_json::from_str(&config).unwrap();
        let bellona = &v["mcpServers"]["bellona"];
        assert_eq!(bellona["command"], "/Apps/Bellona");
        assert_eq!(
            bellona["args"],
            serde_json::json!([
                "--mcp-bridge",
                "/p/.bellona/workers.sock",
                "--worker",
                "task-7",
                "--domain",
                "api"
            ])
        );
    }

    #[test]
    fn each_kind_runs_only_where_its_mode_can_hold_it() {
        use ApprovalMode::*;
        let mode = |k, m| agent_mode(k, "Agent", m);
        assert_eq!(
            mode(AgentKind::Claude, AskOnWriteShell),
            Ok(Some("default".into()))
        );
        assert_eq!(
            mode(AgentKind::Claude, ReadOnlyPlan),
            Ok(Some("plan".into()))
        );
        assert_eq!(mode(AgentKind::Acp, ScopedAutoApprove), Ok(None));
        assert_eq!(
            mode(AgentKind::Codex, AskOnWriteShell),
            Ok(Some("plan".into()))
        );
        assert_eq!(
            mode(AgentKind::Codex, ScopedAutoApprove),
            Ok(Some("acceptEdits".into()))
        );
        assert_eq!(mode(AgentKind::Cli, FullAccess), Ok(None));
        assert!(mode(AgentKind::Cli, AskOnWriteShell).is_err());
        assert!(mode(AgentKind::CodeRabbit, ScopedAutoApprove).is_err());
    }

    /// An ACP agent that asks to run `cargo test`, writes what it was told to `log`, and
    /// ends its turn.
    const FAKE_ACP: &str = r#"
import json, sys
log = sys.argv[1]
def send(o):
    sys.stdout.write(json.dumps(o) + "\n"); sys.stdout.flush()
def read():
    line = sys.stdin.readline()
    return json.loads(line) if line else None
while True:
    m = read()
    if m is None:
        break
    method = m.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s1"}})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "id": 900, "method": "session/request_permission", "params": {
            "sessionId": "s1",
            "toolCall": {"toolCallId": "t1", "title": "Run tests", "kind": "execute", "rawInput": {"command": "cargo test"}},
            "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "reject", "name": "Reject", "kind": "reject_once"}]}})
        while True:
            r = read()
            if r is None or r.get("id") == 900:
                break
        outcome = r["result"]["outcome"]
        told = outcome.get("optionId", outcome.get("outcome"))
        open(log, "w").write(told)
        send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "told " + told}}}})
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"stopReason": "end_turn"}})
    elif "id" in m:
        send({"jsonrpc": "2.0", "id": m["id"], "result": {}})
"#;

    #[test]
    fn an_acp_agents_ask_waits_for_the_inbox_and_gets_its_answer() {
        use bellona_core::StateStore;
        use std::time::Duration;
        if std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_err()
        {
            eprintln!("skipped: no python3 for the fake ACP agent");
            return;
        }
        let dir = std::env::temp_dir().join(format!("bellona-worker-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake_acp.py");
        std::fs::write(&script, FAKE_ACP).unwrap();
        let log = dir.join("told.txt");
        let worker = AgentWorker {
            options: AgentOptions {
                kind: AgentKind::Acp,
                name: Some("Fake ACP".into()),
                program: Some("python3".into()),
                extra_args: vec![script.display().to_string(), log.display().to_string()],
                ..AgentOptions::default()
            },
            store: dir.join("bellona.db"),
            globs: vec!["api/**".into()],
            mcp: None,
        };
        let run = |approval| {
            let spec = WorkerTaskSpec {
                task_id: uuid::Uuid::new_v4(),
                epic_id: "e1".into(),
                domain: "api".into(),
                worktree_path: dir.clone(),
                prompt: "Run the tests".into(),
                command_override: None,
                use_sandbox: false,
                approval,
            };
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let (tx, mut rx) = mpsc::channel(64);
                let task = worker.run_task(spec, tx);
                let collect = async {
                    let mut events = Vec::new();
                    while let Some(e) = rx.recv().await {
                        events.push(e);
                    }
                    events
                };
                let (result, events) = tokio::join!(task, collect);
                result.unwrap();
                events
            })
        };

        // Ask on write: the ask waits in the store until the Inbox allows it.
        let inbox = {
            let db = dir.join("bellona.db");
            std::thread::spawn(move || {
                let store = StateStore::open(&db).unwrap();
                for _ in 0..400 {
                    if let Some(p) = store.list_pending_tool_approvals().unwrap().pop() {
                        assert_eq!(p.tool_kind, "shell");
                        assert_eq!(p.target, "cargo test");
                        store
                            .resolve_tool_approval(&p.approval_id, "allow_once", false)
                            .unwrap();
                        return true;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                false
            })
        };
        let events = run(ApprovalMode::AskOnWriteShell);
        assert!(inbox.join().unwrap(), "the ask reached the store");
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "allow");
        assert!(
            events
                .iter()
                .any(|e| matches!(e, WorkerEvent::Completed { .. }))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, WorkerEvent::PtyLine(l) if l == "told allow"))
        );

        // Read-only: refused at once, nothing waits in the Inbox.
        run(ApprovalMode::ReadOnlyPlan);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "reject");
        let store = StateStore::open(dir.join("bellona.db")).unwrap();
        assert!(store.list_pending_tool_approvals().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
