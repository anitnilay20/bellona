//! Setup's data: agents (what they are × where they run), what Bellona found on this Mac,
//! and the project being set up (a draft until Launch).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Seconds since the Unix epoch.
pub type Timestamp = i64;

/// An environment in Settings › Environments (an SSH host or a cloud environment).
pub type EnvId = String;

/// An agent's id in Bellona's settings.
pub type AgentId = String;

/// A provider in the registry (`claude`, `codex`, …).
pub type ProviderId = String;

/// What an agent is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    /// A command-line agent.
    #[default]
    Cli,
    /// An HTTP API (Anthropic, OpenAI-compatible, …).
    HttpApi,
    /// A protocol server (MCP / ACP) over stdio.
    Protocol,
}

impl AgentKind {
    pub const ALL: [Self; 3] = [Self::Cli, Self::HttpApi, Self::Protocol];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cli => "Command-line agent",
            Self::HttpApi => "HTTP API",
            Self::Protocol => "Protocol (MCP / ACP)",
        }
    }
}

/// Where an agent runs. Hosts live in Settings › Environments and are referenced here.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", content = "env", rename_all = "snake_case")]
pub enum RunsOn {
    #[default]
    LocalMac,
    SshHost(EnvId),
    CloudEnv(EnvId),
}

impl RunsOn {
    pub fn label(&self) -> &'static str {
        match self {
            Self::LocalMac => "This Mac",
            Self::SshHost(_) => "SSH host",
            Self::CloudEnv(_) => "Cloud environment",
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Self::LocalMac)
    }
}

/// Something Bellona can do with an agent today.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Chat,
    RunWorkers,
    ScanProjects,
    SlashCommands,
    SandboxedOnMac,
}

impl Capability {
    pub const ALL: [Self; 5] = [
        Self::Chat,
        Self::RunWorkers,
        Self::ScanProjects,
        Self::SlashCommands,
        Self::SandboxedOnMac,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Chat => "Chat",
            Self::RunWorkers => "Run workers",
            Self::ScanProjects => "Scan projects",
            Self::SlashCommands => "Slash commands",
            Self::SandboxedOnMac => "Sandboxed on macOS",
        }
    }
}

/// Whether a CLI is signed in to its provider, as far as Bellona can tell without
/// signing in itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignIn {
    SignedIn,
    NeedsSignIn,
    #[default]
    Unknown,
}

impl SignIn {
    pub fn label(self) -> &'static str {
        match self {
            Self::SignedIn => "signed in",
            Self::NeedsSignIn => "needs sign-in",
            Self::Unknown => "sign-in unknown",
        }
    }
}

/// The result of the last connection test.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Verification {
    /// Never tested, or a combination that can't be tested yet (saved on purpose).
    #[default]
    Unverified,
    Probing,
    Ok {
        version: String,
        sign_in: SignIn,
        /// What the test found, for the verify row (`/models answered in 240 ms · 3 models`).
        #[serde(default)]
        detail: String,
    },
    Warn {
        reason: WarnReason,
    },
    Failed {
        reason: FailReason,
    },
}

