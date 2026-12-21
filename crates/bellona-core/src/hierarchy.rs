use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum Domain {
    Sso,
    Verify,
    DesktopApp,
    CloudAgent,
    Custom(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum AgentRole {
    Orchestrator,
    Coordinator(Domain),
    Worker { domain: Domain, task_id: Uuid },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum WorkerStatus {
    Queued,
    Running,
    WaitingApproval,
    WaitingDecision,
    PausedBudget,
    ConflictDetected,
    Completed,
    Terminated,
    /// Its run failed (the agent errored or exited before finishing).
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HierarchyEvent {
    EpicAssigned {
        epic_id: Uuid,
        domain: Domain,
        summary: String,
    },
    WorkerSpawned {
        task_id: Uuid,
        domain: Domain,
        worktree_path: String,
        model: String,
    },
    WorkerStatusChanged {
        task_id: Uuid,
        status: WorkerStatus,
    },
    DependencyRequest {
        from_task: Uuid,
        from_domain: Domain,
        target_domain: Domain,
        reason: String,
    },
    StateConflictRaised {
        conflict_id: Uuid,
        domains: (Domain, Domain),
        overlapping_files: Vec<String>,
    },
    SandboxDenied {
        denial_id: String,
        worker_id: String,
        domain: String,
        blocked_path: String,
        reason: String,
        kind: String,
    },
    DecisionGateRaised {
        gate_id: String,
        task_id: Uuid,
        domain: String,
        question: String,
        options: Vec<String>,
    },
    /// A worker's own report through Bellona's tools: a progress line, or the checks it
    /// ran (`passed` set) and what they were.
    WorkerReported {
        task_id: Uuid,
        summary: String,
        passed: Option<bool>,
    },
}

pub struct HierarchyBus {
    tx: broadcast::Sender<HierarchyEvent>,
}

impl HierarchyBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        Self { tx }
    }

    pub fn publish(&self, event: HierarchyEvent) {
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<HierarchyEvent> {
        self.tx.subscribe()
    }
}
