use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

use crate::worktree::WorktreeManager;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduleSpec {
    Cron { expression: String },
    OneShot { run_at_epoch_secs: u64 },
}

impl ScheduleSpec {
    pub fn display_label(&self) -> String {
        match self {
            Self::Cron { expression } => format!("Cron: {expression}"),
            Self::OneShot { run_at_epoch_secs } => format!("One-shot @ {run_at_epoch_secs}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationSchedule {
    pub id: Uuid,
    pub name: String,
    pub domain: String,
    pub provider: String,
    pub prompt_or_command: String,
    pub is_shell_command: bool,
    pub schedule: ScheduleSpec,
    pub enabled: bool,
    pub last_run_epoch: Option<u64>,
    pub last_status: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationRunRecord {
    pub run_id: Uuid,
    pub automation_id: Uuid,
    pub automation_name: String,
    pub started_epoch: u64,
    pub finished_epoch: u64,
    pub status: String,
    pub worktree_path: String,
    pub log_output: String,
    pub unread_alert: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectAutomationsFile {
    #[serde(default)]
    pub schedules: Vec<AutomationSchedule>,
    #[serde(default)]
    pub runs: Vec<AutomationRunRecord>,
}

impl ProjectAutomationsFile {
    pub fn path(repo_root: impl AsRef<Path>) -> PathBuf {
        repo_root.as_ref().join(".bellona").join("automations.json")
    }

    pub fn load(repo_root: impl AsRef<Path>) -> Self {
        let p = Self::path(repo_root);
        std::fs::read_to_string(&p)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, repo_root: impl AsRef<Path>) -> Result<()> {
        let p = Self::path(repo_root);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(p, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn unread_failure_alerts(&self) -> usize {
        self.runs
            .iter()
            .filter(|r| r.unread_alert && r.status == "failed")
            .count()
    }

    pub fn clear_unread_alerts(&mut self) {
        for r in &mut self.runs {
            r.unread_alert = false;
        }
    }
}

/// Evaluates whether a standard 5-field cron expression (`min hour dom month dow`)
/// matches `(minute 0..59, hour 0..23, day 1..31, month 1..12, weekday 0..6 where 0=Sun)`.
pub fn cron_matches(
    expression: &str,
    minute: u32,
    hour: u32,
    day: u32,
    month: u32,
    weekday: u32,
) -> bool {
    let fields: Vec<&str> = expression.split_whitespace().collect();
    if fields.len() != 5 {
        return false;
    }
    cron_field_matches(fields[0], minute, 0, 59)
        && cron_field_matches(fields[1], hour, 0, 23)
        && cron_field_matches(fields[2], day, 1, 31)
        && cron_field_matches(fields[3], month, 1, 12)
        && cron_field_matches(fields[4], weekday % 7, 0, 7)
}

fn cron_field_matches(field: &str, value: u32, min: u32, max: u32) -> bool {
    for part in field.split(',') {
        let (range_part, step) = match part.split_once('/') {
            Some((r, s)) => {
                let Ok(st) = s.parse::<u32>() else {
                    return false;
                };
                if st == 0 {
                    return false;
                }
                (r, st)
            }
            None => (part, 1),
        };
        let (lo, hi) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let (Ok(start), Ok(end)) = (a.parse::<u32>(), b.parse::<u32>()) else {
                return false;
            };
            (start, end)
        } else {
            let Ok(exact) = range_part.parse::<u32>() else {
                return false;
            };
            let normalized = if max == 7 && exact == 7 { 0 } else { exact };
            if step == 1 {
                if normalized == value {
                    return true;
                }
                continue;
            }
            (normalized, max)
        };
        if value >= lo && value <= hi && (value - lo).is_multiple_of(step) {
            return true;
        }
    }
    false
}

/// Checks if `schedule` is due at `now_epoch_secs` (UTC calendar breakdown).
pub fn is_schedule_due(schedule: &AutomationSchedule, now_epoch_secs: u64) -> bool {
    if !schedule.enabled {
        return false;
    }
    let current_minute_bucket = now_epoch_secs / 60;
    if let Some(last) = schedule.last_run_epoch
        && last / 60 == current_minute_bucket
    {
        return false;
    }
    match &schedule.schedule {
        ScheduleSpec::OneShot { run_at_epoch_secs } => {
            schedule.last_run_epoch.is_none() && now_epoch_secs >= *run_at_epoch_secs
        }
        ScheduleSpec::Cron { expression } => {
            let (min, hr, day, mon, dow) = utc_components(now_epoch_secs);
            cron_matches(expression, min, hr, day, mon, dow)
        }
    }
}

fn utc_components(epoch_secs: u64) -> (u32, u32, u32, u32, u32) {
    let days = (epoch_secs / 86_400) as i64;
    let rem = (epoch_secs % 86_400) as u32;
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    // 1970-01-01 was Thursday (4)
    let weekday = ((days + 4).rem_euclid(7)) as u32;

    // Howard Hinnant civil-from-days algorithm
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (minute, hour, day, month, weekday)
}

pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Executes a scheduled automation inside an isolated Git worktree without blocking
/// interactive Workers, recording run history, logs, and failure alert badges (#9).
pub fn execute_automation_sync(repo_root: &Path, schedule_id: Uuid) -> Result<AutomationRunRecord> {
    let store = ProjectAutomationsFile::load(repo_root);
    let sched_idx = store
        .schedules
        .iter()
        .position(|s| s.id == schedule_id)
        .context("Automation schedule not found")?;
    let sched = store.schedules[sched_idx].clone();

    let run_id = Uuid::new_v4();
    let started_epoch = now_epoch_secs();
    let wt_mgr = WorktreeManager::new(repo_root);
    let safe_dom = format!(
        "auto-{}",
        sched
            .domain
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            })
            .collect::<String>()
    );
    let worktree_path = wt_mgr
        .create_worktree(&safe_dom, run_id, "HEAD")
        .unwrap_or_else(|_| repo_root.to_path_buf());

    let home = std::env::var("HOME").unwrap_or_default();
    let path_env = format!(
        "{home}/bin:{home}/.local/bin:/opt/homebrew/bin:/usr/local/bin:{}",
        std::env::var("PATH").unwrap_or_default()
    );

    let out = if sched.is_shell_command {
        Command::new("sh")
            .arg("-c")
            .arg(&sched.prompt_or_command)
            .current_dir(&worktree_path)
            .env("PATH", &path_env)
            .output()
    } else {
        let p = sched.provider.to_ascii_lowercase();
        if p.contains("codex") || p.contains("openai") {
            Command::new("codex")
                .args(["exec", &sched.prompt_or_command])
                .current_dir(&worktree_path)
                .env("PATH", &path_env)
                .output()
        } else if p.contains("agy") || p.contains("antigravity") {
            Command::new("agy")
                .args(["-p", &sched.prompt_or_command, "--output-format", "text"])
                .current_dir(&worktree_path)
                .env("PATH", &path_env)
                .output()
        } else if p.contains("coderabbit") {
            Command::new("coderabbit")
                .args(["review", "--plain"])
                .current_dir(&worktree_path)
                .env("PATH", &path_env)
                .output()
        } else {
            Command::new("claude")
                .args(["-p", &sched.prompt_or_command, "--output-format", "text"])
                .current_dir(&worktree_path)
                .env("PATH", &path_env)
                .output()
        }
    };

    let finished_epoch = now_epoch_secs();
    let (passed, log_output) = match out {
        Ok(o) => {
            let mut txt = String::from_utf8_lossy(&o.stdout).into_owned();
            let err = String::from_utf8_lossy(&o.stderr);
            if !err.trim().is_empty() {
                if !txt.is_empty() && !txt.ends_with('\n') {
                    txt.push('\n');
                }
                txt.push_str(&err);
            }
            (o.status.success(), txt.trim().to_string())
        }
        Err(e) => (false, format!("Failed to spawn automation process: {e}")),
    };

    // Clean up temporary automation worktree if no changes were left dirty
    if worktree_path != repo_root
        && wt_mgr
            .changed_files(&worktree_path)
            .map(|f| f.is_empty())
            .unwrap_or(false)
    {
        let _ = wt_mgr.remove_worktree(&safe_dom, run_id);
    }

    let status_str = if passed { "succeeded" } else { "failed" }.to_string();
    let record = AutomationRunRecord {
        run_id,
        automation_id: sched.id,
        automation_name: sched.name.clone(),
        started_epoch,
        finished_epoch,
        status: status_str.clone(),
        worktree_path: worktree_path.display().to_string(),
        log_output,
        unread_alert: !passed,
    };

    let mut refreshed = ProjectAutomationsFile::load(repo_root);
    if let Some(s) = refreshed.schedules.iter_mut().find(|s| s.id == schedule_id) {
        s.last_run_epoch = Some(finished_epoch);
        s.last_status = Some(status_str);
        if matches!(s.schedule, ScheduleSpec::OneShot { .. }) {
            s.enabled = false;
        }
    }
    refreshed.runs.insert(0, record.clone());
    refreshed.runs.truncate(50);
    refreshed.save(repo_root)?;

    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_cron_expressions_and_executes_isolated_worktree_run() {
        assert!(cron_matches("*/15 2 * * 1-5", 30, 2, 19, 12, 5));
        assert!(!cron_matches("*/15 2 * * 1-5", 14, 2, 19, 12, 5));
        assert!(!cron_matches("0 9 * * 1-5", 0, 9, 20, 12, 0)); // Sunday

        let tmp = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let st = Command::new("git")
                .current_dir(tmp.path())
                .args(args)
                .output()
                .unwrap();
            assert!(st.status.success());
        };
        git(&["init"]);
        git(&["config", "user.email", "t@bellona.dev"]);
        git(&["config", "user.name", "Test"]);
        std::fs::write(tmp.path().join("README.md"), "# Test\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "init"]);

        let ok_id = Uuid::new_v4();
        let fail_id = Uuid::new_v4();
        let file = ProjectAutomationsFile {
            schedules: vec![
                AutomationSchedule {
                    id: ok_id,
                    name: "Nightly Smoke".into(),
                    domain: "core".into(),
                    provider: "shell".into(),
                    prompt_or_command: "echo 'smoke suite ok'".into(),
                    is_shell_command: true,
                    schedule: ScheduleSpec::Cron {
                        expression: "0 2 * * *".into(),
                    },
                    enabled: true,
                    last_run_epoch: None,
                    last_status: None,
                },
                AutomationSchedule {
                    id: fail_id,
                    name: "Failing Audit".into(),
                    domain: "security".into(),
                    provider: "shell".into(),
                    prompt_or_command: "echo 'audit failure' >&2; exit 1".into(),
                    is_shell_command: true,
                    schedule: ScheduleSpec::OneShot {
                        run_at_epoch_secs: 100,
                    },
                    enabled: true,
                    last_run_epoch: None,
                    last_status: None,
                },
            ],
            runs: Vec::new(),
        };
        file.save(tmp.path()).unwrap();

        let r1 = execute_automation_sync(tmp.path(), ok_id).unwrap();
        assert_eq!(r1.status, "succeeded");
        assert!(r1.log_output.contains("smoke suite ok"));

        let r2 = execute_automation_sync(tmp.path(), fail_id).unwrap();
        assert_eq!(r2.status, "failed");
        assert!(r2.unread_alert);

        let loaded = ProjectAutomationsFile::load(tmp.path());
        assert_eq!(loaded.unread_failure_alerts(), 1);
        // One-shot schedule auto-disables after firing
        assert!(
            !loaded
                .schedules
                .iter()
                .find(|s| s.id == fail_id)
                .unwrap()
                .enabled
        );
    }
}
