//! The Command Center's adapter over `bellona-core`.
//!
//! - [`load`] builds `orchestrator_core`'s [`Snapshot`] from the onboarded projects: their
//!   domains become coordinators, epics become quests, worker records become workers, and
//!   open gates, approvals, sandbox denials, conflicts and budget pauses become waiting
//!   items ("needs").
//! - [`Index::convert`] turns `bellona-core`'s runtime events ([`HierarchyEvent`],
//!   [`BudgetCheckOutcome`], [`MergeGateOutcome`], usage-window readings) into
//!   [`Event`]s.
//! - [`CoreRuntime`] implements [`Runtime`] on [`CoreEngine`]: one engine per project,
//!   opened when first needed and shared with the unified MCP server.
//!
//! Coordinator ids come from the domains' own ids (`DiscoveredDomain::id`), never from
//! `hierarchy::Domain`'s fixed variants: events name a domain by id, name or
//! `Domain::Custom`, and [`Index::coordinator`] resolves all three.

mod coordinators;
pub(crate) mod remote;
mod rules;
pub(crate) mod sessions;
pub(crate) mod signin;
mod talk;
mod worker;
pub(crate) mod worker_chat;

pub(crate) use rules::apply_personal;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use anyhow::{Context as _, anyhow, bail};
use bellona_core::backends::WorkerBackend;
use bellona_core::{
    ApprovalDecision, BudgetCheckOutcome, CoreEngine, DiscoveredDomain, Domain, EpicRecord,
    HierarchyEvent, MergeGateOutcome, ProjectConfig, StateStore, WorkerRecord,
    WorkerStatus as CoreStatus, discover_workspace_domains, grant_temporary_lease,
};
use orchestrator_ui::orchestrator_core::{
    model::*,
    runtime::{DispatchRequest, Event, PauseScope, QuestCommand, Runtime, TaskPicks},
};
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;

/// The epic `CoreEngine::open_workspace` creates for workers run outside a quest.
const DEFAULT_EPIC: &str = "epic-cow-worktrees";
/// How long a usage window lasts when the reading doesn't say.
const WINDOW_HOURS: u16 = 5;
/// Usage at which a `limit` item is raised.
const LIMIT_PCT: u8 = 90;

/// An onboarded project, as the adapter needs it.
#[derive(Clone, Debug, Default)]
pub(crate) struct ProjectRef {
    pub id: ProjectId,
    pub name: String,
    pub root: PathBuf,
    /// Domains saved during onboarding, used when the project has no `.bellona` config.
    pub saved_domains: Vec<DiscoveredDomain>,
    /// The project's default agent: its account id and agent id (`"claude"`, …).
    pub account: Option<(AccountId, AgentId)>,
    /// Its id in Bellona's settings.
    pub settings_id: Option<uuid::Uuid>,
    /// The user's own Rules-editor settings for it.
    pub personal: bellona_core::settings::OrchestratorProjectSettings,
}

/// An onboarded agent, as an account in the Command Center.
#[derive(Clone, Debug)]
pub(crate) struct AccountRef {
    pub id: AccountId,
    pub agent: AgentId,
    pub label: String,
    /// How a worker starts this agent (as the chat does), or why it can't.
    pub run: Result<chat_ui::chat_core::AgentOptions, &'static str>,
}

/// The palette's agent id for an agent program (`/usr/local/bin/claude` → `"claude"`).
pub(crate) fn agent_id(program: &str) -> AgentId {
    let name = Path::new(program.trim())
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match name.as_str() {
        "claude" | "claude-code" => "claude",
        "codex" | "codex-acp" => "codex",
        "agy" | "antigravity" | "gemini" => "gemini",
        "coderabbit" | "cr" => "coderabbit",
        other => return other.trim_end_matches("-acp").to_string(),
    }
    .into()
}

// ------------------------------------------------------------------------ index

