//! Coordinators the user or the orchestrator creates, and their guards.
//!
//! A coordinator is a domain in the project's `.bellona/project.json`, plus a
//! [`CoordinatorSpec`] with its boundaries and rules: folders it skips, paths its workers
//! may never write, an approval cap, a daily spending cap, a worker limit, merges that need the
//! user, and a brief for every worker. The New coordinator form, the orchestrator's
//! `create_coordinator` tool, a request typed to the orchestrator and a task no
//! coordinator owns all end in [`CoreRuntime::put_coordinator`].
//!
//! The guards hold while workers run: a write to a protected path is refused, a write
//! outside the scope asks in the Inbox (scoped auto-approve), and both are flagged again
//! by the merge gate, which reads the same `!` globs.

use anyhow::Context as _;
use bellona_core::{CoordinatorSpec, DiscoveredDomain, ProjectConfig};
use orchestrator_ui::orchestrator_core::coordinators::{
    self as routing, CoordinatorDraft, Reason, Route,
};

use super::*;

/// Folders the project's tasks can be about: three levels deep, without hidden, build or
/// dependency folders.
pub(super) fn project_folders(root: &Path) -> Vec<String> {
    const SKIP: &[&str] = &[
        "node_modules",
        "target",
        "dist",
        "build",
        "out",
        "vendor",
        "coverage",
        "venv",
        "__pycache__",
    ];
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            if !e.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || SKIP.contains(&name.as_str()) {
                continue;
            }
            let path = e.path();
            if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
            if depth + 1 < 3 {
                stack.push((path, depth + 1));
            }
        }
        if out.len() > 4000 {
            break;
        }
    }
    out.sort();
    out
}

/// A saved spec as the model's guards.
pub(super) fn guards_of(spec: &CoordinatorSpec) -> Guards {
    Guards {
        exclude: spec.exclude.clone(),
        protected: spec.protected.clone(),
        autonomy_cap: spec.autonomy_cap.map(rules::autonomy_of),
        budget_usd: spec.budget_usd,
        max_workers: spec.max_workers,
        ask_before_merge: spec.ask_before_merge,
        keywords: spec.keywords.clone(),
        agent: spec
            .agent
            .as_deref()
            .map(|a| agent_id(&provider_program(a))),
        created_by: match spec.created_by.as_str() {
            "user" => Some(ActorKind::User),
            "orchestrator" => Some(ActorKind::Orchestrator),
            _ => None,
        },
    }
}

/// A draft as the spec saved for the domain `id`.
fn spec_of(id: &str, d: &CoordinatorDraft) -> CoordinatorSpec {
    let clean = |v: &[String]| -> Vec<String> {
        v.iter()
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty())
            .collect()
    };
    CoordinatorSpec {
        id: id.into(),
        include: clean(d.scope.get(1..).unwrap_or_default()),
        exclude: clean(&d.guards.exclude),
        protected: clean(&d.guards.protected),
        agent: d
            .agent
            .clone()
            .or_else(|| d.guards.agent.clone())
            .filter(|a| !a.trim().is_empty()),
        autonomy_cap: d.guards.autonomy_cap.map(rules::mode),
        budget_usd: d.guards.budget_usd,
        max_workers: d.guards.max_workers,
        ask_before_merge: d.guards.ask_before_merge,
        brief: d.brief.trim().to_string(),
        keywords: clean(&d.guards.keywords),
        created_by: match d.guards.created_by {
            Some(ActorKind::User) => "user",
            Some(ActorKind::Orchestrator) => "orchestrator",
            _ => "",
        }
        .into(),
    }
}

/// `c`'s globs for its workers and the merge gate: its scope, then `!` for what it skips
/// and what it may never change.
pub(super) fn worker_globs(c: &Coordinator) -> Vec<String> {
    let mut globs = c.scope.clone();
    globs.extend(
        c.guards
            .exclude
            .iter()
            .chain(&c.guards.protected)
            .map(|g| format!("!{g}")),
    );
    globs
}

/// `task` with what `c`'s workers should know about its area: only when it has guards or
/// a brief.
pub(super) fn worker_prompt(task: &str, c: &Coordinator) -> String {
    let g = &c.guards;
    let brief = c.memory.brief.trim();
    if !g.any() && brief.is_empty() {
        return task.to_string();
    }
    let mut out = format!("{task}\n\nFrom the {} coordinator:\n", c.title);
    out.push_str(&format!("- Your area: {}.\n", c.scope.join(", ")));
    if !g.exclude.is_empty() {
        out.push_str(&format!(
            "- Not this area's (ask before editing): {}.\n",
            g.exclude.join(", ")
        ));
    }
    if !g.protected.is_empty() {
        out.push_str(&format!(
            "- Never change: {}. Say in your summary what should change there instead.\n",
            g.protected.join(", ")
        ));
    }
    if !brief.is_empty() {
        out.push('\n');
        out.push_str(brief);
        out.push('\n');
    }
    out
}

/// Where a task goes, owned (the snapshot's borrow ends here).
pub(super) enum Routed {
    To(CoordinatorId, Reason),
    Create(CoordinatorDraft),
    Ask,
}

