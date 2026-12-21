use anyhow::Result;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::sandbox::GlobGate;
use crate::state::{StateStore, ToolApprovalRecord};

/// Per-project and per-role approval policy modes (#11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    ReadOnlyPlan,
    /// Default for new / untrusted projects.
    #[default]
    AskOnWriteShell,
    ScopedAutoApprove,
    FullAccess,
}

impl ApprovalMode {
    pub const ALL: [Self; 4] = [
        Self::ReadOnlyPlan,
        Self::AskOnWriteShell,
        Self::ScopedAutoApprove,
        Self::FullAccess,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnlyPlan => "Read-Only Plan",
            Self::AskOnWriteShell => "Ask on Write/Shell",
            Self::ScopedAutoApprove => "Scoped Auto-Approve",
            Self::FullAccess => "Full Access",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::ReadOnlyPlan => "Inspect and plan only; blocks all writes and shell commands",
            Self::AskOnWriteShell => "Prompt before file edits or shell execution (default)",
            Self::ScopedAutoApprove => {
                "Auto-approve edits inside domain globs; prompt on shell/out-of-scope"
            }
            Self::FullAccess => "Execute writes and shell commands without prompting",
        }
    }
}

impl ApprovalMode {
    /// How much a mode allows without asking, lowest first.
    fn rank(self) -> u8 {
        match self {
            Self::ReadOnlyPlan => 0,
            Self::AskOnWriteShell => 1,
            Self::ScopedAutoApprove => 2,
            Self::FullAccess => 3,
        }
    }

    /// The more permissive of `self` and `other`.
    pub fn at_least(self, other: Self) -> Self {
        if other.rank() > self.rank() {
            other
        } else {
            self
        }
    }

    /// The less permissive of `self` and `other`.
    pub fn at_most(self, other: Self) -> Self {
        if other.rank() < self.rank() {
            other
        } else {
            self
        }
    }
}

/// The flags that make an agent CLI run in `mode` for one prompt, non-interactively, by
/// the program's file name. Nobody can answer a permission prompt there, so a mode's
/// "ask" means the agent is refused instead. Ask on write is Claude's and Antigravity's
/// own default, so it needs no flag. Fails for a mode Bellona can't express for that CLI,
/// so an agent never runs with more access than its mode.
pub fn agent_permission_args(program: &str, mode: ApprovalMode) -> Result<Vec<String>> {
    let name = program_name(program);
    let args: &[&str] = match (name, mode) {
        ("claude", ApprovalMode::ReadOnlyPlan) => &["--permission-mode", "plan"],
        ("claude", ApprovalMode::AskOnWriteShell) => &[],
        ("claude", ApprovalMode::ScopedAutoApprove) => &["--permission-mode", "acceptEdits"],
        ("claude", ApprovalMode::FullAccess) => &["--dangerously-skip-permissions"],
        // `codex exec` never asks; its sandbox is what holds it back.
        ("codex", ApprovalMode::ReadOnlyPlan | ApprovalMode::AskOnWriteShell) => {
            &["--sandbox", "read-only"]
        }
        ("codex", ApprovalMode::ScopedAutoApprove) => &["--sandbox", "workspace-write"],
        ("codex", ApprovalMode::FullAccess) => &["--sandbox", "danger-full-access"],
        ("agy", ApprovalMode::ReadOnlyPlan) => &["--mode", "plan"],
        ("agy", ApprovalMode::AskOnWriteShell) => &[],
        ("agy", ApprovalMode::ScopedAutoApprove) => &["--mode", "accept-edits"],
        ("agy", ApprovalMode::FullAccess) => &["--dangerously-skip-permissions"],
        (_, ApprovalMode::AskOnWriteShell) => &[],
        _ => anyhow::bail!(
            "Bellona can't run {name} in {} mode, so it didn't start it.",
            mode.label()
        ),
    };
    Ok(args.iter().map(|a| a.to_string()).collect())
}

/// The command that runs `program` on `prompt` once, non-interactively, held to `mode`:
/// `claude -p`, `codex exec`, `agy -p`, else `program <prompt>`.
pub fn agent_command(program: &str, prompt: &str, mode: ApprovalMode) -> Result<Vec<String>> {
    let flags = agent_permission_args(program, mode)?;
    let mut argv = vec![program.to_string()];
    match program_name(program) {
        "claude" => {
            argv.push("-p".into());
            argv.extend(flags);
        }
        "codex" => {
            argv.push("exec".into());
            argv.extend(flags);
        }
        // Go-style flags: all of them before `-p <prompt>`.
        "agy" => {
            argv.extend(flags);
            argv.push("-p".into());
        }
        _ => argv.extend(flags),
    }
    argv.push(prompt.to_string());
    Ok(argv)
}

