use anyhow::{Context, Result};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::compressor::{FilterRule, compress_command_output};

use super::{BackendKind, BoxFuture, WorkerBackend, WorkerEvent, WorkerTaskSpec};

#[derive(Debug, Clone)]
pub struct SshHostConfig {
    pub destination: String,
    pub port: Option<u16>,
    pub remote_workdir: String,
    pub control_path: String,
}

impl SshHostConfig {
    pub fn new(destination: impl Into<String>, remote_workdir: impl Into<String>) -> Self {
        Self {
            destination: destination.into(),
            port: None,
            remote_workdir: remote_workdir.into(),
            control_path: "/tmp/bellona-ssh-%r@%h:%p".into(),
        }
    }

    pub fn build_ssh_args(&self, remote_cmd: &str) -> Vec<String> {
        let mut args = vec![
            "-o".to_string(),
            "BatchMode=yes".to_string(),
            "-o".to_string(),
            "ControlMaster=auto".to_string(),
            "-o".to_string(),
            "ControlPersist=60".to_string(),
            "-o".to_string(),
            format!("ControlPath={}", self.control_path),
        ];
        if let Some(p) = self.port {
            args.push("-p".to_string());
            args.push(p.to_string());
        }
        args.push(self.destination.clone());
        args.push(format!("cd {} && {}", self.remote_workdir, remote_cmd));
        args
    }
}

/// Executes Worker tasks on a remote Linux/macOS host over multiplexed SSH (`ControlMaster`),
/// streaming raw PTY lines to `bellona-ui` while compressing LLM context via `bellona-compressor`.
pub struct SshRemoteBackend {
    pub host: SshHostConfig,
}

impl SshRemoteBackend {
    pub fn new(host: SshHostConfig) -> Self {
        Self { host }
    }

    /// Fetches `git diff HEAD` from the remote SSH workdir over the multiplexed connection.
    pub fn fetch_remote_patch_sync(&self) -> Result<String> {
        let args = self.host.build_ssh_args("git diff --no-color HEAD");
        let out = std::process::Command::new("ssh")
            .args(&args)
            .output()
            .with_context(|| format!("Failed to fetch patch from {}", self.host.destination))?;
        if !out.status.success() {
            anyhow::bail!(
                "Remote git diff failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Applies a fetched remote patch into a local Worker worktree.
    pub fn apply_patch_to_worktree(worktree_path: &std::path::Path, patch: &str) -> Result<()> {
        if patch.trim().is_empty() {
            return Ok(());
        }
        use std::io::Write;
        let mut child = std::process::Command::new("git")
            .current_dir(worktree_path)
            .args(["apply", "--whitespace=nowarn", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("Failed to spawn git apply for remote patch")?;
        if let Some(mut sin) = child.stdin.take() {
            sin.write_all(patch.as_bytes())?;
        }
        let out = child.wait_with_output()?;
        if !out.status.success() {
            anyhow::bail!(
                "Applying remote patch failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }

    /// Pushes the active remote branch from the SSH host to `origin`.
    pub fn push_remote_branch_sync(&self, branch: &str) -> Result<String> {
        let args = self
            .host
            .build_ssh_args(&format!("git push -u origin {branch}"));
        let out = std::process::Command::new("ssh")
            .args(&args)
            .output()
            .with_context(|| format!("Failed to push branch on {}", self.host.destination))?;
        if !out.status.success() {
            anyhow::bail!(
                "Remote git push failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(format!(
            "Pushed `{branch}` from remote host {}",
            self.host.destination
        ))
    }
}

impl WorkerBackend for SshRemoteBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::SshRemote
    }

    fn run_task<'a>(
        &'a self,
        spec: WorkerTaskSpec,
        tx: mpsc::Sender<WorkerEvent>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let _ = tx
                .send(WorkerEvent::Started {
                    backend: BackendKind::SshRemote,
                    external_id: Some(self.host.destination.clone()),
                })
                .await;

            let remote_cmd = if let Some(cmd) = spec.command_override {
                cmd.join(" ")
            } else {
                spec.prompt
            };

            let args = self.host.build_ssh_args(&remote_cmd);
            let mut child = Command::new("ssh")
                .args(&args)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .with_context(|| format!("Failed to spawn ssh to {}", self.host.destination))?;

            let stdout = child.stdout.take().context("missing ssh stdout")?;
            let stderr = child.stderr.take().context("missing ssh stderr")?;
            let mut out_lines = BufReader::new(stdout).lines();
            let mut err_lines = BufReader::new(stderr).lines();
            let mut raw_buf = String::new();

            loop {
                tokio::select! {
                    line = out_lines.next_line() => {
                        match line? {
                            Some(l) => {
                                raw_buf.push_str(&l);
                                raw_buf.push('\n');
                                let _ = tx.send(WorkerEvent::PtyLine(l)).await;
                            }
                            None => break,
                        }
                    }
                    line = err_lines.next_line() => {
                        if let Ok(Some(l)) = line {
                            raw_buf.push_str(&l);
                            raw_buf.push('\n');
                            let _ = tx.send(WorkerEvent::PtyLine(l)).await;
                        }
                    }
                }
            }

            let status = child.wait().await?;
            let compressed = compress_command_output(&raw_buf, &FilterRule::default());
            let _ = tx
                .send(WorkerEvent::CompressedSummary {
                    summary: compressed.compressed,
                    tokens_saved: compressed.estimated_tokens_saved,
                })
                .await;

            if status.success() {
                let _ = tx
                    .send(WorkerEvent::Completed {
                        summary: format!("SSH worker completed on {}", self.host.destination),
                    })
                    .await;
            } else {
                let _ = tx
                    .send(WorkerEvent::Failed {
                        error: format!("SSH worker failed on {} ({status})", self.host.destination),
                    })
                    .await;
            }

            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_multiplexed_ssh_args() {
        let mut cfg = SshHostConfig::new("dev@gpu-box.local", "/srv/bellona");
        cfg.port = Some(2222);
        let args = cfg.build_ssh_args("cargo test");
        assert!(args.contains(&"ControlMaster=auto".to_string()));
        assert!(args.contains(&"BatchMode=yes".to_string()));
        assert!(args.contains(&"-p".to_string()));
        assert!(args.contains(&"2222".to_string()));
        assert_eq!(args.last().unwrap(), "cd /srv/bellona && cargo test");
    }
}