/// What the adapter needs to map `bellona-core` ids to the snapshot's, and back.
#[derive(Clone, Debug, Default)]
pub(crate) struct Index {
    pub projects: HashMap<ProjectId, ProjectRef>,
    /// Coordinator id → (project, domain id, domain name).
    pub coordinators: HashMap<CoordinatorId, (ProjectId, String, String)>,
    /// Worker task id → (coordinator, slug, quest).
    pub workers: HashMap<String, (CoordinatorId, String, QuestId)>,
    /// Quest id → (project, epic id).
    pub quests: HashMap<QuestId, (ProjectId, String)>,
    /// Project → its open budget item's paused workers.
    pub budget_paused: HashMap<ProjectId, Vec<String>>,
    /// Conflict item → the task to rebase when it's resolved.
    pub conflicts: HashMap<NeedId, String>,
    /// The onboarded agents, by account id.
    pub accounts: HashMap<AccountId, AccountRef>,
    /// Tasks held until the user confirms input picks that go past a rule, by item.
    pub confirming: HashMap<NeedId, Confirming>,
    /// Machines an agent asked to add to the environments, until the user says, by item.
    pub adding: HashMap<NeedId, orchestrator_ui::orchestrator_core::agent::EnvironmentDraft>,
    /// The Captain's changes (removing a Mate, settings that widen) until the user says,
    /// by item.
    pub crew: HashMap<NeedId, crew::CrewChange>,
    /// What the user picked in the input for their latest message to the Captain, by
    /// project: `start_task` uses it unless the Captain says otherwise.
    pub captain_picks: HashMap<ProjectId, TaskPicks>,
    /// Tasks handed to a Mate, by quest: which Mate, what was picked (its Bots run with
    /// it unless the Mate says otherwise), and when.
    pub mate_tasks: HashMap<QuestId, MateTask>,
}

/// A task handed to a Mate (see [`Index::mate_tasks`]).
#[derive(Clone, Debug, Default)]
pub(crate) struct MateTask {
    pub mate: CoordinatorId,
    pub picks: TaskPicks,
    pub at: UnixSecs,
}

/// A task about to start under a coordinator: what it says, where it's recorded, the
/// input's picks, and the machine it runs on.
#[derive(Clone, Debug)]
pub(crate) struct Held {
    pub prompt: String,
    pub epic: String,
    pub quest: QuestId,
    pub picks: orchestrator_ui::orchestrator_core::runtime::TaskPicks,
    /// Another computer it runs on, over SSH; this one when `None`.
    pub remote: Option<remote::RemoteRun>,
}

/// A task whose input picks go past `coordinator`'s rules, held until the user confirms.
#[derive(Clone, Debug)]
pub(crate) struct Confirming {
    pub coordinator: CoordinatorId,
    pub held: Held,
}

/// A quest's id: epics are per project, and every project has the default one.
pub(crate) fn quest_id(project: &str, epic: &str) -> QuestId {
    format!("{project}:{epic}")
}

fn domain_key(domain: &Domain) -> String {
    match domain {
        Domain::Sso => "sso".into(),
        Domain::Verify => "verify".into(),
        Domain::DesktopApp => "desktop-app".into(),
        Domain::CloudAgent => "cloud-agent".into(),
        Domain::Custom(s) => s.clone(),
    }
}

fn norm(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .chars()
        .map(|c| if c == '_' || c == ' ' { '-' } else { c })
        .collect()
}

fn short(task: &str) -> String {
    task.chars().take(8).collect()
}

/// Who runs a worker (see [`CoreRuntime::plan_worker`]).
struct WorkerPlan {
    domain: String,
    root: PathBuf,
    options: chat_ui::chat_core::AgentOptions,
    /// Another computer it runs on, over SSH; this one when `None`.
    remote: Option<remote::RemoteRun>,
    /// The approval mode the user picked, over the coordinator's; its own when `None`.
    approval: Option<bellona_core::ApprovalMode>,
}

/// The project's state store, only when it already has one (reading never creates it).
/// A note on a quest (where its task went, a worker that couldn't start), saved on its
/// epic so it's still there after a restart.
const QUEST_NOTE: &str = "QuestNote";
/// The task went to a coordinator, whose worker starts.
const ROUTED: &str = "EpicRouted";
/// The note on a quest whose worker didn't start.
const COULDNT_START: &str = "Couldn't start a worker";

/// An epic the user closed without merging.
const CLOSED: &str = "closed";

// ------------------------------------------------------------------------ runtime

