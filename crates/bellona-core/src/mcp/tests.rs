use super::*;
use crate::state::StateStore;

#[test]
fn mcp_lists_tools_and_routes_dependency_request() {
    let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
    let mcp = McpServer::new(engine.clone());
    let mut rx = engine.bus.subscribe();

    let list_req = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "tools/list".into(),
        params: None,
    };
    let list_resp = mcp.handle_request(&list_req);
    let tools = list_resp.result.unwrap()["tools"]
        .as_array()
        .unwrap()
        .clone();
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    // Bellona's four, then the browser's, the IDE's and the terminal's.
    assert!(names.contains(&"bellona_heartbeat"));
    assert!(names.contains(&"navigate"));
    assert!(names.contains(&"get_diagnostics"));
    assert!(names.contains(&"run_command"));
    assert_eq!(names.iter().filter(|n| **n == "wait_for").count(), 1);

    let call_req = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(2)),
        method: "tools/call".into(),
        params: Some(json!({
            "name": "bellona_request_dependency",
            "arguments": {
                "source_domain": "bellona-ui",
                "target_domain": "bellona-core",
                "reason": "Need MergeTreePreview field"
            }
        })),
    };
    let call_resp = mcp.handle_request(&call_req);
    assert!(call_resp.error.is_none());

    let ev = rx.try_recv().unwrap();
    assert!(matches!(ev, HierarchyEvent::DependencyRequest { .. }));
}

// Keep StateStore import referenced cleanly in test module
#[allow(dead_code)]
fn _unused(_: &StateStore) {}

#[test]
fn mcp_routes_ide_tools_to_the_ide() {
    let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
    let call = |mcp: &McpServer, name: &str, args: Value| {
        let req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(7)),
            method: "tools/call".into(),
            params: Some(json!({ "name": name, "arguments": args })),
        };
        mcp.handle_request(&req).result.unwrap()
    };

    // No IDE attached: a tool error, not "Unknown tool".
    let detached = McpServer::new(engine.clone());
    let out = call(&detached, "read_file", json!({ "path": "/tmp/a.rs" }));
    assert_eq!(out["isError"], true);
    assert!(out.to_string().contains("not attached"));

    let dispatch: ide_core::agent::Dispatch = Arc::new(|command| {
        let (tx, rx) = std::sync::mpsc::channel();
        let text = match command {
            ide_core::agent::Command::ReadFile { path, .. } => format!("read {path}"),
            _ => "other".to_string(),
        };
        tx.send(ide_core::agent::ToolOutput::text(text)).unwrap();
        rx
    });
    let attached = McpServer::new(engine).with_ide_dispatch(dispatch);
    let out = call(&attached, "read_file", json!({ "path": "/tmp/a.rs" }));
    assert!(out.to_string().contains("read /tmp/a.rs"), "{out}");
    // Bad arguments come back as the IDE's own message.
    let out = call(&attached, "read_file", json!({}));
    assert_eq!(out["isError"], true);
}

#[test]
fn a_page_an_agent_opens_says_who_asked_and_why() {
    let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
    let dispatch: browser_core::agent::Dispatch = Arc::new(|command| {
        let (tx, rx) = std::sync::mpsc::channel();
        let text = match command {
            browser_core::agent::Command::NewTab { by, reason, .. } => {
                format!("{by:?} / {reason:?}")
            }
            _ => "other".to_string(),
        };
        tx.send(browser_core::agent::ToolOutput::text(text))
            .unwrap();
        rx
    });
    let mcp = McpServer::new(engine).with_browser_dispatch(dispatch);
    let line = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "new_tab", "arguments": {
            "url": "http://localhost:3000", "reason": "to check the sign-in page" } },
    })
    .to_string();
    let who = caller_name(Some("Chat"), Some("claude-code"));
    assert_eq!(who.as_deref(), Some("Chat · Claude Code"));
    let out = mcp.handle_line_from(&line, None, who.as_deref()).unwrap();
    assert!(
        out.contains(r#"Some(\"Chat · Claude Code\") / Some(\"to check the sign-in page\")"#),
        "{out}"
    );
    assert_eq!(
        read_caller_hello(&caller_hello("Chat")).as_deref(),
        Some("Chat")
    );
    assert_eq!(
        caller_name(None, Some("codex-mcp-client")).as_deref(),
        Some("Codex")
    );
}

