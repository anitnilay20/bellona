//! The Command Center's domain model: one workspace (an orchestrator) over projects, their
//! coordinators and workers, quests, and the items waiting on the user.
//!
//! Ids are plain strings that come from data (coordinator ids such as `"billing"`, agent ids
//! such as `"claude"`), so new coordinators and custom agents need no code change. Times are
//! Unix seconds, UTC.

use serde::{Deserialize, Serialize};

/// Unix seconds, UTC.
pub type UnixSecs = i64;

/// A project id, such as `"acme-platform"`.
pub type ProjectId = String;
/// A coordinator id, such as `"billing"`. Unique within a workspace.
pub type CoordinatorId = String;
/// An agent id, such as `"claude"`, `"codex"` or a custom agent's id.
pub type AgentId = String;
pub type QuestId = String;
pub type NeedId = String;
pub type AccountId = String;
pub type RuleId = String;

/// Everything the Command Center shows, as one value. The host keeps it current by applying
/// [`crate::runtime::Event`]s; every screen reads it through [`crate::derive`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub workspace: Workspace,
    pub projects: Vec<Project>,
    pub accounts: Vec<AgentAccount>,
    pub rules: Vec<Rule>,
    pub coordinators: Vec<Coordinator>,
    /// Newest activity first is not required; screens sort as they need.
    pub quests: Vec<Quest>,
    pub needs: Vec<Need>,
    pub spend_today_usd: f64,
    /// Each project's settings for the Rules editor (approval, budgets, limits, accounts).
    /// A project without one uses [`ProjectPolicy::default`].
    #[serde(default)]
    pub policies: Vec<ProjectPolicy>,
    /// What cleanup did today, for the recap.
    #[serde(default)]
    pub cleanup: Cleanup,
    /// The conversation with the orchestrator, oldest first: the user's questions, its
    /// answers, and what it reports on its own (a task sent, a worker finished).
    #[serde(default)]
    pub talk: Vec<TalkLine>,
    /// Where workers can run, as set up in Bellona's settings.
    #[serde(default)]
    pub environments: Vec<RunEnvironment>,
    /// What the agents posted, every version, oldest first (see [`crate::record`]). The
    /// Live feed shows the latest per task, and the board takes its columns from them.
    #[serde(default)]
    pub feed: Vec<crate::record::FeedPost>,
    /// Structured plans (drafting, proposed, started, discarded), saved with the snapshot.
    #[serde(default)]
    pub plans: Vec<crate::plan::Plan>,
}

/// Somewhere workers can run: this computer, another one over SSH, or a cloud service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunEnvironment {
    pub id: String,
    pub name: String,
    pub kind: RunEnvironmentKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunEnvironmentKind {
    Local,
    Ssh,
    Cloud,
}

impl RunEnvironmentKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "this computer",
            Self::Ssh => "SSH",
            Self::Cloud => "cloud",
        }
    }
}

/// Who said a [`TalkLine`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TalkFrom {
    User,
    Orchestrator,
}

/// One message in the conversation with the orchestrator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TalkLine {
    /// Matched on update: a reply that's still being written is replaced by the answer.
    pub id: String,
    pub at: UnixSecs,
    pub from: TalkFrom,
    pub text: String,
    #[serde(default)]
    pub project: Option<ProjectId>,
    /// The quest it's about, for "Open quest".
    #[serde(default)]
    pub quest: Option<QuestId>,
    /// The worker it's about, for "Open chat": (coordinator, worker).
    #[serde(default)]
    pub worker: Option<(CoordinatorId, String)>,
    /// Still being written (an agent is answering).
    #[serde(default)]
    pub pending: bool,
    /// For a reply to a question: the question, so it can still be sent as a task.
    #[serde(default)]
    pub asked: Option<String>,
    /// Said in a coordinator's own chat rather than to the orchestrator.
    #[serde(default)]
    pub coordinator: Option<CoordinatorId>,
    /// Work the orchestrator offers to hand out (what discovery found), for "Start these".
    #[serde(default)]
    pub tasks: Vec<ProposedTask>,
}

