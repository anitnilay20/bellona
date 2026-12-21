use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::backends::{
    CodeRabbitBackend, LocalCliBackend, SshHostConfig, SshRemoteBackend, WorkerBackend,
    WorkerEvent, WorkerTaskSpec,
};
use crate::compaction::{CompactionResult, CompactionTurn, compact_conversation};
use crate::discovery::{DiscoveredDomain, discover_workspace_domains};
use crate::gates::{
    ApprovalDecision, ApprovalMode, RoleApprovalPolicy, ToolCheckOutcome, apply_approval_decision,
    evaluate_tool_policy,
};
use crate::hierarchy::{Domain, HierarchyBus, HierarchyEvent, WorkerStatus};
use crate::hooks::{HookContextPayload, HookPhase, run_phase_hooks};
use crate::ledger::{BudgetCheckOutcome, estimate_turn_cost_usd};
use crate::mcp::{McpServer, McpSocketHandle};
use crate::project_config::{ProjectConfig, RoutingRule};
use crate::sandbox::GlobGate;
use crate::state::{
    CompactionRecord, DecisionGateRecord, StateStore, WorkerRecord, WorkerTimelineRecord,
};
use crate::worktree::WorktreeManager;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RpcKind {
    DependencyRequest {
        reason: String,
        requested_interface: String,
    },
    ContractProposal {
        interface_diff: String,
        estimated_secs: u64,
    },
    ContractAck {
        accepted: bool,
    },
    PathLeaseRequest {
        path_pattern: String,
        reason: String,
    },
    PathLeaseGrant {
        lease_id: String,
        path_pattern: String,
        ttl_ms: u64,
    },
    StateConflictEvent {
        overlapping_files: Vec<String>,
    },
    ArbitrationDirective {
        action: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoordinatorRpcEnvelope {
    pub request_id: Uuid,
    pub correlation_id: Uuid,
    pub source_coordinator: String,
    pub target_coordinator: String,
    pub domain_glob_scope: String,
    pub ttl_ms: u64,
    pub kind: RpcKind,
}

/// Unified headless engine pairing SQLite WAL persistence, workspace domain discovery,
/// and the in-process `HierarchyBus`.
pub struct CoreEngine {
    pub repo_root: PathBuf,
    pub store: StateStore,
    pub bus: HierarchyBus,
    pub active_epic_id: String,
    pub active_epic_branch: String,
    pub domains: Vec<DiscoveredDomain>,
    /// Approval modes granted per domain (id or name) on top of the project's policy:
    /// the user's own Autonomy rules, such as an accepted level-up, which aren't in
    /// `.bellona/project.json`.
    granted: RwLock<HashMap<String, ApprovalMode>>,
}

impl CoreEngine {
    /// Replaces the per-domain grants (see [`Self::approval_mode`]).
    pub fn set_granted_modes(&self, modes: HashMap<String, ApprovalMode>) {
        *self.granted.write().unwrap_or_else(PoisonError::into_inner) = modes;
    }

    /// The mode a `role` in `domain` runs with: the project's policy for that role,
    /// raised by a grant for the domain, then held to the coordinator's own cap.
    pub fn approval_mode(&self, role: &str, domain: &str) -> ApprovalMode {
        let cfg = ProjectConfig::load(&self.repo_root).ok();
        let base = cfg
            .as_ref()
            .map(|c| c.approval_policy.clone())
            .unwrap_or_default()
            .effective_mode(role);
        let granted = self.granted.read().unwrap_or_else(PoisonError::into_inner);
        let mode = match granted.get(domain) {
            Some(mode) => base.at_least(*mode),
            None => base,
        };
        let cap = cfg.as_ref().and_then(|c| {
            c.coordinators
                .iter()
                .find(|s| {
                    s.id == domain || c.domains.iter().any(|d| d.id == s.id && d.name == domain)
                })
                .and_then(|s| s.autonomy_cap)
        });
        cap.map_or(mode, |cap| mode.at_most(cap))
    }

    pub fn open_workspace(repo_root: impl AsRef<Path>) -> Result<Self> {
        let root = repo_root.as_ref().to_path_buf();
        let db_path = root.join(".bellona").join("bellona.db");
        let store = StateStore::open(db_path)?;
        // Workers a quit or crashed Bellona left marked as running.
        let _ = crate::orphans::reap_orphaned_workers(&store);
        let domains = discover_workspace_domains(&root);
        let bus = HierarchyBus::new(256);

        let epic_id = "epic-cow-worktrees".to_string();
        let epic_branch = "bellona/epic/cow-worktrees".to_string();
        store.upsert_epic(
            &epic_id,
            "CoW Worktree & Orchestrator",
            &epic_branch,
            "running",
        )?;

        for d in &domains {
            store.upsert_coordinator(&d.id, &epic_id, &d.name, &d.glob_scope)?;
        }

        Ok(Self {
            repo_root: root,
            store,
            bus,
            active_epic_id: epic_id,
            active_epic_branch: epic_branch,
            domains,
            granted: Default::default(),
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let store = StateStore::open_in_memory()?;
        let bus = HierarchyBus::new(256);
        let epic_id = "epic-test".to_string();
        let epic_branch = "bellona/epic/test".to_string();
        store.upsert_epic(&epic_id, "In-Memory Epic", &epic_branch, "running")?;
        Ok(Self {
            repo_root: PathBuf::from("."),
            store,
            bus,
            active_epic_id: epic_id,
            active_epic_branch: epic_branch,
            domains: Vec::new(),
            granted: Default::default(),
        })
    }

    /// Runs a real scoped command inside the workspace via `LocalCliBackend`,
    /// streaming raw PTY lines and compressed token savings back over `tx`.
    pub async fn run_live_check(
        &self,
        worker_code: &str,
        command: Vec<String>,
        tx: mpsc::Sender<WorkerEvent>,
    ) -> Result<()> {
        let backend = LocalCliBackend::new("sh");
        let spec = WorkerTaskSpec {
            task_id: Uuid::new_v4(),
            epic_id: self.active_epic_id.clone(),
            domain: worker_code.to_string(),
            worktree_path: self.repo_root.clone(),
            prompt: String::new(),
            command_override: Some(command),
            use_sandbox: false,
            approval: Default::default(),
        };
        backend.run_task(spec, tx).await
    }

    pub fn dispatch_epic(&self, prompt: &str) -> Result<Uuid> {
        let epic_uuid = Uuid::new_v4();
        let correlation = epic_uuid.to_string();
        self.store.upsert_epic(
            &epic_uuid.to_string(),
            prompt,
            &self.active_epic_branch,
            "running",
        )?;
        self.store.record_event(
            &self.active_epic_id,
            &correlation,
            "EpicDispatched",
            &serde_json::json!({ "prompt": prompt }).to_string(),
        )?;
        self.bus.publish(HierarchyEvent::EpicAssigned {
            epic_id: epic_uuid,
            domain: Domain::Custom("workspace".into()),
            summary: prompt.to_string(),
        });
        Ok(epic_uuid)
    }

    pub fn resolve_conflict(&self, task_id: &str) -> Result<()> {
        let cid = Uuid::new_v4().to_string();
        self.store.update_worker_status(task_id, "rebased", false)?;
        self.store.record_event(
            &self.active_epic_id,
            &cid,
            "ArbitrationDirective",
            &serde_json::json!({ "task_id": task_id, "action": "REBASE_ONTO" }).to_string(),
        )?;
        if let Ok(uuid) = Uuid::parse_str(task_id) {
            self.bus.publish(HierarchyEvent::WorkerStatusChanged {
                task_id: uuid,
                status: WorkerStatus::Completed,
            });
        }
        Ok(())
    }

    pub fn approve_worker(&self, task_id: &str) -> Result<()> {
        let cid = Uuid::new_v4().to_string();
        self.store
            .update_worker_status(task_id, "approved", false)?;
        self.store.record_event(
            &self.active_epic_id,
            &cid,
            "WorkerApproved",
            &serde_json::json!({ "task_id": task_id, "epic_branch": self.active_epic_branch })
                .to_string(),
        )?;
        if let Ok(uuid) = Uuid::parse_str(task_id) {
            self.bus.publish(HierarchyEvent::WorkerStatusChanged {
                task_id: uuid,
                status: WorkerStatus::Completed,
            });
        }
        Ok(())
    }

    /// Starts the workspace's live JSON-RPC 2.0 MCP Unix socket at `<repo_root>/.bellona/mcp.sock`.
    pub fn start_mcp_socket(self: &Arc<Self>) -> Result<McpSocketHandle> {
        let sock_path = self.repo_root.join(".bellona").join("mcp.sock");
        Arc::new(McpServer::new(self.clone())).serve_unix_socket(sock_path)
    }

    /// Manually or automatically compacts a Worker/Coordinator conversation (#1),
    /// persisting the compaction summary and token savings in SQLite.
    pub fn compact_unit(
        &self,
        unit_id: &str,
        domain: &str,
        turns: &[CompactionTurn],
        active_diffs: &[String],
        keep_recent: usize,
    ) -> Result<CompactionResult> {
        let res = compact_conversation(turns, active_diffs, keep_recent);
        let compaction_id = Uuid::new_v4().to_string();
        self.store.record_compaction(&CompactionRecord {
            compaction_id: compaction_id.clone(),
            unit_id: unit_id.to_string(),
            domain: domain.to_string(),
            tokens_before: res.tokens_before,
            tokens_after: res.tokens_after,
            tokens_saved: res.tokens_saved,
            summary_markdown: res.summary_markdown.clone(),
            preserved_files: res.preserved_paths.clone(),
        })?;
        if res.tokens_saved > 0 {
            let _ = self.store.record_turn_ledger(
                &self.active_epic_id,
                unit_id,
                domain,
                "compactor",
                "compaction",
                0,
                0,
                0,
                res.tokens_saved,
                0.0,
            );
        }
        Ok(res)
    }

    /// Records turn input/output/cached token usage and estimated USD cost in SQLite (#5),
    /// checking project/unit spend caps and automatically pausing active Workers when exceeded.
    #[allow(clippy::too_many_arguments)]
    pub fn record_turn_and_enforce_budget(
        &self,
        task_id: &str,
        domain: &str,
        provider: &str,
        model: &str,
        input_tokens: u64,
        output_tokens: u64,
        cached_tokens: u64,
        tokens_saved: u64,
    ) -> Result<BudgetCheckOutcome> {
        let cost = estimate_turn_cost_usd(model, input_tokens, output_tokens, cached_tokens);
        self.store.record_turn_ledger(
            &self.active_epic_id,
            task_id,
            domain,
            provider,
            model,
            input_tokens,
            output_tokens,
            cached_tokens,
            tokens_saved,
            cost,
        )?;
        let spent = self.store.query_project_spend_today()?.cost_usd;
        let policy = self.store.get_budget_policy("project")?;
        if let Some(limit) = policy.limit_usd {
            if spent >= limit {
                let paused = if policy.auto_pause {
                    let ids = self
                        .store
                        .pause_running_workers_for_budget(&self.active_epic_id)?;
                    for id in &ids {
                        if let Ok(uuid) = Uuid::parse_str(id) {
                            self.bus.publish(HierarchyEvent::WorkerStatusChanged {
                                task_id: uuid,
                                status: WorkerStatus::WaitingApproval,
                            });
                        }
                    }
                    ids
                } else {
                    Vec::new()
                };
                return Ok(BudgetCheckOutcome::Exceeded {
                    spent_usd: spent,
                    limit_usd: limit,
                    paused_workers: paused,
                });
            } else if spent >= limit * policy.warn_ratio {
                return Ok(BudgetCheckOutcome::Warning {
                    spent_usd: spent,
                    limit_usd: limit,
                });
            }
        }
        Ok(BudgetCheckOutcome::WithinBudget {
            spent_usd: spent,
            limit_usd: policy.limit_usd,
        })
    }

    /// Pauses a Worker on ambiguity and records a structured free-text or multiple-choice
    /// `DecisionGateRecord` (#7) for the user or parent Coordinator.
    pub fn raise_decision_gate(
        &self,
        task_id: &str,
        domain: &str,
        question: &str,
        options: Vec<String>,
    ) -> Result<DecisionGateRecord> {
        let gate_id = Uuid::new_v4().to_string();
        let rec = DecisionGateRecord {
            gate_id: gate_id.clone(),
            task_id: task_id.to_string(),
            domain: domain.to_string(),
            question: question.to_string(),
            options: options.clone(),
            answer: None,
            answered_by: None,
            status: "pending".into(),
        };
        self.store.upsert_decision_gate(&rec)?;
        let _ = self
            .store
            .update_worker_status(task_id, "waiting_decision", false);
        let task_uuid = Uuid::parse_str(task_id).unwrap_or_else(|_| Uuid::new_v4());
        self.bus.publish(HierarchyEvent::DecisionGateRaised {
            gate_id,
            task_id: task_uuid,
            domain: domain.to_string(),
            question: question.to_string(),
            options,
        });
        self.bus.publish(HierarchyEvent::WorkerStatusChanged {
            task_id: task_uuid,
            status: WorkerStatus::WaitingDecision,
        });
        Ok(rec)
    }

    /// Delivers the user's or Coordinator's answer to a paused `DecisionGateRecord`
    /// and resumes the Worker (#7).
    pub fn reply_decision_gate(
        &self,
        gate_id: &str,
        answer: &str,
        answered_by: &str,
    ) -> Result<Option<DecisionGateRecord>> {
        let updated = self
            .store
            .answer_decision_gate(gate_id, answer, answered_by)?;
        if let Some(ref gate) = updated {
            let _ = self
                .store
                .update_worker_status(&gate.task_id, "running", false);
            let _ = self.store.append_worker_timeline(&WorkerTimelineRecord {
                task_id: gate.task_id.clone(),
                domain: gate.domain.clone(),
                backend: answered_by.to_string(),
                kind: "decision_reply".into(),
                message: format!("Answered `{}` -> {}", gate.question, answer),
            });
            if let Ok(uuid) = Uuid::parse_str(&gate.task_id) {
                self.bus.publish(HierarchyEvent::WorkerStatusChanged {
                    task_id: uuid,
                    status: WorkerStatus::Running,
                });
            }
        }
        Ok(updated)
    }

    /// Evaluates project/role approval policy before a write or shell tool call (#11).
    pub fn check_tool_approval(
        &self,
        role: &str,
        task_id: &str,
        domain: &str,
        domain_globs: &[String],
        tool_kind: &str,
        target: &str,
    ) -> Result<ToolCheckOutcome> {
        let policy = RoleApprovalPolicy {
            project_mode: self.approval_mode(role, domain),
            ..Default::default()
        };
        let outcome = evaluate_tool_policy(
            &self.store,
            &policy,
            role,
            task_id,
            domain,
            domain_globs,
            tool_kind,
            target,
        )?;
        if matches!(outcome, ToolCheckOutcome::PendingPrompt(_)) {
            let _ = self
                .store
                .update_worker_status(task_id, "waiting_approval", false);
        }
        Ok(outcome)
    }

    pub fn resolve_tool_approval(
        &self,
        approval_id: &str,
        task_id: &str,
        decision: ApprovalDecision,
    ) -> Result<()> {
        apply_approval_decision(&self.store, approval_id, decision)?;
        let new_status = match decision {
            ApprovalDecision::Deny => "waiting_approval",
            ApprovalDecision::AllowOnce | ApprovalDecision::AllowForSession => "running",
        };
        let _ = self.store.update_worker_status(task_id, new_status, false);
        Ok(())
    }

    /// Provisions an isolated CoW worktree for a Worker, executes the chosen `WorkerBackend`,
    /// streams events + token savings into `StateStore` / `HierarchyBus`, and validates
    /// changed paths against `GlobGate` + active `path_leases`.
    pub async fn run_worker_in_worktree(
        &self,
        req: SpawnWorkerRequest,
        tx: mpsc::Sender<WorkerEvent>,
    ) -> Result<WorkerRunOutcome> {
        let task_id = Uuid::new_v4();
        let task_id_str = task_id.to_string();
        let epic_id = req
            .epic_id
            .clone()
            .unwrap_or_else(|| self.active_epic_id.clone());
        let wt_mgr = WorktreeManager::new(&self.repo_root);
        let worktree_path = wt_mgr.create_worktree(&req.domain, task_id, &req.base_ref)?;
        let branch_name = format!("bellona/{}/{}", req.domain, task_id);

        let backend_label = req.backend.label();
        // This process owns the run until it ends; a sweep can tell if it dies mid-run.
        let claim = crate::orphans::WorkerClaim::claim(&self.store, &task_id_str, &req.domain)?;
        self.store.upsert_worker(&WorkerRecord {
            task_id: task_id_str.clone(),
            epic_id: epic_id.clone(),
            coordinator_id: req.domain.clone(),
            code: format!("worker-{}", &task_id_str[..8]),
            title: req.prompt.chars().take(72).collect(),
            backend: backend_label,
            model: "default".into(),
            worktree_path: worktree_path.display().to_string(),
            status: "running".into(),
            is_conflict: false,
            additions: 0,
            deletions: 0,
        })?;
        self.store.set_worker_prompt(&task_id_str, &req.prompt)?;
        self.drive_worker(
            task_id,
            epic_id,
            worktree_path,
            branch_name,
            claim,
            req,
            tx,
            "Worker started",
        )
        .await
    }

    /// Runs a finished worker again on `req.prompt`, in its own worktree and under its own
    /// task (the user wrote to it after its run ended). Its area and quest stay as they
    /// were; `req.domain` and `req.epic_id` are ignored.
    pub async fn continue_worker(
        &self,
        task_id: &str,
        req: SpawnWorkerRequest,
        tx: mpsc::Sender<WorkerEvent>,
    ) -> Result<WorkerRunOutcome> {
        let record = self
            .store
            .list_workers()?
            .into_iter()
            .find(|w| w.task_id == task_id)
            .ok_or_else(|| anyhow::anyhow!("That worker is gone."))?;
        if crate::orphans::is_live(task_id) {
            anyhow::bail!("It's still running; it gets your message when its turn ends.");
        }
        let worktree_path = PathBuf::from(&record.worktree_path);
        if !worktree_path.is_dir() {
            anyhow::bail!("Its worktree is gone: it was merged or cleaned up.");
        }
        let uuid = Uuid::parse_str(task_id)?;
        let claim =
            crate::orphans::WorkerClaim::claim(&self.store, task_id, &record.coordinator_id)?;
        self.store.update_worker_status(task_id, "running", false)?;
        let branch_name = format!("bellona/{}/{}", record.coordinator_id, task_id);
        let req = SpawnWorkerRequest {
            domain: record.coordinator_id,
            epic_id: Some(record.epic_id.clone()),
            ..req
        };
        self.drive_worker(
            uuid,
            record.epic_id,
            worktree_path,
            branch_name,
            claim,
            req,
            tx,
            "Continuing with your message",
        )
        .await
    }

    /// Runs `req.backend` for the claimed worker `task_id` in its worktree, records what
    /// it does, and checks what it changed against its area when it's done.
    #[allow(clippy::too_many_arguments)]
    async fn drive_worker(
        &self,
        task_id: Uuid,
        epic_id: String,
        worktree_path: PathBuf,
        branch_name: String,
        claim: crate::orphans::WorkerClaim<'_>,
        req: SpawnWorkerRequest,
        tx: mpsc::Sender<WorkerEvent>,
        started: &str,
    ) -> Result<WorkerRunOutcome> {
        let task_id_str = task_id.to_string();
        let wt_mgr = WorktreeManager::new(&self.repo_root);
        self.bus.publish(HierarchyEvent::WorkerStatusChanged {
            task_id,
            status: WorkerStatus::Running,
        });

        let (inner_tx, mut inner_rx) = mpsc::channel::<WorkerEvent>(128);
        let spec = WorkerTaskSpec {
            task_id,
            epic_id,
            domain: req.domain.clone(),
            worktree_path: worktree_path.clone(),
            prompt: req.prompt.clone(),
            command_override: req.command_override,
            use_sandbox: req.use_sandbox,
            approval: self.approval_mode("worker", &req.domain),
        };

        let backend = req.backend;
        let exec_handle = tokio::spawn(async move { backend.run_task(spec, inner_tx).await });

        let mut summary = String::new();
        let mut backend_failed = false;
        let mut waiting_decision = false;

        while let Some(ev) = inner_rx.recv().await {
            match &ev {
                WorkerEvent::Started {
                    backend,
                    external_id,
                } => {
                    let _ = self.store.append_worker_timeline(&WorkerTimelineRecord {
                        task_id: task_id_str.clone(),
                        domain: req.domain.clone(),
                        backend: format!("{backend:?}"),
                        kind: "started".into(),
                        message: external_id.clone().unwrap_or_else(|| started.into()),
                    });
                    if let Some(ext) = external_id {
                        let _ = self.store.record_cloud_receipt(
                            &task_id_str,
                            ext,
                            &format!("{backend:?}"),
                            "submitted",
                            None,
                        );
                    }
                }
                WorkerEvent::PtyLine(line) => {
                    let _ = self.store.append_worker_timeline(&WorkerTimelineRecord {
                        task_id: task_id_str.clone(),
                        domain: req.domain.clone(),
                        backend: "stream".into(),
                        kind: "output".into(),
                        message: line.clone(),
                    });
                }
                WorkerEvent::NeedsAnswer {
                    question,
                    answer_template,
                } => {
                    waiting_decision = true;
                    let opts: Vec<String> = answer_template
                        .as_deref()
                        .map(|t| {
                            t.lines()
                                .map(str::trim)
                                .filter(|l| !l.is_empty())
                                .map(String::from)
                                .collect()
                        })
                        .unwrap_or_default();
                    let _ = self.raise_decision_gate(&task_id_str, &req.domain, question, opts);
                }
                WorkerEvent::CompressedSummary { tokens_saved, .. } => {
                    let _ = self.store.record_token_usage(
                        &self.active_epic_id,
                        &task_id_str,
                        "compressor",
                        0,
                        0,
                        *tokens_saved,
                        0.0,
                    );
                }
                WorkerEvent::Completed { summary: s } => {
                    summary = s.clone();
                    let _ = self.store.append_worker_timeline(&WorkerTimelineRecord {
                        task_id: task_id_str.clone(),
                        domain: req.domain.clone(),
                        backend: "worker".into(),
                        kind: "completed".into(),
                        message: s.clone(),
                    });
                }
                WorkerEvent::Failed { error } => {
                    summary = error.clone();
                    backend_failed = true;
                    let _ = self.store.append_worker_timeline(&WorkerTimelineRecord {
                        task_id: task_id_str.clone(),
                        domain: req.domain.clone(),
                        backend: "worker".into(),
                        kind: "failed".into(),
                        message: error.clone(),
                    });
                }
            }
            let _ = tx.send(ev).await;
        }

        if let Err(e) = exec_handle.await? {
            backend_failed = true;
            let _ = self.store.append_worker_timeline(&WorkerTimelineRecord {
                task_id: task_id_str.clone(),
                domain: req.domain.clone(),
                backend: "worker".into(),
                kind: "failed".into(),
                message: e.to_string(),
            });
            if summary.is_empty() {
                summary = e.to_string();
            }
        }

        let changed_files = wt_mgr.changed_files(&worktree_path).unwrap_or_default();
        let active_leases = self
            .store
            .list_active_leases(&self.active_epic_id, &task_id_str)
            .unwrap_or_default();
        let domain_refs: Vec<&str> = req.domain_globs.iter().map(String::as_str).collect();
        let lease_refs: Vec<&str> = active_leases.iter().map(String::as_str).collect();

        let glob_violations = if domain_refs.is_empty() {
            Vec::new()
        } else {
            let gate = GlobGate::new(&domain_refs, &lease_refs)?;
            gate.check_paths(&changed_files)
                .into_iter()
                .map(String::from)
                .collect()
        };

        let passed = !backend_failed && glob_violations.is_empty();
        let (db_status, is_conflict, bus_status) = if !glob_violations.is_empty() {
            let _ = self.store.record_event(
                &self.active_epic_id,
                &Uuid::new_v4().to_string(),
                "GlobViolation",
                &serde_json::json!({
                    "task_id": task_id_str,
                    "violations": glob_violations,
                })
                .to_string(),
            );
            ("conflict", true, WorkerStatus::ConflictDetected)
        } else if waiting_decision {
            ("waiting_decision", false, WorkerStatus::WaitingDecision)
        } else if backend_failed {
            ("failed", false, WorkerStatus::Failed)
        } else {
            // Done: it waits for the merge (the Inbox asks when a rule says to).
            ("completed", false, WorkerStatus::Completed)
        };

        self.store
            .update_worker_status(&task_id_str, db_status, is_conflict)?;
        claim.finish();
        self.bus.publish(HierarchyEvent::WorkerStatusChanged {
            task_id,
            status: bus_status,
        });

        Ok(WorkerRunOutcome {
            task_id,
            domain: req.domain,
            branch_name,
            worktree_path,
            changed_files,
            glob_violations,
            summary,
            passed,
        })
    }

    /// Dispatches multiple workers concurrently, each in its own isolated CoW worktree.
    pub async fn dispatch_parallel_workers(
        self: &Arc<Self>,
        requests: Vec<SpawnWorkerRequest>,
        tx: mpsc::Sender<(Uuid, WorkerEvent)>,
    ) -> Vec<Result<WorkerRunOutcome>> {
        let mut set = JoinSet::new();
        for req in requests {
            let engine = self.clone();
            let outer_tx = tx.clone();
            set.spawn(async move {
                let (w_tx, mut w_rx) = mpsc::channel::<WorkerEvent>(64);
                let fwd = tokio::spawn(async move {
                    while let Some(ev) = w_rx.recv().await {
                        let _ = outer_tx.send((Uuid::nil(), ev)).await;
                    }
                });
                let res = engine.run_worker_in_worktree(req, w_tx).await;
                let _ = fwd.await;
                res
            });
        }

        let mut outcomes = Vec::new();
        while let Some(joined) = set.join_next().await {
            match joined {
                Ok(r) => outcomes.push(r),
                Err(e) => outcomes.push(Err(e.into())),
            }
        }
        outcomes
    }

    /// Commits a Worker's worktree changes, optionally runs a `CodeRabbitBackend` review gate,
    /// performs a `git merge-tree --write-tree` conflict check, and merges cleanly into
    /// `target_branch` without altering the checked-out working directory.
    pub async fn gate_and_merge_worker(
        &self,
        domain: &str,
        task_id: Uuid,
        worktree_path: &Path,
        target_branch: &str,
        run_coderabbit_review: bool,
    ) -> Result<MergeGateOutcome> {
        let task_id_str = task_id.to_string();
        let wt_mgr = WorktreeManager::new(&self.repo_root);
        let pre_files = wt_mgr.changed_files(worktree_path).unwrap_or_default();

        // Execute PreMerge hooks (#14) before committing or merging.
        let hook_report = run_phase_hooks(
            &self.repo_root,
            Some(&self.store),
            &HookContextPayload {
                phase: HookPhase::PreMerge,
                task_id: task_id_str.clone(),
                domain: domain.to_string(),
                worktree_path: worktree_path.to_path_buf(),
                files: pre_files,
                detail: Some(format!("target_branch={target_branch}")),
            },
        )?;
        if hook_report.blocked {
            let msg = hook_report
                .blocking_reason
                .unwrap_or_else(|| "Blocked by PreMerge hook".into());
            return Ok(MergeGateOutcome {
                merged: false,
                conflicting_files: Vec::new(),
                tree_oid: None,
                review_findings: vec![msg],
            });
        }

        let commit_msg = format!("bellona({domain}): worker {task_id}");
        let _ = wt_mgr.commit_worktree_changes(worktree_path, &commit_msg)?;

        let mut review_findings = Vec::new();
        if run_coderabbit_review {
            let cr = CodeRabbitBackend::new(true);
            let (r_tx, mut r_rx) = mpsc::channel(64);
            let spec = WorkerTaskSpec {
                task_id,
                epic_id: self.active_epic_id.clone(),
                domain: domain.to_string(),
                worktree_path: worktree_path.to_path_buf(),
                prompt: format!("Review changes for domain {domain}"),
                command_override: None,
                use_sandbox: false,
                approval: Default::default(),
            };
            let _ = cr.run_task(spec, r_tx).await;
            while let Some(ev) = r_rx.recv().await {
                if let WorkerEvent::PtyLine(line) = ev {
                    review_findings.push(line);
                }
            }
        }

        let source_branch = format!("bellona/{domain}/{task_id}");
        let merge_res = wt_mgr.merge_branch_into_target(&source_branch, target_branch)?;

        if !merge_res.clean {
            self.store
                .update_worker_status(&task_id_str, "conflict", true)?;
            self.store.record_event(
                &self.active_epic_id,
                &Uuid::new_v4().to_string(),
                "MergeConflict",
                &serde_json::json!({
                    "task_id": task_id_str,
                    "target_branch": target_branch,
                    "conflicting_files": merge_res.conflicting_files,
                })
                .to_string(),
            )?;
            self.bus.publish(HierarchyEvent::WorkerStatusChanged {
                task_id,
                status: WorkerStatus::ConflictDetected,
            });
            return Ok(MergeGateOutcome {
                merged: false,
                conflicting_files: merge_res.conflicting_files,
                tree_oid: merge_res.tree_oid,
                review_findings,
            });
        }

        let _ = wt_mgr.remove_worktree(domain, task_id);
        self.approve_worker(&task_id_str)?;

        Ok(MergeGateOutcome {
            merged: true,
            conflicting_files: Vec::new(),
            tree_oid: merge_res.tree_oid,
            review_findings,
        })
    }

    /// Dispatches a Worker for `domain` by selecting the execution backend (`ssh_remote`,
    /// `coderabbit`, or `local_cli`) from the project's Coordinator `RoutingRule`s (#10).
    #[allow(clippy::too_many_arguments)]
    pub async fn dispatch_worker_from_rules(
        &self,
        epic_id: Option<&str>,
        domain: &str,
        domain_globs: Vec<String>,
        rule_tag: &str,
        prompt: &str,
        ssh_override: Option<SshHostConfig>,
        tx: mpsc::Sender<WorkerEvent>,
    ) -> Result<WorkerRunOutcome> {
        let rules = ProjectConfig::load(&self.repo_root)
            .map(|c| c.routing_rules)
            .unwrap_or_default();
        let backend = resolve_backend_from_rules(&rules, rule_tag, domain, ssh_override);
        self.run_worker_in_worktree(
            SpawnWorkerRequest {
                epic_id: epic_id.map(str::to_string),
                domain: domain.to_string(),
                domain_globs,
                prompt: prompt.to_string(),
                base_ref: "HEAD".into(),
                command_override: None,
                use_sandbox: false,
                backend,
            },
            tx,
        )
        .await
    }
}

/// Resolves a `WorkerBackend` (`CodeRabbitBackend`, `SshRemoteBackend`, or `LocalCliBackend`)
/// from Coordinator `RoutingRule`s (#10).
pub fn resolve_backend_from_rules(
    rules: &[RoutingRule],
    tag: &str,
    domain: &str,
    ssh_fallback: Option<SshHostConfig>,
) -> Arc<dyn WorkerBackend> {
    let matched_provider = rules
        .iter()
        .find(|r| {
            r.tag.eq_ignore_ascii_case(tag)
                || r.tag.eq_ignore_ascii_case(domain)
                || r.instruction
                    .to_ascii_lowercase()
                    .contains(&domain.to_ascii_lowercase())
        })
        .map(|r| r.provider.trim().to_string())
        .unwrap_or_default();

    let lower = matched_provider.to_ascii_lowercase();
    if lower == "coderabbit" || lower.contains("coderabbit") {
        return Arc::new(CodeRabbitBackend::new(true));
    }
    if let Some(ssh_target) = matched_provider.strip_prefix("ssh:") {
        let (dest, workdir) = match ssh_target.split_once(':') {
            Some((d, w)) => (d.trim(), w.trim()),
            None => (ssh_target.trim(), "~/workspace"),
        };
        return Arc::new(SshRemoteBackend::new(SshHostConfig::new(dest, workdir)));
    }
    if lower == "ssh"
        && let Some(cfg) = ssh_fallback
    {
        return Arc::new(SshRemoteBackend::new(cfg));
    }
    let binary = if lower.contains("codex") || lower.contains("openai") {
        "codex"
    } else if lower.contains("agy") || lower.contains("antigravity") {
        "agy"
    } else {
        "claude"
    };
    Arc::new(LocalCliBackend::new(binary))
}

pub struct SpawnWorkerRequest {
    /// The epic it works for; the engine's active epic when `None`.
    pub epic_id: Option<String>,
    pub domain: String,
    pub domain_globs: Vec<String>,
    pub prompt: String,
    pub base_ref: String,
    pub command_override: Option<Vec<String>>,
    pub use_sandbox: bool,
    pub backend: Arc<dyn WorkerBackend>,
}

#[derive(Debug, Clone)]
pub struct WorkerRunOutcome {
    pub task_id: Uuid,
    pub domain: String,
    pub branch_name: String,
    pub worktree_path: PathBuf,
    pub changed_files: Vec<String>,
    pub glob_violations: Vec<String>,
    pub summary: String,
    pub passed: bool,
}

#[derive(Debug, Clone)]
pub struct MergeGateOutcome {
    pub merged: bool,
    pub conflicting_files: Vec<String>,
    pub tree_oid: Option<String>,
    pub review_findings: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command as StdCommand;

    fn init_temp_git_repo() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bellona-broker-e2e-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("crates/core")).unwrap();
        std::fs::create_dir_all(dir.join("crates/ui")).unwrap();
        std::fs::write(dir.join("crates/core/lib.rs"), "pub fn core_v1() {}\n").unwrap();
        std::fs::write(dir.join("crates/ui/app.rs"), "pub fn ui_v1() {}\n").unwrap();

        let git = |args: &[&str]| {
            let out = StdCommand::new("git")
                .current_dir(&dir)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {:?} failed", args);
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.name", "BellonaTest"]);
        git(&["config", "user.email", "test@bellona.local"]);
        git(&["add", "."]);
        git(&["commit", "-m", "initial commit"]);
        dir
    }

    use crate::backends::{BackendKind, BoxFuture};

    /// A backend that records each run's task, worktree and prompt, and finishes.
    struct Recorder(std::sync::Mutex<Vec<(Uuid, PathBuf, String)>>);

    impl WorkerBackend for Recorder {
        fn kind(&self) -> BackendKind {
            BackendKind::LocalCli
        }

        fn label(&self) -> String {
            "recorder".into()
        }

        fn run_task<'a>(
            &'a self,
            spec: WorkerTaskSpec,
            tx: mpsc::Sender<WorkerEvent>,
        ) -> BoxFuture<'a, Result<()>> {
            Box::pin(async move {
                self.0
                    .lock()
                    .unwrap()
                    .push((spec.task_id, spec.worktree_path, spec.prompt));
                let _ = tx
                    .send(WorkerEvent::Started {
                        backend: BackendKind::LocalCli,
                        external_id: None,
                    })
                    .await;
                let _ = tx
                    .send(WorkerEvent::Completed {
                        summary: "done".into(),
                    })
                    .await;
                Ok(())
            })
        }
    }

    #[tokio::test]
    async fn a_finished_worker_continues_in_its_own_worktree_and_task() {
        let dir = init_temp_git_repo();
        let engine = CoreEngine::open_workspace(&dir).unwrap();
        let recorder = Arc::new(Recorder(Default::default()));
        let request = |prompt: &str| SpawnWorkerRequest {
            epic_id: Some("epic-7".into()),
            domain: "core".into(),
            domain_globs: vec!["crates/core/**".into()],
            prompt: prompt.into(),
            base_ref: "HEAD".into(),
            command_override: None,
            use_sandbox: false,
            backend: recorder.clone(),
        };
        let (tx, rx) = mpsc::channel(8);
        drop(rx);
        let first = engine
            .run_worker_in_worktree(request("Add a health check"), tx.clone())
            .await
            .unwrap();
        let task = first.task_id.to_string();
        let again = engine
            .continue_worker(&task, request("Use port 8080"), tx.clone())
            .await
            .unwrap();
        assert_eq!(again.task_id, first.task_id);
        assert_eq!(again.worktree_path, first.worktree_path);
        let runs = recorder.0.lock().unwrap().clone();
        assert_eq!(runs.len(), 2);
        assert_eq!(
            runs[1],
            (
                first.task_id,
                first.worktree_path.clone(),
                "Use port 8080".into()
            )
        );
        let record = engine
            .store
            .list_workers()
            .unwrap()
            .into_iter()
            .find(|w| w.task_id == task)
            .unwrap();
        assert_eq!(record.epic_id, "epic-7");
        assert_eq!(record.title, "Add a health check");
        assert_eq!(record.status, "completed");
        assert!(
            engine
                .store
                .list_worker_timeline(&task)
                .unwrap()
                .iter()
                .any(|e| e.message == "Continuing with your message")
        );

        // Nothing to continue in once its worktree is gone, or for a worker that isn't.
        std::fs::remove_dir_all(&first.worktree_path).unwrap();
        let gone = engine
            .continue_worker(&task, request("Again"), tx.clone())
            .await
            .unwrap_err();
        assert!(gone.to_string().contains("worktree is gone"), "{gone}");
        assert!(
            engine
                .continue_worker("no-such-task", request("Hi"), tx)
                .await
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_dispatched_worker_runs_its_agent_in_mode_under_its_epic() {
        use std::os::unix::fs::PermissionsExt;
        let dir = init_temp_git_repo();
        // A stand-in `claude` that records the arguments it was given.
        let bin = std::env::temp_dir().join(format!("bellona-fake-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&bin).unwrap();
        let fake = bin.join("claude");
        let log = bin.join("args.txt");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\necho done\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

        let engine = CoreEngine::open_workspace(&dir).unwrap();
        engine.set_granted_modes(HashMap::from([(
            "core".to_string(),
            ApprovalMode::ScopedAutoApprove,
        )]));
        let (tx, rx) = mpsc::channel(1);
        drop(rx);
        let outcome = engine
            .run_worker_in_worktree(
                SpawnWorkerRequest {
                    epic_id: Some("epic-42".into()),
                    domain: "core".into(),
                    domain_globs: vec!["crates/core/**".into()],
                    prompt: "Add a health check".into(),
                    base_ref: "HEAD".into(),
                    command_override: None,
                    use_sandbox: false,
                    backend: Arc::new(LocalCliBackend::new(fake.display().to_string())),
                },
                tx,
            )
            .await
            .unwrap();
        assert!(outcome.passed, "{}", outcome.summary);
        let args = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            [
                "-p",
                "--permission-mode",
                "acceptEdits",
                "Add a health check"
            ]
        );
        let record = engine
            .store
            .list_workers()
            .unwrap()
            .into_iter()
            .find(|w| w.task_id == outcome.task_id.to_string())
            .unwrap();
        assert_eq!(record.epic_id, "epic-42");
        assert_eq!(record.backend, fake.display().to_string());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&bin);
    }

    #[test]
    fn level_up_grants_raise_a_domain_but_never_lower_it() {
        let engine = CoreEngine::open_in_memory().unwrap();
        assert_eq!(
            engine.approval_mode("worker", "core"),
            ApprovalMode::AskOnWriteShell
        );
        engine.set_granted_modes(HashMap::from([
            ("core".to_string(), ApprovalMode::ScopedAutoApprove),
            ("web".to_string(), ApprovalMode::ReadOnlyPlan),
        ]));
        assert_eq!(
            engine.approval_mode("worker", "core"),
            ApprovalMode::ScopedAutoApprove
        );
        assert_eq!(
            engine.approval_mode("worker", "web"),
            ApprovalMode::AskOnWriteShell
        );
        assert_eq!(
            engine.approval_mode("worker", "docs"),
            ApprovalMode::AskOnWriteShell
        );
        // A raised domain's writes in scope no longer wait for approval.
        let in_scope = engine
            .check_tool_approval(
                "worker",
                "t-1",
                "core",
                &["src/**".into()],
                "write",
                "src/a.rs",
            )
            .unwrap();
        assert_eq!(in_scope, ToolCheckOutcome::Allowed);
        let elsewhere = engine
            .check_tool_approval(
                "worker",
                "t-2",
                "web",
                &["src/**".into()],
                "write",
                "src/a.rs",
            )
            .unwrap();
        assert!(matches!(elsewhere, ToolCheckOutcome::PendingPrompt(_)));
    }

    #[tokio::test]
    async fn parallel_worktree_execution_glob_gate_and_merge_gate() {
        let repo = init_temp_git_repo();
        let engine = Arc::new(CoreEngine::open_workspace(&repo).unwrap());
        let (tx, _rx) = mpsc::channel(64);

        // Worker 1: stays within crates/core/** -> should pass and merge cleanly
        let req_ok = SpawnWorkerRequest {
            epic_id: None,
            domain: "core".into(),
            domain_globs: vec!["crates/core/**".into()],
            prompt: "update core".into(),
            base_ref: "main".into(),
            command_override: Some(vec![
                "sh".into(),
                "-c".into(),
                "echo 'pub fn core_v2() {}' >> crates/core/lib.rs".into(),
            ]),
            use_sandbox: false,
            backend: Arc::new(LocalCliBackend::new("sh")),
        };

        // Worker 2: touches crates/ui/app.rs while scoped to crates/core/** -> GlobGate violation
        let req_violation = SpawnWorkerRequest {
            epic_id: None,
            domain: "core".into(),
            domain_globs: vec!["crates/core/**".into()],
            prompt: "out of scope edit".into(),
            base_ref: "main".into(),
            command_override: Some(vec![
                "sh".into(),
                "-c".into(),
                "echo '// violation' >> crates/ui/app.rs".into(),
            ]),
            use_sandbox: false,
            backend: Arc::new(LocalCliBackend::new("sh")),
        };

        let outcomes = engine
            .dispatch_parallel_workers(vec![req_ok, req_violation], tx)
            .await;
        assert_eq!(outcomes.len(), 2);

        let mut ok_outcome = None;
        let mut vio_outcome = None;
        for res in outcomes {
            let o = res.unwrap();
            if o.glob_violations.is_empty() {
                ok_outcome = Some(o);
            } else {
                vio_outcome = Some(o);
            }
        }

        let ok_o = ok_outcome.expect("expected passing worker");
        assert!(ok_o.passed);
        assert!(
            ok_o.changed_files
                .contains(&"crates/core/lib.rs".to_string())
        );

        let vio_o = vio_outcome.expect("expected glob violation worker");
        assert!(!vio_o.passed);
        assert_eq!(vio_o.glob_violations, vec!["crates/ui/app.rs"]);

        // Merge gate on clean worker -> merges into epic branch cleanly
        let merge_res = engine
            .gate_and_merge_worker(
                &ok_o.domain,
                ok_o.task_id,
                &ok_o.worktree_path,
                &engine.active_epic_branch,
                false,
            )
            .await
            .unwrap();
        assert!(merge_res.merged);
        assert!(merge_res.conflicting_files.is_empty());

        let _ = WorktreeManager::new(&repo).remove_worktree(&vio_o.domain, vio_o.task_id);
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test]
    async fn merge_gate_detects_real_git_conflict() {
        let repo = init_temp_git_repo();
        let engine = Arc::new(CoreEngine::open_workspace(&repo).unwrap());
        let (tx, _rx) = mpsc::channel(64);

        // Two workers modify the same line of crates/core/lib.rs differently
        let r1 = engine
            .run_worker_in_worktree(
                SpawnWorkerRequest {
                    epic_id: None,
                    domain: "core".into(),
                    domain_globs: vec!["crates/core/**".into()],
                    prompt: "edit A".into(),
                    base_ref: "main".into(),
                    command_override: Some(vec![
                        "sh".into(),
                        "-c".into(),
                        "echo 'pub fn core_a() {}' > crates/core/lib.rs".into(),
                    ]),
                    use_sandbox: false,
                    backend: Arc::new(LocalCliBackend::new("sh")),
                },
                tx.clone(),
            )
            .await
            .unwrap();

        let r2 = engine
            .run_worker_in_worktree(
                SpawnWorkerRequest {
                    epic_id: None,
                    domain: "core".into(),
                    domain_globs: vec!["crates/core/**".into()],
                    prompt: "edit B".into(),
                    base_ref: "main".into(),
                    command_override: Some(vec![
                        "sh".into(),
                        "-c".into(),
                        "echo 'pub fn core_b() {}' > crates/core/lib.rs".into(),
                    ]),
                    use_sandbox: false,
                    backend: Arc::new(LocalCliBackend::new("sh")),
                },
                tx,
            )
            .await
            .unwrap();

        let m1 = engine
            .gate_and_merge_worker(
                &r1.domain,
                r1.task_id,
                &r1.worktree_path,
                &engine.active_epic_branch,
                false,
            )
            .await
            .unwrap();
        assert!(m1.merged);

        let m2 = engine
            .gate_and_merge_worker(
                &r2.domain,
                r2.task_id,
                &r2.worktree_path,
                &engine.active_epic_branch,
                false,
            )
            .await
            .unwrap();
        assert!(!m2.merged);
        assert!(
            m2.conflicting_files
                .contains(&"crates/core/lib.rs".to_string())
        );

        let _ = WorktreeManager::new(&repo).remove_worktree(&r2.domain, r2.task_id);
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn coordinator_rules_route_to_coderabbit_and_ssh_backends_and_decision_gates_roundtrip() {
        use crate::backends::BackendKind;
        let rules = vec![
            RoutingRule {
                tag: "cloud-audit".into(),
                instruction: "Run deep security audits on CodeRabbit Cloud".into(),
                provider: "coderabbit".into(),
            },
            RoutingRule {
                tag: "gpu-bench".into(),
                instruction: "Run heavy builds over remote SSH".into(),
                provider: "ssh:dev@build-box:/srv/bellona".into(),
            },
        ];
        assert_eq!(
            resolve_backend_from_rules(&rules, "cloud-audit", "core", None).kind(),
            BackendKind::CodeRabbitCloud
        );
        assert_eq!(
            resolve_backend_from_rules(&rules, "gpu-bench", "core", None).kind(),
            BackendKind::SshRemote
        );

        let engine = CoreEngine::open_in_memory().unwrap();
        let gate = engine
            .raise_decision_gate(
                "task-42",
                "core",
                "Which serialization format?",
                vec!["JSON".into(), "MessagePack".into()],
            )
            .unwrap();
        assert_eq!(engine.store.list_open_decision_gates().unwrap().len(), 1);
        let answered = engine
            .reply_decision_gate(&gate.gate_id, "JSON", "user")
            .unwrap()
            .unwrap();
        assert_eq!(answered.answer.as_deref(), Some("JSON"));
        assert!(engine.store.list_open_decision_gates().unwrap().is_empty());
    }
}
