//! The orchestrator's agent tools: read-only views of the Command Center for an MCP server
//! (such as Bellona's unified one) to serve, so any agent can ask what is waiting on the
//! user, how a quest is going, or what a coordinator knows.
//!
//! Like the terminal's and IDE's agent modules: [`tools::list`] and [`tools::parse`] turn a
//! `tools/call` into a [`Command`]; the app answers it through a [`Dispatch`] function. All
//! read-only tools can be answered straight from a [`Snapshot`] ([`answer`]);
//! `create_mate` changes the project, so the app hands it to its runtime.

use std::fmt::Write as _;
use std::sync::{Arc, mpsc};

use serde_json::{Value, json};

use crate::coordinators::CoordinatorDraft;
use crate::derive;
use crate::model::*;
use crate::record::{FeedDraft, FeedStatus};

mod crew;
mod roles;
mod settings;

pub use crew::{MATE_SETTINGS, PROJECT_SETTINGS, SettingChange, change_mate, change_policy};
pub use roles::*;
pub use settings::role_settings;

/// Hands a command to the app; the app answers once on the returned channel.
pub type Dispatch = Arc<dyn Fn(Command) -> mpsc::Receiver<ToolOutput> + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    ListNeeds,
    QuestStatus {
        quest: String,
    },
    CoordinatorBrief {
        coordinator: String,
    },
    /// Create a coordinator with its folders and guards. `project` may be empty: the
    /// app's current project.
    CreateCoordinator(Box<CoordinatorDraft>),
    ListCoordinators,
    ListEnvironments,
    /// Add an SSH machine workers can run on. The app asks the user first.
    AddEnvironment(EnvironmentDraft),
    /// The settings and lessons `caller`'s role may see.
    GetSettings {
        caller: Caller,
    },
    /// A post for the feed by `caller`.
    PostFeed {
        caller: Caller,
        draft: FeedDraft,
    },
    /// The feed as it stands, for one task or all.
    ReadFeed {
        caller: Caller,
        task: Option<String>,
    },
    /// A lesson for `caller`'s role.
    Remember {
        caller: Caller,
        lesson: String,
    },
    /// Work for a Mate, from the Captain.
    StartTask {
        caller: Caller,
        task: TaskDraft,
    },
    /// A proposed plan for the user to approve with Go before starting work (Captain).
    ProposePlan {
        caller: Caller,
        plan: Box<crate::plan::Plan>,
    },
    /// A structured plan handed up from the `plan` Mate to the Captain.
    SubmitPlan {
        caller: Caller,
        plan: Box<crate::plan::Plan>,
    },
    /// A question for the user's Inbox; the answer comes back to `caller`.
    AskUser {
        caller: Caller,
        question: QuestionDraft,
    },
    /// A Mate (`caller`) starts, messages, stops, merges or removes one of its Bots.
    Bot {
        caller: Caller,
        action: BotAction,
    },
    /// A Mate (`caller`) passes a question up to the Captain.
    AskUp {
        caller: Caller,
        question: QuestionDraft,
    },
    /// Whether an SSH machine is ready for Bots: it connects, has git and the agent
    /// (signed in), and reaches the project's git host. Only reads.
    CheckMachine {
        caller: Caller,
        machine: String,
        /// The agent to check for; `None`: the caller's.
        agent: Option<String>,
    },
    /// The Captain (`caller`) answers a question a Mate passed up (`ask`).
    AnswerMate {
        caller: Caller,
        ask: String,
        answer: String,
    },
    /// The Captain (`caller`) writes to Mate `mate`, which gets a turn on it.
    MessageMate {
        caller: Caller,
        mate: String,
        text: String,
    },
    /// The Captain (`caller`) removes Mate `mate`, once the user says yes.
    RemoveMate {
        caller: Caller,
        mate: String,
    },
    /// The Captain (`caller`) changes a setting of the project or of a Mate.
    ChangeSetting {
        caller: Caller,
        change: SettingChange,
    },
}

/// What a Mate does with its Bots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BotAction {
    /// Start a Bot on a piece of work.
    Start(BotDraft),
    /// Write to a Bot: a running one gets it when its turn ends, a finished one runs
    /// again in its worktree to pick it up.
    Message { bot: String, text: String },
    /// Stop a running Bot. Its worktree stays.
    Stop { bot: String },
    /// Merge a finished Bot's changes into its task's branch.
    Merge { bot: String },
    /// Take a Bot off the list (and its chat), and delete its worktree when
    /// `delete_worktree`.
    Remove { bot: String, delete_worktree: bool },
    /// Answer the question a Bot is waiting on.
    Answer { bot: String, answer: String },
}

/// A Bot a Mate starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotDraft {
    /// What the Bot does, in full.
    pub task: String,
    /// The task (quest) it is part of; `None`: the Mate's newest open one.
    pub quest: Option<String>,
    /// Where it runs, by environment name; `None`: the machine picked for the task, else
    /// the Mate's own.
    pub machine: Option<String>,
    /// Which agent runs it, by name; `None`: the Mate's.
    pub agent: Option<String>,
}

/// A task the Captain hands to a Mate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskDraft {
    pub text: String,
    /// The Mate's id.
    pub mate: String,
    /// Where its Bot runs, by environment name; `None`: the one the user picked for this
    /// message, else the Mate's machine, else this computer.
    pub machine: Option<String>,
    /// A task already handed to another Mate that this Mate works on too (a task that
    /// spans several Mates); `None`: a task of its own.
    pub quest: Option<String>,
}

/// A question for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionDraft {
    pub question: String,
    pub options: Vec<String>,
    /// Index into `options`.
    pub recommended: usize,
    /// Who asked, what they were doing, what was tried.
    pub context: String,
    /// The Captain asking for a Mate: the id of the question the Mate passed up, so the
    /// user's answer comes back with it.
    pub ask: Option<String>,
}