/// A task the orchestrator would hand out, and the coordinator it would go to (`None`:
/// routed when it starts).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedTask {
    pub text: String,
    pub coordinator: Option<CoordinatorId>,
    /// The routing rule that picked the coordinator ("it owns web/"), for the row's
    /// tooltip.
    #[serde(default)]
    pub reason: Option<String>,
}

impl Snapshot {
    pub fn project(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == id)
    }

    /// The role names to show for `project`; for no project, the names every local project
    /// shares, else the default ones.
    pub fn words(&self, project: Option<&str>) -> crate::agent::RoleWords {
        if let Some(p) = project.and_then(|p| self.project(p)) {
            return p.names.clone();
        }
        let mut local = self.projects.iter().filter(|p| !p.linked).map(|p| &p.names);
        match local.next() {
            Some(first) if local.all(|n| n == first) => first.clone(),
            _ => Default::default(),
        }
    }

    pub fn coordinator(&self, id: &str) -> Option<&Coordinator> {
        self.coordinators.iter().find(|c| c.id == id)
    }

    pub fn quest(&self, id: &str) -> Option<&Quest> {
        self.quests.iter().find(|q| q.id == id)
    }

    pub fn account(&self, id: &str) -> Option<&AgentAccount> {
        self.accounts.iter().find(|a| a.id == id)
    }

    pub fn rule(&self, id: &str) -> Option<&Rule> {
        self.rules.iter().find(|r| r.id == id)
    }

    /// `project`'s policy, or the defaults when it has none.
    pub fn policy(&self, project: &str) -> ProjectPolicy {
        self.policies
            .iter()
            .find(|p| p.project == project)
            .cloned()
            .unwrap_or_else(|| ProjectPolicy {
                project: project.into(),
                ..Default::default()
            })
    }

    pub fn workers(&self) -> impl Iterator<Item = (&Coordinator, &Worker)> {
        self.coordinators
            .iter()
            .flat_map(|c| c.workers.iter().map(move |w| (c, w)))
    }
}

/// One orchestrator and the projects it runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub projects: Vec<ProjectId>,
    /// Projects owned by another orchestrator that this one may use.
    pub links: Vec<OrchestratorLink>,
    pub paused: Option<PauseMode>,
    /// When the user last looked at the Command Center; drives "+n since you looked".
    pub last_looked_at: UnixSecs,
}

/// What a workspace-wide pause stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseMode {
    /// Nothing new is dispatched; running workers keep going.
    Dispatch,
    /// Every running worker holds.
    All,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrchestratorLink {
    /// The other orchestrator's workspace name.
    pub workspace: String,
    pub projects: Vec<ProjectId>,
    pub perms: Vec<LinkPerm>,
    pub granted_at: UnixSecs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkPerm {
    Read,
    Dispatch,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    /// A short stack label, such as `"Rust + TS"`.
    pub stack: String,
    /// Owned by another orchestrator and reached through an [`OrchestratorLink`].
    pub linked: bool,
    pub paused: bool,
    /// The SVG pieces the project picked for its tabletop map.
    #[serde(default)]
    pub icons: RoleIcons,
    /// The names the user sees for its roles.
    #[serde(default)]
    pub names: crate::agent::RoleWords,
}

/// A project's own SVG pieces for the tabletop map, one per role. `None`: the built-in
/// piece.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleIcons {
    pub orchestrator: Option<std::path::PathBuf>,
    pub coordinator: Option<std::path::PathBuf>,
    pub worker: Option<std::path::PathBuf>,
}

/// One sign-in for an agent (for example Claude, work account) and its usage window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentAccount {
    pub id: AccountId,
    pub agent: AgentId,
    /// `"work"`, `"personal"`, …
    pub label: String,
    /// How much of the current usage window is used, 0–100.
    pub window_pct: u8,
    pub window_hours: u16,
    pub resets_at: UnixSecs,
}

