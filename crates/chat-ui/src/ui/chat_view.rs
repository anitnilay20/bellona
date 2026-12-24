//! The chat screen: owns the Claude Code process for the current conversation, folds its
//! events into a [`Transcript`], and renders transcript, requests, composer and sidebar.
//!
//! One process runs per conversation. It starts when the chat opens (so the model list
//! and slash commands are known), and again with `--resume` when the conversation
//! continues after it stopped, after an effort change, or when a past session is opened.

mod agent_settings;
mod attachments;
mod commands;
mod composer;
mod places;
mod plugin_toggles;
mod process;
mod providers;
mod questions;
mod sending;

// Helpers the split modules share, and the model list the rest of the UI reads.
use commands::slash_command;
pub use providers::default_models_for;
use providers::{parse_initialize_models, save_cached_provider_models};

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use gpui_kit::component::input::{
    InputEvent, InputState, MoveToEnd, TextDecoration, TextareaState,
};
use gpui_kit::component::message_scroller::MessageScrollerState;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::actions::*;
use crate::chat_core::agent::{
    self, Agent, AgentEvent, AgentKind, AgentUpdate, Capabilities, ExtraCommands,
};
use crate::chat_core::dictation::{self, Dictation, DictationEvent};
use crate::chat_core::history::{self, SessionSummary};
use crate::chat_core::plugins::{self, McpServer, PluginInfo};
use crate::chat_core::protocol::{ImageData, PermissionAnswer};
use crate::chat_core::transcript::{Entry, NoticeKind, Transcript};
use crate::chat_core::{AgentOptions, Environment};
use crate::settings::ChatSettings;

/// A model Claude Code offers (from its `initialize` reply).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelChoice {
    /// What to pass to `--model` / `set_model` (`default`, `opus`, …).
    pub value: String,
    pub display_name: String,
    pub description: String,
    pub resolved: Option<String>,
    pub efforts: Vec<String>,
}

/// A slash command.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandInfo {
    pub name: String,
    pub description: String,
    pub argument_hint: String,
    pub kind: CommandKind,
}

/// Where a slash command comes from, which also decides who carries it out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CommandKind {
    /// The chat's own (`/clear`, `/model`), for every agent.
    App,
    /// Configured for the agent: the chat sends its prompt.
    Configured,
    /// The agent's own.
    #[default]
    Agent,
    /// A skill from a configured folder: the chat sends its instructions.
    Skill,
}

impl CommandKind {
    /// A short tag for the menu.
    pub fn tag(self) -> &'static str {
        match self {
            CommandKind::App => "chat",
            CommandKind::Configured => "custom",
            CommandKind::Agent => "",
            CommandKind::Skill => "skill",
        }
    }
}

/// An image waiting to be sent.
#[derive(Clone)]
pub struct Attachment {
    pub name: String,
    pub image: Arc<Image>,
    pub data: ImageData,
}

/// Events for a host.
#[derive(Clone, Debug)]
pub enum ChatEvent {
    /// The conversation's title changed (new chat, first message, opened a session).
    TitleChanged,
    /// The user clicked a file in a tool card or the Changes panel (with
    /// [`ChatOptions::file_links`] on). `line` is 1-based.
    OpenFile { path: PathBuf, line: Option<u32> },
    /// Claude ran a shell command (its Bash tool): once when it starts (`output: None`)
    /// and once when it ends. Claude Code reports output only at the end.
    Command {
        id: String,
        command: String,
        output: Option<String>,
        failed: bool,
    },
    /// A local web address (`http://localhost:5173/`) appeared in a command's output or
    /// a reply: a dev server Claude started, most likely. Sent once per address.
    LocalServer(String),
    /// The user picked another provider + model before sending the first message.
    ProviderSelected(String),
    /// The agent reported how much of its usage window is used (Claude Code's
    /// `rate_limit_info`, as sent).
    UsageLimit(serde_json::Value),
}

/// A provider and its models, offered in the model picker before a conversation starts.
#[derive(Clone, Debug)]
pub struct ProviderModels {
    pub id: String,
    pub name: String,
    pub agent: AgentOptions,
    pub models: Vec<ModelChoice>,
}

/// An environment configured by the host app (e.g. Bellona Settings).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfiguredEnvironment {
    pub label: String,
    pub subtitle: Option<String>,
    pub environment: Environment,
}

