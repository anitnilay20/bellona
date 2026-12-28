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
use std::sync::{Arc, Mutex, PoisonError};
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
    /// The current message's whole text, for the question a turn may end with.
    last: (String, String),
}

impl Lines {
    fn push(&mut self, message: &str, text: &str) {
        self.messages.insert(message.to_string());
        if self.last.0 != message {
            self.last = (message.to_string(), String::new());
        }
        self.last.1.push_str(text);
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
    /// Another computer it runs on, over SSH ([`super::remote`]); here when `None`.
    pub remote: Option<super::remote::RemoteRun>,
    /// The approval mode the user picked for this task, over its coordinator's (the
    /// user confirmed it when it went past a rule); the coordinator's when `None`.
    pub approval: Option<ApprovalMode>,
}

/// The `--mcp-config` that connects one worker to the workers' socket, through this
/// app's bridge (which names the worker to it).
/// Workers told to stop (their quest cancelled, or moved to another coordinator), by task.
static STOPPING: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// How often a running worker checks whether it's been told to stop.
const STOP_POLL: Duration = Duration::from_secs(1);

/// Tells `task`'s worker to stop: it ends its agent within a second or so.
pub(crate) fn stop(task: &str) {
    let mut stopping = STOPPING.lock().unwrap_or_else(PoisonError::into_inner);
    if !stopping.iter().any(|t| t == task) {
        stopping.push(task.to_string());
    }
}

/// Whether `task`'s worker was told to stop.
pub(crate) fn stopping(task: &str) -> bool {
    STOPPING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .any(|t| t == task)
}

pub(crate) fn worker_mcp_config(
    exe: &std::path::Path,
    socket: &std::path::Path,
    task_id: &str,
    domain: &str,
    name: &str,
) -> String {
    let caller = format!("Worker {name} on {domain}");
    serde_json::json!({
        "mcpServers": {
            "bellona": {
                "type": "stdio",
                "command": exe,
                "args": [
                    "--mcp-bridge", socket, "--worker", task_id, "--domain", domain,
                    "--as", caller,
                ],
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
/// Opens a question in the Inbox for the one `task` ended its turn with in `said`, unless
/// it already has one waiting. Returns the question.
fn ask_from_reply(
    store: &bellona_core::StateStore,
    task: &str,
    domain: &str,
    said: &str,
) -> Option<String> {
    let (question, options) = orchestrator_ui::orchestrator_core::talk::closing_question(said)?;
    open_ask(store, task, domain, question, options)
}

/// Opens a question in the Inbox for a worker that ended its turn stuck without asking:
/// its latest checks failed, or its reply asks the user to do something (see
/// [`talk::needs_you`]). Each failure is asked about once (`asked`). Returns the question.
fn ask_if_stuck(
    store: &bellona_core::StateStore,
    task: &str,
    domain: &str,
    said: &str,
    asked: &mut HashSet<String>,
) -> Option<String> {
    let failed = store
        .list_worker_timeline(task)
        .unwrap_or_default()
        .into_iter()
        .find(|r| r.task_id == task && r.kind.starts_with("checks_"))
        .filter(|r| r.kind == "checks_failed")
        .map(|r| r.message);
    let (question, options) = orchestrator_ui::orchestrator_core::talk::needs_you(
        said,
        failed.as_deref().filter(|m| !asked.contains(*m)),
    )?;
    if !asked.insert(failed.unwrap_or_else(|| question.clone())) {
        return None;
    }
    open_ask(store, task, domain, question, options)
}

/// Opens `question` in the Inbox for `task`, unless one is already waiting.
fn open_ask(
    store: &bellona_core::StateStore,
    task: &str,
    domain: &str,
    question: String,
    options: Vec<String>,
) -> Option<String> {
    let gates = store.list_all_decision_gates().unwrap_or_default();
    if gates
        .iter()
        .any(|g| g.task_id == task && g.status == "pending")
    {
        return None;
    }
    store
        .upsert_decision_gate(&DecisionGateRecord {
            gate_id: format!("reply-{}", uuid::Uuid::new_v4().simple()),
            task_id: task.to_string(),
            domain: domain.to_string(),
            question: question.clone(),
            options,
            answer: None,
            answered_by: None,
            status: "pending".into(),
        })
        .ok()?;
    Some(question)
}

/// Reads a stderr line that is the agent's own log (`2026-12-22T05:22:03Z WARN
/// codex_mcp_startup: …`): `None` for anything else, `Some(Some(note))` for what the user
/// should know in plain words (an MCP server it skipped), `Some(None)` for the rest.
fn agent_log(line: &str) -> Option<Option<String>> {
    let mut parts = line.trim().splitn(3, char::is_whitespace);
    let stamp = parts.next()?;
    let level = parts.next()?;
    let rest = parts.next().unwrap_or_default().trim();
    let dated = stamp.len() >= 20
        && stamp.as_bytes()[4] == b'-'
        && stamp.as_bytes()[10] == b'T'
        && stamp.chars().take(4).all(|c| c.is_ascii_digit());
    if !dated || !["TRACE", "DEBUG", "INFO", "WARN", "ERROR"].contains(&level) {
        return None;
    }
    let field = |key: &str| {
        let start = rest.find(&format!("{key}=\""))? + key.len() + 2;
        let end = rest[start..].find('"')?;
        Some(rest[start..start + end].to_string())
    };
    if rest.contains("MCP server unavailable")
        && let Some(server) = field("server_name")
    {
        let why = field("reason").unwrap_or_else(|| "it didn't start".into());
        // "startup still pending" comes before the real reason; wait for that.
        if why.starts_with("startup still pending") {
            return Some(None);
        }
        return Some(Some(format!(
            "The agent skipped the {server} MCP server: {why}. This is in the agent's own \
             settings, not Bellona's."
        )));
    }
    Some(None)
}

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
            // On another computer: the agent must be signed in there, or the run stops
            // now, before anything is copied, and the user is asked to sign it in.
            if let Some(r) = &self.remote {
                let program = super::signin::binary(&self.label());
                let _ = tx
                    .send(WorkerEvent::PtyLine(format!(
                        "Checking that {program} is signed in on {} over SSH.",
                        r.name
                    )))
                    .await;
                let (there, label) = (r.clone(), self.label());
                let state =
                    tokio::task::spawn_blocking(move || super::signin::check(&there, &label))
                        .await
                        .unwrap_or_default();
                if state == onboarding_core::model::SignIn::NeedsSignIn {
                    anyhow::bail!("Not logged in: `{program}` isn't signed in on {}.", r.name);
                }
            }
            // And it must reach the project's git host by itself, to get the project there.
            let mut settings = Vec::new();
            if let Some(r) = &self.remote {
                let _ = tx
                    .send(WorkerEvent::PtyLine(format!(
                        "Checking that {} can get this project from its git host.",
                        r.name
                    )))
                    .await;
                let (there, worktree) = (r.clone(), spec.worktree_path.clone());
                let access = tokio::task::spawn_blocking(move || {
                    super::remote::git_access(&there, &worktree, |cli| {
                        super::signin::check(&there, cli)
                    })
                })
                .await?;
                match access {
                    super::remote::Access::Ok(s) => settings = s,
                    super::remote::Access::SignIn(cli) => {
                        anyhow::bail!("Not logged in: `{cli}` isn't signed in on {}.", r.name)
                    }
                    super::remote::Access::Fail(why) => anyhow::bail!("{why}"),
                }
            }
            // On another computer: the worktree goes there first, and the agent works in
            // the copy.
            let sent = match &self.remote {
                Some(r) => {
                    let _ = tx
                        .send(WorkerEvent::PtyLine(format!(
                            "Setting up the worktree on {} from its git host…",
                            r.name
                        )))
                        .await;
                    let (r, worktree, task, settings) = (
                        r.clone(),
                        spec.worktree_path.clone(),
                        spec.task_id.to_string(),
                        settings.clone(),
                    );
                    Some(
                        tokio::task::spawn_blocking(move || {
                            super::remote::send(&r, &worktree, &task, &settings)
                        })
                        .await??,
                    )
                }
                None => None,
            };
            // Where the agent works: the worktree, or its copy on the other computer.
            let workdir = sent
                .as_ref()
                .map_or_else(|| spec.worktree_path.clone(), |s| PathBuf::from(&s.dir));
            let mut options = self.options.clone();
            options.cwd = workdir.clone();
            let approval = self.approval.unwrap_or(spec.approval);
            options.permission_mode =
                agent_mode(options.kind, &name, approval).map_err(anyhow::Error::msg)?;
            protect(&mut options, approval, &workdir, &self.protected);
            if let Some(r) = &self.remote {
                options.environment = chat_ui::chat_core::Environment::Ssh {
                    host: r.target.clone(),
                };
                // macOS's sandbox is for this computer; the gate below and the check of
                // what changed still keep protected folders out.
                options.sandbox_profile = None;
                let _ = tx
                    .send(WorkerEvent::PtyLine(format!(
                        "Running on {} over SSH.",
                        r.name
                    )))
                    .await;
            }
            // Bellona's tools: the browser and reporting back, scoped to this worker. Over
            // SSH they stay here.
            if let Some(socket) = &self.mcp
                && self.remote.is_none()
                && let Ok(exe) = std::env::current_exe()
            {
                options.mcp_config = Some(worker_mcp_config(
                    &exe,
                    socket,
                    &spec.task_id.to_string(),
                    &spec.domain,
                    &orchestrator_ui::orchestrator_core::text::worker_name(&spec.prompt, false),
                ));
            }
            let mut gate = PermissionGate::open(
                &self.store,
                &spec.task_id.to_string(),
                &spec.domain,
                self.globs.clone(),
                approval,
                &workdir,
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
            // Notes already made from the agent's log, so each shows once.
            let mut noted: HashSet<String> = HashSet::new();
            // What it got stuck on that the user was already asked about.
            let mut stuck_asked: HashSet<String> = HashSet::new();
            // After a turn, the worker waits for the user to answer what it asked, then
            // goes on in the same session with their answers. `told` is what it has.
            let mut told = HashSet::new();
            let mut waiting: Option<Duration> = None;
            let mut stopped = false;
            loop {
                if stopping(&task) {
                    stopped = true;
                    break;
                }
                let update = match waiting {
                    None => tokio::select! {
                        update = updates.next() => update,
                        _ = tokio::time::sleep(STOP_POLL) => continue,
                    },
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
                        // Asked in its reply rather than through the ask tool: the
                        // question goes to the Inbox all the same, and it waits for it.
                        if !failed {
                            let said = std::mem::take(&mut text.last).1;
                            // Discovery's report, whole, for the orchestrator to hand out.
                            if orchestrator_ui::orchestrator_core::coordinators::is_discovery_id(
                                &spec.domain,
                            ) && !said.trim().is_empty()
                            {
                                let _ = gate.store.append_worker_timeline(
                                    &bellona_core::WorkerTimelineRecord {
                                        task_id: task.clone(),
                                        domain: spec.domain.clone(),
                                        backend: name.clone(),
                                        kind: "reply".into(),
                                        message: said.clone(),
                                    },
                                );
                            }
                            // Stuck without asking (checks failed, or it wants the
                            // user to do something): asked in the Inbox too.
                            let asked = ask_from_reply(&gate.store, &task, &spec.domain, &said)
                                .or_else(|| {
                                    ask_if_stuck(
                                        &gate.store,
                                        &task,
                                        &spec.domain,
                                        &said,
                                        &mut stuck_asked,
                                    )
                                });
                            if let Some(question) = asked {
                                let short: String = question.chars().take(90).collect();
                                let note = format!(
                                    "Asked you in the Inbox: {short}{}",
                                    if short.len() < question.len() {
                                        "…"
                                    } else {
                                        ""
                                    }
                                );
                                let _ = tx.send(WorkerEvent::PtyLine(note.clone())).await;
                                super::worker_chat::note(&task, &note);
                            }
                        }
                        end = Some(result);
                        if failed {
                            break;
                        }
                        waiting = Some(Duration::ZERO);
                    }
                    AgentUpdate::Stderr(line) => match agent_log(&line) {
                        // Plain text: shown as it is.
                        None => {
                            let _ = tx.send(WorkerEvent::PtyLine(line)).await;
                        }
                        // The agent's own log: one plain note per thing worth knowing.
                        Some(Some(note)) if noted.insert(note.clone()) => {
                            let _ = tx.send(WorkerEvent::PtyLine(note)).await;
                        }
                        Some(_) => tracing::debug!(task = %task, "{line}"),
                    },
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
            // From the other computer: what it changed comes back to the worktree here.
            let mut brought: Option<String> = None;
            if let (Some(r), Some(sent)) = (self.remote.clone(), sent) {
                let worktree = spec.worktree_path.clone();
                let back = tokio::task::spawn_blocking(move || {
                    let back = super::remote::fetch(&r, &worktree, &sent);
                    super::remote::clean(&r, &sent);
                    back
                })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|b| b);
                if let Err(e) = back {
                    brought = Some(format!("{e:#}"));
                }
            }
            let event = match end {
                _ if brought.is_some() => WorkerEvent::Failed {
                    error: brought.unwrap_or_default(),
                },
                _ if stopped => WorkerEvent::Failed {
                    error: format!(
                        "{name} was stopped: its task was cancelled or moved to another \
                         coordinator."
                    ),
                },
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
mod tests;
