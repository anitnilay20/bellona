use super::*;
use uuid::Uuid;

fn index() -> Index {
    let mut ix = Index::default();
    ix.projects.insert(
        "p1".into(),
        ProjectRef {
            id: "p1".into(),
            name: "web".into(),
            root: PathBuf::from("/nowhere/web"),
            saved_domains: Vec::new(),
            account: Some(("acct".into(), "codex".into())),
            ..Default::default()
        },
    );
    ix.coordinators
        .insert("auth".into(), ("p1".into(), "auth".into(), "Auth".into()));
    ix.coordinators.insert(
        "billing".into(),
        ("p1".into(), "billing".into(), "Billing Service".into()),
    );
    ix
}

#[test]
fn resolves_domains_by_id_name_and_custom() {
    let ix = index();
    assert_eq!(ix.coordinator(Some("p1"), "auth").as_deref(), Some("auth"));
    assert_eq!(
        ix.coordinator(Some("p1"), "billing_service").as_deref(),
        Some("billing")
    );
    assert_eq!(
        ix.coordinator(None, &domain_key(&Domain::Custom("Auth".into())))
            .as_deref(),
        Some("auth")
    );
    assert_eq!(ix.coordinator(Some("p1"), "ios"), None);
}

#[test]
fn converts_hierarchy_events() {
    let mut ix = index();
    let task = Uuid::new_v4();
    let spawned = ix.convert(
        "p1",
        &HierarchyEvent::WorkerSpawned {
            task_id: task,
            domain: Domain::Custom("auth".into()),
            worktree_path: "/wt".into(),
            model: "gpt-5-codex".into(),
        },
        100,
    );
    let [
        Event::WorkerUpdated {
            coordinator,
            worker,
        },
    ] = spawned.as_slice()
    else {
        panic!("{spawned:?}");
    };
    assert_eq!(coordinator, "auth");
    assert_eq!(worker.agent, "codex");
    assert_eq!(worker.quest.as_deref(), Some("p1:epic-cow-worktrees"));

    let status = ix.convert(
        "p1",
        &HierarchyEvent::WorkerStatusChanged {
            task_id: task,
            status: CoreStatus::WaitingDecision,
        },
        101,
    );
    assert!(matches!(
        status.as_slice(),
        [Event::WorkerStatusChanged {
            status: WorkerStatus::WaitingDecision,
            ..
        }]
    ));

    // Its reports: progress on its card, checks on its card and in the quest's feed.
    let progress = ix.convert(
        "p1",
        &HierarchyEvent::WorkerReported {
            task_id: task,
            summary: "Token refresh wired".into(),
            passed: None,
        },
        102,
    );
    assert!(matches!(
        progress.as_slice(),
        [Event::WorkerReported { progress: Some(p), checks: None, at: 102, .. }]
            if p == "Token refresh wired"
    ));
    let checks = ix.convert(
        "p1",
        &HierarchyEvent::WorkerReported {
            task_id: task,
            summary: "cargo test: 3 failed".into(),
            passed: Some(false),
        },
        103,
    );
    let [
        Event::WorkerReported {
            progress: None,
            checks: Some(c),
            ..
        },
        Event::QuestEventAdded { quest, event },
    ] = checks.as_slice()
    else {
        panic!("{checks:?}");
    };
    assert!(!c.passed);
    assert_eq!(quest, "p1:epic-cow-worktrees");
    assert_eq!(event.verb, "Checks failed");
    assert!(event.text.ends_with("cargo test: 3 failed"));

    let gate = ix.convert(
        "p1",
        &HierarchyEvent::DecisionGateRaised {
            gate_id: "g1".into(),
            task_id: task,
            domain: "Auth".into(),
            question: "Keep the old token?".into(),
            options: vec!["Keep".into(), "Rotate".into()],
        },
        102,
    );
    let [Event::NeedRaised(need)] = gate.as_slice() else {
        panic!("{gate:?}");
    };
    assert_eq!(need.id, "gate:g1");
    assert_eq!(need.kind, NeedKind::Question);
    assert_eq!(need.coordinator, "auth");
    assert_eq!(
        need.asker.worker.as_deref(),
        Some(short(&task.to_string()).as_str())
    );

    // A dependency on a domain nobody here owns asks for access.
    let dep = ix.convert(
        "p1",
        &HierarchyEvent::DependencyRequest {
            from_task: task,
            from_domain: Domain::Custom("auth".into()),
            target_domain: Domain::Custom("mobile".into()),
            reason: "needs the login screen".into(),
        },
        103,
    );
    let [Event::NeedRaised(need)] = dep.as_slice() else {
        panic!("{dep:?}");
    };
    assert_eq!(need.kind, NeedKind::Access);
    assert!(need.question.contains("mobile"));

    // Between known coordinators it's a contract on the quest.
    let dep = ix.convert(
        "p1",
        &HierarchyEvent::DependencyRequest {
            from_task: task,
            from_domain: Domain::Custom("auth".into()),
            target_domain: Domain::Custom("billing".into()),
            reason: "invoice ids".into(),
        },
        104,
    );
    assert!(matches!(
        dep.as_slice(),
        [Event::QuestEventAdded {
            event: QuestEvent {
                kind: EventKind::Contract,
                ..
            },
            ..
        }]
    ));
}

