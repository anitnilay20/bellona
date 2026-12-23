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
    HierarchyEvent, MergeGateOutcome, ProjectConfig, RootOrchestratorConfig, StateStore,
    WorkerRecord, WorkerStatus as CoreStatus, discover_workspace_domains, grant_temporary_lease,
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
    /// Linked workspaces that aren't onboarded: (name, root).
    pub unonboarded: Vec<(String, PathBuf)>,
    /// The onboarded agents, by account id.
    pub accounts: HashMap<AccountId, AccountRef>,
    /// Tasks held until the user says which coordinator takes them, by their item.
    pub routing: HashMap<NeedId, coordinators::Pending>,
    /// Tasks the orchestrator routed on its own, until the user checks its pick.
    pub verifying: HashMap<NeedId, coordinators::Verify>,
    /// Held tasks it couldn't send on its own (a guard said no): not tried again.
    pub auto_failed: Vec<NeedId>,
    /// Tasks held until the user confirms input picks that go past a rule, by item.
    pub confirming: HashMap<NeedId, Confirming>,
    /// Machines an agent asked to add to the environments, until the user says, by item.
    pub adding: HashMap<NeedId, orchestrator_ui::orchestrator_core::agent::EnvironmentDraft>,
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

impl Index {
    /// The coordinator for a domain named by id, name or `Domain` key, preferring
    /// `project`'s.
    pub fn coordinator(&self, project: Option<&str>, domain: &str) -> Option<CoordinatorId> {
        let key = norm(domain);
        let matches = |(_, (_, id, name)): &(&CoordinatorId, &(ProjectId, String, String))| {
            norm(id) == key || norm(name) == key
        };
        let mut found: Vec<_> = self.coordinators.iter().filter(matches).collect();
        found.sort_by_key(|(id, _)| (*id).clone());
        found
            .iter()
            .find(|(_, (p, _, _))| Some(p.as_str()) == project)
            .or(found.first())
            .map(|(id, _)| (*id).clone())
    }

    fn project_of(&self, coordinator: &str) -> Option<ProjectId> {
        self.coordinators
            .get(coordinator)
            .map(|(p, _, _)| p.clone())
    }

    /// Converts one `bellona-core` hierarchy event from `project`'s engine.
    pub fn convert(&mut self, project: &str, event: &HierarchyEvent, now: UnixSecs) -> Vec<Event> {
        match event {
            HierarchyEvent::EpicAssigned {
                epic_id, summary, ..
            } => {
                let id = quest_id(project, &epic_id.to_string());
                self.quests
                    .insert(id.clone(), (project.into(), epic_id.to_string()));
                vec![Event::QuestUpdated(Box::new(new_quest(
                    &id, project, summary, now,
                )))]
            }
            HierarchyEvent::WorkerSpawned {
                task_id,
                domain,
                worktree_path,
                model,
            } => {
                let Some(coordinator) = self.coordinator(Some(project), &domain_key(domain)) else {
                    return Vec::new();
                };
                let task = task_id.to_string();
                let slug = short(&task);
                let quest = quest_id(project, DEFAULT_EPIC);
                self.workers
                    .insert(task, (coordinator.clone(), slug.clone(), quest.clone()));
                let agent = self
                    .projects
                    .get(project)
                    .and_then(|p| p.account.as_ref())
                    .map_or_else(|| "claude".into(), |(_, a)| a.clone());
                vec![Event::WorkerUpdated {
                    coordinator,
                    worker: Worker {
                        slug,
                        agent,
                        model: (!model.is_empty()).then(|| model.clone()),
                        status: WorkerStatus::Running,
                        ctx_pct: 0,
                        worktree: Some(worktree_path.clone()),
                        disk_bytes: 0,
                        quest: Some(quest),
                        last_activity_at: Some(now),
                        spend_usd: 0.0,
                        progress: None,
                        checks: None,
                    },
                }]
            }
            HierarchyEvent::WorkerReported {
                task_id,
                summary,
                passed,
            } => {
                let task = task_id.to_string();
                let Some((coordinator, slug, quest)) = self.workers.get(&task).cloned() else {
                    return Vec::new();
                };
                let checks = passed.map(|passed| Checks {
                    passed,
                    summary: summary.clone(),
                });
                let mut events = vec![Event::WorkerReported {
                    coordinator,
                    worker: slug.clone(),
                    progress: passed.is_none().then(|| summary.clone()),
                    checks: checks.clone(),
                    at: now,
                }];
                // Checks also go in the quest's feed; progress lines would drown it.
                if let Some(checks) = checks {
                    events.push(Event::QuestEventAdded {
                        quest,
                        event: QuestEvent {
                            id: format!("checks-{task}-{now}"),
                            at: now,
                            kind: EventKind::Ci,
                            verb: if checks.passed {
                                "Checks passed"
                            } else {
                                "Checks failed"
                            }
                            .into(),
                            text: format!("{slug}: {}", checks.summary),
                            by: Actor::new(ActorKind::Worker, slug),
                        },
                    });
                }
                events
            }
            HierarchyEvent::WorkerStatusChanged { task_id, status } => {
                let Some((coordinator, slug, _)) = self.workers.get(&task_id.to_string()) else {
                    return Vec::new();
                };
                vec![Event::WorkerStatusChanged {
                    coordinator: coordinator.clone(),
                    worker: slug.clone(),
                    status: map_status(status),
                }]
            }
            HierarchyEvent::DependencyRequest {
                from_task,
                from_domain,
                target_domain,
                reason,
            } => {
                let from = self.coordinator(Some(project), &domain_key(from_domain));
                let target = domain_key(target_domain);
                let quest = self
                    .workers
                    .get(&from_task.to_string())
                    .map(|(_, _, q)| q.clone())
                    .unwrap_or_else(|| quest_id(project, DEFAULT_EPIC));
                match (from, self.coordinator(None, &target)) {
                    // Known on both ends: a contract between coordinators.
                    (Some(from), Some(to)) => vec![Event::QuestEventAdded {
                        quest,
                        event: QuestEvent {
                            id: format!("dep-{from_task}"),
                            at: now,
                            kind: EventKind::Contract,
                            verb: "Asked".into(),
                            text: format!("{from} ↔ {to}: {reason}"),
                            by: Actor::new(ActorKind::Coordinator, from),
                        },
                    }],
                    // The target isn't onboarded here: only the user can bring it in.
                    (Some(from), None) => {
                        vec![Event::NeedRaised(Box::new(access_need(
                            project, &from, &quest, &target, reason, now,
                        )))]
                    }
                    _ => Vec::new(),
                }
            }
            HierarchyEvent::StateConflictRaised {
                conflict_id,
                domains,
                overlapping_files,
            } => {
                let a = self.coordinator(Some(project), &domain_key(&domains.0));
                let b = self.coordinator(Some(project), &domain_key(&domains.1));
                let (Some(a), Some(b)) = (a, b) else {
                    return Vec::new();
                };
                let id = format!("conflict:{conflict_id}");
                // The later side rebases: the first of its workers in conflict.
                if let Some(task) = self
                    .workers
                    .iter()
                    .find(|(_, (c, _, _))| *c == b)
                    .map(|(t, _)| t.clone())
                {
                    self.conflicts.insert(id.clone(), task);
                }
                vec![Event::NeedRaised(Box::new(conflict_need(
                    id,
                    project,
                    &a,
                    &b,
                    overlapping_files,
                    quest_id(project, DEFAULT_EPIC),
                    now,
                )))]
            }
            HierarchyEvent::SandboxDenied {
                denial_id,
                worker_id,
                domain,
                blocked_path,
                reason,
                kind,
            } => {
                let Some(coordinator) = self.coordinator(Some(project), domain) else {
                    return Vec::new();
                };
                let quest = self.quest_of(worker_id, project);
                vec![Event::NeedRaised(Box::new(sandbox_need(
                    project,
                    &coordinator,
                    &quest,
                    denial_id,
                    worker_id,
                    blocked_path,
                    reason,
                    kind,
                    now,
                )))]
            }
            HierarchyEvent::DecisionGateRaised {
                gate_id,
                task_id,
                domain,
                question,
                options,
            } => {
                let Some(coordinator) = self.coordinator(Some(project), domain) else {
                    return Vec::new();
                };
                let task = task_id.to_string();
                let quest = self.quest_of(&task, project);
                let worker = self.workers.get(&task).map(|(_, s, _)| s.clone());
                vec![Event::NeedRaised(Box::new(question_need(
                    project,
                    &coordinator,
                    &quest,
                    gate_id,
                    worker,
                    question,
                    options,
                    now,
                )))]
            }
        }
    }

    fn quest_of(&self, task: &str, project: &str) -> QuestId {
        self.workers
            .get(task)
            .map(|(_, _, q)| q.clone())
            .unwrap_or_else(|| quest_id(project, DEFAULT_EPIC))
    }

    /// A budget check: spend for the day, and a `budget` item when workers were paused.
    pub fn budget(
        &mut self,
        project: &str,
        outcome: &BudgetCheckOutcome,
        now: UnixSecs,
    ) -> Vec<Event> {
        match outcome {
            BudgetCheckOutcome::Exceeded {
                spent_usd,
                limit_usd,
                paused_workers,
            } if !paused_workers.is_empty() => {
                self.budget_paused
                    .insert(project.into(), paused_workers.clone());
                let coordinator = paused_workers
                    .iter()
                    .find_map(|t| self.workers.get(t).map(|(c, _, _)| c.clone()))
                    .unwrap_or_default();
                let blocked = paused_workers
                    .iter()
                    .filter_map(|t| self.workers.get(t).map(|(_, s, _)| s.clone()))
                    .collect();
                vec![Event::NeedRaised(Box::new(budget_need(
                    project,
                    &coordinator,
                    *spent_usd,
                    *limit_usd,
                    blocked,
                    now,
                )))]
            }
            _ => Vec::new(),
        }
    }

    /// The merge gate's result for `task`: merged, a conflict, or a `pr` item when a rule
    /// asks before merging (`ask`) and the gate found nothing in the way.
    pub fn merge_gate(
        &mut self,
        task: &str,
        outcome: &MergeGateOutcome,
        ask: bool,
        now: UnixSecs,
    ) -> Vec<Event> {
        let Some((coordinator, slug, quest)) = self.workers.get(task).cloned() else {
            return Vec::new();
        };
        let project = self.project_of(&coordinator).unwrap_or_default();
        let mut events = Vec::new();
        if !outcome.review_findings.is_empty() {
            events.push(Event::QuestEventAdded {
                quest: quest.clone(),
                event: QuestEvent {
                    id: format!("review-{task}"),
                    at: now,
                    kind: EventKind::Review,
                    verb: "Reviewed".into(),
                    text: format!(
                        "{} finding{} on {slug}",
                        outcome.review_findings.len(),
                        if outcome.review_findings.len() == 1 {
                            ""
                        } else {
                            "s"
                        }
                    ),
                    by: Actor::new(ActorKind::Reviewer, "coderabbit"),
                },
            });
        }
        if outcome.merged {
            events.push(Event::WorkerStatusChanged {
                coordinator: coordinator.clone(),
                worker: slug.clone(),
                status: WorkerStatus::Completed,
            });
            events.push(Event::QuestEventAdded {
                quest,
                event: QuestEvent {
                    id: format!("merged-{task}"),
                    at: now,
                    kind: EventKind::Merged,
                    verb: "Merged".into(),
                    text: format!("{slug} into the epic branch"),
                    by: Actor::new(ActorKind::Coordinator, coordinator),
                },
            });
        } else if !outcome.conflicting_files.is_empty() {
            let id = format!("conflict:{task}");
            self.conflicts.insert(id.clone(), task.into());
            events.push(Event::NeedRaised(Box::new(conflict_need(
                id,
                &project,
                &coordinator,
                &coordinator,
                &outcome.conflicting_files,
                quest,
                now,
            ))));
        } else if ask {
            events.push(Event::NeedRaised(Box::new(pr_need(
                &project,
                &coordinator,
                &quest,
                task,
                &slug,
                outcome.review_findings.len(),
                now,
            ))));
        }
        events
    }
}

/// Whether `project`'s rules ask before merging: yes, unless a merge rule merges on its own.
pub(crate) fn asks_before_merge(rules: &[Rule], project: &str) -> bool {
    !rules.iter().any(|r| {
        r.enabled
            && r.project == project
            && r.section == RuleSection::Merge
            && r.then.to_lowercase().starts_with("merge")
    })
}

/// A usage-window reading from an agent, such as Claude Code's `rate_limit_info`:
/// `{"status": "allowed_warning", "utilization": 0.72, "resetsAt": 1734567890}`.
/// Returns the account's usage and, at [`LIMIT_PCT`] or when rejected, a `limit` item.
pub(crate) fn usage_events(account: &AgentAccount, reading: &Value, now: UnixSecs) -> Vec<Event> {
    let number = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| reading.get(*k).and_then(Value::as_f64))
    };
    let rejected = reading
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|s| s == "rejected");
    let Some(used) =
        number(&["utilization", "used_percent", "usedPercent"]).or(rejected.then_some(1.0))
    else {
        return Vec::new();
    };
    let pct = if used <= 1.0 { used * 100.0 } else { used };
    let pct = if rejected {
        100
    } else {
        pct.round().clamp(0.0, 100.0) as u8
    };
    let resets_at = number(&["resetsAt", "resets_at"]).map_or(
        now + i64::from(WINDOW_HOURS) * 3600,
        // Milliseconds when it's that large.
        |t| {
            if t > 1e11 {
                (t / 1000.0) as i64
            } else {
                t as i64
            }
        },
    );
    let mut events = vec![Event::AccountUsage {
        account: account.id.clone(),
        window_pct: pct,
        resets_at,
    }];
    if pct >= LIMIT_PCT {
        events.push(Event::NeedRaised(Box::new(limit_need(
            account, pct, resets_at, now,
        ))));
    }
    events
}

// ------------------------------------------------------------------------ needs

#[allow(clippy::too_many_arguments)]
fn base_need(
    id: String,
    kind: NeedKind,
    project: &str,
    coordinator: &str,
    quest: &str,
    question: String,
    options: Vec<String>,
    now: UnixSecs,
) -> Need {
    Need {
        id,
        kind,
        asker: Asker {
            project: project.into(),
            coordinator: coordinator.into(),
            ..Default::default()
        },
        question,
        why: Why::default(),
        options,
        recommended: 0,
        blocked: Vec::new(),
        created_at: now,
        coordinator: coordinator.into(),
        quest: quest.into(),
        escalated_via: Some(Actor::orchestrator()),
        state: NeedState::Open,
        snoozed_until: None,
        answer: None,
        reminded_at: None,
        auto_answer_at: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn question_need(
    project: &str,
    coordinator: &str,
    quest: &str,
    gate_id: &str,
    worker: Option<String>,
    question: &str,
    options: &[String],
    now: UnixSecs,
) -> Need {
    let mut need = base_need(
        format!("gate:{gate_id}"),
        NeedKind::Question,
        project,
        coordinator,
        quest,
        question.into(),
        options.to_vec(),
        now,
    );
    need.blocked = worker.iter().cloned().collect();
    need.asker.worker = worker;
    need
}

#[allow(clippy::too_many_arguments)]
fn approval_need(
    project: &str,
    coordinator: &str,
    quest: &str,
    approval_id: &str,
    task: &str,
    worker: Option<String>,
    tool: &str,
    target: &str,
    now: UnixSecs,
) -> Need {
    let mut need = base_need(
        format!("approval:{approval_id}:{task}"),
        NeedKind::Approval,
        project,
        coordinator,
        quest,
        format!("Allow {tool}: {target}?"),
        vec![
            "Allow once".into(),
            "Allow for this session".into(),
            "Deny".into(),
        ],
        now,
    );
    need.why.text =
        Some("The project's approval mode asks before writes and shell commands.".into());
    need.blocked = worker.iter().cloned().collect();
    need.asker.worker = worker;
    need
}

#[allow(clippy::too_many_arguments)]
fn sandbox_need(
    project: &str,
    coordinator: &str,
    quest: &str,
    denial_id: &str,
    worker: &str,
    path: &str,
    reason: &str,
    kind: &str,
    now: UnixSecs,
) -> Need {
    let mut need = base_need(
        format!("denial:{denial_id}:{worker}"),
        NeedKind::Sandbox,
        project,
        coordinator,
        quest,
        format!("Let {} reach {path}?", short(worker)),
        vec!["Grant a temporary lease".into(), "Keep it blocked".into()],
        now,
    );
    need.asker.detail = Some(format!("{kind}: {path}"));
    need.why.text = (!reason.is_empty()).then(|| reason.into());
    need
}

fn conflict_need(
    id: NeedId,
    project: &str,
    a: &str,
    b: &str,
    files: &[String],
    quest: QuestId,
    now: UnixSecs,
) -> Need {
    let side = if a == b {
        a.to_string()
    } else {
        format!("{a} ↔ {b}")
    };
    let mut need = base_need(
        id,
        NeedKind::Conflict,
        project,
        a,
        &quest,
        format!(
            "{side} changed the same {}",
            if files.len() == 1 { "file" } else { "files" }
        ),
        vec![
            "Rebase onto the epic branch".into(),
            "Leave it for me".into(),
        ],
        now,
    );
    need.asker.coordinator = side;
    need.asker.detail = Some(files.join(", "));
    need
}

fn budget_need(
    project: &str,
    coordinator: &str,
    spent: f64,
    limit: f64,
    blocked: Vec<String>,
    now: UnixSecs,
) -> Need {
    let mut need = base_need(
        format!("budget:{project}"),
        NeedKind::Budget,
        project,
        coordinator,
        "",
        format!("Spent ${spent:.2} of the ${limit:.2} cap. Raise it?"),
        vec![
            format!("Raise the cap to ${:.0}", (limit * 1.5).ceil()),
            "Keep them paused".into(),
        ],
        now,
    );
    need.why.text = Some("The project's budget pauses workers at the cap.".into());
    need.blocked = blocked;
    need
}

fn pr_need(
    project: &str,
    coordinator: &str,
    quest: &str,
    task: &str,
    slug: &str,
    findings: usize,
    now: UnixSecs,
) -> Need {
    let mut need = base_need(
        format!("pr:{task}"),
        NeedKind::Pr,
        project,
        coordinator,
        quest,
        format!("Merge {slug} into the epic branch?"),
        vec!["Merge now".into(), "Wait".into()],
        now,
    );
    need.asker.worker = Some(slug.into());
    need.why.text = Some("A merge rule asks before merging.".into());
    if findings > 0 {
        need.asker.detail = Some(format!("{findings} review findings"));
    }
    need
}

/// The Inbox item for worker `w` that stopped on an error: what went wrong in plain words,
/// asked by its coordinator. Its id counts the failures, so a later one asks again.
/// The program a failed run named as not signed in: "Not logged in: `gh` isn't signed in
/// on sso-dev." → `gh`.
fn signed_out_program(error: &str) -> Option<String> {
    let rest = error.strip_prefix("Not logged in: `")?;
    let (program, rest) = rest.split_once('`')?;
    (rest.starts_with(" isn't signed in on ") && !program.is_empty()).then(|| program.to_string())
}

fn failed_need(
    store: &bellona_core::StateStore,
    project: &str,
    coordinator: &str,
    quest: &str,
    w: &bellona_core::WorkerRecord,
    slug: &str,
    now: UnixSecs,
) -> Need {
    let lines: Vec<_> = store
        .list_worker_timeline(&w.task_id)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.task_id == w.task_id)
        .collect();
    let failures = lines.iter().filter(|r| r.kind == "failed").count();
    let error = lines
        .iter()
        .find(|r| r.kind == "failed")
        .map(|r| r.message.clone())
        .unwrap_or_default();
    // What it said just before: the agent's own words often name the cause.
    let said: Vec<&str> = lines
        .iter()
        .take_while(|r| r.kind != "started")
        .filter(|r| r.kind == "output")
        .map(|r| r.message.as_str())
        .collect();
    let machine = lines
        .iter()
        .take_while(|r| r.kind != "started")
        .find_map(|r| {
            let checking = r
                .message
                .strip_prefix("Checking that ")
                .and_then(|rest| rest.split_once(" is signed in on "))
                .map(|(_, m)| m);
            r.message
                .strip_prefix("Running on ")
                .or(checking)
                .and_then(|m| m.strip_suffix(" over SSH."))
                .map(String::from)
        });
    let agent = Path::new(&w.backend)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "the agent".into());
    let both = format!("{error}\n{}", said.join("\n"));
    // What isn't signed in: the agent, or what the check named (the git host's CLI).
    let program = signed_out_program(&error).unwrap_or_else(|| w.backend.clone());
    let (question, options) = match machine.as_deref() {
        // Bellona can run its own sign-in there: one click.
        Some(m)
            if orchestrator_ui::orchestrator_core::talk::means_signed_out(&both)
                && signin::can_sign_in(&program) =>
        {
            orchestrator_ui::orchestrator_core::talk::sign_in_offer(
                slug,
                &signin::binary(&program),
                m,
            )
        }
        _ => orchestrator_ui::orchestrator_core::talk::failure_question(
            slug,
            &both,
            &agent,
            machine.as_deref(),
        ),
    };
    let mut need = base_need(
        format!("failed:{}:{failures}", w.task_id),
        NeedKind::Question,
        project,
        coordinator,
        quest,
        question,
        options,
        now,
    );
    need.escalated_via = Some(Actor::new(ActorKind::Coordinator, coordinator));
    need.why.text = Some(format!(
        "Its worker stopped before finishing{}. Pick what to do, or reply in your own words and it tries again with that.",
        machine
            .as_deref()
            .map(|m| format!(" on {m}"))
            .unwrap_or_default()
    ));
    need.asker.worker = Some(slug.into());
    need.blocked = vec![slug.into()];
    need
}