impl Verification {
    /// Only a passing test counts as verified (for Continue and project defaults).
    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Ok { .. })
    }

    /// Added to Bellona: verified, or found but needing sign-in.
    pub fn is_added(&self) -> bool {
        matches!(self, Self::Ok { .. } | Self::Warn { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum WarnReason {
    /// Found, but signed out: the user runs `login_cmd` in Terminal, then re-tests.
    NotSignedIn { version: String, login_cmd: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum FailReason {
    NotFound {
        looked_at: PathBuf,
    },
    Http {
        status: u16,
        hint: String,
    },
    Handshake {
        detail: String,
    },
    Offline,
    /// Anything else (a timeout, a process that wouldn't start), in words.
    Other {
        detail: String,
    },
}

/// A value in an agent's environment overrides.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum EnvValue {
    Plain(String),
    EnvVar(String),
    Keychain(String),
}

impl EnvValue {
    /// `env:NAME` and `keychain:item` are references; anything else is a plain value.
    pub fn parse(raw: &str) -> Self {
        let raw = raw.trim();
        if let Some(name) = raw.strip_prefix("env:") {
            Self::EnvVar(name.trim().to_string())
        } else if let Some(item) = raw.strip_prefix("keychain:") {
            Self::Keychain(item.trim().to_string())
        } else {
            Self::Plain(raw.to_string())
        }
    }

    /// As the user types it (`env:NAME`, `keychain:item`, or the value).
    pub fn display(&self) -> String {
        match self {
            Self::Plain(v) => v.clone(),
            Self::EnvVar(n) => format!("env:{n}"),
            Self::Keychain(i) => format!("keychain:{i}"),
        }
    }
}

/// Where a secret is read from at run time. Never a plain value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "name", rename_all = "snake_case")]
pub enum SecretRef {
    EnvVar(String),
    Keychain(String),
}

impl SecretRef {
    /// `env:NAME` or `keychain:item`; a bare name is an environment variable.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        Some(match EnvValue::parse(raw) {
            EnvValue::Keychain(i) => Self::Keychain(i),
            EnvValue::EnvVar(n) | EnvValue::Plain(n) => Self::EnvVar(n),
        })
    }

    pub fn display(&self) -> String {
        match self {
            Self::EnvVar(n) => format!("env:{n}"),
            Self::Keychain(i) => format!("keychain:{i}"),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::EnvVar(n) | Self::Keychain(n) => n,
        }
    }
}

/// HTTP API dialects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dialect {
    #[default]
    OpenAiCompatible,
    Anthropic,
}

impl Dialect {
    pub fn label(self) -> &'static str {
        match self {
            Self::OpenAiCompatible => "OpenAI-compatible",
            Self::Anthropic => "Anthropic",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliCfg {
    pub binary: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub command_template: Option<String>,
    #[serde(default)]
    pub env: Vec<(String, EnvValue)>,
    /// On an SSH host: where it works.
    #[serde(default)]
    pub remote_dir: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpCfg {
    pub dialect: Dialect,
    pub base_url: String,
    pub model: String,
    pub secret: SecretRef,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    #[default]
    Stdio,
    Http,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtoCfg {
    pub transport: Transport,
    pub command: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlashCommand {
    pub name: String,
    #[serde(default)]
    pub template: String,
}

/// An agent as setup and Settings › Agents see it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSpec {
    pub id: AgentId,
    pub display_name: String,
    #[serde(default)]
    pub provider: Option<ProviderId>,
    pub kind: AgentKind,
    #[serde(default)]
    pub runs_on: RunsOn,
    #[serde(default)]
    pub cli: Option<CliCfg>,
    #[serde(default)]
    pub http: Option<HttpCfg>,
    #[serde(default)]
    pub protocol: Option<ProtoCfg>,
    #[serde(default)]
    pub slash_commands: Vec<SlashCommand>,
    #[serde(default)]
    pub skill_dirs: Vec<PathBuf>,
    #[serde(default)]
    pub verification: Verification,
    #[serde(default)]
    pub verified_at: Option<Timestamp>,
    /// Its slot in the identity palette, assigned once and kept.
    #[serde(default)]
    pub color_slot: Option<u8>,
}

impl AgentSpec {
    /// A new agent of `kind` on this Mac, untested.
    pub fn new(id: impl Into<AgentId>, name: impl Into<String>, kind: AgentKind) -> Self {
        Self {
            id: id.into(),
            display_name: name.into(),
            provider: None,
            kind,
            runs_on: RunsOn::LocalMac,
            cli: (kind == AgentKind::Cli).then(CliCfg::default),
            http: None,
            protocol: (kind == AgentKind::Protocol).then(ProtoCfg::default),
            slash_commands: Vec::new(),
            skill_dirs: Vec::new(),
            verification: Verification::Unverified,
            verified_at: None,
            color_slot: None,
        }
    }
}

/// A CLI from the provider registry, found on this Mac or not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedCli {
    pub provider: ProviderId,
    pub binary: PathBuf,
    pub version: Option<String>,
    pub sign_in: SignIn,
    pub found: bool,
    pub install_url: String,
}

/// Which page of the project setup the draft is on ("k of 6").
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStep {
    #[default]
    Folder,
    Domains,
    Routing,
    Safety,
    Units,
    Review,
}

impl ProjectStep {
    pub const ALL: [Self; 6] = [
        Self::Folder,
        Self::Domains,
        Self::Routing,
        Self::Safety,
        Self::Units,
        Self::Review,
    ];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Folder => "Folder",
            Self::Domains => "Scan & Domains",
            Self::Routing => "Agents & routing",
            Self::Safety => "Safety & budget",
            Self::Units => "Units & icons",
            Self::Review => "Review & launch",
        }
    }

    pub fn next(self) -> Option<Self> {
        Self::ALL.get(self.index() + 1).copied()
    }

    pub fn prev(self) -> Option<Self> {
        self.index().checked_sub(1).map(|i| Self::ALL[i])
    }
}

/// A draft is keyed by its folder, with the git remote to find it again after a move.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftKey {
    pub path: PathBuf,
    #[serde(default)]
    pub remote: Option<String>,
}

