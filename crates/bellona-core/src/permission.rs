//! The permission gate for background workers, whatever agent runs them.
//!
//! An agent asks before it runs a tool its own mode doesn't allow. The worker's backend
//! hands each ask to [`PermissionGate::decide`], with the tool's canonical name (`Read`,
//! `Edit`, `Write`, `Bash`, …) and input. The gate checks it against the worker's approval
//! mode ([`evaluate_tool_policy`]). When the mode asks, the request becomes a pending tool
//! approval in the project's state store, which the Command Center shows in the Inbox,
//! and the gate waits until it's answered there.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use serde_json::Value;

use crate::gates::{ApprovalMode, RoleApprovalPolicy, ToolCheckOutcome, evaluate_tool_policy};
use crate::state::StateStore;

/// What the gate answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// Refused, with a message for the agent.
    Deny(String),
}

/// What a tool call does, as the approval policy sees it: `read`, `write` or `shell`,
/// and its target (a path relative to the worktree, or a command). Anything it doesn't
/// know counts as `shell`, so it's asked about.
pub fn classify(tool: &str, input: &Value, worktree: &Path) -> (&'static str, String) {
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default();
    let path = |key: &str| {
        let p = Path::new(text(key));
        p.strip_prefix(worktree).unwrap_or(p).display().to_string()
    };
    match tool {
        "Read" | "Glob" | "Grep" | "LS" | "TodoWrite" | "WebSearch" => ("read", path("file_path")),
        "Edit" | "MultiEdit" | "Write" => ("write", path("file_path")),
        "NotebookEdit" => ("write", path("notebook_path")),
        "Bash" => ("shell", text("command").to_string()),
        other => match bellona_tool(other) {
            Some(name) => classify_bellona(name, input),
            None => ("shell", format!("{other} {input}")),
        },
    }
}

/// The name of one of Bellona's own MCP tools: `mcp__bellona__navigate` (how Claude Code
/// names them) or the bare name.
fn bellona_tool(tool: &str) -> Option<&str> {
    let name = match tool.strip_prefix("mcp__") {
        Some(rest) => rest.strip_prefix("bellona__")?,
        None => tool,
    };
    (name.starts_with("bellona_") || BROWSER_READS.contains(&name) || BROWSER_ACTS.contains(&name))
        .then_some(name)
}

/// Browser tools that only look, or move around without acting on a page.
const BROWSER_READS: &[&str] = &[
    "list_tabs",
    "read_page",
    "get_text",
    "wait_for",
    "screenshot",
    "new_tab",
    "navigate",
    "scroll",
    "select_tab",
];

/// Browser tools that act on a live page, signed in as the user: these ask unless the
/// mode allows them.
const BROWSER_ACTS: &[&str] = &["click", "type", "press_key", "close_tab", "evaluate"];

fn classify_bellona(name: &str, input: &Value) -> (&'static str, String) {
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default();
    let short = |s: &str| {
        let mut out: String = s.chars().take(60).collect();
        if s.chars().count() > 60 {
            out.push('…');
        }
        out
    };
    // Bellona's reporting tools only record things for the user.
    if name.starts_with("bellona_") || BROWSER_READS.contains(&name) {
        let target = match name {
            "navigate" | "new_tab" => text("url").to_string(),
            _ => name.to_string(),
        };
        return ("read", target);
    }
    let target = match name {
        "click" => format!("click {}", text("ref")),
        "type" => format!("type \"{}\" into {}", short(text("text")), text("ref")),
        "press_key" => format!("press {}", text("key")),
        "close_tab" => match input.get("tab_id") {
            Some(tab) => format!("close tab {tab}"),
            None => "close the front tab".to_string(),
        },
        "evaluate" => format!("run JavaScript: {}", short(text("script"))),
        other => other.to_string(),
    };
    ("browser", target)
}

/// One worker's gate.
pub struct PermissionGate {
    pub store: StateStore,
    pub task_id: String,
    pub domain: String,
    /// The worker's domain globs: writes inside them are in scope.
    pub globs: Vec<String>,
    /// Globs it may never write, whatever the mode: refused without asking.
    pub protected: Vec<String>,
    pub mode: ApprovalMode,
    pub worktree: PathBuf,
    /// How often to look for an answer while one is pending.
    pub poll: Duration,
}

impl PermissionGate {
    /// The gate for a worker of the project whose state store is `store`.
    pub fn open(
        store: &Path,
        task_id: &str,
        domain: &str,
        globs: Vec<String>,
        mode: ApprovalMode,
        worktree: &Path,
    ) -> Result<Self> {
        Ok(Self {
            store: StateStore::open(store)?,
            task_id: task_id.into(),
            domain: domain.into(),
            globs,
            protected: Vec::new(),
            mode,
            worktree: worktree.into(),
            poll: Duration::from_millis(500),
        })
    }

