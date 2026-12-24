//! The hello lines that tell callers and workers apart, and the worker instructions.

use super::*;

/// The notification a worker's bridge sends first, naming the worker.
pub const WORKER_HELLO: &str = "bellona/worker";

/// The line a worker's bridge sends before anything else.
pub fn worker_hello(scope: &WorkerScope) -> String {
    json!({
        "jsonrpc": "2.0",
        "method": WORKER_HELLO,
        "params": { "task_id": scope.task_id, "domain": scope.domain },
    })
    .to_string()
}

/// The notification a bridge may send first, naming who is on the other end
/// ("Chat · Claude Code"), so what they do in the browser can say so.
pub const CALLER_HELLO: &str = "bellona/caller";

/// The line a bridge sends to name its caller.
pub fn caller_hello(name: &str) -> String {
    json!({ "jsonrpc": "2.0", "method": CALLER_HELLO, "params": { "name": name } }).to_string()
}

/// The notification a bridge sends first when its caller may only read: the
/// orchestrator's and coordinators' answers. Such a connection sees only the Command
/// Center's read-only tools.
pub const READ_ONLY_HELLO: &str = "bellona/read-only";

/// The line a read-only bridge sends before anything else.
pub fn read_only_hello() -> String {
    json!({ "jsonrpc": "2.0", "method": READ_ONLY_HELLO }).to_string()
}

pub(super) fn is_read_only_hello(line: &str) -> bool {
    serde_json::from_str::<Value>(line.trim()).is_ok_and(|v| {
        v.get("method").and_then(Value::as_str) == Some(READ_ONLY_HELLO) && v.get("id").is_none()
    })
}

/// What a read-only caller is told when it connects.
pub(super) const READ_ONLY_INSTRUCTIONS: &str = "Bellona's Command Center, read only: what waits on the \
user (list_needs), how a quest is going (quest_status), the Mates (list_mates, \
mate_brief) and where workers can run (list_environments). You can't change anything \
here: say what you found, and for changes tell the user to ask for them as a task.";

/// The notification a bridge sends first for one of Bellona's own agents, saying its role
/// (and project, coordinator): the connection then sees that role's tools, and the
/// Command Center knows who is calling without trusting the agent's arguments.
pub const ROLE_HELLO: &str = "bellona/role";

/// The line a role's bridge sends before anything else.
pub fn role_hello(caller: &orchestrator_core::agent::Caller) -> String {
    json!({
        "jsonrpc": "2.0",
        "method": ROLE_HELLO,
        "params": {
            "role": caller.role.as_str(),
            "project": caller.project,
            "coordinator": caller.coordinator,
        },
    })
    .to_string()
}

pub(super) fn read_role_hello(line: &str) -> Option<orchestrator_core::agent::Caller> {
    use orchestrator_core::agent::{Caller, Role};
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    if v.get("method")?.as_str()? != ROLE_HELLO || v.get("id").is_some() {
        return None;
    }
    let p = v.get("params")?;
    let text = |key: &str| {
        p.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    let role = Role::parse(p.get("role")?.as_str()?)?;
    // Workers connect through the workers' socket, which names their task.
    if role == Role::Worker {
        return None;
    }
    let coordinator = text("coordinator");
    if role == Role::Coordinator && coordinator.is_none() {
        return None;
    }
    Some(Caller {
        role,
        project: text("project"),
        coordinator,
        task: None,
    })
}

/// What one of Bellona's own agents is told when it connects.
pub(super) fn role_instructions(caller: &orchestrator_core::agent::Caller) -> String {
    let skill =
        crate::skills::role_skill_name(caller.role.as_str()).map(crate::skills::builtin_skill_path);
    let mut text = format!(
        "These are Bellona's tools for you as the {} ({}). Call get_settings at the start of \
every turn: it holds the user's rules and your lessons, and nothing else checks them for you.",
        caller.role.name(),
        caller.who(),
    );
    if let Some(path) = skill {
        text.push_str(&format!(" How to do your role: {}", path.display()));
    }
    text
}

pub(super) fn read_caller_hello(line: &str) -> Option<String> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    if v.get("method")?.as_str()? != CALLER_HELLO || v.get("id").is_some() {
        return None;
    }
    let name = v.get("params")?.get("name")?.as_str()?.trim();
    (!name.is_empty()).then(|| name.chars().take(80).collect())
}

