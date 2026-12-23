//! The seam between the Command Center and whatever runs the agents.
//!
//! The host (Bellona's `bellona-ui` adapter, over `bellona-core`'s `CoreEngine`) implements
//! [`Runtime`] for the user's actions and feeds [`Event`]s back, which [`Snapshot::apply`]
//! folds into the model. Tests and the standalone window use the fixtures instead.

use serde::{Deserialize, Serialize};

use crate::coordinators::CoordinatorDraft;
use crate::model::*;

/// What the user can ask the runtime to do. Every call returns once the request is accepted;
/// its effects arrive later as [`Event`]s.
pub trait Runtime: Send + Sync {
    /// Hands a task (a ticket, link, message or plain text) to the orchestrator.
    fn dispatch(&self, request: DispatchRequest) -> anyhow::Result<()>;
    /// Asks the orchestrator something ("what happened with LIN-482?") instead of giving
    /// it work: it answers in the conversation ([`Event::Said`]) and starts nothing.
    fn ask(&self, request: DispatchRequest) -> anyhow::Result<()> {
        let _ = request;
        anyhow::bail!("This runtime can't answer questions yet.")
    }
    /// Asks one coordinator something, in its own chat: it answers there ([`Event::Said`],
    /// with the line's `coordinator` set) and starts nothing.
    fn ask_coordinator(&self, coordinator: &str, request: DispatchRequest) -> anyhow::Result<()> {
        let _ = (coordinator, request);
        anyhow::bail!("This runtime can't talk to coordinators yet.")
    }
    /// Hands a task straight to `coordinator`, skipping the orchestrator's routing.
    fn dispatch_to(&self, coordinator: &str, request: DispatchRequest) -> anyhow::Result<()> {
        let _ = (coordinator, request);
        anyhow::bail!("This runtime can't send tasks to a coordinator yet.")
    }
    /// Answers a waiting item. `remember` saves the answer as a project rule ("Always do this").
    fn answer(&self, need: &str, answer: NeedAnswer, remember: bool) -> anyhow::Result<()>;
    fn snooze(&self, need: &str, until: UnixSecs) -> anyhow::Result<()>;
    /// Lets the orchestrator decide the item.
    fn delegate(&self, need: &str) -> anyhow::Result<()>;
    /// Undoes an answer, snooze or delegation the agent hasn't acted on yet.
    fn reopen(&self, need: &str) -> anyhow::Result<()>;
    fn pause(&self, scope: PauseScope) -> anyhow::Result<()>;
    fn resume(&self, scope: PauseScope) -> anyhow::Result<()>;
    /// Changes a quest: its priority, a coordinator on it, or cancels it.
    fn quest_command(&self, quest: &str, command: QuestCommand) -> anyhow::Result<()> {
        let _ = (quest, command);
        anyhow::bail!("This runtime can't change quests yet.")
    }
    /// Adds a project rule, or replaces the one with the same id.
    fn save_rule(&self, rule: Rule) -> anyhow::Result<()> {
        let _ = rule;
        anyhow::bail!("This runtime can't save rules yet.")
    }
    fn remove_rule(&self, project: &str, rule: &str) -> anyhow::Result<()> {
        let _ = (project, rule);
        anyhow::bail!("This runtime can't remove rules yet.")
    }
    /// Writes to a worker. A running one gets it when its turn ends; a finished one runs
    /// again in its worktree to pick it up.
    fn message_worker(&self, coordinator: &str, worker: &str, text: &str) -> anyhow::Result<()> {
        let _ = (coordinator, worker, text);
        anyhow::bail!("This runtime can't message workers.")
    }
    /// A worker's history, oldest first: the newest `limit` entries.
    fn worker_history(&self, coordinator: &str, worker: &str, limit: usize) -> Vec<WorkerLine> {
        let _ = (coordinator, worker, limit);
        Vec::new()
    }
    /// Creates a coordinator, or changes the one `draft.id` names, with its scope and
    /// guards. Returns its id. It shows up through [`Event::CoordinatorUpdated`].
    fn save_coordinator(&self, draft: CoordinatorDraft) -> anyhow::Result<CoordinatorId> {
        let _ = draft;
        anyhow::bail!("This runtime can't create coordinators yet.")
    }
    /// Asks the user to add an SSH machine to Bellona's environments: an Inbox item they
    /// confirm. Returns what to tell the agent that asked.
    fn add_environment(&self, draft: crate::agent::EnvironmentDraft) -> anyhow::Result<String> {
        let _ = draft;
        anyhow::bail!("This runtime can't add environments yet.")
    }
    /// Replaces a project's policy (approval, budgets, limits, accounts).
    fn set_policy(&self, policy: ProjectPolicy) -> anyhow::Result<()> {
        let _ = policy;
        anyhow::bail!("This runtime can't change project settings yet.")
    }
}