/// Starts the agent of an [`AttachedAgent`] (again after a reconnect).
pub type ConnectAgent =
    Arc<dyn Fn() -> anyhow::Result<(Arc<dyn Agent>, agent::Updates)> + Send + Sync>;

/// An agent the host runs, that the chat shows and writes to instead of starting its
/// own (a Bellona worker): `connect` gives its updates from the start, and what the
/// chat can offer for it. Nothing is saved as a conversation of the chat's own.
#[derive(Clone)]
pub struct AttachedAgent {
    pub connect: ConnectAgent,
    pub capabilities: Capabilities,
    /// The message box's hint.
    pub placeholder: String,
}

impl std::fmt::Debug for AttachedAgent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AttachedAgent")
            .field("capabilities", &self.capabilities)
            .field("placeholder", &self.placeholder)
            .finish_non_exhaustive()
    }
}

/// How to open a chat.
#[derive(Clone, Debug)]
pub struct ChatOptions {
    /// The project folder.
    pub cwd: PathBuf,
    /// How to start Claude Code (program, model, extra arguments). `cwd` and `resume`
    /// are filled in from the chat.
    pub agent: AgentOptions,
    /// A session to open.
    pub resume: Option<String>,
    /// Show the window title bar (off for a chat inside another view).
    pub title_bar: bool,
    pub show_sidebar: bool,
    /// A voice input helper (see [`crate::chat_core::dictation`]).
    pub dictation: Option<PathBuf>,
    /// A system notification and a Dock badge when Claude finishes or needs you while
    /// the window is in the background.
    pub notifications: bool,
    /// File names in tool cards and the Changes panel are links that send
    /// [`ChatEvent::OpenFile`] (for a host with an editor).
    pub file_links: bool,
    /// The chat draws its own conversations list (and its toggle, ⌘\\). Off for a host
    /// that lists them itself from [`ChatView::sessions`].
    pub conversations: bool,
    /// The folder picker below the message box. Off for a host that picks the project
    /// itself.
    pub project_picker: bool,
    /// When `Some`, the environment picker only shows these host-configured environments.
    pub configured_environments: Option<Vec<ConfiguredEnvironment>>,
    /// All onboarded providers and their model lists (for choosing provider + model before the first message).
    pub available_providers: Vec<ProviderModels>,
    /// The ID of the currently selected provider in `available_providers`.
    pub active_provider_id: Option<String>,
    /// Shows an agent the host runs instead of starting one (see [`AttachedAgent`]).
    pub attach: Option<AttachedAgent>,
}

impl ChatOptions {
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        let cwd = cwd.into();
        Self {
            agent: AgentOptions::new(cwd.clone()),
            cwd,
            resume: None,
            title_bar: true,
            show_sidebar: true,
            dictation: None,
            notifications: true,
            file_links: false,
            conversations: true,
            project_picker: true,
            configured_environments: None,
            available_providers: Vec::new(),
            active_provider_id: None,
            attach: None,
        }
    }
}

/// The text of a message the user wrote, as an attached agent reports it (not a tool
/// result, a subagent's prompt or an echo).
fn sent_by_user(event: &AgentEvent) -> Option<String> {
    let AgentEvent::UserMessage {
        blocks,
        parent: None,
        meta: false,
        replay: false,
        ..
    } = event
    else {
        return None;
    };
    let mut texts = Vec::new();
    for block in blocks {
        match block {
            crate::chat_core::agent::UserBlock::Text(t) => texts.push(t.as_str()),
            _ => return None,
        }
    }
    let text = texts.join("\n");
    (!text.trim().is_empty()).then_some(text)
}

/// The permission modes, in ⇧Tab order. Bypass is in the menu only.
pub const MODES: [&str; 3] = ["default", "acceptEdits", "plan"];

pub fn mode_label(mode: &str) -> &'static str {
    match mode {
        "acceptEdits" => "Accept edits",
        "plan" => "Plan",
        "bypassPermissions" => "Bypass permissions",
        "dontAsk" => "Don't ask",
        "auto" => "Auto",
        _ => "Ask permissions",
    }
}