#[test]
fn the_command_centers_tools_create_coordinators_through_the_app() {
    let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
    let listed = |mcp: &McpServer| {
        let req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "tools/list".into(),
            params: None,
        };
        mcp.handle_request(&req).result.unwrap().to_string()
    };
    // Not attached: not listed.
    assert!(!listed(&McpServer::new(engine.clone())).contains("create_coordinator"));

    let dispatch: orchestrator_core::agent::Dispatch = Arc::new(|command| {
        let (tx, rx) = std::sync::mpsc::channel();
        let text = match command {
            orchestrator_core::agent::Command::CreateCoordinator(d) => {
                format!("created {} for {}", d.title, d.scope.join(", "))
            }
            _ => "other".to_string(),
        };
        tx.send(orchestrator_core::agent::ToolOutput::text(text))
            .unwrap();
        rx
    });
    let mcp = McpServer::new(engine).with_orchestrator_dispatch(dispatch);
    assert!(listed(&mcp).contains("create_mate"));
    let req = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(2)),
        method: "tools/call".into(),
        params: Some(json!({ "name": "create_coordinator", "arguments": {
            "name": "payments", "folders": ["services/payments/**"],
        }})),
    };
    let out = mcp.handle_request(&req).result.unwrap();
    assert!(
        out.to_string()
            .contains("created payments for services/payments/**"),
        "{out}"
    );
}

#[test]
fn read_only_callers_and_setup_workers_get_their_own_tools() {
    let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
    let dispatch = || -> orchestrator_core::agent::Dispatch {
        Arc::new(|command| {
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(orchestrator_core::agent::ToolOutput::text(format!(
                "ran {command:?}"
            )))
            .unwrap();
            rx
        })
    };
    let line = |id: u32, method: &str, params: Value| {
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
    };
    let mcp = McpServer::new(engine.clone()).with_orchestrator_dispatch(dispatch());
    assert!(is_read_only_hello(&read_only_hello()));

    // Read only: only the Command Center's read tools are listed or run.
    let list = mcp
        .handle_line_read_only(&line(1, "tools/list", json!({})), None)
        .unwrap();
    assert!(list.contains("list_mates") && list.contains("list_needs"));
    assert!(!list.contains("create_mate") && !list.contains("bellona_heartbeat"));
    let call = |name: &str| {
        mcp.handle_line_read_only(
            &line(2, "tools/call", json!({ "name": name, "arguments": {} })),
            None,
        )
        .unwrap()
    };
    assert!(call("list_environments").contains("ran ListEnvironments"));
    let refused = call("create_coordinator");
    assert!(
        refused.contains("only reads") && !refused.contains("ran "),
        "{refused}"
    );
    let init = mcp
        .handle_line_read_only(&line(3, "initialize", json!({})), None)
        .unwrap();
    assert!(init.contains("read only"));

    // Workers: the setup coordinator's may change Bellona's setup; others may not.
    let workers = McpServer::new(engine)
        .with_orchestrator_dispatch(dispatch())
        .for_workers();
    let scope = |domain: &str| WorkerScope {
        task_id: "t1".into(),
        domain: domain.into(),
    };
    let tools = |domain: &str| {
        workers
            .handle_line_as(&line(4, "tools/list", json!({})), Some(&scope(domain)))
            .unwrap()
    };
    assert!(tools("setup").contains("add_environment"));
    assert!(!tools("web").contains("add_environment"));
    let add = |domain: &str| {
        workers
            .handle_line_as(
                &line(
                    5,
                    "tools/call",
                    json!({ "name": "add_environment", "arguments": {
                        "name": "sso-box", "host": "sso.lan",
                    }}),
                ),
                Some(&scope(domain)),
            )
            .unwrap()
    };
    assert!(add("setup").contains("ran AddEnvironment"));
    assert!(add("web").contains("isn't available to workers"));
}

