//! Setup's agents (`onboarding_core::AgentSpec`) and the app's (`AgentConnection`).
//!
//! Storage stays backward compatible: `settings.json` keeps `AgentConnection` exactly as
//! the rest of the app reads it, and what only setup knows (provider, last test result,
//! colour slot, where it runs, the full config) goes in a sidecar file keyed by the
//! agent's uuid, `<config>/onboarding/agents.json`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bellona_core::settings::{
    AgentCommand, AgentConnection, AgentConnectionType, ApiDialect, EnvironmentEntry,
    EnvironmentKind, RpcTransport,
};
use onboarding_core::{
    AgentKind, AgentSpec, CliCfg, Dialect, EnvValue, HttpCfg, ProtoCfg, RunsOn, SecretRef,
    SlashCommand, Transport, providers,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// What setup remembers about each agent, by uuid.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Sidecar {
    #[serde(default)]
    pub agents: HashMap<String, AgentSpec>,
}

impl Sidecar {
    pub fn path(config_dir: &Path) -> PathBuf {
        config_dir.join("onboarding").join("agents.json")
    }

    pub fn load(config_dir: &Path) -> Self {
        std::fs::read_to_string(Self::path(config_dir))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, config_dir: &Path) -> std::io::Result<()> {
        let path = Self::path(config_dir);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let raw = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, raw)?;
        std::fs::rename(tmp, path)
    }
}

fn secret_string(s: &SecretRef) -> String {
    match s {
        SecretRef::EnvVar(n) => format!("env:{n}"),
        SecretRef::Keychain(i) => format!("keychain:{i}"),
    }
}

fn env_by_id<'a>(envs: &'a [EnvironmentEntry], id: &str) -> Option<&'a EnvironmentEntry> {
    envs.iter().find(|e| e.id.to_string() == id)
}

/// The app's agent for a setup agent. A spec whose id isn't a uuid gets a new one.
pub fn to_connection(spec: &AgentSpec, envs: &[EnvironmentEntry]) -> AgentConnection {
    let id = super::project::agent_uuid(&spec.id);
    let agent_type = match (&spec.runs_on, spec.kind) {
        (RunsOn::SshHost(env), _) => {
            let (host, user, port) = match env_by_id(envs, env).map(|e| &e.kind) {
                Some(EnvironmentKind::Ssh {
                    host, user, port, ..
                }) => (host.clone(), user.clone(), *port),
                _ => (env.clone(), String::new(), 22),
            };
            AgentConnectionType::SshRemote {
                host,
                user,
                port,
                remote_binary: spec
                    .cli
                    .as_ref()
                    .map(|c| c.binary.clone())
                    .unwrap_or_default(),
            }
        }
        (RunsOn::CloudEnv(env), _) => AgentConnectionType::CloudAgent {
            provider: spec.provider.clone().unwrap_or_default(),
            org: env_by_id(envs, env).and_then(|e| match &e.kind {
                EnvironmentKind::Cloud { org, .. } => org.clone(),
                _ => None,
            }),
            access_mode: "cloud".into(),
        },
        (RunsOn::LocalMac, AgentKind::HttpApi) => {
            let h = spec.http.clone().unwrap_or_else(|| HttpCfg {
                dialect: Dialect::OpenAiCompatible,
                base_url: String::new(),
                model: String::new(),
                secret: SecretRef::EnvVar(String::new()),
                headers: Vec::new(),
            });
            AgentConnectionType::HttpApi {
                dialect: match h.dialect {
                    Dialect::Anthropic => ApiDialect::Anthropic,
                    Dialect::OpenAiCompatible => ApiDialect::OpenAi,
                },
                base_url: h.base_url,
                model: h.model,
                secret_key_ref: secret_string(&h.secret),
                custom_headers: h.headers.into_iter().collect(),
                model_aliases: HashMap::new(),
            }
        }
        (RunsOn::LocalMac, AgentKind::Protocol) => {
            let p = spec.protocol.clone().unwrap_or_default();
            AgentConnectionType::Protocol {
                transport: match p.transport {
                    Transport::Stdio => RpcTransport::Stdio,
                    Transport::Http => RpcTransport::StreamableHttp,
                },
                endpoint: p.command,
            }
        }
        (RunsOn::LocalMac, AgentKind::Cli) => {
            let c = spec.cli.clone().unwrap_or_default();
            AgentConnectionType::LocalCli {
                binary: c.binary,
                args: c.args,
                env: c
                    .env
                    .iter()
                    .map(|(k, v)| (k.clone(), v.display()))
                    .collect(),
                command_template: c.command_template,
            }
        }
    };
    AgentConnection {
        id,
        name: spec.display_name.clone(),
        agent_type,
        commands: spec
            .slash_commands
            .iter()
            .map(|s| AgentCommand {
                name: s.name.trim_start_matches('/').to_string(),
                description: String::new(),
                prompt: s.template.clone(),
            })
            .collect(),
        skill_dirs: spec
            .skill_dirs
            .iter()
            .map(|p| p.display().to_string())
            .collect(),
    }
}