/// The client's own name from an `initialize` request (`"claude-code"`), for callers
/// whose bridge didn't name them.
pub(super) fn client_name(line: &str) -> Option<String> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    if v.get("method")?.as_str()? != "initialize" {
        return None;
    }
    let name = v.pointer("/params/clientInfo/name")?.as_str()?.trim();
    (!name.is_empty()).then(|| name.chars().take(80).collect())
}

/// A client's name as people know it (`"claude-code"` → `"Claude Code"`).
pub(super) fn client_display(client: &str) -> String {
    match client {
        "claude-code" => "Claude Code".into(),
        "codex-mcp-client" | "codex" => "Codex".into(),
        "gemini-cli-mcp-client" | "gemini-cli" => "Gemini".into(),
        other => other
            .split(['-', '_'])
            .filter(|w| !w.is_empty() && *w != "mcp" && *w != "client")
            .map(|w| {
                let mut c = w.chars();
                c.next()
                    .map(|f| f.to_uppercase().chain(c).collect::<String>())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// "Chat · Claude Code": the bridge's name for the caller and its client's.
pub(super) fn caller_name(label: Option<&str>, client: Option<&str>) -> Option<String> {
    let client = client.map(client_display).filter(|c| !c.is_empty());
    match (label, client) {
        (Some(l), Some(c)) => Some(format!("{l} · {c}")),
        (Some(l), None) => Some(l.to_string()),
        (None, c) => c,
    }
}

pub(super) fn read_worker_hello(line: &str) -> Option<WorkerScope> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    if v.get("method")?.as_str()? != WORKER_HELLO || v.get("id").is_some() {
        return None;
    }
    let p = v.get("params")?;
    Some(WorkerScope {
        task_id: p.get("task_id")?.as_str()?.to_string(),
        domain: p
            .get("domain")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}

/// Bellona's own tools a worker may call; its task and area are filled in.
pub(super) const WORKER_TOOLS: &[&str] = &[
    "bellona_heartbeat",
    "bellona_submit_evidence",
    "bellona_request_lease",
    "bellona_request_dependency",
    "bellona_ask_decision",
];

/// What a worker is told when it connects.
pub(super) fn worker_instructions(scope: Option<&WorkerScope>) -> String {
    let who = match scope {
        Some(s) if !s.domain.is_empty() => format!("task {} in the {} area", s.task_id, s.domain),
        Some(s) => format!("task {}", s.task_id),
        None => "a task".to_string(),
    };
    format!(
        "You're a Bellona worker on {who}. You work in your own git worktree, and Bellona \
reviews and merges what you change there: use your own file and shell tools for code. \
These tools report to the user's Command Center; your task and area are filled in for you.\n\
- bellona_heartbeat: a one-line progress update at each milestone.\n\
- bellona_submit_evidence: once you've run the tests or checks, whether they passed and what you ran.\n\
- bellona_request_lease: before you must change a file outside your area.\n\
- bellona_request_dependency: when another area has to change something for you.\n\
- bellona_ask_decision: when only the user can choose, instead of guessing; when you need \
them to do something you can't (sign in somewhere, run a command on their machine, look at \
something); and when your checks failed and you can't fix it. Don't only say it in your \
reply: ask, saying exactly what they need to do. The question goes to your Mate first, \
which answers it or takes it up to the user; end your turn saying what you're waiting for, and \
the answer comes back as your next message."
    )
}

/// What a worker is told once its question is in the Inbox.
pub(super) const WORKER_ASKED: &str = "Your question went to your Mate, which answers it or takes it \
up to the user. End your turn now, saying what you're waiting for. The answer comes back as \
your next message, and you continue from there.";