/// The Inbox item for a sign-in of `agent` on `machine` that the user started: where it
/// is (the code to enter, or a box for the code the page gives back) and what they can do.
/// It takes the place (and id) of the question it answers.
fn signin_need(
    machine: &str,
    agent: &str,
    ask: &signin::Ask,
    progress: &signin::Progress,
    now: UnixSecs,
) -> Need {
    let (question, options) = orchestrator_ui::orchestrator_core::talk::sign_in_status(
        agent,
        machine,
        progress.url.is_some(),
        progress.code.as_deref(),
        progress.paste,
        progress.pasted,
        progress
            .done
            .as_ref()
            .map(|d| d.as_ref().map(|_| ()).map_err(String::as_str)),
    );
    let mut need = base_need(
        ask.need.clone(),
        NeedKind::Question,
        &ask.project,
        &ask.coordinator,
        &ask.quest,
        question,
        options,
        now,
    );
    if ask.since > 0 {
        need.created_at = ask.since;
    }
    need.escalated_via = Some(Actor::new(ActorKind::Coordinator, ask.coordinator.as_str()));
    need.why.text = Some(format!(
        "{} needs `{agent}` signed in on {machine}. Bellona runs `{agent}`'s own sign-in there; \
         you approve it in your browser, and the sign-in stays on {machine}.",
        ask.worker
    ));
    if !ask.worker.is_empty() {
        need.asker.worker = Some(ask.worker.clone());
        need.blocked = vec![ask.worker.clone()];
    }
    need
}

fn limit_need(account: &AgentAccount, pct: u8, resets_at: UnixSecs, now: UnixSecs) -> Need {
    let mut need = base_need(
        format!("limit:{}", account.id),
        NeedKind::Limit,
        "",
        "",
        "",
        format!(
            "{} is at {pct}% of its {} h window",
            account.label, account.window_hours
        ),
        vec!["Wait for the reset".into(), "Pause new work".into()],
        now,
    );
    need.asker.agent = Some(account.agent.clone());
    need.asker.coordinator = account.label.clone();
    need.why.text = Some(format!(
        "New work stalls when the window runs out; it was at {pct}% when the agent last reported."
    ));
    need.asker.detail = Some(format!(
        "resets in {} min",
        ((resets_at - now).max(0) + 59) / 60
    ));
    need
}

fn access_need(
    project: &str,
    coordinator: &str,
    quest: &str,
    target: &str,
    reason: &str,
    now: UnixSecs,
) -> Need {
    let mut need = base_need(
        format!("access:{quest}:{}", norm(target)),
        NeedKind::Access,
        project,
        coordinator,
        quest,
        format!("This quest needs {target}, which isn't onboarded here"),
        vec![format!("Onboard {target}"), "Skip this part".into()],
        now,
    );
    need.why.text = (!reason.is_empty()).then(|| reason.into());
    need
}

/// What each finished discovery worker in `pid` found and who each task would go to,
/// by worker: tasks already started as quests are left out.
fn discovered_tasks(
    s: &Snapshot,
    ix: &Index,
    store: &bellona_core::StateStore,
    workers: &[bellona_core::WorkerRecord],
    pid: &str,
) -> HashMap<String, Vec<orchestrator_ui::orchestrator_core::model::ProposedTask>> {
    use orchestrator_ui::orchestrator_core::{
        coordinators::{self, Route},
        model::ProposedTask,
    };
    let norm = |t: &str| first_line(t).trim().to_lowercase();
    let started = |task: &str| {
        let a = norm(task);
        let head: String = a.chars().take(40).collect();
        s.quests.iter().any(|q| {
            q.projects.iter().any(|p| p == pid) && {
                let b = norm(&q.title);
                a == b || (b.chars().count() >= 40 && b.starts_with(&head))
            }
        })
    };
    let mut out = HashMap::new();
    for w in workers.iter().filter(|w| w.status == "completed") {
        let Some((c, slug, _)) = ix.workers.get(&w.task_id) else {
            continue;
        };
        if !coordinators::is_discovery_id(c) {
            continue;
        }
        let report = store
            .worker_history(&w.task_id, 400)
            .unwrap_or_default()
            .into_iter()
            .rev()
            .find(|(_, e)| e.kind == "reply")
            .map(|(_, e)| e.message)
            .unwrap_or_default();
        let tasks = orchestrator_ui::orchestrator_core::talk::discovered_tasks(&report)
            .into_iter()
            .filter(|t| !started(t))
            .map(|text| {
                let coordinator = match coordinators::route(s, pid, &text, &[]) {
                    Route::To(c, _) => Some(c.id.clone()),
                    _ => None,
                };
                ProposedTask { text, coordinator }
            })
            .collect();
        out.insert(slug.clone(), tasks);
    }
    out
}

fn new_quest(id: &str, project: &str, title: &str, now: UnixSecs) -> Quest {
    Quest {
        id: id.into(),
        title: first_line(title),
        source: "Bellona".into(),
        source_kind: SourceKind::Text,
        projects: vec![project.into()],
        coordinators: Vec::new(),
        stage: Stage::Intake,
        side: None,
        paused: false,
        prs: Vec::new(),
        events: vec![QuestEvent {
            id: format!("{id}-dispatch"),
            at: now,
            kind: EventKind::Dispatch,
            verb: "Dispatched".into(),
            text: first_line(title),
            by: Actor::user(),
        }],
        spend_usd: 0.0,
        estimate_usd: None,
    }
}

fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if line.chars().count() > 80 {
        format!("{}…", line.chars().take(79).collect::<String>())
    } else {
        line.to_string()
    }
}

fn map_status(status: &CoreStatus) -> WorkerStatus {
    match status {
        CoreStatus::Queued => WorkerStatus::Queued,
        CoreStatus::Running => WorkerStatus::Running,
        CoreStatus::WaitingApproval => WorkerStatus::WaitingApproval,
        CoreStatus::WaitingDecision => WorkerStatus::WaitingDecision,
        CoreStatus::PausedBudget => WorkerStatus::PausedBudget,
        CoreStatus::ConflictDetected => WorkerStatus::Conflict,
        CoreStatus::Completed => WorkerStatus::Completed,
        CoreStatus::Terminated => WorkerStatus::Terminated,
        CoreStatus::Failed => WorkerStatus::Failed,
    }
}

/// A worker record's status column.
fn record_status(w: &WorkerRecord) -> WorkerStatus {
    if w.is_conflict {
        return WorkerStatus::Conflict;
    }
    match w.status.as_str() {
        "queued" | "pending" => WorkerStatus::Queued,
        "waiting_approval" => WorkerStatus::WaitingApproval,
        "waiting_decision" => WorkerStatus::WaitingDecision,
        "paused_budget" => WorkerStatus::PausedBudget,
        "conflict" => WorkerStatus::Conflict,
        "completed" | "approved" | "rebased" | "merged" | "done" => WorkerStatus::Completed,
        "failed" => WorkerStatus::Failed,
        "terminated" | "cancelled" => WorkerStatus::Terminated,
        _ => WorkerStatus::Running,
    }
}

// ------------------------------------------------------------------------ load

/// A project's domains: its `.bellona` config, else the ones saved at onboarding, else
/// discovered from the folder.
fn domains(project: &ProjectRef) -> Vec<DiscoveredDomain> {
    ProjectConfig::load(&project.root)
        .ok()
        .map(|c| c.domains)
        .filter(|d| !d.is_empty())
        .or_else(|| (!project.saved_domains.is_empty()).then(|| project.saved_domains.clone()))
        .unwrap_or_else(|| discover_workspace_domains(&project.root))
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

/// The agent the project's routing rule for an area names (by tag, area id, or the area
/// in its instruction), if one does.
fn routed_rule(routing: &[bellona_core::RoutingRule], domain: &str, name: &str) -> Option<AgentId> {
    let lower = |s: &str| s.to_lowercase();
    routing
        .iter()
        .find(|r| {
            let tag = lower(&r.tag);
            tag == lower(name)
                || tag == lower(domain)
                || lower(&r.instruction).contains(&lower(domain))
        })
        .map(|r| agent_id(&provider_program(&r.provider)))
}

/// The onboarded agent a worker for an area runs: the one the project's routing rule
/// for it names (by tag, area id, or the area in its instruction), else the project's
/// default agent.
fn pick_agent(
    ix: &Index,
    project: &ProjectRef,
    routing: &[bellona_core::RoutingRule],
    domain: &str,
    name: &str,
) -> anyhow::Result<AccountRef> {
    let routed = routed_rule(routing, domain, name);
    let default = project.account.as_ref().map(|(id, _)| id.clone());
    let mut accounts: Vec<&AccountRef> = ix.accounts.values().collect();
    accounts.sort_by(|a, b| a.label.cmp(&b.label));
    routed
        .and_then(|agent| {
            // The project's own agent when it's that kind, else any onboarded one.
            accounts
                .iter()
                .filter(|a| a.agent == agent)
                .min_by_key(|a| Some(&a.id) != default.as_ref())
                .copied()
        })
        .or_else(|| default.and_then(|id| ix.accounts.get(&id)))
        .cloned()
        .ok_or_else(|| anyhow!("Pick a default agent for this project first."))
}

/// The onboarded agent a coordinator pinned (`codex`), the project's own account first.
fn pinned_agent(
    ix: &Index,
    project: &ProjectRef,
    pinned: &str,
    name: &str,
) -> anyhow::Result<AccountRef> {
    let want = agent_id(&provider_program(pinned));
    let default = project.account.as_ref().map(|(id, _)| id.clone());
    let mut accounts: Vec<&AccountRef> = ix.accounts.values().filter(|a| a.agent == want).collect();
    accounts.sort_by(|a, b| a.label.cmp(&b.label));
    accounts
        .into_iter()
        .min_by_key(|a| Some(&a.id) != default.as_ref())
        .cloned()
        .ok_or_else(|| {
            anyhow!(
                "{name} runs {pinned}, which isn't onboarded. Onboard it, or change {name}'s agent."
            )
        })
}

/// A routing rule's provider as a program name (`anthropic` → `claude`).
fn provider_program(provider: &str) -> String {
    match provider.trim().to_lowercase().as_str() {
        "anthropic" => "claude".into(),
        "openai" => "codex".into(),
        "antigravity" => "agy".into(),
        other => other.into(),
    }
}

fn autonomy(root: &Path) -> Autonomy {
    use bellona_core::ApprovalMode;
    let mode = ProjectConfig::load(root)
        .map(|c| c.approval_policy.effective_mode("coordinator"))
        .unwrap_or_default();
    match mode {
        ApprovalMode::ReadOnlyPlan => Autonomy::ReadOnlyPlan,
        ApprovalMode::AskOnWriteShell => Autonomy::AskOnWrite,
        ApprovalMode::ScopedAutoApprove => Autonomy::ScopedAutoApprove,
        ApprovalMode::FullAccess => Autonomy::FullAccess,
    }
}

/// The project's state store, only when it already has one (reading never creates it).
/// A note on a quest (where its task went, a worker that couldn't start), saved on its
/// epic so it's still there after a restart.
const QUEST_NOTE: &str = "QuestNote";
/// The task waits for the user to say which coordinator takes it.
const NEEDS_ROUTE: &str = "EpicNeedsRoute";
/// The task went to a coordinator, whose worker starts.
const ROUTED: &str = "EpicRouted";
/// Nobody picked a coordinator in time: the orchestrator sent it to its best guess and
/// asks the user to check (`{coordinator, alternatives}`).
const AUTO_ROUTED: &str = "EpicAutoRouted";
/// The user checked the orchestrator's guess (kept it or moved the task).
const VERIFIED: &str = "EpicVerified";

/// What a quest still waits on the user for, from what its epic recorded.
#[derive(Debug, PartialEq)]
enum Waits {
    Nothing,
    /// Which coordinator takes it.
    Route,
    /// Whether the orchestrator's pick (and not one of `alternatives`) is right.
    Verify {
        coordinator: CoordinatorId,
        alternatives: Vec<CoordinatorId>,
    },
}

/// Saves a note on `epic`'s quest and returns it as a quest event (its id is the saved
/// row's, so a reload doesn't show it twice). `by` is the coordinator that wrote it, if
/// any.
fn save_note(
    store: &StateStore,
    epic: &str,
    verb: &str,
    text: &str,
    by: Option<&str>,
    at: UnixSecs,
) -> QuestEvent {
    let payload = serde_json::json!({ "verb": verb, "text": text, "by": by }).to_string();
    let id = store
        .record_epic_event(epic, QUEST_NOTE, &payload)
        .map_or_else(|_| format!("note-{at}-{verb}"), |row| format!("ev-{row}"));
    note_event(id, at, verb, text, by)
}

fn note_event(id: String, at: UnixSecs, verb: &str, text: &str, by: Option<&str>) -> QuestEvent {
    QuestEvent {
        id,
        at,
        kind: EventKind::Dispatch,
        verb: verb.into(),
        text: text.into(),
        by: by.map_or_else(Actor::orchestrator, |c| {
            Actor::new(ActorKind::Coordinator, c)
        }),
    }
}

/// `epic`'s saved notes, and what it still waits on the user for: a coordinator (it was
/// held for one, or, saved before routing was, it has no worker and isn't over), or a
/// check of the orchestrator's guess. Also the coordinator it was last sent to, if any.
fn epic_history(
    store: &StateStore,
    epic: &EpicRecord,
    has_workers: bool,
) -> (Vec<QuestEvent>, Waits, Option<String>) {
    let rows = store.epic_events(&epic.epic_id).unwrap_or_default();
    let notes = rows
        .iter()
        .filter(|(_, kind, _, _)| kind == QUEST_NOTE)
        .filter_map(|(row, _, payload, at)| {
            let v: Value = serde_json::from_str(payload).ok()?;
            Some(note_event(
                format!("ev-{row}"),
                *at,
                v["verb"].as_str().unwrap_or("Note"),
                v["text"].as_str().unwrap_or(""),
                v["by"].as_str(),
            ))
        })
        .collect();
    if epic.status == "cancelled" || epic.status == CLOSED {
        return (notes, Waits::Nothing, None);
    }
    let sent_to = rows
        .iter()
        .rev()
        .find(|(_, kind, _, _)| kind == ROUTED || kind == AUTO_ROUTED)
        .and_then(|(_, _, payload, _)| {
            let v: Value = serde_json::from_str(payload).ok()?;
            v["coordinator"].as_str().map(String::from)
        });
    let last = rows.iter().rev().find(|(_, kind, _, _)| {
        [NEEDS_ROUTE, ROUTED, AUTO_ROUTED, VERIFIED].contains(&kind.as_str())
    });
    let waits = match last {
        Some((_, kind, _, _)) if kind == NEEDS_ROUTE && !has_workers => Waits::Route,
        Some((_, kind, payload, _)) if kind == AUTO_ROUTED => {
            let v: Value = serde_json::from_str(payload).unwrap_or_default();
            let ids = |key: &str| -> Vec<String> {
                v[key]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            Waits::Verify {
                coordinator: v["coordinator"].as_str().unwrap_or_default().to_string(),
                alternatives: ids("alternatives"),
            }
        }
        None if !has_workers && epic.status == "running" => Waits::Route,
        _ => Waits::Nothing,
    };
    (notes, waits, sent_to)
}

fn open_store(root: &Path) -> Option<StateStore> {
    let db = root.join(".bellona").join("bellona.db");
    db.is_file().then(|| StateStore::open(&db).ok()).flatten()
}

/// Builds the snapshot for `projects` and the index to map it back.
pub(crate) fn load(
    projects: &[ProjectRef],
    accounts: &[AccountRef],
    unonboarded: Vec<(String, PathBuf)>,
    now: UnixSecs,
) -> (Snapshot, Index) {
    let mut s = Snapshot {
        workspace: Workspace {
            id: "bellona".into(),
            name: "Bellona".into(),
            projects: projects.iter().map(|p| p.id.clone()).collect(),
            last_looked_at: now,
            ..Default::default()
        },
        accounts: accounts
            .iter()
            .map(|a| AgentAccount {
                id: a.id.clone(),
                agent: a.agent.clone(),
                label: a.label.clone(),
                window_pct: 0,
                window_hours: WINDOW_HOURS,
                resets_at: now,
            })
            .collect(),
        ..Default::default()
    };
    let mut ix = Index {
        unonboarded,
        accounts: accounts.iter().map(|a| (a.id.clone(), a.clone())).collect(),
        ..Default::default()
    };
    for project in projects {
        ix.projects.insert(project.id.clone(), project.clone());
        load_project(&mut s, &mut ix, project, now);
    }
    (s, ix)
}

/// The SVG pieces picked in Project Onboarding, for the tabletop map: only files that are
/// there (a relative path is under the project's folder).
fn role_icons(root: &Path, cfg: Option<&ProjectConfig>) -> RoleIcons {
    let Some(paths) = cfg.map(|c| &c.custom_svg_paths) else {
        return RoleIcons::default();
    };
    let file = |p: &Option<PathBuf>| {
        let p = p.as_ref()?;
        let p = if p.is_absolute() {
            p.clone()
        } else {
            root.join(p)
        };
        p.is_file().then_some(p)
    };
    RoleIcons {
        orchestrator: file(&paths.orchestrator),
        coordinator: file(&paths.coordinator),
        worker: file(&paths.worker),
    }
}

fn load_project(s: &mut Snapshot, ix: &mut Index, project: &ProjectRef, now: UnixSecs) {
    let pid = project.id.as_str();
    let cfg = ProjectConfig::load(&project.root).ok();
    s.projects.push(Project {
        id: pid.into(),
        name: project.name.clone(),
        stack: String::new(),
        linked: false,
        paused: false,
        icons: role_icons(&project.root, cfg.as_ref()),
    });
    s.rules.extend(rules::project_rules(project, cfg.as_ref()));
    s.policies
        .push(rules::project_policy(project, cfg.as_ref()));
    let (account, agent) = project
        .account
        .clone()
        .unwrap_or_else(|| (String::new(), "claude".into()));
    let autonomy = autonomy(&project.root);

    // Coordinators, one per domain. Ids are the domain's own, unless another project
    // already uses it.
    let mut coordinators = Vec::new();
    for d in domains(project) {
        let mut id = if d.id.trim().is_empty() {
            norm(&d.name)
        } else {
            d.id.clone()
        };
        if ix.coordinators.contains_key(&id) {
            id = format!("{}-{id}", norm(&project.name));
        }
        ix.coordinators
            .insert(id.clone(), (pid.into(), d.id.clone(), d.name.clone()));
        // Raised by the user's own Autonomy rules, such as an accepted level-up, then
        // held to the coordinator's own cap.
        let granted = orchestrator_ui::orchestrator_core::levels::granted(&s.rules, &id)
            .map_or(autonomy, |g| g.max(autonomy));
        let spec = cfg
            .as_ref()
            .and_then(|c| c.coordinator(&d.id))
            .cloned()
            .unwrap_or_default();
        let guards = coordinators::guards_of(&spec);
        // A topic coordinator's domain has no folder.
        let mut scope: Vec<String> = Some(d.glob_scope.clone())
            .filter(|g| !g.trim().is_empty())
            .into_iter()
            .collect();
        scope.extend(spec.include.iter().filter(|g| **g != d.glob_scope).cloned());
        coordinators.push(Coordinator {
            id,
            title: d.name.clone(),
            project: pid.into(),
            scope,
            agent: guards.agent.clone().unwrap_or_else(|| agent.clone()),
            account: account.clone(),
            autonomy: guards.autonomy_cap.map_or(granted, |cap| granted.min(cap)),
            level: 1,
            memory: CoordinatorMemory {
                brief: spec.brief.clone(),
                notes: Vec::new(),
            },
            guards,
            ..Default::default()
        });
    }

    let Some(store) = open_store(&project.root) else {
        s.coordinators.extend(coordinators);
        return;
    };
    // Workers a quit or crashed Bellona left marked as running stop counting as running.
    let _ = bellona_core::orphans::reap_orphaned_workers(&store);

    // Quests, from epics. The default epic shows only while it has workers.
    let workers = store.list_workers().unwrap_or_default();
    // Tasks still waiting for the user to say where they go, or to check where the
    // orchestrator sent them: (quest, epic, prompt, what).
    let mut unrouted: Vec<(QuestId, String, String, Waits)> = Vec::new();
    // Quests whose worker never started (its worktree couldn't be made, say).
    let mut unstarted = std::collections::HashSet::new();
    let mut quests: Vec<Quest> = store
        .list_epics()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.epic_id != DEFAULT_EPIC || workers.iter().any(|w| w.epic_id == e.epic_id))
        .map(|e| {
            let id = quest_id(pid, &e.epic_id);
            ix.quests
                .insert(id.clone(), (pid.into(), e.epic_id.clone()));
            let at = if e.created_at > 0 { e.created_at } else { now };
            let mut q = new_quest(&id, pid, &e.title, at);
            // Cancelled by the user: done, not failed.
            if e.status == "cancelled" {
                q.side = Some(SideState::Cancelled);
                q.stage = Stage::Closed;
            }
            if e.epic_id != DEFAULT_EPIC {
                let has_workers = workers.iter().any(|w| w.epic_id == e.epic_id);
                let (notes, waits, sent_to) = epic_history(&store, &e, has_workers);
                // Sent to a coordinator whose worker is still starting (its worktree is
                // being made): the quest shows that coordinator, building.
                if let Some(c) = sent_to.filter(|_| !has_workers && waits == Waits::Nothing) {
                    q.coordinators.push(c);
                }
                if !has_workers && notes.last().is_some_and(|n| n.verb == COULDNT_START) {
                    unstarted.insert(id.clone());
                }
                q.events.extend(notes);
                q.events.sort_by_key(|e| std::cmp::Reverse(e.at));
                if waits != Waits::Nothing {
                    unrouted.push((id.clone(), e.epic_id.clone(), e.title.clone(), waits));
                }
            }
            q
        })
        .collect();

    // Workers, under their coordinator and quest, each named after its task. Names are
    // given in a fixed order, so a repeated one keeps its number from reload to reload.
    let mut given: HashMap<String, String> = HashMap::new();
    // The id-like names workers started with, for lines that still use them.
    let mut renamed: HashMap<String, String> = HashMap::new();
    {
        use orchestrator_ui::orchestrator_core::text::{is_generated_worker_code, worker_name};
        let mut names: std::collections::HashSet<String> = workers
            .iter()
            .filter(|w| !is_generated_worker_code(&w.code))
            .map(|w| w.code.clone())
            .collect();
        let mut unnamed: Vec<_> = workers
            .iter()
            .filter(|w| is_generated_worker_code(&w.code))
            .collect();
        unnamed.sort_by(|a, b| a.task_id.cmp(&b.task_id));
        for w in unnamed {
            let base = worker_name(&w.title, w.title.chars().count() >= 72);
            let mut name = base.clone();
            let mut n = 2;
            while names.contains(&name) {
                name = format!("{base}-{n}");
                n += 1;
            }
            names.insert(name.clone());
            let old = if w.code.trim().is_empty() {
                short(&w.task_id)
            } else {
                w.code.clone()
            };
            renamed.insert(old, name.clone());
            given.insert(w.task_id.clone(), name);
        }
    }
    for w in &workers {
        let Some(cid) = ix.coordinator(Some(pid), &w.coordinator_id) else {
            continue;
        };
        let slug = given
            .get(&w.task_id)
            .cloned()
            .unwrap_or_else(|| w.code.clone());
        let quest = quest_id(pid, &w.epic_id);
        ix.workers.insert(
            w.task_id.clone(),
            (cid.clone(), slug.clone(), quest.clone()),
        );
        let spend = store
            .query_unit_spend(&w.task_id)
            .map_or(0.0, |u| u.cost_usd);
        if let Some(q) = quests.iter_mut().find(|q| q.id == quest) {
            q.spend_usd += spend;
            if !q.coordinators.contains(&cid) {
                q.coordinators.push(cid.clone());
            }
        }
        // What it last reported through Bellona's tools.
        let (progress, checks) = store.latest_worker_reports(&w.task_id).unwrap_or_default();
        let status = record_status(w);
        // When a finished worker last did anything, for the orchestrator's report.
        let last_activity_at = matches!(status, WorkerStatus::Completed | WorkerStatus::Failed)
            .then(|| store.worker_history(&w.task_id, 1).ok())
            .flatten()
            .and_then(|h| h.last().map(|(at, _)| *at));
        if let Some(c) = coordinators.iter_mut().find(|c| c.id == cid) {
            c.workers.push(Worker {
                slug,
                agent: if w.backend.is_empty() {
                    agent.clone()
                } else {
                    agent_id(&w.backend)
                },
                model: (!w.model.is_empty()).then(|| w.model.clone()),
                status,
                ctx_pct: 0,
                worktree: (!w.worktree_path.is_empty()).then(|| w.worktree_path.clone()),
                disk_bytes: 0,
                quest: Some(quest),
                last_activity_at,
                spend_usd: spend,
                progress,
                checks: checks.map(|(passed, summary)| Checks { passed, summary }),
            });
        }
    }
    let closed: std::collections::HashSet<String> = store
        .list_epics()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.status == CLOSED)
        .map(|e| quest_id(pid, &e.epic_id))
        .collect();
    for q in &mut quests {
        stage_from_workers(q, &coordinators);
        // Nothing is running for it: it's the user's to retry, cancel or close.
        if unstarted.contains(&q.id) {
            q.stage = Stage::Review;
            q.side = Some(SideState::Blocked);
        }
        // The user closed it: done, whatever its workers left.
        if closed.contains(&q.id) {
            q.stage = Stage::Closed;
        }
    }

    // Budget: each coordinator's share of the daily cap, from today's spend.
    let spend = store.query_project_spend_today().unwrap_or_default();
    let budget = store.get_budget_policy("project").unwrap_or_default();
    s.spend_today_usd += spend.cost_usd;
    if let Some(policy) = s.policies.iter_mut().find(|p| p.project == pid) {
        rules::with_budget(policy, &project.name, &store, spend.cost_usd);
    }
    if let Some(limit) = budget.limit_usd.filter(|l| *l > 0.0) {
        for c in &mut coordinators {
            let used = spend
                .by_domain
                .iter()
                .filter(|d| ix.coordinator(Some(pid), &d.name).as_deref() == Some(&c.id))
                .map(|d| d.cost_usd)
                .sum::<f64>();
            c.budget_pct = ((used / limit) * 100.0).round().clamp(0.0, 100.0) as u8;
        }
    }

    // Memory: the newest compaction summary is the brief.
    for c in &mut coordinators {
        let (_, domain_id, name) = ix.coordinators[&c.id].clone();
        let mut compactions = store.list_compactions(&name).unwrap_or_default();
        if compactions.is_empty() {
            compactions = store.list_compactions(&domain_id).unwrap_or_default();
        }
        if let Some(latest) = compactions.last() {
            c.memory.brief = latest.summary_markdown.clone();
        }
    }
    s.coordinators.extend(coordinators);
    s.quests.extend(quests);

    // Waiting items.
    let worker_slug = |task: &str| ix.workers.get(task).map(|(_, s, _)| s.clone());
    let quest_of = |task: &str| ix.quest_of(task, pid);
    let mut needs = Vec::new();
    for g in store.list_open_decision_gates().unwrap_or_default() {
        if let Some(c) = ix.coordinator(Some(pid), &g.domain) {
            needs.push(question_need(
                pid,
                &c,
                &quest_of(&g.task_id),
                &g.gate_id,
                worker_slug(&g.task_id),
                &g.question,
                &g.options,
                now,
            ));
        }
    }
    for a in store.list_pending_tool_approvals().unwrap_or_default() {
        if let Some(c) = ix.coordinator(Some(pid), &a.domain) {
            needs.push(approval_need(
                pid,
                &c,
                &quest_of(&a.task_id),
                &a.approval_id,
                &a.task_id,
                worker_slug(&a.task_id),
                &a.tool_kind,
                &a.target,
                now,
            ));
        }
    }
    for d in store.list_open_sandbox_denials().unwrap_or_default() {
        if let Some(c) = ix.coordinator(Some(pid), &d.domain) {
            needs.push(sandbox_need(
                pid,
                &c,
                &quest_of(&d.worker_id),
                &d.denial_id,
                &d.worker_id,
                &d.blocked_path,
                &d.reason,
                &d.kind,
                now,
            ));
        }
    }
    for w in workers.iter().filter(|w| w.is_conflict) {
        if let Some((c, slug, quest)) = ix.workers.get(&w.task_id).cloned() {
            let id = format!("conflict:{}", w.task_id);
            ix.conflicts.insert(id.clone(), w.task_id.clone());
            let mut need = conflict_need(id, pid, &c, &c, &[], quest, now);
            need.question = format!("{slug} conflicts with the epic branch");
            need.asker.worker = Some(slug);
            need.asker.detail = None;
            needs.push(need);
        }
    }
    // A worker that stopped on an error: its coordinator asks the user what to do.
    let signing = signin::all();
    let ended: std::collections::HashSet<String> = store
        .list_epics()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.status == CLOSED || e.status == "cancelled")
        .map(|e| e.epic_id)
        .collect();
    let asking: std::collections::HashSet<String> = store
        .list_open_decision_gates()
        .unwrap_or_default()
        .into_iter()
        .map(|g| g.task_id)
        .collect();
    for w in workers.iter().filter(|w| {
        w.status == "failed"
            && !w.is_conflict
            && !ended.contains(&w.epic_id)
            && !asking.contains(&w.task_id)
            && Path::new(&w.worktree_path).is_dir()
    }) {
        // Signing its agent in, at the user's word: the item follows the sign-in.
        if let Some((machine, agent, ask, progress)) =
            signing.iter().find(|(_, _, a, _)| a.task == w.task_id)
        {
            if progress.done != Some(Ok(())) {
                needs.push(signin_need(machine, agent, ask, progress, now));
            }
            continue;
        }
        if let Some((c, slug, quest)) = ix.workers.get(&w.task_id).cloned() {
            needs.push(failed_need(&store, pid, &c, &quest, w, &slug, now));
        }
    }
    let paused: Vec<String> = workers
        .iter()
        .filter(|w| w.status == "paused_budget")
        .map(|w| w.task_id.clone())
        .collect();
    if let (false, Some(limit)) = (paused.is_empty(), budget.limit_usd) {
        needs.extend(
            ix.budget(
                pid,
                &BudgetCheckOutcome::Exceeded {
                    spent_usd: spend.cost_usd,
                    limit_usd: limit,
                    paused_workers: paused,
                },
                now,
            )
            .into_iter()
            .filter_map(|e| match e {
                Event::NeedRaised(n) => Some(*n),
                _ => None,
            }),
        );
    }
    // Completed workers waiting to merge, when the project or their coordinator asks
    // first. Only while there's something to merge: its worktree is still there.
    // A worker that changed nothing (it found the work already done) has nothing to merge:
    // the orchestrator says so in the conversation instead of asking.
    let project_asks = asks_before_merge(&s.rules, pid);
    let branches: HashMap<String, String> = store
        .list_epics()
        .unwrap_or_default()
        .into_iter()
        .map(|e| (e.epic_id, e.branch_name))
        .collect();
    let mut unchanged = std::collections::HashSet::new();
    for w in workers.iter().filter(|w| {
        w.status == "completed" && !w.is_conflict && std::path::Path::new(&w.worktree_path).is_dir()
    }) {
        if let Some((c, slug, quest)) = ix.workers.get(&w.task_id).cloned() {
            // Discovery changes nothing: it reports, and there's nothing to merge.
            if orchestrator_ui::orchestrator_core::coordinators::is_discovery_id(&c) {
                unchanged.insert(slug);
                continue;
            }
            let empty = branches.get(&w.epic_id).is_some_and(|base| {
                talk::has_changes(&w.task_id, Path::new(&w.worktree_path), base) == Some(false)
            });
            if empty {
                unchanged.insert(slug);
                continue;
            }
            let asks = project_asks || s.coordinator(&c).is_some_and(|c| c.guards.ask_before_merge);
            if asks {
                needs.push(pr_need(pid, &c, &quest, &w.task_id, &slug, 0, now));
            }
        }
    }
    // Finished with nothing to merge and nothing to answer: it's done.
    close_finished(s, pid, &unchanged, &needs);
    // The conversation: what was said, and a line for each worker that finished.
    let mut said = talk::load_lines(&project.root);
    for l in &mut said {
        if let Some((_, slug)) = &mut l.worker
            && let Some(name) = renamed.get(slug.as_str())
        {
            *slug = name.clone();
        }
    }
    s.talk.extend(said);
    let discovered = discovered_tasks(s, ix, &store, &workers, pid);
    for l in talk::finished_lines(s, pid, &unchanged, &discovered, 0) {
        if !s.talk.iter().any(|x| x.id == l.id) {
            s.talk.push(l);
        }
    }
    s.talk.sort_by_key(|l| l.at);
    // Asked before, still unanswered: asked again (the coordinators may have changed).
    for (quest, epic, prompt, waits) in unrouted {
        match waits {
            Waits::Route => {
                let (need, choices, matched) =
                    coordinators::route_need(s, pid, &quest, &prompt, now);
                ix.routing.insert(
                    need.id.clone(),
                    coordinators::Pending {
                        prompt,
                        epic,
                        quest,
                        choices,
                        matched,
                        remote: None,
                        picks: Default::default(),
                        agent_pick: None,
                        proposal: None,
                    },
                );
                needs.push(need);
            }
            Waits::Verify {
                coordinator,
                alternatives,
            } => {
                let held = coordinators::Verify {
                    pending: coordinators::Pending {
                        prompt,
                        epic,
                        quest,
                        choices: alternatives,
                        matched: true,
                        remote: None,
                        picks: Default::default(),
                        agent_pick: None,
                        proposal: None,
                    },
                    coordinator,
                };
                let need = coordinators::verify_need(s, pid, &held, None, now);
                ix.verifying.insert(need.id.clone(), held);
                needs.push(need);
            }
            Waits::Nothing => {}
        }
    }
    s.needs.extend(needs);
}

