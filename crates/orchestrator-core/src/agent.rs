//! The orchestrator's agent tools: read-only views of the Command Center for an MCP server
//! (such as Bellona's unified one) to serve, so any agent can ask what is waiting on the
//! user, how a quest is going, or what a coordinator knows.
//!
//! Like the terminal's and IDE's agent modules: [`tools::list`] and [`tools::parse`] turn a
//! `tools/call` into a [`Command`]; the app answers it through a [`Dispatch`] function. All
//! three tools only read, so [`answer`] can answer straight from a [`Snapshot`].

use std::fmt::Write as _;
use std::sync::{Arc, mpsc};

use serde_json::{Value, json};

use crate::derive;
use crate::model::*;

/// Hands a command to the app; the app answers once on the returned channel.
pub type Dispatch = Arc<dyn Fn(Command) -> mpsc::Receiver<ToolOutput> + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    ListNeeds,
    QuestStatus { quest: String },
    CoordinatorBrief { coordinator: String },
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
                "name": "coordinator_brief",
                "title": "Coordinator brief",
                "description": "A coordinator's area, default agent and autonomy, budget and usage window, its workers and their status, and its memory brief.",
                "inputSchema": { "type": "object", "properties": {
                    "coordinator": { "type": "string", "description": "The coordinator id, e.g. \"billing\"." },
                }, "required": ["coordinator"], "additionalProperties": false },
                "annotations": read_only,
            },
        ]})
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
    }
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
        c.scope.join(", "),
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
            let args = json!({ "quest": "q-csv", "coordinator": "web" });
            assert!(tools::parse(name, &args).is_ok(), "{name}");
        }
        assert!(tools::parse("quest_status", &json!({})).is_err());
        assert!(tools::parse("nope", &json!({})).is_err());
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
