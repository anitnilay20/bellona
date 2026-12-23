//! The orchestrator's agent tools: read-only views of the Command Center for an MCP server
//! (such as Bellona's unified one) to serve, so any agent can ask what is waiting on the
//! user, how a quest is going, or what a coordinator knows.
//!
//! Like the terminal's and IDE's agent modules: [`tools::list`] and [`tools::parse`] turn a
//! `tools/call` into a [`Command`]; the app answers it through a [`Dispatch`] function. All
//! read-only tools can be answered straight from a [`Snapshot`] ([`answer`]);
//! `create_coordinator` changes the project, so the app hands it to its runtime.

use std::fmt::Write as _;
use std::sync::{Arc, mpsc};

use serde_json::{Value, json};

use crate::coordinators::CoordinatorDraft;
use crate::derive;
use crate::model::*;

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
}

/// An SSH machine to add to Bellona's environments.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
    "coordinator_brief",
    "list_coordinators",
    "list_environments",
];

/// The tools a setup coordinator's worker gets: the read-only ones and those that
/// change Bellona's setup.
pub const SETUP_TOOLS: &[&str] = &[
    "list_needs",
    "quest_status",
    "coordinator_brief",
    "list_coordinators",
    "list_environments",
    "create_coordinator",
    "add_environment",
];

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
                "name": "coordinator_brief",
                "title": "Coordinator brief",
                "description": "A coordinator's area, default agent and autonomy, budget and usage window, its workers and their status, and its memory brief.",
                "inputSchema": { "type": "object", "properties": {
                    "coordinator": { "type": "string", "description": "The coordinator id, e.g. \"billing\"." },
                }, "required": ["coordinator"], "additionalProperties": false },
                "annotations": read_only,
            },
            {
                "name": "list_coordinators",
                "title": "List coordinators",
                "description": "Every coordinator: its id, project, the folders it owns, the words that send tasks to it, its agent and how far its workers may go without asking.",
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
                "name": "create_coordinator",
                "title": "Create a coordinator",
                "description": "Creates a coordinator: an owner for one area of a project that runs workers there. Use it when the user asks for one, or when a task belongs to an area no coordinator owns. An area is folders, or a topic that isn't one folder (SSO, onboarding, billing emails): for a topic give its keywords and a brief and no folders. Give it any boundaries the user set: folders it must skip, paths its workers may never change, an approval cap, a daily spending cap, a worker limit, whether merges need the user, and standing instructions. Saved to the project's .bellona/project.json; the user can edit it in the Command Center.",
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

    /// A `create_coordinator` call's arguments as a draft.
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
            "coordinator_brief" => Ok(Command::CoordinatorBrief {
                coordinator: string("coordinator")?,
            }),
            "create_coordinator" => {
                string("name")?;
                Ok(Command::CreateCoordinator(Box::new(draft(arguments)?)))
            }
            "list_coordinators" => Ok(Command::ListCoordinators),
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
            other => Err(format!("Unknown tool `{other}`")),
        }
    }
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
