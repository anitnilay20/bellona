//! Loading a project's quests from the store and keeping them current: notes, epic
//! history, stages from workers, closing finished quests and carrying work over.

use super::*;

/// What each finished discovery worker in `pid` found, by worker: tasks already started as
/// quests are left out. No Mate is picked for them here: when the user starts them, the
/// Captain decides who takes each.
pub(super) fn discovered_tasks(
    s: &Snapshot,
    ix: &Index,
    store: &bellona_core::StateStore,
    workers: &[bellona_core::WorkerRecord],
    pid: &str,
) -> HashMap<String, Vec<orchestrator_ui::orchestrator_core::model::ProposedTask>> {
    use orchestrator_ui::orchestrator_core::{coordinators, model::ProposedTask};
    let norm = |t: &str| first_line(t).trim().to_lowercase();
    let started = |task: &str| {
        let a = norm(task);
        let head: String = a.chars().take(40).collect();
        s.quests.iter().any(|q| {
            q.projects.iter().any(|p| p == pid) && {
                let b = norm(&q.title);
                a == b || (b.chars().count() >= 40 && b.starts_with(&head))
            }
        })
    };
    let mut out = HashMap::new();
    for w in workers.iter().filter(|w| w.status == "completed") {
        let Some((c, slug, _)) = ix.workers.get(&w.task_id) else {
            continue;
        };
        if !coordinators::is_discovery_id(c) {
            continue;
        }
        let report = store
            .worker_history(&w.task_id, 400)
            .unwrap_or_default()
            .into_iter()
            .rev()
            .find(|(_, e)| e.kind == "reply")
            .map(|(_, e)| e.message)
            .unwrap_or_default();
        let tasks = orchestrator_ui::orchestrator_core::talk::discovered_tasks(&report)
            .into_iter()
            .filter(|t| !started(t))
            .map(|text| ProposedTask {
                text,
                coordinator: None,
                reason: None,
            })
            .collect();
        out.insert(slug.clone(), tasks);
    }
    out
}

pub(super) fn new_quest(id: &str, project: &str, title: &str, now: UnixSecs) -> Quest {
    Quest {
        id: id.into(),
        title: first_line(title),
        source: "Bellona".into(),
        source_kind: SourceKind::Text,
        projects: vec![project.into()],
        coordinators: Vec::new(),
        stage: Stage::Intake,
        side: None,
        paused: false,
        prs: Vec::new(),
        events: vec![QuestEvent {
            id: format!("{id}-dispatch"),
            at: now,
            kind: EventKind::Dispatch,
            verb: "Dispatched".into(),
            text: first_line(title),
            by: Actor::user(),
        }],
        spend_usd: 0.0,
        estimate_usd: None,
    }
}

pub(super) fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if line.chars().count() > 80 {
        format!("{}…", line.chars().take(79).collect::<String>())
    } else {
        line.to_string()
    }
}

pub(super) fn map_status(status: &CoreStatus) -> WorkerStatus {
    match status {
        CoreStatus::Queued => WorkerStatus::Queued,
        CoreStatus::Running => WorkerStatus::Running,
        CoreStatus::WaitingApproval => WorkerStatus::WaitingApproval,
        CoreStatus::WaitingDecision => WorkerStatus::WaitingDecision,
        CoreStatus::PausedBudget => WorkerStatus::PausedBudget,
        CoreStatus::ConflictDetected => WorkerStatus::Conflict,
        CoreStatus::Completed => WorkerStatus::Completed,
        CoreStatus::Terminated => WorkerStatus::Terminated,
        CoreStatus::Failed => WorkerStatus::Failed,
    }
}

/// A worker record's status column.
pub(super) fn record_status(w: &WorkerRecord) -> WorkerStatus {
    if w.is_conflict {
        return WorkerStatus::Conflict;
    }
    match w.status.as_str() {
        "queued" | "pending" => WorkerStatus::Queued,
        "waiting_approval" => WorkerStatus::WaitingApproval,
        "waiting_decision" => WorkerStatus::WaitingDecision,
        "paused_budget" => WorkerStatus::PausedBudget,
        "conflict" => WorkerStatus::Conflict,
        "completed" | "approved" | "rebased" | "merged" | "done" => WorkerStatus::Completed,
        "failed" => WorkerStatus::Failed,
        "terminated" | "cancelled" => WorkerStatus::Terminated,
        _ => WorkerStatus::Running,
    }
}

