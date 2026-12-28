//! Persistent warm chat sessions for Captains and active/recent Mates.
//!
//! Instead of spawning a cold one-shot CLI process on every turn (re-booting the runtime,
//! re-connecting MCP, and re-sending the entire role skill + 30-line transcript), Bellona
//! keeps an in-memory LRU pool of warm [`chat_agent::Agent`] sessions and persists each
//! role's `session_id` in `<project>/.bellona/sessions.json`.
//!
//! - **Warm in RAM:** turns go straight over the already-open stream-json / ACP channel
//!   (or `codex exec resume`), with live streaming text updates and hot KV prompt caches.
//! - **Across restarts / LRU eviction:** `options.resume` restores the saved `session_id`
//!   so subsequent turns only need a compact state delta instead of the full skill +
//!   history dump.
//! - **Default effort (`medium`):** keeps the user's full flagship model for tough
//!   questions and architectural decisions while avoiding slow max-thinking on routine
//!   task routing.
//! - **Stand-in script fallback:** if a non-interactive test script exits immediately
//!   without speaking stream-json/ACP, transparently falls back to one-shot execution.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use chat_ui::chat_core::agent::{self as chat_agent, AgentEvent, AgentUpdate, Block, Delta};
use chat_ui::chat_core::{AgentOptions, PermissionAnswer};
use futures::StreamExt as _;
use orchestrator_ui::orchestrator_core::agent::Caller;
use orchestrator_ui::orchestrator_core::model::{TalkLine, UnixSecs};
use orchestrator_ui::orchestrator_core::runtime::Event;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{self, UnboundedSender};

use super::now;
use super::talk::{CAPTAIN_TIMEOUT, run_turn_then, save_lines};

/// Maximum number of Mate sessions kept warm simultaneously in memory (Captains are never
/// evicted; evicted Mates keep their `session_id` in `.bellona/sessions.json` to resume).
pub(crate) const MAX_WARM_MATES: usize = 12;

/// How long a background turn gets to stop when the user's message cuts in.
const INTERRUPT_GRACE: Duration = Duration::from_secs(10);

/// Minimum interval between streamed intermediate UI updates during a turn.
const STREAM_THROTTLE: Duration = Duration::from_millis(120);

/// Persisted session metadata for one Captain or Mate in `<project>/.bellona/sessions.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedSession {
    pub session_id: String,
    pub agent: String,
    pub primed: bool,
    pub updated_at: UnixSecs,
}

pub(crate) fn sessions_file(root: &Path) -> PathBuf {
    root.join(".bellona").join("sessions.json")
}

pub(crate) fn actor_slot(coordinator: Option<&str>) -> String {
    match coordinator {
        None => "captain".to_string(),
        Some(c) => format!("mate:{c}"),
    }
}

/// Which agent, account and settings a session belongs to. Saved in sessions.json, so the
/// account's environment goes in only as a hash: its values may hold secrets.
pub(crate) fn agent_fingerprint(options: &AgentOptions) -> String {
    use std::hash::{Hash as _, Hasher as _};
    let prog = options
        .program
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| format!("{:?}", options.kind));
    let model = options.model.as_deref().unwrap_or("default");
    let mut h = std::collections::hash_map::DefaultHasher::new();
    // Sorted: the environment's order can change from one launch to the next.
    let mut env: Vec<&(String, String)> = options.env.iter().collect();
    env.sort();
    env.hash(&mut h);
    options.effort.hash(&mut h);
    format!("{:?}:{prog}:{model}:{:x}", options.kind, h.finish())
}

/// Agents that pick a saved conversation back up from its id (`options.resume`). Any other
/// agent starts a new conversation on spawn, which needs the full briefing.
fn resumes(options: &AgentOptions) -> bool {
    matches!(
        options.kind,
        chat_agent::AgentKind::Claude | chat_agent::AgentKind::Codex
    )
}

/// The saved conversation to resume for `slot`, if this agent can resume one and it was
/// saved under fingerprint `fp` (taken before Bellona adjusts the options for the role).
fn resume_id(root: &Path, slot: &str, options: &AgentOptions, fp: &str) -> Option<String> {
    if !resumes(options) {
        return None;
    }
    load_sessions(root)
        .remove(slot)
        .filter(|s| s.primed && !s.session_id.is_empty() && s.agent == fp)
        .map(|s| s.session_id)
}

/// sessions.json is shared by every actor: one read-modify-write at a time.
static SESSIONS_LOCK: Mutex<()> = Mutex::new(());

