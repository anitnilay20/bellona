use anyhow::{Context, Result};
use git2::{Repository, WorktreeAddOptions};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub struct WorktreeManager {
    repo_root: PathBuf,
}

impl WorktreeManager {
    pub fn new(repo_root: impl AsRef<Path>) -> Self {
        Self {
            repo_root: repo_root.as_ref().to_path_buf(),
        }
    }

    pub fn create_worktree(&self, domain: &str, task_id: Uuid) -> Result<PathBuf> {
        let repo = Repository::open(&self.repo_root)
            .context("Failed to open git repository for worktree creation")?;

        let wt_name = format!("bellona-{domain}-{task_id}");
        let wt_dir = self
            .repo_root
            .join(".bellona")
            .join("worktrees")
            .join(domain)
            .join(task_id.to_string());

        if let Some(parent) = wt_dir.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let opts = WorktreeAddOptions::new();
        repo.worktree(&wt_name, &wt_dir, Some(&opts))
            .with_context(|| format!("Failed to create worktree at {}", wt_dir.display()))?;

        Ok(wt_dir)
    }

    pub fn prune_worktree(&self, domain: &str, task_id: Uuid) -> Result<()> {
        let wt_dir = self
            .repo_root
            .join(".bellona")
            .join("worktrees")
            .join(domain)
            .join(task_id.to_string());

        if wt_dir.exists() {
            std::fs::remove_dir_all(&wt_dir)?;
        }
        Ok(())
    }
}