// ------------------------------------------------------------------------ load

/// A project's domains: its `.bellona` config, else the ones saved at onboarding, else
/// discovered from the folder.
pub(super) fn domains(project: &ProjectRef) -> Vec<DiscoveredDomain> {
    ProjectConfig::load(&project.root)
        .ok()
        .map(|c| c.domains)
        .filter(|d| !d.is_empty())
        .or_else(|| (!project.saved_domains.is_empty()).then(|| project.saved_domains.clone()))
        .unwrap_or_else(|| discover_workspace_domains(&project.root))
}

/// Saves a note on `epic`'s quest and returns it as a quest event (its id is the saved
/// row's, so a reload doesn't show it twice). `by` is the coordinator that wrote it, if
/// any.
pub(super) fn save_note(
    store: &StateStore,
    epic: &str,
    verb: &str,
    text: &str,
    by: Option<&str>,
    at: UnixSecs,
) -> QuestEvent {
    let payload = serde_json::json!({ "verb": verb, "text": text, "by": by }).to_string();
    let id = store
        .record_epic_event(epic, QUEST_NOTE, &payload)
        .map_or_else(|_| format!("note-{at}-{verb}"), |row| format!("ev-{row}"));
    note_event(id, at, verb, text, by)
}

pub(super) fn note_event(
    id: String,
    at: UnixSecs,
    verb: &str,
    text: &str,
    by: Option<&str>,
) -> QuestEvent {
    QuestEvent {
        id,
        at,
        kind: EventKind::Dispatch,
        verb: verb.into(),
        text: text.into(),
        by: by.map_or_else(Actor::orchestrator, |c| {
            Actor::new(ActorKind::Coordinator, c)
        }),
    }
}

/// `epic`'s saved notes, and the Mates it was sent to (several when they share it),
/// first first.
pub(super) fn epic_history(
    store: &StateStore,
    epic: &EpicRecord,
) -> (Vec<QuestEvent>, Vec<String>) {
    let rows = store.epic_events(&epic.epic_id).unwrap_or_default();
    let notes = rows
        .iter()
        .filter(|(_, kind, _, _)| kind == QUEST_NOTE)
        .filter_map(|(row, _, payload, at)| {
            let v: Value = serde_json::from_str(payload).ok()?;
            Some(note_event(
                format!("ev-{row}"),
                *at,
                v["verb"].as_str().unwrap_or("Note"),
                v["text"].as_str().unwrap_or(""),
                v["by"].as_str(),
            ))
        })
        .collect();
    if epic.status == "cancelled" || epic.status == CLOSED {
        return (notes, Vec::new());
    }
    let mut sent_to: Vec<String> = Vec::new();
    for mate in rows
        .iter()
        .filter(|(_, kind, _, _)| kind == ROUTED)
        .filter_map(|(_, _, payload, _)| {
            let v: Value = serde_json::from_str(payload).ok()?;
            v["coordinator"].as_str().map(String::from)
        })
    {
        if !sent_to.contains(&mate) {
            sent_to.push(mate);
        }
    }
    (notes, sent_to)
}

pub(super) fn open_store(root: &Path) -> Option<StateStore> {
    let db = root.join(".bellona").join("bellona.db");
    db.is_file().then(|| StateStore::open(&db).ok()).flatten()
}

/// Builds the snapshot for `projects` and the index to map it back.
pub(crate) fn load(
    projects: &[ProjectRef],
    accounts: &[AccountRef],
    now: UnixSecs,
) -> (Snapshot, Index) {
    let mut s = Snapshot {
        workspace: Workspace {
            id: "bellona".into(),
            name: "Bellona".into(),
            projects: projects.iter().map(|p| p.id.clone()).collect(),
            last_looked_at: now,
            ..Default::default()
        },
        accounts: accounts
            .iter()
            .map(|a| AgentAccount {
                id: a.id.clone(),
                agent: a.agent.clone(),
                label: a.label.clone(),
                window_pct: 0,
                window_hours: WINDOW_HOURS,
                resets_at: now,
            })
            .collect(),
        ..Default::default()
    };
    let mut ix = Index {
        accounts: accounts.iter().map(|a| (a.id.clone(), a.clone())).collect(),
        ..Default::default()
    };
    for project in projects {
        ix.projects.insert(project.id.clone(), project.clone());
        load_project(&mut s, &mut ix, project, now);
    }
    // The board's columns come from what the agents posted.
    orchestrator_ui::orchestrator_core::record::apply_statuses(&mut s);
    (s, ix)
}

