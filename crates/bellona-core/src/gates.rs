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
}
