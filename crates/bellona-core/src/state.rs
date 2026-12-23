use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Mutex;

use crate::ledger::{BudgetPolicy, NamedSpend, ProjectSpendSummary, UnitSpendSummary};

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

    fn init_conn(conn: Connection) -> Result<Self> {
        // Workers' permission servers write to the same database from their own processes.
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        use_wal(&conn)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS epics (
                epic_id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                branch_name TEXT NOT NULL,
                status TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS coordinators (
                coordinator_id TEXT PRIMARY KEY,
                epic_id TEXT NOT NULL,
                name TEXT NOT NULL,
                glob_scope TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS workers (
                task_id TEXT PRIMARY KEY,
                epic_id TEXT NOT NULL,
                coordinator_id TEXT NOT NULL,
                code TEXT NOT NULL,
                title TEXT NOT NULL,
                backend TEXT NOT NULL,
                model TEXT NOT NULL,
                worktree_path TEXT NOT NULL,
                status TEXT NOT NULL,
                is_conflict INTEGER NOT NULL DEFAULT 0,
                additions INTEGER NOT NULL DEFAULT 0,
                deletions INTEGER NOT NULL DEFAULT 0,
                updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS path_leases (
                lease_id TEXT PRIMARY KEY,
                epic_id TEXT NOT NULL,
                path_pattern TEXT NOT NULL,
                holder_task_id TEXT NOT NULL,
                status TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS cloud_receipts (
                task_id TEXT PRIMARY KEY,
                client_operation_id TEXT NOT NULL,
                provider TEXT NOT NULL,
                status TEXT NOT NULL,
                url TEXT,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS token_ledger (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                epic_id TEXT NOT NULL,
                task_id TEXT NOT NULL,
                model TEXT NOT NULL,
                input_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                tokens_saved INTEGER NOT NULL DEFAULT 0,
                cost_usd REAL NOT NULL DEFAULT 0.0,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                epic_id TEXT NOT NULL,
                correlation_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS checkpoints (
                checkpoint_id TEXT PRIMARY KEY,
                task_id TEXT NOT NULL,
                branch_name TEXT NOT NULL,
                tree_oid TEXT NOT NULL,
                commit_oid TEXT NOT NULL,
                conversation_ref TEXT,
                label TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS dependency_contracts (
                contract_id TEXT PRIMARY KEY,
                source_coordinator TEXT NOT NULL,
                target_coordinator TEXT NOT NULL,
                requested_interface TEXT NOT NULL,
                interface_diff TEXT,
                status TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS sandbox_denials (
                denial_id TEXT PRIMARY KEY,
                worker_id TEXT NOT NULL,
                domain TEXT NOT NULL,
                blocked_path TEXT NOT NULL,
                reason TEXT NOT NULL,
                kind TEXT NOT NULL,
                resolved INTEGER NOT NULL DEFAULT 0,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS budget_policies (
                scope_id TEXT PRIMARY KEY,
                limit_usd REAL,
                warn_ratio REAL NOT NULL DEFAULT 0.8,
                auto_pause INTEGER NOT NULL DEFAULT 1,
                updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS compactions (
                compaction_id TEXT PRIMARY KEY,
                unit_id TEXT NOT NULL,
                domain TEXT NOT NULL,
                tokens_before INTEGER NOT NULL,
                tokens_after INTEGER NOT NULL,
                tokens_saved INTEGER NOT NULL,
                summary_markdown TEXT NOT NULL,
                preserved_files_json TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS decision_gates (
                gate_id TEXT PRIMARY KEY,
                task_id TEXT NOT NULL,
                domain TEXT NOT NULL,
                question TEXT NOT NULL,
                options_json TEXT NOT NULL DEFAULT '[]',
                answer TEXT,
                answered_by TEXT,
                status TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS tool_approvals (
                approval_id TEXT PRIMARY KEY,
                task_id TEXT NOT NULL,
                domain TEXT NOT NULL,
                tool_kind TEXT NOT NULL,
                target TEXT NOT NULL,
                status TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS session_approvals (
                task_id TEXT NOT NULL,
                tool_kind TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (task_id, tool_kind)
            );
            CREATE TABLE IF NOT EXISTS hook_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id TEXT NOT NULL,
                domain TEXT NOT NULL,
                phase TEXT NOT NULL,
                command TEXT NOT NULL,
                exit_code INTEGER NOT NULL,
                output TEXT NOT NULL,
                blocked INTEGER NOT NULL DEFAULT 0,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS worker_owners (
                task_id TEXT PRIMARY KEY,
                pid INTEGER NOT NULL,
                program TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS worker_timeline (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id TEXT NOT NULL,
                domain TEXT NOT NULL,
                backend TEXT NOT NULL,
                kind TEXT NOT NULL,
                message TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS worker_messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id TEXT NOT NULL,
                text TEXT NOT NULL,
                delivered INTEGER NOT NULL DEFAULT 0,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );",
        )?;

        // Idempotent column migrations for existing `token_ledger` databases.
        let _ = conn.execute(
            "ALTER TABLE token_ledger ADD COLUMN cached_tokens INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE token_ledger ADD COLUMN provider TEXT NOT NULL DEFAULT ''",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE token_ledger ADD COLUMN domain TEXT NOT NULL DEFAULT ''",
            [],
        );
        // The whole task a worker was given (its title is cut short).
        let _ = conn.execute(
            "ALTER TABLE workers ADD COLUMN prompt TEXT NOT NULL DEFAULT ''",
            [],
        );
        // Finished runs were once left "waiting_approval"; they're "completed" now.
        let _ = conn.execute(
            "UPDATE workers SET status = 'completed'
             WHERE status = 'waiting_approval'
               AND task_id NOT IN (SELECT task_id FROM worker_owners)
               AND (SELECT kind FROM worker_timeline t WHERE t.task_id = workers.task_id
                    ORDER BY t.id DESC LIMIT 1) = 'completed'",
            [],
        );
        // Any other one left waiting with no run behind it died while it waited.
        let _ = conn.execute(
            "UPDATE workers SET status = 'failed'
             WHERE status = 'waiting_approval'
               AND task_id NOT IN (SELECT task_id FROM worker_owners)",
            [],
        );

        Ok(Self {
            conn: Mutex::new(conn),
        })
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

    pub fn record_cloud_receipt(
        &self,
        task_id: &str,
        client_operation_id: &str,
        provider: &str,
        status: &str,
        url: Option<&str>,
    ) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO cloud_receipts (task_id, client_operation_id, provider, status, url)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(task_id) DO UPDATE SET
               status = excluded.status,
               url = COALESCE(excluded.url, cloud_receipts.url)",
            params![task_id, client_operation_id, provider, status, url],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_token_usage(
        &self,
        epic_id: &str,
        task_id: &str,
        model: &str,
        input_tokens: u64,
        output_tokens: u64,
        tokens_saved: u64,
        cost_usd: f64,
    ) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO token_ledger (epic_id, task_id, model, input_tokens, output_tokens, tokens_saved, cost_usd)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                epic_id,
                task_id,
                model,
                input_tokens as i64,
                output_tokens as i64,
                tokens_saved as i64,
                cost_usd,
            ],
        )?;
        Ok(())
    }

    pub fn query_epic_spend(&self, epic_id: &str) -> Result<(f64, u64)> {
        let row = self.conn.lock().unwrap().query_row(
            "SELECT COALESCE(SUM(cost_usd), 0.0), COALESCE(SUM(tokens_saved), 0)
             FROM token_ledger WHERE epic_id = ?1",
            params![epic_id],
            |r| Ok((r.get::<_, f64>(0)?, r.get::<_, i64>(1)? as u64)),
        )?;
        Ok(row)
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

    #[allow(clippy::too_many_arguments)]
    pub fn record_turn_ledger(
        &self,
        epic_id: &str,
        task_id: &str,
        domain: &str,
        provider: &str,
        model: &str,
        input_tokens: u64,
        output_tokens: u64,
        cached_tokens: u64,
        tokens_saved: u64,
        cost_usd: f64,
    ) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO token_ledger (
                epic_id, task_id, domain, provider, model,
                input_tokens, output_tokens, cached_tokens, tokens_saved, cost_usd
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                epic_id,
                task_id,
                domain,
                provider,
                model,
                input_tokens as i64,
                output_tokens as i64,
                cached_tokens as i64,
                tokens_saved as i64,
                cost_usd,
            ],
        )?;
        Ok(())
    }

    pub fn query_unit_spend(&self, unit_id: &str) -> Result<UnitSpendSummary> {
        self.unit_spend(unit_id, "")
    }

    /// What `unit_id` has spent since local midnight (daily caps).
    pub fn query_unit_spend_today(&self, unit_id: &str) -> Result<UnitSpendSummary> {
        self.unit_spend(unit_id, SINCE_MIDNIGHT)
    }

    fn unit_spend(&self, unit_id: &str, since: &str) -> Result<UnitSpendSummary> {
        let row = self.conn.lock().unwrap().query_row(
            &format!(
                "SELECT COALESCE(SUM(input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(cached_tokens), 0),
                    COALESCE(SUM(tokens_saved), 0),
                    COALESCE(SUM(cost_usd), 0.0)
             FROM token_ledger WHERE (task_id = ?1 OR domain = ?1){since}"
            ),
            params![unit_id],
            |r| {
                Ok(UnitSpendSummary {
                    unit_id: unit_id.to_string(),
                    input_tokens: r.get::<_, i64>(0)?.max(0) as u64,
                    output_tokens: r.get::<_, i64>(1)?.max(0) as u64,
                    cached_tokens: r.get::<_, i64>(2)?.max(0) as u64,
                    tokens_saved: r.get::<_, i64>(3)?.max(0) as u64,
                    cost_usd: r.get(4)?,
                })
            },
        )?;
        Ok(row)
    }

    pub fn query_project_spend(&self) -> Result<ProjectSpendSummary> {
        self.project_spend("")
    }

    /// What the project has spent since local midnight (its daily cap).
    pub fn query_project_spend_today(&self) -> Result<ProjectSpendSummary> {
        self.project_spend(SINCE_MIDNIGHT)
    }

    fn project_spend(&self, since: &str) -> Result<ProjectSpendSummary> {
        let conn = self.conn.lock().unwrap();
        let mut summary = conn.query_row(
            &format!(
                "SELECT COALESCE(SUM(input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(cached_tokens), 0),
                    COALESCE(SUM(tokens_saved), 0),
                    COALESCE(SUM(cost_usd), 0.0)
             FROM token_ledger WHERE 1 = 1{since}"
            ),
            [],
            |r| {
                Ok(ProjectSpendSummary {
                    input_tokens: r.get::<_, i64>(0)?.max(0) as u64,
                    output_tokens: r.get::<_, i64>(1)?.max(0) as u64,
                    cached_tokens: r.get::<_, i64>(2)?.max(0) as u64,
                    tokens_saved: r.get::<_, i64>(3)?.max(0) as u64,
                    cost_usd: r.get(4)?,
                    by_provider: Vec::new(),
                    by_domain: Vec::new(),
                })
            },
        )?;

        let mut prov_stmt = conn.prepare(&format!(
            "SELECT CASE WHEN provider = '' THEN model ELSE provider END AS p,
                    COALESCE(SUM(input_tokens + output_tokens), 0),
                    COALESCE(SUM(cost_usd), 0.0)
             FROM token_ledger WHERE 1 = 1{since} GROUP BY p ORDER BY SUM(cost_usd) DESC"
        ))?;
        summary.by_provider = prov_stmt
            .query_map([], |r| {
                Ok(NamedSpend {
                    name: r.get(0)?,
                    total_tokens: r.get::<_, i64>(1)?.max(0) as u64,
                    cost_usd: r.get(2)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut dom_stmt = conn.prepare(&format!(
            "SELECT CASE WHEN domain = '' THEN task_id ELSE domain END AS d,
                    COALESCE(SUM(input_tokens + output_tokens), 0),
                    COALESCE(SUM(cost_usd), 0.0)
             FROM token_ledger WHERE 1 = 1{since} GROUP BY d ORDER BY SUM(cost_usd) DESC"
        ))?;
        summary.by_domain = dom_stmt
            .query_map([], |r| {
                Ok(NamedSpend {
                    name: r.get(0)?,
                    total_tokens: r.get::<_, i64>(1)?.max(0) as u64,
                    cost_usd: r.get(2)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        Ok(summary)
    }

    pub fn set_budget_policy(&self, policy: &BudgetPolicy) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO budget_policies (scope_id, limit_usd, warn_ratio, auto_pause, updated_at)
             VALUES (?1, ?2, ?3, ?4, CURRENT_TIMESTAMP)
             ON CONFLICT(scope_id) DO UPDATE SET
               limit_usd = excluded.limit_usd,
               warn_ratio = excluded.warn_ratio,
               auto_pause = excluded.auto_pause,
               updated_at = CURRENT_TIMESTAMP",
            params![
                policy.scope_id,
                policy.limit_usd,
                policy.warn_ratio,
                policy.auto_pause as i64
            ],
        )?;
        Ok(())
    }

    pub fn get_budget_policy(&self, scope_id: &str) -> Result<BudgetPolicy> {
        let row = self
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT scope_id, limit_usd, warn_ratio, auto_pause
                 FROM budget_policies WHERE scope_id = ?1",
                params![scope_id],
                |r| {
                    Ok(BudgetPolicy {
                        scope_id: r.get(0)?,
                        limit_usd: r.get(1)?,
                        warn_ratio: r.get(2)?,
                        auto_pause: r.get::<_, i64>(3)? != 0,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or(BudgetPolicy {
            scope_id: scope_id.to_string(),
            ..BudgetPolicy::default()
        }))
    }

    pub fn pause_running_workers_for_budget(&self, epic_id: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT task_id FROM workers WHERE epic_id = ?1 AND status IN ('queued', 'running')",
        )?;
        let ids = stmt
            .query_map(params![epic_id], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        for id in &ids {
            conn.execute(
                "UPDATE workers SET status = 'paused_budget', updated_at = CURRENT_TIMESTAMP WHERE task_id = ?1",
                params![id],
            )?;
        }
        Ok(ids)
    }

    pub fn record_compaction(&self, c: &CompactionRecord) -> Result<()> {
        let files_json = serde_json::to_string(&c.preserved_files)?;
        self.conn.lock().unwrap().execute(
            "INSERT INTO compactions (
                compaction_id, unit_id, domain, tokens_before, tokens_after, tokens_saved,
                summary_markdown, preserved_files_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                c.compaction_id,
                c.unit_id,
                c.domain,
                c.tokens_before as i64,
                c.tokens_after as i64,
                c.tokens_saved as i64,
                c.summary_markdown,
                files_json
            ],
        )?;
        Ok(())
    }

    pub fn list_compactions(&self, unit_id: &str) -> Result<Vec<CompactionRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT compaction_id, unit_id, domain, tokens_before, tokens_after, tokens_saved,
                    summary_markdown, preserved_files_json
             FROM compactions WHERE unit_id = ?1 OR domain = ?1 ORDER BY rowid DESC",
        )?;
        let rows = stmt
            .query_map(params![unit_id], |r| {
                let raw_files: String = r.get(7)?;
                let preserved_files: Vec<String> =
                    serde_json::from_str(&raw_files).unwrap_or_default();
                Ok(CompactionRecord {
                    compaction_id: r.get(0)?,
                    unit_id: r.get(1)?,
                    domain: r.get(2)?,
                    tokens_before: r.get::<_, i64>(3)?.max(0) as u64,
                    tokens_after: r.get::<_, i64>(4)?.max(0) as u64,
                    tokens_saved: r.get::<_, i64>(5)?.max(0) as u64,
                    summary_markdown: r.get(6)?,
                    preserved_files,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn upsert_decision_gate(&self, g: &DecisionGateRecord) -> Result<()> {
        let opts_json = serde_json::to_string(&g.options)?;
        self.conn.lock().unwrap().execute(
            "INSERT INTO decision_gates (
                gate_id, task_id, domain, question, options_json, answer, answered_by, status
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(gate_id) DO UPDATE SET
               answer = excluded.answer,
               answered_by = excluded.answered_by,
               status = excluded.status",
            params![
                g.gate_id,
                g.task_id,
                g.domain,
                g.question,
                opts_json,
                g.answer,
                g.answered_by,
                g.status
            ],
        )?;
        Ok(())
    }

    pub fn answer_decision_gate(
        &self,
        gate_id: &str,
        answer: &str,
        answered_by: &str,
    ) -> Result<Option<DecisionGateRecord>> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE decision_gates SET answer = ?2, answered_by = ?3, status = 'answered' WHERE gate_id = ?1",
                params![gate_id, answer, answered_by],
            )?;
        }
        let gates = self.list_all_decision_gates()?;
        Ok(gates.into_iter().find(|g| g.gate_id == gate_id))
    }

    pub fn list_all_decision_gates(&self) -> Result<Vec<DecisionGateRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT gate_id, task_id, domain, question, options_json, answer, answered_by, status
             FROM decision_gates ORDER BY rowid DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let raw_opts: String = r.get(4)?;
                let options: Vec<String> = serde_json::from_str(&raw_opts).unwrap_or_default();
                Ok(DecisionGateRecord {
                    gate_id: r.get(0)?,
                    task_id: r.get(1)?,
                    domain: r.get(2)?,
                    question: r.get(3)?,
                    options,
                    answer: r.get(5)?,
                    answered_by: r.get(6)?,
                    status: r.get(7)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn list_open_decision_gates(&self) -> Result<Vec<DecisionGateRecord>> {
        Ok(self
            .list_all_decision_gates()?
            .into_iter()
            .filter(|g| g.status == "pending")
            .collect())
    }

    pub fn create_tool_approval(&self, a: &ToolApprovalRecord) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO tool_approvals (approval_id, task_id, domain, tool_kind, target, status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(approval_id) DO UPDATE SET status = excluded.status",
            params![
                a.approval_id,
                a.task_id,
                a.domain,
                a.tool_kind,
                a.target,
                a.status
            ],
        )?;
        Ok(())
    }

    pub fn resolve_tool_approval(
        &self,
        approval_id: &str,
        status: &str,
        remember_session: bool,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE tool_approvals SET status = ?2 WHERE approval_id = ?1",
            params![approval_id, status],
        )?;
        if remember_session
            && let Some((task_id, tool_kind)) = conn
                .query_row(
                    "SELECT task_id, tool_kind FROM tool_approvals WHERE approval_id = ?1",
                    params![approval_id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?
        {
            conn.execute(
                "INSERT OR IGNORE INTO session_approvals (task_id, tool_kind) VALUES (?1, ?2)",
                params![task_id, tool_kind],
            )?;
        }
        Ok(())
    }

    pub fn has_session_approval(&self, task_id: &str, tool_kind: &str) -> Result<bool> {
        let found: Option<i64> = self
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT 1 FROM session_approvals WHERE task_id = ?1 AND tool_kind = ?2",
                params![task_id, tool_kind],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    /// The status of one tool approval (`pending`, `allow_once`, `allow_session`,
    /// `denied`), or `None` when there's no such approval.
    pub fn tool_approval_status(&self, approval_id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT status FROM tool_approvals WHERE approval_id = ?1",
                params![approval_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Records the process running a worker, while it runs.
    pub fn set_worker_owner(&self, task_id: &str, pid: u32, program: &str) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO worker_owners (task_id, pid, program) VALUES (?1, ?2, ?3)
             ON CONFLICT(task_id) DO UPDATE SET pid = excluded.pid, program = excluded.program",
            params![task_id, pid as i64, program],
        )?;
        Ok(())
    }

    /// Forgets a worker's process, once its run is over.
    pub fn clear_worker_owner(&self, task_id: &str) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "DELETE FROM worker_owners WHERE task_id = ?1",
            params![task_id],
        )?;
        Ok(())
    }

    /// Every worker that's mid-run, with the process (pid, program name) running it.
    pub fn list_worker_owners(&self) -> Result<Vec<(String, u32, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT task_id, pid, program FROM worker_owners")?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?.max(0) as u32,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Withdraws a worker's unanswered tool asks, and with `questions` its open questions
    /// too, once nothing is left to hear the answer. Returns how many were withdrawn.
    pub fn cancel_worker_asks(&self, task_id: &str, questions: bool) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let mut n = conn.execute(
            "UPDATE tool_approvals SET status = 'cancelled' WHERE task_id = ?1 AND status = 'pending'",
            params![task_id],
        )?;
        if questions {
            n += conn.execute(
                "UPDATE decision_gates SET status = 'cancelled' WHERE task_id = ?1 AND status = 'pending'",
                params![task_id],
            )?;
        }
        Ok(n)
    }

    pub fn list_pending_tool_approvals(&self) -> Result<Vec<ToolApprovalRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT approval_id, task_id, domain, tool_kind, target, status
             FROM tool_approvals WHERE status = 'pending' ORDER BY rowid DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ToolApprovalRecord {
                    approval_id: r.get(0)?,
                    task_id: r.get(1)?,
                    domain: r.get(2)?,
                    tool_kind: r.get(3)?,
                    target: r.get(4)?,
                    status: r.get(5)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn record_hook_log(&self, h: &HookLogRecord) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO hook_logs (task_id, domain, phase, command, exit_code, output, blocked)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                h.task_id,
                h.domain,
                h.phase,
                h.command,
                h.exit_code as i64,
                h.output,
                h.blocked as i64
            ],
        )?;
        Ok(())
    }

    pub fn list_hook_logs(&self, domain_or_task: Option<&str>) -> Result<Vec<HookLogRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut out = Vec::new();
        if let Some(filter) = domain_or_task {
            let mut stmt = conn.prepare(
                "SELECT task_id, domain, phase, command, exit_code, output, blocked
                 FROM hook_logs WHERE task_id = ?1 OR domain = ?1 ORDER BY id DESC LIMIT 50",
            )?;
            let rows = stmt.query_map(params![filter], |r| {
                Ok(HookLogRecord {
                    task_id: r.get(0)?,
                    domain: r.get(1)?,
                    phase: r.get(2)?,
                    command: r.get(3)?,
                    exit_code: r.get::<_, i64>(4)? as i32,
                    output: r.get(5)?,
                    blocked: r.get::<_, i64>(6)? != 0,
                })
            })?;
            for r in rows {
                out.push(r?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT task_id, domain, phase, command, exit_code, output, blocked
                 FROM hook_logs ORDER BY id DESC LIMIT 50",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(HookLogRecord {
                    task_id: r.get(0)?,
                    domain: r.get(1)?,
                    phase: r.get(2)?,
                    command: r.get(3)?,
                    exit_code: r.get::<_, i64>(4)? as i32,
                    output: r.get(5)?,
                    blocked: r.get::<_, i64>(6)? != 0,
                })
            })?;
            for r in rows {
                out.push(r?);
            }
        }
        Ok(out)
    }

    pub fn append_worker_timeline(&self, e: &WorkerTimelineRecord) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO worker_timeline (task_id, domain, backend, kind, message)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![e.task_id, e.domain, e.backend, e.kind, e.message],
        )?;
        Ok(())
    }

    /// A worker's latest progress line, and its latest checks (whether they passed, and
    /// what it ran), from what it reported through Bellona's tools.
    pub fn latest_worker_reports(&self, task_id: &str) -> Result<WorkerReports> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT kind, message FROM worker_timeline
             WHERE task_id = ?1 AND kind IN ('progress', 'checks_passed', 'checks_failed')
             ORDER BY id DESC",
        )?;
        let rows = stmt.query_map(params![task_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let (mut progress, mut checks) = (None, None);
        for row in rows {
            let (kind, message) = row?;
            match kind.as_str() {
                "progress" if progress.is_none() => progress = Some(message),
                "checks_passed" if checks.is_none() => checks = Some((true, message)),
                "checks_failed" if checks.is_none() => checks = Some((false, message)),
                _ => {}
            }
            if progress.is_some() && checks.is_some() {
                break;
            }
        }
        Ok((progress, checks))
    }

    /// Keeps the user's message for the worker `task_id` until it can take it.
    pub fn queue_worker_message(&self, task_id: &str, text: &str) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO worker_messages (task_id, text) VALUES (?1, ?2)",
            params![task_id, text],
        )?;
        Ok(())
    }

    /// The user's messages for `task_id` it hasn't had yet, oldest first, marked as
    /// delivered.
    pub fn take_worker_messages(&self, task_id: &str) -> Result<Vec<String>> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let rows = {
            let mut stmt = tx.prepare(
                "SELECT id, text FROM worker_messages
                 WHERE task_id = ?1 AND delivered = 0 ORDER BY id",
            )?;
            stmt.query_map(params![task_id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
        };
        for (id, _) in &rows {
            tx.execute(
                "UPDATE worker_messages SET delivered = 1 WHERE id = ?1",
                params![id],
            )?;
        }
        tx.commit()?;
        Ok(rows.into_iter().map(|(_, text)| text).collect())
    }

    /// A worker's newest `limit` timeline entries, oldest first, each with when it was
    /// added (Unix seconds).
    pub fn worker_history(
        &self,
        task_id: &str,
        limit: usize,
    ) -> Result<Vec<(i64, WorkerTimelineRecord)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT CAST(strftime('%s', created_at) AS INTEGER), task_id, domain, backend, kind,
                    message
             FROM worker_timeline WHERE task_id = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let mut rows = stmt
            .query_map(params![task_id, limit as i64], |r| {
                Ok((
                    r.get::<_, Option<i64>>(0)?.unwrap_or_default(),
                    WorkerTimelineRecord {
                        task_id: r.get(1)?,
                        domain: r.get(2)?,
                        backend: r.get(3)?,
                        kind: r.get(4)?,
                        message: r.get(5)?,
                    },
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.reverse();
        Ok(rows)
    }

    pub fn list_worker_timeline(&self, task_or_domain: &str) -> Result<Vec<WorkerTimelineRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT task_id, domain, backend, kind, message
             FROM worker_timeline WHERE task_id = ?1 OR domain = ?1 ORDER BY id DESC LIMIT 60",
        )?;
        let rows = stmt
            .query_map(params![task_or_domain], |r| {
                Ok(WorkerTimelineRecord {
                    task_id: r.get(0)?,
                    domain: r.get(1)?,
                    backend: r.get(2)?,
                    kind: r.get(3)?,
                    message: r.get(4)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn record_path_lease(
        &self,
        lease_id: &str,
        epic_id: &str,
        path_pattern: &str,
        holder_task_id: &str,
        status: &str,
    ) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO path_leases (lease_id, epic_id, path_pattern, holder_task_id, status)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(lease_id) DO UPDATE SET status = excluded.status",
            params![lease_id, epic_id, path_pattern, holder_task_id, status],
        )?;
        Ok(())
    }

    pub fn list_active_leases(&self, epic_id: &str, holder_task_id: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT path_pattern FROM path_leases
             WHERE epic_id = ?1 AND holder_task_id = ?2 AND status = 'granted'",
        )?;
        let rows = stmt
            .query_map(params![epic_id, holder_task_id], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn save_checkpoint(&self, cp: &CheckpointRecord) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO checkpoints (
                checkpoint_id, task_id, branch_name, tree_oid, commit_oid, conversation_ref, label
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(checkpoint_id) DO UPDATE SET
               tree_oid = excluded.tree_oid,
               commit_oid = excluded.commit_oid,
               conversation_ref = excluded.conversation_ref,
               label = excluded.label",
            params![
                cp.checkpoint_id,
                cp.task_id,
                cp.branch_name,
                cp.tree_oid,
                cp.commit_oid,
                cp.conversation_ref,
                cp.label
            ],
        )?;
        Ok(())
    }

    pub fn list_checkpoints(&self, task_id: &str) -> Result<Vec<CheckpointRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT checkpoint_id, task_id, branch_name, tree_oid, commit_oid, conversation_ref, label
             FROM checkpoints WHERE task_id = ?1 ORDER BY rowid DESC",
        )?;
        let rows = stmt
            .query_map(params![task_id], |r| {
                Ok(CheckpointRecord {
                    checkpoint_id: r.get(0)?,
                    task_id: r.get(1)?,
                    branch_name: r.get(2)?,
                    tree_oid: r.get(3)?,
                    commit_oid: r.get(4)?,
                    conversation_ref: r.get(5)?,
                    label: r.get(6)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn upsert_dependency_contract(&self, c: &DependencyContractRecord) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO dependency_contracts (
                contract_id, source_coordinator, target_coordinator, requested_interface, interface_diff, status
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(contract_id) DO UPDATE SET
               interface_diff = COALESCE(excluded.interface_diff, dependency_contracts.interface_diff),
               status = excluded.status",
            params![
                c.contract_id,
                c.source_coordinator,
                c.target_coordinator,
                c.requested_interface,
                c.interface_diff,
                c.status
            ],
        )?;
        Ok(())
    }

    pub fn set_dependency_contract_status(
        &self,
        contract_id: &str,
        status: &str,
        interface_diff: Option<&str>,
    ) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "UPDATE dependency_contracts
             SET status = ?2,
                 interface_diff = COALESCE(?3, interface_diff)
             WHERE contract_id = ?1",
            params![contract_id, status, interface_diff],
        )?;
        Ok(())
    }

    pub fn list_dependency_contracts(&self) -> Result<Vec<DependencyContractRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT contract_id, source_coordinator, target_coordinator, requested_interface, interface_diff, status
             FROM dependency_contracts ORDER BY rowid DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(DependencyContractRecord {
                    contract_id: r.get(0)?,
                    source_coordinator: r.get(1)?,
                    target_coordinator: r.get(2)?,
                    requested_interface: r.get(3)?,
                    interface_diff: r.get(4)?,
                    status: r.get(5)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn record_sandbox_denial(&self, d: &SandboxDenialRecord) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO sandbox_denials (
                denial_id, worker_id, domain, blocked_path, reason, kind, resolved
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(denial_id) DO UPDATE SET
               resolved = excluded.resolved",
            params![
                d.denial_id,
                d.worker_id,
                d.domain,
                d.blocked_path,
                d.reason,
                d.kind,
                d.resolved as i64
            ],
        )?;
        Ok(())
    }

    pub fn resolve_sandbox_denial(&self, denial_id: &str) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "UPDATE sandbox_denials SET resolved = 1 WHERE denial_id = ?1",
            params![denial_id],
        )?;
        Ok(())
    }

    pub fn list_open_sandbox_denials(&self) -> Result<Vec<SandboxDenialRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT denial_id, worker_id, domain, blocked_path, reason, kind, resolved
             FROM sandbox_denials WHERE resolved = 0 ORDER BY rowid DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SandboxDenialRecord {
                    denial_id: r.get(0)?,
                    worker_id: r.get(1)?,
                    domain: r.get(2)?,
                    blocked_path: r.get(3)?,
                    reason: r.get(4)?,
                    kind: r.get(5)?,
                    resolved: r.get::<_, i64>(6)? != 0,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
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
mod tests {

    #[test]
    fn processes_opening_a_new_database_at_once_all_get_in() {
        // The app and its workers' permission servers open the same file; on a first run
        // they can race to create it. None may fail with "database is locked".
        for _ in 0..20 {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("bellona.db");
            let start = std::sync::Arc::new(std::sync::Barrier::new(8));
            let opens: Vec<_> = (0..8)
                .map(|_| {
                    let (db, start) = (db.clone(), start.clone());
                    std::thread::spawn(move || {
                        start.wait();
                        StateStore::open(&db).map(|_| ())
                    })
                })
                .collect();
            for open in opens {
                open.join().unwrap().unwrap();
            }
            // The column migrations ignore their errors, so check none lost the race.
            let store = StateStore::open(&db).unwrap();
            assert_eq!(store.worker_prompt("none").unwrap(), None);
            let cols: Vec<String> = {
                let conn = store.conn.lock().unwrap();
                let mut q = conn
                    .prepare("SELECT name FROM pragma_table_info('token_ledger')")
                    .unwrap();
                q.query_map([], |r| r.get(0))
                    .unwrap()
                    .map(Result::unwrap)
                    .collect()
            };
            for col in ["cached_tokens", "provider", "domain"] {
                assert!(cols.iter().any(|c| c == col), "token_ledger lacks {col}");
            }
        }
    }

    #[test]
    fn a_workers_messages_are_handed_over_once_in_order() {
        let store = StateStore::open_in_memory().unwrap();
        store.queue_worker_message("t1", "Use port 8080").unwrap();
        store.queue_worker_message("t2", "Not yours").unwrap();
        store
            .queue_worker_message("t1", "And keep the old route")
            .unwrap();
        assert_eq!(
            store.take_worker_messages("t1").unwrap(),
            ["Use port 8080", "And keep the old route"]
        );
        assert!(store.take_worker_messages("t1").unwrap().is_empty());
        assert_eq!(store.take_worker_messages("t2").unwrap(), ["Not yours"]);
    }

    use super::*;

    #[test]
    fn workers_left_waiting_by_older_builds_are_settled_on_open() {
        let dir = std::env::temp_dir().join(format!("bellona-settle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bellona.db");
        {
            let store = StateStore::open(&path).unwrap();
            for (task, last) in [
                ("done", "completed"),
                ("died", "started"),
                ("asking", "started"),
            ] {
                store
                    .upsert_worker(&WorkerRecord {
                        task_id: task.into(),
                        epic_id: "e".into(),
                        coordinator_id: "verify".into(),
                        code: task.into(),
                        title: task.into(),
                        backend: "Claude Code".into(),
                        model: "default".into(),
                        worktree_path: "/tmp/x".into(),
                        status: "waiting_approval".into(),
                        is_conflict: false,
                        additions: 0,
                        deletions: 0,
                    })
                    .unwrap();
                store
                    .append_worker_timeline(&WorkerTimelineRecord {
                        task_id: task.into(),
                        domain: "verify".into(),
                        backend: "worker".into(),
                        kind: last.into(),
                        message: String::new(),
                    })
                    .unwrap();
            }
            // Still running somewhere, waiting on an ask.
            store.set_worker_owner("asking", 1, "bellona-ui").unwrap();
        }
        let store = StateStore::open(&path).unwrap();
        let status = |task: &str| {
            store
                .list_workers()
                .unwrap()
                .into_iter()
                .find(|w| w.task_id == task)
                .unwrap()
                .status
        };
        assert_eq!(status("done"), "completed");
        assert_eq!(status("died"), "failed");
        assert_eq!(status("asking"), "waiting_approval");
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_worker_keeps_its_whole_task_through_status_changes() {
        let store = StateStore::open_in_memory().unwrap();
        let worker = |status: &str| WorkerRecord {
            task_id: "w-1".into(),
            epic_id: "e".into(),
            coordinator_id: "verify".into(),
            code: "worker-w1".into(),
            title: "Add a check that exits 0 when the fi".into(),
            backend: "Claude Code".into(),
            model: "default".into(),
            worktree_path: "/tmp/w-1".into(),
            status: status.into(),
            is_conflict: false,
            additions: 0,
            deletions: 0,
        };
        store.upsert_worker(&worker("running")).unwrap();
        assert_eq!(store.worker_prompt("w-1").unwrap(), None);
        let task = "Add a check that exits 0 when the first line of README.md is \"# demo\".";
        store.set_worker_prompt("w-1", task).unwrap();
        store.upsert_worker(&worker("completed")).unwrap();
        store.update_worker_status("w-1", "failed", false).unwrap();
        assert_eq!(store.worker_prompt("w-1").unwrap().as_deref(), Some(task));
        assert_eq!(store.worker_prompt("gone").unwrap(), None);
    }

    #[test]
    fn sqlite_wal_epic_worker_and_ledger_roundtrip() {
        let store = StateStore::open_in_memory().unwrap();
        store
            .upsert_epic(
                "epic-1",
                "CoW Worktrees",
                "bellona/epic/cow-worktrees",
                "running",
            )
            .unwrap();
        store
            .upsert_coordinator(
                "coord-core",
                "epic-1",
                "Core Engine",
                "crates/bellona-core/**",
            )
            .unwrap();
        store
            .upsert_worker(&WorkerRecord {
                task_id: "w-1".into(),
                epic_id: "epic-1".into(),
                coordinator_id: "coord-core".into(),
                code: "worker-001".into(),
                title: "APFS clonefile".into(),
                backend: "Claude Code".into(),
                model: "claude-sonnet".into(),
                worktree_path: ".bellona/worktrees/core/w-1".into(),
                status: "running".into(),
                is_conflict: false,
                additions: 148,
                deletions: 31,
            })
            .unwrap();

        assert_eq!(store.count_workers("epic-1").unwrap(), 1);
        store
            .record_token_usage("epic-1", "w-1", "claude-sonnet", 1200, 400, 3400, 0.042)
            .unwrap();
        let (cost, saved) = store.query_epic_spend("epic-1").unwrap();
        assert!((cost - 0.042).abs() < 1e-6);
        assert_eq!(saved, 3400);

        // Budget guardrail & auto-pause check (#5)
        store
            .set_budget_policy(&BudgetPolicy {
                scope_id: "project".into(),
                limit_usd: Some(0.05),
                warn_ratio: 0.8,
                auto_pause: true,
            })
            .unwrap();
        store
            .record_turn_ledger(
                "epic-1",
                "w-1",
                "coord-core",
                "anthropic",
                "claude-sonnet",
                20_000,
                5_000,
                10_000,
                500,
                0.08,
            )
            .unwrap();
        let summary = store.query_project_spend().unwrap();
        assert!(summary.cost_usd > 0.05);
        assert_eq!(summary.cached_tokens, 10_000);

        // Daily caps count from local midnight: yesterday's spend doesn't.
        let today = store.query_project_spend_today().unwrap();
        assert_eq!(today.cost_usd, summary.cost_usd);
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE token_ledger SET created_at = datetime('now', 'localtime', \
                 'start of day', '-1 hour', 'utc')",
                [],
            )
            .unwrap();
        assert_eq!(store.query_project_spend_today().unwrap().cost_usd, 0.0);
        assert!(
            store
                .query_project_spend_today()
                .unwrap()
                .by_domain
                .is_empty()
        );
        assert_eq!(store.query_unit_spend_today("w-1").unwrap().cost_usd, 0.0);
        assert!(store.query_unit_spend("w-1").unwrap().cost_usd > 0.05);
        let paused = store.pause_running_workers_for_budget("epic-1").unwrap();
        assert_eq!(paused, vec!["w-1".to_string()]);
    }
}
