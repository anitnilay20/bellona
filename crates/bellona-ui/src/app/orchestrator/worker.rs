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

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bellona_core::backends::{BackendKind, BoxFuture, WorkerBackend, WorkerEvent, WorkerTaskSpec};
use bellona_core::permission::{Decision, PermissionGate};
use bellona_core::{ApprovalMode, DecisionGateRecord};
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
    /// The coordinator's globs: edits inside them are in scope (`!` globs are not).
    pub globs: Vec<String>,
    /// Globs its workers may never write: refused without asking.
    pub protected: Vec<String>,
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

/// Keeps a full-access worker off its coordinator's `protected` paths as it works, not
/// only at the merge check. Claude Code would skip asking on full access, so it runs in
/// its default mode instead: it asks, and the gate allows everything but protected
/// paths without bothering the user. Agents that can't ask (Codex on full access, plain
/// programs, CodeRabbit) run under macOS's sandbox, where writing a protected file
/// fails, by edit or by shell. ACP agents ask in every mode, and below full access the
/// agents' own modes already ask or confine them.
pub(crate) fn protect(
    options: &mut AgentOptions,
    approval: ApprovalMode,
    worktree: &std::path::Path,
    protected: &[String],
) {
    if approval != ApprovalMode::FullAccess || protected.is_empty() {
        return;
    }
    match options.kind {
        AgentKind::Claude => options.permission_mode = Some("default".into()),
        AgentKind::Codex | AgentKind::Cli | AgentKind::CodeRabbit if cfg!(target_os = "macos") => {
            options.sandbox_profile = bellona_core::protected_paths_profile(worktree, protected);
        }
        _ => {}
    }
}

/// Where a worker stands on the questions it asked, once its turn ends.
#[derive(Debug, PartialEq)]
pub(crate) enum Answers {
    /// The user hasn't answered one yet.
    Waiting,
    /// Nothing new to tell it: the worker is done.
    None,
    /// The user's answers, as the worker's next message.
    Message(String),
}

/// The worker `task`'s questions among `gates`, and what it hasn't been `told` yet.
pub(crate) fn answers_for(
    gates: &[DecisionGateRecord],
    task: &str,
    told: &mut HashSet<String>,
) -> Answers {
    let mine: Vec<_> = gates.iter().filter(|g| g.task_id == task).collect();
    if mine.iter().any(|g| g.status == "pending") {
        return Answers::Waiting;
    }
    // Oldest first: the store lists the newest first.
    let new: Vec<_> = mine
        .into_iter()
        .rev()
        .filter(|g| g.status == "answered" && told.insert(g.gate_id.clone()))
        .collect();
    let answer = |g: &DecisionGateRecord| g.answer.clone().unwrap_or_default();
    match new.as_slice() {
        [] => Answers::None,
        [g] => Answers::Message(format!(
            "The user answered your question \"{}\": {}\n\nContinue the task with that.",
            g.question,
            answer(g)
        )),
        all => {
            let mut message = String::from("The user answered your questions:\n");
            for g in all {
                message.push_str(&format!("- \"{}\": {}\n", g.question, answer(g)));
            }
            message.push_str("\nContinue the task with those.");
            Answers::Message(message)
        }
    }
}

/// What a worker hears when its turn ends: the user's messages (which reach it even while
/// a question waits) and its answers ([`answers_for`]).
pub(crate) fn follow_up(
    gates: &[DecisionGateRecord],
    task: &str,
    told: &mut HashSet<String>,
    messages: &[String],
) -> Answers {
    let answers = answers_for(gates, task, told);
    if messages.is_empty() {
        return answers;
    }
    let wrote = format!(
        "The user wrote to you in Bellona:\n\n{}",
        messages.join("\n\n")
    );
    Answers::Message(match answers {
        Answers::Message(answers) => format!("{wrote}\n\n{answers}"),
        Answers::Waiting | Answers::None => {
            format!("{wrote}\n\nContinue the task with that in mind.")
        }
    })
}

/// Whether the worker `task` still has a question waiting in the Inbox.
/// What the worker's chat says while an ask waits in the Inbox: its first line, kept short.
fn waiting_note(kind: &str, target: &str) -> String {
    let first = target.lines().next().unwrap_or_default().trim();
    let mut shown: String = first.chars().take(80).collect();
    if shown.len() < first.len() || target.trim().lines().count() > 1 {
        shown.push('…');
    }
    format!("Waiting for your OK in the Inbox: {kind} {shown}")
}