/// [`Runtime`] over one [`CoreEngine`] per project. Results that come later (bus events,
/// the merge gate) go out on `events`, which the host folds into the store.
pub(crate) struct CoreRuntime {
    snapshot: Arc<RwLock<Snapshot>>,
    index: Arc<Mutex<Index>>,
    engines: Mutex<HashMap<ProjectId, Arc<CoreEngine>>>,
    events: UnboundedSender<Vec<Event>>,
    tokio: Option<&'static tokio::runtime::Runtime>,
    /// What workers' MCP servers offer besides Bellona's reporting tools.
    worker_tools: Mutex<WorkerTools>,
    /// Each project's workers' MCP socket, served from the first worker on.
    worker_sockets: Mutex<HashMap<ProjectId, bellona_core::McpSocketHandle>>,
    /// The environments in Bellona's settings, where workers can run.
    places: Mutex<Vec<remote::Place>>,
    /// Workers that ran on another computer, so a message to one runs it there again.
    remote_tasks: Arc<Mutex<HashMap<String, remote::RemoteRun>>>,
    /// Workers that ran with the input's picks (agent, model, mode), so a message to one
    /// runs it the same way again.
    picked_tasks: Arc<Mutex<HashMap<String, PickedRun>>>,
    /// Where an environment the user agreed to add goes: the host saves it to Bellona's
    /// settings.
    environment_sink: Mutex<Option<UnboundedSender<bellona_core::settings::EnvironmentEntry>>>,
    /// The runtime itself, once it's shared, so background work (a Mate's turn, a Bot's
    /// question) can come back to it.
    me: Mutex<std::sync::Weak<CoreRuntime>>,
    /// Bots' reports each Mate hasn't heard yet.
    digests: Arc<Mutex<mates::Digests>>,
    /// Mates' posts about shared tasks each Captain hasn't rolled up yet.
    rollups: Arc<Mutex<rollups::RollUps>>,
    /// Warm persistent chat sessions (LRU pool + `.bellona/sessions.json`) for Captains
    /// and active/recent Mates.
    sessions: Arc<sessions::SessionPool>,
}

/// How a worker ran when the user picked its agent, model or mode.
#[derive(Clone)]
struct PickedRun {
    options: chat_ui::chat_core::AgentOptions,
    approval: Option<bellona_core::ApprovalMode>,
}

/// What the host lends workers' MCP servers.
#[derive(Clone, Default)]
pub(crate) struct WorkerTools {
    /// The browser, when it's attached.
    pub browser: Option<browser_core::agent::Dispatch>,
    /// How to use it (the built-in browser skill), unless the user turned that off.
    pub browser_guide: Option<String>,
    /// The Command Center's tools, for setup coordinators' workers only.
    pub orchestrator: Option<orchestrator_ui::orchestrator_core::agent::Dispatch>,
}

fn now() -> UnixSecs {
    orchestrator_ui::Clock::System.now()
}

impl CoreRuntime {
    pub fn new(
        snapshot: Arc<RwLock<Snapshot>>,
        index: Index,
        events: UnboundedSender<Vec<Event>>,
        tokio: Option<&'static tokio::runtime::Runtime>,
    ) -> Self {
        Self {
            snapshot,
            index: Arc::new(Mutex::new(index)),
            engines: Mutex::new(HashMap::new()),
            events,
            tokio,
            worker_tools: Mutex::new(WorkerTools::default()),
            worker_sockets: Mutex::new(HashMap::new()),
            places: Mutex::new(Vec::new()),
            remote_tasks: Arc::new(Mutex::new(HashMap::new())),
            picked_tasks: Arc::new(Mutex::new(HashMap::new())),
            environment_sink: Mutex::new(None),
            me: Mutex::new(std::sync::Weak::new()),
            digests: Arc::new(Mutex::new(mates::Digests::default())),
            rollups: Arc::new(Mutex::new(rollups::RollUps::default())),
            sessions: Arc::new(sessions::SessionPool::default()),
        }
    }

    /// Lets background work reach this runtime once it's shared.
    pub fn keep_handle(self: &Arc<Self>) {
        *self.me.lock().unwrap_or_else(PoisonError::into_inner) = Arc::downgrade(self);
        self.start_digests();
        self.start_rollups();
        self.start_resume();
    }

    /// This runtime, when it's shared and still alive.
    fn handle(&self) -> Option<Arc<CoreRuntime>> {
        self.me
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .upgrade()
    }

    /// The environments set up in Bellona's settings: where a task can ask its worker to
    /// run, and what the orchestrator tells the user about.
    pub fn set_environments(&self, settings: &bellona_core::settings::BellonaSettings) {
        let places = remote::places(settings);
        self.snapshot
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .environments = places.iter().map(|p| p.env.clone()).collect();
        *self.places.lock().unwrap_or_else(PoisonError::into_inner) = places;
    }