#[test]
fn budget_merge_gate_and_usage_sources() {
    let mut ix = index();
    ix.workers
        .insert("t1".into(), ("auth".into(), "w1".into(), "p1:e1".into()));
    let budget = ix.budget(
        "p1",
        &BudgetCheckOutcome::Exceeded {
            spent_usd: 12.0,
            limit_usd: 10.0,
            paused_workers: vec!["t1".into()],
        },
        5,
    );
    let [Event::NeedRaised(need)] = budget.as_slice() else {
        panic!("{budget:?}");
    };
    assert_eq!(
        (need.kind, need.blocked.clone()),
        (NeedKind::Budget, vec!["w1".to_string()])
    );
    assert!(need.options[0].contains("$15"));

    let clean = MergeGateOutcome {
        merged: false,
        conflicting_files: Vec::new(),
        tree_oid: None,
        review_findings: Vec::new(),
    };
    // Nothing in the way and not merged: nothing for the user (no "Merge now").
    assert!(ix.merge_gate("t1", &clean, 6).is_empty());
    let conflict = MergeGateOutcome {
        conflicting_files: vec!["src/a.rs".into()],
        ..clean.clone()
    };
    let events = ix.merge_gate("t1", &conflict, 7);
    assert!(matches!(events.as_slice(), [Event::NeedRaised(n)] if n.kind == NeedKind::Conflict));
    assert_eq!(
        ix.conflicts.get("conflict:t1").map(String::as_str),
        Some("t1")
    );
    let merged = MergeGateOutcome {
        merged: true,
        ..clean
    };
    assert!(ix.merge_gate("t1", &merged, 8).iter().any(|e| matches!(
        e,
        Event::QuestEventAdded {
            event: QuestEvent {
                kind: EventKind::Merged,
                ..
            },
            ..
        }
    )));

    let account = AgentAccount {
        id: "a1".into(),
        agent: "claude".into(),
        label: "Claude Code".into(),
        window_pct: 0,
        window_hours: 5,
        resets_at: 0,
    };
    let low = usage_events(
        &account,
        &serde_json::json!({"utilization": 0.42, "resetsAt": 4000}),
        1000,
    );
    assert!(matches!(
        low.as_slice(),
        [Event::AccountUsage {
            window_pct: 42,
            resets_at: 4000,
            ..
        }]
    ));
    let high = usage_events(
        &account,
        &serde_json::json!({"status": "rejected", "resetsAt": 4_000_000_000_000u64}),
        1000,
    );
    assert!(matches!(high.as_slice(), [
            Event::AccountUsage { window_pct: 100, resets_at: 4_000_000_000, .. },
            Event::NeedRaised(n),
        ] if n.kind == NeedKind::Limit));
    assert!(usage_events(&account, &serde_json::json!({}), 1000).is_empty());
}

#[test]
fn agent_ids() {
    assert_eq!(agent_id("/opt/bin/claude"), "claude");
    assert_eq!(agent_id("agy"), "gemini");
    assert_eq!(agent_id("codex-acp"), "codex");
}

#[test]
fn dispatch_goes_to_the_coordinator_it_names() {
    let mut s = Snapshot::default();
    for (id, title, project) in [
        ("api", "API", "p1"),
        ("web", "Web app", "p1"),
        ("api-2", "API", "p2"),
    ] {
        s.coordinators.push(Coordinator {
            id: id.into(),
            title: title.into(),
            project: project.into(),
            ..Default::default()
        });
    }
    use orchestrator_ui::orchestrator_core::coordinators::{Route, route};
    let pick = |text| match route(&s, "p1", text, &[]) {
        Route::To(c, _) => Some(c.id.as_str()),
        _ => None,
    };
    assert_eq!(pick("Fix the login form in the web app"), Some("web"));
    assert_eq!(pick("web: fix the login form"), Some("web"));
    assert_eq!(pick("Add rate limits to the API"), Some("api"));
    // "rapid" isn't "api": nothing says where it goes, so the user is asked.
    assert_eq!(
        route(&s, "p1", "Make the rapid tests faster", &[]),
        Route::Ask
    );
    // A project without coordinators gets one for all of it.
    assert!(matches!(route(&s, "p3", "anything", &[]), Route::Create(_)));
}