/// The note on a quest whose worker didn't start.
const COULDNT_START: &str = "Couldn't start a worker";

/// An epic the user closed without merging.
const CLOSED: &str = "closed";

/// Closes `project`'s quests in review whose workers all finished without changing
/// anything (`unchanged` has their slugs) and that wait on nothing (`needs`, the open
/// items, or the snapshot's).
fn close_finished(
    s: &mut Snapshot,
    project: &str,
    unchanged: &std::collections::HashSet<String>,
    needs: &[Need],
) {
    let done: Vec<QuestId> = s
        .quests
        .iter()
        .filter(|q| {
            q.stage == Stage::Review && q.side.is_none() && q.projects.iter().any(|p| p == project)
        })
        .filter(|q| {
            let mine: Vec<&Worker> = s
                .coordinators
                .iter()
                .flat_map(|c| &c.workers)
                .filter(|w| w.quest.as_deref() == Some(q.id.as_str()))
                .collect();
            !mine.is_empty() && mine.iter().all(|w| unchanged.contains(&w.slug))
        })
        .filter(|q| !needs.iter().chain(&s.needs).any(|n| n.quest == q.id))
        .map(|q| q.id.clone())
        .collect();
    for q in s.quests.iter_mut().filter(|q| done.contains(&q.id)) {
        q.stage = Stage::Closed;
    }
}

/// A quest's stage and side state, from its workers.
fn stage_from_workers(q: &mut Quest, coordinators: &[Coordinator]) {
    let statuses: Vec<WorkerStatus> = coordinators
        .iter()
        .flat_map(|c| &c.workers)
        .filter(|w| w.quest.as_deref() == Some(q.id.as_str()))
        .map(|w| w.status)
        .collect();
    if matches!(q.side, Some(SideState::Failed | SideState::Cancelled)) {
        return;
    }
    q.stage = if statuses.is_empty() && q.coordinators.is_empty() {
        Stage::Planning
    } else if statuses.is_empty() {
        // A coordinator has it; its worker is starting.
        Stage::Building
    } else if statuses
        .iter()
        .all(|s| s.is_finished() || *s == WorkerStatus::Conflict)
    {
        // Every run is over (some may have failed): it's the user's to look at.
        Stage::Review
    } else {
        Stage::Building
    };
    q.side = if statuses.contains(&WorkerStatus::Conflict) {
        Some(SideState::Conflict)
    } else if statuses.iter().any(|s| s.is_waiting()) {
        Some(SideState::Needs)
    } else if statuses.contains(&WorkerStatus::PausedBudget) {
        Some(SideState::Paused)
    } else {
        None
    };
}

/// Keeps what only the Command Center knows (snoozes, delegations, answers awaiting the
/// agent, pauses, when the user last looked) across a reload of `next` from disk.
pub(crate) fn carry_over(prev: &Snapshot, next: &mut Snapshot) {
    talk::carry_talk(prev, next);
    // A sign-in's item says where the sign-in is now, whatever was clicked on it before.
    let fresh: Vec<String> = signin::all()
        .into_iter()
        .filter(|(_, _, a, p)| !a.need.is_empty() && p.done != Some(Ok(())))
        .map(|(_, _, a, _)| a.need)
        .collect();
    // Where workers can run comes from Bellona's settings, not the projects: a reload
    // keeps it (it used to drop to this computer alone until the settings changed).
    next.environments = prev.environments.clone();
    next.workspace.paused = prev.workspace.paused;
    next.workspace.last_looked_at = prev.workspace.last_looked_at;
    for p in &mut next.projects {
        p.paused = prev.project(&p.id).is_some_and(|o| o.paused);
    }
    for q in &mut next.quests {
        if let Some(o) = prev.quest(&q.id) {
            q.paused = o.paused;
            q.events = merge_events(&o.events, &q.events);
            if q.title.is_empty() {
                q.title = o.title.clone();
            }
        }
    }
    for a in &mut next.accounts {
        if let Some(o) = prev.account(&a.id) {
            a.window_pct = o.window_pct;
            a.resets_at = o.resets_at;
        }
    }
    for n in &mut next.needs {
        if let Some(o) = prev.needs.iter().find(|o| o.id == n.id) {
            n.created_at = o.created_at;
            n.state = o.state;
            n.snoozed_until = o.snoozed_until;
            n.answer = o.answer.clone();
            n.reminded_at = o.reminded_at;
        }
        if fresh.contains(&n.id) {
            n.state = NeedState::Open;
            n.answer = None;
        }
    }
    // Answered items stay for the Inbox's receipts; raised-only items (limit, access,
    // level-ups) stay while open.
    let kept: Vec<Need> = prev
        .needs
        .iter()
        .filter(|o| !next.needs.iter().any(|n| n.id == o.id))
        .filter(|o| {
            o.state == NeedState::Answered
                || matches!(o.kind, NeedKind::Limit | NeedKind::Access | NeedKind::Level)
        })
        .cloned()
        .collect();
    next.needs.extend(kept);
}

fn merge_events(prev: &[QuestEvent], next: &[QuestEvent]) -> Vec<QuestEvent> {
    let mut all: Vec<QuestEvent> = next.to_vec();
    for e in prev {
        if !all.iter().any(|n| n.id == e.id) {
            all.push(e.clone());
        }
    }
    all.sort_by_key(|e| std::cmp::Reverse(e.at));
    all
}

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
    /// The runtime itself, once it's shared, so background work (the routing agent) can
    /// come back to it.
    me: Mutex<std::sync::Weak<CoreRuntime>>,
}

