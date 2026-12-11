use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

use super::{BackendKind, BoxFuture, WorkerBackend, WorkerEvent, WorkerTaskSpec};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeRabbitTurn {
    pub outcome: Option<String>,
    pub output_kind: Option<String>,
    pub final_reply: Option<String>,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeRabbitNdjsonEvent {
    #[serde(rename = "type")]
    pub event_type: String,
    pub phase: Option<String>,
    pub status: Option<String>,
    pub task_id: Option<String>,
    pub url: Option<String>,
    pub message: Option<String>,
    pub client_operation_id: Option<String>,
    pub answer_template: Option<String>,
    pub turn: Option<CodeRabbitTurn>,
}

/// Drives CodeRabbit Cloud tasks via `coderabbit code new --agent --private -`
/// and `coderabbit code resume --agent --interactive <task_id>`, parsing NDJSON records
/// and respecting exit codes 0, 1, 3 (`answer_question`), and 4 (9-min watch limit).
pub struct CodeRabbitBackend {
    pub private_mode: bool,
}

impl CodeRabbitBackend {
    pub fn new(private_mode: bool) -> Self {
        Self { private_mode }
    }

    pub fn parse_ndjson_line(line: &str) -> Option<CodeRabbitNdjsonEvent> {
        serde_json::from_str::<CodeRabbitNdjsonEvent>(line.trim()).ok()
    }
}

impl WorkerBackend for CodeRabbitBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::CodeRabbitCloud
    }

    fn run_task<'a>(
        &'a self,
        spec: WorkerTaskSpec,
        tx: mpsc::Sender<WorkerEvent>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let mut args = vec!["code", "new", "--agent"];
            if self.private_mode {
                args.push("--private");
            }
            args.push("-");

            let mut child = Command::new("coderabbit")
                .current_dir(&spec.worktree_path)
                .args(&args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .context("Failed to spawn `coderabbit code new --agent`")?;

            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(spec.prompt.as_bytes()).await?;
                stdin.shutdown().await?;
            }

            let stdout = child.stdout.take().context("missing stdout")?;
            let mut lines = BufReader::new(stdout).lines();

            let mut needs_answer = false;

            while let Some(line) = lines.next_line().await? {
                let _ = tx.send(WorkerEvent::PtyLine(line.clone())).await;
                if let Some(ev) = Self::parse_ndjson_line(&line) {
                    if ev.status.as_deref() == Some("task_submitted") {
                        let _ = tx
                            .send(WorkerEvent::Started {
                                backend: BackendKind::CodeRabbitCloud,
                                external_id: ev.task_id.clone(),
                            })
                            .await;
                    } else if ev.event_type == "complete"
                        || ev.status.as_deref() == Some("turn_completed")
                    {
                        let summary = ev
                            .turn
                            .and_then(|t| t.final_reply)
                            .or(ev.message)
                            .unwrap_or_else(|| "CodeRabbit turn completed".into());
                        let _ = tx.send(WorkerEvent::Completed { summary }).await;
                    } else if ev.event_type == "error"
                        || ev.status.as_deref() == Some("turn_failed")
                    {
                        let error = ev
                            .turn
                            .and_then(|t| t.error_message)
                            .or(ev.message)
                            .unwrap_or_else(|| "CodeRabbit turn failed".into());
                        let _ = tx.send(WorkerEvent::Failed { error }).await;
                    } else if ev.status.as_deref() == Some("answer_question") {
                        needs_answer = true;
                        let _ = tx
                            .send(WorkerEvent::NeedsAnswer {
                                question: ev
                                    .message
                                    .unwrap_or_else(|| "CodeRabbit requires user input".into()),
                                answer_template: ev.answer_template,
                            })
                            .await;
                    }
                }
            }

            let status = child.wait().await?;
            match status.code() {
                Some(3) if !needs_answer => {
                    let _ = tx
                        .send(WorkerEvent::NeedsAnswer {
                            question: "CodeRabbit paused for user answer (exit 3)".into(),
                            answer_template: None,
                        })
                        .await;
                }
                Some(4) => {
                    let _ = tx
                        .send(WorkerEvent::PtyLine(
                            "[coderabbit] 9-minute watch limit reached (exit 4); reattach read-only with `coderabbit code resume`"
                                .into(),
                        ))
                        .await;
                }
                _ => {}
            }

            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_coderabbit_ndjson_records() {
        let submitted = r#"{"type":"status","phase":"code","status":"task_submitted","taskId":"task-123","url":"https://app.coderabbit.ai/code/tasks/task-123","message":"Cloud task task-123 submitted.","clientOperationId":null}"#;
        let ev1 = CodeRabbitBackend::parse_ndjson_line(submitted).unwrap();
        assert_eq!(ev1.status.as_deref(), Some("task_submitted"));
        assert_eq!(ev1.task_id.as_deref(), Some("task-123"));

        let completed = r#"{"type":"complete","phase":"code","status":"turn_completed","taskId":"task-123","turn":{"outcome":"completed","outputKind":"patch","finalReply":"Added regression test."}}"#;
        let ev2 = CodeRabbitBackend::parse_ndjson_line(completed).unwrap();
        assert_eq!(ev2.event_type, "complete");
        assert_eq!(
            ev2.turn.unwrap().final_reply.as_deref(),
            Some("Added regression test.")
        );
    }
}
