#[test]
fn a_worker_that_stops_stuck_asks_the_user_once() {
    let store = bellona_core::StateStore::open_in_memory().unwrap();
    let mut asked = HashSet::new();
    // Nothing wrong: nothing to ask.
    assert_eq!(
        ask_if_stuck(&store, "t1", "setup", "All done.", &mut asked),
        None
    );
    store
        .append_worker_timeline(&bellona_core::WorkerTimelineRecord {
            task_id: "t1".into(),
            domain: "setup".into(),
            backend: "worker".into(),
            kind: "checks_failed".into(),
            message: "Remote Codex login status still reports Not logged in.".into(),
        })
        .unwrap();
    let q = ask_if_stuck(&store, "t1", "setup", "Created sso-dev.", &mut asked).unwrap();
    assert!(q.contains("Not logged in"), "{q}");
    let gate = store.list_all_decision_gates().unwrap();
    assert_eq!(gate.len(), 1);
    assert_eq!(gate[0].options[0], "I fixed it, check again");
    // The same failure isn't asked about again.
    let mut answered = gate[0].clone();
    answered.status = "answered".into();
    answered.answer = Some("I fixed it, check again".into());
    store.upsert_decision_gate(&answered).unwrap();
    assert_eq!(
        ask_if_stuck(&store, "t1", "setup", "Checked.", &mut asked),
        None
    );
}

use super::*;

#[test]
fn a_worker_reaches_the_workers_socket_through_the_bridge_as_itself() {
    let config = worker_mcp_config(
        std::path::Path::new("/Apps/Bellona"),
        std::path::Path::new("/p/.bellona/workers.sock"),
        "task-7",
        "api",
        "fix-login",
    );
    let v: serde_json::Value = serde_json::from_str(&config).unwrap();
    let bellona = &v["mcpServers"]["bellona"];
    assert_eq!(bellona["command"], "/Apps/Bellona");
    assert_eq!(
        bellona["args"],
        serde_json::json!([
            "--mcp-bridge",
            "/p/.bellona/workers.sock",
            "--worker",
            "task-7",
            "--domain",
            "api",
            "--as",
            "Worker fix-login on api"
        ])
    );
}

#[test]
fn the_chat_says_what_waits_in_the_inbox_in_one_short_line() {
    assert_eq!(
        waiting_note("write", "tests/readme_check.sh"),
        "Waiting for your OK in the Inbox: write tests/readme_check.sh"
    );
    assert_eq!(
        waiting_note("shell", "chmod +x a.sh\nd=$(mktemp -d)"),
        "Waiting for your OK in the Inbox: shell chmod +x a.sh…"
    );
    let long = "x".repeat(100);
    assert!(waiting_note("shell", &long).ends_with(&format!("{}…", "x".repeat(80))));
}

#[test]
fn each_kind_runs_only_where_its_mode_can_hold_it() {
    use ApprovalMode::*;
    let mode = |k, m| agent_mode(k, "Agent", m);
    assert_eq!(
        mode(AgentKind::Claude, AskOnWriteShell),
        Ok(Some("default".into()))
    );
    assert_eq!(
        mode(AgentKind::Claude, ReadOnlyPlan),
        Ok(Some("plan".into()))
    );
    assert_eq!(mode(AgentKind::Acp, ScopedAutoApprove), Ok(None));
    assert_eq!(
        mode(AgentKind::Codex, AskOnWriteShell),
        Ok(Some("plan".into()))
    );
    assert_eq!(
        mode(AgentKind::Codex, ScopedAutoApprove),
        Ok(Some("acceptEdits".into()))
    );
    assert_eq!(mode(AgentKind::Cli, FullAccess), Ok(None));
    assert!(mode(AgentKind::Cli, AskOnWriteShell).is_err());
    assert!(mode(AgentKind::CodeRabbit, ScopedAutoApprove).is_err());
}