/// How long the routing agent gets to pick a coordinator before the task waits for the
/// user.
const ROUTE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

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
        }
    }

    /// Lets background work reach this runtime once it's shared.
    pub fn keep_handle(self: &Arc<Self>) {
        *self.me.lock().unwrap_or_else(PoisonError::into_inner) = Arc::downgrade(self);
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

    /// Where `text` asks its worker to run, for `project`: `None` for this computer.
    fn pick_place(&self, project: &str, text: &str) -> anyhow::Result<Option<remote::RemoteRun>> {
        use orchestrator_ui::orchestrator_core::coordinators::{EnvironmentPick, pick_environment};
        let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        let env = match pick_environment(&s, text) {
            EnvironmentPick::Default => return Ok(None),
            EnvironmentPick::To(e) => e.clone(),
            EnvironmentPick::Missing(why) => bail!("{why}"),
            EnvironmentPick::Ask(envs) => bail!(
                "Which machine? Say {} in the task.",
                envs.iter()
                    .map(|e| format!("\"on {}\"", e.name))
                    .collect::<Vec<_>>()
                    .join(" or ")
            ),
        };
        drop(s);
        self.place_for(project, &env)
    }

    /// Where `coordinator`'s workers run when `text` doesn't say: the environment set on
    /// it, else this computer.
    fn coordinator_place(
        &self,
        project: &str,
        coordinator: &str,
        text: &str,
    ) -> anyhow::Result<Option<remote::RemoteRun>> {
        use orchestrator_ui::orchestrator_core::coordinators::{
            EnvironmentPick, find_environment, pick_environment,
        };
        let env = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            if !matches!(pick_environment(&s, text), EnvironmentPick::Default) {
                return Ok(None);
            }
            let Some(name) = s
                .coordinator(coordinator)
                .and_then(|c| c.guards.environment.clone())
            else {
                return Ok(None);
            };
            find_environment(&s, &name).cloned().ok_or_else(|| {
                anyhow!(
                    "{coordinator}'s workers run on {name}, which isn't in your environments \
                     any more. Add it in Settings → Environments, or say where in the task."
                )
            })?
        };
        self.place_for(project, &env)
    }

    /// The machine picked in the input, by its environment's id (`"local"` is here).
    fn place_by_id(&self, project: &str, id: &str) -> anyhow::Result<Option<remote::RemoteRun>> {
        if id == "local" {
            return Ok(None);
        }
        let env = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            s.environments.iter().find(|e| e.id == id).cloned()
        }
        .ok_or_else(|| anyhow!("That machine isn't in your environments any more."))?;
        self.place_for(project, &env)
    }

    /// Where a worker for `project` runs on `env`.
    fn place_for(
        &self,
        project: &str,
        env: &RunEnvironment,
    ) -> anyhow::Result<Option<remote::RemoteRun>> {
        match env.kind {
            RunEnvironmentKind::Local => Ok(None),
            RunEnvironmentKind::Cloud => bail!(
                "Workers can't run in the cloud yet: their changes have to come back to a \
                 worktree here for review. Run it here, or on an SSH machine."
            ),
            RunEnvironmentKind::Ssh => {
                let target = self
                    .places
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .iter()
                    .find(|p| p.env.id == env.id)
                    .map(|p| p.target.clone())
                    .ok_or_else(|| anyhow!("{} isn't set up any more.", env.name))?;
                let root = self
                    .index()
                    .projects
                    .get(project)
                    .map(|p| p.root.clone())
                    .ok_or_else(|| anyhow!("That project isn't onboarded."))?;
                Ok(Some(remote::RemoteRun::new(
                    &env.name,
                    &target,
                    &chat_ui::chat_core::env::tildify(&root),
                )))
            }
        }
    }

    /// What in `picks` goes past `coordinator`'s rules, in words: a mode above what its
    /// workers may do, or an agent other than the one it (or the project's routing)
    /// always runs. Empty when nothing does.
    fn bypasses(&self, project: &str, coordinator: &str, picks: &TaskPicks) -> Vec<String> {
        let mut past = Vec::new();
        let (allowed, pinned, title) = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            let Some(c) = s.coordinators.iter().find(|c| c.id == coordinator) else {
                return past;
            };
            (c.autonomy, c.guards.agent.clone(), c.title.clone())
        };
        if let Some(mode) = picks.mode
            && mode > allowed
        {
            past.push(format!(
                "{title}'s workers may go as far as {}, and you picked {}",
                allowed.label(),
                mode.label()
            ));
        }
        if let Some(agent) = &picks.agent {
            let rule = pinned.or_else(|| self.routed_agent(project, coordinator));
            if let Some(rule) = rule.filter(|r| r != agent) {
                past.push(format!(
                    "{title} always runs {rule}, and you picked {agent}"
                ));
            }
        }
        past
    }

    /// The agent the project's routing rules name for `coordinator`, if any.
    fn routed_agent(&self, project: &str, coordinator: &str) -> Option<AgentId> {
        let ix = self.index();
        let (_, domain, name) = ix.coordinators.get(coordinator)?.clone();
        let root = ix.projects.get(project)?.root.clone();
        drop(ix);
        let routing = ProjectConfig::load(&root).ok()?.routing_rules;
        routed_rule(&routing, &domain, &name)
    }

    /// `plan` with the input's picks: their agent, model, effort and mode.
    fn apply_picks(
        &self,
        project: &str,
        plan: &mut WorkerPlan,
        picks: &TaskPicks,
    ) -> anyhow::Result<()> {
        if let Some(agent) = &picks.agent {
            let ix = self.index();
            let own = ix
                .projects
                .get(project)
                .and_then(|p| p.account.as_ref())
                .and_then(|(id, _)| ix.accounts.get(id))
                .filter(|a| &a.agent == agent);
            let mut others: Vec<&AccountRef> =
                ix.accounts.values().filter(|a| &a.agent == agent).collect();
            others.sort_by(|a, b| a.label.cmp(&b.label));
            let account = own
                .or(others.first().copied())
                .ok_or_else(|| anyhow!("{agent} isn't onboarded, so it can't run this."))?;
            plan.options = account
                .run
                .clone()
                .map_err(|why| anyhow!("{} can't run workers here: {why}.", account.label))?;
        }
        if picks.model.is_some() {
            plan.options.model = picks.model.clone();
        }
        if picks.effort.is_some() {
            plan.options.effort = picks.effort.clone();
        }
        if let Some(mode) = picks.mode {
            plan.approval = Some(rules::mode(mode));
        }
        Ok(())
    }

    /// Starts `coordinator`'s worker on `held`, with the input's picks. Picks that go
    /// past its rules hold it behind an Inbox item instead, unless the user already
    /// `confirmed` them. Whether it's held.
    fn start_with_picks(
        &self,
        project: &str,
        coordinator: &str,
        held: &Held,
        confirmed: bool,
    ) -> anyhow::Result<bool> {
        let past = if confirmed {
            Vec::new()
        } else {
            self.bypasses(project, coordinator, &held.picks)
        };
        if !past.is_empty() {
            let at = now();
            let mut need = base_need(
                format!("confirm:{}", held.quest),
                NeedKind::Approval,
                project,
                coordinator,
                &held.quest,
                format!("Run this task the way you picked? {}.", past.join("; ")),
                vec![
                    "Run it as I picked".into(),
                    "Use the coordinator's settings".into(),
                    "Cancel the task".into(),
                ],
                at,
            );
            need.why.text = Some(
                "What you picked in the input goes past this coordinator's rules, so it waits for your yes."
                    .into(),
            );
            let engine = self.engine(project)?;
            let note = save_note(
                &engine.store,
                &held.epic,
                "Waiting for you",
                "What you picked goes past its coordinator's rules. Confirm it in the Inbox.",
                None,
                at,
            );
            self.index().confirming.insert(
                need.id.clone(),
                Confirming {
                    coordinator: coordinator.to_string(),
                    held: held.clone(),
                },
            );
            self.send([
                Event::QuestEventAdded {
                    quest: held.quest.clone(),
                    event: note,
                },
                Event::NeedRaised(Box::new(need)),
            ]);
            return Ok(true);
        }
        let mut plan = self.plan_worker(project, coordinator)?;
        self.apply_picks(project, &mut plan, &held.picks)?;
        // Where the task or the input said, else where the coordinator's workers run.
        plan.remote = match (&held.remote, held.picks.environment.as_deref()) {
            (Some(r), _) => Some(r.clone()),
            (None, Some(_)) => None,
            (None, None) => self.coordinator_place(project, coordinator, &held.prompt)?,
        };
        let picked = held.picks.mode.is_some()
            || held.picks.agent.is_some()
            || held.picks.model.is_some()
            || held.picks.effort.is_some();
        self.launch(
            plan,
            &held.epic,
            &held.quest,
            coordinator,
            &held.prompt,
            project,
            picked,
        )?;
        Ok(false)
    }

    /// The user said how a held task runs: as picked, with the coordinator's own
    /// settings, or not at all.
    fn confirm_answered(&self, need: &Need, choice: Option<usize>) -> anyhow::Result<()> {
        let Some(Confirming { coordinator, held }) = self.index().confirming.remove(&need.id)
        else {
            bail!("That task isn't waiting any more.");
        };
        let project = need.asker.project.as_str();
        match choice {
            Some(0) => {
                self.start_with_picks(project, &coordinator, &held, true)?;
            }
            Some(1) => {
                // Only where it runs stays: that isn't a rule.
                let plain = Held {
                    picks: TaskPicks {
                        environment: held.picks.environment.clone(),
                        ..Default::default()
                    },
                    ..held
                };
                self.start_with_picks(project, &coordinator, &plain, true)?;
            }
            _ => self.quest_command(&held.quest, QuestCommand::Cancel)?,
        }
        Ok(())
    }

    /// Where environments the user agreed to add go (the host saves them to settings).
    pub fn set_environment_sink(
        &self,
        sink: UnboundedSender<bellona_core::settings::EnvironmentEntry>,
    ) {
        *self
            .environment_sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(sink);
    }

    /// The user said what to do about a worker that stopped on an error: try again (on
    /// the same computer), run it on this one, cancel the task, or their own words, which
    /// the worker tries again with.
    fn failure_answered(&self, need: &Need, text: &str) -> anyhow::Result<()> {
        use orchestrator_ui::orchestrator_core::talk::{FAILED_CANCEL, FAILED_HERE, FAILED_RETRY};
        // The item follows a sign-in under way: the answer is for that.
        if let Some((machine, agent, ..)) = signin::all()
            .into_iter()
            .find(|(_, _, a, p)| a.need == need.id && p.done != Some(Ok(())))
        {
            return self.sign_in_answered(need, &machine, &agent, text);
        }
        let task = need
            .id
            .strip_prefix("failed:")
            .and_then(|r| r.rsplit_once(':'))
            .map(|(t, _)| t.to_string())
            .ok_or_else(|| anyhow!("That worker is gone."))?;
        let worker = need
            .asker
            .worker
            .clone()
            .ok_or_else(|| anyhow!("That worker is gone."))?;
        if text == FAILED_CANCEL {
            if need.quest.is_empty() {
                bail!("That task is gone.");
            }
            return self.quest_command(&need.quest, QuestCommand::Cancel);
        }
        if let Some(machine) = text.strip_prefix("Sign in on ") {
            let ask = signin::Ask {
                project: need.asker.project.clone(),
                coordinator: need.coordinator.clone(),
                quest: need.quest.clone(),
                worker,
                task,
                since: need.created_at,
                need: need.id.clone(),
            };
            return self.start_sign_in(machine, ask);
        }
        if text == FAILED_HERE {
            self.remote_tasks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&task);
        }
        let message = match text {
            FAILED_RETRY => {
                "Try the task again: the user fixed what stopped you last time.".to_string()
            }
            FAILED_HERE => "Try the task again, on this computer this time.".to_string(),
            own => own.to_string(),
        };
        self.message_worker(&need.coordinator, &worker, &message)
    }

    /// Starts signing the agent of `ask`'s worker in on `machine`; the Inbox item follows
    /// it, and the worker starts again there once it's signed in.
    fn start_sign_in(&self, machine: &str, ask: signin::Ask) -> anyhow::Result<()> {
        let store = &self.engine(&ask.project)?.store;
        let backend = store
            .list_workers()?
            .into_iter()
            .find(|w| w.task_id == ask.task)
            .map(|w| w.backend)
            .ok_or_else(|| anyhow!("That worker is gone."))?;
        // What its last run named as not signed in (the git host's CLI), else its agent.
        let program = store
            .list_worker_timeline(&ask.task)
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.task_id == ask.task)
            .find(|r| r.kind == "failed")
            .and_then(|r| signed_out_program(&r.message))
            .unwrap_or(backend);
        let r = self.remote_run(&ask.project, &ask.task, machine)?;
        // Its retry once signed in runs there too, even after Bellona restarted.
        self.remote_tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(ask.task.clone(), r.clone());
        let agent = signin::binary(&program);
        let weak = self.handle().map(|rt| Arc::downgrade(&rt));
        let (m, a, who) = (machine.to_string(), agent.clone(), ask.clone());
        let changed: Arc<dyn Fn(signin::Progress) + Send + Sync> = Arc::new(move |p| {
            let Some(rt) = weak.as_ref().and_then(std::sync::Weak::upgrade) else {
                return;
            };
            rt.sign_in_changed(&m, &a, &who, &p);
        });
        signin::start(&r, &program, ask, changed)
    }

    /// Where a sign-in is, for the Inbox; once it's done, the worker tries again there.
    fn sign_in_changed(&self, machine: &str, agent: &str, ask: &signin::Ask, p: &signin::Progress) {
        let need = signin_need(machine, agent, ask, p, now());
        let mut events = vec![Event::NeedRaised(Box::new(need.clone()))];
        if p.done == Some(Ok(())) {
            events.push(Event::NeedAnswered {
                need: need.id.clone(),
                answer: NeedAnswer {
                    option: None,
                    text: Some(format!("Signed `{agent}` in on {machine}.")),
                    by: Actor::user(),
                    at: now(),
                },
            });
        }
        let _ = self.events.send(events);
        if p.done == Some(Ok(())) {
            signin::stop(machine, agent);
            if !ask.worker.is_empty() {
                let _ = self.message_worker(
                    &ask.coordinator,
                    &ask.worker,
                    &format!("Try the task again: `{agent}` is signed in on {machine} now."),
                );
            }
        }
    }

    /// The user answered a sign-in's item: open its page again, stop it, sign in again,
    /// run the worker on this computer instead, cancel the task, or paste the code the
    /// sign-in page gave them.
    fn sign_in_answered(
        &self,
        need: &Need,
        machine: &str,
        agent: &str,
        text: &str,
    ) -> anyhow::Result<()> {
        use orchestrator_ui::orchestrator_core::talk::{
            FAILED_CANCEL, FAILED_HERE, SIGN_IN_AGAIN, SIGN_IN_REOPEN, SIGN_IN_STOP,
        };
        let ask = signin::ask(machine, agent).ok_or_else(|| anyhow!("That sign-in is gone."))?;
        let show = |rt: &Self| {
            if let Some(p) = signin::progress(machine, agent) {
                rt.sign_in_changed(machine, agent, &ask, &p);
            }
        };
        if orchestrator_ui::orchestrator_core::talk::copied(text).is_some() {
            // The Inbox copied the code itself; nothing to send.
            show(self);
            return Ok(());
        }
        match text {
            SIGN_IN_REOPEN => {
                signin::reopen(machine, agent);
                show(self);
            }
            SIGN_IN_STOP => {
                signin::cancel(machine, agent);
                show(self);
            }
            SIGN_IN_AGAIN => self.start_sign_in(machine, ask)?,
            FAILED_HERE | FAILED_CANCEL => {
                signin::stop(machine, agent);
                let _ = self.events.send(vec![Event::NeedAnswered {
                    need: need.id.clone(),
                    answer: NeedAnswer {
                        option: None,
                        text: Some(text.to_string()),
                        by: Actor::user(),
                        at: now(),
                    },
                }]);
                if text == FAILED_CANCEL {
                    return self.quest_command(&ask.quest, QuestCommand::Cancel);
                }
                self.remote_tasks
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&ask.task);
                self.message_worker(
                    &ask.coordinator,
                    &ask.worker,
                    "Try the task again, on this computer this time.",
                )?;
            }
            code => {
                signin::paste(machine, agent, code)?;
                show(self);
            }
        }
        Ok(())
    }

    /// How `project`'s `task` worker reaches `machine`: the computer it ran on, else the
    /// environment of that name.
    fn remote_run(
        &self,
        project: &str,
        task: &str,
        machine: &str,
    ) -> anyhow::Result<remote::RemoteRun> {
        if let Some(r) = self
            .remote_tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(task)
        {
            return Ok(r.clone());
        }
        let env = self
            .places
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|p| p.env.name == machine)
            .map(|p| p.env.clone())
            .ok_or_else(|| anyhow!("{machine} isn't in your environments any more."))?;
        self.place_for(project, &env)?
            .ok_or_else(|| anyhow!("{machine} is this computer."))
    }

    /// The user said whether to add the machine an agent asked for.
    fn environment_answered(&self, need: &Need, choice: Option<usize>) -> anyhow::Result<()> {
        use bellona_core::settings::{EnvironmentEntry, EnvironmentKind};
        let Some(draft) = self.index().adding.remove(&need.id) else {
            bail!("That request isn't waiting any more.");
        };
        let project = need.asker.project.clone();
        let at = now();
        if choice != Some(0) {
            self.say(
                Some(&project),
                vec![talk::orchestrator_line(
                    Some(&project),
                    format!("Okay, I didn't add {}.", draft.name),
                    at,
                )],
            );
            return Ok(());
        }
        let entry = EnvironmentEntry {
            id: uuid::Uuid::new_v4(),
            name: draft.name.clone(),
            kind: EnvironmentKind::Ssh {
                host: draft.host.clone(),
                user: draft.user.clone(),
                port: draft.port,
                identity_file: draft.identity_file.clone(),
            },
            icon: None,
            icon_color: None,
        };
        let sink = self
            .environment_sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| anyhow!("Bellona's settings can't be changed from here."))?;
        sink.send(entry)
            .map_err(|_| anyhow!("Bellona's settings can't be changed from here."))?;
        self.say(
            Some(&project),
            vec![talk::orchestrator_line(
                Some(&project),
                format!(
                    "Added {} ({}) to your environments. Say \"on {}\" in a task to run its worker there. You can check the connection in Settings → Environments.",
                    draft.name, draft.host, draft.name
                ),
                at,
            )],
        );
        Ok(())
    }

    /// Lends workers' MCP servers the browser. Sockets already serving keep what they had.
    pub fn set_worker_tools(&self, tools: WorkerTools) {
        *self
            .worker_tools
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = tools;
    }

    /// `project`'s workers' MCP socket, served the first time a worker needs it. `None`
    /// when it can't be served: workers then run without Bellona's tools.
    fn worker_socket(&self, project: &str, engine: &Arc<CoreEngine>) -> Option<PathBuf> {
        let mut sockets = self
            .worker_sockets
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(handle) = sockets.get(project) {
            return Some(handle.socket_path.clone());
        }
        let tokio = self.tokio?;
        let tools = self
            .worker_tools
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut server = bellona_core::McpServer::new(engine.clone()).for_workers();
        if let Some(dispatch) = tools.orchestrator {
            server = server.with_orchestrator_dispatch(dispatch);
        }
        if let Some(browser) = tools.browser {
            server = server.with_browser_dispatch(browser);
            if let Some(guide) = tools.browser_guide {
                server = server.with_instructions(guide);
            }
        }
        let path = engine.repo_root.join(".bellona").join("workers.sock");
        let _entered = tokio.enter();
        match Arc::new(server).serve_unix_socket(&path) {
            Ok(handle) => {
                sockets.insert(project.into(), handle);
                Some(path)
            }
            Err(err) => {
                tracing::warn!(socket = %path.display(), %err, "Couldn't serve the workers' MCP socket");
                None
            }
        }
    }

    fn index(&self) -> std::sync::MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replaces the index after the host reloaded the snapshot.
    pub fn set_index(&self, index: Index) {
        let mut ix = self.index();
        // Ids learned from events since the last load stay mapped.
        let conflicts = std::mem::take(&mut ix.conflicts);
        let routing = std::mem::take(&mut ix.routing);
        let verifying = std::mem::take(&mut ix.verifying);
        let auto_failed = std::mem::take(&mut ix.auto_failed);
        *ix = index;
        for (k, v) in conflicts {
            ix.conflicts.entry(k).or_insert(v);
        }
        for (k, v) in routing {
            ix.routing.entry(k).or_insert(v);
        }
        for (k, v) in verifying {
            ix.verifying.entry(k).or_insert(v);
        }
        ix.auto_failed = auto_failed;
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

    /// Converts the engine's bus events as they come.
    fn follow(&self, project: &str, engine: &CoreEngine) {
        use tokio::sync::broadcast::error::RecvError;
        let Some(tokio) = self.tokio else { return };
        let mut rx = engine.bus.subscribe();
        let index = self.index.clone();
        let tx = self.events.clone();
        let project = project.to_string();
        tokio.spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(event) => {
                        let events = index
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .convert(&project, &event, now());
                        if !events.is_empty() && tx.send(events).is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                }
            }
        });
    }

    /// Who runs a worker for `coordinator`: its area, the project's folder and the agent.
    /// Fails before anything is recorded when no agent can.
    fn plan_worker(&self, project: &str, coordinator: &str) -> anyhow::Result<WorkerPlan> {
        let ix = self.index();
        let (_, domain, name) = ix
            .coordinators
            .get(coordinator)
            .cloned()
            .ok_or_else(|| anyhow!("No coordinator {coordinator}."))?;
        let p = ix
            .projects
            .get(project)
            .ok_or_else(|| anyhow!("That project isn't onboarded."))?;
        let cfg = ProjectConfig::load(&p.root).ok();
        let routing = cfg
            .as_ref()
            .map(|c| c.routing_rules.clone())
            .unwrap_or_default();
        // The agent the coordinator always runs, if it has one.
        let pinned = cfg
            .as_ref()
            .and_then(|c| c.coordinator(&domain))
            .and_then(|s| s.agent.clone());
        let agent = match pinned {
            Some(pinned) => pinned_agent(&ix, p, &pinned, &name)?,
            None => pick_agent(&ix, p, &routing, &domain, &name)?,
        };
        let options = agent
            .run
            .clone()
            .map_err(|why| anyhow!("{} can't run workers here: {why}.", agent.label))?;
        Ok(WorkerPlan {
            domain,
            root: p.root.clone(),
            options,
            remote: None,
            approval: None,
        })
    }

    /// Starts a worker for `coordinator` on `prompt` in the background, under `epic`. The
    /// agent ([`Self::plan_worker`]) runs as the chat runs it, held to the coordinator's
    /// approval mode (see [`worker`]). The worker shows up when the Command Center rereads
    /// the project's store. A worker that can't start says why on its quest.
    #[allow(clippy::too_many_arguments)]
    fn launch(
        &self,
        plan: WorkerPlan,
        epic: &str,
        quest: &str,
        coordinator: &str,
        prompt: &str,
        project: &str,
        picked: bool,
    ) -> anyhow::Result<()> {
        let tokio = self
            .tokio
            .ok_or_else(|| anyhow!("The background runtime isn't running."))?;
        let WorkerPlan {
            domain,
            root,
            options,
            remote,
            approval,
        } = plan;
        let remote_tasks = self.remote_tasks.clone();
        let picked_tasks = self.picked_tasks.clone();
        let picked = picked.then(|| PickedRun {
            options: options.clone(),
            approval,
        });
        let (globs, protected, prompt) = self.worker_bounds(coordinator, prompt);
        let engine = self.engine(project)?;
        let _ = engine.store.record_epic_event(
            epic,
            ROUTED,
            &serde_json::json!({ "coordinator": coordinator }).to_string(),
        );
        self.show_started(quest, coordinator);
        let mcp = self.worker_socket(project, &engine);
        let events = self.events.clone();
        let coordinator_id = coordinator.to_string();
        let (epic, quest) = (epic.to_string(), quest.to_string());
        let by = Actor::new(ActorKind::Coordinator, coordinator);
        let talk_root = root.clone();
        let talk_project = project.to_string();
        tokio.spawn(async move {
            let backend: Arc<dyn WorkerBackend> = Arc::new(worker::AgentWorker {
                options,
                store: root.join(".bellona").join("bellona.db"),
                globs: globs.clone(),
                protected,
                mcp,
                remote: remote.clone(),
                approval,
            });
            // Nothing reads the worker's own stream here: the store has it.
            let (tx, rx) = tokio::sync::mpsc::channel(1);
            drop(rx);
            let result = engine
                .run_worker_in_worktree(
                    bellona_core::SpawnWorkerRequest {
                        epic_id: Some(epic.clone()),
                        domain,
                        domain_globs: globs.clone(),
                        prompt,
                        base_ref: "HEAD".into(),
                        command_override: None,
                        use_sandbox: false,
                        backend: backend.clone(),
                    },
                    tx,
                )
                .await;
            // A message to it later runs it on the same computer.
            if let (Ok(outcome), Some(r)) = (&result, &remote) {
                remote_tasks
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(outcome.task_id.to_string(), r.clone());
            }
            // And with the same picks.
            if let (Ok(outcome), Some(p)) = (&result, picked) {
                picked_tasks
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(outcome.task_id.to_string(), p);
            }
            // Stopped (moved elsewhere, or cancelled): it ends there, quietly.
            if let Ok(outcome) = &result
                && worker::stopping(&outcome.task_id.to_string())
            {
                let _ = engine.store.update_worker_status(
                    &outcome.task_id.to_string(),
                    "terminated",
                    false,
                );
                return;
            }
            // Messages that came as its run ended: it picks them up in a run of its own.
            if let Ok(outcome) = &result {
                follow_ups(engine.clone(), outcome.task_id.to_string(), backend, globs).await;
            }
            let error = match result {
                Err(e) => Some(format!("{e:#}")),
                Ok(outcome) if !outcome.passed && outcome.glob_violations.is_empty() => {
                    Some(outcome.summary)
                }
                Ok(_) => None,
            };
            if let Some(text) = error {
                let mut event = save_note(
                    &engine.store,
                    &epic,
                    COULDNT_START,
                    &text,
                    Some(&coordinator_id),
                    now(),
                );
                event.by = by;
                // Said in the conversation too, so a task doesn't just go quiet.
                let mut said = talk::orchestrator_line(
                    Some(&talk_project),
                    format!(
                        "{coordinator_id}'s worker stopped on this: {}. It asks you what to do in the Inbox.",
                        text.lines().next().unwrap_or("it stopped").trim_end_matches('.')
                    ),
                    now(),
                );
                said.quest = Some(quest.clone());
                talk::save_lines(&talk_root, std::slice::from_ref(&said));
                let _ = events.send(vec![
                    Event::QuestEventAdded { quest, event },
                    Event::Said(Box::new(said)),
                ]);
            }
        });
        Ok(())
    }

    /// Shows `quest` as `coordinator`'s and building at once, while its worker starts
    /// (making its worktree can take a while in a big repo).
    fn show_started(&self, quest: &str, coordinator: &str) {
        let updated = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            s.quest(quest).cloned().map(|mut q| {
                if !q.coordinators.iter().any(|c| c == coordinator) {
                    q.coordinators.push(coordinator.to_string());
                }
                if q.stage < Stage::Building {
                    q.stage = Stage::Building;
                }
                q
            })
        };
        if let Some(q) = updated {
            let _ = self.events.send(vec![Event::QuestUpdated(Box::new(q))]);
        }
    }

    /// A worker of `coordinator`'s globs (with `!` for what it skips and may never change),
    /// its protected paths, and `prompt` with what it should know about its area.
    fn worker_bounds(&self, coordinator: &str, prompt: &str) -> (Vec<String>, Vec<String>, String) {
        let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        match s.coordinator(coordinator) {
            Some(c) => (
                coordinators::worker_globs(c),
                c.guards.protected.clone(),
                coordinators::worker_prompt(prompt, c),
            ),
            None => (Vec::new(), Vec::new(), prompt.to_string()),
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
            "pr" if choice == Some(0) => self.merge(project, rest)?,
            // Which coordinator takes a task none owned.
            "route" => self.route_answered(need, answer)?,
            "confirm" => self.confirm_answered(need, choice)?,
            "environment" => self.environment_answered(need, choice)?,
            "verify" => self.verify_answered(need, answer)?,
            "failed" => self.failure_answered(need, &text)?,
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

    /// Runs the merge gate for `task` in the background; its result arrives as events.
    fn merge(&self, project: &str, task: &str) -> anyhow::Result<()> {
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
                    .merge_gate(&task, &outcome, false, now()),
                Err(err) => {
                    tracing::warn!(%task, %err, "The merge gate failed");
                    Vec::new()
                }
            };
            let _ = tx.send(events);
        });
        Ok(())
    }

    /// Projects the text names that are linked but not onboarded.
    fn needs_access(&self, text: &str) -> Vec<String> {
        let lower = text.to_lowercase();
        self.index()
            .unonboarded
            .iter()
            .filter(|(name, _)| {
                let name = name.to_lowercase();
                !name.is_empty()
                    && lower
                        .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
                        .any(|w| w == name)
            })
            .map(|(name, _)| name.clone())
            .collect()
    }
}

