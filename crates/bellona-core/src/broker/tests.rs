use super::*;
use std::process::Command as StdCommand;

fn init_temp_git_repo() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bellona-broker-e2e-{}", Uuid::new_v4()));
    std::fs::create_dir_all(dir.join("crates/core")).unwrap();
    std::fs::create_dir_all(dir.join("crates/ui")).unwrap();
    std::fs::write(dir.join("crates/core/lib.rs"), "pub fn core_v1() {}\n").unwrap();
    std::fs::write(dir.join("crates/ui/app.rs"), "pub fn ui_v1() {}\n").unwrap();

    let git = |args: &[&str]| {
        let out = StdCommand::new("git")
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {:?} failed", args);
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "BellonaTest"]);
    git(&["config", "user.email", "test@bellona.local"]);
    git(&["add", "."]);
    git(&["commit", "-m", "initial commit"]);
    dir
}

use crate::backends::{BackendKind, BoxFuture};

/// A backend that records each run's task, worktree and prompt, and finishes.
struct Recorder(std::sync::Mutex<Vec<(Uuid, PathBuf, String)>>);

impl WorkerBackend for Recorder {
    fn kind(&self) -> BackendKind {
        BackendKind::LocalCli
    }

    fn label(&self) -> String {
        "recorder".into()
    }

    fn run_task<'a>(
        &'a self,
        spec: WorkerTaskSpec,
        tx: mpsc::Sender<WorkerEvent>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.0
                .lock()
                .unwrap()
                .push((spec.task_id, spec.worktree_path, spec.prompt));
            let _ = tx
                .send(WorkerEvent::Started {
                    backend: BackendKind::LocalCli,
                    external_id: None,
                })
                .await;
            let _ = tx
                .send(WorkerEvent::Completed {
                    summary: "done".into(),
                })
                .await;
            Ok(())
        })
    }
}