/// A task held until the user says where it goes: its prompt, epic and quest, and the
/// coordinators the Inbox item offers.
#[derive(Clone, Debug, Default)]
pub(crate) struct Pending {
    pub prompt: String,
    pub epic: String,
    pub quest: QuestId,
    pub choices: Vec<CoordinatorId>,
}

/// The Inbox item for a task no coordinator owns.
pub(super) fn route_need(
    s: &Snapshot,
    project: &str,
    quest: &str,
    task: &str,
    now: UnixSecs,
) -> (Need, Vec<CoordinatorId>) {
    let here: Vec<&Coordinator> = s
        .coordinators
        .iter()
        .filter(|c| c.project == project)
        .collect();
    let mut need = base_need(
        format!("route:{quest}"),
        NeedKind::Question,
        project,
        "",
        quest,
        format!(
            "Which coordinator should take “{}”? None owns it, and it doesn't say which \
             folder it's about. Pick one, or reply with a folder (such as \
             services/payments) and I'll create a coordinator for it.",
            first_line(task)
        ),
        here.iter()
            .map(|c| format!("Send to {}", c.title))
            .collect(),
        now,
    );
    need.why.text = Some("No coordinator owns this task.".into());
    need.asker.coordinator = "orchestrator".into();
    need.blocked = vec![first_line(task)];
    (need, here.iter().map(|c| c.id.clone()).collect())
}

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

    pub(super) fn folders(&self, project: &str) -> Vec<String> {
        let root = self.index().projects.get(project).map(|p| p.root.clone());
        root.map(|r| project_folders(&r)).unwrap_or_default()
    }

    /// Where a task in `project` goes (see [`routing::route`]).
    pub(super) fn route(&self, project: &str, text: &str, folders: &[String]) -> Routed {
        let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        match routing::route(&s, project, text, folders) {
            Route::To(c, why) => Routed::To(c.id.clone(), why),
            Route::Create(mut d) => {
                routing::make_unique(&s, &mut d);
                Routed::Create(*d)
            }
            Route::Ask => Routed::Ask,
        }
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
        {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            draft.validate(&s).map_err(anyhow::Error::msg)?;
        }
        let existing = match &draft.id {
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
                d.glob_scope = draft.scope[0].clone();
            }
            None => cfg.domains.push(DiscoveredDomain {
                id: domain.clone(),
                name: draft.title.clone(),
                glob_scope: draft.scope[0].clone(),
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

    /// Sends a held task where the user said: a coordinator they picked, or a new one for
    /// the folder they replied with.
    pub(super) fn route_answered(&self, need: &Need, answer: &NeedAnswer) -> anyhow::Result<()> {
        let project = need.asker.project.as_str();
        let pending = self
            .index()
            .routing
            .get(&need.id)
            .cloned()
            .ok_or_else(|| anyhow!("That task is gone. Send it again."))?;
        let coordinator = match answer.option.and_then(|i| pending.choices.get(i)) {
            Some(c) => c.clone(),
            None => {
                let reply = answer.text.clone().unwrap_or_default();
                let folders = self.folders(project);
                let mut draft =
                    routing::draft_for_folder(project, &reply, &folders).ok_or_else(|| {
                        anyhow!("Reply with a folder, such as services/payments, or pick one.")
                    })?;
                {
                    let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
                    routing::make_unique(&s, &mut draft);
                }
                self.put_coordinator(draft)?
            }
        };
        self.check_guards(project, &coordinator)?;
        let plan = self.plan_worker(project, &coordinator)?;
        self.launch(
            plan,
            &pending.epic,
            &pending.quest,
            &coordinator,
            &pending.prompt,
            project,
        )?;
        self.index().routing.remove(&need.id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workers_learn_their_area_only_when_it_has_guards() {
        let mut c = Coordinator {
            title: "payments".into(),
            scope: vec!["services/payments/**".into()],
            ..Default::default()
        };
        assert_eq!(worker_prompt("Add refunds", &c), "Add refunds");
        assert_eq!(worker_globs(&c), vec!["services/payments/**"]);
        c.guards.protected = vec!["services/payments/migrations/**".into()];
        c.guards.exclude = vec!["services/payments/fixtures/**".into()];
        c.memory.brief = "Keep the API stable.".into();
        let prompt = worker_prompt("Add refunds", &c);
        assert!(prompt.starts_with("Add refunds\n\nFrom the payments coordinator:"));
        assert!(prompt.contains("Never change: services/payments/migrations/**."));
        assert!(prompt.ends_with("Keep the API stable.\n"));
        assert_eq!(
            worker_globs(&c),
            vec![
                "services/payments/**",
                "!services/payments/fixtures/**",
                "!services/payments/migrations/**",
            ]
        );
    }

    #[test]
    fn folders_skip_hidden_and_build_ones() {
        let dir = std::env::temp_dir().join(format!("bellona-folders-{}", uuid::Uuid::new_v4()));
        for d in [
            "services/payments/src",
            ".git/objects",
            "target/debug",
            "web",
        ] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        assert_eq!(
            project_folders(&dir),
            vec![
                "services",
                "services/payments",
                "services/payments/src",
                "web"
            ]
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