/// Runs the finished worker `task` again, in its worktree, for each batch of the user's
/// messages it hasn't had, until none are left. One loop per worker at a time: a message
/// that comes while one runs is picked up by it.
async fn follow_ups(
    engine: Arc<CoreEngine>,
    task: String,
    backend: Arc<dyn WorkerBackend>,
    globs: Vec<String>,
) {
    static BUSY: std::sync::LazyLock<Mutex<std::collections::HashSet<String>>> =
        std::sync::LazyLock::new(Default::default);
    if !BUSY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(task.clone())
    {
        return;
    }
    loop {
        let messages = engine.store.take_worker_messages(&task).unwrap_or_default();
        if messages.is_empty() {
            break;
        }
        let record = engine
            .store
            .list_workers()
            .ok()
            .and_then(|ws| ws.into_iter().find(|w| w.task_id == task));
        // The whole task: the title is cut short.
        let task_text = engine
            .store
            .worker_prompt(&task)
            .ok()
            .flatten()
            .or_else(|| record.as_ref().map(|w| w.title.clone()))
            .unwrap_or_default();
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        drop(rx);
        let request = bellona_core::SpawnWorkerRequest {
            epic_id: None,
            domain: String::new(),
            domain_globs: globs.clone(),
            prompt: continuation_prompt(&task_text, &messages),
            base_ref: "HEAD".into(),
            command_override: None,
            use_sandbox: false,
            backend: backend.clone(),
        };
        if let Err(e) = engine.continue_worker(&task, request, tx).await {
            let _ = engine
                .store
                .append_worker_timeline(&bellona_core::WorkerTimelineRecord {
                    task_id: task.clone(),
                    domain: record.map(|w| w.coordinator_id).unwrap_or_default(),
                    backend: "bellona".into(),
                    kind: "failed".into(),
                    message: format!("Couldn't pass on your message: {e:#}"),
                });
            break;
        }
    }
    BUSY.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&task);
}

/// What a finished worker is told when the user writes to it.
fn continuation_prompt(task: &str, messages: &[String]) -> String {
    format!(
        "You worked on this task before, in this same worktree:\n\n{task}\n\nWhat you \
         changed is still here (see git status and git diff). The user wrote to you in \
         Bellona:\n\n{}\n\nPick up from where you left off.",
        messages.join("\n\n")
    )
}

/// How a timeline entry reads in the worker's history.
fn line_kind(kind: &str) -> WorkerLineKind {
    match kind {
        "started" => WorkerLineKind::Started,
        "output" => WorkerLineKind::Output,
        "progress" => WorkerLineKind::Progress,
        "checks_passed" => WorkerLineKind::ChecksPassed,
        "checks_failed" => WorkerLineKind::ChecksFailed,
        "decision_reply" => WorkerLineKind::Answer,
        "user_message" => WorkerLineKind::User,
        "completed" => WorkerLineKind::Finished,
        "failed" => WorkerLineKind::Failed,
        _ => WorkerLineKind::Note,
    }
}

impl CoreRuntime {
    /// The task id and project of `worker` under `coordinator`.
    fn find_worker(&self, coordinator: &str, worker: &str) -> Option<(String, ProjectId)> {
        let ix = self.index();
        ix.workers
            .iter()
            .find(|(_, (c, slug, _))| c == coordinator && slug == worker)
            .map(|(task, _)| task.clone())
            .zip(ix.project_of(coordinator))
    }

    /// A worker's chat: its worktree (where it works), and the line to it: what its agent
    /// said (see [`worker_chat`]), with what the user writes going to the worker.
    pub(crate) fn worker_chat(
        self: &Arc<Self>,
        coordinator: &str,
        worker: &str,
    ) -> Option<(PathBuf, chat_ui::AttachedAgent)> {
        let (task, project) = self.find_worker(coordinator, worker)?;
        let record = self
            .engine(&project)
            .ok()?
            .store
            .list_workers()
            .ok()?
            .into_iter()
            .find(|w| w.task_id == task)?;
        let placeholder = format!("Message {worker}…");
        let (runtime, coordinator, worker) =
            (self.clone(), coordinator.to_string(), worker.to_string());
        let connect: chat_ui::ConnectAgent = Arc::new(move || {
            let send: worker_chat::SendToWorker = {
                let (runtime, coordinator, worker) =
                    (runtime.clone(), coordinator.clone(), worker.clone());
                Arc::new(move |text: &str| runtime.message_worker(&coordinator, &worker, text))
            };
            let earlier =
                || worker_chat::from_history(&runtime.worker_history(&coordinator, &worker, 500));
            Ok(worker_chat::connect(&task, earlier, send))
        });
        Some((
            PathBuf::from(record.worktree_path),
            chat_ui::AttachedAgent {
                connect,
                capabilities: worker_chat::capabilities(),
                placeholder,
            },
        ))
    }
}

impl CoreRuntime {
    /// Takes a task: routed by the orchestrator, or straight to `to` when it was sent from
    /// a coordinator's chat. The conversation says where it went.
    fn dispatch_with(&self, request: DispatchRequest, to: Option<&str>) -> anyhow::Result<()> {
        use coordinators::Routed;
        let text = request.text.trim();
        if text.is_empty() {
            bail!("Say what to do first.");
        }
        // The coordinator's project, else the project the text names, else the first one.
        let project = to
            .and_then(|c| self.index().project_of(c))
            .or_else(|| self.pick_project(text))
            .ok_or_else(|| anyhow!("Onboard a project first."))?;
        let folders = self.folders(&project);
        // Changing Bellona's own setup ("make a payments coordinator for…", "set up a
        // devbox and add it to your environments") is the setup coordinator's work: the
        // orchestrator only routes it, before any folder matching.
        let setup = to.is_none() && {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            orchestrator_ui::orchestrator_core::talk::is_setup(text)
                || orchestrator_ui::orchestrator_core::coordinators::parse_request(
                    &s, &project, text, &folders,
                )
                .is_some()
        };
        if self.paused(&project) {
            bail!("Resume first: new work is paused.");
        }
        let (running, limit) = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            let running = s
                .workers()
                .filter(|(c, w)| {
                    c.project == project
                        && matches!(w.status, WorkerStatus::Running | WorkerStatus::Queued)
                })
                .count();
            let limit = usize::from(s.policy(&project).max_parallel_workers.max(1));
            (running, limit)
        };
        if running >= limit {
            bail!(
                "{running} workers are already running here, the most at once. Try again when one finishes."
            );
        }
        // Where its worker runs: the machine picked in the input, else here or the one the
        // task names ("on devbox").
        // Setup work runs here: a machine it names is what it sets up, not where.
        let place = match &request.picks.environment {
            Some(id) => self.place_by_id(&project, id)?,
            None if setup => None,
            None => self.pick_place(&project, text)?,
        };
        // Where it goes: the coordinator that owns it, a new one for the folder it's
        // about, or the user says.
        let mut notes: Vec<(&str, String)> = Vec::new();
        // "Look at all my open issues and see what can be done": discovery looks and
        // reports; the orchestrator hands out what it finds.
        let discovery =
            to.is_none() && !setup && orchestrator_ui::orchestrator_core::talk::is_discovery(text);
        // Discovery only reads and reports, so it runs here, where the user's agents are
        // signed in; the machine is for the work it hands out.
        let (place, work_place) = if discovery {
            (None, place.map(|r| r.name))
        } else {
            (place, None)
        };
        let routed = match to {
            Some(c) => Routed::To(
                c.to_string(),
                orchestrator_ui::orchestrator_core::coordinators::Reason::Direct,
            ),
            None if setup => Routed::To(
                self.setup_coordinator(&project)?,
                orchestrator_ui::orchestrator_core::coordinators::Reason::Setup,
            ),
            None if discovery => Routed::To(
                self.discovery_coordinator(&project)?,
                orchestrator_ui::orchestrator_core::coordinators::Reason::Discovery,
            ),
            None => match &place {
                Some(r) => self.route(
                    &project,
                    &orchestrator_ui::orchestrator_core::coordinators::without_environment(
                        text, &r.name,
                    ),
                    &folders,
                ),
                None => self.route(&project, text, &folders),
            },
        };
        let coordinator = match routed {
            Routed::To(id, why) => {
                notes.push(("Sent to", format!("{id}: {}", why.text())));
                Some(id)
            }
            Routed::Create(draft) => {
                let scope = draft.scope.join(", ");
                let id = self.put_coordinator(*draft)?;
                notes.push((
                    "Created coordinator",
                    format!(
                        "{id} for {scope}: no coordinator owned it. Set its guards from the map."
                    ),
                ));
                Some(id)
            }
            Routed::Ask => None,
        };
        if let Some(c) = &coordinator {
            self.check_guards(&project, c)?;
        }
        // Nothing says where: where its coordinator's workers run.
        let place = match (&place, &coordinator) {
            (None, Some(c)) if !setup && !discovery && request.picks.environment.is_none() => {
                self.coordinator_place(&project, c, text)?
            }
            _ => place,
        };
        let mut plan = coordinator
            .as_deref()
            .map(|c| self.plan_worker(&project, c))
            .transpose()?;
        if let Some(r) = &place {
            notes.push((
                "Runs on",
                format!("{} over SSH, in its clone at {}", r.name, r.repo),
            ));
            if let Some(plan) = plan.as_mut() {
                plan.remote = place.clone();
            }
        }
        // What the orchestrator says back, so the user knows where it went.
        let mut reply = match (&coordinator, notes.first()) {
            (Some(c), _) if setup => format!(
                "On it: I sent this to {c}, whose worker changes Bellona's setup with its tools. It takes a little longer than a reply because an agent starts for it; you can follow it in the live feed. Anything sensitive, like adding a machine, waits for your yes in the Inbox, and if it gets stuck it asks you there."
            ),
            (Some(c), _) if discovery => format!(
                "On it: I sent this to {c}, which looks into things and reports back without changing anything. When it's done I'll list what it found here and who I'd give each task to."
            ),
            (Some(c), Some(("Created coordinator", _))) => format!(
                "No coordinator owned this, so I made {c} for it and sent it there. I'll tell you here when its worker finishes."
            ),
            (Some(c), Some((_, why))) => format!(
                "On it: I sent this to {c} ({}). I'll tell you here when its worker finishes, and you can ask me about it any time.",
                why.split_once(": ").map_or(why.as_str(), |(_, w)| w)
            ),
            (Some(c), None) => format!("On it: I sent this to {c}."),
            (None, _) => "I'm not sure which coordinator owns this. Pick one in the Inbox, or reply with the folder it's about.".to_string(),
        };
        // Picks that go past the coordinator's rules wait for the user's yes.
        let past = coordinator
            .as_deref()
            .map(|c| self.bypasses(&project, c, &request.picks))
            .unwrap_or_default();
        if let (Some(c), false) = (&coordinator, past.is_empty()) {
            reply = format!(
                "{c} takes this, but what you picked goes past its rules: {}. Say how it runs in the Inbox and I'll start it.",
                past.join("; ")
            );
        }
        if let (Some(machine), Some(_)) = (&work_place, &coordinator) {
            reply.push_str(&format!(
                " It looks into it on this computer; the work it finds goes to {machine}."
            ));
        }
        if let (Some(r), Some(_), true) = (&place, &coordinator, past.is_empty()) {
            reply.push_str(&format!(
                " Its worker runs on {} over SSH, in the clone at {}; its changes come back here for review.",
                r.name, r.repo
            ));
        }
        let mut prompt = text.to_string();
        for a in &request.attachments {
            prompt.push_str("\n\n");
            prompt.push_str(a);
        }
        let engine = self.engine(&project)?;
        let epic = engine.dispatch_epic(&prompt)?.to_string();
        // The quest keeps the user's words; the worker is told how to report.
        if discovery {
            prompt = orchestrator_ui::orchestrator_core::talk::discovery_brief(&prompt);
            if let Some(machine) = &work_place {
                prompt.push_str(&format!(
                    "\n\nThe user wants the work done on {machine}: end each task line with \
                     ` on {machine}`."
                ));
            }
        } else if setup {
            prompt = orchestrator_ui::orchestrator_core::talk::setup_brief(&prompt);
        }
        let quest = quest_id(&project, &epic);
        self.index()
            .quests
            .insert(quest.clone(), (project.clone(), epic.clone()));
        let at = now();
        let mut q = new_quest(&quest, &project, text, at);
        q.source_kind = request.source_kind;
        let mut events = vec![Event::QuestUpdated(Box::new(q))];
        // A held task's Inbox item, which the routing agent then tries to answer.
        let mut held_need: Option<NeedId> = None;
        for (verb, note) in notes {
            events.push(Event::QuestEventAdded {
                quest: quest.clone(),
                event: save_note(&engine.store, &epic, verb, &note, None, at),
            });
        }
        match (&coordinator, plan) {
            (Some(c), Some(_)) => {
                self.start_with_picks(
                    &project,
                    c,
                    &Held {
                        prompt: prompt.clone(),
                        epic: epic.clone(),
                        quest: quest.clone(),
                        picks: request.picks.clone(),
                        remote: place.clone(),
                    },
                    false,
                )?;
            }
            // Nothing says where it goes: held until the user picks in the Inbox.
            _ => {
                let _ = engine.store.record_epic_event(&epic, NEEDS_ROUTE, "{}");
                events.push(Event::QuestEventAdded {
                    quest: quest.clone(),
                    event: save_note(
                        &engine.store,
                        &epic,
                        "Waiting for you",
                        "No coordinator owns this task. Pick one in the Inbox, or reply with a folder.",
                        None,
                        at,
                    ),
                });
                let (mut need, choices, matched) = {
                    let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
                    coordinators::route_need(&s, &project, &quest, text, at)
                };
                // A folder the task names by a word: offered, not assumed.
                if let Some(glob) =
                    orchestrator_ui::orchestrator_core::coordinators::named_folder(text, &folders)
                {
                    need.options.push(format!(
                        "{}{}",
                        coordinators::NEW_FOR_FOLDER,
                        glob.trim_end_matches("/**")
                    ));
                }
                self.index().routing.insert(
                    need.id.clone(),
                    coordinators::Pending {
                        prompt: prompt.clone(),
                        epic: epic.clone(),
                        quest: quest.clone(),
                        choices,
                        matched,
                        remote: place.clone(),
                        picks: request.picks.clone(),
                        agent_pick: None,
                        proposal: None,
                    },
                );
                held_need = Some(need.id.clone());
                events.push(Event::NeedRaised(Box::new(need)));
            }
        }
        let at_now = now();
        let mut answer = talk::orchestrator_line(Some(&project), reply, at_now);
        answer.quest = Some(quest.clone());
        let mut said = talk::user_line(Some(&project), text, at_now);
        if let Some(c) = to {
            if past.is_empty() {
                answer.text = "On it. I'm starting a worker for this; you'll see what it finds here and in the quest.".to_string();
            }
            answer.coordinator = Some(c.to_string());
            said.coordinator = Some(c.to_string());
        }
        self.say(Some(&project), vec![said, answer]);
        let coordinator = coordinator.unwrap_or_default();
        for name in self.needs_access(text) {
            events.push(Event::NeedRaised(Box::new(access_need(
                &project,
                &coordinator,
                &quest,
                &name,
                "Linked to this orchestrator but not onboarded.",
                at,
            ))));
        }
        self.send(events);
        // No coordinator clearly owns it: an agent reads the coordinators and picks one,
        // or proposes a new one, while the Inbox item waits.
        if let Some(need) = held_need {
            self.route_by_agent(&project, &need, text);
        }
        Ok(())
    }
}