#[test]
fn full_access_workers_are_kept_off_protected_paths_as_they_work() {
    use ApprovalMode::*;
    let wt = std::path::Path::new("/wt");
    let protected = vec!["secrets/**".to_string()];
    let run = |kind, approval, protected: &[String]| {
        let mut o = AgentOptions {
            kind,
            ..AgentOptions::default()
        };
        o.permission_mode = agent_mode(kind, "Agent", approval).unwrap();
        protect(&mut o, approval, wt, protected);
        o
    };
    // Claude Code asks instead of bypassing, and the gate answers for the user.
    let claude = run(AgentKind::Claude, FullAccess, &protected);
    assert_eq!(claude.permission_mode.as_deref(), Some("default"));
    assert_eq!(claude.sandbox_profile, None);
    // Nothing protected: full access as before.
    let free = run(AgentKind::Claude, FullAccess, &[]);
    assert_eq!(free.permission_mode.as_deref(), Some("bypassPermissions"));
    // Agents that can't ask run sandboxed (on macOS).
    for kind in [AgentKind::Codex, AgentKind::Cli, AgentKind::CodeRabbit] {
        let o = run(kind, FullAccess, &protected);
        assert_eq!(o.sandbox_profile.is_some(), cfg!(target_os = "macos"));
    }
    // Below full access the agents' own modes hold them; ACP agents always ask.
    assert_eq!(
        run(AgentKind::Codex, ScopedAutoApprove, &protected).sandbox_profile,
        None
    );
    assert_eq!(
        run(AgentKind::Acp, FullAccess, &protected).sandbox_profile,
        None
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_program_on_full_access_cant_write_its_coordinators_protected_files() {
    let nested = std::process::Command::new("/usr/bin/sandbox-exec")
        .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
        .status();
    if !nested.is_ok_and(|s| s.success()) {
        eprintln!("skipped: sandbox-exec isn't available here");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let wt = dir.path().to_path_buf();
    std::fs::create_dir_all(wt.join("db")).unwrap();
    std::fs::write(wt.join("db/schema.sql"), "keep").unwrap();
    let worker = AgentWorker {
        options: AgentOptions {
            kind: AgentKind::Cli,
            name: Some("Script".into()),
            program: Some("/bin/sh".into()),
            extra_args: vec![
                "-c".into(),
                "echo ok > a.txt; echo x >> db/schema.sql; mv db/schema.sql b.sql; true".into(),
            ],
            ..AgentOptions::default()
        },
        store: wt.join("bellona.db"),
        globs: vec!["**".into()],
        protected: vec!["db/**".into()],
        mcp: None,
        remote: None,
        approval: None,
    };
    let spec = WorkerTaskSpec {
        task_id: uuid::Uuid::new_v4(),
        epic_id: "e1".into(),
        domain: "core".into(),
        worktree_path: wt.clone(),
        prompt: "Update the schema".into(),
        command_override: None,
        use_sandbox: false,
        approval: ApprovalMode::FullAccess,
    };
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (tx, mut rx) = mpsc::channel(64);
        let drain = async { while rx.recv().await.is_some() {} };
        let (result, ()) = tokio::join!(worker.run_task(spec, tx), drain);
        result.unwrap();
    });
    assert_eq!(std::fs::read_to_string(wt.join("a.txt")).unwrap(), "ok\n");
    assert_eq!(
        std::fs::read_to_string(wt.join("db/schema.sql")).unwrap(),
        "keep"
    );
    assert!(!wt.join("b.sql").exists());
}

/// An ACP agent that asks to run `cargo test`, writes what it was told to `log`, and
/// ends its turn.
const FAKE_ACP: &str = r#"
import json, sys
log = sys.argv[1]
def send(o):
    sys.stdout.write(json.dumps(o) + "\n"); sys.stdout.flush()
def read():
    line = sys.stdin.readline()
    return json.loads(line) if line else None
while True:
    m = read()
    if m is None:
        break
    method = m.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s1"}})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "id": 900, "method": "session/request_permission", "params": {
            "sessionId": "s1",
            "toolCall": {"toolCallId": "t1", "title": "Run tests", "kind": "execute", "rawInput": {"command": "cargo test"}},
            "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "reject", "name": "Reject", "kind": "reject_once"}]}})
        while True:
            r = read()
            if r is None or r.get("id") == 900:
                break
        outcome = r["result"]["outcome"]
        told = outcome.get("optionId", outcome.get("outcome"))
        open(log, "w").write(told)
        send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "told " + told}}}})
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"stopReason": "end_turn"}})
    elif "id" in m:
        send({"jsonrpc": "2.0", "id": m["id"], "result": {}})
"#;

