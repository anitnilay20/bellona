//! The database schema and its migrations.

use super::*;

impl StateStore {
    pub(super) fn init_conn(conn: Connection) -> Result<Self> {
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
}