impl Command {
    /// The command as `caller` sends it: who is asking comes from the connection, never
    /// from the agent's arguments.
    pub fn from_caller(mut self, who: &Caller) -> Self {
        match &mut self {
            Self::GetSettings { caller }
            | Self::PostFeed { caller, .. }
            | Self::ReadFeed { caller, .. }
            | Self::Remember { caller, .. }
            | Self::StartTask { caller, .. }
            | Self::ProposePlan { caller, .. }
            | Self::SubmitPlan { caller, .. }
            | Self::AskUser { caller, .. }
            | Self::Bot { caller, .. }
            | Self::AskUp { caller, .. }
            | Self::CheckMachine { caller, .. }
            | Self::AnswerMate { caller, .. }
            | Self::MessageMate { caller, .. }
            | Self::RemoveMate { caller, .. }
            | Self::ChangeSetting { caller, .. } => *caller = who.clone(),
            _ => {}
        }
        self
    }
}

/// An SSH machine to add to Bellona's environments.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EnvironmentDraft {
    pub name: String,
    pub host: String,
    pub user: String,
    pub port: u16,
    pub identity_file: Option<String>,
}

/// The tools that only read: what the orchestrator's and coordinators' answers may use.
pub const READ_ONLY_TOOLS: &[&str] = &[
    "list_needs",
    "quest_status",
    "mate_brief",
    "list_mates",
    "list_environments",
];

/// The tools a setup coordinator's worker gets: the read-only ones and those that
/// change Bellona's setup.
pub const SETUP_TOOLS: &[&str] = &[
    "list_needs",
    "quest_status",
    "mate_brief",
    "list_mates",
    "list_environments",
    "create_mate",
    "add_environment",
];