/// Adds to `needs` what agents put in the Inbox of the project at `root`, kept across a
/// restart, and maps the changes they wait on.
fn kept_questions(ix: &mut Index, root: &Path, needs: &mut Vec<Need>) {
    let kept = super::asking::read_questions(root);
    for n in kept.needs {
        if !needs.iter().any(|m| m.id == n.id) {
            needs.push(n);
        }
    }
    let waiting = |id: &str| needs.iter().any(|n| n.id == id);
    for k in kept.crew {
        if waiting(&k.need) {
            ix.crew.insert(k.need, k.change);
        }
    }
    for k in kept.adding {
        if waiting(&k.need) {
            ix.adding.insert(k.need, k.change);
        }
    }
}

/// The SVG pieces picked in Project Onboarding, for the tabletop map: only files that are
/// there (a relative path is under the project's folder).
pub(super) fn role_icons(root: &Path, cfg: Option<&ProjectConfig>) -> RoleIcons {
    let Some(paths) = cfg.map(|c| &c.custom_svg_paths) else {
        return RoleIcons::default();
    };
    let file = |p: &Option<PathBuf>| {
        let p = p.as_ref()?;
        let p = if p.is_absolute() {
            p.clone()
        } else {
            root.join(p)
        };
        p.is_file().then_some(p)
    };
    RoleIcons {
        orchestrator: file(&paths.orchestrator),
        coordinator: file(&paths.coordinator),
        worker: file(&paths.worker),
    }
}