/// How far a coordinator's workers may go without asking.
/// Ordered from least to most allowed.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Autonomy {
    ReadOnlyPlan,
    #[default]
    AskOnWrite,
    ScopedAutoApprove,
    FullAccess,
}

impl Autonomy {
    pub const ALL: [Autonomy; 4] = [
        Self::ReadOnlyPlan,
        Self::AskOnWrite,
        Self::ScopedAutoApprove,
        Self::FullAccess,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnlyPlan => "read-only plan",
            Self::AskOnWrite => "ask on write",
            Self::ScopedAutoApprove => "scoped auto-approve",
            Self::FullAccess => "full access",
        }
    }
}

/// Owns one area of a project. Never writes code and has no worktree of its own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Coordinator {
    pub id: CoordinatorId,
    pub title: String,
    pub project: ProjectId,
    /// Path globs this coordinator owns.
    pub scope: Vec<String>,
    /// The default agent for its workers.
    pub agent: AgentId,
    pub account: AccountId,
    pub autonomy: Autonomy,
    /// Today's budget used, 0–100.
    pub budget_pct: u8,
    pub level: u8,
    pub xp_pct: u8,
    pub memory: CoordinatorMemory,
    pub workers: Vec<Worker>,
    /// Its boundaries and rules, beyond its scope.
    #[serde(default)]
    pub guards: Guards,
}

/// What a coordinator may not do, and how far it may go: set when the user or the
/// orchestrator creates one, and editable after.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guards {
    /// Globs inside its scope it doesn't own: writing there asks.
    pub exclude: Vec<String>,
    /// Globs its workers never write: refused, and flagged again at merge.
    pub protected: Vec<String>,
    /// The most its workers may do without asking, whatever the project allows.
    pub autonomy_cap: Option<Autonomy>,
    /// What its workers may spend a day, in whole USD.
    pub budget_usd: Option<u32>,
    /// How many of its workers run at once.
    pub max_workers: Option<u8>,
    /// Ask before any of its PRs merges.
    pub ask_before_merge: bool,
    /// Words that send a task to it, beyond its name and folders.
    pub keywords: Vec<String>,
    /// The agent its workers always run; `None`: the project's routing decides.
    pub agent: Option<AgentId>,
    /// Who created it; `None` for one from the project's own areas.
    pub created_by: Option<ActorKind>,
    /// The environment its workers run on (by name), unless a task says where; `None`:
    /// this computer.
    #[serde(default)]
    pub environment: Option<String>,
}

impl Guards {
    /// Whether any guard is set (the detail card lists them only then).
    pub fn any(&self) -> bool {
        !self.exclude.is_empty()
            || !self.protected.is_empty()
            || self.autonomy_cap.is_some()
            || self.budget_usd.is_some()
            || self.max_workers.is_some()
            || self.ask_before_merge
            || self.environment.is_some()
    }
}

/// What a coordinator keeps after its chats are compacted and archived.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinatorMemory {
    pub brief: String,
    pub notes: Vec<HandoffNote>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffNote {
    pub quest: QuestId,
    pub finished_at: UnixSecs,
    pub note: String,
    /// Size of the archived chat, if it hasn't been deleted.
    pub chat_bytes: Option<u64>,
}

/// The backend's worker status vocabulary, plus [`WorkerStatus::PausedByUser`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerStatus {
    Queued,
    Running,
    WaitingApproval,
    WaitingDecision,
    PausedBudget,
    /// Held because the user paused the workspace, its project or its quest.
    PausedByUser,
    Conflict,
    Completed,
    Terminated,
    /// Its run failed; writing to it picks it up again.
    Failed,
}

impl WorkerStatus {
    pub fn is_waiting(self) -> bool {
        matches!(self, Self::WaitingApproval | Self::WaitingDecision)
    }

    /// Its run is over: completed, stopped or failed.
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Completed | Self::Terminated | Self::Failed)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Running => "Running",
            Self::WaitingApproval => "Waiting approval",
            Self::WaitingDecision => "Waiting decision",
            Self::PausedBudget => "Paused (budget)",
            Self::PausedByUser => "Paused (you)",
            Self::Conflict => "Conflict",
            Self::Completed => "Completed",
            Self::Terminated => "Terminated",
            Self::Failed => "Failed",
        }
    }
}