/// A setup agent for an app agent nobody set up through setup (made before it existed,
/// or edited elsewhere). Untested.
pub fn from_connection(c: &AgentConnection, envs: &[EnvironmentEntry]) -> AgentSpec {
    let (kind, runs_on) = match &c.agent_type {
        AgentConnectionType::LocalCli { .. } => (AgentKind::Cli, RunsOn::LocalMac),
        AgentConnectionType::HttpApi { .. } => (AgentKind::HttpApi, RunsOn::LocalMac),
        AgentConnectionType::Protocol { .. } => (AgentKind::Protocol, RunsOn::LocalMac),
        AgentConnectionType::SshRemote { host, .. } => {
            let env = envs
                .iter()
                .find(|e| matches!(&e.kind, EnvironmentKind::Ssh { host: h, .. } if h == host))
                .map(|e| e.id.to_string())
                .unwrap_or_else(|| host.clone());
            (AgentKind::Cli, RunsOn::SshHost(env))
        }
        AgentConnectionType::CloudAgent { .. } => {
            let env = envs
                .iter()
                .find(|e| matches!(e.kind, EnvironmentKind::Cloud { .. }))
                .map(|e| e.id.to_string())
                .unwrap_or_default();
            (AgentKind::Cli, RunsOn::CloudEnv(env))
        }
    };
    let mut spec = AgentSpec::new(c.id.to_string(), c.name.clone(), kind);
    spec.runs_on = runs_on;
    match &c.agent_type {
        AgentConnectionType::LocalCli {
            binary,
            args,
            env,
            command_template,
        } => {
            let mut env: Vec<(String, EnvValue)> = env
                .iter()
                .map(|(k, v)| (k.clone(), EnvValue::parse(v)))
                .collect();
            env.sort_by(|a, b| a.0.cmp(&b.0));
            spec.provider = providers::for_binary(binary).map(|p| p.id.clone());
            spec.cli = Some(CliCfg {
                binary: binary.clone(),
                args: args.clone(),
                command_template: command_template.clone(),
                env,
                remote_dir: None,
            });
        }
        AgentConnectionType::SshRemote { remote_binary, .. } => {
            spec.provider = providers::for_binary(remote_binary).map(|p| p.id.clone());
            spec.cli = Some(CliCfg {
                binary: remote_binary.clone(),
                ..Default::default()
            });
        }
        AgentConnectionType::CloudAgent { provider, .. } => {
            spec.provider = providers::get(provider).map(|p| p.id.clone());
            spec.cli = None;
        }
        AgentConnectionType::HttpApi {
            dialect,
            base_url,
            model,
            secret_key_ref,
            custom_headers,
            ..
        } => {
            let mut headers: Vec<(String, String)> = custom_headers
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            headers.sort();
            spec.http = Some(HttpCfg {
                dialect: match dialect {
                    ApiDialect::Anthropic => Dialect::Anthropic,
                    _ => Dialect::OpenAiCompatible,
                },
                base_url: base_url.clone(),
                model: model.clone(),
                secret: SecretRef::parse(secret_key_ref)
                    .unwrap_or_else(|| SecretRef::EnvVar(String::new())),
                headers,
            });
        }
        AgentConnectionType::Protocol {
            transport,
            endpoint,
        } => {
            spec.protocol = Some(ProtoCfg {
                transport: match transport {
                    RpcTransport::StreamableHttp => Transport::Http,
                    _ => Transport::Stdio,
                },
                command: endpoint.clone(),
            });
        }
    }
    spec.slash_commands = c
        .commands
        .iter()
        .map(|a| SlashCommand {
            name: a.name.clone(),
            template: a.prompt.clone(),
        })
        .collect();
    spec.skill_dirs = c.skill_dirs.iter().map(PathBuf::from).collect();
    spec
}