fn write_sessions(path: &Path, map: &HashMap<String, SavedSession>) {
    if let Ok(json) = serde_json::to_string_pretty(map) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

pub(crate) fn load_sessions(root: &Path) -> HashMap<String, SavedSession> {
    std::fs::read_to_string(sessions_file(root))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub(crate) fn save_session(root: &Path, slot: &str, entry: SavedSession) {
    let path = sessions_file(root);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _held = SESSIONS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut map = load_sessions(root);
    map.insert(slot.to_string(), entry);
    write_sessions(&path, &map);
}

pub(crate) fn clear_session(root: &Path, slot: &str) {
    let path = sessions_file(root);
    let _held = SESSIONS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut map = load_sessions(root);
    if map.remove(slot).is_some() {
        write_sessions(&path, &map);
    }
}

/// Returns the saved `session_id` when `slot` already has a primed session for `options`.
#[cfg(test)]
pub(crate) fn primed_session_id(root: &Path, slot: &str, options: &AgentOptions) -> Option<String> {
    let fp = agent_fingerprint(options);
    load_sessions(root)
        .remove(slot)
        .filter(|s| s.primed && !s.session_id.is_empty() && s.agent == fp)
        .map(|s| s.session_id)
}

/// Builds the `--mcp-config` JSON scoping Bellona's unified MCP socket to `caller`'s role.
pub(crate) fn role_mcp_config(exe: &Path, socket: &Path, caller: &Caller) -> Option<String> {
    if !socket.exists() {
        return None;
    }
    let mut args = vec![
        "--mcp-bridge".to_string(),
        socket.display().to_string(),
        "--as".into(),
        caller.role.name().to_string(),
        "--scope".into(),
        caller.role.as_str().into(),
    ];
    if let Some(p) = &caller.project {
        args.extend(["--project".into(), p.clone()]);
    }
    if let Some(c) = &caller.coordinator {
        args.extend(["--coordinator".into(), c.clone()]);
    }
    Some(
        serde_json::json!({
            "mcpServers": {
                "bellona": {
                    "type": "stdio",
                    "command": exe,
                    "args": args,
                }
            }
        })
        .to_string(),
    )
}

/// Whether `tool_name` is allowed automatically for `caller` (read-only inspection tools
/// and `caller`'s own Bellona MCP tools). File writes and arbitrary shell commands are
/// denied so Captains and Mates always delegate code changes to Bots.
fn role_tool_allowed(tool_name: &str, caller: &Caller) -> bool {
    if matches!(
        tool_name,
        "Read" | "Glob" | "Grep" | "LS" | "TodoWrite" | "WebSearch"
    ) {
        return true;
    }
    let bare = tool_name
        .strip_prefix("mcp__")
        .and_then(|r| r.strip_prefix("bellona__"))
        .unwrap_or(tool_name);
    caller.role.tools().contains(&bare)
}

pub(crate) struct TurnRequest {
    pub project: String,
    pub coordinator: Option<String>,
    pub root: PathBuf,
    pub options: AgentOptions,
    pub caller: Caller,
    /// Compact prompt used when the session is already primed in RAM or resumed by ID.
    pub delta_prompt: String,
    /// Full prompt (with role skill + recent history) used on a brand-new session or
    /// one-shot fallback.
    pub full_prompt: String,
    pub fallback: Option<Command>,
    /// The user's own message: it goes ahead of background turns (roll-ups, Mates'
    /// questions, Bot reports) and asks a running one to stop and wait its turn.
    pub urgent: bool,
    pub answer: TalkLine,
    pub heading: Option<String>,
    pub events: UnboundedSender<Vec<Event>>,
    pub done: Box<dyn FnOnce() + Send + 'static>,
}

struct TurnJob {
    /// Already run once on a resumed session that turned out to be gone.
    retried: bool,
    urgent: bool,
    delta_prompt: String,
    full_prompt: String,
    fallback: Option<Command>,
    answer: TalkLine,
    heading: Option<String>,
    root: PathBuf,
    events: UnboundedSender<Vec<Event>>,
    done: Box<dyn FnOnce() + Send + 'static>,
}

struct WarmEntry {
    is_mate: bool,
    agent_fp: String,
    tx: UnboundedSender<TurnJob>,
    /// The user's messages, which go first.
    urgent_tx: UnboundedSender<TurnJob>,
    busy: Arc<AtomicBool>,
    last_used: Instant,
}

#[derive(Default)]
pub(crate) struct SessionPool {
    entries: Mutex<HashMap<String, WarmEntry>>,
    /// Program paths discovered to be plain non-streaming scripts (e.g. fake `#!/bin/sh`
    /// stand-ins in unit tests), routed straight to one-shot execution.
    oneshot_programs: Arc<Mutex<HashSet<PathBuf>>>,
}

impl SessionPool {
    /// Runs a Captain or Mate turn on a warm persistent session when supported, falling
    /// back cleanly to one-shot execution when `tokio` is absent or the backend doesn't
    /// keep sessions.
    pub fn run(&self, tokio: Option<&'static tokio::runtime::Runtime>, req: TurnRequest) {
        // Warm sessions only for agents that run here and hold a conversation open: an
        // SSH or cloud account, CodeRabbit (a cloud coding task) and plain CLIs keep the
        // one-shot path, as before.
        let use_oneshot = tokio.is_none()
            || !req.options.kind.capabilities().remembers
            || req.options.environment != chat_ui::chat_core::Environment::Local
            || !matches!(
                req.options.kind,
                chat_agent::AgentKind::Claude
                    | chat_agent::AgentKind::Codex
                    | chat_agent::AgentKind::Acp
            )
            || req.options.program.as_ref().is_some_and(|p| {
                self.oneshot_programs
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains(p)
            });
        let Some(rt) = tokio.filter(|_| !use_oneshot) else {
            Self::run_fallback(req);
            return;
        };

        let slot = actor_slot(req.coordinator.as_deref());
        let key = format!("{}::{slot}", req.project);
        let fp = agent_fingerprint(&req.options);
        let is_mate = req.coordinator.is_some();

        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let reuse_tx = entries.get_mut(&key).and_then(|e| {
            if e.agent_fp == fp && !e.tx.is_closed() {
                e.last_used = Instant::now();
                Some(if req.urgent {
                    e.urgent_tx.clone()
                } else {
                    e.tx.clone()
                })
            } else {
                None
            }
        });

        let job = TurnJob {
            retried: false,
            urgent: req.urgent,
            delta_prompt: req.delta_prompt,
            full_prompt: req.full_prompt,
            fallback: req.fallback,
            answer: req.answer,
            heading: req.heading,
            root: req.root.clone(),
            events: req.events,
            done: req.done,
        };

        let job = match reuse_tx {
            Some(tx) => match tx.send(job) {
                Ok(()) => return,
                Err(mpsc::error::SendError(recovered)) => recovered,
            },
            None => job,
        };

        // Enforce LRU cap across warm Mates before inserting a new Mate actor.
        if is_mate {
            Self::evict_lru_mates(&mut entries, MAX_WARM_MATES.saturating_sub(1));
        }

        let resume_id = resume_id(&req.root, &slot, &req.options, &fp);
        let primed = Arc::new(AtomicBool::new(resume_id.is_some()));
        let busy = Arc::new(AtomicBool::new(true));
        let (tx, rx) = mpsc::unbounded_channel();
        let (urgent_tx, urgent_rx) = mpsc::unbounded_channel();
        let _ = if job.urgent {
            urgent_tx.send(job)
        } else {
            tx.send(job)
        };

        entries.insert(
            key,
            WarmEntry {
                is_mate,
                agent_fp: fp.clone(),
                tx,
                urgent_tx,
                busy: busy.clone(),
                last_used: Instant::now(),
            },
        );
        drop(entries);

        let mut options = req.options;
        options.cwd = req.root.clone();
        options.resume = resume_id;
        // Captains and Mates only read and use Bellona's tools: the account's own flags
        // (which may skip permissions or auto-edit) don't apply, and each agent is held to
        // asking (Claude, whose asks `role_tool_allowed` answers) or to a read-only sandbox
        // (Codex), as the one-shot path held them.
        options.extra_args.clear();
        options.permission_mode = match options.kind {
            chat_agent::AgentKind::Claude => Some("default".into()),
            chat_agent::AgentKind::Codex => Some("plan".into()),
            _ => None,
        };
        // Default to `medium` effort so routine routing stays fast while flagship models
        // still reason well on tough questions and architectural decisions.
        if options.effort.is_none() {
            options.effort = Some("medium".to_string());
        }
        if let Ok(exe) = std::env::current_exe() {
            let socket = crate::app::mcp::socket_path(&req.root);
            if let Some(cfg) = role_mcp_config(&exe, &socket, &req.caller) {
                options.mcp_config = Some(cfg);
            }
        }

        let oneshot_programs = self.oneshot_programs.clone();
        let caller = req.caller;
        rt.spawn(async move {
            drive_warm_actor(
                options,
                fp,
                slot,
                caller,
                primed,
                busy,
                oneshot_programs,
                rx,
                urgent_rx,
            )
            .await;
        });
    }

    fn evict_lru_mates(entries: &mut HashMap<String, WarmEntry>, max_mates: usize) {
        loop {
            let mate_count = entries.values().filter(|e| e.is_mate).count();
            if mate_count <= max_mates {
                break;
            }
            let victim = entries
                .iter()
                .filter(|(_, e)| e.is_mate && !e.busy.load(Ordering::Relaxed))
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone());
            match victim {
                Some(k) => {
                    entries.remove(&k);
                }
                None => break,
            }
        }
    }

    fn run_fallback(req: TurnRequest) {
        if let Some(cmd) = req.fallback {
            run_turn_then(
                cmd,
                CAPTAIN_TIMEOUT,
                req.answer,
                req.heading,
                Some(req.root),
                req.events,
                req.done,
            );
        } else {
            (req.done)();
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn drive_warm_actor(
    mut options: AgentOptions,
    agent_fp: String,
    slot: String,
    caller: Caller,
    primed: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    oneshot_programs: Arc<Mutex<HashSet<PathBuf>>>,
    mut rx: mpsc::UnboundedReceiver<TurnJob>,
    mut urgent_rx: mpsc::UnboundedReceiver<TurnJob>,
) {
    let mut live: Option<(Arc<dyn chat_agent::Agent>, chat_agent::Updates)> = None;
    // A turn whose resumed session turned out to be gone: tried once more, fresh.
    let mut retry: Option<TurnJob> = None;
    // Turns sent to the live process so far (the first one is where a stale resume shows).
    let mut turns_on_live = 0usize;
    // Background turns a user message interrupted: redone next, before new background ones.
    let mut deferred: std::collections::VecDeque<TurnJob> = std::collections::VecDeque::new();
    let mut urgent_open = true;

    loop {
        // Next: a retry, then the user's messages, then interrupted background turns,
        // then whatever comes (the user's first).
        let next = match retry.take() {
            Some(job) => Some(job),
            None => match urgent_rx.try_recv() {
                Ok(job) => Some(job),
                Err(_) => match deferred.pop_front() {
                    Some(job) => Some(job),
                    None => tokio::select! {
                        biased;
                        job = urgent_rx.recv(), if urgent_open => match job {
                            Some(job) => Some(job),
                            None => {
                                urgent_open = false;
                                continue;
                            }
                        },
                        job = rx.recv() => job,
                    },
                },
            },
        };
        let Some(mut job) = next else { break };
        busy.store(true, Ordering::Relaxed);

        // Found to be a plain script on an earlier turn: every later turn runs once.
        if let Some(prog) = &options.program
            && oneshot_programs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(prog)
        {
            if let Some(cmd) = job.fallback.take() {
                run_turn_then(
                    cmd,
                    CAPTAIN_TIMEOUT,
                    job.answer,
                    job.heading,
                    Some(job.root),
                    job.events,
                    job.done,
                );
            } else {
                finish_with_error(job, "The agent couldn't start".into());
            }
            busy.store(false, Ordering::Relaxed);
            continue;
        }

        if live.is_none() {
            options.resume = resume_id(&job.root, &slot, &options, &agent_fp);
            primed.store(options.resume.is_some(), Ordering::Relaxed);
            turns_on_live = 0;
            match chat_agent::spawn(&options) {
                Ok(pair) => live = Some(pair),
                Err(e) => {
                    if let Some(cmd) = job.fallback.take() {
                        run_turn_then(
                            cmd,
                            CAPTAIN_TIMEOUT,
                            job.answer,
                            job.heading,
                            Some(job.root),
                            job.events,
                            job.done,
                        );
                    } else {
                        finish_with_error(job, format!("The agent couldn't start: {e}"));
                    }
                    busy.store(false, Ordering::Relaxed);
                    continue;
                }
            }
        }

        let (agent, updates) = live.as_mut().expect("spawned above");
        let was_primed = primed.load(Ordering::Relaxed);
        let first_on_live = turns_on_live == 0;
        turns_on_live += 1;
        let prompt = if was_primed {
            &job.delta_prompt
        } else {
            &job.full_prompt
        };

        if let Err(e) = agent.send_user(prompt, &[]) {
            // Broken pipe / exited daemon: respawn once on full prompt or fall back.
            live = None;
            clear_session(&job.root, &slot);
            primed.store(false, Ordering::Relaxed);
            if let Some(cmd) = job.fallback.take() {
                run_turn_then(
                    cmd,
                    CAPTAIN_TIMEOUT,
                    job.answer,
                    job.heading,
                    Some(job.root),
                    job.events,
                    job.done,
                );
            } else {
                finish_with_error(job, format!("The agent stopped: {e}"));
            }
            busy.store(false, Ordering::Relaxed);
            continue;
        }

        let mut acc = String::new();
        let mut streamed_msgs: HashSet<String> = HashSet::new();
        let mut saw_protocol = false;
        let mut turn_finished = false;
        let mut turn_error = false;
        let mut last_emit = Instant::now();
        let deadline = tokio::time::Instant::now() + CAPTAIN_TIMEOUT;
        // A user message that arrived during this background turn, and how long the turn
        // has left to stop after being asked.
        let mut cut_in: Option<TurnJob> = None;
        let mut stop_by: Option<tokio::time::Instant> = None;

        loop {
            let until = stop_by.map_or(deadline, |s| s.min(deadline));
            let next = tokio::select! {
                biased;
                u = urgent_rx.recv(), if !job.urgent && cut_in.is_none() && urgent_open => {
                    match u {
                        Some(u) => {
                            cut_in = Some(u);
                            // Sent now; its reply doesn't matter (the turn's end does).
                            drop(agent.interrupt());
                            stop_by = Some(tokio::time::Instant::now() + INTERRUPT_GRACE);
                        }
                        None => urgent_open = false,
                    }
                    continue;
                }
                n = tokio::time::timeout_at(until, updates.next()) => n,
            };
            let Ok(Some(update)) = next else {
                if next.is_err() && cut_in.is_some() {
                    // Asked to stop and didn't in time: stopped, picked up again later.
                    agent.kill();
                } else if next.is_err() {
                    agent.kill();
                    if acc.trim().is_empty() {
                        acc = "(The agent took too long.)".to_string();
                    } else {
                        acc.push_str("\n\n(The agent couldn't add more: took too long.)");
                    }
                }
                // Its stream ended (or it was stopped): don't send it the next turn.
                live = None;
                break;
            };

            match update {
                AgentUpdate::Event(AgentEvent::SessionStarted(init)) => {
                    saw_protocol = true;
                    // Primed only once a turn on it succeeds (below).
                    if !init.session_id.is_empty() && !was_primed {
                        save_session(
                            &job.root,
                            &slot,
                            SavedSession {
                                session_id: init.session_id,
                                agent: agent_fp.clone(),
                                primed: false,
                                updated_at: now(),
                            },
                        );
                    }
                }
                AgentUpdate::Event(AgentEvent::BlockStart {
                    message_id,
                    block: Block::Text(t),
                    ..
                }) => {
                    saw_protocol = true;
                    streamed_msgs.insert(message_id);
                    acc.push_str(&t);
                }
                AgentUpdate::Event(AgentEvent::BlockDelta {
                    message_id,
                    delta: Delta::Text(t),
                    ..
                }) => {
                    saw_protocol = true;
                    streamed_msgs.insert(message_id);
                    acc.push_str(&t);
                    if last_emit.elapsed() >= STREAM_THROTTLE && !acc.trim().is_empty() {
                        last_emit = Instant::now();
                        let mut preview = job.answer.clone();
                        preview.text = with_heading(&job.heading, acc.trim());
                        preview.pending = true;
                        let _ = job.events.send(vec![Event::Said(Box::new(preview))]);
                    }
                }
                AgentUpdate::Event(AgentEvent::Message {
                    message_id, blocks, ..
                }) if !streamed_msgs.contains(&message_id) => {
                    saw_protocol = true;
                    for b in blocks {
                        if let Block::Text(t) = b {
                            acc.push_str(&t);
                        }
                    }
                }
                AgentUpdate::Event(AgentEvent::Permission {
                    request_id,
                    request,
                }) => {
                    saw_protocol = true;
                    let answer = if role_tool_allowed(&request.tool_name, &caller) {
                        PermissionAnswer::Allow {
                            input: request.input,
                            remember: Vec::new(),
                        }
                    } else {
                        PermissionAnswer::Deny {
                            message: "Captains and Mates delegate file edits and shell commands \
                                      to Bots rather than modifying files directly."
                                .to_string(),
                            interrupt: false,
                        }
                    };
                    let _ = agent.answer(&request_id, &answer);
                }
                AgentUpdate::Event(AgentEvent::TurnEnd(res)) => {
                    saw_protocol = true;
                    turn_finished = true;
                    turn_error = res.is_error;
                    if !res.session_id.is_empty() && !res.is_error {
                        save_session(
                            &job.root,
                            &slot,
                            SavedSession {
                                session_id: res.session_id,
                                agent: agent_fp.clone(),
                                primed: true,
                                updated_at: now(),
                            },
                        );
                    }
                    if acc.trim().is_empty()
                        && let Some(r) = res.result
                        && !r.trim().is_empty()
                    {
                        acc = r;
                    }
                    if !res.is_error {
                        primed.store(true, Ordering::Relaxed);
                    }
                    break;
                }
                AgentUpdate::Exited(_) => {
                    live = None;
                    break;
                }
                _ => {}
            }
        }

        // It exited without a word after resuming a saved session: that session is gone
        // (expired, deleted, another machine). Forget it and run this turn again on a fresh
        // session with the full briefing, instead of taking the agent for a plain script.
        // Interrupted for the user: unless it finished anyway, this background turn runs
        // again after the user's message (its placeholder stays until then).
        if let Some(u) = cut_in.take() {
            if !(turn_finished && !turn_error) {
                deferred.push_front(job);
                retry = Some(u);
                busy.store(false, Ordering::Relaxed);
                continue;
            }
            retry = Some(u);
        }

        let silent = !saw_protocol && !turn_finished && acc.trim().is_empty();
        if was_primed && first_on_live && !job.retried && (silent || turn_error) {
            if let Some((agent, _)) = live.take() {
                agent.kill();
            }
            clear_session(&job.root, &slot);
            primed.store(false, Ordering::Relaxed);
            job.retried = true;
            retry = Some(job);
            continue;
        }

        // Plain-text stand-in script (e.g. `#!/bin/sh\necho 'On it.'` in tests) that exited
        // without speaking stream-json/ACP: remember the binary and run via one-shot.
        if !saw_protocol && !turn_finished && acc.trim().is_empty() {
            if let Some(prog) = &options.program {
                oneshot_programs
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(prog.clone());
            }
            if let Some(cmd) = job.fallback.take() {
                run_turn_then(
                    cmd,
                    CAPTAIN_TIMEOUT,
                    job.answer,
                    job.heading,
                    Some(job.root),
                    job.events,
                    job.done,
                );
                busy.store(false, Ordering::Relaxed);
                continue;
            }
        }

        // Resume failed on a stale/deleted upstream session ID: clear saved session so the
        // next turn starts fresh.
        if !turn_finished && was_primed && acc.trim().is_empty() {
            clear_session(&job.root, &slot);
            primed.store(false, Ordering::Relaxed);
        }

        if !acc.trim().is_empty() {
            job.answer.text = with_heading(&job.heading, acc.trim());
        } else if let Some(h) = &job.heading {
            job.answer.text = format!("{h}\n\n{}", job.answer.text);
        }
        job.answer.pending = false;
        save_lines(&job.root, std::slice::from_ref(&job.answer));
        let _ = job.events.send(vec![Event::Said(Box::new(job.answer))]);
        (job.done)();
        busy.store(false, Ordering::Relaxed);
    }
}

fn with_heading(heading: &Option<String>, body: &str) -> String {
    match heading {
        Some(h) => format!("{h}\n\n{body}"),
        None => body.to_string(),
    }
}

fn finish_with_error(mut job: TurnJob, msg: String) {
    job.answer.text.push_str(&format!("\n\n({msg}.)"));
    if let Some(h) = &job.heading {
        job.answer.text = format!("{h}\n\n{}", job.answer.text);
    }
    job.answer.pending = false;
    save_lines(&job.root, std::slice::from_ref(&job.answer));
    let _ = job.events.send(vec![Event::Said(Box::new(job.answer))]);
    (job.done)();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_sessions_persist_and_invalidate_when_agent_changes() {
        let dir = std::env::temp_dir().join(format!("bellona-sess-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut opts = AgentOptions::new(&dir);
        opts.program = Some(PathBuf::from("/usr/local/bin/claude"));
        opts.model = Some("claude-sonnet-4-5".into());

        assert_eq!(primed_session_id(&dir, "captain", &opts), None);
        save_session(
            &dir,
            "captain",
            SavedSession {
                session_id: "sess-abc-123".into(),
                agent: agent_fingerprint(&opts),
                primed: true,
                updated_at: 42,
            },
        );
        assert_eq!(
            primed_session_id(&dir, "captain", &opts).as_deref(),
            Some("sess-abc-123")
        );

        // Switching agent or model invalidates the old session ID cleanly.
        opts.model = Some("claude-opus-4-5".into());
        assert_eq!(primed_session_id(&dir, "captain", &opts), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lru_evicts_oldest_idle_mates_but_keeps_captains_and_busy_mates() {
        let mut map = HashMap::new();
        let base = Instant::now();
        let insert = |map: &mut HashMap<String, WarmEntry>,
                      key: &str,
                      is_mate: bool,
                      busy: bool,
                      age_secs: u64| {
            let (tx, _rx) = mpsc::unbounded_channel();
            let (urgent_tx, _urgent_rx) = mpsc::unbounded_channel();
            map.insert(
                key.to_string(),
                WarmEntry {
                    is_mate,
                    agent_fp: "fp".into(),
                    tx,
                    urgent_tx,
                    busy: Arc::new(AtomicBool::new(busy)),
                    last_used: base
                        .checked_sub(Duration::from_secs(age_secs))
                        .unwrap_or(base),
                },
            );
        };
        insert(&mut map, "p1::captain", false, false, 999);
        insert(&mut map, "p1::mate:busy-old", true, true, 500);
        insert(&mut map, "p1::mate:idle-oldest", true, false, 400);
        insert(&mut map, "p1::mate:idle-newer", true, false, 100);

        SessionPool::evict_lru_mates(&mut map, 2);
        assert!(map.contains_key("p1::captain"));
        assert!(map.contains_key("p1::mate:busy-old"));
        assert!(map.contains_key("p1::mate:idle-newer"));
        assert!(!map.contains_key("p1::mate:idle-oldest"));
    }

    #[test]
    fn warm_session_reuses_one_process_persists_session_id_and_switches_to_delta_prompt() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = std::env::temp_dir().join(format!("bellona-warm-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let log_file = dir.join("spawns.log");
        let prompts_file = dir.join("prompts.log");
        let fake = dir.join("bin").join("claude");
        // Pure POSIX sh stream-json mock: stays alive across stdin lines, logs once per
        // process spawn, and replies to every user turn on the same warm process.
        let sh_script = format!(
            "#!/bin/sh\n\
             echo SPAWN >> '{}'\n\
             printf '%s\\n' '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"warm-sess-99\",\"model\":\"sonnet\"}}'\n\
             i=0\n\
             while IFS= read -r raw; do\n\
               i=$((i + 1))\n\
               printf '%s\\n' \"$raw\" >> '{}'\n\
               printf '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"Warm reply %d.\",\"session_id\":\"warm-sess-99\"}}\\n' \"$i\"\n\
             done\n",
            log_file.display(),
            prompts_file.display(),
        );
        std::fs::write(&fake, sh_script).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

        let rt: &'static tokio::runtime::Runtime = Box::leak(Box::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap(),
        ));
        let pool = SessionPool::default();
        let mut opts = AgentOptions::new(&dir);
        opts.program = Some(fake);
        let (tx, mut rx) = mpsc::unbounded_channel();

        let send_turn = |id: &str| {
            let mut answer = crate::app::orchestrator::talk::orchestrator_line(
                Some("p1"),
                "Thinking…".into(),
                1,
            );
            answer.id = id.into();
            answer.pending = true;
            pool.run(
                Some(rt),
                TurnRequest {
                    project: "p1".into(),
                    coordinator: None,
                    root: dir.clone(),
                    options: opts.clone(),
                    caller: Caller::orchestrator(Some("p1".into())),
                    delta_prompt: "DELTA_ONLY_PROMPT".into(),
                    full_prompt: "FULL_INITIAL_SKILL_AND_HISTORY_PROMPT".into(),
                    fallback: None,
                    urgent: false,
                    answer,
                    heading: None,
                    events: tx.clone(),
                    done: Box::new(|| {}),
                },
            );
        };

        let wait_reply = |rx: &mut mpsc::UnboundedReceiver<Vec<Event>>, want_id: &str| {
            rt.block_on(async {
                // Generous: a whole-workspace test run can be slow to start processes.
                tokio::time::timeout(Duration::from_secs(30), async {
                    loop {
                        for e in rx.recv().await.unwrap() {
                            if let Event::Said(l) = e
                                && l.id == want_id
                                && !l.pending
                            {
                                return l.text;
                            }
                        }
                    }
                })
                .await
                .expect("warm turn completed")
            })
        };

        send_turn("turn-1");
        assert_eq!(wait_reply(&mut rx, "turn-1"), "Warm reply 1.");
        assert_eq!(
            primed_session_id(&dir, "captain", &opts).as_deref(),
            Some("warm-sess-99")
        );

        send_turn("turn-2");
        assert_eq!(wait_reply(&mut rx, "turn-2"), "Warm reply 2.");

        let spawns = std::fs::read_to_string(&log_file).unwrap();
        assert_eq!(
            spawns.lines().count(),
            1,
            "reused the exact same warm process"
        );
        let prompts = std::fs::read_to_string(&prompts_file).unwrap();
        let lines: Vec<&str> = prompts.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("FULL_INITIAL_SKILL_AND_HISTORY_PROMPT"));
        assert!(lines[1].contains("DELTA_ONLY_PROMPT"));
        assert!(!lines[1].contains("FULL_INITIAL_SKILL_AND_HISTORY_PROMPT"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_users_message_cuts_in_on_a_background_turn_which_runs_again_after() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = std::env::temp_dir().join(format!("bellona-cutin-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let prompts_file = dir.join("prompts.log");
        let fake = dir.join("bin").join("claude");
        // A stream-json stand-in: its first background turn takes a minute unless it's
        // interrupted; every other turn answers at once.
        let script = format!(
            r#"#!/usr/bin/python3 -I
import json, sys, threading
log = open({log:?}, "a")
def out(o):
    sys.stdout.write(json.dumps(o) + "\n"); sys.stdout.flush()
out({{"type": "system", "subtype": "init", "session_id": "cut-1"}})
slow = {{"timer": None, "done": False}}
def result(text, error=False):
    out({{"type": "result", "subtype": "error_during_execution" if error else "success",
          "is_error": error, "result": text, "session_id": "cut-1"}})
for line in sys.stdin:
    m = json.loads(line)
    if m.get("type") == "control_request":
        out({{"type": "control_response", "response": {{"subtype": "success",
              "request_id": m.get("request_id"), "response": {{}}}}}})
        if m.get("request", {{}}).get("subtype") == "interrupt" and slow["timer"]:
            slow["timer"].cancel(); slow["timer"] = None
            result("", error=True)
        continue
    text = json.dumps(m.get("message", {{}}).get("content", ""))
    tag = "BG" if "BG" in text else "USER"
    log.write(tag + "\n"); log.flush()
    if tag == "BG" and not slow["done"]:
        slow["done"] = True
        slow["timer"] = threading.Timer(60, lambda: result("Slow background reply."))
        slow["timer"].start()
    else:
        result("Reply to " + tag + ".")
"#,
            log = prompts_file.display().to_string(),
        );
        std::fs::write(&fake, script).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

        let rt: &'static tokio::runtime::Runtime = Box::leak(Box::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap(),
        ));
        let pool = SessionPool::default();
        let mut opts = AgentOptions::new(&dir);
        opts.program = Some(fake);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let send = |id: &str, urgent: bool, marker: &str| {
            let mut answer = crate::app::orchestrator::talk::orchestrator_line(
                Some("p1"),
                "Thinking…".into(),
                1,
            );
            answer.id = id.into();
            answer.pending = true;
            pool.run(
                Some(rt),
                TurnRequest {
                    project: "p1".into(),
                    coordinator: None,
                    root: dir.clone(),
                    options: opts.clone(),
                    caller: Caller::orchestrator(Some("p1".into())),
                    delta_prompt: format!("delta {marker}"),
                    full_prompt: format!("full {marker}"),
                    fallback: None,
                    urgent,
                    answer,
                    heading: None,
                    events: tx.clone(),
                    done: Box::new(|| {}),
                },
            );
        };

        send("bg", false, "BG");
        std::thread::sleep(Duration::from_millis(800));
        send("user", true, "USER");

        // Final answers in the order they land.
        let order: Vec<(String, String)> = rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(40), async {
                let mut got = Vec::new();
                while got.len() < 2 {
                    for e in rx.recv().await.unwrap() {
                        if let Event::Said(l) = e
                            && !l.pending
                        {
                            got.push((l.id.clone(), l.text.clone()));
                        }
                    }
                }
                got
            })
            .await
            .expect("both turns finished")
        });
        assert_eq!(order[0], ("user".to_string(), "Reply to USER.".to_string()));
        assert_eq!(order[1], ("bg".to_string(), "Reply to BG.".to_string()));
        let prompts = std::fs::read_to_string(&prompts_file).unwrap();
        assert_eq!(prompts.lines().collect::<Vec<_>>(), ["BG", "USER", "BG"]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