impl Runtime for CoreRuntime {
    fn message_worker(&self, coordinator: &str, worker: &str, text: &str) -> anyhow::Result<()> {
        let text = text.trim();
        if text.is_empty() {
            bail!("Write something first.");
        }
        let (task, project) = self
            .find_worker(coordinator, worker)
            .ok_or_else(|| anyhow!("That worker is gone."))?;
        let engine = self.engine(&project)?;
        // Running: it gets the message when its turn ends. Finished: it runs again.
        let live = bellona_core::orphans::is_live(&task);
        let rerun = if live {
            None
        } else {
            let record = engine
                .store
                .list_workers()?
                .into_iter()
                .find(|w| w.task_id == task)
                .ok_or_else(|| anyhow!("That worker is gone."))?;
            if !Path::new(&record.worktree_path).is_dir() {
                bail!(
                    "{worker}'s worktree is gone (merged or cleaned up), so it can't pick this up."
                );
            }
            if self.paused(&project) {
                bail!("This project is paused. Resume it to message its workers.");
            }
            let tokio = self
                .tokio
                .ok_or_else(|| anyhow!("The background runtime isn't running."))?;
            Some((self.plan_worker(&project, coordinator)?, tokio))
        };
        engine.store.queue_worker_message(&task, text)?;
        engine
            .store
            .append_worker_timeline(&bellona_core::WorkerTimelineRecord {
                task_id: task.clone(),
                domain: coordinator.to_string(),
                backend: "user".into(),
                kind: "user_message".into(),
                message: text.to_string(),
            })?;
        if let Some((mut plan, tokio)) = rerun {
            let (globs, protected, _) = self.worker_bounds(coordinator, "");
            if let Some(p) = self
                .picked_tasks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&task)
                .cloned()
            {
                plan.options = p.options;
                plan.approval = p.approval;
            }
            let backend: Arc<dyn WorkerBackend> = Arc::new(worker::AgentWorker {
                options: plan.options,
                store: plan.root.join(".bellona").join("bellona.db"),
                globs: globs.clone(),
                protected,
                mcp: self.worker_socket(&project, &engine),
                remote: self
                    .remote_tasks
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&task)
                    .cloned(),
                approval: plan.approval,
            });
            tokio.spawn(follow_ups(engine, task, backend, globs));
        }
        Ok(())
    }

    fn worker_history(&self, coordinator: &str, worker: &str, limit: usize) -> Vec<WorkerLine> {
        let Some((task, project)) = self.find_worker(coordinator, worker) else {
            return Vec::new();
        };
        let Ok(engine) = self.engine(&project) else {
            return Vec::new();
        };
        engine
            .store
            .worker_history(&task, limit)
            .unwrap_or_default()
            .into_iter()
            // A discovery report, kept whole for the orchestrator; its lines are already here.
            .filter(|(_, e)| e.kind != "reply")
            .map(|(at, e)| WorkerLine {
                at,
                kind: line_kind(&e.kind),
                text: e.message,
            })
            .collect()
    }

    fn ask(&self, request: DispatchRequest) -> anyhow::Result<()> {
        self.ask_question(request, None)
    }

    fn ask_coordinator(&self, coordinator: &str, request: DispatchRequest) -> anyhow::Result<()> {
        self.ask_question(request, Some(coordinator))
    }

    fn dispatch_to(&self, coordinator: &str, request: DispatchRequest) -> anyhow::Result<()> {
        self.dispatch_with(request, Some(coordinator))
    }

    fn dispatch(&self, request: DispatchRequest) -> anyhow::Result<()> {
        self.dispatch_with(request, None)
    }

    fn add_environment(
        &self,
        draft: orchestrator_ui::orchestrator_core::agent::EnvironmentDraft,
    ) -> anyhow::Result<String> {
        let taken = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            s.environments
                .iter()
                .any(|e| e.name.eq_ignore_ascii_case(&draft.name))
        };
        if taken {
            bail!(
                "There's already an environment called {}. Pick another name.",
                draft.name
            );
        }
        let project = self
            .pick_project("")
            .ok_or_else(|| anyhow!("Onboard a project first."))?;
        let at = now();
        let target = match draft.user.as_str() {
            "" => draft.host.clone(),
            user => format!("{user}@{}", draft.host),
        };
        let mut need = base_need(
            format!("environment:{}", uuid::Uuid::new_v4()),
            NeedKind::Approval,
            &project,
            "",
            "",
            format!(
                "Add {} ({target}, port {}) to your environments, so workers can run there?",
                draft.name, draft.port
            ),
            vec!["Add it".into(), "Don't add it".into()],
            at,
        );
        need.asker.coordinator = "setup".into();
        need.why.text =
            Some("A setup worker asked for it. Workers you send there run over SSH as you.".into());
        self.index().adding.insert(need.id.clone(), draft.clone());
        self.send([Event::NeedRaised(Box::new(need))]);
        Ok(format!(
            "Asked the user to confirm adding {} in their Inbox. It isn't added until they say yes; tell them it's waiting there and end your turn.",
            draft.name
        ))
    }

    fn save_coordinator(
        &self,
        draft: orchestrator_ui::orchestrator_core::coordinators::CoordinatorDraft,
    ) -> anyhow::Result<CoordinatorId> {
        self.put_coordinator(draft)
    }

    fn answer(&self, need: &str, answer: NeedAnswer, remember: bool) -> anyhow::Result<()> {
        let item = self.need(need)?;
        self.act(&item, &answer, remember)?;
        self.send([Event::NeedAnswered {
            need: need.into(),
            answer,
        }]);
        Ok(())
    }

    fn snooze(&self, need: &str, until: UnixSecs) -> anyhow::Result<()> {
        self.need(need)?;
        self.send([Event::NeedSnoozed {
            need: need.into(),
            until,
        }]);
        Ok(())
    }

    fn delegate(&self, need: &str) -> anyhow::Result<()> {
        self.need(need)?;
        self.send([Event::NeedDelegated { need: need.into() }]);
        // A task left to the orchestrator goes to its best guess now.
        if need.starts_with("route:") {
            self.route_overdue(now(), None);
        }
        Ok(())
    }

    fn reopen(&self, need: &str) -> anyhow::Result<()> {
        let item = self.need(need)?;
        // An answer the engine already acted on can't be taken back.
        if item.state == NeedState::Answered
            && matches!(
                item.kind,
                NeedKind::Question | NeedKind::Approval | NeedKind::Sandbox | NeedKind::Conflict
            )
        {
            bail!("The agent already has that answer.");
        }
        // Undoing a level-up takes back the rule its answer saved.
        if item.kind == NeedKind::Level
            && let Some(rule) = orchestrator_ui::orchestrator_core::levels::rule_id(&item)
        {
            let _ = self.drop_rule(&item.asker.project, &rule);
        }
        self.send([Event::NeedReopened { need: need.into() }]);
        Ok(())
    }

    fn pause(&self, scope: PauseScope) -> anyhow::Result<()> {
        self.send([match scope {
            PauseScope::Workspace(mode) => Event::WorkspacePaused(Some(mode)),
            PauseScope::Project(project) => Event::ProjectPaused {
                project,
                paused: true,
            },
            PauseScope::Quest(quest) => Event::QuestPaused {
                quest,
                paused: true,
            },
        }]);
        Ok(())
    }

    fn resume(&self, scope: PauseScope) -> anyhow::Result<()> {
        self.send([match scope {
            PauseScope::Workspace(_) => Event::WorkspacePaused(None),
            PauseScope::Project(project) => Event::ProjectPaused {
                project,
                paused: false,
            },
            PauseScope::Quest(quest) => Event::QuestPaused {
                quest,
                paused: false,
            },
        }]);
        Ok(())
    }

    fn save_rule(&self, rule: Rule) -> anyhow::Result<()> {
        self.put_rule(rule)
    }

    fn remove_rule(&self, project: &str, rule: &str) -> anyhow::Result<()> {
        self.drop_rule(project, rule)
    }

    fn set_policy(&self, policy: ProjectPolicy) -> anyhow::Result<()> {
        self.put_policy(policy)
    }

    fn quest_command(&self, quest: &str, command: QuestCommand) -> anyhow::Result<()> {
        let (project, epic) = self
            .index()
            .quests
            .get(quest)
            .cloned()
            .ok_or_else(|| anyhow!("That quest is gone."))?;
        let mut q = self
            .snapshot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .quest(quest)
            .cloned()
            .ok_or_else(|| anyhow!("That quest is gone."))?;
        let verb = match command {
            QuestCommand::Cancel => {
                let engine = self.engine(&project)?;
                let branch = engine
                    .store
                    .list_epics()?
                    .into_iter()
                    .find(|e| e.epic_id == epic)
                    .map(|e| e.branch_name)
                    .unwrap_or_else(|| engine.active_epic_branch.clone());
                engine
                    .store
                    .upsert_epic(&epic, &q.title, &branch, "cancelled")?;
                for w in engine
                    .store
                    .list_workers()?
                    .iter()
                    .filter(|w| w.epic_id == epic && !record_status(w).is_finished())
                {
                    worker::stop(&w.task_id);
                    engine
                        .store
                        .update_worker_status(&w.task_id, "terminated", false)?;
                }
                q.side = Some(SideState::Cancelled);
                q.stage = Stage::Closed;
                "Cancelled"
            }
            QuestCommand::Close => {
                let engine = self.engine(&project)?;
                let branch = engine
                    .store
                    .list_epics()?
                    .into_iter()
                    .find(|e| e.epic_id == epic)
                    .map(|e| e.branch_name)
                    .unwrap_or_else(|| engine.active_epic_branch.clone());
                engine.store.upsert_epic(&epic, &q.title, &branch, CLOSED)?;
                q.stage = Stage::Closed;
                "Closed"
            }
            QuestCommand::Reprioritize { .. } => "Reprioritized",
            QuestCommand::Reassign { .. } => {
                bail!("Bellona can't move a quest between coordinators yet.")
            }
        };
        q.events.insert(
            0,
            QuestEvent {
                id: format!("{quest}-{}-{}", verb.to_lowercase(), now()),
                at: now(),
                kind: EventKind::Decision,
                verb: verb.into(),
                text: if verb == "Cancelled" {
                    "workers stopped".into()
                } else if verb == "Closed" {
                    "nothing more to do".into()
                } else {
                    q.title.clone()
                },
                by: Actor::user(),
            },
        );
        self.send([Event::QuestUpdated(Box::new(q))]);
        Ok(())
    }
}

