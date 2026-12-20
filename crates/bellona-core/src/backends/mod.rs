pub mod coderabbit;
pub mod local_cli;
pub mod native_rust;
pub mod ssh_remote;

pub use coderabbit::{CodeRabbitBackend, CodeRabbitNdjsonEvent};
pub use local_cli::LocalCliBackend;
pub use native_rust::{LlmProvider, NativeRustBackend};
pub use ssh_remote::{SshHostConfig, SshRemoteBackend};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use tokio::sync::mpsc;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackendKind {
    NativeRust,
    LocalCli,
    CodeRabbitCloud,
    SshRemote,
}

#[derive(Debug, Clone)]
pub struct WorkerTaskSpec {
    pub task_id: Uuid,
    pub epic_id: String,
    pub domain: String,
    pub worktree_path: PathBuf,
    pub prompt: String,
    pub command_override: Option<Vec<String>>,
    pub use_sandbox: bool,
    /// How far an agent CLI may go without asking; becomes its permission flags.
    pub approval: crate::gates::ApprovalMode,
}

#[derive(Debug, Clone)]
pub enum WorkerEvent {
    Started {
        backend: BackendKind,
        external_id: Option<String>,
    },
    PtyLine(String),
    CompressedSummary {
        summary: String,
        tokens_saved: u64,
    },
    NeedsAnswer {
        question: String,
        answer_template: Option<String>,
    },
    Completed {
        summary: String,
    },
    Failed {
        error: String,
    },
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Pluggable execution backend for Bellona Workers (`LocalCli`, `NativeRust`, `CodeRabbitCloud`, `SshRemote`).
pub trait WorkerBackend: Send + Sync {
    fn kind(&self) -> BackendKind;

    /// What a worker record shows as its backend: the agent's program where there is one.
    fn label(&self) -> String {
        format!("{:?}", self.kind())
    }

    fn run_task<'a>(
        &'a self,
        spec: WorkerTaskSpec,
        tx: mpsc::Sender<WorkerEvent>,
    ) -> BoxFuture<'a, Result<()>>;
}