/// What the chosen folder already has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ExistingState {
    #[default]
    None,
    Onboarded {
        domains: usize,
        default_agent: Option<String>,
    },
    BrokenJson {
        line: usize,
        msg: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderInfo {
    pub is_git: bool,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub remote: Option<String>,
    pub file_count: usize,
    #[serde(default)]
    pub stack_hints: Vec<String>,
    #[serde(default)]
    pub existing: ExistingState,
}

/// Where the Domains came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanSource {
    Manifest,
    Ai,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ScanState {
    #[default]
    NotRun,
    Running {
        agent: AgentId,
    },
    Done {
        source: ScanSource,
    },
    /// The AI scan failed; the manifest scan's Domains stand.
    FellBack {
        error: String,
    },
    Failed {
        error: String,
    },
}

/// The autonomy levels, least to most.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Autonomy {
    ReadOnlyPlan,
    AskOnWrite,
    #[default]
    ScopedAutoApprove,
    FullAccess,
}

impl Autonomy {
    pub const ALL: [Self; 4] = [
        Self::ReadOnlyPlan,
        Self::AskOnWrite,
        Self::ScopedAutoApprove,
        Self::FullAccess,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnlyPlan => "Read-only plan",
            Self::AskOnWrite => "Ask on write",
            Self::ScopedAutoApprove => "Scoped auto-approve",
            Self::FullAccess => "Full access",
        }
    }
}

/// An area of the repository one Coordinator owns.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Domain {
    pub name: String,
    pub globs: Vec<String>,
    pub file_count: usize,
    /// Index into the Domain palette, kept once saved.
    pub colour_slot: u8,
    #[serde(default)]
    pub autonomy_override: Option<Autonomy>,
    #[serde(default)]
    pub cap_override: Option<u32>,
    #[serde(default)]
    pub workers_override: Option<u8>,
    #[serde(default)]
    pub ask_before_merge: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RuleSource {
    User,
    Suggested { by: String, why: String },
}

/// "When the task touches X, use agent Y."
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingRule {
    pub when: String,
    pub agent: AgentId,
    pub source: RuleSource,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafetyConfig {
    /// `None`: the macOS sandbox isn't available here.
    pub sandbox: Option<bool>,
    pub worktree_per_worker: bool,
    pub protected_paths: Vec<String>,
    pub review_agent: Option<AgentId>,
    pub autonomy: Autonomy,
    pub daily_cap_usd: Option<u32>,
    pub max_workers: u8,
}

impl Default for SafetyConfig {
    fn default() -> Self {
        Self {
            sandbox: cfg!(target_os = "macos").then_some(true),
            worktree_per_worker: true,
            protected_paths: vec![
                ".env*".into(),
                "**/*.pem".into(),
                ".github/workflows/**".into(),
            ],
            review_agent: None,
            autonomy: Autonomy::ScopedAutoApprove,
            daily_cap_usd: Some(25),
            max_workers: 4,
        }
    }
}

/// Orchestrator, Coordinator, Worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitTier {
    Orchestrator,
    Coordinator,
    Worker,
}

