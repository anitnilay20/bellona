//! The onboarded agents the chat runs, each through the backend that speaks its
//! protocol (see `chat_core::agent`):
//!
//! - Claude Code (`claude`) on this Mac, on an SSH host, or in Claude's cloud.
//! - Codex CLI (`codex`): `codex exec --json`, continued with `resume`.
//! - CodeRabbit CLI (`coderabbit`, `cr`), or a CodeRabbit cloud agent: its cloud Coding
//!   Agent.
//! - ACP agents: a Protocol agent on stdio (its endpoint is the command), a local CLI
//!   started with `--acp` / `--experimental-acp` (or named `*-acp`), and Antigravity
//!   (`agy`, run as `agy acp`), and Rovo configured with the `acp` subcommand.
//! - Any other local CLI: run once per message, its output shown as text.
//!
//! HTTP API agents, other protocol transports and other cloud providers are listed with
//! the reason they can't chat yet.

use std::path::{Path, PathBuf};

use bellona_core::settings::{AgentConnection, AgentConnectionType, BellonaSettings, RpcTransport};
use chat_ui::AgentOptions;
use chat_ui::chat_core::{AgentKind, CustomCommand, Environment};
use uuid::Uuid;

/// One of the active project's agents, as the chat sees it.
pub(crate) struct ProjectAgent {
    pub id: Uuid,
    pub name: String,
    pub default: bool,
    /// How the chat starts it, or why it can't.
    pub chat: Result<AgentOptions, &'static str>,
}

/// The agents of the active project: its default first, then the others it lists.
pub(crate) fn project_agents(settings: &BellonaSettings) -> Vec<ProjectAgent> {
    let Some(project) = settings
        .active_project
        .and_then(|id| settings.projects.iter().find(|p| p.id == id))
    else {
        return Vec::new();
    };
    let mut ids: Vec<Uuid> = project.default_agent.into_iter().collect();
    for id in &project.available_agents {
        if !ids.contains(id) {
            ids.push(*id);
        }
    }
    let mut other_agents: Vec<_> = settings
        .agents
        .values()
        .filter(|a| !ids.contains(&a.id))
        .collect();
    other_agents.sort_by_key(|a| a.name.to_lowercase());
    for a in other_agents {
        ids.push(a.id);
    }
    ids.iter()
        .filter_map(|id| settings.agents.get(id))
        .map(|agent| ProjectAgent {
            id: agent.id,
            name: agent.name.clone(),
            default: project.default_agent == Some(agent.id),
            chat: chat_options(agent),
        })
        .collect()
}

/// The agent the chat runs: the one picked for this project when the chat can run it,
/// else the project's default, else its first agent the chat can run.
pub(crate) fn pick(agents: Vec<ProjectAgent>, picked: Option<Uuid>) -> Option<ProjectAgent> {
    let usable = |a: &ProjectAgent| a.chat.is_ok();
    let at = agents
        .iter()
        .position(|a| Some(a.id) == picked && usable(a))
        .or_else(|| agents.iter().position(|a| a.default && usable(a)))
        .or_else(|| agents.iter().position(usable))?;
    agents.into_iter().nth(at)
}

