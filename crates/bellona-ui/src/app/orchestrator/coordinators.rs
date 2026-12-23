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
        environment: spec
            .environment
            .as_deref()
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(Into::into),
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
        environment: d
            .guards
            .environment
            .as_deref()
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(Into::into),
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
    let topic = orchestrator_ui::orchestrator_core::coordinators::is_topic(c);
    if !g.any() && brief.is_empty() && !topic {
        return task.to_string();
    }
    let mut out = format!("{task}\n\nFrom the {} coordinator:\n", c.title);
    if topic {
        out.push_str(&format!(
            "- Your area: {}. It isn't one folder: change what the task needs, and keep to \
             it.\n",
            orchestrator_ui::orchestrator_core::coordinators::area(c)
        ));
    } else {
        out.push_str(&format!("- Your area: {}.\n", c.scope.join(", ")));
    }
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
    Create(Box<CoordinatorDraft>),
    Ask,
}

/// The start of the routing item's choice that makes a coordinator for the folder the
/// task named by a word.
pub(super) const NEW_FOR_FOLDER: &str = "New coordinator for ";

/// A task held until the user says where it goes: its prompt, epic and quest, and the
/// coordinators the Inbox item offers.
#[derive(Clone, Debug, Default)]
pub(crate) struct Pending {
    pub prompt: String,
    pub epic: String,
    pub quest: QuestId,
    pub choices: Vec<CoordinatorId>,
    /// The choices matched the task's words (else they're just every coordinator there
    /// is, and none is a guess).
    pub matched: bool,
    /// The other computer the task asked to run on; this one when `None`.
    pub remote: Option<super::remote::RemoteRun>,
    /// What the user picked in the input for it (agent, model, mode).
    pub picks: orchestrator_ui::orchestrator_core::runtime::TaskPicks,
    /// The coordinator the routing agent picked, and why.
    pub agent_pick: Option<(CoordinatorId, String)>,
    /// A new coordinator the routing agent proposed: its choice's label, and the draft.
    pub proposal: Option<(String, CoordinatorDraft)>,
}

/// A task the orchestrator sent on its own: where (`coordinator`), and the other
/// coordinators it might be (in `pending.choices`).
#[derive(Clone, Debug, Default)]
pub(crate) struct Verify {
    pub pending: Pending,
    pub coordinator: CoordinatorId,
}

/// The Inbox item asking the user to check where the orchestrator sent a task: keep it,
/// move it to one of the others (or to a coordinator for the whole project, or a folder
/// they reply with), or stop it. `waited` is how long it waited first, in minutes (`None`:
/// the user left it to the orchestrator).
pub(super) fn verify_need(
    s: &Snapshot,
    project: &str,
    v: &Verify,
    waited: Option<u32>,
    now: UnixSecs,
) -> Need {
    let task = first_line(&v.pending.prompt);
    let title = |id: &str| {
        s.coordinator(id)
            .map_or(id.to_string(), |c| c.title.clone())
    };
    let picked = title(&v.coordinator);
    let project_name = s.project(project).map_or(project, |p| p.name.as_str());
    let mut options = vec![format!("Yes, keep it on {picked}")];
    options.extend(
        v.pending
            .choices
            .iter()
            .map(|c| format!("Move it to {}", title(c))),
    );
    options.push(format!(
        "Move it to a coordinator for all of {project_name}"
    ));
    options.push("Stop it".into());
    let why = match (&v.pending.agent_pick, &v.pending.proposal, waited) {
        (Some((_, reason)), _, _) => {
            format!("My routing agent sent it to {picked}: {reason}.")
        }
        (None, Some(_), None) => format!(
            "You left it to me, so I created {picked}, the coordinator my routing agent \
             proposed."
        ),
        (_, _, Some(min)) => format!(
            "Nobody picked a coordinator for it in {min} min, so I sent it to {picked}, \
             the closest match."
        ),
        (None, None, None) => {
            format!("You left it to me, so I sent it to {picked}, the closest match.")
        }
    };
    let mut need = base_need(
        format!("verify:{}", v.pending.quest),
        NeedKind::Question,
        project,
        &v.coordinator,
        &v.pending.quest,
        format!(
            "Is {picked} the right coordinator for “{task}”? {why} Its worker has started. \
             Keep it, move it, or reply with a folder (such as services/payments) for a new \
             coordinator."
        ),
        options,
        now,
    );
    need.why.text = Some("The orchestrator guessed where this goes.".into());
    need.blocked = vec![task];
    need
}