/// One agent run, in its own worktree.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Worker {
    pub slug: String,
    pub agent: AgentId,
    pub model: Option<String>,
    pub status: WorkerStatus,
    /// Context window used, 0–100.
    pub ctx_pct: u8,
    pub worktree: Option<String>,
    pub disk_bytes: u64,
    pub quest: Option<QuestId>,
    pub last_activity_at: Option<UnixSecs>,
    /// Spent by this worker so far, in USD.
    #[serde(default)]
    pub spend_usd: f64,
    /// Its latest progress line, as it reported it.
    #[serde(default)]
    pub progress: Option<String>,
    /// The checks it last reported running.
    #[serde(default)]
    pub checks: Option<Checks>,
}

/// One entry in a worker's history, oldest first: what it printed and reported, and what
/// happened to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerLine {
    pub at: UnixSecs,
    pub kind: WorkerLineKind,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerLineKind {
    Started,
    /// What the agent wrote.
    Output,
    Progress,
    ChecksPassed,
    ChecksFailed,
    /// The user's answer to its question.
    Answer,
    /// A message the user wrote to it.
    User,
    Finished,
    Failed,
    /// Anything else Bellona noted.
    Note,
}

/// Checks a worker ran (tests, builds, linters) and said how they went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checks {
    pub passed: bool,
    /// What it ran and what happened, in its words.
    pub summary: String,
}

/// Where a quest is. Ordered, so `stage <= Stage::Planning` means "still being routed".
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Intake,
    Planning,
    Building,
    Review,
    PrOpen,
    Ci,
    Merged,
    /// Finished without merging: its workers changed nothing, or the user closed it.
    Closed,
}

impl Stage {
    pub const ALL: [Stage; 7] = [
        Stage::Intake,
        Stage::Planning,
        Stage::Building,
        Stage::Review,
        Stage::PrOpen,
        Stage::Ci,
        Stage::Merged,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Intake => "Intake",
            Self::Planning => "Planning",
            Self::Building => "Building",
            Self::Review => "Review",
            Self::PrOpen => "PR open",
            Self::Ci => "CI",
            Self::Merged => "Merged",
            Self::Closed => "Done",
        }
    }

    /// Nothing more happens to it: merged, or closed.
    pub fn is_done(self) -> bool {
        self >= Self::Merged
    }
}

/// Why a quest isn't simply moving forward.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SideState {
    Needs,
    Conflict,
    Paused,
    Blocked,
    Failed,
    /// The user cancelled it: done, not failed.
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CiState {
    Green,
    Failing,
    Pending,
}

/// CodeRabbit's (or another reviewer's) verdict on a PR.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewState {
    Approved,
    Pending,
    ChangesRequested,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    pub num: u32,
    /// `owner/name`.
    pub repo: String,
    pub branch: String,
    pub coordinator: CoordinatorId,
    pub ci: CiState,
    pub review: ReviewState,
    pub findings: Option<u32>,
    pub merged: bool,
    /// Review asked for changes, or CI failed after the PR opened. Merging a reworked PR
    /// earns no XP.
    pub reworked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Linear,
    GitHub,
    Slack,
    Sentry,
    Jira,
    Text,
}

/// One piece of work, from a ticket or message to merged PRs. Done when every PR is merged.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Quest {
    pub id: QuestId,
    pub title: String,
    /// The source's own label, such as `"LIN-482"`.
    pub source: String,
    pub source_kind: SourceKind,
    pub projects: Vec<ProjectId>,
    pub coordinators: Vec<CoordinatorId>,
    pub stage: Stage,
    pub side: Option<SideState>,
    pub paused: bool,
    pub prs: Vec<PullRequest>,
    /// Newest first.
    pub events: Vec<QuestEvent>,
    /// Spent on this quest so far, in USD.
    #[serde(default)]
    pub spend_usd: f64,
    /// The orchestrator's estimate when it routed the quest, in USD.
    #[serde(default)]
    pub estimate_usd: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Dispatch,
    Decision,
    Question,
    Pr,
    Ci,
    Merged,
    Contract,
    Review,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestEvent {
    pub id: String,
    pub at: UnixSecs,
    pub kind: EventKind,
    /// The bold word in the feed, such as `"PR opened"`.
    pub verb: String,
    pub text: String,
    pub by: Actor,
}

