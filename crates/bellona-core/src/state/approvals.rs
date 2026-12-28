//! Decision gates, tool approvals, worker owners and sandbox denials.

use super::*;

impl StateStore {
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
}