/// How many coordinators the routing question suggests.
const SUGGESTED: usize = 5;

/// The Inbox item for a task no coordinator owns: the coordinators it may be about (all
/// of them when a project has only a few), then one for the whole project.
pub(super) fn route_need(
    s: &Snapshot,
    project: &str,
    quest: &str,
    task: &str,
    now: UnixSecs,
) -> (Need, Vec<CoordinatorId>, bool) {
    let mut here = routing::suggest(s, project, task, SUGGESTED);
    let matched = !here.is_empty();
    if here.is_empty() {
        let all: Vec<&Coordinator> = s
            .coordinators
            .iter()
            .filter(|c| c.project == project)
            .filter(|c| {
                !orchestrator_ui::orchestrator_core::coordinators::is_setup_id(&c.id)
                    && !orchestrator_ui::orchestrator_core::coordinators::is_discovery_id(&c.id)
            })
            .collect();
        if all.len() <= SUGGESTED {
            here = all;
        }
    }
    let project_name = s.project(project).map_or(project, |p| p.name.as_str());
    let mut options: Vec<String> = here
        .iter()
        .map(|c| format!("Send to {}", c.title))
        .collect();
    options.push(format!("A coordinator for all of {project_name}"));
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
        options,
        now,
    );
    need.why.text = Some(
        "No coordinator owns this task. Left unanswered, the orchestrator sends it to the \
         closest match and asks you to check."
            .into(),
    );
    need.asker.coordinator = "orchestrator".into();
    need.blocked = vec![first_line(task)];
    (need, here.iter().map(|c| c.id.clone()).collect(), matched)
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
                Routed::Create(d)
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

    /// `project`'s discovery coordinator, made now if it has none.
    pub(super) fn discovery_coordinator(&self, project: &str) -> anyhow::Result<CoordinatorId> {
        use orchestrator_ui::orchestrator_core::coordinators::{discovery_draft, is_discovery_id};
        let draft = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            if let Some(c) = s
                .coordinators
                .iter()
                .find(|c| c.project == project && is_discovery_id(&c.id))
            {
                return Ok(c.id.clone());
            }
            discovery_draft(&s, project)
        };
        self.put_coordinator(draft)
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

    /// The coordinator that owns all of `project`: the one there is, else a new one.
    fn whole_project(&self, project: &str, by: ActorKind) -> anyhow::Result<CoordinatorId> {
        let (existing, draft) = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            let existing = s
                .coordinators
                .iter()
                .find(|c| c.project == project && c.scope.iter().any(|g| g == "**"))
                .map(|c| c.id.clone());
            let name = s.project(project).map_or(project, |p| p.name.as_str());
            let mut draft = CoordinatorDraft {
                project: project.into(),
                title: name.trim().to_string(),
                scope: vec!["**".into()],
                guards: Guards {
                    created_by: Some(by),
                    ..Default::default()
                },
                ..Default::default()
            };
            routing::make_unique(&s, &mut draft);
            (existing, draft)
        };
        match existing {
            Some(id) => Ok(id),
            None => self.put_coordinator(draft),
        }
    }

    /// A new coordinator for the folder the user replied with.
    fn for_folder(&self, project: &str, reply: &str) -> anyhow::Result<CoordinatorId> {
        let folders = self.folders(project);
        let mut draft = routing::draft_for_folder(project, reply, &folders).ok_or_else(|| {
            anyhow!("Reply with a folder, such as services/payments, or pick one.")
        })?;
        {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            routing::make_unique(&s, &mut draft);
        }
        self.put_coordinator(draft)
    }

    /// Starts `pending`'s worker under `coordinator`, with a note on its quest.
    fn send_held(
        &self,
        project: &str,
        pending: &Pending,
        coordinator: &str,
        verb: &str,
        note: &str,
    ) -> anyhow::Result<()> {
        self.check_guards(project, coordinator)?;
        let held = self.start_with_picks(
            project,
            coordinator,
            &Held {
                prompt: pending.prompt.clone(),
                epic: pending.epic.clone(),
                quest: pending.quest.clone(),
                picks: pending.picks.clone(),
                remote: pending.remote.clone(),
            },
            false,
        )?;
        if held {
            return Ok(());
        }
        let event = save_note(
            &self.engine(project)?.store,
            &pending.epic,
            verb,
            note,
            None,
            now(),
        );
        self.send([Event::QuestEventAdded {
            quest: pending.quest.clone(),
            event,
        }]);
        Ok(())
    }

    /// Sends a held task where the user said: a coordinator they picked, one for the
    /// whole project, or a new one for the folder they replied with.
    pub(super) fn route_answered(&self, need: &Need, answer: &NeedAnswer) -> anyhow::Result<()> {
        let project = need.asker.project.as_str();
        let pending = self
            .index()
            .routing
            .get(&need.id)
            .cloned()
            .ok_or_else(|| anyhow!("That task is gone. Send it again."))?;
        let proposed = answer
            .option
            .and_then(|i| need.options.get(i))
            .zip(pending.proposal.as_ref())
            .filter(|(o, (label, _))| *o == label)
            .map(|(_, (_, draft))| draft.clone());
        let coordinator = match answer.option {
            // The new coordinator the routing agent proposed: the user said yes.
            Some(_) if proposed.is_some() => {
                let mut draft = proposed.unwrap_or_default();
                {
                    let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
                    routing::make_unique(&s, &mut draft);
                }
                self.put_coordinator(draft)?
            }
            Some(i) if i < pending.choices.len() => pending.choices[i].clone(),
            Some(i) if i == pending.choices.len() => {
                self.whole_project(project, ActorKind::User)?
            }
            // "New coordinator for scripts/sso": the folder the task named by a word.
            Some(i)
                if need
                    .options
                    .get(i)
                    .is_some_and(|o| o.starts_with(NEW_FOR_FOLDER)) =>
            {
                let folder = need.options[i].trim_start_matches(NEW_FOR_FOLDER);
                self.for_folder(project, folder)?
            }
            _ => self.for_folder(project, answer.text.as_deref().unwrap_or_default())?,
        };
        self.send_held(
            project,
            &pending,
            &coordinator,
            "Sent to",
            &format!("{coordinator}: you picked it."),
        )?;
        self.index().routing.remove(&need.id);
        Ok(())
    }

    /// Has an agent decide where a held task goes, in the background: the coordinator it
    /// picks takes it (the Inbox asks the user to check), and a new coordinator it
    /// proposes becomes the routing item's recommended choice. Nothing when no agent can
    /// answer here.
    pub(super) fn route_by_agent(&self, project: &str, need: &str, task: &str) {
        let Some(me) = self.handle() else { return };
        let brief = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            orchestrator_ui::orchestrator_core::talk::routing_brief(&s, project, task)
        };
        let Some(command) = self.answer_command(project, None, &brief) else {
            return;
        };
        let (project, need) = (project.to_string(), need.to_string());
        std::thread::spawn(move || {
            let out = onboarding_core::process::run(
                command,
                ROUTE_TIMEOUT,
                &onboarding_core::process::Cancel::new(),
                |_| {},
            );
            let Ok(out) = out else { return };
            if !matches!(
                out.end,
                onboarding_core::process::RunEnd::Exited { code: Some(0) }
            ) {
                return;
            }
            let pick =
                orchestrator_ui::orchestrator_core::talk::routing_pick(&project, &out.stdout);
            if let Err(e) = me.agent_routed(&project, &need, pick) {
                tracing::debug!(%need, "routing agent's pick not used: {e:#}");
            }
        });
    }

    /// Acts on the routing agent's `pick` for the held task behind `need`, unless the user
    /// already answered it.
    pub(super) fn agent_routed(
        &self,
        project: &str,
        need: &str,
        pick: orchestrator_ui::orchestrator_core::talk::RoutingPick,
    ) -> anyhow::Result<()> {
        use orchestrator_ui::orchestrator_core::coordinators::{
            area, is_discovery_id, is_setup_id,
        };
        use orchestrator_ui::orchestrator_core::talk::RoutingPick;
        let item = self.need(need)?;
        if item.state != NeedState::Open {
            bail!("the user already answered it");
        }
        let mut pending = self
            .index()
            .routing
            .get(need)
            .cloned()
            .ok_or_else(|| anyhow!("it isn't held any more"))?;
        match pick {
            RoutingPick::To(id, why) => {
                let known = {
                    let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
                    s.coordinator(&id).is_some_and(|c| {
                        c.project == project && !is_discovery_id(&c.id) && !is_setup_id(&c.id)
                    })
                };
                if !known {
                    bail!("it picked {id}, which isn't a coordinator here");
                }
                if !pending.choices.contains(&id) {
                    pending.choices.insert(0, id.clone());
                }
                pending.agent_pick = Some((id, why));
                self.auto_route(&item, &pending, None, now())
            }
            RoutingPick::New(mut draft, why) => {
                {
                    let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
                    routing::make_unique(&s, &mut draft);
                    draft.validate(&s).map_err(anyhow::Error::msg)?;
                }
                let shown = Coordinator {
                    scope: draft.scope.clone(),
                    guards: draft.guards.clone(),
                    ..Default::default()
                };
                let label = format!("New coordinator: {} ({})", draft.title, area(&shown));
                let mut item = item;
                item.options.retain(|o| !o.starts_with("New coordinator: "));
                item.options.insert(0, label.clone());
                // The choices before it shift by one.
                pending.choices.insert(0, String::new());
                item.recommended = 0;
                item.why.text = Some(format!(
                    "The orchestrator's agent thinks this needs a coordinator of its own: {why}. Pick it to create it, or send it to one that's there."
                ));
                pending.proposal = Some((label, *draft));
                self.index().routing.insert(need.to_string(), pending);
                self.send([Event::NeedRaised(Box::new(item))]);
                Ok(())
            }
            RoutingPick::Unsure => Ok(()),
        }
    }

    /// Held tasks nobody routed within `after` seconds (`None`: never), and those the user
    /// left to the orchestrator: each goes where the routing agent picked, else its clear
    /// match (left to the orchestrator: its closest one), and the Inbox asks the user to
    /// check it. Nothing fits: it keeps waiting for the user.
    pub(crate) fn route_overdue(&self, now: UnixSecs, after: Option<i64>) {
        let due: Vec<(Need, Option<u32>)> = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            s.needs
                .iter()
                .filter(|n| n.id.starts_with("route:"))
                .filter_map(|n| match n.state {
                    NeedState::Delegated => Some((n.clone(), None)),
                    NeedState::Open => after
                        .filter(|a| now - n.created_at >= *a)
                        .map(|a| (n.clone(), Some((a / 60).max(1) as u32))),
                    _ => None,
                })
                .collect()
        };
        for (need, waited) in due {
            let pending = {
                let ix = self.index();
                if ix.auto_failed.contains(&need.id) {
                    continue;
                }
                match ix.routing.get(&need.id) {
                    Some(p) => p.clone(),
                    None => continue,
                }
            };
            if let Err(e) = self.auto_route(&need, &pending, waited, now) {
                self.index().auto_failed.push(need.id.clone());
                if let Ok(engine) = self.engine(&need.asker.project) {
                    let event = save_note(
                        &engine.store,
                        &pending.epic,
                        "Couldn't send it on its own",
                        &format!("{e:#} It waits for you in the Inbox."),
                        None,
                        now,
                    );
                    self.send([Event::QuestEventAdded {
                        quest: pending.quest.clone(),
                        event,
                    }]);
                }
            }
        }
    }

    fn auto_route(
        &self,
        need: &Need,
        pending: &Pending,
        waited: Option<u32>,
        now: UnixSecs,
    ) -> anyhow::Result<()> {
        let project = need.asker.project.as_str();
        // The routing agent's pick. Left to the orchestrator: else the coordinator the
        // agent proposed, else the closest match. Nobody answered in time: only a clear
        // match goes. Nothing fits: it waits for the user, rather than going to a
        // coordinator for everything.
        let first = pending.choices.iter().find(|c| !c.is_empty()).cloned();
        let (coordinator, why) = match (&pending.agent_pick, waited) {
            (Some((c, why)), _) => (
                c.clone(),
                format!("the orchestrator's agent picked it ({why})"),
            ),
            (None, None) => match (&pending.proposal, first) {
                (Some((_, draft)), _) => {
                    let mut draft = draft.clone();
                    {
                        let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
                        routing::make_unique(&s, &mut draft);
                    }
                    (
                        self.put_coordinator(draft)?,
                        "you left it to the orchestrator, and its agent proposed this coordinator"
                            .into(),
                    )
                }
                (None, Some(c)) => (
                    c,
                    "you left it to the orchestrator, and it's the closest match".into(),
                ),
                (None, None) => bail!("No coordinator fits it, so it didn't pick one."),
            },
            (None, Some(min)) => {
                let Some(c) = first.filter(|_| pending.matched) else {
                    bail!("No coordinator clearly owns it, so it didn't pick one.");
                };
                (
                    c,
                    format!("nobody picked one in {min} min, and it's the closest match"),
                )
            }
        };
        let option = pending.choices.iter().position(|c| *c == coordinator);
        self.send_held(
            project,
            pending,
            &coordinator,
            "Sent on its own",
            &format!("{coordinator}: {why}. Check it in the Inbox."),
        )?;
        let alternatives: Vec<CoordinatorId> = pending
            .choices
            .iter()
            .filter(|c| **c != coordinator && !c.is_empty())
            .cloned()
            .collect();
        let _ = self.engine(project)?.store.record_epic_event(
            &pending.epic,
            AUTO_ROUTED,
            &serde_json::json!({ "coordinator": coordinator, "alternatives": alternatives })
                .to_string(),
        );
        let held = Verify {
            pending: Pending {
                choices: alternatives,
                ..pending.clone()
            },
            coordinator: coordinator.clone(),
        };
        let verify = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            verify_need(&s, project, &held, waited, now)
        };
        {
            let mut ix = self.index();
            ix.routing.remove(&need.id);
            ix.verifying.insert(verify.id.clone(), held);
        }
        self.send([
            Event::NeedAnswered {
                need: need.id.clone(),
                answer: NeedAnswer {
                    option,
                    text: Some(format!("Sent to {coordinator} on its own")),
                    by: Actor::orchestrator(),
                    at: now,
                },
            },
            Event::NeedRaised(Box::new(verify)),
        ]);
        Ok(())
    }

    /// The user's check of where the orchestrator sent a task: kept, moved (its worker
    /// stops and one starts under the new coordinator), or stopped.
    pub(super) fn verify_answered(&self, need: &Need, answer: &NeedAnswer) -> anyhow::Result<()> {
        let project = need.asker.project.as_str();
        let v = self
            .index()
            .verifying
            .get(&need.id)
            .cloned()
            .ok_or_else(|| anyhow!("That task is gone."))?;
        let alts = v.pending.choices.len();
        let store = &self.engine(project)?.store;
        let to = match answer.option {
            Some(0) => None,
            Some(i) if i <= alts => Some(v.pending.choices[i - 1].clone()),
            Some(i) if i == alts + 1 => Some(self.whole_project(project, ActorKind::User)?),
            Some(_) => {
                self.quest_command(&v.pending.quest, QuestCommand::Cancel)?;
                let _ = store.record_epic_event(&v.pending.epic, VERIFIED, "{}");
                self.index().verifying.remove(&need.id);
                return Ok(());
            }
            None => Some(self.for_folder(project, answer.text.as_deref().unwrap_or_default())?),
        };
        match to {
            None => {
                let event = save_note(
                    store,
                    &v.pending.epic,
                    "Checked",
                    &format!("{}: you kept it there.", v.coordinator),
                    None,
                    now(),
                );
                self.send([Event::QuestEventAdded {
                    quest: v.pending.quest.clone(),
                    event,
                }]);
            }
            Some(to) if to == v.coordinator => {}
            Some(to) => {
                // Its worker under the wrong coordinator stops first.
                for w in store
                    .list_workers()?
                    .iter()
                    .filter(|w| w.epic_id == v.pending.epic && !record_status(w).is_finished())
                {
                    worker::stop(&w.task_id);
                    store.update_worker_status(&w.task_id, "terminated", false)?;
                }
                self.send_held(
                    project,
                    &v.pending,
                    &to,
                    "Moved to",
                    &format!("{to}: you said {} wasn't right.", v.coordinator),
                )?;
            }
        }
        let _ = store.record_epic_event(&v.pending.epic, VERIFIED, "{}");
        self.index().verifying.remove(&need.id);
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