pub(super) fn load_project(s: &mut Snapshot, ix: &mut Index, project: &ProjectRef, now: UnixSecs) {
    let pid = project.id.as_str();
    let cfg = ProjectConfig::load(&project.root).ok();
    s.projects.push(Project {
        id: pid.into(),
        name: project.name.clone(),
        stack: String::new(),
        linked: false,
        paused: false,
        icons: role_icons(&project.root, cfg.as_ref()),
        names: cfg.as_ref().map_or_else(Default::default, |c| {
            let r = &c.roles;
            orchestrator_ui::orchestrator_core::agent::RoleWords::from_names([
                &r.orchestrator,
                &r.coordinator,
                &r.worker,
            ])
        }),
    });
    s.rules.extend(rules::project_rules(project, cfg.as_ref()));
    s.policies
        .push(rules::project_policy(project, cfg.as_ref()));
    let (account, agent) = project
        .account
        .clone()
        .unwrap_or_else(|| (String::new(), "claude".into()));
    let autonomy = autonomy(&project.root);

    // Coordinators, one per domain. Ids are the domain's own, unless another project
    // already uses it.
    let mut coordinators = Vec::new();
    for d in domains(project) {
        let mut id = if d.id.trim().is_empty() {
            norm(&d.name)
        } else {
            d.id.clone()
        };
        if ix.coordinators.contains_key(&id) {
            id = format!("{}-{id}", norm(&project.name));
        }
        ix.coordinators
            .insert(id.clone(), (pid.into(), d.id.clone(), d.name.clone()));
        // Raised by the user's own Autonomy rules, such as an accepted level-up, then
        // held to the coordinator's own cap.
        let granted = orchestrator_ui::orchestrator_core::levels::granted(&s.rules, &id)
            .map_or(autonomy, |g| g.max(autonomy));
        let spec = cfg
            .as_ref()
            .and_then(|c| c.coordinator(&d.id))
            .cloned()
            .unwrap_or_default();
        let guards = coordinators::guards_of(&spec);
        // A topic coordinator's domain has no folder.
        let mut scope: Vec<String> = Some(d.glob_scope.clone())
            .filter(|g| !g.trim().is_empty())
            .into_iter()
            .collect();
        scope.extend(spec.include.iter().filter(|g| **g != d.glob_scope).cloned());
        coordinators.push(Coordinator {
            id,
            title: d.name.clone(),
            project: pid.into(),
            scope,
            agent: guards.agent.clone().unwrap_or_else(|| agent.clone()),
            account: account.clone(),
            autonomy: guards.autonomy_cap.map_or(granted, |cap| granted.min(cap)),
            level: 1,
            memory: CoordinatorMemory {
                brief: spec.brief.clone(),
                notes: Vec::new(),
            },
            guards,
            ..Default::default()
        });
    }

    let Some(store) = open_store(&project.root) else {
        s.coordinators.extend(coordinators);
        let mut needs = Vec::new();
        kept_questions(ix, &project.root, &mut needs);
        s.needs.extend(needs);
        return;
    };
    // Workers a quit or crashed Bellona left marked as running stop counting as running.
    let _ = bellona_core::orphans::reap_orphaned_workers(&store);

    // Quests, from epics. The default epic shows only while it has workers.
    let workers = store.list_workers().unwrap_or_default();
    // Quests whose worker never started (its worktree couldn't be made, say).
    let mut unstarted = std::collections::HashSet::new();
    let mut quests: Vec<Quest> = store
        .list_epics()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.epic_id != DEFAULT_EPIC || workers.iter().any(|w| w.epic_id == e.epic_id))
        .map(|e| {
            let id = quest_id(pid, &e.epic_id);
            ix.quests
                .insert(id.clone(), (pid.into(), e.epic_id.clone()));
            let at = if e.created_at > 0 { e.created_at } else { now };
            let mut q = new_quest(&id, pid, &e.title, at);
            // Cancelled by the user: done, not failed.
            if e.status == "cancelled" {
                q.side = Some(SideState::Cancelled);
                q.stage = Stage::Closed;
            }
            if e.epic_id != DEFAULT_EPIC {
                let has_workers = workers.iter().any(|w| w.epic_id == e.epic_id);
                let (notes, sent_to) = epic_history(&store, &e);
                // Sent to a coordinator whose worker is still starting (its worktree is
                // being made): the quest shows that coordinator, building. Mates that
                // share it show from the start, workers or not.
                if !has_workers || sent_to.len() > 1 {
                    q.coordinators.extend(sent_to);
                }
                if !has_workers && notes.last().is_some_and(|n| n.verb == COULDNT_START) {
                    unstarted.insert(id.clone());
                }
                q.events.extend(notes);
                q.events.sort_by_key(|e| std::cmp::Reverse(e.at));
            }
            q
        })
        .collect();

    // Workers, under their coordinator and quest, each named after its task. Names are
    // given oldest first, so a newer one never takes an older one's, and saved once
    // given, so removing an older one doesn't renumber the newer ones.
    let mut given: HashMap<String, String> = HashMap::new();
    // The id-like names workers started with, for lines that still use them.
    let mut renamed: HashMap<String, String> = HashMap::new();
    {
        use orchestrator_ui::orchestrator_core::text::{is_generated_worker_code, worker_name};
        let mut names: std::collections::HashSet<String> = workers
            .iter()
            .filter(|w| !is_generated_worker_code(&w.code))
            .map(|w| w.code.clone())
            .collect();
        let mut unnamed: Vec<_> = workers
            .iter()
            .filter(|w| is_generated_worker_code(&w.code))
            .collect();
        let order: HashMap<String, usize> = store
            .worker_order()
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(i, id)| (id, i))
            .collect();
        unnamed.sort_by_key(|w| {
            (
                order.get(&w.task_id).copied().unwrap_or(usize::MAX),
                w.task_id.clone(),
            )
        });
        for w in unnamed {
            let base = worker_name(&w.title, w.title.chars().count() >= 72);
            let mut name = base.clone();
            let mut n = 2;
            while names.contains(&name) {
                name = format!("{base}-{n}");
                n += 1;
            }
            names.insert(name.clone());
            let old = if w.code.trim().is_empty() {
                short(&w.task_id)
            } else {
                w.code.clone()
            };
            if let Err(err) = store.set_worker_code(&w.task_id, &name) {
                tracing::warn!(%err, "Couldn't save a worker's name");
            }
            renamed.insert(old, name.clone());
            given.insert(w.task_id.clone(), name);
        }
        // Lines from before a worker had its name still use the one it started with.
        for w in workers
            .iter()
            .filter(|w| !is_generated_worker_code(&w.code))
        {
            for old in [short(&w.task_id), format!("worker-{}", short(&w.task_id))] {
                renamed.entry(old).or_insert_with(|| w.code.clone());
            }
        }
    }
    for w in &workers {
        let Some(cid) = ix.coordinator(Some(pid), &w.coordinator_id) else {
            continue;
        };
        let slug = given
            .get(&w.task_id)
            .cloned()
            .unwrap_or_else(|| w.code.clone());
        let quest = quest_id(pid, &w.epic_id);
        ix.workers.insert(
            w.task_id.clone(),
            (cid.clone(), slug.clone(), quest.clone()),
        );
        let spend = store
            .query_unit_spend(&w.task_id)
            .map_or(0.0, |u| u.cost_usd);
        if let Some(q) = quests.iter_mut().find(|q| q.id == quest) {
            q.spend_usd += spend;
            if !q.coordinators.contains(&cid) {
                q.coordinators.push(cid.clone());
            }
        }
        // What it last reported through Bellona's tools.
        let (progress, checks) = store.latest_worker_reports(&w.task_id).unwrap_or_default();
        let status = record_status(w);
        // When a finished worker last did anything, for the orchestrator's report.
        let last_activity_at = matches!(status, WorkerStatus::Completed | WorkerStatus::Failed)
            .then(|| store.worker_history(&w.task_id, 1).ok())
            .flatten()
            .and_then(|h| h.last().map(|(at, _)| *at));
        if let Some(c) = coordinators.iter_mut().find(|c| c.id == cid) {
            c.workers.push(Worker {
                slug,
                agent: if w.backend.is_empty() {
                    agent.clone()
                } else {
                    agent_id(&w.backend)
                },
                model: (!w.model.is_empty()).then(|| w.model.clone()),
                status,
                ctx_pct: 0,
                worktree: (!w.worktree_path.is_empty()).then(|| w.worktree_path.clone()),
                disk_bytes: 0,
                quest: Some(quest),
                last_activity_at,
                spend_usd: spend,
                progress,
                checks: checks.map(|(passed, summary)| Checks { passed, summary }),
            });
        }
    }
    let closed: std::collections::HashSet<String> = store
        .list_epics()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.status == CLOSED)
        .map(|e| quest_id(pid, &e.epic_id))
        .collect();
    for q in &mut quests {
        stage_from_workers(q, &coordinators);
        // Nothing is running for it: it's the user's to retry, cancel or close.
        if unstarted.contains(&q.id) {
            q.stage = Stage::Review;
            q.side = Some(SideState::Blocked);
        }
        // The user closed it: done, whatever its workers left.
        if closed.contains(&q.id) {
            q.stage = Stage::Closed;
        }
    }

    // Budget: each coordinator's share of the daily cap, from today's spend.
    let spend = store.query_project_spend_today().unwrap_or_default();
    let budget = store.get_budget_policy("project").unwrap_or_default();
    s.spend_today_usd += spend.cost_usd;
    if let Some(policy) = s.policies.iter_mut().find(|p| p.project == pid) {
        rules::with_budget(policy, &project.name, &store, spend.cost_usd);
    }
    if let Some(limit) = budget.limit_usd.filter(|l| *l > 0.0) {
        for c in &mut coordinators {
            let used = spend
                .by_domain
                .iter()
                .filter(|d| ix.coordinator(Some(pid), &d.name).as_deref() == Some(&c.id))
                .map(|d| d.cost_usd)
                .sum::<f64>();
            c.budget_pct = ((used / limit) * 100.0).round().clamp(0.0, 100.0) as u8;
        }
    }

    // Memory: the newest compaction summary is the brief.
    for c in &mut coordinators {
        let (_, domain_id, name) = ix.coordinators[&c.id].clone();
        let mut compactions = store.list_compactions(&name).unwrap_or_default();
        if compactions.is_empty() {
            compactions = store.list_compactions(&domain_id).unwrap_or_default();
        }
        if let Some(latest) = compactions.last() {
            c.memory.brief = latest.summary_markdown.clone();
        }
    }
    s.coordinators.extend(coordinators);
    s.quests.extend(quests);

    // Waiting items.
    let worker_slug = |task: &str| ix.workers.get(task).map(|(_, s, _)| s.clone());
    let quest_of = |task: &str| ix.quest_of(task, pid);
    let mut needs = Vec::new();
    for g in store.list_open_decision_gates().unwrap_or_default() {
        if let Some(c) = ix.coordinator(Some(pid), &g.domain) {
            needs.push(question_need(
                pid,
                &c,
                &quest_of(&g.task_id),
                &g.gate_id,
                worker_slug(&g.task_id),
                &g.question,
                &g.options,
                now,
            ));
        }
    }
    for a in store.list_pending_tool_approvals().unwrap_or_default() {
        if let Some(c) = ix.coordinator(Some(pid), &a.domain) {
            needs.push(approval_need(
                pid,
                &c,
                &quest_of(&a.task_id),
                &a.approval_id,
                &a.task_id,
                worker_slug(&a.task_id),
                &a.tool_kind,
                &a.target,
                now,
            ));
        }
    }
    for d in store.list_open_sandbox_denials().unwrap_or_default() {
        if let Some(c) = ix.coordinator(Some(pid), &d.domain) {
            needs.push(sandbox_need(
                pid,
                &c,
                &quest_of(&d.worker_id),
                &d.denial_id,
                &d.worker_id,
                &d.blocked_path,
                &d.reason,
                &d.kind,
                now,
            ));
        }
    }
    for w in workers.iter().filter(|w| w.is_conflict) {
        if let Some((c, slug, quest)) = ix.workers.get(&w.task_id).cloned() {
            let id = format!("conflict:{}", w.task_id);
            ix.conflicts.insert(id.clone(), w.task_id.clone());
            let mut need = conflict_need(id, pid, &c, &c, &[], quest, now);
            need.question = format!("{slug} conflicts with the epic branch");
            need.asker.worker = Some(slug);
            need.asker.detail = None;
            needs.push(need);
        }
    }
    // A worker that stopped on an error: its coordinator asks the user what to do.
    let signing = signin::all();
    let ended: std::collections::HashSet<String> = store
        .list_epics()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.status == CLOSED || e.status == "cancelled")
        .map(|e| e.epic_id)
        .collect();
    let asking: std::collections::HashSet<String> = store
        .list_open_decision_gates()
        .unwrap_or_default()
        .into_iter()
        .map(|g| g.task_id)
        .collect();
    for w in workers.iter().filter(|w| {
        w.status == "failed"
            && !w.is_conflict
            && !ended.contains(&w.epic_id)
            && !asking.contains(&w.task_id)
            && Path::new(&w.worktree_path).is_dir()
    }) {
        // Signing its agent in, at the user's word: the item follows the sign-in.
        if let Some((machine, agent, ask, progress)) =
            signing.iter().find(|(_, _, a, _)| a.task == w.task_id)
        {
            if progress.done != Some(Ok(())) {
                needs.push(signin_need(machine, agent, ask, progress, now));
            }
            continue;
        }
        if let Some((c, slug, quest)) = ix.workers.get(&w.task_id).cloned() {
            needs.push(failed_need(&store, pid, &c, &quest, w, &slug, now));
        }
    }
    kept_questions(ix, &project.root, &mut needs);
    let paused: Vec<String> = workers
        .iter()
        .filter(|w| w.status == "paused_budget")
        .map(|w| w.task_id.clone())
        .collect();
    if let (false, Some(limit)) = (paused.is_empty(), budget.limit_usd) {
        needs.extend(
            ix.budget(
                pid,
                &BudgetCheckOutcome::Exceeded {
                    spent_usd: spend.cost_usd,
                    limit_usd: limit,
                    paused_workers: paused,
                },
                now,
            )
            .into_iter()
            .filter_map(|e| match e {
                Event::NeedRaised(n) => Some(*n),
                _ => None,
            }),
        );
    }
    // Completed workers: what happens next (merge, clean up, ask) is their Mate's call.
    // A worker that changed nothing (it found the work already done) has nothing to merge:
    // the orchestrator says so in the conversation.
    let branches: HashMap<String, String> = store
        .list_epics()
        .unwrap_or_default()
        .into_iter()
        .map(|e| (e.epic_id, e.branch_name))
        .collect();
    let mut unchanged = std::collections::HashSet::new();
    for w in workers.iter().filter(|w| {
        w.status == "completed" && !w.is_conflict && std::path::Path::new(&w.worktree_path).is_dir()
    }) {
        if let Some((c, slug, _)) = ix.workers.get(&w.task_id).cloned() {
            // Discovery and read-only planning change nothing: they report, and there's
            // nothing to merge.
            if orchestrator_ui::orchestrator_core::coordinators::is_discovery_id(&c)
                || orchestrator_ui::orchestrator_core::coordinators::is_plan_id(&c)
                || Path::new(&w.worktree_path) == project.root
            {
                unchanged.insert(slug);
                continue;
            }
            let empty = branches.get(&w.epic_id).is_some_and(|base| {
                talk::has_changes(&w.task_id, Path::new(&w.worktree_path), base) == Some(false)
            });
            if empty {
                unchanged.insert(slug);
            }
        }
    }
    // Finished with nothing to merge and nothing to answer: it's done.
    close_finished(s, pid, &unchanged, &needs);
    // The conversation: what was said, and a line for each worker that finished.
    let mut said = talk::load_lines(&project.root);
    for l in &mut said {
        if let Some((_, slug)) = &mut l.worker
            && let Some(name) = renamed.get(slug.as_str())
        {
            *slug = name.clone();
        }
    }
    s.talk.extend(said);
    // Its plans: drafted, proposed, started or discarded.
    s.plans.extend(
        orchestrator_ui::orchestrator_core::plan::load_plans(&project.root)
            .into_iter()
            .map(|mut p| {
                p.project = Some(pid.to_string());
                p
            }),
    );
    // What its agents posted to the feed.
    s.feed.extend(
        orchestrator_ui::orchestrator_core::record::read_feed(&project.root)
            .into_iter()
            .map(|mut p| {
                p.project = pid.to_string();
                p
            }),
    );
    let discovered = discovered_tasks(s, ix, &store, &workers, pid);
    for l in talk::finished_lines(s, pid, &unchanged, &discovered, 0) {
        if !s.talk.iter().any(|x| x.id == l.id) {
            s.talk.push(l);
        }
    }
    s.talk.sort_by_key(|l| l.at);
    s.needs.extend(needs);
}

