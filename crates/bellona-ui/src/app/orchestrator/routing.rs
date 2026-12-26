//! Which agent and place a worker gets: routing rules, pinned agents, places and the
//! user's picks.

use super::*;

impl CoreRuntime {
    /// The role names `project` shows the user.
    pub(super) fn words(
        &self,
        project: &str,
    ) -> orchestrator_ui::orchestrator_core::agent::RoleWords {
        self.snapshot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .words(Some(project))
    }

    /// Where `coordinator`'s workers run when `text` doesn't say: the environment set on
    /// it, else this computer.
    pub(super) fn coordinator_place(
        &self,
        project: &str,
        coordinator: &str,
        text: &str,
    ) -> anyhow::Result<Option<remote::RemoteRun>> {
        use orchestrator_ui::orchestrator_core::coordinators::{
            EnvironmentPick, find_environment, pick_environment,
        };
        let env = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            if !matches!(pick_environment(&s, text), EnvironmentPick::Default) {
                return Ok(None);
            }
            let Some(name) = s
                .coordinator(coordinator)
                .and_then(|c| c.guards.environment.clone())
            else {
                return Ok(None);
            };
            find_environment(&s, &name).cloned().ok_or_else(|| {
                anyhow!(
                    "{coordinator}'s workers run on {name}, which isn't in your environments \
                     any more. Add it in Settings → Environments, or say where in the task."
                )
            })?
        };
        self.place_for(project, &env)
    }

    /// The machine picked in the input, by its environment's id (`"local"` is here).
    pub(super) fn place_by_id(
        &self,
        project: &str,
        id: &str,
    ) -> anyhow::Result<Option<remote::RemoteRun>> {
        if id == "local" {
            return Ok(None);
        }
        let env = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            s.environments.iter().find(|e| e.id == id).cloned()
        }
        .ok_or_else(|| anyhow!("That machine isn't in your environments any more."))?;
        self.place_for(project, &env)
    }

    /// Where a worker for `project` runs on `env`.
    pub(super) fn place_for(
        &self,
        project: &str,
        env: &RunEnvironment,
    ) -> anyhow::Result<Option<remote::RemoteRun>> {
        match env.kind {
            RunEnvironmentKind::Local => Ok(None),
            RunEnvironmentKind::Cloud => bail!(
                "Workers can't run in the cloud yet: their changes have to come back to a \
                 worktree here for review. Run it here, or on an SSH machine."
            ),
            RunEnvironmentKind::Ssh => {
                let target = self
                    .places
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .iter()
                    .find(|p| p.env.id == env.id)
                    .map(|p| p.target.clone())
                    .ok_or_else(|| anyhow!("{} isn't set up any more.", env.name))?;
                let root = self
                    .index()
                    .projects
                    .get(project)
                    .map(|p| p.root.clone())
                    .ok_or_else(|| anyhow!("That project isn't onboarded."))?;
                Ok(Some(remote::RemoteRun::new(
                    &env.name,
                    &target,
                    &chat_ui::chat_core::env::tildify(&root),
                )))
            }
        }
    }

    /// What in `picks` goes past `coordinator`'s rules, in words: a mode above what its
    /// workers may do, or an agent other than the one it (or the project's routing)
    /// always runs. Empty when nothing does.
    pub(super) fn bypasses(
        &self,
        project: &str,
        coordinator: &str,
        picks: &TaskPicks,
    ) -> Vec<String> {
        let mut past = Vec::new();
        let (allowed, pinned, title) = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            let Some(c) = s.coordinators.iter().find(|c| c.id == coordinator) else {
                return past;
            };
            (c.autonomy, c.guards.agent.clone(), c.title.clone())
        };
        if let Some(mode) = picks.mode
            && mode > allowed
        {
            past.push(format!(
                "{title}'s {} may go as far as {}, and you picked {}",
                self.words(project).bots(),
                allowed.label(),
                mode.label()
            ));
        }
        if let Some(agent) = &picks.agent {
            let rule = pinned.or_else(|| self.routed_agent(project, coordinator));
            if let Some(rule) = rule.filter(|r| r != agent) {
                past.push(format!(
                    "{title} always runs {rule}, and you picked {agent}"
                ));
            }
        }
        past
    }

    /// The agent the project's routing rules name for `coordinator`, if any.
    pub(super) fn routed_agent(&self, project: &str, coordinator: &str) -> Option<AgentId> {
        let ix = self.index();
        let (_, domain, name) = ix.coordinators.get(coordinator)?.clone();
        let root = ix.projects.get(project)?.root.clone();
        drop(ix);
        let routing = ProjectConfig::load(&root).ok()?.routing_rules;
        routed_rule(&routing, &domain, &name)
    }

    /// `plan` with the input's picks: their agent, model, effort and mode.
    pub(super) fn apply_picks(
        &self,
        project: &str,
        plan: &mut WorkerPlan,
        picks: &TaskPicks,
    ) -> anyhow::Result<()> {
        if let Some(agent) = &picks.agent {
            let ix = self.index();
            let own = ix
                .projects
                .get(project)
                .and_then(|p| p.account.as_ref())
                .and_then(|(id, _)| ix.accounts.get(id))
                .filter(|a| &a.agent == agent);
            let mut others: Vec<&AccountRef> =
                ix.accounts.values().filter(|a| &a.agent == agent).collect();
            others.sort_by(|a, b| a.label.cmp(&b.label));
            let account = own
                .or(others.first().copied())
                .ok_or_else(|| anyhow!("{agent} isn't onboarded, so it can't run this."))?;
            plan.options = account
                .run
                .clone()
                .map_err(|why| anyhow!("{} can't run workers here: {why}.", account.label))?;
        }
        if picks.model.is_some() {
            plan.options.model = picks.model.clone();
        }
        if picks.effort.is_some() {
            plan.options.effort = picks.effort.clone();
        }
        if let Some(mode) = picks.mode {
            plan.approval = Some(rules::mode(mode));
        }
        Ok(())
    }

    /// Starts `coordinator`'s worker on `held`, with the input's picks. Picks that go
    /// past its rules hold it behind an Inbox item instead, unless the user already
    /// `confirmed` them. Whether it's held.
    pub(super) fn start_with_picks(
        &self,
        project: &str,
        coordinator: &str,
        held: &Held,
        confirmed: bool,
    ) -> anyhow::Result<bool> {
        let past = if confirmed {
            Vec::new()
        } else {
            self.bypasses(project, coordinator, &held.picks)
        };
        if !past.is_empty() {
            let at = now();
            let mut need = base_need(
                format!("confirm:{}", held.quest),
                NeedKind::Approval,
                project,
                coordinator,
                &held.quest,
                format!("Run this task the way you picked? {}.", past.join("; ")),
                vec![
                    "Run it as I picked".into(),
                    format!("Use the {}'s settings", self.words(project).mate),
                    "Cancel the task".into(),
                ],
                at,
            );
            need.why.text = Some(format!(
                "What you picked in the input goes past this {}'s rules, so it waits for your yes.",
                self.words(project).mate
            ));
            let engine = self.engine(project)?;
            let note = save_note(
                &engine.store,
                &held.epic,
                "Waiting for you",
                &format!(
                    "What you picked goes past its {}'s rules. Confirm it in the Inbox.",
                    self.words(project).mate
                ),
                None,
                at,
            );
            self.index().confirming.insert(
                need.id.clone(),
                Confirming {
                    coordinator: coordinator.to_string(),
                    held: held.clone(),
                },
            );
            self.send([
                Event::QuestEventAdded {
                    quest: held.quest.clone(),
                    event: note,
                },
                Event::NeedRaised(Box::new(need)),
            ]);
            return Ok(true);
        }
        let mut plan = self.plan_worker(project, coordinator)?;
        self.apply_picks(project, &mut plan, &held.picks)?;
        // Where the task or the input said, else where the coordinator's workers run.
        plan.remote = match (&held.remote, held.picks.environment.as_deref()) {
            (Some(r), _) => Some(r.clone()),
            (None, Some(_)) => None,
            (None, None) => self.coordinator_place(project, coordinator, &held.prompt)?,
        };
        let picked = held.picks.mode.is_some()
            || held.picks.agent.is_some()
            || held.picks.model.is_some()
            || held.picks.effort.is_some();
        self.launch(
            plan,
            &held.epic,
            &held.quest,
            coordinator,
            &held.prompt,
            project,
            picked,
        )?;
        Ok(false)
    }

    /// Who runs a worker for `coordinator`: its area, the project's folder and the agent.
    /// Fails before anything is recorded when no agent can.
    pub(super) fn plan_worker(
        &self,
        project: &str,
        coordinator: &str,
    ) -> anyhow::Result<WorkerPlan> {
        let ix = self.index();
        let (_, domain, name) = ix
            .coordinators
            .get(coordinator)
            .cloned()
            .ok_or_else(|| anyhow!("No coordinator {coordinator}."))?;
        let p = ix
            .projects
            .get(project)
            .ok_or_else(|| anyhow!("That project isn't onboarded."))?;
        let cfg = ProjectConfig::load(&p.root).ok();
        let routing = cfg
            .as_ref()
            .map(|c| c.routing_rules.clone())
            .unwrap_or_default();
        // The agent the coordinator always runs, if it has one.
        let pinned = cfg
            .as_ref()
            .and_then(|c| c.coordinator(&domain))
            .and_then(|s| s.agent.clone());
        let agent = match pinned {
            Some(pinned) => pinned_agent(&ix, p, &pinned, &name)?,
            None => pick_agent(&ix, p, &routing, &domain, &name)?,
        };
        let options = agent
            .run
            .clone()
            .map_err(|why| anyhow!("{} can't run workers here: {why}.", agent.label))?;
        Ok(WorkerPlan {
            domain,
            root: p.root.clone(),
            options,
            remote: None,
            approval: None,
        })
    }
}

