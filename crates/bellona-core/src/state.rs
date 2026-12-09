use anyhow::Result;
use rusqlite::{params, Connection};
use std::path::Path;
use uuid::Uuid;

pub struct StateStore {
    conn: Connection,
}

impl StateStore {
    pub fn open(db_path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(db_path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS soldiers (
                task_id TEXT PRIMARY KEY,
                domain TEXT NOT NULL,
                worktree_path TEXT NOT NULL,
                model TEXT NOT NULL,
                status TEXT NOT NULL,
                updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS conflicts (
                conflict_id TEXT PRIMARY KEY,
                domain_a TEXT NOT NULL,
                domain_b TEXT NOT NULL,
                resolution TEXT,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );",
        )?;

        Ok(Self { conn })
    }

    pub fn upsert_soldier(
        &self,
        task_id: Uuid,
        domain: &str,
        worktree_path: &str,
        model: &str,
        status: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO soldiers (task_id, domain, worktree_path, model, status)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(task_id) DO UPDATE SET
               status = excluded.status,
               updated_at = CURRENT_TIMESTAMP",
            params![task_id.to_string(), domain, worktree_path, model, status],
        )?;
        Ok(())
    }
}