#[tokio::test]
async fn a_finished_worker_continues_in_its_own_worktree_and_task() {
    let dir = init_temp_git_repo();
    let engine = CoreEngine::open_workspace(&dir).unwrap();
    let recorder = Arc::new(Recorder(Default::default()));
    let request = |prompt: &str| SpawnWorkerRequest {
        epic_id: Some("epic-7".into()),
        domain: "core".into(),
        domain_globs: vec!["crates/core/**".into()],
        prompt: prompt.into(),
        base_ref: "HEAD".into(),
        command_override: None,
        use_sandbox: false,
        backend: recorder.clone(),
    };
    let (tx, rx) = mpsc::channel(8);
    drop(rx);
    let first = engine
        .run_worker_in_worktree(request("Add a health check"), tx.clone())
        .await
        .unwrap();
    let task = first.task_id.to_string();
    let again = engine
        .continue_worker(&task, request("Use port 8080"), tx.clone())
        .await
        .unwrap();
    assert_eq!(again.task_id, first.task_id);
    assert_eq!(again.worktree_path, first.worktree_path);
    let runs = recorder.0.lock().unwrap().clone();
    assert_eq!(runs.len(), 2);
    assert_eq!(
        runs[1],
        (
            first.task_id,
            first.worktree_path.clone(),
            "Use port 8080".into()
        )
    );
    let record = engine
        .store
        .list_workers()
        .unwrap()
        .into_iter()
        .find(|w| w.task_id == task)
        .unwrap();
    assert_eq!(record.epic_id, "epic-7");
    assert_eq!(record.title, "Add a health check");
    assert_eq!(record.status, "completed");
    assert!(
        engine
            .store
            .list_worker_timeline(&task)
            .unwrap()
            .iter()
            .any(|e| e.message == "Continuing with your message")
    );

    // Nothing to continue in once its worktree is gone, or for a worker that isn't.
    std::fs::remove_dir_all(&first.worktree_path).unwrap();
    let gone = engine
        .continue_worker(&task, request("Again"), tx.clone())
        .await
        .unwrap_err();
    assert!(gone.to_string().contains("worktree is gone"), "{gone}");
    assert!(
        engine
            .continue_worker("no-such-task", request("Hi"), tx)
            .await
            .is_err()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_dispatched_worker_runs_its_agent_in_mode_under_its_epic() {
    use std::os::unix::fs::PermissionsExt;
    let dir = init_temp_git_repo();
    // A stand-in `claude` that records the arguments it was given.
    let bin = std::env::temp_dir().join(format!("bellona-fake-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("claude");
    let log = bin.join("args.txt");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\necho done\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    let engine = CoreEngine::open_workspace(&dir).unwrap();
    engine.set_granted_modes(HashMap::from([(
        "core".to_string(),
        ApprovalMode::ScopedAutoApprove,
    )]));
    let (tx, rx) = mpsc::channel(1);
    drop(rx);
    let outcome = engine
        .run_worker_in_worktree(
            SpawnWorkerRequest {
                epic_id: Some("epic-42".into()),
                domain: "core".into(),
                domain_globs: vec!["crates/core/**".into()],
                prompt: "Add a health check".into(),
                base_ref: "HEAD".into(),
                command_override: None,
                use_sandbox: false,
                backend: Arc::new(LocalCliBackend::new(fake.display().to_string())),
            },
            tx,
        )
        .await
        .unwrap();
    assert!(outcome.passed, "{}", outcome.summary);
    let args = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        args.lines().collect::<Vec<_>>(),
        [
            "-p",
            "--permission-mode",
            "acceptEdits",
            "Add a health check"
        ]
    );
    let record = engine
        .store
        .list_workers()
        .unwrap()
        .into_iter()
        .find(|w| w.task_id == outcome.task_id.to_string())
        .unwrap();
    assert_eq!(record.epic_id, "epic-42");
    assert_eq!(record.backend, fake.display().to_string());
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&bin);
}

#[test]
fn level_up_grants_raise_a_domain_but_never_lower_it() {
    let engine = CoreEngine::open_in_memory().unwrap();
    assert_eq!(
        engine.approval_mode("worker", "core"),
        ApprovalMode::AskOnWriteShell
    );
    engine.set_granted_modes(HashMap::from([
        ("core".to_string(), ApprovalMode::ScopedAutoApprove),
        ("web".to_string(), ApprovalMode::ReadOnlyPlan),
    ]));
    assert_eq!(
        engine.approval_mode("worker", "core"),
        ApprovalMode::ScopedAutoApprove
    );
    assert_eq!(
        engine.approval_mode("worker", "web"),
        ApprovalMode::AskOnWriteShell
    );
    assert_eq!(
        engine.approval_mode("worker", "docs"),
        ApprovalMode::AskOnWriteShell
    );
    // A raised domain's writes in scope no longer wait for approval.
    let in_scope = engine
        .check_tool_approval(
            "worker",
            "t-1",
            "core",
            &["src/**".into()],
            "write",
            "src/a.rs",
        )
        .unwrap();
    assert_eq!(in_scope, ToolCheckOutcome::Allowed);
    let elsewhere = engine
        .check_tool_approval(
            "worker",
            "t-2",
            "web",
            &["src/**".into()],
            "write",
            "src/a.rs",
        )
        .unwrap();
    assert!(matches!(elsewhere, ToolCheckOutcome::PendingPrompt(_)));
}

#[tokio::test]
async fn parallel_worktree_execution_glob_gate_and_merge_gate() {
    let repo = init_temp_git_repo();
    let engine = Arc::new(CoreEngine::open_workspace(&repo).unwrap());
    let (tx, _rx) = mpsc::channel(64);

    // Worker 1: stays within crates/core/** -> should pass and merge cleanly
    let req_ok = SpawnWorkerRequest {
        epic_id: None,
        domain: "core".into(),
        domain_globs: vec!["crates/core/**".into()],
        prompt: "update core".into(),
        base_ref: "main".into(),
        command_override: Some(vec![
            "sh".into(),
            "-c".into(),
            "echo 'pub fn core_v2() {}' >> crates/core/lib.rs".into(),
        ]),
        use_sandbox: false,
        backend: Arc::new(LocalCliBackend::new("sh")),
    };

    // Worker 2: touches crates/ui/app.rs while scoped to crates/core/** -> GlobGate violation
    let req_violation = SpawnWorkerRequest {
        epic_id: None,
        domain: "core".into(),
        domain_globs: vec!["crates/core/**".into()],
        prompt: "out of scope edit".into(),
        base_ref: "main".into(),
        command_override: Some(vec![
            "sh".into(),
            "-c".into(),
            "echo '// violation' >> crates/ui/app.rs".into(),
        ]),
        use_sandbox: false,
        backend: Arc::new(LocalCliBackend::new("sh")),
    };

    let outcomes = engine
        .dispatch_parallel_workers(vec![req_ok, req_violation], tx)
        .await;
    assert_eq!(outcomes.len(), 2);

    let mut ok_outcome = None;
    let mut vio_outcome = None;
    for res in outcomes {
        let o = res.unwrap();
        if o.glob_violations.is_empty() {
            ok_outcome = Some(o);
        } else {
            vio_outcome = Some(o);
        }
    }

    let ok_o = ok_outcome.expect("expected passing worker");
    assert!(ok_o.passed);
    assert!(
        ok_o.changed_files
            .contains(&"crates/core/lib.rs".to_string())
    );

    let vio_o = vio_outcome.expect("expected glob violation worker");
    assert!(!vio_o.passed);
    assert_eq!(vio_o.glob_violations, vec!["crates/ui/app.rs"]);

    // Merge gate on clean worker -> merges into epic branch cleanly
    let merge_res = engine
        .gate_and_merge_worker(
            &ok_o.domain,
            ok_o.task_id,
            &ok_o.worktree_path,
            &engine.active_epic_branch,
            false,
        )
        .await
        .unwrap();
    assert!(merge_res.merged);
    assert!(merge_res.conflicting_files.is_empty());

    let _ = WorktreeManager::new(&repo).remove_worktree(&vio_o.domain, vio_o.task_id);
    let _ = std::fs::remove_dir_all(&repo);
}

#[tokio::test]
async fn merge_gate_detects_real_git_conflict() {
    let repo = init_temp_git_repo();
    let engine = Arc::new(CoreEngine::open_workspace(&repo).unwrap());
    let (tx, _rx) = mpsc::channel(64);

    // Two workers modify the same line of crates/core/lib.rs differently
    let r1 = engine
        .run_worker_in_worktree(
            SpawnWorkerRequest {
                epic_id: None,
                domain: "core".into(),
                domain_globs: vec!["crates/core/**".into()],
                prompt: "edit A".into(),
                base_ref: "main".into(),
                command_override: Some(vec![
                    "sh".into(),
                    "-c".into(),
                    "echo 'pub fn core_a() {}' > crates/core/lib.rs".into(),
                ]),
                use_sandbox: false,
                backend: Arc::new(LocalCliBackend::new("sh")),
            },
            tx.clone(),
        )
        .await
        .unwrap();

    let r2 = engine
        .run_worker_in_worktree(
            SpawnWorkerRequest {
                epic_id: None,
                domain: "core".into(),
                domain_globs: vec!["crates/core/**".into()],
                prompt: "edit B".into(),
                base_ref: "main".into(),
                command_override: Some(vec![
                    "sh".into(),
                    "-c".into(),
                    "echo 'pub fn core_b() {}' > crates/core/lib.rs".into(),
                ]),
                use_sandbox: false,
                backend: Arc::new(LocalCliBackend::new("sh")),
            },
            tx,
        )
        .await
        .unwrap();

    let m1 = engine
        .gate_and_merge_worker(
            &r1.domain,
            r1.task_id,
            &r1.worktree_path,
            &engine.active_epic_branch,
            false,
        )
        .await
        .unwrap();
    assert!(m1.merged);

    let m2 = engine
        .gate_and_merge_worker(
            &r2.domain,
            r2.task_id,
            &r2.worktree_path,
            &engine.active_epic_branch,
            false,
        )
        .await
        .unwrap();
    assert!(!m2.merged);
    assert!(
        m2.conflicting_files
            .contains(&"crates/core/lib.rs".to_string())
    );

    let _ = WorktreeManager::new(&repo).remove_worktree(&r2.domain, r2.task_id);
    let _ = std::fs::remove_dir_all(&repo);
}

#[test]
fn coordinator_rules_route_to_coderabbit_and_ssh_backends_and_decision_gates_roundtrip() {
    use crate::backends::BackendKind;
    let rules = vec![
        RoutingRule {
            tag: "cloud-audit".into(),
            instruction: "Run deep security audits on CodeRabbit Cloud".into(),
            provider: "coderabbit".into(),
        },
        RoutingRule {
            tag: "gpu-bench".into(),
            instruction: "Run heavy builds over remote SSH".into(),
            provider: "ssh:dev@build-box:/srv/bellona".into(),
        },
    ];
    assert_eq!(
        resolve_backend_from_rules(&rules, "cloud-audit", "core", None).kind(),
        BackendKind::CodeRabbitCloud
    );
    assert_eq!(
        resolve_backend_from_rules(&rules, "gpu-bench", "core", None).kind(),
        BackendKind::SshRemote
    );

    let engine = CoreEngine::open_in_memory().unwrap();
    let gate = engine
        .raise_decision_gate(
            "task-42",
            "core",
            "Which serialization format?",
            vec!["JSON".into(), "MessagePack".into()],
        )
        .unwrap();
    assert_eq!(engine.store.list_open_decision_gates().unwrap().len(), 1);
    let answered = engine
        .reply_decision_gate(&gate.gate_id, "JSON", "user")
        .unwrap()
        .unwrap();
    assert_eq!(answered.answer.as_deref(), Some("JSON"));
    assert!(engine.store.list_open_decision_gates().unwrap().is_empty());
}

/// A slow git step (a big repo's checkout) runs off the async thread: on a one-thread
/// runtime, other work (an agent's tool connection, say) still goes on meanwhile.
#[test]
fn slow_git_steps_leave_the_async_thread_free() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let root = std::env::temp_dir();
    let (slow_done, other_done) = rt.block_on(async {
        let start = std::time::Instant::now();
        let slow = tokio::spawn(async move {
            git_blocking(&root, |_| {
                std::thread::sleep(std::time::Duration::from_millis(400))
            })
            .await
            .unwrap();
            start.elapsed()
        });
        let other = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            start.elapsed()
        });
        (slow.await.unwrap(), other.await.unwrap())
    });
    assert!(
        other_done < std::time::Duration::from_millis(300),
        "{other_done:?}"
    );
    assert!(slow_done >= std::time::Duration::from_millis(400));
}