impl UnitTier {
    pub const ALL: [Self; 3] = [Self::Orchestrator, Self::Coordinator, Self::Worker];

    pub fn label(self) -> &'static str {
        match self {
            Self::Orchestrator => "Orchestrator",
            Self::Coordinator => "Coordinator",
            Self::Worker => "Worker",
        }
    }

    /// The name a new project gives this tier (the Ship set): Captain, Mate, Bot.
    pub fn default_name(self) -> &'static str {
        match self {
            Self::Orchestrator => "Captain",
            Self::Coordinator => "Mate",
            Self::Worker => "Bot",
        }
    }

    pub fn file_stem(self) -> &'static str {
        match self {
            Self::Orchestrator => "orchestrator",
            Self::Coordinator => "coordinator",
            Self::Worker => "worker",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UnitIcon {
    #[default]
    Default,
    Uploaded {
        path: PathBuf,
    },
    Restyled {
        original: PathBuf,
        restyled: PathBuf,
        by: AgentId,
        /// Showing the original again ("Use original"); the restyle is kept.
        #[serde(default)]
        use_original: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitSpec {
    pub tier: UnitTier,
    pub name: String,
    pub icon: UnitIcon,
}

impl UnitSpec {
    pub fn defaults() -> [Self; 3] {
        UnitTier::ALL.map(|tier| Self {
            tier,
            name: tier.default_name().to_string(),
            icon: UnitIcon::Default,
        })
    }
}

/// A file found in the repo that setup can bring in (rules, MCP config, skills).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportFile {
    /// Relative to the project.
    pub path: PathBuf,
    pub what: String,
    pub ticked: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPlan {
    pub files: Vec<ImportFile>,
}

/// A project being set up. Nothing in the repo changes until Launch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectDraft {
    pub key: DraftKey,
    pub step: ProjectStep,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub folder: Option<FolderInfo>,
    #[serde(default)]
    pub scan: ScanState,
    #[serde(default)]
    pub domains: Vec<Domain>,
    /// The user changed the Domains: a later AI scan asks before replacing them.
    #[serde(default)]
    pub domains_edited: bool,
    #[serde(default)]
    pub allowed_agents: Vec<AgentId>,
    #[serde(default)]
    pub default_agent: Option<AgentId>,
    #[serde(default)]
    pub rules: Vec<RoutingRule>,
    #[serde(default)]
    pub suggestions: Vec<RoutingRule>,
    #[serde(default)]
    pub safety: SafetyConfig,
    #[serde(default = "UnitSpec::defaults")]
    pub units: [UnitSpec; 3],
    #[serde(default)]
    pub import: ImportPlan,
    #[serde(default = "yes")]
    pub compression: bool,
    #[serde(default)]
    pub updated_at: Timestamp,
}

fn yes() -> bool {
    true
}

impl ProjectDraft {
    pub fn new(path: PathBuf) -> Self {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        Self {
            key: DraftKey { path, remote: None },
            step: ProjectStep::Folder,
            name,
            folder: None,
            scan: ScanState::NotRun,
            domains: Vec::new(),
            domains_edited: false,
            allowed_agents: Vec::new(),
            default_agent: None,
            rules: Vec::new(),
            suggestions: Vec::new(),
            safety: SafetyConfig::default(),
            units: UnitSpec::defaults(),
            import: ImportPlan::default(),
            compression: true,
            updated_at: 0,
        }
    }
}
