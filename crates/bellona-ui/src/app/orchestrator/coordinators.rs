//! Coordinators the user or the orchestrator creates, and their guards.
//!
//! A coordinator is a domain in the project's `.bellona/project.json`, plus a
//! [`CoordinatorSpec`] with its boundaries and rules: folders it skips, paths its workers
//! may never write, an approval cap, a daily spending cap, a worker limit, merges that need the
//! user, and a brief for every worker. The New coordinator form and the Captain's
//! `create_mate` tool both end in [`CoreRuntime::put_coordinator`].
//!
//! The guards hold while workers run: a write to a protected path is refused, a write
//! outside the scope asks in the Inbox (scoped auto-approve), and both are flagged again
//! by the merge gate, which reads the same `!` globs.

use anyhow::Context as _;
use bellona_core::{CoordinatorSpec, DiscoveredDomain, ProjectConfig};
use orchestrator_ui::orchestrator_core::coordinators::CoordinatorDraft;

use super::*;

mod specs;

use specs::spec_of;
pub(super) use specs::{guards_of, worker_globs, worker_prompt};

impl CoreRuntime {
    /// The project a task names, else the first by name.
    pub(super) fn pick_project(&self, text: &str) -> Option<ProjectId> {
        let ix = self.index();
        let lower = text.to_lowercase();
        let mut ids: Vec<&ProjectRef> = ix.projects.values().collect();
        ids.sort_by_key(|p| p.name.to_lowercase());
        ids.iter()
            .find(|p| lower.contains(&p.name.to_lowercase()))
            .or(ids.first())
            .map(|p| p.id.clone())
    }