/// A change to a quest from Quest detail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuestCommand {
    /// Run it before (`true`) or after (`false`) the other queued work.
    Reprioritize { first: bool },
    /// Hand `from`'s part to `to`, a coordinator of the same project.
    Reassign {
        from: CoordinatorId,
        to: CoordinatorId,
    },
    /// Stop its workers and close its PRs.
    Cancel,
    /// Done with it, without merging: it leaves the open work.
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchRequest {
    pub text: String,
    /// Links, issue keys or file paths attached to the request.
    pub attachments: Vec<String>,
    pub source_kind: SourceKind,
    /// What the user picked in the input for this task: how far its worker may go, which
    /// agent and model, how hard it thinks, and where it runs. Unset: the coordinator's
    /// and project's own settings.
    #[serde(default)]
    pub picks: TaskPicks,
}

/// The input's pickers, for one task. Every field left `None` keeps what the
/// coordinator and the project's rules say.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskPicks {
    /// How far its worker may go without asking.
    pub mode: Option<Autonomy>,
    /// The agent its worker runs (an onboarded agent id such as `"codex"`).
    pub agent: Option<AgentId>,
    /// The model, as the agent names it; `None` is the agent's default.
    pub model: Option<String>,
    /// How hard the model thinks (`"low"`, `"medium"`, `"high"`); `None` is the model's
    /// default.
    pub effort: Option<String>,
    /// Where its worker runs: an environment's id. `None` is here, unless the text names
    /// a machine.
    pub environment: Option<String>,
}

impl TaskPicks {
    /// Nothing picked.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PauseScope {
    Workspace(PauseMode),
    Project(ProjectId),
    Quest(QuestId),
}

/// A change reported by the runtime.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Event {
    /// A new or updated waiting item (replaces one with the same id).
    NeedRaised(Box<Need>),
    NeedAnswered {
        need: NeedId,
        answer: NeedAnswer,
    },
    NeedSnoozed {
        need: NeedId,
        until: UnixSecs,
    },
    NeedDelegated {
        need: NeedId,
    },
    /// Back to open: an Undo, or a snooze that ran out.
    NeedReopened {
        need: NeedId,
    },
    NeedReminded {
        need: NeedId,
        at: UnixSecs,
    },
    /// Adds or replaces a coordinator (matched by id).
    CoordinatorUpdated(Box<Coordinator>),
    /// Adds or replaces a worker (matched by slug) under a coordinator.
    WorkerUpdated {
        coordinator: CoordinatorId,
        worker: Worker,
    },
    WorkerStatusChanged {
        coordinator: CoordinatorId,
        worker: String,
        status: WorkerStatus,
    },
    /// A worker reported progress or checks; either one left out stays as it was.
    WorkerReported {
        coordinator: CoordinatorId,
        worker: String,
        progress: Option<String>,
        checks: Option<Checks>,
        at: UnixSecs,
    },
    /// Adds or replaces a quest (matched by id).
    QuestUpdated(Box<Quest>),
    QuestStageChanged {
        quest: QuestId,
        stage: Stage,
        side: Option<SideState>,
    },
    QuestEventAdded {
        quest: QuestId,
        event: QuestEvent,
    },
    /// Adds or replaces a PR (matched by repo and number) on a quest.
    PrUpdated {
        quest: QuestId,
        pr: PullRequest,
    },
    AccountUsage {
        account: AccountId,
        window_pct: u8,
        resets_at: UnixSecs,
    },
    SpendToday {
        usd: f64,
    },
    WorkspacePaused(Option<PauseMode>),
    ProjectPaused {
        project: ProjectId,
        paused: bool,
    },
    QuestPaused {
        quest: QuestId,
        paused: bool,
    },
    /// The user looked at the Command Center (clears "+n since you looked").
    Looked {
        at: UnixSecs,
    },
    /// A project's rules, all of them, after an edit.
    RulesChanged {
        project: ProjectId,
        rules: Vec<Rule>,
    },
    /// A project's policy after an edit.
    PolicyChanged(Box<ProjectPolicy>),
    /// A message in the conversation with the orchestrator (replaces one with the same id).
    Said(Box<TalkLine>),
}