#[test]
fn bellonas_own_agents_get_their_roles_tools_and_are_named_by_the_connection() {
    use orchestrator_core::agent::{Caller, Role};
    let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
    let dispatch = || -> orchestrator_core::agent::Dispatch {
        Arc::new(|command| {
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(orchestrator_core::agent::ToolOutput::text(format!(
                "ran {command:?}"
            )))
            .unwrap();
            rx
        })
    };
    let line = |id: u32, method: &str, params: Value| {
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
    };

    // The hello names the role; a worker can't claim one here, and a coordinator must say
    // which it is.
    let mate = Caller::coordinator("sso");
    assert_eq!(read_role_hello(&role_hello(&mate)), Some(mate.clone()));
    assert_eq!(
        read_role_hello(&role_hello(&Caller::worker("sso", "T1"))),
        None
    );
    let nameless = Caller {
        role: Role::Coordinator,
        ..Default::default()
    };
    assert_eq!(read_role_hello(&role_hello(&nameless)), None);

    let mcp = McpServer::new(engine.clone()).with_orchestrator_dispatch(dispatch());
    let list = |who: &Caller| {
        mcp.handle_line_role(&line(1, "tools/list", json!({})), who, None)
            .unwrap()
    };
    let captain = Caller::orchestrator(Some("acme".into()));
    let captains = list(&captain);
    assert!(captains.contains("create_mate") && captains.contains("post_feed"));
    assert!(!captains.contains("run_command") && !captains.contains("bellona_heartbeat"));
    let mates = list(&mate);
    assert!(mates.contains("get_settings") && mates.contains("remember"));
    assert!(!mates.contains("create_mate"));

    // Who is calling comes from the connection, whatever the arguments say.
    let call = |who: &Caller, name: &str, args: Value| {
        mcp.handle_line_role(
            &line(2, "tools/call", json!({ "name": name, "arguments": args })),
            who,
            None,
        )
        .unwrap()
    };
    let settings = call(&mate, "get_settings", json!({ "role": "orchestrator" }));
    assert!(
        settings.contains("role: Coordinator")
            && settings.contains(r#"coordinator: Some(\"sso\")"#),
        "{settings}"
    );
    let refused = call(&mate, "create_coordinator", json!({ "name": "x" }));
    assert!(refused.contains("isn't one of your tools") && !refused.contains("ran "));
    let init = mcp
        .handle_line_role(&line(3, "initialize", json!({})), &mate, None)
        .unwrap();
    assert!(
        init.contains("get_settings") && init.contains("bellona-mate"),
        "{init}"
    );

    // The user's own agents don't see the role tools.
    let full = mcp.handle_line(&line(4, "tools/list", json!({}))).unwrap();
    assert!(!full.contains("post_feed") && !full.contains("get_settings"));

    // Workers read their own settings, named by their bridge.
    let workers = McpServer::new(engine)
        .with_orchestrator_dispatch(dispatch())
        .for_workers();
    let scope = WorkerScope {
        task_id: "T1".into(),
        domain: "web".into(),
    };
    let tools = workers
        .handle_line_as(&line(5, "tools/list", json!({})), Some(&scope))
        .unwrap();
    assert!(tools.contains("get_settings") && !tools.contains("post_feed"));
    let mine = workers
        .handle_line_as(
            &line(
                6,
                "tools/call",
                json!({ "name": "get_settings", "arguments": {} }),
            ),
            Some(&scope),
        )
        .unwrap();
    assert!(
        mine.contains("role: Worker") && mine.contains(r#"task: Some(\"T1\")"#),
        "{mine}"
    );
}

#[tokio::test]
async fn a_workers_socket_scopes_each_worker_to_its_own_tools() {
    let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
    let browser: browser_core::agent::Dispatch = Arc::new(|command| {
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = tx.send(browser_core::agent::ToolOutput::text(format!(
            "{command:?}"
        )));
        rx
    });
    let mcp = Arc::new(
        McpServer::new(engine.clone())
            .for_workers()
            .with_browser_dispatch(browser)
            .with_instructions("Browser guide."),
    );
    let sock = PathBuf::from(format!(
        "/tmp/bln-wk-{}.sock",
        &Uuid::new_v4().to_string()[..8]
    ));
    let _handle = mcp.serve_unix_socket(&sock).unwrap();

    let stream = UnixStream::connect(&sock).await.unwrap();
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    let mut ask = async |body: Value| {
        writer.write_all(body.to_string().as_bytes()).await.unwrap();
        writer.write_all(b"\n").await.unwrap();
        writer.flush().await.unwrap();
        if body.get("id").is_none() {
            return Value::Null;
        }
        serde_json::from_str::<Value>(&lines.next_line().await.unwrap().unwrap()).unwrap()
    };
    // What the worker's bridge sends first.
    let scope = WorkerScope {
        task_id: "task-7".into(),
        domain: "api".into(),
    };
    let hello: Value = serde_json::from_str(&worker_hello(&scope)).unwrap();
    ask(hello).await;

    let init = ask(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}})).await;
    let text = init["result"]["instructions"].as_str().unwrap();
    assert!(text.contains("task task-7 in the api area"), "{text}");
    assert!(text.ends_with("Browser guide."));

    let list = ask(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).await;
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"bellona_heartbeat") && names.contains(&"read_page"));
    // Not the user's IDE or terminal, nor the coordinators' contract tools.
    for gone in [
        "edit_file",
        "write_file",
        "run_command",
        "bellona_approve_contract",
    ] {
        assert!(!names.contains(&gone), "{gone} is listed");
    }
    let heartbeat = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "bellona_heartbeat")
        .unwrap();
    assert_eq!(heartbeat["inputSchema"]["required"], json!(["summary"]));

    // Its task is filled in, whatever it says.
    let out = ask(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
            "name":"bellona_heartbeat","arguments":{"task_id":"someone-else","summary":"tests pass"}}}))
        .await;
    assert!(
        out.to_string().contains("Heartbeat recorded for task-7"),
        "{out}"
    );
    let out = ask(
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{
            "name":"navigate","arguments":{"url":"localhost:3000"}}}),
    )
    .await;
    assert!(out.to_string().contains("Navigate"), "{out}");
    let out = ask(
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{
            "name":"write_file","arguments":{"path":"/x","content":""}}}),
    )
    .await;
    assert_eq!(out["result"]["isError"], true);
    assert!(out.to_string().contains("isn't available to workers"));

    // Its question waits in the Inbox, and it's told to end its turn for the answer.
    let out = ask(json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{
            "name":"bellona_ask_decision","arguments":{"question":"Which port?","options":["3000","8080"]}}}))
        .await;
    assert!(out.to_string().contains("End your turn now"), "{out}");
    let gates = engine.store.list_open_decision_gates().unwrap();
    assert_eq!(gates.len(), 1);
    assert_eq!(
        (gates[0].task_id.as_str(), gates[0].domain.as_str()),
        ("task-7", "api")
    );
    assert_eq!(gates[0].options, vec!["3000", "8080"]);
}

