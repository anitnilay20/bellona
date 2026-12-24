use super::{
    AgentConnection, AgentConnectionType, RovoScan, RpcTransport, Uuid, agent_provider_key,
    provider_short,
};

fn local(binary: &str) -> AgentConnection {
    serde_json::from_value(serde_json::json!({
        "id": Uuid::new_v4(),
        "name": "My Claude alternative",
        "agent_type": {"type": "local_cli", "binary": binary, "args": ["acp"]}
    }))
    .unwrap()
}

#[test]
fn launch_requires_a_completed_scan_of_the_current_folder() {
    use super::ScanState;
    let root = std::path::Path::new("/project");
    assert!(!ScanState::Running.can_launch(root));
    assert!(!ScanState::Pending.can_launch(root));
    assert!(!ScanState::InvalidFolder.can_launch(root));
    let ready = ScanState::Ready(root.into());
    assert!(ready.can_launch(root));
    assert!(!ready.can_launch(std::path::Path::new("/changed")));
}

#[test]
fn saved_rovo_is_identified_by_executable_before_display_name() {
    let agent = local("/opt/custom tools/rovo");
    assert_eq!(agent_provider_key(&agent), "rovo");
    assert_eq!(provider_short("rovo"), "Rovo");
    let mut unrelated = local("/opt/rovo/codex");
    unrelated.name = "Rovo".into();
    assert_eq!(agent_provider_key(&unrelated), "openai");
    assert_ne!(agent_provider_key(&local("my-rovo")), "rovo");
    assert!(RovoScan::for_agent(&unrelated).is_none());
}

#[test]
fn adding_rovo_preserves_the_project_default_and_current_choice() {
    let mut original = local("codex");
    original.name = "Work".into();
    let rovo = local("/opt/tools/rovo");
    let project = Uuid::new_v4();
    let mut settings: super::BellonaSettings = serde_json::from_value(serde_json::json!({
        "active_project": project,
        "projects": [{"id": project, "name": "Example", "default_agent": original.id}]
    }))
    .unwrap();
    settings.agents.insert(original.id, original.clone());
    settings.agents.insert(rovo.id, rovo.clone());
    let agents = super::onboarding_agents(&settings, None);
    assert_eq!(agents, [&original, &rovo]);
    assert_eq!(super::onboarding_agents(&settings, Some(rovo.id))[0], &rovo);
    assert_eq!(settings.projects[0].default_agent, Some(original.id));
}

#[test]
fn stdio_rovo_preserves_a_quoted_program_path() {
    let mut agent = local("codex");
    agent.agent_type = AgentConnectionType::Protocol {
        transport: RpcTransport::Stdio,
        endpoint: r#""/opt/my tools/rovo" acp"#.into(),
    };
    assert_eq!(agent_provider_key(&agent), "rovo");
    assert_eq!(
        RovoScan::for_agent(&agent).unwrap().binary,
        "/opt/my tools/rovo"
    );
}

#[cfg(unix)]
#[test]
fn wizard_runs_the_selected_rovo_and_reports_manifest_fallback() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let tools = root.join("custom tools");
    fs::create_dir(&tools).unwrap();
    let binary = tools.join("rovo");
    fs::write(&binary, r#"#!/bin/sh
set -eu
test "$1" = run && test "$2" = --output-file || exit 1
case "$7" in *"Map the weather CLI"*) ;; *) exit 2 ;; esac
echo "$0" > invoked
echo '{"domains":[{"id":"weather","name":"Weather","glob_scope":"tools/weather/**","evidence":"tools/weather/Cargo.toml"}]}' > "$3"
"#).unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let preset = bellona_core::settings::DetectedCli {
        id: "rovo",
        name: "Rovo",
        binary: "rovo",
        default_args: "acp",
        path: Some(binary.clone()),
    };
    let agent = local(crate::settings::agent_onboarding::preset_binary(&preset));
    let scan = RovoScan::for_agent(&agent).unwrap();
    assert_eq!(scan.binary, binary.to_str().unwrap());
    let (domains, source) = scan.run(root, "Map the weather CLI", |_| {});
    assert_eq!(source, "ai:rovo");
    assert_eq!(domains[0].glob_scope, "tools/weather/**");
    assert_eq!(
        fs::read_to_string(root.join("invoked")).unwrap().trim(),
        scan.binary
    );

    fs::write(&binary, "#!/bin/sh\necho offline >&2\nexit 1\n").unwrap();
    let mut log = String::new();
    let (_, source) = scan.run(root, "", |line| log.push_str(line));
    assert_eq!(source, "manifest-fallback");
    assert!(log.contains("offline"));
    fs::remove_file(binary).unwrap();
    assert_eq!(scan.run(root, "", |_| {}).1, "manifest-fallback");
}