    fn index(&self) -> std::sync::MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replaces the index after the host reloaded the snapshot. What only the running
    /// app knows stays: items waiting on the user (held tasks, machines to add, the
    /// Captain's changes, paused budgets), the Captain's picks and the tasks handed to
    /// Mates. A reload reads none of them from disk, so it used to drop them every ten
    /// seconds while the Command Center showed.
    pub fn set_index(&self, index: Index) {
        let mut ix = self.index();
        let old = std::mem::replace(&mut *ix, index);
        // Ids learned from events since the last load stay mapped.
        for (k, v) in old.conflicts {
            ix.conflicts.entry(k).or_insert(v);
        }
        for (k, v) in old.budget_paused {
            ix.budget_paused.entry(k).or_insert(v);
        }
        ix.confirming.extend(old.confirming);
        ix.adding.extend(old.adding);
        ix.crew.extend(old.crew);
        ix.captain_picks.extend(old.captain_picks);
        ix.mate_tasks.extend(old.mate_tasks);
    }

    /// `project`'s engine, opened (and its bus followed) the first time.
    pub fn engine(&self, project: &str) -> anyhow::Result<Arc<CoreEngine>> {
        let mut engines = self.engines.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(engine) = engines.get(project) {
            return Ok(engine.clone());
        }
        let root = self
            .index()
            .projects
            .get(project)
            .map(|p| p.root.clone())
            .ok_or_else(|| anyhow!("That project isn't onboarded."))?;
        let engine = Arc::new(
            CoreEngine::open_workspace(&root)
                .with_context(|| format!("Couldn't open {}", root.display()))?,
        );
        self.follow(project, &engine);
        engine.set_granted_modes(self.granted_modes(project));
        if self.tokio.is_some() {
            engine.prewarm_worktree_bg();
        }
        engines.insert(project.into(), engine.clone());
        Ok(engine)
    }

    /// The engine for the project at `root`, for the unified MCP server.
    pub fn engine_at(&self, root: &Path) -> anyhow::Result<Arc<CoreEngine>> {
        let project = self
            .index()
            .projects
            .values()
            .find(|p| p.root == root)
            .map(|p| p.id.clone());
        match project {
            Some(id) => self.engine(&id),
            None => Ok(Arc::new(CoreEngine::open_workspace(root)?)),
        }
    }

    /// Applies events to the shared snapshot now (the host redraws after each action).
    fn send(&self, events: impl IntoIterator<Item = Event>) {
        let mut s = self
            .snapshot
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        for e in events {
            s.apply(e);
        }
    }

    fn need(&self, id: &str) -> anyhow::Result<Need> {
        self.snapshot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .needs
            .iter()
            .find(|n| n.id == id)
            .cloned()
            .ok_or_else(|| anyhow!("That item is gone."))
    }

    fn paused(&self, project: &str) -> bool {
        let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        s.workspace.paused.is_some() || s.project(project).is_some_and(|p| p.paused)
    }