/// Closes `project`'s quests in review whose workers all finished without changing
/// anything (`unchanged` has their slugs) and that wait on nothing (`needs`, the open
/// items, or the snapshot's).
pub(super) fn close_finished(
    s: &mut Snapshot,
    project: &str,
    unchanged: &std::collections::HashSet<String>,
    needs: &[Need],
) {
    let done: Vec<QuestId> = s
        .quests
        .iter()
        .filter(|q| {
            q.stage == Stage::Review && q.side.is_none() && q.projects.iter().any(|p| p == project)
        })
        .filter(|q| {
            let mine: Vec<&Worker> = s
                .coordinators
                .iter()
                .flat_map(|c| &c.workers)
                .filter(|w| w.quest.as_deref() == Some(q.id.as_str()))
                .collect();
            !mine.is_empty() && mine.iter().all(|w| unchanged.contains(&w.slug))
        })
        .filter(|q| !needs.iter().chain(&s.needs).any(|n| n.quest == q.id))
        .map(|q| q.id.clone())
        .collect();
    for q in s.quests.iter_mut().filter(|q| done.contains(&q.id)) {
        q.stage = Stage::Closed;
    }
}

/// A quest's stage and side state, from its workers.
pub(super) fn stage_from_workers(q: &mut Quest, coordinators: &[Coordinator]) {
    let statuses: Vec<WorkerStatus> = coordinators
        .iter()
        .flat_map(|c| &c.workers)
        .filter(|w| w.quest.as_deref() == Some(q.id.as_str()))
        .map(|w| w.status)
        .collect();
    if matches!(q.side, Some(SideState::Failed | SideState::Cancelled)) {
        return;
    }
    q.stage = if statuses.is_empty() && q.coordinators.is_empty() {
        Stage::Planning
    } else if statuses.is_empty() {
        // A coordinator has it; its worker is starting.
        Stage::Building
    } else if statuses
        .iter()
        .all(|s| s.is_finished() || *s == WorkerStatus::Conflict)
    {
        // Every run is over (some may have failed): it's the user's to look at.
        Stage::Review
    } else {
        Stage::Building
    };
    q.side = if statuses.contains(&WorkerStatus::Conflict) {
        Some(SideState::Conflict)
    } else if statuses.iter().any(|s| s.is_waiting()) {
        Some(SideState::Needs)
    } else if statuses.contains(&WorkerStatus::PausedBudget) {
        Some(SideState::Paused)
    } else {
        None
    };
}

