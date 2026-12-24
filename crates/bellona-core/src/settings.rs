use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::discovery::DiscoveredDomain;
use crate::project_config::{RoleNames, RoleSvgPaths, RoutingRule};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiDialect {
    Anthropic,
    OpenAi,
    Gemini,
    Custom,
}

impl ApiDialect {
    pub const ALL: [Self; 4] = [Self::Anthropic, Self::OpenAi, Self::Gemini, Self::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Self::Anthropic => "Anthropic",
            Self::OpenAi => "OpenAI",
            Self::Gemini => "Gemini",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RpcTransport {
    Stdio,
    UnixSocket,
    StreamableHttp,
}

impl RpcTransport {
    pub const ALL: [Self; 3] = [Self::Stdio, Self::UnixSocket, Self::StreamableHttp];

    pub fn label(self) -> &'static str {
        match self {
            Self::Stdio => "Stdio",
            Self::UnixSocket => "Unix Socket",
            Self::StreamableHttp => "Streamable HTTP",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentConnectionType {
    LocalCli {
        binary: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: HashMap<String, String>,
        #[serde(default)]
        command_template: Option<String>,
    },
    HttpApi {
        dialect: ApiDialect,
        base_url: String,
        model: String,
        secret_key_ref: String,
        #[serde(default)]
        custom_headers: HashMap<String, String>,
        #[serde(default)]
        model_aliases: HashMap<String, String>,
    },
    SshRemote {
        host: String,
        user: String,
        port: u16,
        remote_binary: String,
    },
    CloudAgent {
        provider: String,
        #[serde(default)]
        org: Option<String>,
        access_mode: String,
    },
    Protocol {
        transport: RpcTransport,
        endpoint: String,
    },
}

impl AgentConnectionType {
    pub fn label(&self) -> &'static str {
        match self {
            Self::LocalCli { .. } => "Local CLI",
            Self::HttpApi { .. } => "HTTP API",
            Self::SshRemote { .. } => "SSH Remote",
            Self::CloudAgent { .. } => "Cloud Agent",
            Self::Protocol { .. } => "Protocol (MCP/ACP)",
        }
    }

    pub fn same_variant(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    pub fn default_variants() -> [Self; 5] {
        [
            Self::LocalCli {
                binary: "claude".into(),
                args: vec!["-p".into()],
                env: HashMap::new(),
                command_template: None,
            },
            Self::HttpApi {
                dialect: ApiDialect::Anthropic,
                base_url: "https://api.anthropic.com".into(),
                model: "claude-sonnet-4-5".into(),
                secret_key_ref: "env:ANTHROPIC_API_KEY".into(),
                custom_headers: HashMap::new(),
                model_aliases: HashMap::new(),
            },
            Self::SshRemote {
                host: String::new(),
                user: String::new(),
                port: 22,
                remote_binary: "claude".into(),
            },
            Self::CloudAgent {
                provider: String::new(),
                org: None,
                access_mode: "oauth".into(),
            },
            Self::Protocol {
                transport: RpcTransport::Stdio,
                endpoint: "bellona-mcp".into(),
            },
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedCli {
    pub id: &'static str,
    pub name: &'static str,
    pub binary: &'static str,
    pub default_args: &'static str,
    pub path: Option<PathBuf>,
}

/// Scans `PATH` for common local coding-agent CLIs.
pub fn detect_local_clis() -> Vec<DetectedCli> {
    let home = std::env::var("HOME").unwrap_or_default();
    let path = std::env::var("PATH").unwrap_or_default();
    let mut search = format!("{home}/bin:{home}/.local/bin:/opt/homebrew/bin:/usr/local/bin");
    if !path.is_empty() {
        search.push(':');
        search.push_str(&path);
    }
    detect_clis_in(&search)
}

fn detect_clis_in(search: &str) -> Vec<DetectedCli> {
    const CANDIDATES: [(&str, &str, &str, &str); 4] = [
        ("claude", "Claude Code", "claude", "-p"),
        ("codex", "Codex CLI", "codex", "exec"),
        ("antigravity", "Antigravity CLI", "agy", "-p"),
        (
            "coderabbit",
            "CodeRabbit CLI",
            "coderabbit",
            "review --plain",
        ),
    ];

    let mut clis: Vec<_> = CANDIDATES
        .iter()
        .map(|&(id, name, binary, default_args)| {
            let path = std::env::split_paths(search)
                .map(|dir| dir.join(binary))
                .find(|candidate| candidate.is_file());
            DetectedCli {
                id,
                name,
                binary,
                default_args,
                path,
            }
        })
        .collect();

    // Keep the full executable path: the desktop process may have a minimal PATH.
    let rovo = std::env::split_paths(search)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("rovo"))
        .find(|path| path.to_str().is_some() && is_executable(path));
    if let Some(path) = rovo {
        clis.push(DetectedCli {
            id: "rovo",
            name: "Rovo",
            binary: "rovo",
            default_args: "acp",
            path: Some(path),
        });
    }
    clis
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    path.is_file()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentConnection {
    pub id: Uuid,
    pub name: String,
    pub agent_type: AgentConnectionType,
    /// Slash commands the chat offers for this agent, on top of the agent's own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<AgentCommand>,
    /// Folders of skills (`<folder>/<skill>/SKILL.md`) offered as slash commands; a
    /// relative folder is in the project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skill_dirs: Vec<String>,
}

/// A slash command configured for an agent (`/name arguments` in the chat).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentCommand {
    /// Without the slash.
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// What's sent in place of the command: `$ARGUMENTS` becomes what follows the
    /// command (added at the end when it isn't there). Empty: the command goes as typed,
    /// for agents that know it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt: String,
}

impl AgentCommand {
    /// Commands from lines of `name: prompt` (a leading `/` is dropped; no prompt: the
    /// command goes as typed). Blank lines are skipped.
    pub fn parse_lines(text: &str) -> Vec<AgentCommand> {
        text.lines()
            .filter_map(|line| {
                let line = line.trim();
                let (name, prompt) = line.split_once(':').unwrap_or((line, ""));
                let name = name.trim().trim_start_matches('/');
                (!name.is_empty() && !name.contains(char::is_whitespace)).then(|| AgentCommand {
                    name: name.to_string(),
                    description: String::new(),
                    prompt: prompt.trim().to_string(),
                })
            })
            .collect()
    }

    /// The commands as `name: prompt` lines (see [`Self::parse_lines`]).
    pub fn to_lines(commands: &[AgentCommand]) -> String {
        commands
            .iter()
            .map(|c| match c.prompt.as_str() {
                "" => c.name.clone(),
                prompt => format!("{}: {prompt}", c.name),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl AgentConnection {
    /// Validates the connection configuration (and checks `PATH` for local CLIs).
    pub fn check_connection(&self) -> std::result::Result<(String, String), (String, String)> {
        match &self.agent_type {
            AgentConnectionType::LocalCli { binary, .. } => {
                if binary.is_empty() {
                    return Err((
                        "Missing binary".into(),
                        "Specify a CLI binary name or path.".into(),
                    ));
                }
                let on_path = std::env::var_os("PATH").is_some_and(|paths| {
                    std::env::split_paths(&paths).any(|dir| dir.join(binary).is_file())
                }) || PathBuf::from(binary).is_file();
                if on_path {
                    Ok((
                        format!("Found `{binary}`"),
                        format!("{} is reachable and ready to save.", self.name),
                    ))
                } else {
                    Err((
                        format!("`{binary}` not found in PATH"),
                        "Check the binary name or provide an absolute path.".into(),
                    ))
                }
            }
            AgentConnectionType::HttpApi {
                base_url, model, ..
            } => {
                if base_url.is_empty() || model.is_empty() {
                    Err((
                        "Incomplete HTTP API config".into(),
                        "Both Base URL and Model are required.".into(),
                    ))
                } else {
                    Ok((
                        "HTTP API configuration valid".into(),
                        format!("{model} @ {base_url}"),
                    ))
                }
            }
            AgentConnectionType::SshRemote {
                host,
                user,
                remote_binary,
                ..
            } => {
                if host.is_empty() || user.is_empty() || remote_binary.is_empty() {
                    Err((
                        "Incomplete SSH config".into(),
                        "Host, User, and Remote Binary are required.".into(),
                    ))
                } else {
                    Ok((
                        "SSH target ready".into(),
                        format!("{user}@{host} -> {remote_binary}"),
                    ))
                }
            }
            AgentConnectionType::CloudAgent { provider, .. } => {
                if provider.is_empty() {
                    Err((
                        "Missing provider".into(),
                        "Enter a cloud agent provider name.".into(),
                    ))
                } else {
                    Ok(("Cloud agent ready".into(), format!("Provider: {provider}")))
                }
            }
            AgentConnectionType::Protocol { endpoint, .. } => {
                if endpoint.is_empty() {
                    Err((
                        "Missing endpoint".into(),
                        "Specify a command, socket path, or HTTP URL.".into(),
                    ))
                } else {
                    Ok(("Protocol endpoint ready".into(), endpoint.clone()))
                }
            }
        }
    }

    /// Runs a live connection probe (HTTP `GET /models` for `HttpApi`, `--version` for
    /// `LocalCli`, or config validation for other types) (#21).
    pub async fn probe_connection_live(
        &self,
    ) -> std::result::Result<(String, String), (String, String)> {
        self.check_connection()?;
        match &self.agent_type {
            AgentConnectionType::HttpApi {
                base_url,
                model,
                custom_headers,
                ..
            } => {
                let probe_url = format!("{}/models", base_url.trim_end_matches('/'));
                let client = reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(5))
                    .build()
                    .map_err(|e| ("HTTP client error".into(), e.to_string()))?;
                let mut req = client.get(&probe_url);
                for (k, v) in custom_headers {
                    req = req.header(k.as_str(), v.as_str());
                }
                match req.send().await {
                    Ok(resp) if resp.status().is_success() || resp.status().as_u16() == 401 => {
                        Ok((
                            format!("Endpoint reachable ({})", resp.status()),
                            format!("{model} @ {base_url}"),
                        ))
                    }
                    Ok(resp) => Err((format!("Endpoint returned {}", resp.status()), probe_url)),
                    Err(err) => Err(("Connection probe failed".into(), err.to_string())),
                }
            }
            AgentConnectionType::LocalCli { binary, .. } => {
                match tokio::process::Command::new(binary)
                    .arg("--version")
                    .stdin(std::process::Stdio::null())
                    .output()
                    .await
                {
                    Ok(out) if out.status.success() => {
                        let ver = String::from_utf8_lossy(&out.stdout).trim().to_string();
                        Ok((
                            format!("`{binary}` responded"),
                            if ver.is_empty() {
                                "CLI ready".into()
                            } else {
                                ver.lines().next().unwrap_or("CLI ready").to_string()
                            },
                        ))
                    }
                    _ => self.check_connection(),
                }
            }
            _ => self.check_connection(),
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSettings {
    pub id: Uuid,
    pub name: String,
    pub default_agent: Option<Uuid>,
    #[serde(default)]
    pub available_agents: Vec<Uuid>,
    #[serde(default)]
    pub project_locations: Vec<PathBuf>,
    #[serde(default)]
    pub plugins: Vec<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub rules: Vec<String>,
    #[serde(default)]
    pub routing_rules: Vec<RoutingRule>,
    #[serde(default = "default_true")]
    pub compression_enabled: bool,
    #[serde(default = "default_true")]
    pub seatbelt_enabled: bool,
    #[serde(default = "default_true")]
    pub cow_worktrees_enabled: bool,
    #[serde(default)]
    pub roles: RoleNames,
    #[serde(default)]
    pub custom_svg_paths: RoleSvgPaths,
    /// The user's own orchestrator settings for this project (Rules editor).
    #[serde(default)]
    pub orchestrator: OrchestratorProjectSettings,
}

/// A project's personal rules and limits from the Command Center's Rules editor: what
/// isn't shared with the team through `.bellona/project.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrchestratorProjectSettings {
    /// Autonomy, budget, limit and account rules.
    #[serde(default)]
    pub rules: Vec<crate::project_config::ProjectRule>,
    #[serde(default)]
    pub max_parallel_workers: Option<u8>,
    #[serde(default)]
    pub archive_worktree_on_merge: bool,
    #[serde(default)]
    pub delete_branch_after_merge: bool,
    /// Answer a stale waiting item with its recommendation after this many minutes.
    #[serde(default)]
    pub auto_answer_after_min: Option<u32>,
    #[serde(default)]
    pub accounts: Vec<AccountPinSettings>,
    /// `ask`, `switch` or `pause`.
    #[serde(default)]
    pub on_window_limit: Option<String>,
}

/// The account an agent uses in a project, and its fallback.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountPinSettings {
    pub agent: String,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub fallback: Option<String>,
}

/// Directory storing heavy per-project artifacts (`domains.json`, `icons/`) under `~/.bellona/projects/<id>/`.
pub fn project_data_dir(project_id: Uuid) -> PathBuf {
    crate::config_dir::config_root()
        .unwrap_or_else(|| PathBuf::from(".bellona"))
        .join("projects")
        .join(project_id.to_string())
}

/// Directory storing custom/restyled SVG icons for a project (`~/.bellona/projects/<id>/icons/`).
pub fn project_icons_dir(project_id: Uuid) -> PathBuf {
    project_data_dir(project_id).join("icons")
}

/// Path to the cached scanned domains file (`~/.bellona/projects/<id>/domains.json`).
pub fn project_domains_path(project_id: Uuid) -> PathBuf {
    project_data_dir(project_id).join("domains.json")
}

pub fn save_project_domains(project_id: Uuid, domains: &[DiscoveredDomain]) -> Result<()> {
    let path = project_domains_path(project_id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(domains)?;
    std::fs::write(path, json)?;
    Ok(())
}

pub fn load_project_domains(project_id: Uuid) -> Result<Vec<DiscoveredDomain>> {
    let path = project_domains_path(project_id);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudEnvironmentProvider {
    ClaudeCloud,
    CodexCloud,
}

impl CloudEnvironmentProvider {
    pub const ALL: [Self; 2] = [Self::ClaudeCloud, Self::CodexCloud];

    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeCloud => "Claude Cloud (claude.ai/code)",
            Self::CodexCloud => "Codex Cloud (codex cloud)",
        }
    }

    pub fn binary(self) -> &'static str {
        match self {
            Self::ClaudeCloud => "claude",
            Self::CodexCloud => "codex",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EnvironmentKind {
    Local,
    Ssh {
        host: String,
        #[serde(default)]
        user: String,
        #[serde(default = "default_ssh_port")]
        port: u16,
        #[serde(default)]
        identity_file: Option<String>,
    },
    Cloud {
        provider: CloudEnvironmentProvider,
        #[serde(default)]
        org: Option<String>,
        #[serde(default)]
        env_id: Option<String>,
    },
}

fn default_ssh_port() -> u16 {
    22
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvironmentEntry {
    pub id: Uuid,
    pub name: String,
    pub kind: EnvironmentKind,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub icon_color: Option<String>,
}

impl EnvironmentEntry {
    pub fn local_default() -> Self {
        Self {
            id: Uuid::nil(),
            name: "This PC (Local)".into(),
            kind: EnvironmentKind::Local,
            icon: Some("terminal".into()),
            icon_color: None,
        }
    }

    pub fn default_icon_key(&self) -> &'static str {
        match &self.kind {
            EnvironmentKind::Local => "terminal",
            EnvironmentKind::Ssh { .. } => "server",
            EnvironmentKind::Cloud { .. } => "cloud",
        }
    }

    pub fn effective_icon_key(&self) -> &str {
        self.icon
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.default_icon_key())
    }

    pub fn is_local(&self) -> bool {
        matches!(self.kind, EnvironmentKind::Local)
    }

    pub fn check_connection(&self) -> std::result::Result<(String, String), (String, String)> {
        match &self.kind {
            EnvironmentKind::Local => Ok((
                "Local machine ready".into(),
                std::env::consts::OS.to_string(),
            )),
            EnvironmentKind::Ssh {
                host, user, port, ..
            } => {
                if host.trim().is_empty() {
                    return Err((
                        "Missing SSH host".into(),
                        "Enter a hostname or SSH alias.".into(),
                    ));
                }
                let target = if user.trim().is_empty() {
                    host.trim().to_string()
                } else {
                    format!("{}@{}", user.trim(), host.trim())
                };
                match std::process::Command::new("ssh")
                    .args(["-G", "-p", &port.to_string(), &target])
                    .stdin(std::process::Stdio::null())
                    .output()
                {
                    Ok(out) if out.status.success() => Ok((
                        format!("SSH config resolved for {target}"),
                        format!("Port {port}"),
                    )),
                    Ok(out) => Err((
                        "SSH config check failed".into(),
                        String::from_utf8_lossy(&out.stderr).trim().to_string(),
                    )),
                    Err(e) => Err(("`ssh` binary not found".into(), e.to_string())),
                }
            }
            EnvironmentKind::Cloud { provider, .. } => {
                let bin = provider.binary();
                let found = std::env::var_os("PATH").is_some_and(|paths| {
                    std::env::split_paths(&paths).any(|dir| dir.join(bin).is_file())
                });
                if found {
                    Ok((
                        format!("{} CLI available", provider.label()),
                        format!("Found `{bin}` in PATH"),
                    ))
                } else {
                    Err((
                        format!("`{bin}` CLI not found"),
                        format!("Install `{bin}` and sign in to use {}.", provider.label()),
                    ))
                }
            }
        }
    }
}

/// An SSH host entry parsed from `~/.ssh/config` (and `Include`d files).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshHostPreset {
    pub alias: String,
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
}

/// Discovers configured SSH hosts from `~/.ssh/config` (and any `Include`d files).
pub fn discover_ssh_presets() -> Vec<SshHostPreset> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    read_ssh_presets_file(&home.join(".ssh/config"), &home, &mut out, 0);
    out
}

fn read_ssh_presets_file(path: &Path, home: &Path, out: &mut Vec<SshHostPreset>, depth: usize) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let mut active_indices: Vec<usize> = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, rest) = line
            .split_once(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or((line, ""));
        let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '=');
        match key.to_ascii_lowercase().as_str() {
            "host" => {
                active_indices.clear();
                for name in rest.split_whitespace() {
                    if name.contains(['*', '?', '!']) {
                        continue;
                    }
                    if let Some(existing_idx) = out.iter().position(|p| p.alias == name) {
                        active_indices.push(existing_idx);
                    } else {
                        out.push(SshHostPreset {
                            alias: name.to_string(),
                            host_name: None,
                            user: None,
                            port: None,
                            identity_file: None,
                        });
                        active_indices.push(out.len() - 1);
                    }
                }
            }
            "match" => {
                active_indices.clear();
            }
            "include" if depth < 4 => {
                for pattern in rest.split_whitespace() {
                    let expanded = if let Some(r) = pattern.strip_prefix("~/") {
                        home.join(r)
                    } else if Path::new(pattern).is_absolute() {
                        PathBuf::from(pattern)
                    } else {
                        home.join(".ssh").join(pattern)
                    };
                    for file in expand_ssh_glob(&expanded) {
                        read_ssh_presets_file(&file, home, out, depth + 1);
                    }
                }
            }
            "hostname" => {
                let val = rest.split_whitespace().next().unwrap_or("");
                if !val.is_empty() {
                    for &idx in &active_indices {
                        if out[idx].host_name.is_none() {
                            out[idx].host_name = Some(val.to_string());
                        }
                    }
                }
            }
            "user" => {
                let val = rest.split_whitespace().next().unwrap_or("");
                if !val.is_empty() {
                    for &idx in &active_indices {
                        if out[idx].user.is_none() {
                            out[idx].user = Some(val.to_string());
                        }
                    }
                }
            }
            "port" => {
                if let Ok(port) = rest.split_whitespace().next().unwrap_or("").parse::<u16>() {
                    for &idx in &active_indices {
                        if out[idx].port.is_none() {
                            out[idx].port = Some(port);
                        }
                    }
                }
            }
            "identityfile" => {
                let val = rest.trim_matches('"').trim();
                if !val.is_empty() {
                    for &idx in &active_indices {
                        if out[idx].identity_file.is_none() {
                            out[idx].identity_file = Some(val.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn expand_ssh_glob(pattern: &Path) -> Vec<PathBuf> {
    let name = pattern
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !name.contains('*') {
        return vec![pattern.to_path_buf()];
    }
    let (prefix, suffix) = name.split_once('*').unwrap_or((&name, ""));
    let Some(dir) = pattern.parent() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(prefix) && n.ends_with(suffix))
        })
        .collect();
    files.sort();
    files
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BellonaSettings {
    #[serde(default)]
    pub active_project: Option<Uuid>,
    #[serde(default)]
    pub projects: Vec<ProjectSettings>,
    #[serde(default)]
    pub agents: HashMap<Uuid, AgentConnection>,
    #[serde(default)]
    pub last_active_tab: String,
    #[serde(default)]
    pub theme_name: Option<String>,
    /// The font Bellona's interface uses; `None` is the bundled Inter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_font: Option<String>,
    /// The font for code, paths and logs; `None` is the bundled JetBrains Mono.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_font: Option<String>,
    #[serde(default)]
    pub environments: Vec<EnvironmentEntry>,
    #[serde(default)]
    pub active_environment: Option<Uuid>,
    #[serde(default)]
    pub disabled_skills: Vec<String>,
    #[serde(default)]
    pub skill_sources: Vec<crate::skills::SkillSourceEntry>,
    #[serde(default)]
    pub disabled_mcp_servers: Vec<String>,
    #[serde(default)]
    pub linked_project_ids: Vec<Uuid>,
}

impl Default for BellonaSettings {
    fn default() -> Self {
        let local = EnvironmentEntry::local_default();
        let local_id = local.id;
        Self {
            active_project: None,
            projects: Vec::new(),
            agents: HashMap::new(),
            last_active_tab: String::new(),
            theme_name: None,
            ui_font: None,
            code_font: None,
            environments: vec![local],
            active_environment: Some(local_id),
            disabled_skills: Vec::new(),
            skill_sources: Vec::new(),
            disabled_mcp_servers: Vec::new(),
            linked_project_ids: Vec::new(),
        }
    }
}

impl BellonaSettings {
    pub fn is_skill_disabled(&self, name: &str) -> bool {
        self.disabled_skills
            .iter()
            .any(|s| s.eq_ignore_ascii_case(name))
    }

    pub fn is_mcp_disabled(&self, name: &str) -> bool {
        self.disabled_mcp_servers
            .iter()
            .any(|s| s.eq_ignore_ascii_case(name))
    }

    pub fn toggle_mcp_enabled(&mut self, name: &str) {
        if self.is_mcp_disabled(name) {
            self.disabled_mcp_servers
                .retain(|s| !s.eq_ignore_ascii_case(name));
        } else {
            self.disabled_mcp_servers.push(name.to_string());
        }
    }

    pub fn toggle_skill_enabled(&mut self, name: &str) {
        if self.is_skill_disabled(name) {
            self.disabled_skills
                .retain(|s| !s.eq_ignore_ascii_case(name));
        } else {
            self.disabled_skills.push(name.to_string());
        }
    }

    pub fn ensure_local_environment(&mut self) {
        if !self.environments.iter().any(|e| e.is_local()) {
            self.environments
                .insert(0, EnvironmentEntry::local_default());
        }
        if self.active_environment.is_none() {
            self.active_environment = self.environments.first().map(|e| e.id);
        }
    }

    pub fn default_path() -> PathBuf {
        crate::config_dir::config_root()
            .unwrap_or_else(|| PathBuf::from(".bellona"))
            .join("settings.json")
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if !path.is_file() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)?;
        let mut settings: Self = serde_json::from_str(&raw)?;
        settings.ensure_local_environment();
        Ok(settings)
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn rovo_preset_requires_an_executable_and_keeps_the_discovered_path() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("local tools");
        std::fs::create_dir(&bin).unwrap();
        let find = || {
            detect_clis_in(bin.to_str().unwrap())
                .into_iter()
                .find(|c| c.id == "rovo")
        };
        assert!(find().is_none());
        let program = bin.join("rovo");
        std::fs::write(&program, "").unwrap();
        assert!(find().is_none());
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let preset = find().unwrap();
        assert_eq!(preset.path, Some(program));
        assert_eq!(preset.default_args, "acp");
    }

    #[test]
    fn settings_json_roundtrip() {
        let agent_id = Uuid::new_v4();
        let proj_id = Uuid::new_v4();
        let mut agents = HashMap::new();
        agents.insert(
            agent_id,
            AgentConnection {
                id: agent_id,
                name: "Claude Code".into(),
                agent_type: AgentConnectionType::LocalCli {
                    binary: "claude".into(),
                    args: vec!["-p".into()],
                    env: HashMap::new(),
                    command_template: None,
                },
                commands: vec![AgentCommand {
                    name: "fix".into(),
                    description: String::new(),
                    prompt: "Fix $ARGUMENTS".into(),
                }],
                skill_dirs: vec![".agents/skills".into()],
            },
        );
        let settings = BellonaSettings {
            active_project: Some(proj_id),
            projects: vec![ProjectSettings {
                id: proj_id,
                name: "bellona".into(),
                default_agent: Some(agent_id),
                available_agents: vec![agent_id],
                project_locations: vec![PathBuf::from("/tmp/bellona")],
                plugins: vec![],
                skills: vec![],
                rules: vec!["Always run cargo test".into()],
                routing_rules: vec![],
                compression_enabled: true,
                seatbelt_enabled: true,
                cow_worktrees_enabled: true,
                roles: RoleNames::default(),
                custom_svg_paths: RoleSvgPaths::default(),
                orchestrator: Default::default(),
            }],
            agents,
            last_active_tab: "Chat".to_owned(),
            theme_name: Some("Tokyo Night".to_owned()),
            ui_font: None,
            code_font: Some("Menlo".to_owned()),
            environments: vec![EnvironmentEntry::local_default()],
            active_environment: Some(Uuid::nil()),
            disabled_skills: vec!["legacy-skill".into()],
            skill_sources: vec![],
            disabled_mcp_servers: vec![],
            linked_project_ids: vec![],
        };

        let tmp = std::env::temp_dir().join(format!("bellona-settings-{}.json", Uuid::new_v4()));
        settings.save(&tmp).expect("save settings");
        let loaded = BellonaSettings::load(&tmp).expect("load settings");
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(settings, loaded);
    }

    #[test]
    fn agent_commands_are_optional_and_read_from_lines() {
        // Settings saved before commands existed still load.
        let old = r#"{"id":"11111111-1111-4111-8111-111111111111","name":"Codex",
            "agent_type":{"type":"local_cli","binary":"codex","args":[],"env":{}}}"#;
        let agent: AgentConnection = serde_json::from_str(old).unwrap();
        assert!(agent.commands.is_empty() && agent.skill_dirs.is_empty());
        assert!(!serde_json::to_string(&agent).unwrap().contains("commands"));

        let commands = AgentCommand::parse_lines("/fix: Fix $ARGUMENTS\n\n  review  \nbad name: x");
        let names: Vec<_> = commands
            .iter()
            .map(|c| (c.name.as_str(), c.prompt.as_str()))
            .collect();
        assert_eq!(names, [("fix", "Fix $ARGUMENTS"), ("review", "")]);
        assert_eq!(
            AgentCommand::to_lines(&commands),
            "fix: Fix $ARGUMENTS\nreview"
        );
    }
}
