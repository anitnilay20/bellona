//! The provider registry (`providers.toml`): which CLIs setup looks for and what each can do.

use std::sync::OnceLock;

use serde::Deserialize;

use crate::model::{AgentKind, Capability};

const REGISTRY: &str = include_str!("providers.toml");
const GIT_HOSTS: &str = include_str!("git_hosts.toml");

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ProviderInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub mono: Option<String>,
    pub binaries: Vec<String>,
    #[serde(default = "version_args")]
    pub version_args: Vec<String>,
    #[serde(default)]
    pub status_args: Vec<String>,
    #[serde(default)]
    pub signed_in_marker: Option<String>,
    #[serde(default)]
    pub signed_out_marker: Option<String>,
    pub login_hint: String,
    /// The CLI's own sign-in for a computer without a browser (see `providers.toml`).
    #[serde(default)]
    pub login_args: Vec<String>,
    #[serde(default)]
    pub default_args: Vec<String>,
    /// For a git host's CLI (`git_hosts.toml`): the hosts it serves.
    #[serde(default)]
    pub hosts: Vec<String>,
    /// For a git host's CLI: git's credential helper once it's signed in.
    #[serde(default)]
    pub credential_helper: Option<String>,
    /// Prompts its sign-in waits on that Enter answers with their default.
    #[serde(default)]
    pub enter_on: Vec<String>,
    #[serde(default)]
    caps: Vec<String>,
    #[serde(default)]
    pub sandboxes_itself: bool,
    #[serde(default)]
    kind: Option<String>,
    pub install_url: String,
}

fn version_args() -> Vec<String> {
    vec!["--version".into()]
}

impl ProviderInfo {
    /// What the CLI can do at all (before where it runs is considered).
    pub fn supports(&self, cap: Capability) -> bool {
        let key = match cap {
            Capability::Chat => "chat",
            Capability::RunWorkers => "run_workers",
            Capability::ScanProjects => "scan_projects",
            Capability::SlashCommands => "slash_commands",
            // Decided by `sandboxes_itself` and the OS.
            Capability::SandboxedOnMac => return true,
        };
        self.caps.iter().any(|c| c == key)
    }

    pub fn kind(&self) -> AgentKind {
        match self.kind.as_deref() {
            Some("protocol") => AgentKind::Protocol,
            Some("http") | Some("http_api") => AgentKind::HttpApi,
            _ => AgentKind::Cli,
        }
    }

    /// A review-only agent (no chat), such as a code-review CLI.
    pub fn review_only(&self) -> bool {
        !self.supports(Capability::Chat)
    }
}

#[derive(Deserialize)]
struct File {
    provider: Vec<ProviderInfo>,
}

/// Every provider, in the registry's order.
pub fn all() -> &'static [ProviderInfo] {
    static ALL: OnceLock<Vec<ProviderInfo>> = OnceLock::new();
    ALL.get_or_init(|| parse(REGISTRY).expect("providers.toml is valid"))
}

/// Parses a registry in `providers.toml`'s format.
pub fn parse(raw: &str) -> Result<Vec<ProviderInfo>, String> {
    toml::from_str::<File>(raw)
        .map(|f| f.provider)
        .map_err(|e| e.to_string())
}

/// The git hosts' CLIs (`git_hosts.toml`): what signs git in on a worker's computer.
pub fn git_hosts() -> &'static [ProviderInfo] {
    static ALL: OnceLock<Vec<ProviderInfo>> = OnceLock::new();
    ALL.get_or_init(|| parse(GIT_HOSTS).expect("git_hosts.toml is valid"))
}

/// The CLI that signs git in for `host` (`github.com` → GitHub CLI).
pub fn git_host(host: &str) -> Option<&'static ProviderInfo> {
    let host = host.to_lowercase();
    git_hosts().iter().find(|p| p.hosts.contains(&host))
}

/// An agent's or a git host's CLI, by its binary.
pub fn any_for_binary(binary: &str) -> Option<&'static ProviderInfo> {
    for_binary(binary).or_else(|| {
        let name = std::path::Path::new(binary)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(binary);
        git_hosts()
            .iter()
            .find(|p| p.binaries.iter().any(|b| b == name))
    })
}

pub fn get(id: &str) -> Option<&'static ProviderInfo> {
    all().iter().find(|p| p.id == id)
}

/// The provider a binary belongs to (`/opt/homebrew/bin/codex` → Codex CLI).
pub fn for_binary(binary: &str) -> Option<&'static ProviderInfo> {
    let name = std::path::Path::new(binary)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(binary);
    all().iter().find(|p| p.binaries.iter().any(|b| b == name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registry_parses_and_ids_are_unique() {
        let all = all();
        assert!(all.len() >= 6);
        let mut ids: Vec<&str> = all.iter().map(|p| p.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), all.len());
        assert!(all.iter().all(|p| !p.binaries.is_empty()));
    }

    #[test]
    fn git_hosts_sign_in_on_another_computer_and_are_not_agents() {
        let gh = git_host("GitHub.com").expect("github");
        assert_eq!(gh.binaries, ["gh"]);
        assert!(!gh.login_args.is_empty() && gh.credential_helper.is_some());
        assert!(git_host("gitlab.com").is_some());
        assert!(git_host("example.com").is_none());
        assert_eq!(
            any_for_binary("/usr/bin/gh").map(|p| p.id.as_str()),
            Some("github")
        );
        assert!(for_binary("gh").is_none());
    }

    #[test]
    fn a_review_only_cli_has_no_chat() {
        let cr = get("coderabbit").unwrap();
        assert!(cr.review_only());
        assert!(cr.supports(Capability::RunWorkers));
        assert_eq!(for_binary("/usr/local/bin/codex").unwrap().id, "codex");
    }

    #[test]
    fn claude_and_codex_can_sign_in_without_a_browser() {
        assert_eq!(get("codex").unwrap().login_args, ["login", "--device-auth"]);
        assert_eq!(get("claude").unwrap().login_args, ["auth", "login"]);
        assert!(get("aider").unwrap().login_args.is_empty());
    }
}