#[test]
fn an_acp_agents_ask_waits_for_the_inbox_and_gets_its_answer() {
    use bellona_core::StateStore;
    use std::time::Duration;
    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipped: no python3 for the fake ACP agent");
        return;
    }
    let dir = std::env::temp_dir().join(format!("bellona-worker-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("fake_acp.py");
    std::fs::write(&script, FAKE_ACP).unwrap();
    let log = dir.join("told.txt");
    let worker = AgentWorker {
        options: AgentOptions {
            kind: AgentKind::Acp,
            name: Some("Fake ACP".into()),
            program: Some("python3".into()),
            extra_args: vec![script.display().to_string(), log.display().to_string()],
            ..AgentOptions::default()
        },
        store: dir.join("bellona.db"),
        globs: vec!["api/**".into()],
        protected: Vec::new(),
        mcp: None,
        remote: None,
        approval: None,
    };
    let run = |approval| {
        let spec = WorkerTaskSpec {
            task_id: uuid::Uuid::new_v4(),
            epic_id: "e1".into(),
            domain: "api".into(),
            worktree_path: dir.clone(),
            prompt: "Run the tests".into(),
            command_override: None,
            use_sandbox: false,
            approval,
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (tx, mut rx) = mpsc::channel(64);
            let task = worker.run_task(spec, tx);
            let collect = async {
                let mut events = Vec::new();
                while let Some(e) = rx.recv().await {
                    events.push(e);
                }
                events
            };
            let (result, events) = tokio::join!(task, collect);
            result.unwrap();
            events
        })
    };

    // Ask on write: the ask waits in the store until the Inbox allows it.
    let inbox = {
        let db = dir.join("bellona.db");
        std::thread::spawn(move || {
            let store = StateStore::open(&db).unwrap();
            for _ in 0..400 {
                if let Some(p) = store.list_pending_tool_approvals().unwrap().pop() {
                    assert_eq!(p.tool_kind, "shell");
                    assert_eq!(p.target, "cargo test");
                    store
                        .resolve_tool_approval(&p.approval_id, "allow_once", false)
                        .unwrap();
                    return true;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            false
        })
    };
    let events = run(ApprovalMode::AskOnWriteShell);
    assert!(inbox.join().unwrap(), "the ask reached the store");
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "allow");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, WorkerEvent::Completed { .. }))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, WorkerEvent::PtyLine(l) if l == "told allow"))
    );

    // Read-only: refused at once, nothing waits in the Inbox.
    run(ApprovalMode::ReadOnlyPlan);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "reject");
    let store = StateStore::open(dir.join("bellona.db")).unwrap();
    assert!(store.list_pending_tool_approvals().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

fn gate(
    id: &str,
    task: &str,
    question: &str,
    status: &str,
    answer: Option<&str>,
) -> DecisionGateRecord {
    DecisionGateRecord {
        gate_id: id.into(),
        task_id: task.into(),
        domain: "api".into(),
        question: question.into(),
        options: Vec::new(),
        answer: answer.map(String::from),
        answered_by: answer.map(|_| "user".into()),
        status: status.into(),
    }
}

#[test]
fn a_worker_hears_each_answer_once_after_all_its_questions_are_answered() {
    let mut told = HashSet::new();
    // Newest first, as the store lists them.
    let mut gates = vec![
        gate("g2", "t1", "Which port?", "pending", None),
        gate("g1", "t1", "Keep the old API?", "answered", Some("No")),
        gate("g0", "t2", "Someone else's", "pending", None),
    ];
    assert_eq!(answers_for(&gates, "t1", &mut told), Answers::Waiting);
    gates[0] = gate("g2", "t1", "Which port?", "answered", Some("8080"));
    let Answers::Message(message) = answers_for(&gates, "t1", &mut told) else {
        panic!("expected the answers");
    };
    let old = message.find("Keep the old API?").unwrap();
    assert!(
        old < message.find("\"Which port?\": 8080").unwrap(),
        "{message}"
    );
    assert_eq!(answers_for(&gates, "t1", &mut told), Answers::None);
    // A withdrawn question has nothing to tell.
    let gates = vec![gate("g3", "t3", "Ship it?", "cancelled", None)];
    assert_eq!(answers_for(&gates, "t3", &mut told), Answers::None);
    let gates = vec![gate("g4", "t4", "Ship it?", "answered", Some("Yes"))];
    assert_eq!(
        answers_for(&gates, "t4", &mut told),
        Answers::Message(
            "The user answered your question \"Ship it?\": Yes\n\nContinue the task with that."
                .into()
        )
    );
}

#[test]
fn a_workers_messages_reach_it_even_while_a_question_waits() {
    let mut told = HashSet::new();
    let waiting = vec![gate("g1", "t1", "Which port?", "pending", None)];
    let message = |m: Answers| match m {
        Answers::Message(m) => m,
        other => panic!("{other:?}"),
    };
    let wrote = message(follow_up(
        &waiting,
        "t1",
        &mut told,
        &["Keep it small".into()],
    ));
    assert_eq!(
        wrote,
        "The user wrote to you in Bellona:\n\nKeep it small\n\nContinue the task with that in mind."
    );
    // Answered too: both, the message first.
    let answered = vec![gate("g1", "t1", "Which port?", "answered", Some("8080"))];
    let both = message(follow_up(&answered, "t1", &mut told, &["Thanks".into()]));
    assert!(both.starts_with("The user wrote to you in Bellona:\n\nThanks\n\n"));
    assert!(both.contains("\"Which port?\": 8080"), "{both}");
    // No messages: just the answers, as before.
    assert_eq!(follow_up(&answered, "t1", &mut told, &[]), Answers::None);
}

/// An ACP agent whose first turn ends waiting on a question, and whose next message
/// (the answer) it writes to `log`.
const ASKING_ACP: &str = r#"
import json, sys
log = sys.argv[1]
turns = 0
def send(o):
    sys.stdout.write(json.dumps(o) + "\n"); sys.stdout.flush()
for line in sys.stdin:
    m = json.loads(line)
    method = m.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s1"}})
    elif method == "session/prompt":
        turns += 1
        if turns > 1:
            open(log, "w").write(m["params"]["prompt"][0]["text"])
        text = "Waiting on the port" if turns == 1 else "Done"
        send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}}})
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"stopReason": "end_turn"}})
    elif "id" in m:
        send({"jsonrpc": "2.0", "id": m["id"], "result": {}})
