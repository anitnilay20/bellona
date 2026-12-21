use anyhow::{Context, Result};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::compressor::{FilterRule, compress_command_output};
use crate::gates::agent_command;
use crate::sandbox::generate_macos_seatbelt_profile;

use super::{BackendKind, BoxFuture, WorkerBackend, WorkerEvent, WorkerTaskSpec};

/// Executes a local CLI agent (`claude`, `codex`, `gemini`) or scoped command
/// inside the Worker's isolated `.bellona/worktrees/` directory (with optional macOS Seatbelt).
pub struct LocalCliBackend {
    pub default_program: String,
}

impl LocalCliBackend {
    pub fn new(default_program: impl Into<String>) -> Self {
        Self {
            default_program: default_program.into(),
        }
    }
}

impl WorkerBackend for LocalCliBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::LocalCli
    }

    fn label(&self) -> String {
        self.default_program.clone()
    }

    fn run_task<'a>(
        &'a self,
        spec: WorkerTaskSpec,
        tx: mpsc::Sender<WorkerEvent>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let _ = tx
                .send(WorkerEvent::Started {
                    backend: BackendKind::LocalCli,
                    external_id: None,
                })
                .await;

            let argv: Vec<String> = if let Some(cmd) = spec.command_override {
                cmd
            } else {
                agent_command(&self.default_program, &spec.prompt, spec.approval)?
            };

            let (program, args) = if spec.use_sandbox && cfg!(target_os = "macos") {
                let profile = generate_macos_seatbelt_profile(&spec.worktree_path);
                let mut sb_args = vec!["-p".to_string(), profile];
                sb_args.extend(argv);
                ("sandbox-exec".to_string(), sb_args)
            } else {
                let prog = argv.first().cloned().unwrap_or_else(|| "sh".into());
                let rest = argv.into_iter().skip(1).collect();
                (prog, rest)
            };

            let mut child = Command::new(&program)
                .current_dir(&spec.worktree_path)
                .args(&args)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .with_context(|| format!("Failed to spawn local worker command: {program}"))?;

            let stdout = child.stdout.take().context("missing stdout")?;
            let stderr = child.stderr.take().context("missing stderr")?;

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
                        summary: format!("Local worker exited cleanly ({status})"),
                    })
                    .await;
            } else {
                let _ = tx
                    .send(WorkerEvent::Failed {
                        error: format!("Local worker failed with {status}"),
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
    use uuid::Uuid;

    #[tokio::test]
    async fn local_cli_backend_streams_pty_and_compresses_output() {
        let backend = LocalCliBackend::new("sh");
        let (tx, mut rx) = mpsc::channel(32);
        let spec = WorkerTaskSpec {
            task_id: Uuid::new_v4(),
            epic_id: "epic-test".into(),
            domain: "core".into(),
            worktree_path: std::env::temp_dir(),
            prompt: String::new(),
            command_override: Some(vec![
                "sh".into(),
                "-c".into(),
                "echo 'Compiling serde v1.0'; echo 'Compiling tokio v1.54'; echo 'Compiling bellona v0.1.0'; echo 'test result: ok. 1 passed'".into(),
            ]),
            use_sandbox: false,
            approval: Default::default(),
        };

        backend.run_task(spec, tx).await.unwrap();

        let mut saw_pty = false;
        let mut saw_saved = false;
        let mut saw_complete = false;
        while let Some(ev) = rx.recv().await {
            match ev {
                WorkerEvent::PtyLine(_) => saw_pty = true,
                WorkerEvent::CompressedSummary {
                    summary,
                    tokens_saved,
                } => {
                    assert!(!summary.contains("Compiling bellona"));
                    assert!(summary.contains("test result: ok"));
                    assert!(tokens_saved > 0);
                    saw_saved = true;
                }
                WorkerEvent::Completed { .. } => saw_complete = true,
                _ => {}
            }
        }
        assert!(saw_pty && saw_saved && saw_complete);
    }
}
