//! Token use, spend, budgets and compactions.

use super::*;

impl StateStore {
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

    pub(super) fn unit_spend(&self, unit_id: &str, since: &str) -> Result<UnitSpendSummary> {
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

    pub(super) fn project_spend(&self, since: &str) -> Result<ProjectSpendSummary> {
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
}
