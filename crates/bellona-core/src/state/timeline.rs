//! Hook logs, worker timelines, reports, messages, leases, checkpoints and contracts.

use super::*;

impl StateStore {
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
}