#[test]
fn a_task_for_a_mate_needs_an_agent() {
    let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    // Not a git repository: the worktree fails before any agent runs.
    let project = ProjectRef {
        id: "p1".into(),
        name: "demo".into(),
        root: dir.clone(),
        saved_domains: vec![DiscoveredDomain {
            id: "api".into(),
            name: "API".into(),
            glob_scope: "api/**".into(),
            source: "saved".into(),
        }],
        ..Default::default()
    };
    let agent = AccountRef {
        id: "acct".into(),
        agent: "claude".into(),
        label: "Claude Code".into(),
        run: Ok(chat_ui::chat_core::AgentOptions::default()),
    };
    // With no agent for the project, neither its Mate nor a Bot can take the task.
    let (s, ix) = load(
        std::slice::from_ref(&project),
        std::slice::from_ref(&agent),
        50,
    );
    let lonely = CoreRuntime::new(
        Arc::new(RwLock::new(s)),
        ix,
        tokio::sync::mpsc::unbounded_channel().0,
        Some(Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()))),
    );
    let ask = |text: &str| DispatchRequest {
        text: text.into(),
        attachments: Vec::new(),
        source_kind: SourceKind::Text,
        picks: Default::default(),
    };
    assert!(
        lonely
            .dispatch_to("api", ask("Add rate limits to the API"))
            .unwrap_err()
            .to_string()
            .contains("default agent")
    );

    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_quest_with_nothing_to_merge_closes_itself() {
    let worker = |slug: &str, quest: &str| Worker {
        slug: slug.into(),
        agent: "claude".into(),
        model: None,
        status: WorkerStatus::Completed,
        ctx_pct: 0,
        worktree: None,
        disk_bytes: 0,
        quest: Some(quest.into()),
        last_activity_at: None,
        spend_usd: 0.0,
        progress: None,
        checks: None,
    };
    let mut s = Snapshot::default();
    s.coordinators.push(Coordinator {
        id: "web".into(),
        project: "p1".into(),
        workers: vec![
            worker("asked", "q-asked"),
            worker("changed", "q-changed"),
            worker("waiting", "q-waiting"),
        ],
        ..Default::default()
    });
    for id in ["q-asked", "q-changed", "q-waiting"] {
        let mut q = new_quest(id, "p1", id, 10);
        q.stage = Stage::Review;
        s.quests.push(q);
    }
    let unchanged: std::collections::HashSet<String> =
        ["asked", "waiting"].map(String::from).into();
    let needs = vec![access_need(
        "p1",
        "web",
        "q-waiting",
        "billing",
        "Not onboarded.",
        10,
    )];
    close_finished(&mut s, "p1", &unchanged, &needs);
    let stage = |id: &str| s.quest(id).unwrap().stage;
    // Answered and changed nothing: done.
    assert_eq!(stage("q-asked"), Stage::Closed);
    // Changes to merge, or a question for the user: still open.
    assert_eq!(stage("q-changed"), Stage::Review);
    assert_eq!(stage("q-waiting"), Stage::Review);
    let open = orchestrator_ui::orchestrator_core::recap::recap(&s, 20, 0).still_open;
    assert!(open.iter().all(|i| i.quest != "q-asked"));
    assert!(
        open.iter()
            .any(|i| i.quest == "q-changed" && i.stage == "Review")
    );
}

