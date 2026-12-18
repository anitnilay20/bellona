use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::backends::{
    CodeRabbitBackend, LocalCliBackend, WorkerBackend, WorkerEvent, WorkerTaskSpec,
};
use crate::discovery::{DiscoveredDomain, discover_workspace_domains};
use crate::hierarchy::{Domain, HierarchyBus, HierarchyEvent, WorkerStatus};
use crate::mcp::{McpServer, McpSocketHandle};
use crate::sandbox::GlobGate;
use crate::state::{StateStore, WorkerRecord};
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
}

impl CoreEngine {
    pub fn open_workspace(repo_root: impl AsRef<Path>) -> Result<Self> {
        let root = repo_root.as_ref().to_path_buf();
        let db_path = root.join(".bellona").join("bellona.db");
        let store = StateStore::open(db_path)?;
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
        let wt_mgr = WorktreeManager::new(&self.repo_root);
        let worktree_path = wt_mgr.create_worktree(&req.domain, task_id, &req.base_ref)?;
        let branch_name = format!("bellona/{}/{}", req.domain, task_id);

        let backend_label = format!("{:?}", req.backend.kind());
        self.store.upsert_worker(&WorkerRecord {
            task_id: task_id_str.clone(),
            epic_id: self.active_epic_id.clone(),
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

        self.bus.publish(HierarchyEvent::WorkerStatusChanged {
            task_id,
            status: WorkerStatus::Running,
        });

        let (inner_tx, mut inner_rx) = mpsc::channel::<WorkerEvent>(128);
        let spec = WorkerTaskSpec {
            task_id,
            epic_id: self.active_epic_id.clone(),
            domain: req.domain.clone(),
            worktree_path: worktree_path.clone(),
            prompt: req.prompt.clone(),
            command_override: req.command_override,
            use_sandbox: req.use_sandbox,
        };

        let backend = req.backend;
        let exec_handle = tokio::spawn(async move { backend.run_task(spec, inner_tx).await });

        let mut summary = String::new();
        let mut backend_failed = false;

        while let Some(ev) = inner_rx.recv().await {
            match &ev {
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
                }
                WorkerEvent::Failed { error } => {
                    summary = error.clone();
                    backend_failed = true;
                }
                _ => {}
            }
            let _ = tx.send(ev).await;
        }

        if let Err(e) = exec_handle.await? {
            backend_failed = true;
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
        } else if backend_failed {
            ("failed", false, WorkerStatus::Terminated)
        } else {
            ("waiting_approval", false, WorkerStatus::WaitingApproval)
        };

        self.store
            .update_worker_status(&task_id_str, db_status, is_conflict)?;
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
}

pub struct SpawnWorkerRequest {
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

    #[tokio::test]
    async fn parallel_worktree_execution_glob_gate_and_merge_gate() {
        let repo = init_temp_git_repo();
        let engine = Arc::new(CoreEngine::open_workspace(&repo).unwrap());
        let (tx, _rx) = mpsc::channel(64);

        // Worker 1: stays within crates/core/** -> should pass and merge cleanly
        let req_ok = SpawnWorkerRequest {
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
}