/// Linked workspaces (multi-project root config) that aren't onboarded projects.
pub(crate) fn unonboarded(onboarded: &[ProjectRef]) -> Vec<(String, PathBuf)> {
    RootOrchestratorConfig::load()
        .linked_workspaces
        .into_iter()
        .filter(|w| !onboarded.iter().any(|p| p.root == w.repo_root))
        .map(|w| (w.name, w.repo_root))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn index() -> Index {
        let mut ix = Index::default();
        ix.projects.insert(
            "p1".into(),
            ProjectRef {
                id: "p1".into(),
                name: "web".into(),
                root: PathBuf::from("/nowhere/web"),
                saved_domains: Vec::new(),
                account: Some(("acct".into(), "codex".into())),
                ..Default::default()
            },
        );
        ix.coordinators
            .insert("auth".into(), ("p1".into(), "auth".into(), "Auth".into()));
        ix.coordinators.insert(
            "billing".into(),
            ("p1".into(), "billing".into(), "Billing Service".into()),
        );
        ix
    }

    #[test]
    fn resolves_domains_by_id_name_and_custom() {
        let ix = index();
        assert_eq!(ix.coordinator(Some("p1"), "auth").as_deref(), Some("auth"));
        assert_eq!(
            ix.coordinator(Some("p1"), "billing_service").as_deref(),
            Some("billing")
        );
        assert_eq!(
            ix.coordinator(None, &domain_key(&Domain::Custom("Auth".into())))
                .as_deref(),
            Some("auth")
        );
        assert_eq!(ix.coordinator(Some("p1"), "ios"), None);
    }

    #[test]
    fn converts_hierarchy_events() {
        let mut ix = index();
        let task = Uuid::new_v4();
        let spawned = ix.convert(
            "p1",
            &HierarchyEvent::WorkerSpawned {
                task_id: task,
                domain: Domain::Custom("auth".into()),
                worktree_path: "/wt".into(),
                model: "gpt-5-codex".into(),
            },
            100,
        );
        let [
            Event::WorkerUpdated {
                coordinator,
                worker,
            },
        ] = spawned.as_slice()
        else {
            panic!("{spawned:?}");
        };
        assert_eq!(coordinator, "auth");
        assert_eq!(worker.agent, "codex");
        assert_eq!(worker.quest.as_deref(), Some("p1:epic-cow-worktrees"));

        let status = ix.convert(
            "p1",
            &HierarchyEvent::WorkerStatusChanged {
                task_id: task,
                status: CoreStatus::WaitingDecision,
            },
            101,
        );
        assert!(matches!(
            status.as_slice(),
            [Event::WorkerStatusChanged {
                status: WorkerStatus::WaitingDecision,
                ..
            }]
        ));

        // Its reports: progress on its card, checks on its card and in the quest's feed.
        let progress = ix.convert(
            "p1",
            &HierarchyEvent::WorkerReported {
                task_id: task,
                summary: "Token refresh wired".into(),
                passed: None,
            },
            102,
        );
        assert!(matches!(
            progress.as_slice(),
            [Event::WorkerReported { progress: Some(p), checks: None, at: 102, .. }]
                if p == "Token refresh wired"
        ));
        let checks = ix.convert(
            "p1",
            &HierarchyEvent::WorkerReported {
                task_id: task,
                summary: "cargo test: 3 failed".into(),
                passed: Some(false),
            },
            103,
        );
        let [
            Event::WorkerReported {
                progress: None,
                checks: Some(c),
                ..
            },
            Event::QuestEventAdded { quest, event },
        ] = checks.as_slice()
        else {
            panic!("{checks:?}");
        };
        assert!(!c.passed);
        assert_eq!(quest, "p1:epic-cow-worktrees");
        assert_eq!(event.verb, "Checks failed");
        assert!(event.text.ends_with("cargo test: 3 failed"));

        let gate = ix.convert(
            "p1",
            &HierarchyEvent::DecisionGateRaised {
                gate_id: "g1".into(),
                task_id: task,
                domain: "Auth".into(),
                question: "Keep the old token?".into(),
                options: vec!["Keep".into(), "Rotate".into()],
            },
            102,
        );
        let [Event::NeedRaised(need)] = gate.as_slice() else {
            panic!("{gate:?}");
        };
        assert_eq!(need.id, "gate:g1");
        assert_eq!(need.kind, NeedKind::Question);
        assert_eq!(need.coordinator, "auth");
        assert_eq!(
            need.asker.worker.as_deref(),
            Some(short(&task.to_string()).as_str())
        );

        // A dependency on a domain nobody here owns asks for access.
        let dep = ix.convert(
            "p1",
            &HierarchyEvent::DependencyRequest {
                from_task: task,
                from_domain: Domain::Custom("auth".into()),
                target_domain: Domain::Custom("mobile".into()),
                reason: "needs the login screen".into(),
            },
            103,
        );
        let [Event::NeedRaised(need)] = dep.as_slice() else {
            panic!("{dep:?}");
        };
        assert_eq!(need.kind, NeedKind::Access);
        assert!(need.question.contains("mobile"));

        // Between known coordinators it's a contract on the quest.
        let dep = ix.convert(
            "p1",
            &HierarchyEvent::DependencyRequest {
                from_task: task,
                from_domain: Domain::Custom("auth".into()),
                target_domain: Domain::Custom("billing".into()),
                reason: "invoice ids".into(),
            },
            104,
        );
        assert!(matches!(
            dep.as_slice(),
            [Event::QuestEventAdded {
                event: QuestEvent {
                    kind: EventKind::Contract,
                    ..
                },
                ..
            }]
        ));
    }

    #[test]
    fn budget_merge_gate_and_usage_sources() {
        let mut ix = index();
        ix.workers
            .insert("t1".into(), ("auth".into(), "w1".into(), "p1:e1".into()));
        let budget = ix.budget(
            "p1",
            &BudgetCheckOutcome::Exceeded {
                spent_usd: 12.0,
                limit_usd: 10.0,
                paused_workers: vec!["t1".into()],
            },
            5,
        );
        let [Event::NeedRaised(need)] = budget.as_slice() else {
            panic!("{budget:?}");
        };
        assert_eq!(
            (need.kind, need.blocked.clone()),
            (NeedKind::Budget, vec!["w1".to_string()])
        );
        assert!(need.options[0].contains("$15"));

        let clean = MergeGateOutcome {
            merged: false,
            conflicting_files: Vec::new(),
            tree_oid: None,
            review_findings: Vec::new(),
        };
        let pr = ix.merge_gate("t1", &clean, true, 6);
        assert!(matches!(pr.as_slice(), [Event::NeedRaised(n)] if n.kind == NeedKind::Pr));
        assert!(ix.merge_gate("t1", &clean, false, 6).is_empty());
        let conflict = MergeGateOutcome {
            conflicting_files: vec!["src/a.rs".into()],
            ..clean.clone()
        };
        let events = ix.merge_gate("t1", &conflict, true, 7);
        assert!(
            matches!(events.as_slice(), [Event::NeedRaised(n)] if n.kind == NeedKind::Conflict)
        );
        assert_eq!(
            ix.conflicts.get("conflict:t1").map(String::as_str),
            Some("t1")
        );
        let merged = MergeGateOutcome {
            merged: true,
            ..clean
        };
        assert!(
            ix.merge_gate("t1", &merged, true, 8)
                .iter()
                .any(|e| matches!(
                    e,
                    Event::QuestEventAdded {
                        event: QuestEvent {
                            kind: EventKind::Merged,
                            ..
                        },
                        ..
                    }
                ))
        );

        let account = AgentAccount {
            id: "a1".into(),
            agent: "claude".into(),
            label: "Claude Code".into(),
            window_pct: 0,
            window_hours: 5,
            resets_at: 0,
        };
        let low = usage_events(
            &account,
            &serde_json::json!({"utilization": 0.42, "resetsAt": 4000}),
            1000,
        );
        assert!(matches!(
            low.as_slice(),
            [Event::AccountUsage {
                window_pct: 42,
                resets_at: 4000,
                ..
            }]
        ));
        let high = usage_events(
            &account,
            &serde_json::json!({"status": "rejected", "resetsAt": 4_000_000_000_000u64}),
            1000,
        );
        assert!(matches!(high.as_slice(), [
            Event::AccountUsage { window_pct: 100, resets_at: 4_000_000_000, .. },
            Event::NeedRaised(n),
        ] if n.kind == NeedKind::Limit));
        assert!(usage_events(&account, &serde_json::json!({}), 1000).is_empty());
    }

    #[test]
    fn merge_rules_and_agent_ids() {
        let rule = Rule {
            id: "r".into(),
            project: "p1".into(),
            section: RuleSection::Merge,
            sentence: String::new(),
            when: "CI is green".into(),
            then: "merge it".into(),
            enabled: true,
            last_fired_at: None,
            fired_this_week: 0,
        };
        assert!(!asks_before_merge(std::slice::from_ref(&rule), "p1"));
        assert!(asks_before_merge(std::slice::from_ref(&rule), "p2"));
        assert!(asks_before_merge(&[], "p1"));
        assert_eq!(agent_id("/opt/bin/claude"), "claude");
        assert_eq!(agent_id("agy"), "gemini");
        assert_eq!(agent_id("codex-acp"), "codex");
    }

    #[test]
    fn dispatch_goes_to_the_coordinator_it_names() {
        let mut s = Snapshot::default();
        for (id, title, project) in [
            ("api", "API", "p1"),
            ("web", "Web app", "p1"),
            ("api-2", "API", "p2"),
        ] {
            s.coordinators.push(Coordinator {
                id: id.into(),
                title: title.into(),
                project: project.into(),
                ..Default::default()
            });
        }
        use orchestrator_ui::orchestrator_core::coordinators::{Route, route};
        let pick = |text| match route(&s, "p1", text, &[]) {
            Route::To(c, _) => Some(c.id.as_str()),
            _ => None,
        };
        assert_eq!(pick("Fix the login form in the web app"), Some("web"));
        assert_eq!(pick("web: fix the login form"), Some("web"));
        assert_eq!(pick("Add rate limits to the API"), Some("api"));
        // "rapid" isn't "api": nothing says where it goes, so the user is asked.
        assert_eq!(
            route(&s, "p1", "Make the rapid tests faster", &[]),
            Route::Ask
        );
        // A project without coordinators gets one for all of it.
        assert!(matches!(route(&s, "p3", "anything", &[]), Route::Create(_)));
    }

    #[test]
    fn dispatch_starts_a_worker_and_reports_one_that_cant_start() {
        let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        // Not a git repository: the worktree fails before any agent runs.
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "api".into(),
                name: "API".into(),
                glob_scope: "api/**".into(),
                source: "saved".into(),
            }],
            ..Default::default()
        };
        let agent = AccountRef {
            id: "acct".into(),
            agent: "claude".into(),
            label: "Claude Code".into(),
            run: Ok(chat_ui::chat_core::AgentOptions::default()),
        };
        // With no agent for the project, nothing can start.
        let (s, ix) = load(
            std::slice::from_ref(&project),
            std::slice::from_ref(&agent),
            Vec::new(),
            50,
        );
        let lonely = CoreRuntime::new(
            Arc::new(RwLock::new(s)),
            ix,
            tokio::sync::mpsc::unbounded_channel().0,
            Some(Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()))),
        );
        let ask = |text: &str| DispatchRequest {
            text: text.into(),
            attachments: Vec::new(),
            source_kind: SourceKind::Text,
            picks: Default::default(),
        };
        assert!(
            lonely
                .dispatch(ask("Add rate limits to the API"))
                .unwrap_err()
                .to_string()
                .contains("default agent")
        );

        let mut project = project;
        project.account = Some(("acct".into(), "claude".into()));
        let (s, ix) = load(&[project], &[agent], Vec::new(), 50);
        let shared = Arc::new(RwLock::new(s));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let tokio: &'static tokio::runtime::Runtime =
            Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
        let rt = CoreRuntime::new(shared.clone(), ix, tx, Some(tokio));
        rt.dispatch(ask("Add rate limits to the API")).unwrap();
        let quest = shared.read().unwrap().quests[0].id.clone();

        let events = tokio.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    let batch = rx.recv().await.unwrap();
                    if batch
                        .iter()
                        .any(|e| matches!(e, Event::QuestEventAdded { .. }))
                    {
                        return batch;
                    }
                }
            })
            .await
            .expect("the failed start is reported")
        });
        let Some(Event::QuestEventAdded { quest: q, event }) = events
            .into_iter()
            .find(|e| matches!(e, Event::QuestEventAdded { .. }))
        else {
            unreachable!()
        };
        assert_eq!(q, quest);
        assert_eq!(event.verb, "Couldn't start a worker");
        assert_eq!(event.by.id.as_deref(), Some("api"));

        // At the limit, nothing more starts.
        {
            let mut s = shared.write().unwrap();
            let policy = ProjectPolicy {
                project: "p1".into(),
                max_parallel_workers: 1,
                ..Default::default()
            };
            s.policies = vec![policy];
            s.coordinators[0].workers.push(Worker {
                slug: "w1".into(),
                agent: "claude".into(),
                model: None,
                status: WorkerStatus::Running,
                ctx_pct: 0,
                worktree: None,
                disk_bytes: 0,
                quest: None,
                last_activity_at: None,
                spend_usd: 0.0,
                progress: None,
                checks: None,
            });
        }
        let err = rt.dispatch(ask("One more")).unwrap_err();
        assert!(err.to_string().contains("already running"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_quest_with_nothing_to_merge_closes_itself() {
        let worker = |slug: &str, quest: &str| Worker {
            slug: slug.into(),
            agent: "claude".into(),
            model: None,
            status: WorkerStatus::Completed,
            ctx_pct: 0,
            worktree: None,
            disk_bytes: 0,
            quest: Some(quest.into()),
            last_activity_at: None,
            spend_usd: 0.0,
            progress: None,
            checks: None,
        };
        let mut s = Snapshot::default();
        s.coordinators.push(Coordinator {
            id: "web".into(),
            project: "p1".into(),
            workers: vec![
                worker("asked", "q-asked"),
                worker("changed", "q-changed"),
                worker("waiting", "q-waiting"),
            ],
            ..Default::default()
        });
        for id in ["q-asked", "q-changed", "q-waiting"] {
            let mut q = new_quest(id, "p1", id, 10);
            q.stage = Stage::Review;
            s.quests.push(q);
        }
        let unchanged: std::collections::HashSet<String> =
            ["asked", "waiting"].map(String::from).into();
        let needs = vec![access_need(
            "p1",
            "web",
            "q-waiting",
            "billing",
            "Not onboarded.",
            10,
        )];
        close_finished(&mut s, "p1", &unchanged, &needs);
        let stage = |id: &str| s.quest(id).unwrap().stage;
        // Answered and changed nothing: done.
        assert_eq!(stage("q-asked"), Stage::Closed);
        // Changes to merge, or a question for the user: still open.
        assert_eq!(stage("q-changed"), Stage::Review);
        assert_eq!(stage("q-waiting"), Stage::Review);
        let open = orchestrator_ui::orchestrator_core::recap::recap(&s, 20, 0).still_open;
        assert!(open.iter().all(|i| i.quest != "q-asked"));
        assert!(
            open.iter()
                .any(|i| i.quest == "q-changed" && i.stage == "Review")
        );
    }

    #[test]
    fn input_picks_past_a_coordinators_rules_wait_for_a_yes() {
        let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "web".into(),
                name: "Web".into(),
                glob_scope: "web/**".into(),
                source: "saved".into(),
            }],
            account: Some(("acct".into(), "claude".into())),
            ..Default::default()
        };
        let account = |id: &str, agent: &str, label: &str| AccountRef {
            id: id.into(),
            agent: agent.into(),
            label: label.into(),
            run: Ok(chat_ui::chat_core::AgentOptions {
                name: Some(label.into()),
                ..Default::default()
            }),
        };
        let (s, ix) = load(
            &[project],
            &[
                account("acct", "claude", "Claude Code"),
                account("cx", "codex", "Codex CLI"),
            ],
            Vec::new(),
            50,
        );
        let shared = Arc::new(RwLock::new(s));
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = CoreRuntime::new(shared.clone(), ix, tx, None);
        let web = {
            let s = shared.read().unwrap();
            let c = s.coordinators.iter().find(|c| c.title == "Web").unwrap();
            assert!(c.autonomy < Autonomy::FullAccess);
            c.id.clone()
        };

        // Nothing picked, or less than it may do: nothing to confirm.
        assert!(rt.bypasses("p1", &web, &TaskPicks::default()).is_empty());
        let plan_only = TaskPicks {
            mode: Some(Autonomy::ReadOnlyPlan),
            ..Default::default()
        };
        assert!(rt.bypasses("p1", &web, &plan_only).is_empty());
        // More than it may do, or another agent than the one it always runs: asked.
        let full = TaskPicks {
            mode: Some(Autonomy::FullAccess),
            ..Default::default()
        };
        let past = rt.bypasses("p1", &web, &full);
        assert!(past[0].contains("you picked full access"), "{past:?}");
        let codex = TaskPicks {
            agent: Some("codex".into()),
            model: Some("gpt-5".into()),
            effort: Some("high".into()),
            ..Default::default()
        };
        assert!(rt.bypasses("p1", &web, &codex).is_empty());
        shared
            .write()
            .unwrap()
            .coordinators
            .iter_mut()
            .find(|c| c.id == web)
            .unwrap()
            .guards
            .agent = Some("claude".into());
        let past = rt.bypasses("p1", &web, &codex);
        assert!(past[0].contains("always runs claude"), "{past:?}");

        // The worker runs what was picked.
        let mut plan = rt.plan_worker("p1", &web).unwrap();
        assert_eq!(plan.options.name.as_deref(), Some("Claude Code"));
        rt.apply_picks("p1", &mut plan, &codex).unwrap();
        rt.apply_picks("p1", &mut plan, &full).unwrap();
        assert_eq!(plan.options.name.as_deref(), Some("Codex CLI"));
        assert_eq!(plan.options.model.as_deref(), Some("gpt-5"));
        assert_eq!(plan.options.effort.as_deref(), Some("high"));
        assert_eq!(plan.approval, Some(bellona_core::ApprovalMode::FullAccess));
        let gone = TaskPicks {
            agent: Some("agy".into()),
            ..Default::default()
        };
        assert!(rt.apply_picks("p1", &mut plan, &gone).is_err());

        // Past a rule: held behind an Inbox item, not started.
        let held = Held {
            prompt: "Fix the form".into(),
            epic: "e1".into(),
            quest: "p1:e1".into(),
            picks: full,
            remote: None,
        };
        assert!(rt.start_with_picks("p1", &web, &held, false).unwrap());
        assert!(rt.index().confirming.contains_key("confirm:p1:e1"));
        let need = rt.need("confirm:p1:e1").unwrap();
        assert_eq!(need.options.len(), 3);
        assert!(need.question.contains("full access"), "{}", need.question);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_task_that_names_an_ssh_machine_runs_there() {
        use bellona_core::settings::{BellonaSettings, EnvironmentEntry, EnvironmentKind};
        let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            ..Default::default()
        };
        let (s, ix) = load(&[project], &[], Vec::new(), 50);
        let shared = Arc::new(RwLock::new(s));
        let rt = CoreRuntime::new(
            shared.clone(),
            ix,
            tokio::sync::mpsc::unbounded_channel().0,
            None,
        );
        let ssh = |name: &str, user: &str| EnvironmentEntry {
            id: Uuid::new_v4(),
            name: name.into(),
            kind: EnvironmentKind::Ssh {
                host: format!("{name}.lan"),
                user: user.into(),
                port: 22,
                identity_file: None,
            },
            icon: None,
            icon_color: None,
        };
        let mut settings = BellonaSettings {
            environments: vec![EnvironmentEntry::local_default(), ssh("devbox", "me")],
            ..Default::default()
        };
        rt.set_environments(&settings);
        assert_eq!(shared.read().unwrap().environments.len(), 2);

        assert_eq!(rt.pick_place("p1", "Fix the login form").unwrap(), None);
        let r = rt
            .pick_place("p1", "Run the whole e2e suite on devbox")
            .unwrap()
            .unwrap();
        assert_eq!(
            (r.name.as_str(), r.target.as_str()),
            ("devbox", "me@devbox.lan")
        );
        assert_eq!(r.repo, chat_ui::chat_core::env::tildify(&dir));
        assert!(rt.pick_place("p1", "do it over ssh").unwrap().is_some());

        settings.environments.push(ssh("gpu", ""));
        rt.set_environments(&settings);
        let e = rt
            .pick_place("p1", "do it over ssh")
            .unwrap_err()
            .to_string();
        assert!(e.contains("\"on devbox\" or \"on gpu\""), "{e}");
        let e = rt
            .pick_place("p1", "run it in the cloud")
            .unwrap_err()
            .to_string();
        assert!(e.contains("No cloud environment"), "{e}");

        // A coordinator whose workers run on devbox: tasks that don't say where go there,
        // and one that names a machine goes where it says.
        use orchestrator_ui::orchestrator_core::coordinators::CoordinatorDraft;
        let id = rt
            .put_coordinator(CoordinatorDraft {
                project: "p1".into(),
                title: "SSO".into(),
                guards: Guards {
                    keywords: vec!["sso".into()],
                    environment: Some("DevBox".into()),
                    ..Default::default()
                },
                ..Default::default()
            })
            .unwrap();
        let saved = bellona_core::ProjectConfig::load(&dir).unwrap();
        let spec = saved.coordinators.iter().find(|c| c.id == id).unwrap();
        assert_eq!(spec.environment.as_deref(), Some("devbox"));
        let r = rt
            .coordinator_place("p1", &id, "Fix the SAML login")
            .unwrap()
            .unwrap();
        assert_eq!(r.name, "devbox");
        assert_eq!(
            rt.coordinator_place("p1", &id, "Fix the SAML login on gpu")
                .unwrap(),
            None
        );
        // A machine that isn't set up: refused when saved, and explained if it goes away.
        let e = rt
            .put_coordinator(CoordinatorDraft {
                project: "p1".into(),
                title: "Mobile".into(),
                guards: Guards {
                    keywords: vec!["ios".into()],
                    environment: Some("phone-box".into()),
                    ..Default::default()
                },
                ..Default::default()
            })
            .unwrap_err()
            .to_string();
        assert!(e.contains("no environment called phone-box"), "{e}");
        settings.environments.retain(|e| e.name != "devbox");
        rt.set_environments(&settings);
        let e = rt
            .coordinator_place("p1", &id, "Fix the SAML login")
            .unwrap_err()
            .to_string();
        assert!(e.contains("isn't in your environments any more"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discovery_looks_on_this_computer_and_sends_the_work_to_the_named_machine() {
        use bellona_core::settings::{BellonaSettings, EnvironmentEntry, EnvironmentKind};
        let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "api".into(),
                name: "API".into(),
                glob_scope: "api/**".into(),
                source: "saved".into(),
            }],
            account: Some(("acct".into(), "claude".into())),
            ..Default::default()
        };
        let agent = AccountRef {
            id: "acct".into(),
            agent: "claude".into(),
            label: "Claude Code".into(),
            run: Ok(chat_ui::chat_core::AgentOptions::default()),
        };
        let (s, ix) = load(&[project], &[agent], Vec::new(), 50);
        let rt = CoreRuntime::new(
            Arc::new(RwLock::new(s)),
            ix,
            tokio::sync::mpsc::unbounded_channel().0,
            Some(Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()))),
        );
        rt.set_environments(&BellonaSettings {
            environments: vec![
                EnvironmentEntry::local_default(),
                EnvironmentEntry {
                    id: Uuid::new_v4(),
                    name: "gpu".into(),
                    kind: EnvironmentKind::Ssh {
                        host: "gpu.lan".into(),
                        user: "me".into(),
                        port: 22,
                        identity_file: None,
                    },
                    icon: None,
                    icon_color: None,
                },
            ],
            ..Default::default()
        });
        rt.dispatch(DispatchRequest {
            text: "Look at all the open issues on gpu and see what can be done".into(),
            attachments: Vec::new(),
            source_kind: SourceKind::Text,
            picks: Default::default(),
        })
        .unwrap();
        let said = talk::load_lines(&dir)
            .into_iter()
            .map(|l| l.text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            said.contains("on this computer; the work it finds goes to gpu"),
            "{said}"
        );
        assert!(!said.contains("runs on gpu over SSH"), "{said}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_task_the_user_cancels_is_done_not_failed() {
        let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![
                DiscoveredDomain {
                    id: "api".into(),
                    name: "API".into(),
                    glob_scope: "api/**".into(),
                    source: "saved".into(),
                },
                DiscoveredDomain {
                    id: "web".into(),
                    name: "Web".into(),
                    glob_scope: "web/**".into(),
                    source: "saved".into(),
                },
            ],
            account: Some(("acct".into(), "claude".into())),
            ..Default::default()
        };
        let agent = AccountRef {
            id: "acct".into(),
            agent: "claude".into(),
            label: "Claude Code".into(),
            run: Ok(chat_ui::chat_core::AgentOptions::default()),
        };
        let (s, ix) = load(
            std::slice::from_ref(&project),
            std::slice::from_ref(&agent),
            Vec::new(),
            50,
        );
        let shared = Arc::new(RwLock::new(s));
        let rt = CoreRuntime::new(
            shared.clone(),
            ix,
            tokio::sync::mpsc::unbounded_channel().0,
            None,
        );
        rt.dispatch(DispatchRequest {
            text: "Make it faster".into(),
            attachments: Vec::new(),
            source_kind: SourceKind::Text,
            picks: Default::default(),
        })
        .unwrap();
        let quest = shared.read().unwrap().quests[0].id.clone();
        rt.quest_command(&quest, QuestCommand::Cancel).unwrap();
        let check = |q: &Quest| {
            assert_eq!(q.side, Some(SideState::Cancelled));
            assert_eq!(
                orchestrator_ui::orchestrator_core::derive::lane(q.stage),
                orchestrator_ui::orchestrator_core::derive::Lane::Merged
            );
            assert_eq!(
                orchestrator_ui::orchestrator_core::derive::quest_side_pill(q).map(|p| p.0),
                Some("Cancelled")
            );
        };
        check(shared.read().unwrap().quest(&quest).unwrap());
        // After a restart too.
        let (s, _) = load(&[project], &[agent], Vec::new(), 60);
        check(s.quest(&quest).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_project_gets_its_bellona_coordinator_once() {
        let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            ..Default::default()
        };
        let (s, ix) = load(std::slice::from_ref(&project), &[], Vec::new(), 50);
        let shared = Arc::new(RwLock::new(s));
        let rt = CoreRuntime::new(
            shared.clone(),
            ix,
            tokio::sync::mpsc::unbounded_channel().0,
            None,
        );
        rt.keep_setup_coordinators();
        rt.keep_setup_coordinators();
        let s = shared.read().unwrap().clone();
        let setup: Vec<&Coordinator> = s
            .coordinators
            .iter()
            .filter(|c| orchestrator_ui::orchestrator_core::coordinators::is_setup_id(&c.id))
            .collect();
        assert_eq!(setup.len(), 1);
        assert_eq!(
            (setup[0].id.as_str(), setup[0].title.as_str()),
            ("setup", "Bellona")
        );
        assert!(setup[0].guards.protected.is_empty());
        // One an earlier Bellona saved with every path protected (which blocked its own
        // tools) is updated.
        shared
            .write()
            .unwrap()
            .coordinators
            .iter_mut()
            .find(|c| c.id == "setup")
            .unwrap()
            .guards
            .protected = vec!["**".into()];
        rt.keep_setup_coordinators();
        assert!(
            shared
                .read()
                .unwrap()
                .coordinator("setup")
                .unwrap()
                .guards
                .protected
                .is_empty()
        );
        // Saved, so it's there after a restart.
        let (s, _) = load(&[project], &[], Vec::new(), 60);
        assert_eq!(s.coordinator("setup").unwrap().title, "Bellona");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_survey_goes_to_discovery_and_its_report_is_offered_to_hand_out() {
        let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "web".into(),
                name: "Web".into(),
                glob_scope: "web/**".into(),
                source: "saved".into(),
            }],
            account: Some(("acct".into(), "claude".into())),
            ..Default::default()
        };
        let agent = AccountRef {
            id: "acct".into(),
            agent: "claude".into(),
            label: "Claude Code".into(),
            run: Ok(chat_ui::chat_core::AgentOptions::default()),
        };
        let (s, ix) = load(&[project], &[agent], Vec::new(), 50);
        let shared = Arc::new(RwLock::new(s));
        let tokio: &'static tokio::runtime::Runtime =
            Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
        let rt = CoreRuntime::new(
            shared.clone(),
            ix,
            tokio::sync::mpsc::unbounded_channel().0,
            Some(tokio),
        );
        rt.dispatch(DispatchRequest {
            text: "Look at all the open issues assigned to me and see what can be done".into(),
            attachments: Vec::new(),
            source_kind: SourceKind::Text,
            picks: Default::default(),
        })
        .unwrap();
        {
            let s = shared.read().unwrap();
            let d = s
                .coordinators
                .iter()
                .find(|c| c.id == "discovery")
                .expect("discovery was made");
            assert_eq!(d.project, "p1");
            assert_eq!(d.guards.protected, ["**"]);
            // It takes no ordinary work.
            use orchestrator_ui::orchestrator_core::coordinators::{Route, route};
            assert!(matches!(
                route(&s, "p1", "Fix the login form in web", &[]),
                Route::To(c, _) if c.id == "web"
            ));
        }

        // Its report becomes a line offering the tasks, each with its coordinator.
        let store = bellona_core::StateStore::open_in_memory().unwrap();
        let record = bellona_core::WorkerRecord {
            task_id: "t1".into(),
            epic_id: "e1".into(),
            coordinator_id: "discovery".into(),
            code: "worker-0000aaaa".into(),
            title: "Look at all the open issues".into(),
            backend: "claude".into(),
            model: "default".into(),
            worktree_path: String::new(),
            status: "completed".into(),
            is_conflict: false,
            additions: 0,
            deletions: 0,
        };
        store.upsert_worker(&record).unwrap();
        store
            .append_worker_timeline(&bellona_core::WorkerTimelineRecord {
                task_id: "t1".into(),
                domain: "discovery".into(),
                backend: "claude".into(),
                kind: "reply".into(),
                message: "Checked 3 issues.\n\nTasks:\n- Fix the login form in web (ENG-4)\n- \
                          Rotate the staging keys"
                    .into(),
            })
            .unwrap();
        let mut ix = Index::default();
        ix.workers.insert(
            "t1".into(),
            ("discovery".into(), "open-issues".into(), "q1".into()),
        );
        let s = shared.read().unwrap();
        let found = discovered_tasks(&s, &ix, &store, &[record], "p1");
        let tasks = &found["open-issues"];
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].text, "Fix the login form in web (ENG-4)");
        assert_eq!(tasks[0].coordinator.as_deref(), Some("web"));
        // The project's only working coordinator takes the rest; discovery never does.
        assert_eq!(tasks[1].coordinator.as_deref(), Some("web"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tasks_no_coordinator_owns_create_one_and_requests_set_its_guards() {
        let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
        for d in ["api", "services/payments/migrations", "services/search"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "api".into(),
                name: "API".into(),
                glob_scope: "api/**".into(),
                source: "saved".into(),
            }],
            account: Some(("acct".into(), "claude".into())),
            ..Default::default()
        };
        let agent = AccountRef {
            id: "acct".into(),
            agent: "claude".into(),
            label: "Claude Code".into(),
            run: Ok(chat_ui::chat_core::AgentOptions::default()),
        };
        let (s, ix) = load(
            std::slice::from_ref(&project),
            std::slice::from_ref(&agent),
            Vec::new(),
            50,
        );
        let shared = Arc::new(RwLock::new(s));
        let tokio: &'static tokio::runtime::Runtime =
            Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
        let rt = CoreRuntime::new(
            shared.clone(),
            ix,
            tokio::sync::mpsc::unbounded_channel().0,
            Some(tokio),
        );
        let ask = |text: &str| DispatchRequest {
            text: text.into(),
            attachments: Vec::new(),
            source_kind: SourceKind::Text,
            picks: Default::default(),
        };

        // A task about a path nobody owns: a coordinator for it, saved with the old ones.
        rt.dispatch(ask("Add refunds in services/payments/refund.rs"))
            .unwrap();
        let payments = shared
            .read()
            .unwrap()
            .coordinator("payments")
            .cloned()
            .unwrap();
        assert_eq!(payments.scope, vec!["services/payments/**"]);
        assert_eq!(payments.guards.created_by, Some(ActorKind::Orchestrator));
        let quest = shared.read().unwrap().quests[0].clone();
        assert!(quest.events.iter().any(|e| e.verb == "Created coordinator"));
        let cfg = ProjectConfig::load(&dir).unwrap();
        let ids: Vec<&str> = cfg.domains.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, vec!["api", "payments"]);

        // A request in words goes to the setup coordinator: the orchestrator only routes
        // it, and makes nothing itself.
        let request = "Create a coordinator called search for services/search, never touch \
                       services/search/index, at most 1 worker, ask before merging";
        rt.dispatch(ask(request)).unwrap();
        assert!(shared.read().unwrap().coordinator("search").is_none());
        let sent = shared.read().unwrap().quests.iter().any(|q| {
            q.events
                .iter()
                .any(|e| e.verb == "Sent to" && e.text.starts_with("setup:"))
        });
        assert!(sent);
        assert!(shared.read().unwrap().coordinator("setup").is_some());
        // Its worker makes it with the Command Center's tool, as here.
        let draft = {
            let s = shared.read().unwrap();
            orchestrator_ui::orchestrator_core::coordinators::parse_request(
                &s,
                "p1",
                request,
                &rt.folders("p1"),
            )
            .unwrap()
        };
        rt.save_coordinator(draft).unwrap();
        let search = shared
            .read()
            .unwrap()
            .coordinator("search")
            .cloned()
            .unwrap();
        assert_eq!(search.guards.protected, vec!["services/search/index/**"]);
        assert_eq!(search.guards.max_workers, Some(1));
        assert!(search.guards.ask_before_merge);

        // Its guards hold: at its worker limit, it starts no more.
        shared
            .write()
            .unwrap()
            .coordinators
            .iter_mut()
            .find(|c| c.id == "search")
            .unwrap()
            .workers
            .push(Worker {
                slug: "w1".into(),
                agent: "claude".into(),
                model: None,
                status: WorkerStatus::Running,
                ctx_pct: 0,
                worktree: None,
                disk_bytes: 0,
                quest: None,
                last_activity_at: None,
                spend_usd: 0.0,
                progress: None,
                checks: None,
            });
        let err = rt.dispatch(ask("search: reindex")).unwrap_err();
        assert!(err.to_string().contains("the most it may at once"), "{err}");

        // Reloaded from the project's config, guards and all.
        let (s, _) = load(
            std::slice::from_ref(&project),
            std::slice::from_ref(&agent),
            Vec::new(),
            60,
        );
        let search = s.coordinator("search").unwrap();
        assert_eq!(search.guards.protected, vec!["services/search/index/**"]);
        assert_eq!(search.guards.created_by, Some(ActorKind::User));

        // Nothing says where a task goes: it waits in the Inbox, and the answer sends it.
        rt.dispatch(ask("Make it faster")).unwrap();
        let need = shared
            .read()
            .unwrap()
            .needs
            .iter()
            .find(|n| n.id.starts_with("route:"))
            .cloned()
            .unwrap();
        assert_eq!(need.options[0], "Send to API");
        assert_eq!(
            need.options.last().unwrap(),
            "A coordinator for all of demo"
        );
        assert!(rt.index().routing.contains_key(&need.id));

        // Left to the orchestrator: sent at once; then moved to the coordinator the user
        // says instead.
        rt.dispatch(ask("Make it quicker")).unwrap();
        let held = shared
            .read()
            .unwrap()
            .needs
            .iter()
            .find(|n| n.id.starts_with("route:") && n.id != need.id)
            .cloned()
            .unwrap();
        rt.delegate(&held.id).unwrap();
        let check = shared
            .read()
            .unwrap()
            .needs
            .iter()
            .find(|n| n.id == format!("verify:{}", held.quest))
            .cloned()
            .unwrap();
        assert!(check.question.contains("You left it to me"));
        let to_api = check
            .options
            .iter()
            .position(|o| o == "Move it to payments")
            .unwrap();
        rt.answer(
            &check.id,
            NeedAnswer {
                option: Some(to_api),
                text: None,
                by: Actor::user(),
                at: 0,
            },
            false,
        )
        .unwrap();
        let moved = shared.read().unwrap().quest(&held.quest).cloned().unwrap();
        assert!(
            moved
                .events
                .iter()
                .any(|e| e.verb == "Moved to" && e.text.starts_with("payments:"))
        );

        // A reload from disk keeps asking (it used to drop the question, and the quest
        // waited for nothing).
        let (mut next, _) = load(
            std::slice::from_ref(&project),
            std::slice::from_ref(&agent),
            Vec::new(),
            70,
        );
        carry_over(&shared.read().unwrap(), &mut next);
        assert!(next.needs.iter().any(|n| n.id == need.id));

        // So does a restart, with what the quests said saved; a task that went to a
        // coordinator isn't asked about.
        let (s, ix) = load(
            std::slice::from_ref(&project),
            std::slice::from_ref(&agent),
            Vec::new(),
            80,
        );
        let asked: Vec<&Need> = s
            .needs
            .iter()
            .filter(|n| n.id.starts_with("route:"))
            .collect();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].id, need.id);
        assert!(ix.routing.contains_key(&need.id));
        let waiting = s.quest(&need.quest).unwrap();
        assert!(waiting.events.iter().any(|e| e.verb == "Waiting for you"));
        assert!(
            s.quests
                .iter()
                .any(|q| q.events.iter().any(|e| e.verb == "Created coordinator"))
        );

        // Nobody answers. Not yet past the wait: it still waits.
        let asked_at = shared
            .read()
            .unwrap()
            .needs
            .iter()
            .find(|n| n.id == need.id)
            .unwrap()
            .created_at;
        rt.route_overdue(asked_at + 300, Some(600));
        let state = |id: &str| {
            shared
                .read()
                .unwrap()
                .needs
                .iter()
                .find(|n| n.id == id)
                .map(|n| n.state)
        };
        assert_eq!(state(&need.id), Some(NeedState::Open));
        // Past it: nothing clearly owns "Make it faster", so it keeps waiting rather than
        // going to a coordinator for the whole project.
        rt.route_overdue(asked_at + 601, Some(600));
        assert_eq!(state(&need.id), Some(NeedState::Open));
        let s = shared.read().unwrap().clone();
        assert!(s.coordinator("demo").is_none());
        assert!(
            s.quest(&need.quest)
                .unwrap()
                .events
                .iter()
                .any(|e| e.verb == "Couldn't send it on its own")
        );

        // The routing agent proposes a coordinator of its own: offered first, created
        // only when the user picks it.
        rt.agent_routed(
            "p1",
            &need.id,
            orchestrator_ui::orchestrator_core::talk::RoutingPick::New(
                Box::new(
                    orchestrator_ui::orchestrator_core::coordinators::CoordinatorDraft {
                        project: "p1".into(),
                        title: "Performance".into(),
                        guards: Guards {
                            keywords: vec!["faster".into(), "speed".into()],
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                ),
                "speed work spans the project".into(),
            ),
        )
        .unwrap();
        let offered = rt.need(&need.id).unwrap();
        assert!(offered.options[0].starts_with("New coordinator: Performance"));
        assert_eq!(offered.recommended, 0);
        assert!(shared.read().unwrap().coordinator("performance").is_none());
        rt.answer(
            &need.id,
            NeedAnswer {
                option: Some(0),
                text: None,
                by: Actor::user(),
                at: asked_at + 700,
            },
            false,
        )
        .unwrap();
        let perf = shared
            .read()
            .unwrap()
            .coordinator("performance")
            .cloned()
            .unwrap();
        assert!(perf.scope.is_empty());
        let sent = shared.read().unwrap().quest(&need.quest).cloned().unwrap();
        assert!(
            sent.events
                .iter()
                .any(|e| e.verb == "Sent to" && e.text.starts_with("performance:"))
        );

        // A task it picks a coordinator for goes there, and the Inbox asks to check it.
        rt.dispatch(ask("Tidy the onboarding copy")).unwrap();
        let tidy = shared
            .read()
            .unwrap()
            .needs
            .iter()
            .find(|n| n.id.starts_with("route:") && n.state == NeedState::Open)
            .cloned()
            .unwrap();
        rt.agent_routed(
            "p1",
            &tidy.id,
            orchestrator_ui::orchestrator_core::talk::RoutingPick::To(
                "api".into(),
                "the copy is served by the API".into(),
            ),
        )
        .unwrap();
        assert_eq!(state(&tidy.id), Some(NeedState::Answered));
        let check = rt.need(&format!("verify:{}", tidy.quest)).unwrap();
        assert!(
            check
                .question
                .contains("My routing agent sent it to API: the copy is served by the API."),
            "{}",
            check.question
        );
        // It never picks one that isn't there.
        rt.dispatch(ask("Rename the logo file")).unwrap();
        let logo = shared
            .read()
            .unwrap()
            .needs
            .iter()
            .find(|n| n.id.starts_with("route:") && n.state == NeedState::Open)
            .cloned()
            .unwrap();
        let wrong = rt.agent_routed(
            "p1",
            &logo.id,
            orchestrator_ui::orchestrator_core::talk::RoutingPick::To("nope".into(), "".into()),
        );
        assert!(wrong.is_err());
        assert_eq!(state(&logo.id), Some(NeedState::Open));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_saved_level_up_raises_the_coordinator_and_its_engine() {
        use bellona_core::{ApprovalMode, ProjectRule};
        let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "api".into(),
                name: "API".into(),
                glob_scope: "api/**".into(),
                source: "saved".into(),
            }],
            ..Default::default()
        };
        project.personal.rules.push(ProjectRule {
            id: "level-api-lv2".into(),
            section: "autonomy".into(),
            sentence: "Let api work with scoped auto-approve (reached Lv 2)".into(),
            when: "coordinator = api".into(),
            then: "approval: scoped auto-approve".into(),
            enabled: true,
        });
        let (s, ix) = load(&[project], &[], Vec::new(), 50);
        assert_eq!(
            s.coordinator("api").unwrap().autonomy,
            Autonomy::ScopedAutoApprove
        );

        let shared = Arc::new(RwLock::new(s));
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = CoreRuntime::new(shared.clone(), ix, tx, None);
        let engine = rt.engine("p1").unwrap();
        assert_eq!(
            engine.approval_mode("worker", "api"),
            ApprovalMode::ScopedAutoApprove
        );
        assert_eq!(
            engine.approval_mode("worker", "API"),
            ApprovalMode::ScopedAutoApprove
        );

        // Undone: the coordinator and its workers go back to the project's mode.
        rt.drop_rule("p1", "level-api-lv2").unwrap();
        assert_eq!(
            engine.approval_mode("worker", "api"),
            ApprovalMode::AskOnWriteShell
        );
        assert_eq!(
            shared.read().unwrap().coordinator("api").unwrap().autonomy,
            Autonomy::AskOnWrite
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn loads_a_project_without_a_database() {
        let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "api".into(),
                name: "API".into(),
                glob_scope: "api/**".into(),
                source: "saved".into(),
            }],
            account: Some(("acct".into(), "claude".into())),
            ..Default::default()
        };
        let (s, ix) = load(&[project], &[], Vec::new(), 50);
        assert_eq!(s.projects.len(), 1);
        assert!(
            s.coordinators
                .iter()
                .any(|c| c.id == "api" && c.title == "API")
        );
        assert!(ix.coordinators.contains_key("api"));
        assert!(s.needs.is_empty() && s.quests.is_empty());
        // Reading never creates the project's database.
        assert!(!dir.join(".bellona").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn loads_epics_workers_and_needs_from_the_store() {
        use bellona_core::{DecisionGateRecord, SandboxDenialRecord, ToolApprovalRecord};
        let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join(".bellona")).unwrap();
        let store = StateStore::open(dir.join(".bellona").join("bellona.db")).unwrap();
        store
            .upsert_epic(
                "e1",
                "Add SSO login\nwith details",
                "bellona/epic/e1",
                "running",
            )
            .unwrap();
        let worker = |task: &str, status: &str, conflict: bool| WorkerRecord {
            task_id: task.into(),
            epic_id: "e1".into(),
            coordinator_id: "api".into(),
            code: format!("w-{task}"),
            title: "worker".into(),
            backend: "codex".into(),
            model: "gpt-5-codex".into(),
            // A worktree that's there: a completed worker offers its merge.
            worktree_path: dir.display().to_string(),
            status: status.into(),
            is_conflict: conflict,
            additions: 0,
            deletions: 0,
        };
        store
            .upsert_worker(&worker("t1", "waiting_decision", false))
            .unwrap();
        store
            .upsert_worker(&worker("t2", "conflict", true))
            .unwrap();
        store
            .upsert_worker(&worker("t3", "completed", false))
            .unwrap();
        // Its worktree is gone (merged or cleaned up): nothing to merge.
        store
            .upsert_worker(&WorkerRecord {
                worktree_path: dir.join("gone").display().to_string(),
                ..worker("t4", "completed", false)
            })
            .unwrap();
        store
            .upsert_decision_gate(&DecisionGateRecord {
                gate_id: "g1".into(),
                task_id: "t1".into(),
                domain: "API".into(),
                question: "Which IdP?".into(),
                options: vec!["Okta".into(), "Auth0".into()],
                answer: None,
                answered_by: None,
                status: "pending".into(),
            })
            .unwrap();
        store
            .create_tool_approval(&ToolApprovalRecord {
                approval_id: "a1".into(),
                task_id: "t1".into(),
                domain: "api".into(),
                tool_kind: "shell".into(),
                target: "npm install".into(),
                status: "pending".into(),
            })
            .unwrap();
        store
            .record_sandbox_denial(&SandboxDenialRecord {
                denial_id: "d1".into(),
                worker_id: "t1".into(),
                domain: "api".into(),
                blocked_path: "/etc/hosts".into(),
                reason: "outside scope".into(),
                kind: "write".into(),
                resolved: false,
            })
            .unwrap();
        drop(store);

        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "api".into(),
                name: "API".into(),
                glob_scope: "api/**".into(),
                source: "saved".into(),
            }],
            account: None,
            ..Default::default()
        };
        let (s, ix) = load(&[project], &[], Vec::new(), 50);
        let quest = s.quest("p1:e1").expect("the epic is a quest");
        assert_eq!(quest.title, "Add SSO login");
        assert_eq!(quest.coordinators, vec!["api".to_string()]);
        assert_eq!(
            (quest.stage, quest.side),
            (Stage::Building, Some(SideState::Conflict))
        );
        let api = s.coordinator("api").unwrap();
        assert_eq!(api.workers.len(), 4);
        assert_eq!(api.workers[0].agent, "codex");
        let mut kinds: Vec<_> = s.needs.iter().map(|n| n.kind).collect();
        kinds.sort();
        assert_eq!(
            kinds,
            vec![
                NeedKind::Conflict,
                NeedKind::Sandbox,
                NeedKind::Approval,
                NeedKind::Pr,
                NeedKind::Question
            ]
        );
        let gate = s.needs.iter().find(|n| n.id == "gate:g1").unwrap();
        assert_eq!(gate.asker.worker.as_deref(), Some("w-t1"));
        assert_eq!(gate.quest, "p1:e1");
        assert_eq!(
            ix.conflicts.get("conflict:t2").map(String::as_str),
            Some("t2")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_workers_screen_reads_its_own_history_oldest_first() {
        let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join(".bellona")).unwrap();
        let store = StateStore::open(dir.join(".bellona").join("bellona.db")).unwrap();
        for (task, code) in [("t1", "w-t1"), ("t2", "w-t2")] {
            store
                .upsert_worker(&WorkerRecord {
                    task_id: task.into(),
                    epic_id: DEFAULT_EPIC.into(),
                    coordinator_id: "api".into(),
                    code: code.into(),
                    title: "worker".into(),
                    backend: "claude".into(),
                    model: "default".into(),
                    worktree_path: "/wt".into(),
                    status: "running".into(),
                    is_conflict: false,
                    additions: 0,
                    deletions: 0,
                })
                .unwrap();
        }
        let note = |task: &str, kind: &str, message: &str| {
            store
                .append_worker_timeline(&bellona_core::WorkerTimelineRecord {
                    task_id: task.into(),
                    domain: "api".into(),
                    backend: "worker".into(),
                    kind: kind.into(),
                    message: message.into(),
                })
                .unwrap();
        };
        note("t1", "started", "Worker started");
        note("t1", "output", "Reading the routes");
        note("t2", "output", "Someone else's line");
        note("t1", "checks_failed", "cargo test: 1 failed");
        note("t1", "decision_reply", "Answered `Which port?` -> 8080");
        drop(store);
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "api".into(),
                name: "API".into(),
                glob_scope: "api/**".into(),
                source: "saved".into(),
            }],
            ..Default::default()
        };
        let (s, ix) = load(&[project], &[], Vec::new(), 50);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = CoreRuntime::new(Arc::new(RwLock::new(s)), ix, tx, None);

        let history = rt.worker_history("api", "w-t1", 3);
        let lines: Vec<_> = history.iter().map(|l| (l.kind, l.text.as_str())).collect();
        assert_eq!(
            lines,
            [
                (WorkerLineKind::Output, "Reading the routes"),
                (WorkerLineKind::ChecksFailed, "cargo test: 1 failed"),
                (WorkerLineKind::Answer, "Answered `Which port?` -> 8080"),
            ]
        );
        assert!(history.iter().all(|l| l.at > 1_700_000_000));
        assert!(rt.worker_history("api", "w-gone", 10).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_worker_that_stops_on_an_error_asks_the_user_through_its_coordinator() {
        let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
        let worktree = dir.join("wt");
        std::fs::create_dir_all(dir.join(".bellona")).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        let store = StateStore::open(dir.join(".bellona").join("bellona.db")).unwrap();
        store
            .upsert_epic("e1", "Make self-serve SSO", "bellona/epic/e1", "running")
            .unwrap();
        store
            .upsert_worker(&WorkerRecord {
                task_id: "t1".into(),
                epic_id: "e1".into(),
                coordinator_id: "api".into(),
                code: "w-t1".into(),
                title: "worker".into(),
                backend: "/home/me/.local/bin/codex".into(),
                model: "default".into(),
                worktree_path: worktree.to_string_lossy().into_owned(),
                status: "failed".into(),
                is_conflict: false,
                additions: 0,
                deletions: 0,
            })
            .unwrap();
        for (kind, message) in [
            ("started", "Worker started"),
            ("output", "Running on sso-dev over SSH."),
            (
                "output",
                "Error: Not logged in. Run `codex login` or set CODEX_API_KEY.",
            ),
            ("failed", "Codex stopped (exit code 1)."),
        ] {
            store
                .append_worker_timeline(&bellona_core::WorkerTimelineRecord {
                    task_id: "t1".into(),
                    domain: "api".into(),
                    backend: "worker".into(),
                    kind: kind.into(),
                    message: message.into(),
                })
                .unwrap();
        }
        drop(store);
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "api".into(),
                name: "API".into(),
                glob_scope: "api/**".into(),
                source: "saved".into(),
            }],
            ..Default::default()
        };
        let (s, ix) = load(std::slice::from_ref(&project), &[], Vec::new(), 50);
        let need = s
            .needs
            .iter()
            .find(|n| n.id == "failed:t1:1")
            .cloned()
            .expect("the failure waits in the Inbox");
        assert_eq!(need.coordinator, "api");
        assert!(
            need.question.contains("`codex` isn't signed in on sso-dev"),
            "{}",
            need.question
        );
        // Bellona can run Codex's own sign-in there: one click, approved in the browser.
        assert!(need.question.contains("Sign in there with one click"));
        assert_eq!(
            need.options,
            ["Sign in on sso-dev", "Run it on this computer", "Cancel it"]
        );
        // Cancelling ends the task, and nothing waits any more.
        let shared = Arc::new(RwLock::new(s));
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = CoreRuntime::new(shared, ix, tx, None);
        rt.answer(
            &need.id,
            NeedAnswer {
                option: Some(2),
                text: None,
                by: Actor::user(),
                at: 0,
            },
            false,
        )
        .unwrap();
        let (s, _) = load(&[project], &[], Vec::new(), 60);
        assert!(!s.needs.iter().any(|n| n.id.starts_with("failed:")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_worker_left_by_a_quit_bellona_loads_as_stopped_without_its_ask() {
        use bellona_core::ToolApprovalRecord;
        let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join(".bellona")).unwrap();
        let store = StateStore::open(dir.join(".bellona").join("bellona.db")).unwrap();
        store
            .upsert_epic("e1", "Add a health check", "bellona/epic/e1", "running")
            .unwrap();
        store
            .upsert_worker(&WorkerRecord {
                task_id: "t1".into(),
                epic_id: "e1".into(),
                coordinator_id: "api".into(),
                code: "w-t1".into(),
                title: "worker".into(),
                backend: "claude".into(),
                model: "default".into(),
                worktree_path: "/wt".into(),
                status: "waiting_approval".into(),
                is_conflict: false,
                additions: 0,
                deletions: 0,
            })
            .unwrap();
        store
            .create_tool_approval(&ToolApprovalRecord {
                approval_id: "a1".into(),
                task_id: "t1".into(),
                domain: "api".into(),
                tool_kind: "shell".into(),
                target: "cargo test".into(),
                status: "pending".into(),
            })
            .unwrap();
        // The Bellona that ran it has quit: its pid is gone.
        let mut gone = std::process::Command::new("true").spawn().unwrap();
        let pid = gone.id();
        gone.wait().unwrap();
        store.set_worker_owner("t1", pid, "bellona-ui").unwrap();
        drop(store);

        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "api".into(),
                name: "API".into(),
                glob_scope: "api/**".into(),
                source: "saved".into(),
            }],
            ..Default::default()
        };
        let (s, _) = load(&[project], &[], Vec::new(), 50);
        let api = s.coordinator("api").unwrap();
        assert_eq!(api.workers.len(), 1);
        assert_eq!(api.workers[0].status, WorkerStatus::Failed);
        assert!(!s.needs.iter().any(|n| n.kind == NeedKind::Approval));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn usage_readings_raise_one_limit_item() {
        let mut snapshot = Snapshot::default();
        snapshot.accounts.push(AgentAccount {
            id: "a1".into(),
            agent: "claude".into(),
            label: "Claude Code".into(),
            window_pct: 0,
            window_hours: 5,
            resets_at: 0,
        });
        let shared = Arc::new(RwLock::new(snapshot));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = CoreRuntime::new(shared.clone(), Index::default(), tx, None);
        let mut deliver = || {
            let events = rx.try_recv().unwrap_or_default();
            let raised = events
                .iter()
                .filter(|e| matches!(e, Event::NeedRaised(_)))
                .count();
            let mut s = shared.write().unwrap();
            events.into_iter().for_each(|e| s.apply(e));
            raised
        };
        let soon = now() + 3600;
        let high = serde_json::json!({"utilization": 0.93, "resetsAt": soon});

        rt.record_usage("a1", &serde_json::json!({"utilization": 0.5}));
        assert_eq!(deliver(), 0);
        assert_eq!(shared.read().unwrap().accounts[0].window_pct, 50);
        rt.record_usage("a1", &high);
        assert_eq!(deliver(), 1);
        // Still waiting: a second reading doesn't raise it again.
        rt.record_usage("a1", &high);
        assert_eq!(deliver(), 0);
        assert_eq!(shared.read().unwrap().accounts[0].window_pct, 93);
        // Answered "wait for the reset": quiet for the rest of this window.
        rt.answer(
            "limit:a1",
            NeedAnswer {
                option: Some(0),
                text: None,
                by: Actor::user(),
                at: now(),
            },
            false,
        )
        .unwrap();
        rt.record_usage("a1", &high);
        assert_eq!(deliver(), 0);
        // "Pause new work" pauses dispatch.
        rt.reopen("limit:a1").unwrap();
        rt.answer(
            "limit:a1",
            NeedAnswer {
                option: Some(1),
                text: None,
                by: Actor::user(),
                at: now(),
            },
            false,
        )
        .unwrap();
        assert_eq!(
            shared.read().unwrap().workspace.paused,
            Some(PauseMode::Dispatch)
        );
        // An account Bellona doesn't know is ignored.
        rt.record_usage("nobody", &high);
        assert_eq!(deliver(), 0);
    }

    #[test]
    fn carry_over_keeps_local_state() {
        let mut prev = Snapshot::default();
        prev.workspace.paused = Some(PauseMode::Dispatch);
        prev.environments = vec![RunEnvironment {
            id: "e1".into(),
            name: "sso-dev".into(),
            kind: RunEnvironmentKind::Ssh,
        }];
        let mut need = question_need("p1", "auth", "q", "g1", None, "?", &["a".into()], 1);
        need.state = NeedState::Snoozed;
        need.snoozed_until = Some(99);
        prev.needs.push(need.clone());
        let mut answered = need.clone();
        answered.id = "gate:old".into();
        answered.state = NeedState::Answered;
        prev.needs.push(answered);

        let mut next = Snapshot::default();
        let mut fresh = need;
        fresh.state = NeedState::Open;
        fresh.snoozed_until = None;
        next.needs.push(fresh);
        carry_over(&prev, &mut next);
        assert_eq!(next.workspace.paused, Some(PauseMode::Dispatch));
        assert_eq!(next.environments, prev.environments);
        assert_eq!(next.needs[0].state, NeedState::Snoozed);
        assert!(next.needs.iter().any(|n| n.id == "gate:old"));
    }
}
