//! What Bellona can do with an agent: the provider's own abilities AND what its kind and
//! where it runs allow. Unsupported ones are shown struck through, never hidden.

use std::collections::BTreeSet;

use crate::model::{AgentKind, Capability, RunsOn};
use crate::providers::ProviderInfo;

/// The capabilities an agent has, in display order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CapabilitySet {
    on: BTreeSet<Capability>,
    /// The provider brings its own sandbox (the badge reads "Sandboxes itself").
    pub sandboxes_itself: bool,
}

impl CapabilitySet {
    pub fn has(&self, cap: Capability) -> bool {
        self.on.contains(&cap)
    }

    pub fn is_empty(&self) -> bool {
        self.on.is_empty()
    }

    /// Every capability with whether it's supported.
    pub fn all(&self) -> impl Iterator<Item = (Capability, bool)> + '_ {
        Capability::ALL.into_iter().map(|c| (c, self.has(c)))
    }

    /// A default agent must chat and run workers.
    pub fn can_be_default(&self) -> bool {
        self.has(Capability::Chat) && self.has(Capability::RunWorkers)
    }

    /// The badge's text: "Sandboxes itself" in place of the macOS sandbox when it does.
    pub fn badge(&self, cap: Capability) -> &'static str {
        if cap == Capability::SandboxedOnMac && self.sandboxes_itself {
            "Sandboxes itself"
        } else {
            cap.label()
        }
    }

    /// The tooltip for a badge.
    pub fn why(&self, cap: Capability) -> String {
        if cap == Capability::SandboxedOnMac && self.sandboxes_itself {
            "This agent brings its own sandbox; the macOS sandbox is not applied on top".into()
        } else if self.has(cap) {
            format!("{} is supported", cap.label())
        } else {
            format!("{} is not supported yet for this agent", cap.label())
        }
    }
}

/// The kind × where-it-runs matrix (what Bellona supports today).
fn matrix(kind: AgentKind, runs_on: &RunsOn) -> &'static [Capability] {
    use Capability::*;
    match (kind, runs_on) {
        (AgentKind::Cli, RunsOn::LocalMac) => &[
            Chat,
            RunWorkers,
            ScanProjects,
            SlashCommands,
            SandboxedOnMac,
        ],
        (AgentKind::Cli, RunsOn::SshHost(_)) => &[Chat, RunWorkers, SlashCommands],
        (AgentKind::Cli, RunsOn::CloudEnv(_)) => &[RunWorkers],
        (AgentKind::HttpApi, _) => &[RunWorkers],
        (AgentKind::Protocol, RunsOn::LocalMac) => &[Chat, RunWorkers, SandboxedOnMac],
        (AgentKind::Protocol, _) => &[],
    }
}

/// What an agent of `kind` on `runs_on` can do, given its provider if known, on this OS.
pub fn capabilities(
    kind: AgentKind,
    runs_on: &RunsOn,
    provider: Option<&ProviderInfo>,
) -> CapabilitySet {
    capabilities_on(kind, runs_on, provider, cfg!(target_os = "macos"))
}

/// [`capabilities`] for a given OS (`macos`: whether the macOS sandbox exists).
pub fn capabilities_on(
    kind: AgentKind,
    runs_on: &RunsOn,
    provider: Option<&ProviderInfo>,
    macos: bool,
) -> CapabilitySet {
    let sandboxes_itself = provider.is_some_and(|p| p.sandboxes_itself);
    let on = matrix(kind, runs_on)
        .iter()
        .copied()
        .filter(|c| provider.is_none_or(|p| p.supports(*c)))
        .filter(|c| *c != Capability::SandboxedOnMac || (macos && !sandboxes_itself))
        .collect();
    CapabilitySet {
        on,
        sandboxes_itself: sandboxes_itself
            && matrix(kind, runs_on).contains(&Capability::SandboxedOnMac),
    }
}

/// Whether Bellona can test this combination today.
pub fn testable(kind: AgentKind, runs_on: &RunsOn) -> bool {
    match (kind, runs_on) {
        (AgentKind::Protocol, RunsOn::LocalMac) => true,
        (AgentKind::Protocol, _) => false,
        (AgentKind::Cli, RunsOn::CloudEnv(_)) => false,
        _ => true,
    }
}

