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
    Dictator,
    Commander(Domain),
    Soldier { domain: Domain, task_id: Uuid },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum SoldierStatus {
    Queued,
    Running,
    WaitingApproval,
    ConflictDetected,
    Completed,
    Terminated,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HierarchyEvent {
    EpicAssigned {
        epic_id: Uuid,
        domain: Domain,
        summary: String,
    },
    SoldierSpawned {
        task_id: Uuid,
        domain: Domain,
        worktree_path: String,
        model: String,
    },
    SoldierStatusChanged {
        task_id: Uuid,
        status: SoldierStatus,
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