fn asking(gate: &PermissionGate, task: &str) -> bool {
    gate.store
        .list_open_decision_gates()
        .is_ok_and(|gates| gates.iter().any(|g| g.task_id == task))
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
            protect(
                &mut options,
                spec.approval,
                &spec.worktree_path,
                &self.protected,
            );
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
            let mut gate = PermissionGate::open(
                &self.store,
                &spec.task_id.to_string(),
                &spec.domain,
                self.globs.clone(),
                spec.approval,
                &spec.worktree_path,
            )?;
            gate.protected = self.protected.clone();
            let gate = Arc::new(gate);

            let (agent, mut updates) = chat_agent::spawn(&options)?;
            let task = spec.task_id.to_string();
            // Its chat shows the run as it goes.
            super::worker_chat::began(&task, agent.clone(), &spec.prompt);
            agent.send_user(&spec.prompt, &[])?;
            let mut end = None;
            // Text streams in pieces; it goes out a line at a time.
            let mut text = Lines::default();
            // After a turn, the worker waits for the user to answer what it asked, then
            // goes on in the same session with their answers. `told` is what it has.
            let mut told = HashSet::new();
            let mut waiting: Option<Duration> = None;
            loop {
                let update = match waiting {
                    None => updates.next().await,
                    Some(delay) => tokio::select! {
                        update = updates.next() => update,
                        _ = tokio::time::sleep(delay) => {
                            let gates = gate.store.list_all_decision_gates().unwrap_or_default();
                            let messages =
                                gate.store.take_worker_messages(&task).unwrap_or_default();
                            match follow_up(&gates, &task, &mut told, &messages) {
                                Answers::Waiting => waiting = Some(gate.poll),
                                Answers::None => break,
                                Answers::Message(message) => {
                                    let note = if messages.is_empty() {
                                        "Continuing with the user's answer."
                                    } else {
                                        "Continuing with the user's message."
                                    };
                                    let _ = tx.send(WorkerEvent::PtyLine(note.into())).await;
                                    super::worker_chat::note(&task, note);
                                    agent.send_user(&message, &[])?;
                                    end = None;
                                    waiting = None;
                                }
                            }
                            continue;
                        }
                    },
                };
                let Some(update) = update else { break };
                super::worker_chat::update(&task, &update);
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
                        let (gate, agent, task) = (gate.clone(), agent.clone(), task.clone());
                        tokio::task::spawn_blocking(move || {
                            // Its chat says when it waits on the Inbox, and the answer.
                            let mut waited = false;
                            let decision = gate.decide_with(
                                &request.tool_name,
                                &request.input,
                                |kind, target| {
                                    waited = true;
                                    super::worker_chat::note(&task, &waiting_note(kind, target));
                                },
                            );
                            if waited {
                                super::worker_chat::note(
                                    &task,
                                    match decision {
                                        Decision::Allow => "You allowed it in the Inbox.",
                                        Decision::Deny(_) => "You declined it in the Inbox.",
                                    },
                                );
                            }
                            let answer = match decision {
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
                        text.flush();
                        let failed = result.is_error;
                        end = Some(result);
                        if failed {
                            break;
                        }
                        waiting = Some(Duration::ZERO);
                    }
                    AgentUpdate::Stderr(line) => {
                        let _ = tx.send(WorkerEvent::PtyLine(line)).await;
                    }
                    // Gone while it waited for an answer: it can't take it.
                    AgentUpdate::Exited(_) if waiting.is_some() && asking(&gate, &task) => {
                        end = None;
                        break;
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
            // A question left when the run ends can't reach the worker any more.
            let _ = gate.store.cancel_worker_asks(&task, true);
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
            super::worker_chat::ended(
                &task,
                match &event {
                    WorkerEvent::Failed { error } => Err(error.clone()),
                    _ => Ok(()),
                },
            );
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
    fn the_chat_says_what_waits_in_the_inbox_in_one_short_line() {
        assert_eq!(
            waiting_note("write", "tests/readme_check.sh"),
            "Waiting for your OK in the Inbox: write tests/readme_check.sh"
        );
        assert_eq!(
            waiting_note("shell", "chmod +x a.sh\nd=$(mktemp -d)"),
            "Waiting for your OK in the Inbox: shell chmod +x a.sh…"
        );
        let long = "x".repeat(100);
        assert!(waiting_note("shell", &long).ends_with(&format!("{}…", "x".repeat(80))));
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

    #[test]
    fn full_access_workers_are_kept_off_protected_paths_as_they_work() {
        use ApprovalMode::*;
        let wt = std::path::Path::new("/wt");
        let protected = vec!["secrets/**".to_string()];
        let run = |kind, approval, protected: &[String]| {
            let mut o = AgentOptions {
                kind,
                ..AgentOptions::default()
            };
            o.permission_mode = agent_mode(kind, "Agent", approval).unwrap();
            protect(&mut o, approval, wt, protected);
            o
        };
        // Claude Code asks instead of bypassing, and the gate answers for the user.
        let claude = run(AgentKind::Claude, FullAccess, &protected);
        assert_eq!(claude.permission_mode.as_deref(), Some("default"));
        assert_eq!(claude.sandbox_profile, None);
        // Nothing protected: full access as before.
        let free = run(AgentKind::Claude, FullAccess, &[]);
        assert_eq!(free.permission_mode.as_deref(), Some("bypassPermissions"));
        // Agents that can't ask run sandboxed (on macOS).
        for kind in [AgentKind::Codex, AgentKind::Cli, AgentKind::CodeRabbit] {
            let o = run(kind, FullAccess, &protected);
            assert_eq!(o.sandbox_profile.is_some(), cfg!(target_os = "macos"));
        }
        // Below full access the agents' own modes hold them; ACP agents always ask.
        assert_eq!(
            run(AgentKind::Codex, ScopedAutoApprove, &protected).sandbox_profile,
            None
        );
        assert_eq!(
            run(AgentKind::Acp, FullAccess, &protected).sandbox_profile,
            None
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_program_on_full_access_cant_write_its_coordinators_protected_files() {
        let nested = std::process::Command::new("/usr/bin/sandbox-exec")
            .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
            .status();
        if !nested.is_ok_and(|s| s.success()) {
            eprintln!("skipped: sandbox-exec isn't available here");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().to_path_buf();
        std::fs::create_dir_all(wt.join("db")).unwrap();
        std::fs::write(wt.join("db/schema.sql"), "keep").unwrap();
        let worker = AgentWorker {
            options: AgentOptions {
                kind: AgentKind::Cli,
                name: Some("Script".into()),
                program: Some("/bin/sh".into()),
                extra_args: vec![
                    "-c".into(),
                    "echo ok > a.txt; echo x >> db/schema.sql; mv db/schema.sql b.sql; true".into(),
                ],
                ..AgentOptions::default()
            },
            store: wt.join("bellona.db"),
            globs: vec!["**".into()],
            protected: vec!["db/**".into()],
            mcp: None,
        };
        let spec = WorkerTaskSpec {
            task_id: uuid::Uuid::new_v4(),
            epic_id: "e1".into(),
            domain: "core".into(),
            worktree_path: wt.clone(),
            prompt: "Update the schema".into(),
            command_override: None,
            use_sandbox: false,
            approval: ApprovalMode::FullAccess,
        };
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (tx, mut rx) = mpsc::channel(64);
            let drain = async { while rx.recv().await.is_some() {} };
            let (result, ()) = tokio::join!(worker.run_task(spec, tx), drain);
            result.unwrap();
        });
        assert_eq!(std::fs::read_to_string(wt.join("a.txt")).unwrap(), "ok\n");
        assert_eq!(
            std::fs::read_to_string(wt.join("db/schema.sql")).unwrap(),
            "keep"
        );
        assert!(!wt.join("b.sql").exists());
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
            protected: Vec::new(),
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

    fn gate(
        id: &str,
        task: &str,
        question: &str,
        status: &str,
        answer: Option<&str>,
    ) -> DecisionGateRecord {
        DecisionGateRecord {
            gate_id: id.into(),
            task_id: task.into(),
            domain: "api".into(),
            question: question.into(),
            options: Vec::new(),
            answer: answer.map(String::from),
            answered_by: answer.map(|_| "user".into()),
            status: status.into(),
        }
    }

    #[test]
    fn a_worker_hears_each_answer_once_after_all_its_questions_are_answered() {
        let mut told = HashSet::new();
        // Newest first, as the store lists them.
        let mut gates = vec![
            gate("g2", "t1", "Which port?", "pending", None),
            gate("g1", "t1", "Keep the old API?", "answered", Some("No")),
            gate("g0", "t2", "Someone else's", "pending", None),
        ];
        assert_eq!(answers_for(&gates, "t1", &mut told), Answers::Waiting);
        gates[0] = gate("g2", "t1", "Which port?", "answered", Some("8080"));
        let Answers::Message(message) = answers_for(&gates, "t1", &mut told) else {
            panic!("expected the answers");
        };
        let old = message.find("Keep the old API?").unwrap();
        assert!(
            old < message.find("\"Which port?\": 8080").unwrap(),
            "{message}"
        );
        assert_eq!(answers_for(&gates, "t1", &mut told), Answers::None);
        // A withdrawn question has nothing to tell.
        let gates = vec![gate("g3", "t3", "Ship it?", "cancelled", None)];
        assert_eq!(answers_for(&gates, "t3", &mut told), Answers::None);
        let gates = vec![gate("g4", "t4", "Ship it?", "answered", Some("Yes"))];
        assert_eq!(
            answers_for(&gates, "t4", &mut told),
            Answers::Message(
                "The user answered your question \"Ship it?\": Yes\n\nContinue the task with that."
                    .into()
            )
        );
    }

    #[test]
    fn a_workers_messages_reach_it_even_while_a_question_waits() {
        let mut told = HashSet::new();
        let waiting = vec![gate("g1", "t1", "Which port?", "pending", None)];
        let message = |m: Answers| match m {
            Answers::Message(m) => m,
            other => panic!("{other:?}"),
        };
        let wrote = message(follow_up(
            &waiting,
            "t1",
            &mut told,
            &["Keep it small".into()],
        ));
        assert_eq!(
            wrote,
            "The user wrote to you in Bellona:\n\nKeep it small\n\nContinue the task with that in mind."
        );
        // Answered too: both, the message first.
        let answered = vec![gate("g1", "t1", "Which port?", "answered", Some("8080"))];
        let both = message(follow_up(&answered, "t1", &mut told, &["Thanks".into()]));
        assert!(both.starts_with("The user wrote to you in Bellona:\n\nThanks\n\n"));
        assert!(both.contains("\"Which port?\": 8080"), "{both}");
        // No messages: just the answers, as before.
        assert_eq!(follow_up(&answered, "t1", &mut told, &[]), Answers::None);
    }

    /// An ACP agent whose first turn ends waiting on a question, and whose next message
    /// (the answer) it writes to `log`.
    const ASKING_ACP: &str = r#"
import json, sys
log = sys.argv[1]
turns = 0
def send(o):
    sys.stdout.write(json.dumps(o) + "\n"); sys.stdout.flush()
for line in sys.stdin:
    m = json.loads(line)
    method = m.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s1"}})
    elif method == "session/prompt":
        turns += 1
        if turns > 1:
            open(log, "w").write(m["params"]["prompt"][0]["text"])
        text = "Waiting on the port" if turns == 1 else "Done"
        send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}}})
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"stopReason": "end_turn"}})
    elif "id" in m:
        send({"jsonrpc": "2.0", "id": m["id"], "result": {}})
"#;

    #[test]
    fn a_worker_waits_for_the_inbox_answer_and_continues_in_the_same_session() {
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
        let dir = std::env::temp_dir().join(format!("bellona-ask-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("asking_acp.py");
        std::fs::write(&script, ASKING_ACP).unwrap();
        let log = dir.join("answer.txt");
        let db = dir.join("bellona.db");
        let worker = AgentWorker {
            options: AgentOptions {
                kind: AgentKind::Acp,
                name: Some("Fake ACP".into()),
                program: Some("python3".into()),
                extra_args: vec![script.display().to_string(), log.display().to_string()],
                ..AgentOptions::default()
            },
            store: db.clone(),
            globs: vec!["api/**".into()],
            protected: Vec::new(),
            mcp: None,
        };
        let run = |task: uuid::Uuid| {
            let spec = WorkerTaskSpec {
                task_id: task,
                epic_id: "e1".into(),
                domain: "api".into(),
                worktree_path: dir.clone(),
                prompt: "Serve the API".into(),
                command_override: None,
                use_sandbox: false,
                approval: ApprovalMode::FullAccess,
            };
            tokio::runtime::Runtime::new().unwrap().block_on(async {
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
        let store = StateStore::open(&db).unwrap();
        let ask = |task: uuid::Uuid, id: &str| {
            store
                .upsert_decision_gate(&gate(id, &task.to_string(), "Which port?", "pending", None))
                .unwrap();
        };

        // Answered in the Inbox: the worker's next message carries it.
        let task = uuid::Uuid::new_v4();
        ask(task, "g1");
        let inbox = {
            let db = db.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                StateStore::open(&db)
                    .unwrap()
                    .answer_decision_gate("g1", "8080", "user")
                    .unwrap();
            })
        };
        let events = run(task);
        inbox.join().unwrap();
        let told = std::fs::read_to_string(&log).unwrap();
        assert!(told.contains("\"Which port?\": 8080"), "{told}");
        let lines: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                WorkerEvent::PtyLine(l) => Some(l.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            lines,
            [
                "Waiting on the port",
                "Continuing with the user's answer.",
                "Done"
            ]
        );
        assert!(matches!(events.last(), Some(WorkerEvent::Completed { .. })));

        // Withdrawn instead: the worker finishes without another turn.
        std::fs::remove_file(&log).unwrap();
        let task = uuid::Uuid::new_v4();
        ask(task, "g2");
        let withdraw = {
            let db = db.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                StateStore::open(&db)
                    .unwrap()
                    .cancel_worker_asks(&task.to_string(), true)
                    .unwrap();
            })
        };
        let events = run(task);
        withdraw.join().unwrap();
        assert!(!log.exists());
        assert!(matches!(events.last(), Some(WorkerEvent::Completed { .. })));
        let _ = std::fs::remove_dir_all(dir);
    }
}