    /// Whether `path` (relative to the worktree) is one it may never write.
    pub fn is_protected(&self, path: &str) -> bool {
        let globs: Vec<&str> = self.protected.iter().map(String::as_str).collect();
        !globs.is_empty()
            && crate::sandbox::GlobGate::new(&globs, &[]).is_ok_and(|g| g.allows(path))
    }

    /// Allowed by the mode, refused by it, or what the user answered in the Inbox. Blocks
    /// while the answer is pending; call it off the async runtime.
    pub fn decide(&self, tool: &str, input: &Value) -> Decision {
        self.decide_with(tool, input, |_, _| {})
    }

    /// [`decide`](Self::decide), calling `on_wait` with what it asks (`shell`, the command)
    /// when the answer has to come from the user in the Inbox.
    pub fn decide_with(
        &self,
        tool: &str,
        input: &Value,
        on_wait: impl FnOnce(&str, &str),
    ) -> Decision {
        let (kind, target) = classify(tool, input, &self.worktree);
        if kind == "write" && self.is_protected(&target) {
            return Decision::Deny(format!(
                "`{target}` is protected in this project: workers never change it. Leave it as \
                 it is, and say in your summary what should change there and why."
            ));
        }
        let policy = RoleApprovalPolicy {
            project_mode: self.mode,
            ..Default::default()
        };
        let outcome = evaluate_tool_policy(
            &self.store,
            &policy,
            "worker",
            &self.task_id,
            &self.domain,
            &self.globs,
            kind,
            &target,
        );
        let rec = match outcome {
            Ok(ToolCheckOutcome::Allowed) => return Decision::Allow,
            Ok(ToolCheckOutcome::DeniedReadOnly(why)) => return Decision::Deny(why),
            Ok(ToolCheckOutcome::PendingPrompt(rec)) => rec,
            Err(e) => return Decision::Deny(format!("Bellona couldn't check: {e}")),
        };
        let _ = self
            .store
            .update_worker_status(&self.task_id, "waiting_approval", false);
        on_wait(kind, &target);
        let decision = loop {
            match self.store.tool_approval_status(&rec.approval_id) {
                Ok(Some(s)) if s == "pending" => std::thread::sleep(self.poll),
                Ok(Some(s)) if s.starts_with("allow") => break Decision::Allow,
                Ok(_) => {
                    break Decision::Deny(format!(
                        "The user declined {kind} `{target}` in Bellona. Don't retry it; find \
                         another way or say what you need."
                    ));
                }
                Err(e) => break Decision::Deny(format!("Bellona couldn't check: {e}")),
            }
        };
        // Answered either way: the worker goes on.
        let _ = self
            .store
            .update_worker_status(&self.task_id, "running", false);
        decision
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::WorkerRecord;
    use serde_json::json;
    use std::sync::Arc;

    fn gate(dir: &Path, mode: ApprovalMode) -> PermissionGate {
        let mut g = PermissionGate::open(
            &dir.join("bellona.db"),
            "t1",
            "api",
            vec!["api/**".into()],
            mode,
            Path::new("/wt/t1"),
        )
        .unwrap();
        g.poll = Duration::from_millis(20);
        g
    }

    fn temp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bellona-gate-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn tool_calls_are_read_write_or_shell() {
        let wt = Path::new("/wt/t1");
        assert_eq!(
            classify("Edit", &json!({"file_path": "/wt/t1/api/a.rs"}), wt),
            ("write", "api/a.rs".into())
        );
        assert_eq!(
            classify("Bash", &json!({"command": "cargo test"}), wt),
            ("shell", "cargo test".into())
        );
        assert_eq!(classify("Read", &json!({"file_path": "/x"}), wt).0, "read");
        assert_eq!(classify("WebFetch", &json!({"url": "u"}), wt).0, "shell");
        // Bellona's MCP tools: reporting and looking pass, acting on a page asks.
        assert_eq!(
            classify("mcp__bellona__bellona_heartbeat", &json!({}), wt).0,
            "read"
        );
        assert_eq!(
            classify(
                "mcp__bellona__navigate",
                &json!({"url": "http://localhost:3000"}),
                wt
            ),
            ("read", "http://localhost:3000".to_string())
        );
        assert_eq!(
            classify("mcp__bellona__click", &json!({"ref": "e12"}), wt),
            ("browser", "click e12".to_string())
        );
        assert_eq!(
            classify("evaluate", &json!({"script": "1"}), wt).0,
            "browser"
        );
        // Another server's tool of the same name isn't Bellona's.
        assert_eq!(classify("mcp__other__navigate", &json!({}), wt).0, "shell");
    }

    #[test]
    fn a_pending_ask_waits_for_the_inbox_answer() {
        let dir = temp();
        let g = Arc::new(gate(&dir, ApprovalMode::AskOnWriteShell));
        g.store
            .upsert_worker(&WorkerRecord {
                task_id: "t1".into(),
                epic_id: "e1".into(),
                coordinator_id: "api".into(),
                code: "w1".into(),
                title: "w".into(),
                backend: "claude".into(),
                model: "default".into(),
                worktree_path: "/wt/t1".into(),
                status: "running".into(),
                is_conflict: false,
                additions: 0,
                deletions: 0,
            })
            .unwrap();
        assert_eq!(
            g.decide("Read", &json!({"file_path": "/wt/t1/api/a.rs"})),
            Decision::Allow
        );

        // The app answers from its own connection, as the Command Center does.
        let app = StateStore::open(dir.join("bellona.db")).unwrap();
        let next_pending = || loop {
            if let Some(p) = app.list_pending_tool_approvals().unwrap().pop() {
                break p;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let asking = {
            let g = g.clone();
            std::thread::spawn(move || g.decide("Bash", &json!({"command": "cargo test"})))
        };
        let pending = next_pending();
        assert_eq!(
            (pending.tool_kind.as_str(), pending.target.as_str()),
            ("shell", "cargo test")
        );
        assert_eq!(
            app.list_workers().unwrap().pop().unwrap().status,
            "waiting_approval"
        );
        app.resolve_tool_approval(&pending.approval_id, "allow_once", false)
            .unwrap();
        assert_eq!(asking.join().unwrap(), Decision::Allow);
        // Answered: back to running.
        assert_eq!(app.list_workers().unwrap().pop().unwrap().status, "running");

        let asking = {
            let g = g.clone();
            std::thread::spawn(move || g.decide("Write", &json!({"file_path": "/wt/t1/x"})))
        };
        let pending = next_pending();
        app.resolve_tool_approval(&pending.approval_id, "denied", false)
            .unwrap();
        assert!(matches!(asking.join().unwrap(), Decision::Deny(_)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn modes_decide_without_asking_where_they_can() {
        let dir = temp();
        let edit = json!({"file_path": "/wt/t1/api/a.rs"});
        let scoped = gate(&dir, ApprovalMode::ScopedAutoApprove);
        assert_eq!(scoped.decide("Edit", &edit), Decision::Allow);
        let full = gate(&dir, ApprovalMode::FullAccess);
        assert_eq!(
            full.decide("Bash", &json!({"command": "rm -rf x"})),
            Decision::Allow
        );
        let plan = gate(&dir, ApprovalMode::ReadOnlyPlan);
        assert!(matches!(plan.decide("Edit", &edit), Decision::Deny(_)));
        assert!(
            scoped
                .store
                .list_pending_tool_approvals()
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn protected_paths_are_refused_even_on_full_access() {
        let dir = temp();
        let mut full = gate(&dir, ApprovalMode::FullAccess);
        full.protected = vec!["api/migrations/**".into()];
        let migration = json!({"file_path": "/wt/t1/api/migrations/001.sql"});
        assert!(matches!(
            full.decide("Write", &migration),
            Decision::Deny(why) if why.contains("protected")
        ));
        // Reading it, or writing elsewhere, is as the mode says.
        assert_eq!(full.decide("Read", &migration), Decision::Allow);
        assert_eq!(
            full.decide("Edit", &json!({"file_path": "/wt/t1/api/a.rs"})),
            Decision::Allow
        );
        // An excluded folder is out of scope: scoped auto-approve asks instead.
        let mut scoped = gate(&dir, ApprovalMode::ScopedAutoApprove);
        scoped.globs = vec!["api/**".into(), "!api/vendor/**".into()];
        assert!(matches!(
            evaluate_tool_policy(
                &scoped.store,
                &RoleApprovalPolicy {
                    project_mode: ApprovalMode::ScopedAutoApprove,
                    ..Default::default()
                },
                "worker",
                "t1",
                "api",
                &scoped.globs,
                "write",
                "api/vendor/lib.rs",
            ),
            Ok(ToolCheckOutcome::PendingPrompt(_))
        ));
        let _ = std::fs::remove_dir_all(dir);
    }
}