fn program_name(program: &str) -> &str {
    std::path::Path::new(program)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(program)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RoleApprovalPolicy {
    #[serde(default)]
    pub project_mode: ApprovalMode,
    #[serde(default)]
    pub coordinator_mode: Option<ApprovalMode>,
    #[serde(default)]
    pub worker_mode: Option<ApprovalMode>,
}

impl RoleApprovalPolicy {
    pub fn effective_mode(&self, role: &str) -> ApprovalMode {
        match role {
            "coordinator" => self.coordinator_mode.unwrap_or(self.project_mode),
            "worker" => self.worker_mode.unwrap_or(self.project_mode),
            _ => self.project_mode,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    AllowOnce,
    AllowForSession,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCheckOutcome {
    Allowed,
    DeniedReadOnly(String),
    PendingPrompt(ToolApprovalRecord),
}

/// Evaluates whether a `read`, `write`, or `shell` tool call is permitted under `policy`,
/// checking session-remembered approvals and creating an inline `ToolApprovalRecord` when needed.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_tool_policy(
    store: &StateStore,
    policy: &RoleApprovalPolicy,
    role: &str,
    task_id: &str,
    domain: &str,
    domain_globs: &[String],
    tool_kind: &str,
    target: &str,
) -> Result<ToolCheckOutcome> {
    if tool_kind == "read" {
        return Ok(ToolCheckOutcome::Allowed);
    }

    let mode = policy.effective_mode(role);
    match mode {
        ApprovalMode::FullAccess => Ok(ToolCheckOutcome::Allowed),
        ApprovalMode::ReadOnlyPlan => Ok(ToolCheckOutcome::DeniedReadOnly(format!(
            "Blocked {tool_kind} on `{target}`: unit is running in Read-Only Plan mode"
        ))),
        ApprovalMode::ScopedAutoApprove => {
            if tool_kind == "write" && !domain_globs.is_empty() {
                let refs: Vec<&str> = domain_globs.iter().map(String::as_str).collect();
                let gate = GlobGate::new(&refs, &[])?;
                if gate.check_paths(&[target.to_string()]).is_empty() {
                    return Ok(ToolCheckOutcome::Allowed);
                }
            }
            if store.has_session_approval(task_id, tool_kind)? {
                return Ok(ToolCheckOutcome::Allowed);
            }
            let rec = ToolApprovalRecord {
                approval_id: Uuid::new_v4().to_string(),
                task_id: task_id.to_string(),
                domain: domain.to_string(),
                tool_kind: tool_kind.to_string(),
                target: target.to_string(),
                status: "pending".into(),
            };
            store.create_tool_approval(&rec)?;
            Ok(ToolCheckOutcome::PendingPrompt(rec))
        }
        ApprovalMode::AskOnWriteShell => {
            if store.has_session_approval(task_id, tool_kind)? {
                return Ok(ToolCheckOutcome::Allowed);
            }
            let rec = ToolApprovalRecord {
                approval_id: Uuid::new_v4().to_string(),
                task_id: task_id.to_string(),
                domain: domain.to_string(),
                tool_kind: tool_kind.to_string(),
                target: target.to_string(),
                status: "pending".into(),
            };
            store.create_tool_approval(&rec)?;
            Ok(ToolCheckOutcome::PendingPrompt(rec))
        }
    }
}

pub fn apply_approval_decision(
    store: &StateStore,
    approval_id: &str,
    decision: ApprovalDecision,
) -> Result<()> {
    let (status, remember) = match decision {
        ApprovalDecision::AllowOnce => ("allow_once", false),
        ApprovalDecision::AllowForSession => ("allow_session", true),
        ApprovalDecision::Deny => ("denied", false),
    };
    store.resolve_tool_approval(approval_id, status, remember)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_untrusted_project_asks_on_write_and_honors_session_allow() {
        let store = StateStore::open_in_memory().unwrap();
        let policy = RoleApprovalPolicy::default();
        assert_eq!(policy.project_mode, ApprovalMode::AskOnWriteShell);

        // Read is always allowed
        assert_eq!(
            evaluate_tool_policy(
                &store,
                &policy,
                "worker",
                "w-1",
                "core",
                &[],
                "read",
                "src/lib.rs"
            )
            .unwrap(),
            ToolCheckOutcome::Allowed
        );

        // Write prompts first
        let outcome = evaluate_tool_policy(
            &store,
            &policy,
            "worker",
            "w-1",
            "core",
            &[],
            "write",
            "src/lib.rs",
        )
        .unwrap();
        let ToolCheckOutcome::PendingPrompt(req) = outcome else {
            panic!("expected pending prompt");
        };

        // Allow for session
        apply_approval_decision(&store, &req.approval_id, ApprovalDecision::AllowForSession)
            .unwrap();

        // Next write in same session is auto-allowed
        assert_eq!(
            evaluate_tool_policy(
                &store,
                &policy,
                "worker",
                "w-1",
                "core",
                &[],
                "write",
                "src/other.rs"
            )
            .unwrap(),
            ToolCheckOutcome::Allowed
        );
    }

    #[test]
    fn scoped_auto_approve_and_read_only_plan_enforce_boundaries() {
        let store = StateStore::open_in_memory().unwrap();
        let ro_policy = RoleApprovalPolicy {
            project_mode: ApprovalMode::ReadOnlyPlan,
            ..Default::default()
        };
        assert!(matches!(
            evaluate_tool_policy(
                &store,
                &ro_policy,
                "worker",
                "w-2",
                "ui",
                &[],
                "shell",
                "cargo test"
            )
            .unwrap(),
            ToolCheckOutcome::DeniedReadOnly(_)
        ));

        let scoped = RoleApprovalPolicy {
            project_mode: ApprovalMode::ScopedAutoApprove,
            ..Default::default()
        };
        let globs = vec!["crates/bellona-ui/**".to_string()];
        assert_eq!(
            evaluate_tool_policy(
                &store,
                &scoped,
                "worker",
                "w-3",
                "ui",
                &globs,
                "write",
                "crates/bellona-ui/src/lib.rs"
            )
            .unwrap(),
            ToolCheckOutcome::Allowed
        );
        assert!(matches!(
            evaluate_tool_policy(
                &store,
                &scoped,
                "worker",
                "w-3",
                "ui",
                &globs,
                "write",
                "crates/bellona-core/src/lib.rs"
            )
            .unwrap(),
            ToolCheckOutcome::PendingPrompt(_)
        ));
    }

    #[test]
    fn each_mode_maps_to_the_agent_cli_flags() {
        let args = |p: &str, m| agent_permission_args(p, m).unwrap().join(" ");
        assert_eq!(
            args("claude", ApprovalMode::ReadOnlyPlan),
            "--permission-mode plan"
        );
        assert_eq!(args("claude", ApprovalMode::AskOnWriteShell), "");
        assert_eq!(
            args("/opt/bin/claude", ApprovalMode::ScopedAutoApprove),
            "--permission-mode acceptEdits"
        );
        assert_eq!(
            args("claude", ApprovalMode::FullAccess),
            "--dangerously-skip-permissions"
        );
        assert_eq!(
            args("codex", ApprovalMode::AskOnWriteShell),
            "--sandbox read-only"
        );
        assert_eq!(
            args("codex", ApprovalMode::ScopedAutoApprove),
            "--sandbox workspace-write"
        );
        assert_eq!(args("agy", ApprovalMode::ReadOnlyPlan), "--mode plan");
        assert_eq!(
            args("agy", ApprovalMode::ScopedAutoApprove),
            "--mode accept-edits"
        );
        // An unknown CLI runs only in its own default (ask) mode.
        assert_eq!(args("my-agent", ApprovalMode::AskOnWriteShell), "");
        assert!(agent_permission_args("my-agent", ApprovalMode::ReadOnlyPlan).is_err());
        assert!(agent_permission_args("my-agent", ApprovalMode::FullAccess).is_err());
    }

    #[test]
    fn agent_commands_run_one_prompt_non_interactively() {
        let cmd = |p: &str, m| agent_command(p, "fix it", m).unwrap().join(" ");
        assert_eq!(
            cmd("claude", ApprovalMode::ScopedAutoApprove),
            "claude -p --permission-mode acceptEdits fix it"
        );
        assert_eq!(
            cmd("claude", ApprovalMode::AskOnWriteShell),
            "claude -p fix it"
        );
        assert_eq!(
            cmd("codex", ApprovalMode::FullAccess),
            "codex exec --sandbox danger-full-access fix it"
        );
        assert_eq!(
            cmd("agy", ApprovalMode::ReadOnlyPlan),
            "agy --mode plan -p fix it"
        );
        assert_eq!(
            cmd("my-agent", ApprovalMode::AskOnWriteShell),
            "my-agent fix it"
        );
    }

    #[test]
    fn at_least_only_raises() {
        use ApprovalMode::*;
        assert_eq!(
            AskOnWriteShell.at_least(ScopedAutoApprove),
            ScopedAutoApprove
        );
        assert_eq!(FullAccess.at_least(ReadOnlyPlan), FullAccess);
        assert_eq!(ReadOnlyPlan.at_least(ReadOnlyPlan), ReadOnlyPlan);
    }
}