/// How the chat starts an onboarded agent (all but its folder), or why it can't.
pub(crate) fn chat_options(agent: &AgentConnection) -> Result<AgentOptions, &'static str> {
    let mut options = AgentOptions {
        name: Some(agent.name.clone()).filter(|n| !n.trim().is_empty()),
        ..AgentOptions::default()
    };
    match &agent.agent_type {
        AgentConnectionType::LocalCli {
            binary, args, env, ..
        } => {
            let binary = binary.trim();
            if binary.is_empty() {
                return Err("No program");
            }
            options.program = Some(PathBuf::from(binary));
            options.env = env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            let name = program_name(binary);
            let acp = name.ends_with("-acp")
                || (name == "rovo" && args.first().is_some_and(|arg| arg == "acp"))
                || args
                    .iter()
                    .any(|a| a == "--acp" || a == "--experimental-acp");
            if acp {
                options.kind = AgentKind::Acp;
                options.extra_args = args.clone();
            } else {
                match name.as_str() {
                    "claude" => {
                        options.kind = AgentKind::Claude;
                        // `$BELLONA_CLAUDE` stands in for the program while developing.
                        if let Some(path) =
                            std::env::var_os("BELLONA_CLAUDE").filter(|p| !p.is_empty())
                        {
                            options.program = Some(PathBuf::from(path));
                        }
                        options.extra_args = claude_args(args);
                    }
                    "codex" => {
                        options.kind = AgentKind::Codex;
                        options.extra_args = codex_args(args);
                    }
                    "agy" | "antigravity" => {
                        options.kind = AgentKind::Acp;
                        options.extra_args = antigravity_args(args);
                    }
                    "coderabbit" | "cr" => {
                        options.kind = AgentKind::CodeRabbit;
                        options.extra_args = coderabbit_args(args);
                    }
                    _ => {
                        options.kind = AgentKind::Cli;
                        options.extra_args = args.clone();
                    }
                }
            }
        }
        AgentConnectionType::SshRemote {
            host,
            user,
            port,
            remote_binary,
        } => {
            let remote = match remote_binary.trim() {
                "" => "claude",
                program => program,
            };
            if program_name(remote) != "claude" {
                return Err("Claude Code only");
            }
            let host = host.trim();
            if host.is_empty() {
                return Err("No host");
            }
            let user = user.trim();
            let login = if user.is_empty() {
                host.to_string()
            } else {
                format!("{user}@{host}")
            };
            let host = match port {
                0 | 22 => login,
                port => format!("ssh://{login}:{port}"),
            };
            options.environment = Environment::Ssh { host };
            options.remote_program = Some(remote.to_string());
        }
        AgentConnectionType::CloudAgent { provider, .. } => {
            let provider = provider.to_lowercase();
            if provider.contains("claude") || provider.contains("anthropic") {
                options.environment = Environment::Cloud;
            } else if provider.contains("coderabbit") {
                options.kind = AgentKind::CodeRabbit;
            } else {
                return Err("Unsupported provider");
            }
        }
        AgentConnectionType::Protocol {
            transport,
            endpoint,
        } => {
            if *transport != RpcTransport::Stdio {
                return Err("Stdio only");
            }
            let mut words = split_command(endpoint).into_iter();
            let Some(program) = words.next() else {
                return Err("No command");
            };
            if program_name(&program) == "bellona-mcp" {
                return Err("MCP server");
            }
            options.kind = AgentKind::Acp;
            options.program = Some(PathBuf::from(program));
            options.extra_args = words.collect();
        }
        AgentConnectionType::HttpApi { .. } => return Err("HTTP API: not yet"),
    }
    // Commands and skills configured for the agent, on top of its own.
    options.commands = agent
        .commands
        .iter()
        .map(|c| CustomCommand {
            name: c.name.trim().trim_start_matches('/').to_string(),
            description: c.description.clone(),
            prompt: c.prompt.clone(),
        })
        .filter(|c| !c.name.is_empty())
        .collect();
    options.skill_dirs = agent.skill_dirs.clone();
    Ok(options)
}

/// The executable shared by local chat and project discovery.
pub(crate) fn local_program(agent: &AgentConnection) -> Option<String> {
    match &agent.agent_type {
        AgentConnectionType::LocalCli { binary, .. } => Some(binary.trim().to_owned()),
        AgentConnectionType::Protocol {
            transport: RpcTransport::Stdio,
            endpoint,
        } => split_command(endpoint).into_iter().next(),
        _ => None,
    }
}