#[test]
fn a_workers_reports_land_on_its_own_task_and_reach_the_command_center() {
    use crate::state::WorkerRecord;
    let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
    let task = Uuid::new_v4().to_string();
    engine
        .store
        .upsert_worker(&WorkerRecord {
            task_id: task.clone(),
            epic_id: "epic-login".into(),
            coordinator_id: "web".into(),
            code: "worker-1".into(),
            title: "Login".into(),
            backend: "fake".into(),
            model: "default".into(),
            worktree_path: "/wt".into(),
            status: "running".into(),
            is_conflict: false,
            additions: 0,
            deletions: 0,
        })
        .unwrap();
    let mut bus = engine.bus.subscribe();
    let server = McpServer::new(engine.clone()).for_workers();
    let scope = WorkerScope {
        task_id: task.clone(),
        domain: "web".into(),
    };
    let call = |name: &str, arguments: Value| {
        server.handle_request_as(
            &JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "tools/call".into(),
                params: Some(json!({ "name": name, "arguments": arguments })),
            },
            Some(&scope),
        )
    };
    call("bellona_heartbeat", json!({ "summary": "Form wired" }));
    call(
        "bellona_submit_evidence",
        json!({ "tests_passed": true, "summary": "npm test: 41 passed" }),
    );
    call(
        "bellona_heartbeat",
        json!({ "summary": "Polishing errors" }),
    );

    let (progress, checks) = engine.store.latest_worker_reports(&task).unwrap();
    assert_eq!(progress.as_deref(), Some("Polishing errors"));
    assert_eq!(checks, Some((true, "npm test: 41 passed".into())));
    let mut seen = Vec::new();
    while let Ok(event) = bus.try_recv() {
        if let HierarchyEvent::WorkerReported {
            summary, passed, ..
        } = event
        {
            seen.push((summary, passed));
        }
    }
    assert_eq!(
        seen,
        vec![
            ("Form wired".into(), None),
            ("npm test: 41 passed".into(), Some(true)),
            ("Polishing errors".into(), None),
        ]
    );
    // Not a status change: the run's end decides that.
    assert!(
        engine
            .store
            .list_workers()
            .unwrap()
            .iter()
            .all(|w| w.status == "running")
    );
}

