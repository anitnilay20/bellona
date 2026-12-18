use anyhow::Result;
use rusqlite::{Connection, params};
use std::path::Path;
use std::sync::Mutex;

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

#[derive(Debug, Clone, PartialEq, Eq)]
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

#[derive(Debug, Clone)]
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

pub struct StateStore {
    conn: Mutex<Connection>,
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
        conn.pragma_update(None, "journal_mode", "WAL")?;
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
            );",
        )?;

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
             WHERE epic_id = ?1 AND status IN ('queued', 'running', 'waiting_approval', 'conflict_detected')",
        )?;
        let rows = stmt
            .query_map(params![epic_id], |r| r.get::<_, String>(0))?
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
    use super::*;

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
    }
}