/// A program's file name (`/opt/bin/claude` → `claude`).
pub(super) fn program_name(program: &str) -> String {
    Path::new(program.trim())
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Claude Code's arguments, without the ones the chat sets itself (it talks to Claude
/// Code in stream-json, in print mode).
fn claude_args(args: &[String]) -> Vec<String> {
    const WITH_VALUE: [&str; 2] = ["--output-format", "--input-format"];
    let mut out = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if WITH_VALUE.contains(&arg.as_str()) {
            args.next();
        } else if !matches!(arg.as_str(), "-p" | "--print")
            && !WITH_VALUE
                .iter()
                .any(|flag| arg.starts_with(&format!("{flag}=")))
        {
            out.push(arg.clone());
        }
    }
    out
}

/// Codex's arguments for `codex exec`, without `exec` itself and `--json` (the chat
/// adds both).
fn codex_args(args: &[String]) -> Vec<String> {
    let mut args: Vec<String> = args.iter().filter(|a| *a != "--json").cloned().collect();
    if matches!(args.first().map(String::as_str), Some("exec" | "e")) {
        args.remove(0);
    }
    args
}

/// Antigravity's arguments for `agy acp`: its ACP server, with the options it shares with
/// the CLI (`--add-dir`, `--agent`, `--sandbox`, `--dangerously-skip-permissions`).
/// Print-mode options (`-p`, `--output-format`…) are left out.
fn antigravity_args(args: &[String]) -> Vec<String> {
    if args.first().is_some_and(|a| a == "acp") {
        return args.to_vec();
    }
    let mut out = vec!["acp".to_string()];
    let mut words = args.iter();
    while let Some(arg) = words.next() {
        let (flag, value) = match arg.split_once('=') {
            Some((flag, value)) => (flag, Some(value.to_string())),
            None => (arg.as_str(), None),
        };
        match flag {
            "--sandbox" | "--dangerously-skip-permissions" => out.push(arg.clone()),
            "--add-dir" | "--agent" => {
                out.push(flag.to_string());
                out.extend(value.or_else(|| words.next().cloned()));
            }
            _ => {}
        }
    }
    out
}

