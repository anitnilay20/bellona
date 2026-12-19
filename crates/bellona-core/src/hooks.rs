use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::state::{HookLogRecord, StateStore};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HookPhase {
    PreEdit,
    PostEdit,
    PostTest,
    PreMerge,
}

impl HookPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PreEdit => "PreEdit",
            Self::PostEdit => "PostEdit",
            Self::PostTest => "PostTest",
            Self::PreMerge => "PreMerge",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookDefinition {
    pub phase: HookPhase,
    pub command: String,
    #[serde(default = "default_blocking")]
    pub blocking: bool,
    #[serde(default)]
    pub glob_filter: Option<String>,
}

fn default_blocking() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HooksConfig {
    #[serde(default)]
    pub hooks: Vec<HookDefinition>,
}

impl HooksConfig {
    pub fn hooks_path(repo_root: impl AsRef<Path>) -> PathBuf {
        repo_root.as_ref().join(".bellona").join("hooks.json")
    }

    /// Loads hook definitions from `.bellona/hooks.json`, falling back to `hooks` in `.bellona/project.json`.
    pub fn load(repo_root: impl AsRef<Path>) -> Self {
        let root = repo_root.as_ref();
        let hooks_file = Self::hooks_path(root);
        if let Ok(raw) = std::fs::read_to_string(&hooks_file)
            && let Ok(cfg) = serde_json::from_str::<Self>(&raw)
        {
            return cfg;
        }
        let proj_file = root.join(".bellona").join("project.json");
        if let Ok(raw) = std::fs::read_to_string(&proj_file)
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
            && let Some(arr) = val.get("hooks")
            && let Ok(hooks) = serde_json::from_value::<Vec<HookDefinition>>(arr.clone())
        {
            return Self { hooks };
        }
        Self::default()
    }

    pub fn save(&self, repo_root: impl AsRef<Path>) -> Result<()> {
        let path = Self::hooks_path(repo_root);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookContextPayload {
    pub phase: HookPhase,
    pub task_id: String,
    pub domain: String,
    pub worktree_path: PathBuf,
    pub files: Vec<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookRunReport {
    pub blocked: bool,
    pub blocking_reason: Option<String>,
    pub logs: Vec<HookLogRecord>,
}

/// Runs all hooks configured for `phase`, piping `payload` as structured JSON on `stdin`,
/// recording output in SQLite (`hook_logs`), and honoring blocking exit codes (#14).
pub fn run_phase_hooks(
    repo_root: &Path,
    store: Option<&StateStore>,
    payload: &HookContextPayload,
) -> Result<HookRunReport> {
    let cfg = HooksConfig::load(repo_root);
    let matching: Vec<&HookDefinition> = cfg
        .hooks
        .iter()
        .filter(|h| h.phase == payload.phase)
        .filter(|h| match &h.glob_filter {
            Some(pat) if !pat.trim().is_empty() && !payload.files.is_empty() => {
                if let Ok(g) = globset::Glob::new(pat) {
                    let matcher = g.compile_matcher();
                    payload.files.iter().any(|f| matcher.is_match(f))
                } else {
                    true
                }
            }
            _ => true,
        })
        .collect();

    if matching.is_empty() {
        return Ok(HookRunReport {
            blocked: false,
            blocking_reason: None,
            logs: Vec::new(),
        });
    }

    let stdin_json = serde_json::to_string(payload)?;
    let mut logs = Vec::with_capacity(matching.len());
    let mut blocked = false;
    let mut blocking_reason = None;

    let cwd = if payload.worktree_path.is_dir() {
        &payload.worktree_path
    } else {
        repo_root
    };

    for hook in matching {
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(&hook.command)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        if let Some(mut sin) = child.stdin.take() {
            let _ = sin.write_all(stdin_json.as_bytes());
        }

        let out = child.wait_with_output()?;
        let code = out.status.code().unwrap_or(-1);
        let mut combined = String::from_utf8_lossy(&out.stdout).into_owned();
        let err_str = String::from_utf8_lossy(&out.stderr);
        if !err_str.trim().is_empty() {
            if !combined.is_empty() && !combined.ends_with('\n') {
                combined.push('\n');
            }
            combined.push_str(&err_str);
        }

        let is_block = code != 0 && hook.blocking;
        let rec = HookLogRecord {
            task_id: payload.task_id.clone(),
            domain: payload.domain.clone(),
            phase: payload.phase.as_str().to_string(),
            command: hook.command.clone(),
            exit_code: code,
            output: combined.trim().to_string(),
            blocked: is_block,
        };
        if let Some(st) = store {
            let _ = st.record_hook_log(&rec);
        }
        if is_block && !blocked {
            blocked = true;
            blocking_reason = Some(if rec.output.is_empty() {
                format!("{} hook `{}` exited with {code}", rec.phase, rec.command)
            } else {
                format!(
                    "{} hook `{}` blocked action (exit {code}): {}",
                    rec.phase, rec.command, rec.output
                )
            });
        }
        logs.push(rec);
        if blocked {
            break;
        }
    }

    Ok(HookRunReport {
        blocked,
        blocking_reason,
        logs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executes_hooks_with_json_stdin_and_honors_blocking_exit_codes() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = HooksConfig {
            hooks: vec![
                HookDefinition {
                    phase: HookPhase::PreEdit,
                    command: "cat | grep -q '\"domain\":\"core\"' && echo 'pre-edit ok'".into(),
                    blocking: true,
                    glob_filter: None,
                },
                HookDefinition {
                    phase: HookPhase::PreMerge,
                    command: "echo 'lint check failed' >&2; exit 2".into(),
                    blocking: true,
                    glob_filter: None,
                },
            ],
        };
        cfg.save(tmp.path()).unwrap();

        let store = StateStore::open_in_memory().unwrap();
        let ok_res = run_phase_hooks(
            tmp.path(),
            Some(&store),
            &HookContextPayload {
                phase: HookPhase::PreEdit,
                task_id: "t-1".into(),
                domain: "core".into(),
                worktree_path: tmp.path().to_path_buf(),
                files: vec!["src/lib.rs".into()],
                detail: None,
            },
        )
        .unwrap();
        assert!(!ok_res.blocked);
        assert_eq!(ok_res.logs[0].output, "pre-edit ok");

        let block_res = run_phase_hooks(
            tmp.path(),
            Some(&store),
            &HookContextPayload {
                phase: HookPhase::PreMerge,
                task_id: "t-1".into(),
                domain: "core".into(),
                worktree_path: tmp.path().to_path_buf(),
                files: vec!["src/lib.rs".into()],
                detail: None,
            },
        )
        .unwrap();
        assert!(block_res.blocked);
        assert!(
            block_res
                .blocking_reason
                .unwrap()
                .contains("lint check failed")
        );
        assert_eq!(store.list_hook_logs(Some("t-1")).unwrap().len(), 2);
    }
}