/// Who did something.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Actor {
    pub kind: ActorKind,
    /// The coordinator, worker, rule or reviewer id; `None` for the orchestrator and user.
    pub id: Option<String>,
}

impl Actor {
    pub fn new(kind: ActorKind, id: impl Into<String>) -> Self {
        Self {
            kind,
            id: Some(id.into()),
        }
    }

    pub fn orchestrator() -> Self {
        Self {
            kind: ActorKind::Orchestrator,
            id: None,
        }
    }

    pub fn user() -> Self {
        Self {
            kind: ActorKind::User,
            id: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    Orchestrator,
    Dispatcher,
    Coordinator,
    Worker,
    Rule,
    User,
    Reviewer,
}

/// What a waiting item is about. Declared in triage order: the derived `Ord` is the sort
/// order of the Needs-you list (conflict first, access last).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeedKind {
    Conflict,
    Sandbox,
    Approval,
    Pr,
    Limit,
    Question,
    Budget,
    Access,
    /// A coordinator reached a level; the answer may become an Autonomy rule.
    Level,
}

impl NeedKind {
    pub const ALL: [NeedKind; 9] = [
        NeedKind::Conflict,
        NeedKind::Sandbox,
        NeedKind::Approval,
        NeedKind::Pr,
        NeedKind::Limit,
        NeedKind::Question,
        NeedKind::Budget,
        NeedKind::Access,
        NeedKind::Level,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Conflict => "File conflict",
            Self::Sandbox => "Sandbox denial",
            Self::Approval => "Approval",
            Self::Pr => "PR ready",
            Self::Limit => "Usage limit",
            Self::Question => "Decision",
            Self::Budget => "Budget paused",
            Self::Access => "Cross-project",
            Self::Level => "Level up",
        }
    }

    /// The Inbox sidebar's group name.
    pub fn plural(self) -> &'static str {
        match self {
            Self::Conflict => "File conflicts",
            Self::Sandbox => "Sandbox denials",
            Self::Approval => "Approvals",
            Self::Pr => "PRs ready to merge",
            Self::Limit => "Usage limits",
            Self::Question => "Decisions",
            Self::Budget => "Budget paused",
            Self::Access => "Cross-project access",
            Self::Level => "Level-ups",
        }
    }

    /// An offer the user takes or leaves (a level-up): no reply in their own words, no
    /// "Always do this", nothing for the orchestrator to decide.
    pub fn is_offer(self) -> bool {
        self == Self::Level
    }

    /// The primary button on its Inbox card.
    pub fn primary_action(self) -> &'static str {
        match self {
            Self::Question => "Answer",
            Self::Approval => "Approve",
            Self::Pr => "Merge",
            Self::Limit | Self::Budget => "Apply",
            Self::Conflict => "Resolve",
            Self::Sandbox => "Decide",
            Self::Access => "Send request",
            Self::Level => "Decide",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeedState {
    #[default]
    Open,
    Snoozed,
    Delegated,
    Answered,
}

/// Something only the user can decide. It reached them through the escalation chain
/// (worker → coordinator → orchestrator → user) because a rule said so.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Need {
    pub id: NeedId,
    pub kind: NeedKind,
    pub asker: Asker,
    pub question: String,
    pub why: Why,
    pub options: Vec<String>,
    /// Index into `options`.
    pub recommended: usize,
    /// What is held up while this waits.
    pub blocked: Vec<String>,
    pub created_at: UnixSecs,
    /// The coordinator it belongs to (drives the `!` on the map).
    pub coordinator: CoordinatorId,
    pub quest: QuestId,
    pub escalated_via: Option<Actor>,
    pub state: NeedState,
    pub snoozed_until: Option<UnixSecs>,
    pub answer: Option<NeedAnswer>,
    pub reminded_at: Option<UnixSecs>,
    /// Set only when a rule allows auto-answering this item.
    pub auto_answer_at: Option<UnixSecs>,
}