impl Snapshot {
    /// Folds one runtime event into the model. Events about ids it doesn't know are ignored.
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::NeedRaised(need) => upsert(&mut self.needs, *need, |a, b| a.id == b.id),
            Event::NeedAnswered { need, answer } => self.with_need(&need, |n| {
                n.state = NeedState::Answered;
                n.answer = Some(answer);
            }),
            Event::NeedSnoozed { need, until } => self.with_need(&need, |n| {
                n.state = NeedState::Snoozed;
                n.snoozed_until = Some(until);
            }),
            Event::NeedDelegated { need } => {
                self.with_need(&need, |n| n.state = NeedState::Delegated)
            }
            Event::NeedReopened { need } => self.with_need(&need, |n| {
                n.state = NeedState::Open;
                n.answer = None;
                n.snoozed_until = None;
            }),
            Event::NeedReminded { need, at } => self.with_need(&need, |n| n.reminded_at = Some(at)),
            Event::CoordinatorUpdated(coordinator) => {
                upsert(&mut self.coordinators, *coordinator, |a, b| a.id == b.id)
            }
            Event::WorkerUpdated {
                coordinator,
                worker,
            } => {
                if let Some(c) = self.coordinators.iter_mut().find(|c| c.id == coordinator) {
                    upsert(&mut c.workers, worker, |a, b| a.slug == b.slug);
                }
            }
            Event::WorkerStatusChanged {
                coordinator,
                worker,
                status,
            } => {
                if let Some(w) = self
                    .coordinators
                    .iter_mut()
                    .find(|c| c.id == coordinator)
                    .and_then(|c| c.workers.iter_mut().find(|w| w.slug == worker))
                {
                    w.status = status;
                }
            }
            Event::WorkerReported {
                coordinator,
                worker,
                progress,
                checks,
                at,
            } => {
                if let Some(w) = self
                    .coordinators
                    .iter_mut()
                    .find(|c| c.id == coordinator)
                    .and_then(|c| c.workers.iter_mut().find(|w| w.slug == worker))
                {
                    if progress.is_some() {
                        w.progress = progress;
                    }
                    if checks.is_some() {
                        w.checks = checks;
                    }
                    w.last_activity_at = Some(at);
                }
            }
            Event::Said(line) => {
                upsert(&mut self.talk, *line, |a, b| a.id == b.id);
                self.talk.sort_by_key(|l| l.at);
            }
            Event::QuestUpdated(quest) => upsert(&mut self.quests, *quest, |a, b| a.id == b.id),
            Event::QuestStageChanged { quest, stage, side } => self.with_quest(&quest, |q| {
                q.stage = stage;
                q.side = side;
            }),
            Event::QuestEventAdded { quest, event } => {
                self.with_quest(&quest, |q| q.events.insert(0, event))
            }
            Event::PrUpdated { quest, pr } => self.with_quest(&quest, |q| {
                upsert(&mut q.prs, pr, |a, b| a.repo == b.repo && a.num == b.num)
            }),
            Event::AccountUsage {
                account,
                window_pct,
                resets_at,
            } => {
                if let Some(a) = self.accounts.iter_mut().find(|a| a.id == account) {
                    a.window_pct = window_pct.min(100);
                    a.resets_at = resets_at;
                }
            }
            Event::SpendToday { usd } => self.spend_today_usd = usd,
            Event::WorkspacePaused(mode) => self.workspace.paused = mode,
            Event::ProjectPaused { project, paused } => {
                if let Some(p) = self.projects.iter_mut().find(|p| p.id == project) {
                    p.paused = paused;
                }
            }
            Event::QuestPaused { quest, paused } => self.with_quest(&quest, |q| q.paused = paused),
            Event::Looked { at } => self.workspace.last_looked_at = at,
            Event::RulesChanged { project, rules } => {
                let before: Vec<_> = self
                    .coordinators
                    .iter()
                    .filter(|c| c.project == project)
                    .map(|c| crate::levels::granted(&self.rules, &c.id))
                    .collect();
                self.rules.retain(|r| r.project != project);
                self.rules.extend(rules.into_iter().map(|r| Rule {
                    project: project.clone(),
                    ..r
                }));
                // A grant that came or went (a level-up accepted, undone, turned off)
                // moves its coordinator to the policy's mode raised by what's left.
                let policy = self.policy(&project);
                let rules = &self.rules;
                for (c, before) in self
                    .coordinators
                    .iter_mut()
                    .filter(|c| c.project == project)
                    .zip(before)
                {
                    if crate::levels::granted(rules, &c.id) != before {
                        c.autonomy = crate::levels::effective_autonomy(&policy, rules, c);
                    }
                }
            }
            Event::PolicyChanged(policy) => {
                upsert(&mut self.policies, *policy, |a, b| a.project == b.project)
            }
        }
    }

    fn with_need(&mut self, id: &str, f: impl FnOnce(&mut Need)) {
        if let Some(n) = self.needs.iter_mut().find(|n| n.id == id) {
            f(n);
        }
    }

    fn with_quest(&mut self, id: &str, f: impl FnOnce(&mut Quest)) {
        if let Some(q) = self.quests.iter_mut().find(|q| q.id == id) {
            f(q);
        }
    }
}

fn upsert<T>(list: &mut Vec<T>, item: T, same: impl Fn(&T, &T) -> bool) {
    match list.iter_mut().find(|x| same(x, &item)) {
        Some(slot) => *slot = item,
        None => list.push(item),
    }
}
