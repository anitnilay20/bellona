#[test]
fn processes_opening_a_new_database_at_once_all_get_in() {
    // The app and its workers' permission servers open the same file; on a first run
    // they can race to create it. None may fail with "database is locked".
    for _ in 0..20 {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("bellona.db");
        let start = std::sync::Arc::new(std::sync::Barrier::new(8));
        let opens: Vec<_> = (0..8)
            .map(|_| {
                let (db, start) = (db.clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    StateStore::open(&db).map(|_| ())
                })
            })
            .collect();
        for open in opens {
            open.join().unwrap().unwrap();
        }
        // The column migrations ignore their errors, so check none lost the race.
        let store = StateStore::open(&db).unwrap();
        assert_eq!(store.worker_prompt("none").unwrap(), None);
        let cols: Vec<String> = {
            let conn = store.conn.lock().unwrap();
            let mut q = conn
                .prepare("SELECT name FROM pragma_table_info('token_ledger')")
                .unwrap();
            q.query_map([], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        for col in ["cached_tokens", "provider", "domain"] {
            assert!(cols.iter().any(|c| c == col), "token_ledger lacks {col}");
        }
    }
}

#[test]
fn a_workers_messages_are_handed_over_once_in_order() {
    let store = StateStore::open_in_memory().unwrap();
    store.queue_worker_message("t1", "Use port 8080").unwrap();
    store.queue_worker_message("t2", "Not yours").unwrap();
    store
        .queue_worker_message("t1", "And keep the old route")
        .unwrap();
    assert_eq!(
        store.take_worker_messages("t1").unwrap(),
        ["Use port 8080", "And keep the old route"]
    );
    assert!(store.take_worker_messages("t1").unwrap().is_empty());
    assert_eq!(store.take_worker_messages("t2").unwrap(), ["Not yours"]);
}

use super::*;

#[test]
fn workers_left_waiting_by_older_builds_are_settled_on_open() {
    let dir = std::env::temp_dir().join(format!("bellona-settle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("bellona.db");
    {
        let store = StateStore::open(&path).unwrap();
        for (task, last) in [
            ("done", "completed"),
            ("died", "started"),
            ("asking", "started"),
        ] {
            store
                .upsert_worker(&WorkerRecord {
                    task_id: task.into(),
                    epic_id: "e".into(),
                    coordinator_id: "verify".into(),
                    code: task.into(),
                    title: task.into(),
                    backend: "Claude Code".into(),
                    model: "default".into(),
                    worktree_path: "/tmp/x".into(),
                    status: "waiting_approval".into(),
                    is_conflict: false,
                    additions: 0,
                    deletions: 0,
                })
                .unwrap();
            store
                .append_worker_timeline(&WorkerTimelineRecord {
                    task_id: task.into(),
                    domain: "verify".into(),
                    backend: "worker".into(),
                    kind: last.into(),
                    message: String::new(),
                })
                .unwrap();
        }
        // Still running somewhere, waiting on an ask.
        store.set_worker_owner("asking", 1, "bellona-ui").unwrap();
    }
    let store = StateStore::open(&path).unwrap();
    let status = |task: &str| {
        store
            .list_workers()
            .unwrap()
            .into_iter()
            .find(|w| w.task_id == task)
            .unwrap()
            .status
    };
    assert_eq!(status("done"), "completed");
    assert_eq!(status("died"), "failed");
    assert_eq!(status("asking"), "waiting_approval");
    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_worker_keeps_its_whole_task_through_status_changes() {
    let store = StateStore::open_in_memory().unwrap();
    let worker = |status: &str| WorkerRecord {
        task_id: "w-1".into(),
        epic_id: "e".into(),
        coordinator_id: "verify".into(),
        code: "worker-w1".into(),
        title: "Add a check that exits 0 when the fi".into(),
        backend: "Claude Code".into(),
        model: "default".into(),
        worktree_path: "/tmp/w-1".into(),
        status: status.into(),
        is_conflict: false,
        additions: 0,
        deletions: 0,
    };
    store.upsert_worker(&worker("running")).unwrap();
    assert_eq!(store.worker_prompt("w-1").unwrap(), None);
    let task = "Add a check that exits 0 when the first line of README.md is \"# demo\".";
    store.set_worker_prompt("w-1", task).unwrap();
    store.upsert_worker(&worker("completed")).unwrap();
    store.update_worker_status("w-1", "failed", false).unwrap();
    assert_eq!(store.worker_prompt("w-1").unwrap().as_deref(), Some(task));
    assert_eq!(store.worker_prompt("gone").unwrap(), None);
}

#[test]
fn sqlite_wal_epic_worker_and_ledger_roundtrip() {
    let store = StateStore::open_in_memory().unwrap();
    store
        .upsert_epic(
            "epic-1",
            "CoW Worktrees",
            "bellona/epic/cow-worktrees",
            "running",
        )
        .unwrap();
    store
        .upsert_coordinator(
            "coord-core",
            "epic-1",
            "Core Engine",
            "crates/bellona-core/**",
        )
        .unwrap();
    store
        .upsert_worker(&WorkerRecord {
            task_id: "w-1".into(),
            epic_id: "epic-1".into(),
            coordinator_id: "coord-core".into(),
            code: "worker-001".into(),
            title: "APFS clonefile".into(),
            backend: "Claude Code".into(),
            model: "claude-sonnet".into(),
            worktree_path: ".bellona/worktrees/core/w-1".into(),
            status: "running".into(),
            is_conflict: false,
            additions: 148,
            deletions: 31,
        })
        .unwrap();

    assert_eq!(store.count_workers("epic-1").unwrap(), 1);
    store
        .record_token_usage("epic-1", "w-1", "claude-sonnet", 1200, 400, 3400, 0.042)
        .unwrap();
    let (cost, saved) = store.query_epic_spend("epic-1").unwrap();
    assert!((cost - 0.042).abs() < 1e-6);
    assert_eq!(saved, 3400);

    // Budget guardrail & auto-pause check (#5)
    store
        .set_budget_policy(&BudgetPolicy {
            scope_id: "project".into(),
            limit_usd: Some(0.05),
            warn_ratio: 0.8,
            auto_pause: true,
        })
        .unwrap();
    store
        .record_turn_ledger(
            "epic-1",
            "w-1",
            "coord-core",
            "anthropic",
            "claude-sonnet",
            20_000,
            5_000,
            10_000,
            500,
            0.08,
        )
        .unwrap();
    let summary = store.query_project_spend().unwrap();
    assert!(summary.cost_usd > 0.05);
    assert_eq!(summary.cached_tokens, 10_000);

    // Daily caps count from local midnight: yesterday's spend doesn't.
    let today = store.query_project_spend_today().unwrap();
    assert_eq!(today.cost_usd, summary.cost_usd);
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE token_ledger SET created_at = datetime('now', 'localtime', \
                 'start of day', '-1 hour', 'utc')",
            [],
        )
        .unwrap();
    assert_eq!(store.query_project_spend_today().unwrap().cost_usd, 0.0);
    assert!(
        store
            .query_project_spend_today()
            .unwrap()
            .by_domain
            .is_empty()
    );
    assert_eq!(store.query_unit_spend_today("w-1").unwrap().cost_usd, 0.0);
    assert!(store.query_unit_spend("w-1").unwrap().cost_usd > 0.05);
    let paused = store.pause_running_workers_for_budget("epic-1").unwrap();
    assert_eq!(paused, vec!["w-1".to_string()]);
}
