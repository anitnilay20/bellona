use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::backends::{LocalCliBackend, WorkerBackend, WorkerEvent, WorkerTaskSpec};
use crate::discovery::{DiscoveredDomain, discover_workspace_domains};
use crate::hierarchy::{Domain, HierarchyBus, HierarchyEvent, WorkerStatus};
use crate::state::StateStore;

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
        store.upsert_epic(&epic_id, "CoW Worktree & Orchestrator", &epic_branch, "running")?;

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
        self.store.update_worker_status(task_id, "approved", false)?;
        self.store.record_event(
            &self.active_epic_id,
            &cid,
            "WorkerApproved",
            &serde_json::json!({ "task_id": task_id, "epic_branch": self.active_epic_branch }).to_string(),
        )?;
        if let Ok(uuid) = Uuid::parse_str(task_id) {
            self.bus.publish(HierarchyEvent::WorkerStatusChanged {
                task_id: uuid,
                status: WorkerStatus::Completed,
            });
        }
        Ok(())
    }
}