pub struct ChatView {
    pub(crate) cwd: PathBuf,
    template: AgentOptions,
    pub(crate) transcript: Transcript,
    pub(crate) process: Option<Arc<dyn Agent>>,
    /// Counts processes, so events of one that was replaced are dropped.
    generation: u64,
    /// The process is being started.
    pub(crate) starting: bool,
    _pump: Option<Task<()>>,
    /// Messages typed while the process starts.
    queued: Vec<(String, Vec<ImageData>)>,
    /// Messages typed during a turn, for agents that take one at a time.
    held: VecDeque<(String, Vec<ImageData>)>,
    stopping: bool,
    stderr: VecDeque<String>,
    pub(crate) session_id: Option<String>,
    resumed_session: bool,
    pub(crate) models: Vec<ModelChoice>,
    /// The agent's own slash commands (see [`Self::menu_commands`] for the whole menu).
    pub(crate) commands: Vec<CommandInfo>,
    /// The commands and skills configured for the agent.
    pub(crate) extra: ExtraCommands,
    /// The chosen model (`None`: Claude Code's default).
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
    /// The chosen permission mode (Claude Code's own is in the transcript).
    pub(crate) mode: String,
    pub(crate) scroller: Entity<MessageScrollerState>,
    /// The message box; markdown in it is highlighted as it's typed.
    pub(crate) composer: Entity<TextareaState>,
    /// Rows the message box was dragged to (`None`: it grows with what's typed).
    pub(crate) composer_rows: Option<usize>,
    pub(crate) attachments: Vec<Attachment>,
    /// Cards opened or closed against their default.
    pub(crate) toggled: HashSet<String>,
    pub(crate) sessions: Vec<SessionSummary>,
    pub(crate) show_sidebar: bool,
    /// Draws its own conversations list ([`ChatOptions::conversations`]).
    pub(crate) conversations: bool,
    /// Draws the folder picker ([`ChatOptions::project_picker`]).
    pub(crate) project_picker: bool,
    pub(crate) title_bar: bool,
    /// Why Claude Code couldn't start.
    pub(crate) startup_error: Option<String>,
    /// Options picked for AskUserQuestion requests, by request id: per question, the
    /// chosen option indexes.
    pub(crate) answers: HashMap<String, Vec<Vec<usize>>>,
    /// The question shown, by request id: questions are answered one at a time.
    pub(crate) question_step: HashMap<String, usize>,
    /// Each question's "Other" box, by request id.
    pub(crate) other_boxes: HashMap<String, Vec<Entity<InputState>>>,
    /// The highlighted slash command.
    pub(crate) command_ix: usize,
    pub(crate) turn_started: Option<Instant>,
    _ticker: Option<Task<()>>,
    /// Where Claude Code runs. For SSH, `cwd` is the folder on that host.
    pub(crate) environment: Environment,
    /// The last folder on this computer (to come back to from SSH).
    local_cwd: PathBuf,
    /// The first message of a cloud session being made, as its description.
    cloud_description: Option<String>,
    /// More folders for Claude (`--add-dir`).
    pub(crate) add_dirs: Vec<PathBuf>,
    /// Start-up flags changed during a turn: restart when it ends.
    restart_pending: bool,
    pub(crate) plugins: Vec<PluginInfo>,
    pub(crate) mcp: Vec<McpServer>,
    pub(crate) recent_projects: Vec<PathBuf>,
    pub(crate) ssh_hosts: Vec<String>,
    pub(crate) configured_environments: Option<Vec<ConfiguredEnvironment>>,
    pub(crate) available_providers: Vec<ProviderModels>,
    pub(crate) active_provider_id: Option<String>,
    pub(crate) preview_provider_id: Option<String>,
    probed_providers: HashSet<String>,
    /// Folders typed for SSH hosts this run, newest first.
    pub(crate) remote_folders: Vec<(String, String)>,
    /// The "folder on host" box, while it shows.
    pub(crate) remote_folder: Option<Entity<InputState>>,
    dictation_program: Option<PathBuf>,
    dictation: Option<Arc<Dictation>>,
    /// What the composer held when dictation began.
    dictation_prefix: String,
    pub(crate) listening: bool,
    _dictation_task: Option<Task<()>>,
    /// A sent message being edited.
    pub(crate) editing: Option<super::rewind::Editing>,
    /// "Rewind to here?" under a message.
    pub(crate) rewind_prompt: Option<super::rewind::RewindPrompt>,
    /// Going back is under way.
    pub(crate) rewinding: bool,
    /// The Changes panel.
    pub(crate) show_changes: bool,
    pub(crate) changes: Vec<crate::chat_core::changes::FileState>,
    /// The file (or all) whose Revert was clicked once.
    pub(crate) confirm_revert: Option<String>,
    pub(crate) _changes_task: Option<Task<()>>,
    /// The search bar (⌘F).
    pub(crate) find: Option<super::find::FindState>,
    /// The project's files, for `@` mentions.
    pub(crate) project_files: Arc<Vec<String>>,
    pub(crate) files_loaded: Option<Instant>,
    /// The highlighted file in the `@` list.
    pub(crate) mention_ix: usize,
    /// The sidebar's search box, and the sessions matching it.
    pub(crate) session_search: Option<Entity<InputState>>,
    pub(crate) session_filter: Option<Vec<String>>,
    pub(crate) _search_task: Option<Task<()>>,
    /// A session being renamed in the sidebar.
    pub(crate) renaming: Option<(String, Entity<InputState>)>,
    /// The next start continues the session as a fork.
    pub(crate) fork_next: bool,
    pub(crate) context_usage: Option<super::context::ContextUsage>,
    pub(crate) context_banner_dismissed: bool,
    pub(crate) banner: Option<super::context::Banner>,
    pub(crate) notifications: bool,
    /// The host allows notifications ([`ChatOptions::notifications`]); the settings
    /// can still turn them off.
    host_notifications: bool,
    /// The settings' start mode and effort this chat last applied.
    defaults: (Option<String>, Option<String>),
    pub(crate) window_active: bool,
    /// A notification went out; the Dock badge shows until the window comes back.
    pub(crate) attention: bool,
    pub(crate) file_links: bool,
    /// Bash calls reported to the host (true: their end too).
    pub(crate) host_commands: HashMap<String, bool>,
    /// Tool calls and replies already searched for local addresses.
    pub(crate) host_scanned: HashSet<String>,
    pub(crate) host_urls: HashSet<String>,
    /// The host's agent this chat shows ([`ChatOptions::attach`]).
    attached: Option<AttachedAgent>,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ChatEvent> for ChatView {}

impl Focusable for ChatView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ChatView {
    pub fn new(options: ChatOptions, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, super::markdown_entry::AUTO_ROWS)
                .submit_on_enter(true)
                .placeholder(options.attach.as_ref().map_or(
                    "Ask for a fix, a feature or an explanation…  (/ for commands)".to_string(),
                    |a| a.placeholder.clone(),
                ))
        });
        let subscriptions = vec![cx.subscribe_in(
            &composer,
            window,
            |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                // Enter sends; ⇧Enter is a new line (the input inserts it, then reports
                // PressEnter with shift).
                InputEvent::PressEnter {
                    shift: false,
                    secondary: false,
                } => {
                    if this.composer_enter_adds_line(cx) {
                        this.insert_line_break(window, cx);
                    } else {
                        this.send(window, cx);
                    }
                }
                // ⇧Enter in a list or quote carries it on to the new line.
                InputEvent::PressEnter {
                    shift: true,
                    secondary: false,
                } => this.composer_new_line(window, cx),
                InputEvent::Change => {
                    this.command_ix = 0;
                    this.mention_ix = 0;
                    this.highlight_composer(cx);
                    if this.composer.read(cx).value().contains('@') {
                        this.refresh_files(cx);
                    }
                    cx.notify();
                }
                _ => {}
            },
        )];
        let subscriptions = {
            let mut s = subscriptions;
            s.push(
                cx.observe_window_activation(window, |this: &mut Self, window, _| {
                    this.window_activation(window.is_window_active())
                }),
            );
            s.push(
                cx.observe_global::<ChatSettings>(|this: &mut Self, cx| this.settings_changed(cx)),
            );
            s
        };
        let scroller = cx.new(|cx| MessageScrollerState::new(0, cx));
        let settings = ChatSettings::get(cx).clone();
        let mode = options
            .agent
            .permission_mode
            .clone()
            .or_else(|| settings.permission_mode.clone())
            .unwrap_or_else(|| "default".into());
        let environment = options.agent.environment.clone();
        let add_dirs = options.agent.add_dirs.clone();
        let local_cwd = if !matches!(environment, Environment::Ssh { .. }) {
            options.cwd.clone()
        } else {
            crate::chat_core::env::home().unwrap_or_else(|| options.cwd.clone())
        };
        let mut this = Self {
            cwd: options.cwd.clone(),
            model: options.agent.model.clone(),
            effort: options
                .agent
                .effort
                .clone()
                .or_else(|| settings.effort.clone()),
            template: options.agent.clone(),
            transcript: Transcript::new(),
            process: None,
            generation: 0,
            starting: false,
            _pump: None,
            queued: Vec::new(),
            held: VecDeque::new(),
            stopping: false,
            stderr: VecDeque::new(),
            session_id: None,
            resumed_session: options.resume.is_some(),
            models: default_models_for(&options.agent),
            commands: Vec::new(),
            extra: ExtraCommands::default(),
            mode,
            scroller,
            composer,
            composer_rows: None,
            attachments: Vec::new(),
            toggled: HashSet::new(),
            sessions: Vec::new(),
            show_sidebar: options.show_sidebar && options.conversations,
            conversations: options.conversations,
            project_picker: options.project_picker,
            title_bar: options.title_bar,
            startup_error: None,
            answers: HashMap::new(),
            question_step: HashMap::new(),
            other_boxes: HashMap::new(),
            command_ix: 0,
            turn_started: None,
            _ticker: None,
            environment,
            local_cwd,
            cloud_description: None,
            add_dirs,
            restart_pending: false,
            plugins: Vec::new(),
            mcp: Vec::new(),
            recent_projects: Vec::new(),
            ssh_hosts: Vec::new(),
            configured_environments: options.configured_environments,
            available_providers: options.available_providers,
            preview_provider_id: options.active_provider_id.clone(),
            active_provider_id: options.active_provider_id,
            probed_providers: HashSet::new(),
            remote_folders: Vec::new(),
            remote_folder: None,
            dictation_program: options.dictation.filter(|p| p.exists()),
            dictation: None,
            dictation_prefix: String::new(),
            listening: false,
            _dictation_task: None,
            editing: None,
            rewind_prompt: None,
            rewinding: false,
            show_changes: false,
            changes: Vec::new(),
            confirm_revert: None,
            _changes_task: None,
            find: None,
            project_files: Arc::new(Vec::new()),
            files_loaded: None,
            mention_ix: 0,
            session_search: None,
            session_filter: None,
            _search_task: None,
            renaming: None,
            fork_next: false,
            context_usage: None,
            context_banner_dismissed: false,
            banner: None,
            notifications: options.notifications && settings.notifications,
            host_notifications: options.notifications,
            defaults: (settings.permission_mode, settings.effort),
            window_active: window.is_window_active(),
            attention: false,
            file_links: options.file_links,
            host_commands: HashMap::new(),
            host_scanned: HashSet::new(),
            host_urls: HashSet::new(),
            attached: options.attach,
            focus_handle: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        if this.attached.is_some() {
            this.start(None, cx);
            return this;
        }
        this.refresh_sessions(cx);
        this.refresh_places(cx);
        this.refresh_plugins(cx);
        this.probe_provider_models(cx);
        match options.resume {
            Some(id) => this.open_session(id, window, cx),
            None => this.start(None, cx),
        }
        this
    }

    pub fn cwd(&self) -> &PathBuf {
        &self.cwd
    }

    pub fn transcript(&self) -> &Transcript {
        &self.transcript
    }

    /// This project's saved conversations, newest first (refreshed when a chat starts or
    /// ends; [`ChatEvent::TitleChanged`] follows each refresh).
    pub fn sessions(&self) -> &[SessionSummary] {
        &self.sessions
    }

    /// MCP servers for Claude Code in local sessions (`--mcp-config` JSON); used from the
    /// next start (a new chat, opening a session, changing folder).
    pub fn set_mcp_config(&mut self, config: Option<String>) {
        self.template.mcp_config = config;
    }

    /// What the current agent can do; the chat shows only those controls.
    pub fn capabilities(&self) -> Capabilities {
        match &self.attached {
            Some(attached) => attached.capabilities,
            None => self.template.kind.capabilities(),
        }
    }

    /// It shows an agent the host runs ([`ChatOptions::attach`]).
    pub fn is_attached(&self) -> bool {
        self.attached.is_some()
    }

    /// What to call the agent on screen.
    pub(crate) fn agent_name(&self) -> String {
        self.template.display_name()
    }

    /// The command that starts the agent (`claude`, `codex`), for telling the user what to
    /// run.
    pub(crate) fn agent_program(&self) -> String {
        self.template
            .program
            .as_deref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .or_else(|| self.template.remote_program.clone())
            .unwrap_or_else(|| self.agent_name().to_lowercase())
    }

    /// Runs another agent (a host's configured one): its backend, name, program,
    /// environment variables, extra arguments and where it runs, in `agent.cwd` when it
    /// runs on this Mac (an SSH host keeps its own folder). Starts a new conversation.
    pub fn set_agent(&mut self, agent: AgentOptions, window: &mut Window, cx: &mut Context<Self>) {
        // The new agent sends its own slash commands when it starts.
        self.commands.clear();
        self.command_ix = 0;
        let switched = self.template.kind != agent.kind || self.template.program != agent.program;
        if switched {
            // What the last agent offered doesn't apply.
            self.models.clear();
            self.model = None;
            self.effort = None;
            self.plugins.clear();
            self.mcp.clear();
            self.held.clear();
        }
        if let Some(m) = agent.model {
            self.model = Some(m);
        }
        self.template.kind = agent.kind;
        self.template.name = agent.name;
        self.template.program = agent.program;
        self.template.remote_program = agent.remote_program;
        self.template.env = agent.env;
        self.template.extra_args = agent.extra_args;
        self.template.commands = agent.commands;
        self.template.skill_dirs = agent.skill_dirs;
        if switched || self.models.is_empty() {
            self.models = default_models_for(&self.template);
        }
        let local = !matches!(agent.environment, Environment::Ssh { .. });
        if local {
            self.local_cwd = agent.cwd.clone();
        }
        if self.environment != agent.environment {
            self.set_environment(agent.environment, window, cx);
        } else if local && self.cwd != agent.cwd {
            self.set_cwd(agent.cwd, window, cx);
        } else {
            // Its conversations may be in its own settings folder.
            self.sessions.clear();
            self.refresh_sessions(cx);
            self.new_chat(window, cx);
        }
        self.refresh_places(cx);
        self.refresh_plugins(cx);
    }

    /// Changes the commands and skill folders configured for the agent (the running
    /// agent keeps running).
    pub fn set_commands(
        &mut self,
        commands: Vec<agent::CustomCommand>,
        skill_dirs: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.template.commands = commands;
        self.template.skill_dirs = skill_dirs;
        let mut options = self.template.clone();
        options.cwd = self.cwd.clone();
        options.environment = self.environment.clone();
        self.extra = ExtraCommands::load(&options);
        cx.notify();
    }

    /// Stops Claude Code (a host that has no agent for this project); a new chat,
    /// [`Self::set_agent`] or a message starts it again.
    pub fn stop_agent(&mut self, cx: &mut Context<Self>) {
        self.stop_process();
        cx.notify();
    }

    /// Where the agent keeps this folder's conversations (its own `CLAUDE_CONFIG_DIR`, if
    /// it has one).
    pub(crate) fn project_dir(&self) -> Option<PathBuf> {
        history::project_dir_for(&self.template.env, &self.cwd)
    }

    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    pub fn composer(&self) -> &Entity<TextareaState> {
        &self.composer
    }

    /// The conversation's title: the saved session's, else its first message.
    pub fn title(&self) -> String {
        if let Some(id) = &self.session_id
            && let Some(s) = self.sessions.iter().find(|s| &s.id == id)
        {
            return s.title.clone();
        }
        self.transcript
            .entries()
            .iter()
            .find_map(|e| match e {
                Entry::User { text, .. } => {
                    Some(text.lines().next().unwrap_or("").chars().take(60).collect())
                }
                _ => None,
            })
            .unwrap_or_else(|| "New chat".to_string())
    }

    pub fn focus_composer(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| c.focus(window, cx));
    }

    /// Opens or closes a card.
    pub(crate) fn toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.toggled.remove(key) {
            self.toggled.insert(key.to_string());
        }
        // The row's height changed.
        let count = self.transcript.entries().len();
        self.scroller.update(cx, |s, cx| {
            s.remeasure_items(0..count, cx);
        });
        cx.notify();
    }

    pub(crate) fn is_open(&self, key: &str, default: bool) -> bool {
        default != self.toggled.contains(key)
    }

    /// The key context: the chat's, plus whatever applies right now.
    pub(crate) fn key_context(&self, cx: &App) -> String {
        let mut context = CHAT_CONTEXT.to_string();
        if self.transcript.is_busy() {
            context.push(' ');
            context.push_str(BUSY_CONTEXT);
        }
        // Questions and plans take their own answers, not ⌘↵.
        if self
            .transcript
            .pending()
            .first()
            .is_some_and(|p| !matches!(p.request.tool_name.as_str(), "AskUserQuestion"))
        {
            context.push(' ');
            context.push_str(REQUEST_CONTEXT);
        }
        if !self.matching_commands(cx).is_empty() {
            context.push(' ');
            context.push_str(COMMANDS_CONTEXT);
        } else if !self.matching_files(cx).is_empty() {
            context.push(' ');
            context.push_str(COMMANDS_CONTEXT);
            context.push_str(" chat_mentions");
        }
        context
    }

    pub(crate) fn register_actions(
        &self,
        el: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        el.on_action(cx.listener(|this, _: &NewChat, window, cx| this.new_chat(window, cx)))
            .on_action(cx.listener(|this, _: &OpenFolder, window, cx| this.pick_folder(window, cx)))
            .on_action(cx.listener(|this, _: &Interrupt, _, cx| this.interrupt(cx)))
            .on_action(cx.listener(|this, _: &CycleMode, _, cx| this.cycle_mode(cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                if !this.conversations {
                    return;
                }
                this.show_sidebar = !this.show_sidebar;
                cx.notify();
            }))
            .on_action(
                cx.listener(|this, _: &FocusComposer, window, cx| this.focus_composer(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &AttachImage, window, cx| this.pick_images(window, cx)),
            )
            .on_action(cx.listener(|this, _: &AddFolder, window, cx| this.add_folder(window, cx)))
            .on_action(
                cx.listener(|this, _: &Dictate, window, cx| this.toggle_dictation(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ContinueInCloud, window, cx| {
                this.continue_in_cloud(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleChanges, _, cx| this.toggle_changes(cx)))
            .on_action(cx.listener(|this, _: &Find, window, cx| this.open_find(window, cx)))
            .on_action(cx.listener(|this, _: &FindNext, window, cx| {
                if this.find.is_none() {
                    this.open_find(window, cx);
                }
                this.find_step(true, cx)
            }))
            .on_action(cx.listener(|this, _: &FindPrevious, _, cx| this.find_step(false, cx)))
            .on_action(cx.listener(|this, _: &CloseFind, window, cx| this.close_find(window, cx)))
            .on_action(cx.listener(|this, _: &Compact, _, cx| this.compact(cx)))
            .on_action(cx.listener(|this, _: &AllowRequest, window, cx| {
                this.answer_request(true, false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &AlwaysAllowRequest, window, cx| {
                this.answer_request(true, true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &DenyRequest, window, cx| {
                this.answer_request(false, false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CompleteCommand, window, cx| {
                let files = this.matching_files(cx);
                if !files.is_empty() {
                    let pick = files[this.mention_ix.min(files.len() - 1)].clone();
                    this.complete_mention(&pick, window, cx);
                    return;
                }
                let found = this.matching_commands(cx);
                if let Some(c) = found.get(this.command_ix.min(found.len().saturating_sub(1))) {
                    this.complete_command(&c.name.clone(), window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CommandUp, _, cx| {
                this.mention_ix = this.mention_ix.saturating_sub(1);
                this.command_ix = this.command_ix.saturating_sub(1);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CommandDown, _, cx| {
                let files = this.matching_files(cx).len();
                this.mention_ix = (this.mention_ix + 1).min(files.saturating_sub(1));
                let n = this.matching_commands(cx).len();
                this.command_ix = (this.command_ix + 1).min(n.saturating_sub(1));
                cx.notify();
            }))
    }
}

/// Non-overlapping ranges, each with the styles of every mark covering it merged in
/// order (later marks, the inner ones, win).
pub(crate) fn flatten(
    marks: &[(std::ops::Range<usize>, HighlightStyle)],
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let mut cuts: Vec<usize> = marks.iter().flat_map(|(r, _)| [r.start, r.end]).collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut out: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let mut style: Option<HighlightStyle> = None;
        for (r, s) in marks {
            if r.start <= a && b <= r.end {
                style = Some(match style {
                    Some(st) => st.highlight(*s),
                    None => *s,
                });
            }
        }
        if let Some(style) = style {
            match out.last_mut() {
                Some((r, s)) if r.end == a && *s == style => r.end = b,
                _ => out.push((a..b, style)),
            }
        }
    }
    out
}

impl Drop for ChatView {
    fn drop(&mut self) {
        if let Some(d) = self.dictation.take() {
            d.cancel();
        }
        if let Some(p) = self.process.take() {
            p.kill();
        }
    }
}