/// A tool's current name: the older `coordinator_brief`, `list_coordinators` and
/// `create_coordinator` still work as `mate_brief`, `list_mates` and `create_mate`, and
/// `start_worker` and the like as `start_bot`.
pub fn canonical_tool(name: &str) -> &str {
    match name {
        "coordinator_brief" => "mate_brief",
        "list_coordinators" => "list_mates",
        "create_coordinator" => "create_mate",
        "start_worker" => "start_bot",
        "message_worker" => "message_bot",
        "stop_worker" => "stop_bot",
        "merge_worker" => "merge_bot",
        "remove_worker" => "remove_bot",
        other => other,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolOutput {
    pub text: String,
    pub is_error: bool,
}

impl ToolOutput {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: false,
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({ "content": [{ "type": "text", "text": self.text }], "isError": self.is_error })
    }
}

pub mod tools {
    use super::*;

    /// The tools, as `tools/list` returns them.
    pub fn list() -> Value {
        let read_only = json!({ "readOnlyHint": true, "openWorldHint": false });
        json!({ "tools": [
            {
                "name": "list_needs",
                "title": "List what waits on the user",
                "description": "Lists the items waiting on the user in triage order (conflicts first): kind, who asked, the question, the options with the recommended one, why it reached the user, and how long it has waited.",
                "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
                "annotations": read_only,
            },
            {
                "name": "quest_status",
                "title": "Quest status",
                "description": "One quest's stage, coordinators, PRs with CI and review state, and its recent events, newest first.",
                "inputSchema": { "type": "object", "properties": {
                    "quest": { "type": "string", "description": "The quest id, e.g. \"q-csv\", or part of its title." },
                }, "required": ["quest"], "additionalProperties": false },
                "annotations": read_only,
            },
            {
                "name": "mate_brief",
                "title": "Mate brief",
                "description": "A Mate's (coordinator's) area, default agent and autonomy, budget and usage window, its Bots (workers) and their status, and its memory brief.",
                "inputSchema": { "type": "object", "properties": {
                    "mate": { "type": "string", "description": "The Mate's id, e.g. \"billing\"." },
                }, "required": ["mate"], "additionalProperties": false },
                "annotations": read_only,
            },
            {
                "name": "list_mates",
                "title": "List Mates",
                "description": "Every Mate (coordinator): its id, project, the folders it owns, the words that send tasks to it, its agent and how far its Bots (workers) may go without asking.",
                "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
                "annotations": read_only,
            },
            {
                "name": "list_environments",
                "title": "List environments",
                "description": "The machines workers can run on: this computer, and the SSH machines and cloud environments in Bellona's settings, by name and kind.",
                "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
                "annotations": read_only,
            },
            {
                "name": "add_environment",
                "title": "Add an SSH machine",
                "description": "Adds an SSH machine to Bellona's environments, so workers can run there (\"on <name>\" in a task). The user confirms it in their Inbox first; the reply says it's waiting.",
                "inputSchema": { "type": "object", "properties": {
                    "name": { "type": "string", "description": "What to call it, e.g. \"sso-devbox\"." },
                    "host": { "type": "string", "description": "Its host name or address." },
                    "user": { "type": "string", "description": "The SSH user; leave out for the default." },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535, "description": "The SSH port; 22 when left out." },
                    "identity_file": { "type": "string", "description": "A private key file on this computer, e.g. \"~/.ssh/id_ed25519\"; leave out for the SSH defaults." },
                }, "required": ["name", "host"], "additionalProperties": false },
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
            },
            {
                "name": "create_mate",
                "title": "Create a Mate",
                "description": "Creates a Mate (a coordinator): an owner for one area of a project that runs Bots (workers) there. Use it when the user asks for one, or when a task belongs to an area no coordinator owns. An area is folders, or a topic that isn't one folder (SSO, onboarding, billing emails): for a topic give its keywords and a brief and no folders. Give it any boundaries the user set: folders it must skip, paths its workers may never change, an approval cap, a daily spending cap, a worker limit, whether merges need the user, and standing instructions. Saved to the project's .bellona/project.json; the user can edit it in the Command Center.",
                "inputSchema": { "type": "object", "properties": {
                    "name": { "type": "string", "description": "A short name, e.g. \"payments\". Its id is made from it." },
                    "folders": { "type": "array", "items": { "type": "string" }, "description": "Globs it owns, relative to the project, e.g. [\"services/payments/**\"]. Leave out for a topic coordinator." },
                    "project": { "type": "string", "description": "The project id; leave out for the current one." },
                    "exclude": { "type": "array", "items": { "type": "string" }, "description": "Globs inside its folders it doesn't own: writing there asks the user." },
                    "protected": { "type": "array", "items": { "type": "string" }, "description": "Globs its workers may never change." },
                    "agent": { "type": "string", "description": "The agent its workers run (an onboarded agent id such as \"claude\" or \"codex\"); leave out to follow the project's routing." },
                    "autonomy": { "type": "string", "enum": ["read_only_plan", "ask_on_write", "scoped_auto_approve", "full_access"], "description": "The most its workers may do without asking." },
                    "budget_usd": { "type": "integer", "minimum": 1, "description": "What its workers may spend a day, in USD." },
                    "max_workers": { "type": "integer", "minimum": 1, "maximum": 32, "description": "How many of its workers run at once." },
                    "ask_before_merge": { "type": "boolean", "description": "Ask the user before any of its PRs merges." },
                    "brief": { "type": "string", "description": "Standing instructions given to every worker it starts." },
                    "keywords": { "type": "array", "items": { "type": "string" }, "description": "Words that send a task to it, e.g. [\"stripe\", \"refunds\"]. A topic coordinator needs them." },
                    "environment": { "type": "string", "description": "The environment its workers run on, by its name in list_environments (e.g. an SSH devbox), unless a task says where. Leave out for this computer. Add the machine with add_environment first if it isn't listed." },
                }, "required": ["name"], "additionalProperties": false },
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
            },
        ]})
    }

    /// A `create_mate` call's arguments as a draft.
    fn draft(arguments: &Value) -> Result<CoordinatorDraft, String> {
        let text = |key: &str| {
            arguments
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_string()
        };
        let list = |key: &str| -> Vec<String> {
            arguments
                .get(key)
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(Into::into)
                        .collect()
                })
                .unwrap_or_default()
        };
        let autonomy = match text("autonomy").as_str() {
            "" => None,
            other => Some(
                serde_json::from_value::<Autonomy>(Value::String(other.into()))
                    .map_err(|_| format!("`autonomy` can't be `{other}`"))?,
            ),
        };
        let number = |key: &str| arguments.get(key).and_then(Value::as_u64);
        Ok(CoordinatorDraft {
            project: text("project"),
            id: None,
            title: text("name"),
            scope: list("folders"),
            agent: Some(text("agent")).filter(|a| !a.is_empty()),
            brief: text("brief"),
            guards: Guards {
                exclude: list("exclude"),
                protected: list("protected"),
                autonomy_cap: autonomy,
                budget_usd: number("budget_usd").and_then(|n| u32::try_from(n).ok()),
                max_workers: number("max_workers").map(|n| n.clamp(1, 32) as u8),
                ask_before_merge: arguments
                    .get("ask_before_merge")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                keywords: list("keywords"),
                agent: Some(text("agent")).filter(|a| !a.is_empty()),
                created_by: Some(ActorKind::Orchestrator),
                environment: Some(text("environment")).filter(|e| !e.is_empty()),
            },
        })
    }

    /// Turns a `tools/call` into a [`Command`].
    pub fn parse(name: &str, arguments: &Value) -> Result<Command, String> {
        let string = |key: &str| -> Result<String, String> {
            arguments
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(Into::into)
                .ok_or_else(|| format!("`{key}` is required"))
        };
        match name {
            "list_needs" => Ok(Command::ListNeeds),
            "quest_status" => Ok(Command::QuestStatus {
                quest: string("quest")?,
            }),
            // The older names (`coordinator_brief`, `create_coordinator`,
            // `list_coordinators`) still work.
            "mate_brief" | "coordinator_brief" => Ok(Command::CoordinatorBrief {
                coordinator: string("mate").or_else(|_| string("coordinator"))?,
            }),
            "create_mate" | "create_coordinator" => {
                string("name")?;
                Ok(Command::CreateCoordinator(Box::new(draft(arguments)?)))
            }
            "list_mates" | "list_coordinators" => Ok(Command::ListCoordinators),
            "list_environments" => Ok(Command::ListEnvironments),
            "add_environment" => {
                let optional = |key: &str| {
                    arguments
                        .get(key)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                };
                let port = match arguments.get("port").and_then(Value::as_u64) {
                    None => 22,
                    Some(p) => u16::try_from(p)
                        .ok()
                        .filter(|p| *p > 0)
                        .ok_or("`port` must be 1 to 65535")?,
                };
                Ok(Command::AddEnvironment(EnvironmentDraft {
                    name: string("name")?,
                    host: string("host")?,
                    user: optional("user").unwrap_or_default(),
                    port,
                    identity_file: optional("identity_file"),
                }))
            }
            "get_settings" => Ok(Command::GetSettings {
                caller: Caller::default(),
            }),
            "post_feed" => {
                let status = string("status")?;
                Ok(Command::PostFeed {
                    caller: Caller::default(),
                    draft: FeedDraft {
                        task: string("task")?,
                        status: FeedStatus::parse(&status)
                            .ok_or_else(|| format!("`status` can't be `{status}`"))?,
                        text: string("text")?,
                        replaces: string("replaces").ok(),
                    },
                })
            }
            "read_feed" => Ok(Command::ReadFeed {
                caller: Caller::default(),
                task: string("task").ok(),
            }),
            "remember" => Ok(Command::Remember {
                caller: Caller::default(),
                lesson: string("lesson")?,
            }),
            "start_task" => Ok(Command::StartTask {
                caller: Caller::default(),
                task: TaskDraft {
                    text: string("text")?,
                    mate: string("mate")?,
                    machine: string("machine").ok(),
                    quest: string("quest").ok(),
                },
            }),
            "propose_plan" => Ok(Command::ProposePlan {
                caller: Caller::default(),
                plan: Box::new(parse_plan_arg(arguments)?),
            }),
            "submit_plan" => Ok(Command::SubmitPlan {
                caller: Caller::default(),
                plan: Box::new(parse_plan_arg(arguments)?),
            }),
            "ask_user" => Ok(Command::AskUser {
                caller: Caller::default(),
                question: QuestionDraft {
                    ask: string("ask").ok(),
                    ..question_draft(arguments)?
                },
            }),
            "ask_up" => Ok(Command::AskUp {
                caller: Caller::default(),
                question: question_draft(arguments)?,
            }),
            "check_machine" => Ok(Command::CheckMachine {
                caller: Caller::default(),
                machine: string("machine")?,
                agent: string("agent").ok(),
            }),
            "answer_mate" => Ok(Command::AnswerMate {
                caller: Caller::default(),
                ask: string("ask")?,
                answer: string("answer")?,
            }),
            "answer_bot" => Ok(Command::Bot {
                caller: Caller::default(),
                action: BotAction::Answer {
                    bot: string("bot")?,
                    answer: string("answer")?,
                },
            }),
            "start_bot" | "start_worker" => Ok(Command::Bot {
                caller: Caller::default(),
                action: BotAction::Start(BotDraft {
                    task: string("task")?,
                    quest: string("quest").ok(),
                    machine: string("machine").ok(),
                    agent: string("agent").ok(),
                }),
            }),
            "message_bot" | "message_worker" => Ok(Command::Bot {
                caller: Caller::default(),
                action: BotAction::Message {
                    bot: string("bot")?,
                    text: string("text")?,
                },
            }),
            "stop_bot" | "stop_worker" => Ok(Command::Bot {
                caller: Caller::default(),
                action: BotAction::Stop {
                    bot: string("bot")?,
                },
            }),
            "merge_bot" | "merge_worker" => Ok(Command::Bot {
                caller: Caller::default(),
                action: BotAction::Merge {
                    bot: string("bot")?,
                },
            }),
            "remove_bot" | "remove_worker" => Ok(Command::Bot {
                caller: Caller::default(),
                action: BotAction::Remove {
                    bot: string("bot")?,
                    delete_worktree: arguments
                        .get("delete_worktree")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                },
            }),
            other => crew::parse(other, arguments)
                .unwrap_or_else(|| Err(format!("Unknown tool `{other}`"))),
        }
    }

    /// The tools only Bellona's own agents get, on a connection that says which role
    /// it is: reading their settings and lessons, the feed, and saving lessons.
    pub fn role_list() -> Value {
        let read_only = json!({ "readOnlyHint": true, "openWorldHint": false });
        let writes = json!({ "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false });
        let statuses: Vec<&str> = FeedStatus::ALL.iter().map(|s| s.as_str()).collect();
        let mut list = json!({ "tools": [
            {
                "name": "get_settings",
                "title": "Your settings and lessons",
                "description": "The settings your role may see (the user's rules, approval, budgets, limits, cleanup, your folders and guards, the machines you may use) and the lessons your role has saved. Read them at the start of every turn and follow them: nothing else checks them for you. Secrets are never included.",
                "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
                "annotations": read_only,
            },
            {
                "name": "post_feed",
                "title": "Post to the feed",
                "description": "Posts a readable update about one task to the user's feed, with its status. The board is built from the latest status of each task. To update your last post about a task, pass its id as `replaces` instead of adding another.",
                "inputSchema": { "type": "object", "properties": {
                    "task": { "type": "string", "description": "The task this is about: its quest id or a short stable name, the same in every post about it." },
                    "status": { "type": "string", "enum": statuses, "description": "Where the task stands now." },
                    "text": { "type": "string", "description": "What changed and what is next, in plain words for the user. No raw logs." },
                    "replaces": { "type": "string", "description": "The id of your earlier post this one takes the place of." },
                }, "required": ["task", "status", "text"], "additionalProperties": false },
                "annotations": writes,
            },
            {
                "name": "read_feed",
                "title": "Read the feed",
                "description": "The feed as it stands: the latest post for each task (posts that were replaced are left out), newest first, with ids, authors and statuses.",
                "inputSchema": { "type": "object", "properties": {
                    "task": { "type": "string", "description": "Only this task's posts; leave out for all." },
                }, "additionalProperties": false },
                "annotations": read_only,
            },
            {
                "name": "start_task",
                "title": "Start a task",
                "description": "Hands one piece of work to a Mate (coordinator), which plans it and starts Bots (workers) for it. Call it once per piece of work, including work named earlier in the conversation. Pick the Mate that owns the work (list_mates); create one first with create_mate if none does. Work that spans several Mates is one task: start it on the first Mate, then call start_task for each other Mate with its share and that task's id as `quest`; you'll then get the Mates' posts about it to roll up.",
                "inputSchema": { "type": "object", "properties": {
                    "text": { "type": "string", "description": "The task in full, as the Mate should get it: what to do, and anything the user said about it." },
                    "mate": { "type": "string", "description": "The Mate's id, from list_mates." },
                    "machine": { "type": "string", "description": "Where its Bot runs, by its name in list_environments, when the user said so. Leave out for the machine the user picked, else the Mate's own." },
                    "quest": { "type": "string", "description": "When the work spans several Mates: the task id start_task gave for the first Mate's share, so this Mate's share joins that task. Leave out for a task of its own." },
                }, "required": ["text", "mate"], "additionalProperties": false },
                "annotations": writes,
            },
            {
                "name": "propose_plan",
                "title": "Propose a plan",
                "description": "Captain only: publishes a structured plan on the map and in chat, waiting for the user to press Go. Accepts either the rich shape (title, goal, summary, steps, risks, open_questions) or the legacy {tasks: [{text, mate?, reason?}]} form. Do NOT call start_task for these steps until the user presses Go.",
                "inputSchema": { "type": "object", "properties": {
                    "title": { "type": "string", "description": "Short plan title." },
                    "goal": { "type": "string", "description": "The user's goal in one line." },
                    "summary": { "type": "string", "description": "Short overview of the approach." },
                    "steps": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "title": { "type": "string" },
                                "scope": { "type": "string" },
                                "mate": { "type": "string" },
                                "needs_new_mate": { "type": "boolean" },
                                "reason": { "type": "string" },
                                "effort": { "type": "string" },
                                "depends_on": { "type": "array", "items": { "type": "string" } }
                            },
                            "required": ["title"],
                            "additionalProperties": false
                        }
                    },
                    "tasks": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "text": { "type": "string" },
                                "mate": { "type": "string" },
                                "reason": { "type": "string" }
                            },
                            "required": ["text"],
                            "additionalProperties": false
                        },
                        "description": "Legacy form: ordered tasks."
                    },
                    "risks": { "type": "array", "items": { "type": "string" } },
                    "open_questions": { "type": "array", "items": { "type": "string" } }
                }, "additionalProperties": false },
                "annotations": writes,
            },
            {
                "name": "submit_plan",
                "title": "Submit a drafted plan",
                "description": "Plan Mate only: hands a complete structured plan (title, goal, summary, steps, risks, open_questions) back to the Captain so it can publish it to the user with propose_plan. Never edits code.",
                "inputSchema": { "type": "object", "properties": {
                    "title": { "type": "string" },
                    "goal": { "type": "string" },
                    "summary": { "type": "string" },
                    "steps": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "title": { "type": "string" },
                                "scope": { "type": "string" },
                                "mate": { "type": "string" },
                                "needs_new_mate": { "type": "boolean" },
                                "reason": { "type": "string" },
                                "effort": { "type": "string" },
                                "depends_on": { "type": "array", "items": { "type": "string" } }
                            },
                            "required": ["title"],
                            "additionalProperties": false
                        }
                    },
                    "tasks": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "text": { "type": "string" },
                                "mate": { "type": "string" },
                                "reason": { "type": "string" }
                            },
                            "required": ["text"],
                            "additionalProperties": false
                        }
                    },
                    "risks": { "type": "array", "items": { "type": "string" } },
                    "open_questions": { "type": "array", "items": { "type": "string" } }
                }, "additionalProperties": false },
                "annotations": writes,
            },
            {
                "name": "ask_user",
                "title": "Ask the user",
                "description": "Puts a question in the user's Inbox when only they can decide, with options and the one you recommend. Their answer comes back to you as a new message. Don't ask what your settings, lessons or the conversation already answer.",
                "inputSchema": { "type": "object", "properties": {
                    "question": { "type": "string", "description": "One short question." },
                    "options": { "type": "array", "items": { "type": "string" }, "description": "The choices, shortest first; the user can also type their own." },
                    "recommended": { "type": "integer", "minimum": 0, "description": "Which option you recommend, counting from 0." },
                    "context": { "type": "string", "description": "Who asked, what they were doing and what was tried, in a sentence or two." },
                    "ask": { "type": "string", "description": "Captain only: the id of the Mate's question you are asking for (from ask_up), so the answer comes back with it." },
                }, "required": ["question"], "additionalProperties": false },
                "annotations": writes,
            },
            {
                "name": "ask_up",
                "title": "Ask the Captain",
                "description": "Passes a question you can't answer from your settings, lessons or the task up to the Captain, with your summary. The Captain answers it or asks the user; the answer comes back to you as a new message. Ask the user directly (ask_user) only when your settings say to.",
                "inputSchema": { "type": "object", "properties": {
                    "question": { "type": "string", "description": "One short question." },
                    "options": { "type": "array", "items": { "type": "string" }, "description": "The choices, shortest first." },
                    "recommended": { "type": "integer", "minimum": 0, "description": "Which option you recommend, counting from 0." },
                    "context": { "type": "string", "description": "Who asked (which Bot), what it was doing and what was tried, in a sentence or two." },
                }, "required": ["question"], "additionalProperties": false },
                "annotations": writes,
            },
            {
                "name": "check_machine",
                "title": "Check a machine",
                "description": "Checks whether an SSH machine is ready for Bots: it connects with SSH keys, has git and the agent installed and signed in, and can get this project from its git host. Only reads; it changes nothing there. Run it before the first Bot on a machine, and when a Bot there fails. The report says what's missing and who can fix it.",
                "inputSchema": { "type": "object", "properties": {
                    "machine": { "type": "string", "description": "The machine's name, from list_environments." },
                    "agent": { "type": "string", "description": "The agent to check for, by name. Leave out for yours." },
                }, "required": ["machine"], "additionalProperties": false },
                "annotations": { "readOnlyHint": true, "openWorldHint": true },
            },
            {
                "name": "answer_mate",
                "title": "Answer a Mate",
                "description": "Answers a question a Mate passed up with ask_up, by its id. The answer goes back to the Mate, which passes it on.",
                "inputSchema": { "type": "object", "properties": {
                    "ask": { "type": "string", "description": "The question's id, from the message that brought it." },
                    "answer": { "type": "string", "description": "The answer, in a sentence or two." },
                }, "required": ["ask", "answer"], "additionalProperties": false },
                "annotations": writes,
            },
            {
                "name": "answer_bot",
                "title": "Answer a Bot",
                "description": "Answers the question one of your Bots is waiting on; it picks up from there. Answer from your settings, lessons and the task; if they don't say, ask_up (or ask_user when your settings say to) and answer once you hear back.",
                "inputSchema": { "type": "object", "properties": {
                    "bot": { "type": "string", "description": "The Bot's name, from mate_brief." },
                    "answer": { "type": "string", "description": "The answer, as the Bot should read it." },
                }, "required": ["bot", "answer"], "additionalProperties": false },
                "annotations": writes,
            },
            {
                "name": "start_bot",
                "title": "Start a Bot",
                "description": "Starts one of your Bots (workers) on a piece of work, in its own worktree, on this computer or an SSH machine. Split a task into pieces that can run side by side and start a Bot for each, up to your settings' limit. You hear when each one ends.",
                "inputSchema": { "type": "object", "properties": {
                    "task": { "type": "string", "description": "What this Bot does, in full: it sees nothing else." },
                    "quest": { "type": "string", "description": "The task (quest id) it is part of. Leave out for your newest open task." },
                    "machine": { "type": "string", "description": "Where it runs, by its name in list_environments. Leave out for the machine picked for the task, else your own." },
                    "agent": { "type": "string", "description": "Which agent runs it, by name, when your settings allow another. Leave out for yours." },
                }, "required": ["task"], "additionalProperties": false },
                "annotations": writes,
            },
            {
                "name": "message_bot",
                "title": "Message a Bot",
                "description": "Writes to one of your Bots: a running one gets it when its turn ends, a finished one runs again in its worktree to pick it up.",
                "inputSchema": { "type": "object", "properties": {
                    "bot": { "type": "string", "description": "The Bot's name, from mate_brief." },
                    "text": { "type": "string", "description": "What to tell it." },
                }, "required": ["bot", "text"], "additionalProperties": false },
                "annotations": writes,
            },
            {
                "name": "stop_bot",
                "title": "Stop a Bot",
                "description": "Stops one of your running Bots. Its worktree and changes stay until you remove it.",
                "inputSchema": { "type": "object", "properties": {
                    "bot": { "type": "string", "description": "The Bot's name, from mate_brief." },
                }, "required": ["bot"], "additionalProperties": false },
                "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false },
            },
            {
                "name": "merge_bot",
                "title": "Merge a Bot's work",
                "description": "Merges a finished Bot's changes into its task's branch, after the merge checks. Only when your settings and the project's merge rules let you merge on your own; otherwise ask the user first.",
                "inputSchema": { "type": "object", "properties": {
                    "bot": { "type": "string", "description": "The Bot's name, from mate_brief." },
                }, "required": ["bot"], "additionalProperties": false },
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
            },
            {
                "name": "remove_bot",
                "title": "Remove a Bot",
                "description": "Takes a Bot that is done off your list, with its chat. Stops it first if it is still running. With delete_worktree its worktree goes too; its branch is kept. Follow your cleanup settings, or ask the user.",
                "inputSchema": { "type": "object", "properties": {
                    "bot": { "type": "string", "description": "The Bot's name, from mate_brief." },
                    "delete_worktree": { "type": "boolean", "description": "Also delete its worktree folder." },
                }, "required": ["bot"], "additionalProperties": false },
                "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false },
            },
            {
                "name": "remember",
                "title": "Save a lesson",
                "description": "Saves a lesson for your role, so a similar question is handled without asking next time: what happened and what to do. Use it after the user answers a question. Lessons come back in get_settings.",
                "inputSchema": { "type": "object", "properties": {
                    "lesson": { "type": "string", "description": "One or two sentences: the situation and what to do." },
                }, "required": ["lesson"], "additionalProperties": false },
                "annotations": writes,
            },
        ]});
        if let Some(tools) = list["tools"].as_array_mut() {
            tools.extend(crew::tools());
        }
        list
    }
}

