//! What setup needs from the app it runs in. The app owns storage (personal settings,
//! the project registry), secrets, SSH hosts and how an agent is started; setup owns the
//! screens and the draft. Install one with [`install`].

use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{App, Global};
use onboarding_core::verify::{self, SshTarget};
use onboarding_core::{AgentId, AgentSpec, EnvId, ProjectDraft};

/// An onboarded project, as Settings › Projects and the start-page rule see it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub domains: usize,
    pub default_agent: Option<AgentId>,
    pub allowed: Vec<AgentId>,
    pub rules: Vec<(String, AgentId)>,
    pub sandbox: bool,
    /// Domain names, in order (for the colour chips).
    pub domain_names: Vec<String>,
    /// One line for the Safety & budget section ("Scoped auto-approve · $25/day · …").
    pub safety_line: String,
    /// Worker worktrees on disk, for the remove confirm.
    pub worktrees: usize,
}

impl ProjectSummary {
    /// Agents its rules or default point at that Bellona no longer has.
    pub fn dangling(&self, agents: &[AgentSpec]) -> Vec<AgentId> {
        let known = |id: &AgentId| agents.iter().any(|a| &a.id == id);
        let mut out: Vec<AgentId> = self
            .rules
            .iter()
            .map(|(_, a)| a.clone())
            .chain(self.default_agent.clone())
            .filter(|a| !known(a))
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

/// A host from Settings › Environments an agent can run on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvChoice {
    pub id: EnvId,
    pub label: String,
    pub ssh: Option<SshTarget>,
}

/// What removing an agent does to the projects that use it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoveChoice {
    /// Make this agent the default there and drop the removed one's rules.
    Replace(AgentId),
    /// Keep the rules; they're skipped until an agent with this id returns.
    KeepRules,
}

/// Tests one agent connection on a background thread (see [`onboarding_core::verify::test`]).
pub type Tester = fn(
    &AgentSpec,
    &dyn verify::Host,
    &mut dyn FnMut(verify::VerifyEvent),
) -> onboarding_core::Verification;

pub trait SetupHost: 'static {
    /// Finds agent CLIs; runs on a background thread.
    fn detector(&self) -> fn() -> Vec<onboarding_core::DetectedCli> {
        onboarding_core::detect::scan
    }
    /// Tests a connection; runs on a background thread.
    fn tester(&self) -> Tester {
        |spec, host, on| verify::test(spec, host, on)
    }

    /// Every agent Bellona has, with its last test result.
    fn agents(&self, cx: &App) -> Vec<AgentSpec>;
    /// Adds or updates an agent (matched by id).
    fn save_agent(&self, spec: &AgentSpec, cx: &mut App) -> Result<(), String>;
    fn remove_agent(&self, id: &str, choice: RemoveChoice, cx: &mut App) -> Result<(), String>;
    fn projects(&self, cx: &App) -> Vec<ProjectSummary>;
    /// Removes Bellona's data for a project. The repo itself is never touched, and
    /// worktrees only when `delete_worktrees`.
    fn remove_project(&self, id: &str, delete_worktrees: bool, cx: &mut App) -> Result<(), String>;
    /// SSH hosts from Settings › Environments.
    fn environments(&self, cx: &App) -> Vec<EnvChoice>;
    /// Where personal setup state (drafts) lives.
    fn config_dir(&self) -> PathBuf;
    /// `.bellona/project.json` for the draft, in the app's own schema.
    fn project_json(&self, draft: &ProjectDraft, agents: &[AgentSpec]) -> String;
    /// Registers the launched project in personal settings (after the repo files are
    /// written). Returns the project's id.
    fn register_project(&self, draft: &ProjectDraft, cx: &mut App) -> Result<String, String>;
    /// The command that runs `spec` once, non-interactively, with `prompt`, in `cwd`
    /// (the AI scan, Restyle). `None`: this agent can't be run that way.
    fn agent_command(&self, spec: &AgentSpec, prompt: &str, cwd: &Path) -> Option<Command>;
    /// Secrets, HTTP and SSH for connection tests, usable from a background thread.
    fn verify_host(&self, cx: &App) -> Arc<dyn verify::Host + Send + Sync>;
    /// The project the app has selected.
    fn active_project(&self, _cx: &App) -> Option<String> {
        None
    }
    /// A draft for an existing project, so setup can edit it in place. `None`: the
    /// project can't be edited that way (its settings are opened instead).
    fn draft_for_project(&self, _id: &str, _cx: &App) -> Option<ProjectDraft> {
        None
    }
    /// Unix seconds now (fixtures use a fixed clock).
    fn now(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or_default()
    }
}

/// The installed host.
#[derive(Clone)]
pub struct HostHandle(pub Rc<dyn SetupHost>);

impl Global for HostHandle {}

pub fn install(host: Rc<dyn SetupHost>, cx: &mut App) {
    cx.set_global(HostHandle(host));
}

/// The installed host. Panics when none is: every setup screen needs one.
pub fn host(cx: &App) -> Rc<dyn SetupHost> {
    cx.global::<HostHandle>().0.clone()
}

/// What a setup screen asks the app to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupEvent {
    /// Open the Terminal panel, in `cwd`, with `command` typed (not run).
    OpenTerminal {
        cwd: Option<PathBuf>,
        command: Option<String>,
    },
    /// Open a read-only Terminal tab called `title` showing `lines`; [`Self::LogLine`]s
    /// that follow go to it.
    OpenLog {
        title: String,
        cwd: Option<PathBuf>,
        lines: Vec<String>,
    },
    /// One more line for the tab [`Self::OpenLog`] opened last.
    LogLine(String),
    /// Show the Command Center for the project at `path`; `first_task` focuses the
    /// composer with the first-task suggestions.
    OpenCommandCenter {
        path: PathBuf,
        first_task: bool,
    },
    OpenIde {
        path: PathBuf,
    },
    /// Settings › Environments (to add an SSH host).
    OpenEnvironments,
    /// Setup was left; the app returns to where the user was.
    Quit,
    /// Agents were added, changed or removed (the rail badge, pickers).
    AgentsChanged,
    ProjectsChanged,
    /// Open setup on the Agents step (`manual`: the Add-manually form).
    AddAgent {
        manual: bool,
    },
    /// Open setup on a new project's Folder step.
    AddProject,
    /// Open setup on `step` for an existing project, editing it in place.
    EditProject {
        id: String,
        step: onboarding_core::ProjectStep,
    },
}