/// Every app agent as setup sees it: the sidecar's copy when it still describes the same
/// agent (name and type kind unchanged), else one derived from the connection.
pub fn merged(
    connections: &HashMap<Uuid, AgentConnection>,
    sidecar: &Sidecar,
    envs: &[EnvironmentEntry],
) -> Vec<AgentSpec> {
    let mut out: Vec<AgentSpec> = connections
        .values()
        .map(|c| {
            let derived = from_connection(c, envs);
            match sidecar.agents.get(&c.id.to_string()) {
                Some(saved) if to_connection(saved, envs).agent_type == c.agent_type => {
                    let mut s = saved.clone();
                    s.display_name = c.name.clone();
                    s
                }
                Some(saved) => {
                    // Changed elsewhere: keep identity, drop the stale test result.
                    let mut s = derived;
                    s.color_slot = saved.color_slot;
                    s.provider = s.provider.or_else(|| saved.provider.clone());
                    s
                }
                None => derived,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        a.display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
    });
    out
}

#[cfg(test)]
mod tests {
    use super::{Sidecar, from_connection, merged, to_connection};
    use onboarding_core::{AgentKind, AgentSpec, CliCfg, EnvValue, Verification};
    use std::collections::HashMap;

    fn codex() -> AgentSpec {
        let mut s = AgentSpec::new(
            uuid::Uuid::new_v4().to_string(),
            "Codex CLI",
            AgentKind::Cli,
        );
        s.provider = Some("codex".into());
        s.cli = Some(CliCfg {
            binary: "/opt/homebrew/bin/codex".into(),
            args: vec!["exec".into()],
            env: vec![(
                "OPENAI_API_KEY".into(),
                EnvValue::EnvVar("OPENAI_API_KEY".into()),
            )],
            ..Default::default()
        });
        s.verification = Verification::Ok {
            version: "v1".into(),
            sign_in: onboarding_core::SignIn::SignedIn,
            detail: String::new(),
        };
        s.color_slot = Some(3);
        s
    }

    #[test]
    fn a_cli_agent_round_trips_and_keeps_its_metadata() {
        let spec = codex();
        let conn = to_connection(&spec, &[]);
        assert_eq!(conn.id.to_string(), spec.id);
        let back = from_connection(&conn, &[]);
        assert_eq!(back.cli, spec.cli);
        assert_eq!(back.provider.as_deref(), Some("codex"));

        let mut sidecar = Sidecar::default();
        sidecar.agents.insert(spec.id.clone(), spec.clone());
        let map = HashMap::from([(conn.id, conn.clone())]);
        let list = merged(&map, &sidecar, &[]);
        assert_eq!(list[0].color_slot, Some(3));
        assert!(list[0].verification.is_ok());

        // Edited elsewhere: the test result is dropped, the colour kept.
        let mut changed = conn;
        if let bellona_core::settings::AgentConnectionType::LocalCli { args, .. } =
            &mut changed.agent_type
        {
            args.push("--json".into());
        }
        let map = HashMap::from([(changed.id, changed)]);
        let list = merged(&map, &sidecar, &[]);
        assert!(!list[0].verification.is_ok());
        assert_eq!(list[0].color_slot, Some(3));
    }

    #[test]
    fn the_sidecar_saves_and_loads() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Sidecar::default();
        let spec = codex();
        s.agents.insert(spec.id.clone(), spec.clone());
        s.save(dir.path()).unwrap();
        assert_eq!(Sidecar::load(dir.path()).agents[&spec.id], spec);
    }
}