#[test]
fn initialize_carries_instructions_only_when_set() {
    let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
    let init = |server: &McpServer| {
        server
            .handle_request(&JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "initialize".into(),
                params: None,
            })
            .result
            .unwrap()
    };
    assert!(
        init(&McpServer::new(engine.clone()))
            .get("instructions")
            .is_none()
    );
    let guided = McpServer::new(engine).with_instructions("Use read_page first.");
    assert_eq!(init(&guided)["instructions"], "Use read_page first.");
}

#[tokio::test]
async fn mcp_unix_socket_serves_initialize_and_lease_calls() {
    let engine = Arc::new(CoreEngine::open_in_memory().unwrap());
    let mcp = Arc::new(McpServer::new(engine.clone()));
    let short_id = &Uuid::new_v4().to_string()[..8];
    let sock_path = PathBuf::from(format!("/tmp/bln-mcp-{short_id}.sock"));
    let _handle = mcp.serve_unix_socket(&sock_path).unwrap();

    let stream = UnixStream::connect(&sock_path).await.unwrap();
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();

    // 1. initialize
    writer
        .write_all(br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
        .await
        .unwrap();
    writer.write_all(b"\n").await.unwrap();
    writer.flush().await.unwrap();
    let init_line = lines.next_line().await.unwrap().unwrap();
    let init_json: Value = serde_json::from_str(&init_line).unwrap();
    assert_eq!(init_json["result"]["serverInfo"]["name"], "bellona-mcp");

    // 2. notification (no id -> no response expected)
    writer
        .write_all(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
        .await
        .unwrap();
    writer.write_all(b"\n").await.unwrap();

    // 3. tools/call bellona_request_lease
    writer
            .write_all(
                br#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"bellona_request_lease","arguments":{"task_id":"worker-1","path_pattern":"Cargo.toml"}}}"#,
            )
            .await
            .unwrap();
    writer.write_all(b"\n").await.unwrap();
    writer.flush().await.unwrap();

    let lease_line = lines.next_line().await.unwrap().unwrap();
    let lease_json: Value = serde_json::from_str(&lease_line).unwrap();
    assert_eq!(lease_json["id"], 2);
    let text = lease_json["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("PathLeaseGrant"));
}