#[test]
fn input_picks_past_a_coordinators_rules_wait_for_a_yes() {
    let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let project = ProjectRef {
        id: "p1".into(),
        name: "demo".into(),
        root: dir.clone(),
        saved_domains: vec![DiscoveredDomain {
            id: "web".into(),
            name: "Web".into(),
            glob_scope: "web/**".into(),
            source: "saved".into(),
        }],
        account: Some(("acct".into(), "claude".into())),
        ..Default::default()
    };
    let account = |id: &str, agent: &str, label: &str| AccountRef {
        id: id.into(),
        agent: agent.into(),
        label: label.into(),
        run: Ok(chat_ui::chat_core::AgentOptions {
            name: Some(label.into()),
            ..Default::default()
        }),
    };
    let (s, ix) = load(
        &[project],
        &[
            account("acct", "claude", "Claude Code"),
            account("cx", "codex", "Codex CLI"),
        ],
        50,
    );
    let shared = Arc::new(RwLock::new(s));
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let rt = CoreRuntime::new(shared.clone(), ix, tx, None);
    let web = {
        let s = shared.read().unwrap();
        let c = s.coordinators.iter().find(|c| c.title == "Web").unwrap();
        assert!(c.autonomy < Autonomy::FullAccess);
        c.id.clone()
    };

    // Nothing picked, or less than it may do: nothing to confirm.
    assert!(rt.bypasses("p1", &web, &TaskPicks::default()).is_empty());
    let plan_only = TaskPicks {
        mode: Some(Autonomy::ReadOnlyPlan),
        ..Default::default()
    };
    assert!(rt.bypasses("p1", &web, &plan_only).is_empty());
    // More than it may do, or another agent than the one it always runs: asked.
    let full = TaskPicks {
        mode: Some(Autonomy::FullAccess),
        ..Default::default()
    };
    let past = rt.bypasses("p1", &web, &full);
    assert!(past[0].contains("you picked full access"), "{past:?}");
    let codex = TaskPicks {
        agent: Some("codex".into()),
        model: Some("gpt-5".into()),
        effort: Some("high".into()),
        ..Default::default()
    };
    assert!(rt.bypasses("p1", &web, &codex).is_empty());
    shared
        .write()
        .unwrap()
        .coordinators
        .iter_mut()
        .find(|c| c.id == web)
        .unwrap()
        .guards
        .agent = Some("claude".into());
    let past = rt.bypasses("p1", &web, &codex);
    assert!(past[0].contains("always runs claude"), "{past:?}");

    // The worker runs what was picked.
    let mut plan = rt.plan_worker("p1", &web).unwrap();
    assert_eq!(plan.options.name.as_deref(), Some("Claude Code"));
    rt.apply_picks("p1", &mut plan, &codex).unwrap();
    rt.apply_picks("p1", &mut plan, &full).unwrap();
    assert_eq!(plan.options.name.as_deref(), Some("Codex CLI"));
    assert_eq!(plan.options.model.as_deref(), Some("gpt-5"));
    assert_eq!(plan.options.effort.as_deref(), Some("high"));
    assert_eq!(plan.approval, Some(bellona_core::ApprovalMode::FullAccess));
    let gone = TaskPicks {
        agent: Some("agy".into()),
        ..Default::default()
    };
    assert!(rt.apply_picks("p1", &mut plan, &gone).is_err());

    // Past a rule: held behind an Inbox item, not started.
    let held = Held {
        prompt: "Fix the form".into(),
        epic: "e1".into(),
        quest: "p1:e1".into(),
        picks: full,
        remote: None,
    };
    assert!(rt.start_with_picks("p1", &web, &held, false).unwrap());
    assert!(rt.index().confirming.contains_key("confirm:p1:e1"));
    let need = rt.need("confirm:p1:e1").unwrap();
    assert_eq!(need.options.len(), 3);
    assert!(need.question.contains("full access"), "{}", need.question);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_task_that_names_an_ssh_machine_runs_there() {
    use bellona_core::settings::{BellonaSettings, EnvironmentEntry, EnvironmentKind};
    let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let project = ProjectRef {
        id: "p1".into(),
        name: "demo".into(),
        root: dir.clone(),
        ..Default::default()
    };
    let (s, ix) = load(&[project], &[], 50);
    let shared = Arc::new(RwLock::new(s));
    let rt = CoreRuntime::new(
        shared.clone(),
        ix,
        tokio::sync::mpsc::unbounded_channel().0,
        None,
    );
    let ssh = |name: &str, user: &str| EnvironmentEntry {
        id: Uuid::new_v4(),
        name: name.into(),
        kind: EnvironmentKind::Ssh {
            host: format!("{name}.lan"),
            user: user.into(),
            port: 22,
            identity_file: None,
        },
        icon: None,
        icon_color: None,
    };
    let mut settings = BellonaSettings {
        environments: vec![EnvironmentEntry::local_default(), ssh("devbox", "me")],
        ..Default::default()
    };
    rt.set_environments(&settings);
    assert_eq!(shared.read().unwrap().environments.len(), 2);

    settings.environments.push(ssh("gpu", ""));
    rt.set_environments(&settings);

    // A coordinator whose workers run on devbox: tasks that don't say where go there,
    // and one that names a machine goes where it says.
    use orchestrator_ui::orchestrator_core::coordinators::CoordinatorDraft;
    let id = rt
        .put_coordinator(CoordinatorDraft {
            project: "p1".into(),
            title: "SSO".into(),
            guards: Guards {
                keywords: vec!["sso".into()],
                environment: Some("DevBox".into()),
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap();
    let saved = bellona_core::ProjectConfig::load(&dir).unwrap();
    let spec = saved.coordinators.iter().find(|c| c.id == id).unwrap();
    assert_eq!(spec.environment.as_deref(), Some("devbox"));
    let r = rt
        .coordinator_place("p1", &id, "Fix the SAML login")
        .unwrap()
        .unwrap();
    assert_eq!(r.name, "devbox");
    assert_eq!(
        rt.coordinator_place("p1", &id, "Fix the SAML login on gpu")
            .unwrap(),
        None
    );
    // A machine that isn't set up: refused when saved, and explained if it goes away.
    let e = rt
        .put_coordinator(CoordinatorDraft {
            project: "p1".into(),
            title: "Mobile".into(),
            guards: Guards {
                keywords: vec!["ios".into()],
                environment: Some("phone-box".into()),
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap_err()
        .to_string();
    assert!(e.contains("no environment called phone-box"), "{e}");
    settings.environments.retain(|e| e.name != "devbox");
    rt.set_environments(&settings);
    let e = rt
        .coordinator_place("p1", &id, "Fix the SAML login")
        .unwrap_err()
        .to_string();
    assert!(e.contains("isn't in your environments any more"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_task_the_user_cancels_is_done_not_failed() {
    let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let project = ProjectRef {
        id: "p1".into(),
        name: "demo".into(),
        root: dir.clone(),
        saved_domains: vec![
            DiscoveredDomain {
                id: "api".into(),
                name: "API".into(),
                glob_scope: "api/**".into(),
                source: "saved".into(),
            },
            DiscoveredDomain {
                id: "web".into(),
                name: "Web".into(),
                glob_scope: "web/**".into(),
                source: "saved".into(),
            },
        ],
        account: Some(("acct".into(), "claude".into())),
        ..Default::default()
    };
    let agent = AccountRef {
        id: "acct".into(),
        agent: "claude".into(),
        label: "Claude Code".into(),
        run: Ok(chat_ui::chat_core::AgentOptions::default()),
    };
    let (s, ix) = load(
        std::slice::from_ref(&project),
        std::slice::from_ref(&agent),
        50,
    );
    let shared = Arc::new(RwLock::new(s));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let rt = CoreRuntime::new(shared.clone(), ix, tx, None);
    let quest = rt
        .hand_to_mate("api", "Make it faster", Default::default(), "you")
        .unwrap();
    // What the store would fold in.
    while let Ok(batch) = rx.try_recv() {
        let mut s = shared.write().unwrap();
        for e in batch {
            s.apply(e);
        }
    }
    rt.quest_command(&quest, QuestCommand::Cancel).unwrap();
    let check = |q: &Quest| {
        assert_eq!(q.side, Some(SideState::Cancelled));
        assert_eq!(
            orchestrator_ui::orchestrator_core::derive::lane(q.stage),
            orchestrator_ui::orchestrator_core::derive::Lane::Merged
        );
        assert_eq!(
            orchestrator_ui::orchestrator_core::derive::quest_side_pill(q).map(|p| p.0),
            Some("Cancelled")
        );
    };
    check(shared.read().unwrap().quest(&quest).unwrap());
    // After a restart too.
    let (s, _) = load(&[project], &[agent], 60);
    check(s.quest(&quest).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn every_project_gets_its_bellona_coordinator_once() {
    let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let project = ProjectRef {
        id: "p1".into(),
        name: "demo".into(),
        root: dir.clone(),
        ..Default::default()
    };
    let (s, ix) = load(std::slice::from_ref(&project), &[], 50);
    let shared = Arc::new(RwLock::new(s));
    let rt = CoreRuntime::new(
        shared.clone(),
        ix,
        tokio::sync::mpsc::unbounded_channel().0,
        None,
    );
    rt.keep_setup_coordinators();
    rt.keep_setup_coordinators();
    let s = shared.read().unwrap().clone();
    let setup: Vec<&Coordinator> = s
        .coordinators
        .iter()
        .filter(|c| orchestrator_ui::orchestrator_core::coordinators::is_setup_id(&c.id))
        .collect();
    assert_eq!(setup.len(), 1);
    assert_eq!(
        (setup[0].id.as_str(), setup[0].title.as_str()),
        ("setup", "Bellona")
    );
    assert!(setup[0].guards.protected.is_empty());
    // One an earlier Bellona saved with every path protected (which blocked its own
    // tools) is updated.
    shared
        .write()
        .unwrap()
        .coordinators
        .iter_mut()
        .find(|c| c.id == "setup")
        .unwrap()
        .guards
        .protected = vec!["**".into()];
    rt.keep_setup_coordinators();
    assert!(
        shared
            .read()
            .unwrap()
            .coordinator("setup")
            .unwrap()
            .guards
            .protected
            .is_empty()
    );
    // Saved, so it's there after a restart.
    let (s, _) = load(&[project], &[], 60);
    assert_eq!(s.coordinator("setup").unwrap().title, "Bellona");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_saved_level_up_raises_the_coordinator_and_its_engine() {
    use bellona_core::{ApprovalMode, ProjectRule};
    let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut project = ProjectRef {
        id: "p1".into(),
        name: "demo".into(),
        root: dir.clone(),
        saved_domains: vec![DiscoveredDomain {
            id: "api".into(),
            name: "API".into(),
            glob_scope: "api/**".into(),
            source: "saved".into(),
        }],
        ..Default::default()
    };
    project.personal.rules.push(ProjectRule {
        id: "level-api-lv2".into(),
        section: "autonomy".into(),
        sentence: "Let api work with scoped auto-approve (reached Lv 2)".into(),
        when: "coordinator = api".into(),
        then: "approval: scoped auto-approve".into(),
        enabled: true,
    });
    let (s, ix) = load(&[project], &[], 50);
    assert_eq!(
        s.coordinator("api").unwrap().autonomy,
        Autonomy::ScopedAutoApprove
    );

    let shared = Arc::new(RwLock::new(s));
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let rt = CoreRuntime::new(shared.clone(), ix, tx, None);
    let engine = rt.engine("p1").unwrap();
    assert_eq!(
        engine.approval_mode("worker", "api"),
        ApprovalMode::ScopedAutoApprove
    );
    assert_eq!(
        engine.approval_mode("worker", "API"),
        ApprovalMode::ScopedAutoApprove
    );

    // Undone: the coordinator and its workers go back to the project's mode.
    rt.drop_rule("p1", "level-api-lv2").unwrap();
    assert_eq!(
        engine.approval_mode("worker", "api"),
        ApprovalMode::AskOnWriteShell
    );
    assert_eq!(
        shared.read().unwrap().coordinator("api").unwrap().autonomy,
        Autonomy::AskOnWrite
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn loads_a_project_without_a_database() {
    let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let project = ProjectRef {
        id: "p1".into(),
        name: "demo".into(),
        root: dir.clone(),
        saved_domains: vec![DiscoveredDomain {
            id: "api".into(),
            name: "API".into(),
            glob_scope: "api/**".into(),
            source: "saved".into(),
        }],
        account: Some(("acct".into(), "claude".into())),
        ..Default::default()
    };
    let (s, ix) = load(&[project], &[], 50);
    assert_eq!(s.projects.len(), 1);
    assert!(
        s.coordinators
            .iter()
            .any(|c| c.id == "api" && c.title == "API")
    );
    assert!(ix.coordinators.contains_key("api"));
    assert!(s.needs.is_empty() && s.quests.is_empty());
    // Reading never creates the project's database.
    assert!(!dir.join(".bellona").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_newer_bot_never_takes_an_older_ones_name() {
    let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
    std::fs::create_dir_all(dir.join(".bellona")).unwrap();
    let store = StateStore::open(dir.join(".bellona").join("bellona.db")).unwrap();
    store
        .upsert_epic("e1", "Add rate limits", "bellona/epic/e1", "running")
        .unwrap();
    // Same task, no name of their own; the newer one's id sorts first.
    for task in ["b-older", "a-newer"] {
        store
            .upsert_worker(&WorkerRecord {
                task_id: task.into(),
                epic_id: "e1".into(),
                coordinator_id: "api".into(),
                code: String::new(),
                title: "Add rate limits".into(),
                backend: "claude".into(),
                model: String::new(),
                worktree_path: dir.display().to_string(),
                status: "completed".into(),
                is_conflict: false,
                additions: 0,
                deletions: 0,
            })
            .unwrap();
    }
    drop(store);
    let project = ProjectRef {
        id: "p1".into(),
        name: "demo".into(),
        root: dir.clone(),
        saved_domains: vec![DiscoveredDomain {
            id: "api".into(),
            name: "API".into(),
            glob_scope: "api/**".into(),
            source: "saved".into(),
        }],
        ..Default::default()
    };
    let (_, ix) = load(&[project], &[], 50);
    let name = |task: &str| ix.workers.get(task).map(|(_, slug, _)| slug.clone());
    assert_eq!(name("b-older").as_deref(), Some("add-rate-limits"));
    assert_eq!(name("a-newer").as_deref(), Some("add-rate-limits-2"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn loads_epics_workers_and_needs_from_the_store() {
    use bellona_core::{DecisionGateRecord, SandboxDenialRecord, ToolApprovalRecord};
    let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
    std::fs::create_dir_all(dir.join(".bellona")).unwrap();
    let store = StateStore::open(dir.join(".bellona").join("bellona.db")).unwrap();
    store
        .upsert_epic(
            "e1",
            "Add SSO login\nwith details",
            "bellona/epic/e1",
            "running",
        )
        .unwrap();
    let worker = |task: &str, status: &str, conflict: bool| WorkerRecord {
        task_id: task.into(),
        epic_id: "e1".into(),
        coordinator_id: "api".into(),
        code: format!("w-{task}"),
        title: "worker".into(),
        backend: "codex".into(),
        model: "gpt-5-codex".into(),
        // A worktree that's there: a completed worker offers its merge.
        worktree_path: dir.display().to_string(),
        status: status.into(),
        is_conflict: conflict,
        additions: 0,
        deletions: 0,
    };
    store
        .upsert_worker(&worker("t1", "waiting_decision", false))
        .unwrap();
    store
        .upsert_worker(&worker("t2", "conflict", true))
        .unwrap();
    store
        .upsert_worker(&worker("t3", "completed", false))
        .unwrap();
    // Its worktree is gone (merged or cleaned up): nothing to merge.
    store
        .upsert_worker(&WorkerRecord {
            worktree_path: dir.join("gone").display().to_string(),
            ..worker("t4", "completed", false)
        })
        .unwrap();
    store
        .upsert_decision_gate(&DecisionGateRecord {
            gate_id: "g1".into(),
            task_id: "t1".into(),
            domain: "API".into(),
            question: "Which IdP?".into(),
            options: vec!["Okta".into(), "Auth0".into()],
            answer: None,
            answered_by: None,
            status: "pending".into(),
        })
        .unwrap();
    store
        .create_tool_approval(&ToolApprovalRecord {
            approval_id: "a1".into(),
            task_id: "t1".into(),
            domain: "api".into(),
            tool_kind: "shell".into(),
            target: "npm install".into(),
            status: "pending".into(),
        })
        .unwrap();
    store
        .record_sandbox_denial(&SandboxDenialRecord {
            denial_id: "d1".into(),
            worker_id: "t1".into(),
            domain: "api".into(),
            blocked_path: "/etc/hosts".into(),
            reason: "outside scope".into(),
            kind: "write".into(),
            resolved: false,
        })
        .unwrap();
    drop(store);

    let project = ProjectRef {
        id: "p1".into(),
        name: "demo".into(),
        root: dir.clone(),
        saved_domains: vec![DiscoveredDomain {
            id: "api".into(),
            name: "API".into(),
            glob_scope: "api/**".into(),
            source: "saved".into(),
        }],
        account: None,
        ..Default::default()
    };
    let (s, ix) = load(&[project], &[], 50);
    let quest = s.quest("p1:e1").expect("the epic is a quest");
    assert_eq!(quest.title, "Add SSO login");
    assert_eq!(quest.coordinators, vec!["api".to_string()]);
    assert_eq!(
        (quest.stage, quest.side),
        (Stage::Building, Some(SideState::Conflict))
    );
    let api = s.coordinator("api").unwrap();
    assert_eq!(api.workers.len(), 4);
    assert_eq!(api.workers[0].agent, "codex");
    let mut kinds: Vec<_> = s.needs.iter().map(|n| n.kind).collect();
    kinds.sort();
    assert_eq!(
        kinds,
        vec![
            NeedKind::Conflict,
            NeedKind::Sandbox,
            NeedKind::Approval,
            NeedKind::Question
        ]
    );
    let gate = s.needs.iter().find(|n| n.id == "gate:g1").unwrap();
    assert_eq!(gate.asker.worker.as_deref(), Some("w-t1"));
    assert_eq!(gate.quest, "p1:e1");
    assert_eq!(
        ix.conflicts.get("conflict:t2").map(String::as_str),
        Some("t2")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_workers_screen_reads_its_own_history_oldest_first() {
    let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
    std::fs::create_dir_all(dir.join(".bellona")).unwrap();
    let store = StateStore::open(dir.join(".bellona").join("bellona.db")).unwrap();
    for (task, code) in [("t1", "w-t1"), ("t2", "w-t2")] {
        store
            .upsert_worker(&WorkerRecord {
                task_id: task.into(),
                epic_id: DEFAULT_EPIC.into(),
                coordinator_id: "api".into(),
                code: code.into(),
                title: "worker".into(),
                backend: "claude".into(),
                model: "default".into(),
                worktree_path: "/wt".into(),
                status: "running".into(),
                is_conflict: false,
                additions: 0,
                deletions: 0,
            })
            .unwrap();
    }
    let note = |task: &str, kind: &str, message: &str| {
        store
            .append_worker_timeline(&bellona_core::WorkerTimelineRecord {
                task_id: task.into(),
                domain: "api".into(),
                backend: "worker".into(),
                kind: kind.into(),
                message: message.into(),
            })
            .unwrap();
    };
    note("t1", "started", "Worker started");
    note("t1", "output", "Reading the routes");
    note("t2", "output", "Someone else's line");
    note("t1", "checks_failed", "cargo test: 1 failed");
    note("t1", "decision_reply", "Answered `Which port?` -> 8080");
    drop(store);
    let project = ProjectRef {
        id: "p1".into(),
        name: "demo".into(),
        root: dir.clone(),
        saved_domains: vec![DiscoveredDomain {
            id: "api".into(),
            name: "API".into(),
            glob_scope: "api/**".into(),
            source: "saved".into(),
        }],
        ..Default::default()
    };
    let (s, ix) = load(&[project], &[], 50);
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let rt = CoreRuntime::new(Arc::new(RwLock::new(s)), ix, tx, None);

    let history = rt.worker_history("api", "w-t1", 3);
    let lines: Vec<_> = history.iter().map(|l| (l.kind, l.text.as_str())).collect();
    assert_eq!(
        lines,
        [
            (WorkerLineKind::Output, "Reading the routes"),
            (WorkerLineKind::ChecksFailed, "cargo test: 1 failed"),
            (WorkerLineKind::Answer, "Answered `Which port?` -> 8080"),
        ]
    );
    assert!(history.iter().all(|l| l.at > 1_700_000_000));
    assert!(rt.worker_history("api", "w-gone", 10).is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_worker_that_stops_on_an_error_asks_the_user_through_its_coordinator() {
    let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
    let worktree = dir.join("wt");
    std::fs::create_dir_all(dir.join(".bellona")).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    let store = StateStore::open(dir.join(".bellona").join("bellona.db")).unwrap();
    store
        .upsert_epic("e1", "Make self-serve SSO", "bellona/epic/e1", "running")
        .unwrap();
    store
        .upsert_worker(&WorkerRecord {
            task_id: "t1".into(),
            epic_id: "e1".into(),
            coordinator_id: "api".into(),
            code: "w-t1".into(),
            title: "worker".into(),
            backend: "/home/me/.local/bin/codex".into(),
            model: "default".into(),
            worktree_path: worktree.to_string_lossy().into_owned(),
            status: "failed".into(),
            is_conflict: false,
            additions: 0,
            deletions: 0,
        })
        .unwrap();
    for (kind, message) in [
        ("started", "Worker started"),
        ("output", "Running on sso-dev over SSH."),
        (
            "output",
            "Error: Not logged in. Run `codex login` or set CODEX_API_KEY.",
        ),
        ("failed", "Codex stopped (exit code 1)."),
    ] {
        store
            .append_worker_timeline(&bellona_core::WorkerTimelineRecord {
                task_id: "t1".into(),
                domain: "api".into(),
                backend: "worker".into(),
                kind: kind.into(),
                message: message.into(),
            })
            .unwrap();
    }
    drop(store);
    let project = ProjectRef {
        id: "p1".into(),
        name: "demo".into(),
        root: dir.clone(),
        saved_domains: vec![DiscoveredDomain {
            id: "api".into(),
            name: "API".into(),
            glob_scope: "api/**".into(),
            source: "saved".into(),
        }],
        ..Default::default()
    };
    let (s, ix) = load(std::slice::from_ref(&project), &[], 50);
    let need = s
        .needs
        .iter()
        .find(|n| n.id == "failed:t1:1")
        .cloned()
        .expect("the failure waits in the Inbox");
    assert_eq!(need.coordinator, "api");
    assert!(
        need.question.contains("`codex` isn't signed in on sso-dev"),
        "{}",
        need.question
    );
    // Bellona can run Codex's own sign-in there: one click, approved in the browser.
    assert!(need.question.contains("Sign in there with one click"));
    assert_eq!(
        need.options,
        ["Sign in on sso-dev", "Run it on this computer", "Cancel it"]
    );
    // Cancelling ends the task, and nothing waits any more.
    let shared = Arc::new(RwLock::new(s));
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let rt = CoreRuntime::new(shared, ix, tx, None);
    rt.answer(
        &need.id,
        NeedAnswer {
            option: Some(2),
            text: None,
            by: Actor::user(),
            at: 0,
        },
        false,
    )
    .unwrap();
    let (s, _) = load(&[project], &[], 60);
    assert!(!s.needs.iter().any(|n| n.id.starts_with("failed:")));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_worker_left_by_a_quit_bellona_loads_as_stopped_without_its_ask() {
    use bellona_core::ToolApprovalRecord;
    let dir = std::env::temp_dir().join(format!("bellona-orch-{}", Uuid::new_v4()));
    std::fs::create_dir_all(dir.join(".bellona")).unwrap();
    let store = StateStore::open(dir.join(".bellona").join("bellona.db")).unwrap();
    store
        .upsert_epic("e1", "Add a health check", "bellona/epic/e1", "running")
        .unwrap();
    store
        .upsert_worker(&WorkerRecord {
            task_id: "t1".into(),
            epic_id: "e1".into(),
            coordinator_id: "api".into(),
            code: "w-t1".into(),
            title: "worker".into(),
            backend: "claude".into(),
            model: "default".into(),
            worktree_path: "/wt".into(),
            status: "waiting_approval".into(),
            is_conflict: false,
            additions: 0,
            deletions: 0,
        })
        .unwrap();
    store
        .create_tool_approval(&ToolApprovalRecord {
            approval_id: "a1".into(),
            task_id: "t1".into(),
            domain: "api".into(),
            tool_kind: "shell".into(),
            target: "cargo test".into(),
            status: "pending".into(),
        })
        .unwrap();
    // The Bellona that ran it has quit: its pid is gone.
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    let pid = gone.id();
    gone.wait().unwrap();
    store.set_worker_owner("t1", pid, "bellona-ui").unwrap();
    drop(store);

    let project = ProjectRef {
        id: "p1".into(),
        name: "demo".into(),
        root: dir.clone(),
        saved_domains: vec![DiscoveredDomain {
            id: "api".into(),
            name: "API".into(),
            glob_scope: "api/**".into(),
            source: "saved".into(),
        }],
        ..Default::default()
    };
    let (s, _) = load(&[project], &[], 50);
    let api = s.coordinator("api").unwrap();
    assert_eq!(api.workers.len(), 1);
    assert_eq!(api.workers[0].status, WorkerStatus::Failed);
    assert!(!s.needs.iter().any(|n| n.kind == NeedKind::Approval));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn usage_readings_raise_one_limit_item() {
    let mut snapshot = Snapshot::default();
    snapshot.accounts.push(AgentAccount {
        id: "a1".into(),
        agent: "claude".into(),
        label: "Claude Code".into(),
        window_pct: 0,
        window_hours: 5,
        resets_at: 0,
    });
    let shared = Arc::new(RwLock::new(snapshot));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let rt = CoreRuntime::new(shared.clone(), Index::default(), tx, None);
    let mut deliver = || {
        let events = rx.try_recv().unwrap_or_default();
        let raised = events
            .iter()
            .filter(|e| matches!(e, Event::NeedRaised(_)))
            .count();
        let mut s = shared.write().unwrap();
        events.into_iter().for_each(|e| s.apply(e));
        raised
    };
    let soon = now() + 3600;
    let high = serde_json::json!({"utilization": 0.93, "resetsAt": soon});

    rt.record_usage("a1", &serde_json::json!({"utilization": 0.5}));
    assert_eq!(deliver(), 0);
    assert_eq!(shared.read().unwrap().accounts[0].window_pct, 50);
    rt.record_usage("a1", &high);
    assert_eq!(deliver(), 1);
    // Still waiting: a second reading doesn't raise it again.
    rt.record_usage("a1", &high);
    assert_eq!(deliver(), 0);
    assert_eq!(shared.read().unwrap().accounts[0].window_pct, 93);
    // Answered "wait for the reset": quiet for the rest of this window.
    rt.answer(
        "limit:a1",
        NeedAnswer {
            option: Some(0),
            text: None,
            by: Actor::user(),
            at: now(),
        },
        false,
    )
    .unwrap();
    rt.record_usage("a1", &high);
    assert_eq!(deliver(), 0);
    // "Pause new work" pauses dispatch.
    rt.reopen("limit:a1").unwrap();
    rt.answer(
        "limit:a1",
        NeedAnswer {
            option: Some(1),
            text: None,
            by: Actor::user(),
            at: now(),
        },
        false,
    )
    .unwrap();
    assert_eq!(
        shared.read().unwrap().workspace.paused,
        Some(PauseMode::Dispatch)
    );
    // An account Bellona doesn't know is ignored.
    rt.record_usage("nobody", &high);
    assert_eq!(deliver(), 0);
}

#[test]
fn carry_over_keeps_local_state() {
    let mut prev = Snapshot::default();
    prev.workspace.paused = Some(PauseMode::Dispatch);
    prev.environments = vec![RunEnvironment {
        id: "e1".into(),
        name: "sso-dev".into(),
        kind: RunEnvironmentKind::Ssh,
    }];
    let mut need = question_need("p1", "auth", "q", "g1", None, "?", &["a".into()], 1);
    need.state = NeedState::Snoozed;
    need.snoozed_until = Some(99);
    prev.needs.push(need.clone());
    let mut answered = need.clone();
    answered.id = "gate:old".into();
    answered.state = NeedState::Answered;
    prev.needs.push(answered);
    // A question the Captain asked lives only here while it's open.
    let mut captain = question_need("p1", "", "", "g2", None, "Which machine?", &[], 1);
    captain.id = "captain:abc".into();
    prev.needs.push(captain.clone());
    // So do the Captain's changes and machines to add, waiting on the user.
    let mut crew = captain.clone();
    crew.id = "crew:abc".into();
    prev.needs.push(crew);
    let mut machine = captain;
    machine.id = "environment:abc".into();
    prev.needs.push(machine);

    let mut next = Snapshot::default();
    let mut fresh = need;
    fresh.state = NeedState::Open;
    fresh.snoozed_until = None;
    next.needs.push(fresh);
    carry_over(&prev, &mut next);
    assert_eq!(next.workspace.paused, Some(PauseMode::Dispatch));
    assert_eq!(next.environments, prev.environments);
    assert_eq!(next.needs[0].state, NeedState::Snoozed);
    assert!(next.needs.iter().any(|n| n.id == "gate:old"));
    assert!(next.needs.iter().any(|n| n.id == "captain:abc"));
    assert!(next.needs.iter().any(|n| n.id == "crew:abc"));
    assert!(next.needs.iter().any(|n| n.id == "environment:abc"));
}