/// The agent the project's routing rule for an area names (by tag, area id, or the area
/// in its instruction), if one does.
pub(super) fn routed_rule(
    routing: &[bellona_core::RoutingRule],
    domain: &str,
    name: &str,
) -> Option<AgentId> {
    let lower = |s: &str| s.to_lowercase();
    routing
        .iter()
        .find(|r| {
            let tag = lower(&r.tag);
            tag == lower(name)
                || tag == lower(domain)
                || lower(&r.instruction).contains(&lower(domain))
        })
        .map(|r| agent_id(&provider_program(&r.provider)))
}

/// The onboarded agent a worker for an area runs: the one the project's routing rule
/// for it names (by tag, area id, or the area in its instruction), else the project's
/// default agent.
pub(super) fn pick_agent(
    ix: &Index,
    project: &ProjectRef,
    routing: &[bellona_core::RoutingRule],
    domain: &str,
    name: &str,
) -> anyhow::Result<AccountRef> {
    let routed = routed_rule(routing, domain, name);
    let default = project.account.as_ref().map(|(id, _)| id.clone());
    let mut accounts: Vec<&AccountRef> = ix.accounts.values().collect();
    accounts.sort_by(|a, b| a.label.cmp(&b.label));
    routed
        .and_then(|agent| {
            // The project's own agent when it's that kind, else any onboarded one.
            accounts
                .iter()
                .filter(|a| a.agent == agent)
                .min_by_key(|a| Some(&a.id) != default.as_ref())
                .copied()
        })
        .or_else(|| default.and_then(|id| ix.accounts.get(&id)))
        .cloned()
        .ok_or_else(|| anyhow!("Pick a default agent for this project first."))
}