/// Keeps what only the Command Center knows (snoozes, delegations, answers awaiting the
/// agent, pauses, when the user last looked) across a reload of `next` from disk.
pub(crate) fn carry_over(prev: &Snapshot, next: &mut Snapshot) {
    talk::carry_talk(prev, next);
    // Plans: the newer of the two copies (one may not have reached the file yet).
    for o in &prev.plans {
        match next.plans.iter_mut().find(|n| n.id == o.id) {
            Some(n) if o.updated_at > n.updated_at => *n = o.clone(),
            Some(_) => {}
            None => next.plans.push(o.clone()),
        }
    }
    next.plans.sort_by_key(|p| p.created_at);
    // A sign-in's item says where the sign-in is now, whatever was clicked on it before.
    let fresh: Vec<String> = signin::all()
        .into_iter()
        .filter(|(_, _, a, p)| !a.need.is_empty() && p.done != Some(Ok(())))
        .map(|(_, _, a, _)| a.need)
        .collect();
    // Where workers can run comes from Bellona's settings, not the projects: a reload
    // keeps it (it used to drop to this computer alone until the settings changed).
    next.environments = prev.environments.clone();
    next.workspace.paused = prev.workspace.paused;
    next.workspace.last_looked_at = prev.workspace.last_looked_at;
    for p in &mut next.projects {
        p.paused = prev.project(&p.id).is_some_and(|o| o.paused);
    }
    for q in &mut next.quests {
        if let Some(o) = prev.quest(&q.id) {
            q.paused = o.paused;
            q.events = merge_events(&o.events, &q.events);
            if q.title.is_empty() {
                q.title = o.title.clone();
            }
        }
    }
    for a in &mut next.accounts {
        if let Some(o) = prev.account(&a.id) {
            a.window_pct = o.window_pct;
            a.resets_at = o.resets_at;
        }
    }
    for n in &mut next.needs {
        if let Some(o) = prev.needs.iter().find(|o| o.id == n.id) {
            n.created_at = o.created_at;
            n.state = o.state;
            n.snoozed_until = o.snoozed_until;
            n.answer = o.answer.clone();
            n.reminded_at = o.reminded_at;
        }
        if fresh.contains(&n.id) {
            n.state = NeedState::Open;
            n.answer = None;
        }
    }
    // Answered items stay for the Inbox's receipts; raised-only items (limit, access,
    // level-ups, the Captain's questions and changes, machines to add) stay while open.
    let raised_here = [
        format!("{}:", super::captain::KIND),
        format!("{}:", super::crew::KIND),
        "environment:".to_string(),
    ];
    let kept: Vec<Need> = prev
        .needs
        .iter()
        .filter(|o| !next.needs.iter().any(|n| n.id == o.id))
        .filter(|o| {
            o.state == NeedState::Answered
                || matches!(o.kind, NeedKind::Limit | NeedKind::Access | NeedKind::Level)
                || raised_here.iter().any(|p| o.id.starts_with(p.as_str()))
        })
        .cloned()
        .collect();
    next.needs.extend(kept);
}

pub(super) fn merge_events(prev: &[QuestEvent], next: &[QuestEvent]) -> Vec<QuestEvent> {
    let mut all: Vec<QuestEvent> = next.to_vec();
    for e in prev {
        if !all.iter().any(|n| n.id == e.id) {
            all.push(e.clone());
        }
    }
    all.sort_by_key(|e| std::cmp::Reverse(e.at));
    all
}
