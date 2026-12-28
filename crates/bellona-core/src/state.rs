use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Mutex;

use crate::ledger::{BudgetPolicy, NamedSpend, ProjectSpendSummary, UnitSpendSummary};

mod approvals;
mod schema;
mod spend;
mod timeline;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointRecord {
    pub checkpoint_id: String,
    pub task_id: String,
    pub branch_name: String,
    pub tree_oid: String,
    pub commit_oid: String,
    pub conversation_ref: Option<String>,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyContractRecord {
    pub contract_id: String,
    pub source_coordinator: String,
    pub target_coordinator: String,
    pub requested_interface: String,
    pub interface_diff: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxDenialRecord {
    pub denial_id: String,
    pub worker_id: String,
    pub domain: String,
    pub blocked_path: String,
    pub reason: String,
    pub kind: String,
    pub resolved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerRecord {
    pub task_id: String,
    pub epic_id: String,
    pub coordinator_id: String,
    pub code: String,
    pub title: String,
    pub backend: String,
    pub model: String,
    pub worktree_path: String,
    pub status: String,
    pub is_conflict: bool,
    pub additions: usize,
    pub deletions: usize,
}

/// One epic (a quest, in the Command Center). `created_at` is in Unix seconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpicRecord {
    pub epic_id: String,
    pub title: String,
    pub branch_name: String,
    pub status: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionRecord {
    pub compaction_id: String,
    pub unit_id: String,
    pub domain: String,
    pub tokens_before: u64,
    pub tokens_after: u64,
    pub tokens_saved: u64,
    pub summary_markdown: String,
    pub preserved_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionGateRecord {
    pub gate_id: String,
    pub task_id: String,
    pub domain: String,
    pub question: String,
    pub options: Vec<String>,
    pub answer: Option<String>,
    pub answered_by: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolApprovalRecord {
    pub approval_id: String,
    pub task_id: String,
    pub domain: String,
    pub tool_kind: String,
    pub target: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookLogRecord {
    pub task_id: String,
    pub domain: String,
    pub phase: String,
    pub command: String,
    pub exit_code: i32,
    pub output: String,
    pub blocked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerTimelineRecord {
    pub task_id: String,
    pub domain: String,
    pub backend: String,
    pub kind: String,
    pub message: String,
}

/// A worker's latest progress line and latest checks (passed, what it ran).
pub type WorkerReports = (Option<String>, Option<(bool, String)>);

pub struct StateStore {
    conn: Mutex<Connection>,
}

/// Ledger rows from local midnight on. `created_at` is UTC (`CURRENT_TIMESTAMP`), so the
/// local day's start is turned into UTC to compare.
const SINCE_MIDNIGHT: &str =
    " AND created_at >= datetime('now', 'localtime', 'start of day', 'utc')";

/// Switches the file to WAL. That takes an exclusive lock, and when another process is
/// opening the same new file SQLite says "busy" at once instead of waiting out the busy
/// timeout, so retry for as long as that timeout would have waited.
fn use_wal(conn: &Connection) -> Result<()> {
    use std::time::{Duration, Instant};
    let give_up = Instant::now() + Duration::from_secs(5);
    loop {
        match conn.pragma_update(None, "journal_mode", "WAL") {
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DatabaseBusy && Instant::now() < give_up =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            done => return Ok(done?),
        }
    }
}

impl StateStore {
    pub fn open(db_path: impl AsRef<Path>) -> Result<Self> {
        if let Some(parent) = db_path.as_ref().parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)?;
        Self::init_conn(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_conn(conn)
    }

    pub fn upsert_epic(
        &self,
        epic_id: &str,
        title: &str,
        branch_name: &str,
        status: &str,
    ) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO epics (epic_id, title, branch_name, status)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(epic_id) DO UPDATE SET
               title = excluded.title,
               branch_name = excluded.branch_name,
               status = excluded.status",
            params![epic_id, title, branch_name, status],
        )?;
        Ok(())
    }

    pub fn upsert_coordinator(
        &self,
        coordinator_id: &str,
        epic_id: &str,
        name: &str,
        glob_scope: &str,
    ) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO coordinators (coordinator_id, epic_id, name, glob_scope)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(coordinator_id) DO UPDATE SET
               name = excluded.name,
               glob_scope = excluded.glob_scope",
            params![coordinator_id, epic_id, name, glob_scope],
        )?;
        Ok(())
    }

    /// Keeps the name `task_id`'s worker was given, so it keeps it for good.
    pub fn set_worker_code(&self, task_id: &str, code: &str) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "UPDATE workers SET code = ?2 WHERE task_id = ?1",
            params![task_id, code],
        )?;
        Ok(())
    }

    /// Keeps the whole task `task_id` was given.
    pub fn set_worker_prompt(&self, task_id: &str, prompt: &str) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "UPDATE workers SET prompt = ?2 WHERE task_id = ?1",
            params![task_id, prompt],
        )?;
        Ok(())
    }

    /// The whole task `task_id` was given; `None` for workers from before it was kept.
    pub fn worker_prompt(&self, task_id: &str) -> Result<Option<String>> {
        let prompt: Option<String> = self
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT prompt FROM workers WHERE task_id = ?1",
                params![task_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(prompt.filter(|p| !p.is_empty()))
    }

    pub fn upsert_worker(&self, w: &WorkerRecord) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO workers (
                task_id, epic_id, coordinator_id, code, title, backend, model,
                worktree_path, status, is_conflict, additions, deletions
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(task_id) DO UPDATE SET
               status = excluded.status,
               is_conflict = excluded.is_conflict,
               additions = excluded.additions,
               deletions = excluded.deletions,
               updated_at = CURRENT_TIMESTAMP",
            params![
                w.task_id,
                w.epic_id,
                w.coordinator_id,
                w.code,
                w.title,
                w.backend,
                w.model,
                w.worktree_path,
                w.status,
                w.is_conflict as i64,
                w.additions as i64,
                w.deletions as i64,
            ],
        )?;
        Ok(())
    }

    pub fn update_worker_status(
        &self,
        task_id: &str,
        status: &str,
        is_conflict: bool,
    ) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "UPDATE workers SET status = ?2, is_conflict = ?3, updated_at = CURRENT_TIMESTAMP WHERE task_id = ?1",
            params![task_id, status, is_conflict as i64],
        )?;
        Ok(())
    }

    /// Forgets worker `task_id` (its Mate removed it). Its timeline stays.
    pub fn delete_worker(&self, task_id: &str) -> Result<()> {
        self.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM workers WHERE task_id = ?1", params![task_id])?;
        Ok(())
    }

    pub fn record_event(
        &self,
        epic_id: &str,
        correlation_id: &str,
        kind: &str,
        payload_json: &str,
    ) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO events (epic_id, correlation_id, kind, payload_json)
             VALUES (?1, ?2, ?3, ?4)",
            params![epic_id, correlation_id, kind, payload_json],
        )?;
        Ok(())
    }

    /// Records `kind` on `epic` itself and returns its row id (for a stable event id).
    pub fn record_epic_event(&self, epic: &str, kind: &str, payload_json: &str) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO events (epic_id, correlation_id, kind, payload_json)
             VALUES (?1, ?1, ?2, ?3)",
            params![epic, kind, payload_json],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// What was recorded about `epic` (on it, or with it as the correlation), oldest
    /// first: row id, kind, payload JSON, and when (Unix seconds).
    pub fn epic_events(&self, epic: &str) -> Result<Vec<(i64, String, String, i64)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, kind, payload_json, CAST(strftime('%s', created_at) AS INTEGER)
             FROM events WHERE correlation_id = ?1 OR epic_id = ?1 ORDER BY id",
        )?;
        let rows = stmt
            .query_map(params![epic], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn count_workers(&self, epic_id: &str) -> Result<usize> {
        let c: i64 = self.conn.lock().unwrap().query_row(
            "SELECT COUNT(*) FROM workers WHERE epic_id = ?1",
            params![epic_id],
            |r| r.get(0),
        )?;
        Ok(c.max(0) as usize)
    }

    pub fn list_active_worker_coordinators(&self, epic_id: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT DISTINCT coordinator_id FROM workers
             WHERE epic_id = ?1 AND status IN ('queued', 'running', 'waiting_approval', 'waiting_decision', 'paused_budget', 'conflict_detected', 'conflict')",
        )?;
        let rows = stmt
            .query_map(params![epic_id], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every epic, newest first.
    pub fn list_epics(&self) -> Result<Vec<EpicRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT epic_id, title, branch_name, status, CAST(strftime('%s', created_at) AS INTEGER)
             FROM epics ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(EpicRecord {
                    epic_id: r.get(0)?,
                    title: r.get(1)?,
                    branch_name: r.get(2)?,
                    status: r.get(3)?,
                    created_at: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn list_workers(&self) -> Result<Vec<WorkerRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT task_id, epic_id, coordinator_id, code, title, backend, model,
                    worktree_path, status, is_conflict, additions, deletions
             FROM workers ORDER BY updated_at DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(WorkerRecord {
                    task_id: r.get(0)?,
                    epic_id: r.get(1)?,
                    coordinator_id: r.get(2)?,
                    code: r.get(3)?,
                    title: r.get(4)?,
                    backend: r.get(5)?,
                    model: r.get(6)?,
                    worktree_path: r.get(7)?,
                    status: r.get(8)?,
                    is_conflict: r.get::<_, i64>(9)? != 0,
                    additions: r.get::<_, i64>(10)?.max(0) as usize,
                    deletions: r.get::<_, i64>(11)?.max(0) as usize,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every worker's task id, oldest first (the order they were saved in).
    pub fn worker_order(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT task_id FROM workers ORDER BY rowid")?;
        let ids = stmt
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<Vec<String>, _>>()?;
        Ok(ids)
    }

    /// Flushes and truncates the SQLite WAL journal on clean application shutdown.
    pub fn checkpoint_wal(&self) -> Result<()> {
        self.conn
            .lock()
            .unwrap()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