/// Who asked, for the mono `project › coord › worker` path.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asker {
    pub project: ProjectId,
    /// Usually a coordinator id; for conflicts, both sides (`"ios ↔ android"`).
    pub coordinator: String,
    pub worker: Option<String>,
    pub agent: Option<AgentId>,
    pub detail: Option<String>,
}

/// Why it reached the user: a rule, free text, or both.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Why {
    pub rule: Option<RuleId>,
    pub text: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeedAnswer {
    pub option: Option<usize>,
    pub text: Option<String>,
    pub by: Actor,
    pub at: UnixSecs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleSection {
    Routing,
    Review,
    Autonomy,
    Merge,
    Approval,
    Budgets,
    Limits,
    Paths,
    Accounts,
}

/// A project rule, written as a sentence and stored in structured form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub id: RuleId,
    pub project: ProjectId,
    pub section: RuleSection,
    pub sentence: String,
    pub when: String,
    pub then: String,
    pub enabled: bool,
    pub last_fired_at: Option<UnixSecs>,
    pub fired_this_week: u32,
}

/// A project's settings that aren't sentences: who may do what without asking, daily
/// budgets, worker limits, cleanup and agent accounts (Rules editor, §7G).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectPolicy {
    pub project: ProjectId,
    /// The approval mode for the orchestrator and, when they differ, coordinators and
    /// workers.
    pub approval: Autonomy,
    pub coordinator_approval: Option<Autonomy>,
    pub worker_approval: Option<Autonomy>,
    pub budgets: Vec<Budget>,
    pub max_parallel_workers: u8,
    /// Archive a worker's worktree when its PR merges.
    pub archive_on_merge: bool,
    /// Delete a branch once its PR has merged (never an unmerged one).
    pub delete_branch_on_merge: bool,
    /// Answer a stale item with its recommendation after this many minutes. Off when
    /// `None`; never for the kinds in [`crate::rules::NEVER_AUTO_ANSWER`].
    pub auto_answer_after_min: Option<u32>,
    pub accounts: Vec<AccountPin>,
    pub on_window_limit: WindowAction,
}

impl Default for ProjectPolicy {
    fn default() -> Self {
        Self {
            project: String::new(),
            approval: Autonomy::AskOnWrite,
            coordinator_approval: None,
            worker_approval: None,
            budgets: Vec::new(),
            max_parallel_workers: 4,
            archive_on_merge: false,
            delete_branch_on_merge: false,
            auto_answer_after_min: None,
            accounts: Vec::new(),
            on_window_limit: WindowAction::Ask,
        }
    }
}

/// A daily spending cap.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Budget {
    /// What it caps: a project, coordinator or quest id.
    pub scope: String,
    /// How the Budgets table names the scope.
    pub label: String,
    pub cap_usd: f64,
    pub used_usd: f64,
    /// Pause the scope's workers at the cap (else only ask).
    pub pause: bool,
}

/// The account an agent's workers use in a project, and the one to fall back on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountPin {
    pub agent: AgentId,
    pub account: Option<AccountId>,
    pub fallback: Option<AccountId>,
}

/// What happens when an account's usage window runs out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowAction {
    #[default]
    Ask,
    /// Move new work to the fallback account.
    Switch,
    /// Hold new work until the window resets.
    Pause,
}

impl WindowAction {
    pub const ALL: [Self; 3] = [Self::Ask, Self::Switch, Self::Pause];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ask => "Ask me",
            Self::Switch => "Switch to the fallback",
            Self::Pause => "Pause new work",
        }
    }
}

/// What cleanup did today.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cleanup {
    pub worktrees_archived: u32,
    pub branches_deleted: u32,
    pub bytes_freed: u64,
}