/// The onboarded agent a coordinator pinned (`codex`), the project's own account first.
pub(super) fn pinned_agent(
    ix: &Index,
    project: &ProjectRef,
    pinned: &str,
    name: &str,
) -> anyhow::Result<AccountRef> {
    let want = agent_id(&provider_program(pinned));
    let default = project.account.as_ref().map(|(id, _)| id.clone());
    let mut accounts: Vec<&AccountRef> = ix.accounts.values().filter(|a| a.agent == want).collect();
    accounts.sort_by(|a, b| a.label.cmp(&b.label));
    accounts
        .into_iter()
        .min_by_key(|a| Some(&a.id) != default.as_ref())
        .cloned()
        .ok_or_else(|| {
            anyhow!(
                "{name} runs {pinned}, which isn't onboarded. Onboard it, or change {name}'s agent."
            )
        })
}

/// A routing rule's provider as a program name (`anthropic` → `claude`).
pub(super) fn provider_program(provider: &str) -> String {
    match provider.trim().to_lowercase().as_str() {
        "anthropic" => "claude".into(),
        "openai" => "codex".into(),
        "antigravity" => "agy".into(),
        other => other.into(),
    }
}

pub(super) fn autonomy(root: &Path) -> Autonomy {
    use bellona_core::ApprovalMode;
    let mode = ProjectConfig::load(root)
        .map(|c| c.approval_policy.effective_mode("coordinator"))
        .unwrap_or_default();
    match mode {
        ApprovalMode::ReadOnlyPlan => Autonomy::ReadOnlyPlan,
        ApprovalMode::AskOnWriteShell => Autonomy::AskOnWrite,
        ApprovalMode::ScopedAutoApprove => Autonomy::ScopedAutoApprove,
        ApprovalMode::FullAccess => Autonomy::FullAccess,
    }
}