/// Options for `coderabbit code new` (`--plan`, `--access …`): what follows `code new`
/// in the agent's arguments. Other commands (`review --plain`) are for reviews, not the
/// chat, and are left out.
fn coderabbit_args(args: &[String]) -> Vec<String> {
    match args {
        [code, new, rest @ ..] if code == "code" && new == "new" => rest
            .iter()
            .filter(|a| !matches!(a.as_str(), "--agent" | "--resume" | "-"))
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

/// A command line split into words: spaces separate them, quotes keep them together.
fn split_command(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    let mut chars = line.trim().chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (None, '\\') => {
                if let Some(next) = chars.next() {
                    word.push(next);
                    started = true;
                }
            }
            (None, c) if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (_, c) => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn agent(agent_type: AgentConnectionType) -> AgentConnection {
        AgentConnection {
            id: Uuid::new_v4(),
            name: "a".into(),
            agent_type,
            commands: Vec::new(),
            skill_dirs: Vec::new(),
        }
    }

    fn local(binary: &str, args: &[&str]) -> AgentConnection {
        agent(AgentConnectionType::LocalCli {
            binary: binary.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            env: HashMap::from([("K".into(), "v".into())]),
            command_template: None,
        })
    }

    #[test]
    fn claude_on_this_mac_keeps_its_program_env_and_args() {
        if std::env::var_os("BELLONA_CLAUDE").is_some() {
            return;
        }
        let o = chat_options(&local(
            "/opt/bin/claude",
            &[
                "-p",
                "--output-format",
                "json",
                "--input-format=text",
                "--model",
                "opus",
            ],
        ))
        .unwrap();
        assert_eq!(o.program, Some(PathBuf::from("/opt/bin/claude")));
        assert_eq!(o.env, [("K".to_string(), "v".to_string())]);
        assert_eq!(o.extra_args, ["--model", "opus"]);
        assert_eq!(o.environment, Environment::Local);
        assert!(chat_options(&local("claude", &[])).is_ok());
    }

    #[test]
    fn configured_commands_and_skills_reach_the_chat() {
        let mut a = local("aider", &[]);
        a.commands = vec![
            bellona_core::settings::AgentCommand {
                name: "/fix".into(),
                description: String::new(),
                prompt: "Fix $ARGUMENTS".into(),
            },
            bellona_core::settings::AgentCommand::default(),
        ];
        a.skill_dirs = vec![".agents/skills".into()];
        let options = chat_options(&a).unwrap();
        assert_eq!(options.commands.len(), 1);
        assert_eq!(options.commands[0].name, "fix");
        assert_eq!(options.commands[0].prompt, "Fix $ARGUMENTS");
        assert_eq!(options.skill_dirs, [".agents/skills"]);
    }

    #[test]
    fn local_rovo_uses_acp_only_for_the_acp_subcommand() {
        let args = ["acp", "--config-file", "/project config/rovo.yml"];
        let options = chat_options(&local("/opt/bin/rovo", &args)).unwrap();
        assert_eq!(options.kind, AgentKind::Acp);
        assert_eq!(options.program, Some(PathBuf::from("/opt/bin/rovo")));
        assert_eq!(options.extra_args, args);
        assert_eq!(options.env, [("K".to_string(), "v".to_string())]);

        for (binary, args) in [
            ("rovo", vec![]),
            ("rovo", vec!["run", "acp"]),
            ("my-rovo", vec!["acp"]),
        ] {
            let options = chat_options(&local(binary, &args)).unwrap();
            assert_eq!(options.kind, AgentKind::Cli);
            assert_eq!(options.extra_args, args);
        }
    }

    #[test]
    fn each_agent_gets_its_backend() {
        let kind = |a: &AgentConnection| chat_options(a).map(|o| o.kind);
        if std::env::var_os("BELLONA_CLAUDE").is_none() {
            assert_eq!(kind(&local("claude", &["-p"])), Ok(AgentKind::Claude));
        }
        let codex = chat_options(&local(
            "/usr/local/bin/codex",
            &["exec", "--json", "-m", "o3"],
        ))
        .unwrap();
        assert_eq!(codex.kind, AgentKind::Codex);
        assert_eq!(codex.extra_args, ["-m", "o3"]);
        assert_eq!(codex.name.as_deref(), Some("a"));

        let review = chat_options(&local("coderabbit", &["review", "--plain"])).unwrap();
        assert_eq!(review.kind, AgentKind::CodeRabbit);
        assert!(review.extra_args.is_empty());
        let plan = chat_options(&local("cr", &["code", "new", "--plan"])).unwrap();
        assert_eq!(plan.extra_args, ["--plan"]);

        assert_eq!(
            kind(&local("gemini", &["--experimental-acp"])),
            Ok(AgentKind::Acp)
        );
        assert_eq!(kind(&local("claude-code-acp", &[])), Ok(AgentKind::Acp));
        let agy = chat_options(&local("agy", &["-p", "--add-dir", "/x", "--model=m"])).unwrap();
        assert_eq!(agy.kind, AgentKind::Acp);
        assert_eq!(agy.extra_args, ["acp", "--add-dir", "/x"]);
        let other = chat_options(&local("aider", &["--yes"])).unwrap();
        assert_eq!(other.kind, AgentKind::Cli);
        assert_eq!(other.extra_args, ["--yes"]);

        let cloud = |provider: &str| {
            chat_options(&agent(AgentConnectionType::CloudAgent {
                provider: provider.into(),
                org: None,
                access_mode: String::new(),
            }))
        };
        assert!(cloud("GitHub Copilot").is_err());
        assert_eq!(
            cloud("Claude Code").unwrap().environment,
            Environment::Cloud
        );
        assert_eq!(cloud("CodeRabbit").unwrap().kind, AgentKind::CodeRabbit);

        let protocol = |transport, endpoint: &str| {
            chat_options(&agent(AgentConnectionType::Protocol {
                transport,
                endpoint: endpoint.into(),
            }))
        };
        let acp = protocol(
            RpcTransport::Stdio,
            r#"npx "@zed-industries/claude-code-acp" --x"#,
        )
        .unwrap();
        assert_eq!(acp.kind, AgentKind::Acp);
        assert_eq!(acp.program, Some(PathBuf::from("npx")));
        assert_eq!(acp.extra_args, ["@zed-industries/claude-code-acp", "--x"]);
        assert!(protocol(RpcTransport::Stdio, "bellona-mcp").is_err());
        assert!(protocol(RpcTransport::UnixSocket, "/tmp/a.sock").is_err());
    }

    #[test]
    fn ssh_agents_run_on_their_host() {
        let ssh = |user: &str, port, remote: &str| {
            chat_options(&agent(AgentConnectionType::SshRemote {
                host: "box".into(),
                user: user.into(),
                port,
                remote_binary: remote.into(),
            }))
        };
        let o = ssh("me", 22, "").unwrap();
        assert_eq!(
            o.environment,
            Environment::Ssh {
                host: "me@box".into()
            }
        );
        assert_eq!(o.remote_program.as_deref(), Some("claude"));
        let host = |o: AgentOptions| match o.environment {
            Environment::Ssh { host } => host,
            _ => unreachable!(),
        };
        assert_eq!(host(ssh("", 22, "claude").unwrap()), "box");
        assert_eq!(
            host(ssh("me", 2222, "~/bin/claude").unwrap()),
            "ssh://me@box:2222"
        );
        assert!(ssh("me", 22, "aider").is_err());
    }

    #[test]
    fn picks_the_chosen_then_the_default_then_the_first_usable() {
        let a = |id: u128, default, ok: bool| ProjectAgent {
            id: Uuid::from_u128(id),
            name: String::new(),
            default,
            chat: if ok {
                Ok(AgentOptions::default())
            } else {
                Err("no")
            },
        };
        let id = |p: Option<ProjectAgent>| p.map(|p| p.id.as_u128());
        let agents = || vec![a(1, true, false), a(2, false, true), a(3, false, true)];
        assert_eq!(id(pick(agents(), None)), Some(2));
        assert_eq!(id(pick(agents(), Some(Uuid::from_u128(3)))), Some(3));
        assert_eq!(id(pick(agents(), Some(Uuid::from_u128(1)))), Some(2));
        assert_eq!(
            id(pick(vec![a(1, true, true), a(2, false, true)], None)),
            Some(1)
        );
        assert_eq!(id(pick(vec![a(1, true, false)], None)), None);
    }

    #[test]
    fn project_agents_includes_all_onboarded_agents() {
        let mut a1 = local("agy", &[]);
        a1.name = "Antigravity CLI".into();
        let mut a2 = local("claude", &[]);
        a2.name = "Claude Code".into();
        let mut a3 = local("codex", &[]);
        a3.name = "Codex CLI".into();

        let project_id = Uuid::new_v4();
        let project = bellona_core::settings::ProjectSettings {
            id: project_id,
            name: "bellona".into(),
            default_agent: Some(a1.id),
            available_agents: vec![a1.id],
            project_locations: Vec::new(),
            plugins: Vec::new(),
            skills: Vec::new(),
            rules: Vec::new(),
            routing_rules: Vec::new(),
            compression_enabled: true,
            seatbelt_enabled: true,
            cow_worktrees_enabled: true,
            roles: Default::default(),
            custom_svg_paths: Default::default(),
            orchestrator: Default::default(),
        };
        let settings = BellonaSettings {
            active_project: Some(project_id),
            projects: vec![project],
            agents: HashMap::from([
                (a1.id, a1.clone()),
                (a2.id, a2.clone()),
                (a3.id, a3.clone()),
            ]),
            ..Default::default()
        };

        let listed = project_agents(&settings);
        let names: Vec<_> = listed.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Antigravity CLI", "Claude Code", "Codex CLI"]);
    }
}