"#;

#[test]
fn a_worker_waits_for_the_inbox_answer_and_continues_in_the_same_session() {
    use bellona_core::StateStore;
    use std::time::Duration;
    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipped: no python3 for the fake ACP agent");
        return;
    }
    let dir = std::env::temp_dir().join(format!("bellona-ask-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("asking_acp.py");
    std::fs::write(&script, ASKING_ACP).unwrap();
    let log = dir.join("answer.txt");
    let db = dir.join("bellona.db");
    let worker = AgentWorker {
        options: AgentOptions {
            kind: AgentKind::Acp,
            name: Some("Fake ACP".into()),
            program: Some("python3".into()),
            extra_args: vec![script.display().to_string(), log.display().to_string()],
            ..AgentOptions::default()
        },
        store: db.clone(),
        globs: vec!["api/**".into()],
        protected: Vec::new(),
        mcp: None,
        remote: None,
        approval: None,
    };
    let run = |task: uuid::Uuid| {
        let spec = WorkerTaskSpec {
            task_id: task,
            epic_id: "e1".into(),
            domain: "api".into(),
            worktree_path: dir.clone(),
            prompt: "Serve the API".into(),
            command_override: None,
            use_sandbox: false,
            approval: ApprovalMode::FullAccess,
        };
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (tx, mut rx) = mpsc::channel(64);
            let task = worker.run_task(spec, tx);
            let collect = async {
                let mut events = Vec::new();
                while let Some(e) = rx.recv().await {
                    events.push(e);
                }
                events
            };
            let (result, events) = tokio::join!(task, collect);
            result.unwrap();
            events
        })
    };
    let store = StateStore::open(&db).unwrap();
    let ask = |task: uuid::Uuid, id: &str| {
        store
            .upsert_decision_gate(&gate(id, &task.to_string(), "Which port?", "pending", None))
            .unwrap();
    };

    // Answered in the Inbox: the worker's next message carries it.
    let task = uuid::Uuid::new_v4();
    ask(task, "g1");
    let inbox = {
        let db = db.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            StateStore::open(&db)
                .unwrap()
                .answer_decision_gate("g1", "8080", "user")
                .unwrap();
        })
    };
    let events = run(task);
    inbox.join().unwrap();
    let told = std::fs::read_to_string(&log).unwrap();
    assert!(told.contains("\"Which port?\": 8080"), "{told}");
    let lines: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            WorkerEvent::PtyLine(l) => Some(l.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        lines,
        [
            "Waiting on the port",
            "Continuing with the user's answer.",
            "Done"
        ]
    );
    assert!(matches!(events.last(), Some(WorkerEvent::Completed { .. })));

    // Withdrawn instead: the worker finishes without another turn.
    std::fs::remove_file(&log).unwrap();
    let task = uuid::Uuid::new_v4();
    ask(task, "g2");
    let withdraw = {
        let db = db.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            StateStore::open(&db)
                .unwrap()
                .cancel_worker_asks(&task.to_string(), true)
                .unwrap();
        })
    };
    let events = run(task);
    withdraw.join().unwrap();
    assert!(!log.exists());
    assert!(matches!(events.last(), Some(WorkerEvent::Completed { .. })));
    let _ = std::fs::remove_dir_all(dir);
}

const QUESTIONING_ACP: &str = r#"
import json, sys
log = sys.argv[1]
turns = 0
def send(o):
    sys.stdout.write(json.dumps(o) + "\n"); sys.stdout.flush()