    /// Fails when `coordinator` may not start another worker: at its worker limit, or past
    /// its daily spending cap.
    pub(super) fn check_guards(&self, project: &str, coordinator: &str) -> anyhow::Result<()> {
        let (title, guards, running) = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            let Some(c) = s.coordinator(coordinator) else {
                return Ok(());
            };
            let running = c
                .workers
                .iter()
                .filter(|w| matches!(w.status, WorkerStatus::Running | WorkerStatus::Queued))
                .count();
            (c.title.clone(), c.guards.clone(), running)
        };
        if let Some(max) = guards.max_workers
            && running >= usize::from(max)
        {
            bail!(
                "{title} already runs {running} worker{}, the most it may at once. Try again \
                 when one finishes, or raise its limit.",
                if running == 1 { "" } else { "s" }
            );
        }
        if let Some(cap) = guards.budget_usd {
            let (root, domain) = {
                let ix = self.index();
                (
                    ix.projects.get(project).map(|p| p.root.clone()),
                    ix.coordinators.get(coordinator).map(|(_, d, _)| d.clone()),
                )
            };
            let spent = root
                .as_deref()
                .and_then(open_store)
                .zip(domain)
                .and_then(|(store, d)| store.query_unit_spend_today(&d).ok())
                .map_or(0.0, |s| s.cost_usd);
            if spent >= f64::from(cap) {
                bail!(
                    "{title} has spent ${spent:.2} of its ${cap} daily cap today. Raise its cap \
                     to start more work there before tomorrow."
                );
            }
        }
        Ok(())
    }

    /// `project`'s setup coordinator, made the first time a task needs it.
    /// Makes sure every onboarded project has its Bellona coordinator.
    pub fn keep_setup_coordinators(&self) {
        let projects: Vec<ProjectId> = self.index().projects.keys().cloned().collect();
        for project in projects {
            if let Err(e) = self.setup_coordinator(&project) {
                tracing::debug!(%project, "no Bellona coordinator: {e:#}");
            }
        }
    }

    pub(super) fn setup_coordinator(&self, project: &str) -> anyhow::Result<CoordinatorId> {
        use orchestrator_ui::orchestrator_core::coordinators::{is_setup_id, setup_draft};
        let draft = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            match s
                .coordinators
                .iter()
                .find(|c| c.project == project && is_setup_id(&c.id))
            {
                // One saved by an earlier Bellona that kept its worker off every path,
                // which blocked its own tools too: updated.
                Some(c) if c.guards.protected.iter().any(|g| g == "**") => {
                    let mut draft = setup_draft(&s, project);
                    draft.id = Some(c.id.clone());
                    draft.title = c.title.clone();
                    draft
                }
                Some(c) => return Ok(c.id.clone()),
                None => setup_draft(&s, project),
            }
        };
        self.put_coordinator(draft)
    }

    /// Creates a coordinator, or changes the one `draft.id` names: saves its domain and
    /// spec to `.bellona/project.json` and shows it now.
    pub(super) fn put_coordinator(
        &self,
        mut draft: CoordinatorDraft,
    ) -> anyhow::Result<CoordinatorId> {
        if draft.project.trim().is_empty() {
            draft.project = self
                .pick_project("")
                .ok_or_else(|| anyhow!("Onboard a project first."))?;
        }
        let project = self.project_ref(&draft.project)?;
        draft.title = draft.title.trim().to_string();
        draft.scope = draft
            .scope
            .iter()
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty())
            .collect();
        // A planning Mate is always strictly read-only via Bellona's guards, never relying
        // on any single agent's built-in "plan mode".
        if orchestrator_ui::orchestrator_core::coordinators::is_plan_id(&draft.id())
            && !draft.guards.protected.iter().any(|g| g == "**")
        {
            draft.guards.protected.push("**".into());
        }
        {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            draft.validate(&s).map_err(anyhow::Error::msg)?;
            // Saved by its name, which means the same machine on another computer.
            if let Some(env) = draft.guards.environment.as_deref().and_then(|e| {
                orchestrator_ui::orchestrator_core::coordinators::find_environment(&s, e)
            }) {
                draft.guards.environment = Some(env.name.trim().to_string());
            }
        }
        let existing = match &draft.id {
            // A project's setup coordinator, made with its fixed id.
            Some(id)
                if orchestrator_ui::orchestrator_core::coordinators::is_setup_id(id)
                    && !self.index().coordinators.contains_key(id) =>
            {
                None
            }
            Some(id) => Some(
                self.index()
                    .coordinators
                    .get(id)
                    .cloned()
                    .ok_or_else(|| anyhow!("No coordinator {id}."))?,
            ),
            None => None,
        };
        let id = draft.id();
        let domain = existing.map_or_else(|| id.clone(), |(_, d, _)| d);

        // Saving the first domain mustn't hide the ones the project had without a list:
        // those saved at onboarding, else the discovered ones.
        let mut cfg = rules::project_config(&project)?;
        if cfg.domains.is_empty() {
            cfg.domains = domains(&project);
        }
        match cfg.domains.iter_mut().find(|d| d.id == domain) {
            Some(d) => {
                d.name = draft.title.clone();
                d.glob_scope = draft.scope.first().cloned().unwrap_or_default();
            }
            None => cfg.domains.push(DiscoveredDomain {
                id: domain.clone(),
                name: draft.title.clone(),
                glob_scope: draft.scope.first().cloned().unwrap_or_default(),
                source: "manual".into(),
            }),
        }
        let spec = spec_of(&domain, &draft);
        cfg.coordinators.retain(|c| c.id != domain);
        cfg.coordinators.push(spec.clone());
        cfg.save(&project.root).with_context(|| {
            format!(
                "Couldn't save {}",
                ProjectConfig::config_path(&project.root).display()
            )
        })?;

        let (before, granted) = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            let base = autonomy(&project.root);
            let granted = orchestrator_ui::orchestrator_core::levels::granted(&s.rules, &id)
                .map_or(base, |g| g.max(base));
            (s.coordinator(&id).cloned(), granted)
        };
        let (account, agent) = project
            .account
            .clone()
            .unwrap_or_else(|| (String::new(), "claude".into()));
        let mut c = before.unwrap_or_else(|| Coordinator {
            id: id.clone(),
            project: project.id.clone(),
            account,
            agent,
            level: 1,
            ..Default::default()
        });
        c.title = draft.title.clone();
        c.scope = draft.scope.clone();
        c.memory.brief = spec.brief.clone();
        c.guards = guards_of(&spec);
        c.autonomy = c
            .guards
            .autonomy_cap
            .map_or(granted, |cap| granted.min(cap));
        if let Some(agent) = &c.guards.agent {
            c.agent = agent.clone();
        }
        self.index()
            .coordinators
            .insert(id.clone(), (project.id.clone(), domain, c.title.clone()));
        self.publish(vec![Event::CoordinatorUpdated(Box::new(c))]);
        Ok(id)
    }
}

#[cfg(test)]
mod tests;