/// A question's fields, as `ask_user` and `ask_up` take them.
fn parse_plan_arg(arguments: &Value) -> Result<crate::plan::Plan, String> {
    let opt_str = |v: &Value, k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let mut steps = Vec::new();
    if let Some(raw_steps) = arguments.get("steps").and_then(|v| v.as_array()) {
        for (i, item) in raw_steps.iter().enumerate() {
            let title = opt_str(item, "title")
                .or_else(|| opt_str(item, "text"))
                .ok_or_else(|| format!("Step {} needs a non-empty title.", i + 1))?;
            let id = opt_str(item, "id").unwrap_or_else(|| format!("s{}", i + 1));
            let scope = opt_str(item, "scope").unwrap_or_default();
            let mate = opt_str(item, "mate").or_else(|| opt_str(item, "coordinator"));
            let needs_new_mate = item
                .get("needs_new_mate")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let reason = opt_str(item, "reason");
            let effort = opt_str(item, "effort");
            let depends_on = item
                .get("depends_on")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            steps.push(crate::plan::PlanStep {
                id,
                title,
                scope,
                mate,
                needs_new_mate,
                reason,
                effort,
                depends_on,
                quest: None,
            });
        }
    } else if let Some(raw_tasks) = arguments.get("tasks").and_then(|v| v.as_array()) {
        for (i, item) in raw_tasks.iter().enumerate() {
            let title = opt_str(item, "text")
                .or_else(|| opt_str(item, "title"))
                .ok_or_else(|| format!("Task {} needs a non-empty text.", i + 1))?;
            steps.push(crate::plan::PlanStep {
                id: format!("s{}", i + 1),
                title,
                scope: String::new(),
                mate: opt_str(item, "mate").or_else(|| opt_str(item, "coordinator")),
                needs_new_mate: false,
                reason: opt_str(item, "reason"),
                effort: None,
                depends_on: Vec::new(),
                quest: None,
            });
        }
    }
    if steps.is_empty() {
        return Err("Provide at least one item in `steps` (or legacy `tasks`).".to_string());
    }
    let title = opt_str(arguments, "title").unwrap_or_else(|| {
        if steps.len() == 1 {
            steps[0].title.clone()
        } else {
            format!("{} (+{} more)", steps[0].title, steps.len() - 1)
        }
    });
    let risks = arguments
        .get("risks")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let open_questions = arguments
        .get("open_questions")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .enumerate()
                .filter_map(|(i, x)| {
                    if let Some(s) = x.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        Some(crate::plan::PlanQuestion {
                            id: format!("q{}", i + 1),
                            question: s.to_string(),
                            answer: None,
                            need_id: None,
                        })
                    } else {
                        opt_str(x, "question").map(|q| crate::plan::PlanQuestion {
                            id: opt_str(x, "id").unwrap_or_else(|| format!("q{}", i + 1)),
                            question: q,
                            answer: opt_str(x, "answer"),
                            need_id: opt_str(x, "need_id"),
                        })
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(crate::plan::Plan {
        id: opt_str(arguments, "id").unwrap_or_default(),
        title,
        goal: opt_str(arguments, "goal").unwrap_or_default(),
        summary: opt_str(arguments, "summary").unwrap_or_default(),
        steps,
        risks,
        open_questions,
        author: String::new(),
        project: None,
        line_id: None,
        drafting_quest: None,
        status: crate::plan::PlanStatus::Proposed,
        created_at: 0,
        updated_at: 0,
    })
}

fn question_draft(arguments: &Value) -> Result<QuestionDraft, String> {
    let question = arguments
        .get("question")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .ok_or("`question` is required")?
        .to_string();
    let options: Vec<String> = arguments
        .get("options")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|o| !o.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let recommended = arguments
        .get("recommended")
        .and_then(Value::as_u64)
        .map_or(0, |r| r as usize);
    Ok(QuestionDraft {
        question,
        recommended: recommended.min(options.len().saturating_sub(1)),
        options,
        context: arguments
            .get("context")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string(),
        ask: None,
    })
}

/// Answers a command from the current model.
pub fn answer(s: &Snapshot, now: UnixSecs, command: &Command) -> ToolOutput {
    match command {
        Command::ListNeeds => list_needs(s, now),
        Command::QuestStatus { quest } => quest_status(s, quest),
        Command::CoordinatorBrief { coordinator } => coordinator_brief(s, coordinator),
        Command::CreateCoordinator(_) => {
            ToolOutput::error("Creating a coordinator needs the app's runtime.")
        }
        Command::GetSettings { caller } => role_settings(s, caller, None, ""),
        Command::PostFeed { .. }
        | Command::ReadFeed { .. }
        | Command::Remember { .. }
        | Command::StartTask { .. }
        | Command::ProposePlan { .. }
        | Command::SubmitPlan { .. }
        | Command::AskUser { .. }
        | Command::Bot { .. }
        | Command::AskUp { .. }
        | Command::CheckMachine { .. }
        | Command::AnswerMate { .. }
        | Command::MessageMate { .. }
        | Command::RemoveMate { .. }
        | Command::ChangeSetting { .. } => ToolOutput::error("That needs the app's runtime."),
        Command::ListCoordinators => list_coordinators(s),
        Command::ListEnvironments => list_environments(s),
        Command::AddEnvironment(_) => {
            ToolOutput::error("Adding an environment needs the app's runtime.")
        }
    }
}

fn list_coordinators(s: &Snapshot) -> ToolOutput {
    if s.coordinators.is_empty() {
        return ToolOutput::text("There are no coordinators yet.");
    }
    let mut out = format!("{} coordinator(s):\n", s.coordinators.len());
    for c in &s.coordinators {
        let _ = write!(
            out,
            "\n- {} ({}, project {}): looks after {}",
            c.title,
            c.id,
            c.project,
            crate::coordinators::area(c)
        );
        if !c.guards.keywords.is_empty() {
            let _ = write!(out, "; tasks about {}", c.guards.keywords.join(", "));
        }
        let _ = write!(out, "; agent {}; {}", c.agent, c.autonomy.label());
        if let Some(env) = &c.guards.environment {
            let _ = write!(out, "; its workers run on {env}");
        }
        if !c.guards.protected.is_empty() {
            let _ = write!(out, "; never changes {}", c.guards.protected.join(", "));
        }
    }
    ToolOutput::text(out)
}

fn list_environments(s: &Snapshot) -> ToolOutput {
    let mut out = String::from("Where workers can run:\n");
    if !s
        .environments
        .iter()
        .any(|e| e.kind == RunEnvironmentKind::Local)
    {
        out.push_str("\n- This computer (local)");
    }
    for e in &s.environments {
        let kind = match e.kind {
            RunEnvironmentKind::Local => "local",
            RunEnvironmentKind::Ssh => "SSH",
            RunEnvironmentKind::Cloud => "cloud, not for workers yet",
        };
        let _ = write!(out, "\n- {} ({kind})", e.name);
    }
    ToolOutput::text(out)
}

fn list_needs(s: &Snapshot, now: UnixSecs) -> ToolOutput {
    let needs = derive::open_needs(s, now);
    if needs.is_empty() {
        return ToolOutput::text("Nothing is waiting on the user.");
    }
    let mut out = format!("{} item(s) waiting on the user:\n", needs.len());
    for n in needs {
        let mut who = format!("{} › {}", n.asker.project, n.asker.coordinator);
        if let Some(w) = &n.asker.worker {
            let _ = write!(who, " › {w}");
        }
        let _ = writeln!(
            out,
            "\n- [{}] {} ({who}, quest {}, waiting {} min)",
            n.kind.label(),
            n.question,
            n.quest,
            (now - n.created_at).max(0) / 60
        );
        for (i, option) in n.options.iter().enumerate() {
            let rec = if i == n.recommended {
                " (recommended)"
            } else {
                ""
            };
            let _ = writeln!(out, "  {}. {option}{rec}", i + 1);
        }
        let why = [
            n.why.rule.as_deref().map(|r| format!("rule {r}")),
            n.why.text.clone(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        if !why.is_empty() {
            let _ = writeln!(out, "  Reached the user because: {why}");
        }
    }
    ToolOutput::text(out)
}

fn find_quest<'a>(s: &'a Snapshot, query: &str) -> Option<&'a Quest> {
    let q = query.to_lowercase();
    s.quest(query).or_else(|| {
        s.quests
            .iter()
            .find(|x| x.title.to_lowercase().contains(&q))
    })
}

fn quest_status(s: &Snapshot, query: &str) -> ToolOutput {
    let Some(q) = find_quest(s, query) else {
        let ids: Vec<&str> = s.quests.iter().map(|q| q.id.as_str()).collect();
        return ToolOutput::error(format!(
            "No quest matches `{query}`. Quests: {}",
            ids.join(", ")
        ));
    };
    let mut out = format!(
        "{} ({}) · {} · from {}\n",
        q.title,
        q.id,
        q.stage.label(),
        q.source
    );
    if let Some((label, _)) = derive::quest_side_pill(q) {
        let _ = writeln!(out, "Status: {label}");
    }
    if q.paused {
        out.push_str("Paused by the user\n");
    }
    let _ = writeln!(
        out,
        "Projects: {} · coordinators: {}",
        q.projects.join(", "),
        q.coordinators.join(", ")
    );
    for p in &q.prs {
        let _ = writeln!(
            out,
            "PR {}#{} ({}, {}): CI {:?}, review {:?}{}",
            p.repo,
            p.num,
            p.branch,
            p.coordinator,
            p.ci,
            p.review,
            if p.merged { ", merged" } else { "" }
        );
    }
    if !q.events.is_empty() {
        out.push_str("Recent events, newest first:\n");
        for e in q.events.iter().take(10) {
            let _ = writeln!(out, "- {}: {}", e.verb, e.text);
        }
    }
    ToolOutput::text(out)
}

fn coordinator_brief(s: &Snapshot, id: &str) -> ToolOutput {
    let Some(c) = s.coordinator(id) else {
        let ids: Vec<&str> = s.coordinators.iter().map(|c| c.id.as_str()).collect();
        return ToolOutput::error(format!(
            "No coordinator `{id}`. Coordinators: {}",
            ids.join(", ")
        ));
    };
    let fuel = derive::fuel(s, c);
    let (worktrees, bytes) = derive::worktrees(c);
    let mut out = format!(
        "{} › {} ({})\nDefault agent: {} ({}) · autonomy: {}\nBudget used today: {}% · fuel {}% (limited by {:?})\nWorktrees: {worktrees}, {:.1} GB\n",
        c.project,
        c.title,
        crate::coordinators::area(c),
        c.agent,
        c.account,
        c.autonomy.label(),
        c.budget_pct,
        fuel.pct,
        fuel.limited_by,
        bytes as f64 / (1024.0 * 1024.0 * 1024.0),
    );
    out.push_str("Workers:\n");
    for w in &c.workers {
        let _ = writeln!(
            out,
            "- {} · {} · {} · context {}%{}",
            w.slug,
            w.agent,
            derive::effective_status(s, c, w).label(),
            w.ctx_pct,
            w.quest
                .as_deref()
                .map(|q| format!(" · quest {q}"))
                .unwrap_or_default()
        );
    }
    let g = &c.guards;
    if !g.exclude.is_empty() {
        let _ = writeln!(out, "Skips (writing there asks): {}", g.exclude.join(", "));
    }
    if !g.protected.is_empty() {
        let _ = writeln!(out, "Never changes: {}", g.protected.join(", "));
    }
    if let Some(cap) = g.autonomy_cap {
        let _ = writeln!(out, "Approval cap: {}", cap.label());
    }
    if let Some(usd) = g.budget_usd {
        let _ = writeln!(out, "Spending cap: ${usd} a day");
    }
    if let Some(n) = g.max_workers {
        let _ = writeln!(out, "Workers at once: at most {n}");
    }
    if g.ask_before_merge {
        out.push_str("Asks the user before each merge\n");
    }
    if !c.memory.brief.is_empty() {
        let _ = write!(out, "Brief:\n{}\n", c.memory.brief);
    }
    ToolOutput::text(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{NOW, Scenario, snapshot};

    #[test]
    fn every_listed_tool_parses() {
        let list = tools::list();
        for tool in list["tools"].as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            let args = json!({
                "quest": "q-csv", "coordinator": "web", "name": "payments",
                "folders": ["services/payments/**"], "host": "sso.lan",
            });
            assert!(tools::parse(name, &args).is_ok(), "{name}");
        }
        assert_eq!(
            tools::parse(
                "add_environment",
                &json!({ "name": "sso", "host": "sso.lan" })
            ),
            Ok(Command::AddEnvironment(EnvironmentDraft {
                name: "sso".into(),
                host: "sso.lan".into(),
                port: 22,
                ..Default::default()
            }))
        );
        assert!(
            tools::parse(
                "add_environment",
                &json!({ "name": "sso", "host": "h", "port": 0 })
            )
            .is_err()
        );
        // Every read-only tool is listed and every setup tool too.
        let names: Vec<&str> = list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(
            READ_ONLY_TOOLS
                .iter()
                .chain(SETUP_TOOLS)
                .all(|t| names.contains(t))
        );
        assert!(tools::parse("quest_status", &json!({})).is_err());
        assert!(tools::parse("nope", &json!({})).is_err());
    }

    #[test]
    fn a_mate_runs_its_bots_with_its_tools() {
        // Every role's tools are listed somewhere.
        let listed: Vec<String> = tools::list()["tools"]
            .as_array()
            .unwrap()
            .iter()
            .chain(tools::role_list()["tools"].as_array().unwrap())
            .filter_map(|t| t["name"].as_str().map(String::from))
            .collect();
        for role in Role::ALL {
            for tool in role.tools() {
                assert!(listed.iter().any(|l| l == tool), "{tool}");
            }
        }
        assert_eq!(
            tools::parse(
                "start_bot",
                &json!({ "task": "Add rate limits", "machine": "devbox" })
            ),
            Ok(Command::Bot {
                caller: Caller::default(),
                action: BotAction::Start(BotDraft {
                    task: "Add rate limits".into(),
                    quest: None,
                    machine: Some("devbox".into()),
                    agent: None,
                }),
            })
        );
        assert_eq!(
            tools::parse(
                "remove_bot",
                &json!({ "bot": "T3", "delete_worktree": true })
            ),
            Ok(Command::Bot {
                caller: Caller::default(),
                action: BotAction::Remove {
                    bot: "T3".into(),
                    delete_worktree: true,
                },
            })
        );
        assert!(tools::parse("message_bot", &json!({ "bot": "T3" })).is_err());
        // The older worker names still work, and who calls comes from the connection.
        assert_eq!(canonical_tool("stop_worker"), "stop_bot");
        let mate = Caller::coordinator("api");
        assert_eq!(
            tools::parse("stop_worker", &json!({ "bot": "T3" }))
                .unwrap()
                .from_caller(&mate),
            Command::Bot {
                caller: mate.clone(),
                action: BotAction::Stop { bot: "T3".into() },
            }
        );
    }

    #[test]
    fn create_coordinator_reads_its_guards() {
        let Ok(Command::CreateCoordinator(d)) = tools::parse(
            "create_coordinator",
            &json!({
                "name": "payments",
                "folders": ["services/payments/**", " "],
                "protected": ["services/payments/migrations/**"],
                "autonomy": "ask_on_write",
                "budget_usd": 25,
                "max_workers": 99,
                "ask_before_merge": true,
                "brief": "Keep the API stable.",
                "environment": " sso-dev ",
            }),
        ) else {
            panic!("expected a draft");
        };
        assert_eq!(d.title, "payments");
        assert_eq!(d.scope, vec!["services/payments/**"]);
        assert_eq!(d.guards.protected, vec!["services/payments/migrations/**"]);
        assert_eq!(d.guards.autonomy_cap, Some(Autonomy::AskOnWrite));
        assert_eq!(d.guards.budget_usd, Some(25));
        assert_eq!(d.guards.max_workers, Some(32));
        assert!(d.guards.ask_before_merge);
        assert_eq!(d.guards.created_by, Some(ActorKind::Orchestrator));
        assert_eq!(d.guards.environment.as_deref(), Some("sso-dev"));
        assert!(
            tools::parse(
                "create_coordinator",
                &json!({ "name": "x", "folders": [], "autonomy": "root" })
            )
            .is_err()
        );
    }

    #[test]
    fn answers_from_the_model() {
        let s = snapshot(Scenario::Normal);
        let needs = answer(&s, NOW, &Command::ListNeeds).text;
        assert!(needs.starts_with("3 item(s)"));
        assert!(needs.find("[File conflict]").unwrap() < needs.find("[Decision]").unwrap());
        assert!(needs.contains("1. Rotate it (recommended)"));

        let quest = answer(
            &s,
            NOW,
            &Command::QuestStatus {
                quest: "csv export".into(),
            },
        );
        assert!(!quest.is_error);
        assert!(quest.text.contains("acme/acme-platform#1843"));
        assert!(quest.text.contains("Status: CI failing"));

        let brief = answer(
            &s,
            NOW,
            &Command::CoordinatorBrief {
                coordinator: "billing".into(),
            },
        );
        assert!(brief.text.contains("fuel 28% (limited by Window)"));

        let missing = answer(
            &s,
            NOW,
            &Command::CoordinatorBrief {
                coordinator: "x".into(),
            },
        );
        assert!(missing.is_error && missing.text.contains("billing"));
    }
}