/// The note under the capability preview.
pub fn note(kind: AgentKind, runs_on: &RunsOn) -> &'static str {
    match (kind, runs_on) {
        (AgentKind::HttpApi, _) => {
            "HTTP API agents can run workers but can\u{2019}t chat yet, scan projects or take \
             slash commands. Bellona says so here instead of letting you find out later."
        }
        (AgentKind::Protocol, r) if !r.is_local() => {
            "Protocol agents only run over stdio on this Mac today. Saved remotely they \
             can\u{2019}t do anything yet."
        }
        (_, RunsOn::SshHost(_)) => {
            "On an SSH host the agent can chat and run workers; project scans and the macOS \
             sandbox stay local."
        }
        (_, RunsOn::CloudEnv(_)) => {
            "A cloud agent can run workers only; dispatch and results flow through the \
             environment."
        }
        _ => {
            "A local CLI gets every capability. The macOS sandbox applies unless the agent \
             sandboxes itself."
        }
    }
}

/// What "Test connection" does, in words.
pub fn test_explainer(kind: AgentKind, runs_on: &RunsOn) -> &'static str {
    match (kind, runs_on) {
        (AgentKind::Cli, RunsOn::LocalMac) => {
            "Runs the binary with --version using the same PATH your agents get, then checks \
             sign-in if the CLI exposes it."
        }
        (AgentKind::Cli, RunsOn::SshHost(_)) => {
            "Opens an SSH session to the host and runs the remote binary with --version."
        }
        (AgentKind::Cli, RunsOn::CloudEnv(_)) => {
            "Cloud environments can\u{2019}t be tested from here yet; the first dispatch \
             checks it."
        }
        (AgentKind::HttpApi, _) => {
            "Pings /models on the base URL with the secret from your env var or Keychain. The \
             secret is not echoed."
        }
        (AgentKind::Protocol, _) => {
            "Starts the command, performs the protocol handshake over stdio, and lists the \
             tools it offers."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers;

    fn on(set: &CapabilitySet) -> Vec<Capability> {
        set.all().filter(|(_, ok)| *ok).map(|(c, _)| c).collect()
    }

    #[test]
    fn a_local_cli_gets_everything_its_provider_can_do() {
        let codex = providers::get("codex");
        let set = capabilities_on(AgentKind::Cli, &RunsOn::LocalMac, codex, true);
        assert_eq!(on(&set), Capability::ALL.to_vec());
        assert!(set.can_be_default());
    }

    #[test]
    fn a_self_sandboxing_cli_drops_the_macos_sandbox_and_says_why() {
        let claude = providers::get("claude");
        let set = capabilities_on(AgentKind::Cli, &RunsOn::LocalMac, claude, true);
        assert!(!set.has(Capability::SandboxedOnMac));
        assert_eq!(set.badge(Capability::SandboxedOnMac), "Sandboxes itself");
    }

    #[test]
    fn no_macos_no_sandbox() {
        let set = capabilities_on(AgentKind::Cli, &RunsOn::LocalMac, None, false);
        assert!(!set.has(Capability::SandboxedOnMac));
        assert!(!set.sandboxes_itself);
    }

    #[test]
    fn a_review_only_cli_cannot_be_a_default() {
        let cr = providers::get("coderabbit");
        let set = capabilities_on(AgentKind::Cli, &RunsOn::LocalMac, cr, true);
        assert!(!set.has(Capability::Chat));
        assert!(!set.can_be_default());
    }

    #[test]
    fn protocol_over_ssh_can_do_nothing_and_cannot_be_tested() {
        let ssh = RunsOn::SshHost("build-box".into());
        let set = capabilities_on(AgentKind::Protocol, &ssh, None, true);
        assert!(set.is_empty());
        assert!(!testable(AgentKind::Protocol, &ssh));
        assert!(testable(AgentKind::HttpApi, &ssh));
    }

    #[test]
    fn matrix_matches_the_prototype() {
        let ssh = RunsOn::SshHost("h".into());
        let cloud = RunsOn::CloudEnv("c".into());
        use Capability::*;
        assert_eq!(
            on(&capabilities_on(AgentKind::Cli, &ssh, None, true)),
            vec![Chat, RunWorkers, SlashCommands]
        );
        assert_eq!(
            on(&capabilities_on(AgentKind::Cli, &cloud, None, true)),
            vec![RunWorkers]
        );
        assert_eq!(
            on(&capabilities_on(
                AgentKind::HttpApi,
                &RunsOn::LocalMac,
                None,
                true
            )),
            vec![RunWorkers]
        );
        assert_eq!(
            on(&capabilities_on(
                AgentKind::Protocol,
                &RunsOn::LocalMac,
                None,
                true
            )),
            vec![Chat, RunWorkers, SandboxedOnMac]
        );
    }
}