for line in sys.stdin:
    m = json.loads(line)
    method = m.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s1"}})
    elif method == "session/prompt":
        turns += 1
        if turns > 1:
            open(log, "w").write(m["params"]["prompt"][0]["text"])
            text = "Closed"
        else:
            text = "It is already fixed on main.\n\nShould I close it or leave it open?\n\n- **Close it** now\n- Leave it open"
        send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}}})
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"stopReason": "end_turn"}})
    elif "id" in m:
        send({"jsonrpc": "2.0", "id": m["id"], "result": {}})
"#;

#[test]
fn a_closing_question_becomes_an_inbox_item_and_the_answer_continues_the_session() {
    use bellona_core::StateStore;
    use std::time::Duration;
    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipped: no python3 for the fake ACP agent");
        return;
    }
    let dir = std::env::temp_dir().join(format!("bellona-reply-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("questioning_acp.py");
    std::fs::write(&script, QUESTIONING_ACP).unwrap();
    let log = dir.join("answer.txt");
    let db = dir.join("bellona.db");
    let worker = AgentWorker {
        options: AgentOptions {
            kind: AgentKind::Acp,
            name: Some("Fake ACP".into()),
            program: Some("python3".into()),
            extra_args: vec![script.display().to_string(), log.display().to_string()],
            ..AgentOptions::default()
        },
        store: db.clone(),
        globs: vec!["api/**".into()],
        protected: Vec::new(),
        mcp: None,
        remote: None,
        approval: None,
    };
    let task = uuid::Uuid::new_v4();
    let spec = WorkerTaskSpec {
        task_id: task,
        epic_id: "e1".into(),
        domain: "api".into(),
        worktree_path: dir.clone(),
        prompt: "Check VULN-1".into(),
        command_override: None,
        use_sandbox: false,
        approval: ApprovalMode::FullAccess,
    };
    let inbox = {
        let db = db.clone();
        let task = task.to_string();
        std::thread::spawn(move || {
            for _ in 0..200 {
                std::thread::sleep(Duration::from_millis(50));
                let store = StateStore::open(&db).unwrap();
                let gates = store.list_open_decision_gates().unwrap();
                if let Some(g) = gates.iter().find(|g| g.task_id == task) {
                    store
                        .answer_decision_gate(&g.gate_id, "Close it now", "user")
                        .unwrap();
                    return Some(g.clone());
                }
            }
            None
        })
    };
    let events = tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (tx, mut rx) = mpsc::channel(64);
        let run = worker.run_task(spec, tx);
        let collect = async {
            let mut events = Vec::new();
            while let Some(e) = rx.recv().await {
                events.push(e);
            }
            events
        };
        let (result, events) = tokio::join!(run, collect);
        result.unwrap();
        events
    });
    let asked = inbox
        .join()
        .unwrap()
        .expect("the closing question reached the Inbox");
    assert!(asked.gate_id.starts_with("reply-"), "{}", asked.gate_id);
    assert_eq!(asked.question, "Should I close it or leave it open?");
    assert_eq!(asked.options, ["Close it now", "Leave it open"]);
    let told = std::fs::read_to_string(&log).unwrap();
    assert!(told.contains("Close it now"), "{told}");
    let lines: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            WorkerEvent::PtyLine(l) => Some(l.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("Asked you in the Inbox")),
        "{lines:?}"
    );
    assert_eq!(lines.last(), Some(&"Closed"));
    assert!(matches!(events.last(), Some(WorkerEvent::Completed { .. })));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_agents_own_log_is_folded_into_plain_notes() {
    let pending = r#"2026-12-22T05:22:03.260663Z WARN codex_mcp_startup: MCP server unavailable server_name="datadog_us5" reason="startup still pending; omitted from this turn""#;
    let auth = r#"2026-12-22T05:22:04.634144Z WARN codex_mcp_startup: MCP server unavailable server_name="datadog_us5" reason="authentication required; sign in to the MCP server""#;
    let fatal = "2026-12-22T05:22:04.634090Z ERROR rmcp::transport::worker: worker quit with fatal: Transport channel closed";
    assert_eq!(agent_log(pending), Some(None));
    assert_eq!(agent_log(fatal), Some(None));
    let note = agent_log(auth).unwrap().unwrap();
    assert!(
        note.starts_with("The agent skipped the datadog_us5 MCP server: authentication required"),
        "{note}"
    );
    assert_eq!(agent_log("I'll check the task history first."), None);
    assert_eq!(agent_log("2026 was a good year"), None);
}