    /// Records a usage-window reading for `account` (see [`usage_events`]). A `limit`
    /// item already waiting (or snoozed, or handed to the orchestrator, or answered in
    /// this window) stays as it is.
    pub fn record_usage(&self, account: &str, reading: &Value) {
        let events = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            let Some(found) = s.account(account) else {
                return;
            };
            // Answered ("wait for the reset"): quiet until the window it was about resets.
            let at = now();
            let pending = s.needs.iter().any(|n| {
                n.id == format!("limit:{account}")
                    && (n.state != NeedState::Answered || found.resets_at > at)
            });
            usage_events(found, reading, now())
                .into_iter()
                .filter(|e| !(pending && matches!(e, Event::NeedRaised(_))))
                .collect::<Vec<_>>()
        };
        if !events.is_empty() {
            let _ = self.events.send(events);
        }
    }

    /// Carries out an answer in `bellona-core`.
    fn act(&self, need: &Need, answer: &NeedAnswer, remember: bool) -> anyhow::Result<()> {
        let choice = answer.option;
        let text = answer
            .text
            .clone()
            .or_else(|| choice.and_then(|i| need.options.get(i).cloned()))
            .unwrap_or_default();
        let (kind, rest) = need.id.split_once(':').unwrap_or((&need.id, ""));
        let project = need.asker.project.as_str();
        match kind {
            "gate" => {
                self.engine(project)?
                    .reply_decision_gate(rest, &text, "user")?
                    .ok_or_else(|| anyhow!("That question was already answered."))?;
                self.tell_mate_answered(need, &text);
            }
            "approval" => {
                let (approval, task) = rest
                    .split_once(':')
                    .ok_or_else(|| anyhow!("That approval has no worker."))?;
                let decision = match choice {
                    Some(0) if remember => ApprovalDecision::AllowForSession,
                    Some(0) => ApprovalDecision::AllowOnce,
                    Some(1) => ApprovalDecision::AllowForSession,
                    _ => ApprovalDecision::Deny,
                };
                self.engine(project)?
                    .resolve_tool_approval(approval, task, decision)?;
            }
            "denial" => {
                let (denial, worker) = rest.split_once(':').unwrap_or((rest, ""));
                let engine = self.engine(project)?;
                if choice == Some(0) {
                    let path = need
                        .asker
                        .detail
                        .as_deref()
                        .and_then(|d| d.split_once(": ").map(|(_, p)| p))
                        .unwrap_or_default();
                    grant_temporary_lease(
                        &engine.store,
                        &engine.active_epic_id,
                        denial,
                        worker,
                        path,
                    )?;
                } else {
                    engine.store.resolve_sandbox_denial(denial)?;
                }
            }
            "conflict" if choice == Some(0) => {
                let task = self
                    .index()
                    .conflicts
                    .get(&need.id)
                    .cloned()
                    .ok_or_else(|| anyhow!("No worker to rebase for this conflict."))?;
                self.engine(project)?.resolve_conflict(&task)?;
            }
            "budget" if choice == Some(0) => {
                let engine = self.engine(project)?;
                let mut policy = engine.store.get_budget_policy("project")?;
                let limit = policy.limit_usd.unwrap_or(0.0);
                policy.limit_usd = Some((limit * 1.5).ceil());
                engine.store.set_budget_policy(&policy)?;
                let paused = self
                    .index()
                    .budget_paused
                    .remove(project)
                    .unwrap_or_default();
                for task in paused {
                    engine.store.update_worker_status(&task, "running", false)?;
                }
            }
            "confirm" => self.confirm_answered(need, choice)?,
            "environment" => self.environment_answered(need, choice)?,
            "failed" => {
                self.failure_answered(need, &text)?;
                self.tell_mate_answered(need, &text);
            }
            captain::KIND => self.captain_answered(need, &text)?,
            crew::KIND => self.crew_answered(need, choice)?,
            // A level-up accepted: the answer becomes an Autonomy rule.
            "level" => {
                let rule = {
                    let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
                    orchestrator_ui::orchestrator_core::levels::rule_for(&s, need, answer)
                };
                if let Some(rule) = rule {
                    self.put_rule(rule)?;
                }
            }
            // "Pause new work" until the window resets.
            "limit" if choice == Some(1) => {
                self.send([Event::WorkspacePaused(Some(PauseMode::Dispatch))]);
            }
            // Leaving a conflict or budget pause as is, waiting on a PR or a usage
            // window, and access requests need nothing from the engine.
            _ => {}
        }
        Ok(())
    }

    /// Runs the merge gate for `task` (its Mate's `merge_bot`) in the background; its
    /// result arrives as events.
    pub(super) fn merge(&self, project: &str, task: &str) -> anyhow::Result<()> {
        let tokio = self
            .tokio
            .ok_or_else(|| anyhow!("The background runtime isn't running."))?;
        let engine = self.engine(project)?;
        let record = engine
            .store
            .list_workers()?
            .into_iter()
            .find(|w| w.task_id == task)
            .ok_or_else(|| anyhow!("That worker is gone."))?;
        let task_id = uuid::Uuid::parse_str(task).context("That worker has no task id.")?;
        let domain = self
            .index()
            .coordinators
            .values()
            .find(|(p, id, _)| p == project && *id == record.coordinator_id)
            .map(|(_, _, name)| name.clone())
            .unwrap_or(record.coordinator_id.clone());
        let index = self.index.clone();
        let tx = self.events.clone();
        let task = task.to_string();
        tokio.spawn(async move {
            let branch = engine.active_epic_branch.clone();
            let result = engine
                .gate_and_merge_worker(
                    &domain,
                    task_id,
                    Path::new(&record.worktree_path),
                    &branch,
                    false,
                )
                .await;
            let events = match result {
                Ok(outcome) => index
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .merge_gate(&task, &outcome, now()),
                Err(err) => {
                    tracing::warn!(%task, %err, "The merge gate failed");
                    Vec::new()
                }
            };
            let _ = tx.send(events);
        });
        Ok(())
    }
}

mod answers;
mod asking;
mod captain;
mod crew;
mod index;
mod launching;
mod loading;
mod machines;
mod mates;
mod needs;
mod resume;
mod rollups;
mod routing;
mod runtime_impl;
#[cfg(test)]
mod tests;

// The split modules share their helpers through this module.
use index::*;
use launching::*;
use loading::*;
use needs::*;
use routing::*;
// Used by the app's Command Center glue.
pub(super) use loading::{carry_over, load};
