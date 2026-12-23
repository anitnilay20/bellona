//! The chat screen: owns the Claude Code process for the current conversation, folds its
//! events into a [`Transcript`], and renders transcript, requests, composer and sidebar.
//!
//! One process runs per conversation. It starts when the chat opens (so the model list
//! and slash commands are known), and again with `--resume` when the conversation
//! continues after it stopped, after an effort change, or when a past session is opened.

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

    // The process.

    /// Starts Claude Code (continuing `resume`), replacing a running process.
    pub(crate) fn start(&mut self, resume: Option<String>, cx: &mut Context<Self>) {
        self.stop_process();
        let mut options = self.template.clone();
        options.cwd = self.cwd.clone();
        options.resume = resume;
        options.model = self.model.clone().filter(|m| m != "default");
        options.effort = self.effort.clone();
        options.permission_mode = Some(self.mode.clone());
        options.environment = self.environment.clone();
        options.add_dirs = self.add_dirs.clone();
        options.cloud_description = self.cloud_description.clone();
        options.fork = std::mem::take(&mut self.fork_next);
        // Its folders may have new skills: read them again with each start.
        self.extra = ExtraCommands::load(&options);
        self.restart_pending = false;
        self.banner = None;
        self.generation += 1;
        let generation = self.generation;
        self.starting = true;
        self.startup_error = None;
        self.stderr.clear();
        cx.notify();
        let connect = self.attached.as_ref().map(|a| a.connect.clone());
        self._pump = Some(cx.spawn(async move |this, cx| {
            // Finding `claude` may run the login shell: off the main thread.
            let spawned = cx
                .background_spawn(async move {
                    match connect {
                        Some(connect) => connect(),
                        None => agent::spawn(&options),
                    }
                })
                .await;
            let mut events = match spawned {
                Ok((process, events)) => {
                    let init = process.initialize();
                    let ok = this.update(cx, |this, cx| {
                        if this.generation != generation {
                            return false;
                        }
                        this.process = Some(process);
                        this.starting = false;
                        this.flush_queue(cx);
                        cx.notify();
                        true
                    });
                    if !matches!(ok, Ok(true)) {
                        return;
                    }
                    let weak = this.clone();
                    cx.spawn(async move |cx| {
                        if let Ok(Ok(reply)) = init.await {
                            let _ = weak.update(cx, |this, cx| {
                                this.apply_initialize(&reply, cx);
                                this.refresh_mcp(0, cx);
                                if this
                                    .transcript
                                    .entries()
                                    .iter()
                                    .any(|e| matches!(e, Entry::User { .. }))
                                {
                                    this.refresh_context(cx);
                                }
                            });
                        }
                    })
                    .detach();
                    events
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.generation == generation {
                            this.starting = false;
                            this.startup_error = Some(format!("{e:#}"));
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            while let Some(first) = events.next().await {
                let mut batch = vec![first];
                while batch.len() < 512 {
                    match events.try_recv() {
                        Ok(e) => batch.push(e),
                        _ => break,
                    }
                }
                if this
                    .update(cx, |this, cx| this.handle_batch(generation, batch, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn stop_process(&mut self) {
        if let Some(process) = self.process.take() {
            self.stopping = true;
            process.kill();
        }
        self._pump = None;
        self.transcript.process_ended();
        self.starting = false;
    }

    fn flush_queue(&mut self, cx: &mut Context<Self>) {
        let Some(process) = self.process.clone() else {
            return;
        };
        for (text, images) in std::mem::take(&mut self.queued) {
            if let Err(e) = process.send_user(&text, &images) {
                self.transcript
                    .push_notice(NoticeKind::Error, format!("Couldn't send the message: {e}"));
            }
        }
        self.sync_scroller(cx);
    }

    fn apply_initialize(&mut self, reply: &Value, cx: &mut Context<Self>) {
        let get = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let parsed = parse_initialize_models(reply);
        if !parsed.is_empty() {
            save_cached_provider_models(&self.template, &parsed);
            if let Some(active_id) = &self.active_provider_id
                && let Some(prov) = self
                    .available_providers
                    .iter_mut()
                    .find(|p| &p.id == active_id)
            {
                prov.models = parsed.clone();
            }
            self.models = parsed;
        }
        if let Some(commands) = reply.get("commands").and_then(Value::as_array) {
            self.commands = commands
                .iter()
                .map(|c| CommandInfo {
                    name: get(c, "name"),
                    description: get(c, "description"),
                    argument_hint: get(c, "argumentHint"),
                    kind: CommandKind::Agent,
                })
                .filter(|c| !c.name.is_empty())
                .collect();
            self.commands.sort_by(|a, b| a.name.cmp(&b.name));
        }
        cx.notify();
    }

    fn handle_batch(&mut self, generation: u64, batch: Vec<AgentUpdate>, cx: &mut Context<Self>) {
        if generation != self.generation {
            return;
        }
        let mut title_changed = false;
        let mut refresh_changes = false;
        let mut finished: Option<bool> = None;
        for event in batch {
            match event {
                AgentUpdate::Event(event) => {
                    match &event {
                        // An attached agent went on after it stopped (picked up again
                        // once signed in, say): what the banner said no longer holds.
                        AgentEvent::MessageStart { .. }
                            if self.attached.is_some() && self.banner.is_some() =>
                        {
                            self.banner = None;
                        }
                        AgentEvent::RateLimit(info) => {
                            cx.emit(ChatEvent::UsageLimit(info.clone()));
                        }
                        AgentEvent::Commands(commands) => {
                            self.commands = commands
                                .iter()
                                .map(|c| CommandInfo {
                                    name: c.name.clone(),
                                    description: c.description.clone(),
                                    argument_hint: c.argument_hint.clone(),
                                    kind: CommandKind::Agent,
                                })
                                .collect();
                            self.commands.sort_by(|a, b| a.name.cmp(&b.name));
                        }
                        AgentEvent::SessionStarted(init) if !init.session_id.is_empty() => {
                            if !init.mcp_servers.is_empty() {
                                self.mcp = init
                                    .mcp_servers
                                    .iter()
                                    .map(|(name, status)| McpServer {
                                        name: name.clone(),
                                        status: status.clone(),
                                        scope: self
                                            .mcp
                                            .iter()
                                            .find(|m| &m.name == name)
                                            .map(|m| m.scope.clone())
                                            .unwrap_or_default(),
                                    })
                                    .collect();
                            }
                            if self.session_id.as_deref() != Some(&init.session_id) {
                                self.session_id = Some(init.session_id.clone());
                                title_changed = true;
                            }
                        }
                        AgentEvent::TurnEnd(result) => {
                            self.turn_started = None;
                            if self.template.kind != AgentKind::Claude
                                && self.attached.is_none()
                                && let Some(sid) = self.session_id.clone()
                            {
                                let reply_text = result
                                    .result
                                    .clone()
                                    .filter(|s| !s.trim().is_empty())
                                    .unwrap_or_default();
                                if !reply_text.is_empty() {
                                    history::append_bellona_session_message(
                                        &self.cwd,
                                        &sid,
                                        "assistant",
                                        &reply_text,
                                    );
                                }
                            }
                            self.refresh_sessions(cx);
                            refresh_changes = true;
                            if result.is_error
                                && result
                                    .result
                                    .as_deref()
                                    .is_some_and(super::context::means_signed_out)
                            {
                                self.banner = Some(super::context::Banner::SignedOut);
                            }
                            finished = Some(result.is_error);
                        }
                        AgentEvent::Permission { request, .. } => {
                            let (title, body) = match request.tool_name.as_str() {
                                "AskUserQuestion" => (
                                    format!("{} has a question", self.agent_name()),
                                    Self::questions(&request.input)
                                        .first()
                                        .and_then(|q| {
                                            q.get("question")?.as_str().map(str::to_string)
                                        })
                                        .unwrap_or_default(),
                                ),
                                "ExitPlanMode" => (
                                    format!("{} has a plan for you to review", self.agent_name()),
                                    String::new(),
                                ),
                                name => (format!("{} needs your OK", self.agent_name()), {
                                    let t = crate::chat_core::tools::summarize(
                                        name,
                                        &request.input,
                                        &self.cwd,
                                        false,
                                    );
                                    format!("{} {}", t.verb, t.subject)
                                }),
                            };
                            self.call_attention(&title, &body);
                        }
                        _ => {}
                    }
                    // An attached agent's own messages from the user are the user's.
                    if let Some(text) = self.attached.as_ref().and(sent_by_user(&event)) {
                        self.transcript.push_user_sent(text);
                        continue;
                    }
                    self.transcript.apply(event);
                }
                AgentUpdate::Stderr(line) => {
                    self.stderr.push_back(line);
                    while self.stderr.len() > 12 {
                        self.stderr.pop_front();
                    }
                }
                AgentUpdate::Exited(code) => {
                    self.process = None;
                    let was_busy = self.transcript.is_busy();
                    self.transcript.process_ended();
                    self.turn_started = None;
                    if !std::mem::take(&mut self.stopping) {
                        let name = self.agent_name();
                        let mut text = match code {
                            Some(0) if !was_busy => format!("{name} stopped."),
                            Some(code) => format!("{name} stopped (exit code {code})."),
                            None => format!("{name} stopped."),
                        };
                        if !self.stderr.is_empty() {
                            text.push_str("\n\n");
                            text.push_str(
                                &self.stderr.iter().cloned().collect::<Vec<_>>().join("\n"),
                            );
                        }
                        if self
                            .stderr
                            .iter()
                            .any(|l| super::context::means_signed_out(l))
                        {
                            self.banner = Some(super::context::Banner::SignedOut);
                        } else {
                            self.banner = Some(super::context::Banner::Stopped(match code {
                                Some(code) if code != 0 => format!(
                                    "{name} stopped (exit code {code}). Reconnect to continue this conversation."
                                ),
                                _ => format!(
                                    "{name} stopped. Reconnect to continue this conversation."
                                ),
                            }));
                        }
                        self.transcript.push_notice(NoticeKind::Error, text);
                        self.call_attention(
                            &format!("{name} stopped"),
                            "Reconnect to continue the conversation.",
                        );
                    }
                }
            }
        }
        // A turn the attached agent began (not from here) counts too.
        if self.transcript.is_busy() && self.turn_started.is_none() {
            self.start_ticker(cx);
        }
        self.sync_scroller(cx);
        self.report_to_host(cx);
        if refresh_changes {
            self.refresh_changes(cx);
            self.refresh_context(cx);
            self.files_loaded = None;
        }
        if finished.is_some()
            && let Some((text, images)) = self.held.pop_front()
            && let Some(process) = self.process.clone()
        {
            self.transcript.set_busy();
            if let Err(e) = process.send_user(&text, &images) {
                self.transcript
                    .push_notice(NoticeKind::Error, format!("Couldn't send the message: {e}"));
            }
        }
        if let Some(is_error) = finished {
            let last = self
                .transcript
                .entries()
                .iter()
                .rev()
                .find_map(|e| match e {
                    Entry::Text { text, .. } => Some(
                        text.lines()
                            .find(|l| !l.trim().is_empty())
                            .unwrap_or("")
                            .trim()
                            .chars()
                            .take(140)
                            .collect::<String>(),
                    ),
                    _ => None,
                });
            let title = if is_error {
                format!("{} ran into a problem", self.agent_name())
            } else {
                format!("{} is done", self.agent_name())
            };
            self.call_attention(&title, &last.unwrap_or_default());
        }
        if self.find.is_some() {
            self.update_find(cx);
        }
        if title_changed {
            cx.emit(ChatEvent::TitleChanged);
        }
        if self.restart_pending && !self.transcript.is_busy() && self.process.is_some() {
            self.restart(cx);
        }
        cx.notify();
    }

    /// Tells the list which rows changed or were added.
    pub(crate) fn sync_scroller(&mut self, cx: &mut Context<Self>) {
        let count = self.transcript.entries().len();
        let dirty = self.transcript.take_dirty();
        self.scroller.update(cx, |s, cx| {
            let old = s.item_count();
            if count < old {
                s.reset(count, cx);
                return;
            }
            let changed: Vec<usize> = dirty.into_iter().filter(|&i| i < old).collect();
            if let (Some(&first), Some(&last)) = (changed.first(), changed.last()) {
                s.remeasure_items(first..last + 1, cx);
            }
            if count > old {
                s.append(count - old, cx);
            }
        });
    }

    fn refresh_sessions(&mut self, cx: &mut Context<Self>) {
        if !self.environment.has_local_history() || !self.capabilities().saved_sessions {
            self.sessions.clear();
            return;
        }
        let vars = self.template.env.clone();
        let cwd = self.cwd.clone();
        cx.spawn(async move |this, cx| {
            let sessions = cx
                .background_spawn(
                    async move { history::list_all_sessions_for_project(&vars, &cwd, 60) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                this.sessions = sessions;
                cx.emit(ChatEvent::TitleChanged);
                cx.notify();
            });
        })
        .detach();
    }

    fn start_ticker(&mut self, cx: &mut Context<Self>) {
        self.turn_started.get_or_insert_with(Instant::now);
        self._ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let busy = this.update(cx, |this, cx| {
                    cx.notify();
                    this.transcript.is_busy() || this.starting
                });
                if !matches!(busy, Ok(true)) {
                    break;
                }
            }
        }));
    }

    // What the user does.

    /// Sends what's in the composer.
    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        // A waiting question takes typed text as the shown question's "Other" answer.
        if let Some(pending) = self
            .transcript
            .pending()
            .first()
            .filter(|p| p.request.tool_name == "AskUserQuestion")
            .cloned()
        {
            let step = self
                .question_step
                .get(&pending.request_id)
                .copied()
                .unwrap_or(0);
            if let Some(other) = self
                .other_boxes
                .get(&pending.request_id)
                .and_then(|b| b.get(step))
                .cloned()
            {
                other.update(cx, |o, cx| o.set_value(text, window, cx));
                self.other_typed(&pending.request_id, step, cx);
            }
            self.composer.update(cx, |c, cx| c.clean(window, cx));
            self.question_next(window, cx);
            return;
        }
        if self.attachments.is_empty() && self.run_app_command(&text, window, cx) {
            return;
        }
        if self.template.kind != AgentKind::Claude && self.attached.is_none() {
            let sid = self.session_id.get_or_insert_with(|| {
                let ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis();
                format!("bellona-{ms}")
            });
            history::append_bellona_session_message(&self.cwd, sid, "user", &text);
            self.refresh_sessions(cx);
        }
        let images: Vec<ImageData> = self.attachments.drain(..).map(|a| a.data).collect();
        self.composer.update(cx, |c, cx| c.clean(window, cx));
        self.send_text(text, images, cx);
    }

    /// Carries out the chat's own commands (`/clear`, `/model …`); `false` when `text`
    /// isn't one. They work the same for every agent and win over its own of the name.
    fn run_app_command(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((name, rest)) = slash_command(text) else {
            return false;
        };
        let has_models = self.capabilities().models && !self.models.is_empty();
        match name {
            "clear" if rest.is_empty() => {
                self.composer.update(cx, |c, cx| c.clean(window, cx));
                self.new_chat(window, cx);
                true
            }
            "model" if has_models && rest.is_empty() => {
                // Lists the models to pick from.
                self.composer.update(cx, |c, cx| {
                    c.set_value("/model ", window, cx);
                    c.focus(window, cx);
                });
                window.dispatch_action(Box::new(MoveToEnd), cx);
                self.command_ix = 0;
                cx.notify();
                true
            }
            "model" if has_models => {
                let wanted = rest.to_lowercase();
                let found = self
                    .models
                    .iter()
                    .find(|m| {
                        m.value.to_lowercase() == wanted || m.display_name.to_lowercase() == wanted
                    })
                    .map(|m| (m.value.clone(), m.display_name.clone()));
                self.composer.update(cx, |c, cx| c.clean(window, cx));
                match found {
                    Some((value, shown)) => {
                        self.set_model(&value, cx);
                        let shown = if shown.is_empty() { value } else { shown };
                        self.transcript
                            .push_notice(NoticeKind::Info, format!("Model: {shown}"));
                    }
                    None => self
                        .transcript
                        .push_notice(NoticeKind::Warning, format!("No model called \"{rest}\".")),
                }
                self.sync_scroller(cx);
                cx.notify();
                true
            }
            _ => false,
        }
    }

    /// Sends a message (as if typed).
    pub fn send_text(&mut self, text: String, images: Vec<ImageData>, cx: &mut Context<Self>) {
        let first = !self
            .transcript
            .entries()
            .iter()
            .any(|e| matches!(e, Entry::User { .. }));
        let caps = self.capabilities();
        let images = if images.is_empty() || caps.images {
            images
        } else {
            self.transcript.push_notice(
                NoticeKind::Warning,
                format!(
                    "{} doesn't take images: sending the text only.",
                    self.agent_name()
                ),
            );
            Vec::new()
        };
        let busy = self.transcript.is_busy();
        self.transcript.push_user(text.clone(), images.len());
        // A configured command or skill goes as its prompt; the typed text is shown.
        let text = self
            .extra
            .expand(&text, |name| self.commands.iter().any(|c| c.name == name))
            .unwrap_or(text);
        match self.process.clone() {
            // It takes one message at a time: this one goes when the turn ends.
            Some(_) if busy && !caps.queue_while_busy => self.held.push_back((text, images)),
            Some(process) => {
                if let Err(e) = process.send_user(&text, &images) {
                    self.transcript
                        .push_notice(NoticeKind::Error, format!("Couldn't send the message: {e}"));
                }
            }
            None => {
                self.queued.push((text, images));
                if !self.starting {
                    self.start(self.session_id.clone(), cx);
                }
            }
        }
        self.sync_scroller(cx);
        self.scroller.update(cx, |s, cx| s.scroll_to_end(cx));
        self.start_ticker(cx);
        if first {
            cx.emit(ChatEvent::TitleChanged);
        }
        cx.notify();
    }

    pub fn interrupt(&mut self, cx: &mut Context<Self>) {
        if !self.transcript.is_busy() {
            return;
        }
        if let Some(process) = &self.process {
            self.transcript.interrupting();
            drop(process.interrupt());
        }
        cx.notify();
    }

    pub fn new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_process();
        self.transcript = Transcript::new();
        self.session_id = None;
        self.resumed_session = false;
        self.toggled.clear();
        self.forget_questions();
        self.forget_going_back();
        self.changes.clear();
        self.mark_reported();
        self.context_usage = None;
        self.context_banner_dismissed = false;
        self.find = None;
        self.queued.clear();
        self.held.clear();
        self.scroller.update(cx, |s, cx| s.reset(0, cx));
        self.apply_defaults(cx);
        self.start(None, cx);
        self.focus_composer(window, cx);
        cx.emit(ChatEvent::TitleChanged);
        cx.notify();
    }

    /// Opens a saved session and continues it.
    pub fn open_session(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.session_id.as_deref() == Some(&id) && (self.process.is_some() || self.starting) {
            return;
        }
        self.stop_process();
        self.session_id = Some(id.clone());
        self.resumed_session = true;
        self.toggled.clear();
        self.forget_questions();
        self.forget_going_back();
        self.context_usage = None;
        self.context_banner_dismissed = false;
        self.find = None;
        self.queued.clear();
        let path = self
            .sessions
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.path.clone())
            .or_else(|| self.project_dir().map(|d| d.join(format!("{id}.jsonl"))));
        cx.spawn_in(window, async move |this, cx| {
            let events = match path {
                Some(path) => cx
                    .background_spawn(async move { history::load_events(&path) })
                    .await
                    .unwrap_or_default(),
                None => Vec::new(),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.session_id.as_deref() != Some(&id) {
                    return;
                }
                this.transcript = Transcript::from_history(events);
                this.mark_reported();
                let count = this.transcript.entries().len();
                this.scroller.update(cx, |s, cx| {
                    s.reset(count, cx);
                    s.scroll_to_end(cx);
                });
                this.start(Some(id), cx);
                this.refresh_changes(cx);
                this.focus_composer(window, cx);
                cx.emit(ChatEvent::TitleChanged);
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the chat on another folder (a new conversation).
    pub fn set_cwd(&mut self, cwd: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.environment.is_local() {
            self.local_cwd = cwd.clone();
        }
        self.add_dirs.clear();
        self.cwd = cwd;
        self.sessions.clear();
        self.refresh_sessions(cx);
        self.new_chat(window, cx);
    }

    /// A new chat starts in the settings' mode and effort, when they're set and the agent
    /// (and model) has them.
    fn apply_defaults(&mut self, cx: &mut Context<Self>) {
        let settings = ChatSettings::get(cx);
        let capabilities = self.capabilities();
        if capabilities.permission_modes
            && let Some(mode) = &settings.permission_mode
        {
            self.mode = mode.clone();
        }
        if capabilities.effort
            && let Some(effort) = &settings.effort
            && self.model_has_effort(effort)
        {
            self.effort = Some(effort.clone());
        }
    }

    /// Whether the current model takes this effort level (true when unknown).
    fn model_has_effort(&self, effort: &str) -> bool {
        let model = self.model.as_deref().unwrap_or("default");
        self.models
            .iter()
            .find(|m| m.value == model)
            .is_none_or(|m| m.efforts.iter().any(|e| e == effort))
    }

    /// The settings changed: notifications follow at once; a changed start mode or effort
    /// applies to this chat now if nothing has been said yet, else from the next new chat.
    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let settings = ChatSettings::get(cx).clone();
        self.notifications = self.host_notifications && settings.notifications;
        let defaults = (settings.permission_mode, settings.effort);
        if defaults == self.defaults {
            cx.notify();
            return;
        }
        let (mode_changed, effort_changed) =
            (defaults.0 != self.defaults.0, defaults.1 != self.defaults.1);
        self.defaults = defaults.clone();
        if self.transcript.entries().is_empty() {
            if mode_changed {
                self.set_mode(defaults.0.as_deref().unwrap_or("default"), cx);
            }
            if effort_changed {
                let effort = defaults.1.filter(|e| self.model_has_effort(e));
                self.set_effort(effort, cx);
            }
        }
        cx.notify();
    }

    pub fn set_mode(&mut self, mode: &str, cx: &mut Context<Self>) {
        if !self.capabilities().permission_modes {
            return;
        }
        self.mode = mode.to_string();
        if let Some(process) = &self.process {
            drop(process.set_permission_mode(mode));
        }
        cx.notify();
    }

    pub fn cycle_mode(&mut self, cx: &mut Context<Self>) {
        if !self.capabilities().permission_modes {
            return;
        }
        let current = self.current_mode();
        let next = MODES
            .iter()
            .position(|m| *m == current)
            .map_or(0, |i| (i + 1) % MODES.len());
        self.set_mode(MODES[next], cx);
    }

    /// The permission mode in effect.
    pub fn current_mode(&self) -> String {
        let reported = &self.transcript.info().permission_mode;
        if reported.is_empty() {
            self.mode.clone()
        } else {
            reported.clone()
        }
    }

    pub fn set_model(&mut self, model: &str, cx: &mut Context<Self>) {
        if !self.capabilities().models {
            return;
        }
        self.model = Some(model.to_string());
        if let Some(process) = &self.process {
            drop(process.set_model(model));
        }
        // Effort levels differ between models.
        if let Some(effort) = &self.effort
            && let Some(m) = self.models.iter().find(|m| m.value == model)
            && !m.efforts.contains(effort)
        {
            self.effort = None;
        }
        cx.notify();
    }

    /// Effort is a start-up flag: the process restarts (continuing the session) when idle.
    pub fn set_effort(&mut self, effort: Option<String>, cx: &mut Context<Self>) {
        if !self.capabilities().effort {
            return;
        }
        if self.effort == effort {
            return;
        }
        self.effort = effort;
        self.restart_when_idle(cx);
        cx.notify();
    }

    /// Restarts the process (continuing the conversation) for new start-up flags: now
    /// when idle, else when the turn ends.
    fn restart_when_idle(&mut self, cx: &mut Context<Self>) {
        if self.transcript.is_busy() {
            self.restart_pending = true;
        } else if self.process.is_some() || self.starting {
            self.restart(cx);
        }
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        let resume = self.session_id.clone().filter(|_| {
            self.transcript
                .entries()
                .iter()
                .any(|e| matches!(e, Entry::User { .. }))
        });
        self.start(resume, cx);
    }

    pub(crate) fn current_model(&self) -> Option<&ModelChoice> {
        let chosen = self.model.as_deref().unwrap_or("default");
        self.models
            .iter()
            .find(|m| m.value == chosen)
            .or_else(|| {
                let running = &self.transcript.info().init.model;
                self.models
                    .iter()
                    .find(|m| m.resolved.as_deref() == Some(running.as_str()))
            })
            .or_else(|| self.models.first())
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

    // Permission requests.

    /// Answers the first waiting request.
    pub fn answer_request(
        &mut self,
        allow: bool,
        always: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.answer_pending_request(allow, always, window, cx);
    }

    fn answer_pending_request(
        &mut self,
        allow: bool,
        always: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<agent::PermissionOutcome> {
        let pending = self.transcript.pending().first()?.clone();
        let process = self.process.clone()?;
        let answer = if allow {
            PermissionAnswer::Allow {
                input: pending.request.input.clone(),
                remember: if always {
                    pending.request.suggestions.clone()
                } else {
                    Vec::new()
                },
            }
        } else {
            // What's typed in the composer tells Claude what to do instead.
            let typed = self.composer.read(cx).value().trim().to_string();
            if !typed.is_empty() {
                self.composer.update(cx, |c, cx| c.clean(window, cx));
            }
            let message = if typed.is_empty() {
                "The user declined this. Don't retry it unchanged; ask what to do instead if unsure.".to_string()
            } else {
                format!("The user declined this and said: {typed}")
            };
            PermissionAnswer::Deny {
                message,
                interrupt: false,
            }
        };
        let outcome = self.send_permission_answer(process.as_ref(), &pending.request_id, &answer);
        self.sync_scroller(cx);
        cx.notify();
        outcome
    }

    fn send_permission_answer(
        &mut self,
        process: &dyn Agent,
        request_id: &str,
        answer: &PermissionAnswer,
    ) -> Option<agent::PermissionOutcome> {
        match process.answer_with_outcome(request_id, answer) {
            Ok(outcome) => {
                self.transcript
                    .record_permission_outcome(request_id, outcome);
                if outcome == agent::PermissionOutcome::Cancelled {
                    self.transcript.push_notice(NoticeKind::Warning, "The agent did not offer the selected permission scope. The request was cancelled.");
                }
                self.forget_question(request_id);
                Some(outcome)
            }
            Err(e) => {
                self.transcript
                    .push_notice(NoticeKind::Error, format!("Couldn't answer: {e}"));
                None
            }
        }
    }

    /// Approves a plan (ExitPlanMode), then switches the mode.
    pub fn approve_plan(&mut self, mode: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.answer_pending_request(true, false, window, cx)
            == Some(agent::PermissionOutcome::Allowed)
        {
            self.set_mode(mode, cx);
        }
    }

    /// Forgets the state of every question card.
    pub(crate) fn forget_questions(&mut self) {
        self.answers.clear();
        self.question_step.clear();
        self.other_boxes.clear();
    }

    fn forget_going_back(&mut self) {
        self.editing = None;
        self.rewind_prompt = None;
        self.rewinding = false;
        self.confirm_revert = None;
    }

    fn forget_question(&mut self, request_id: &str) {
        self.answers.remove(request_id);
        self.question_step.remove(request_id);
        self.other_boxes.remove(request_id);
    }

    /// The questions of an AskUserQuestion request.
    pub(crate) fn questions(input: &Value) -> Vec<Value> {
        input
            .get("questions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    /// The "Other" boxes of a question card, made on first use: Enter goes to the next
    /// question, and typing replaces a single-choice pick.
    pub(crate) fn other_boxes(
        &mut self,
        request_id: &str,
        questions: &[Value],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Entity<InputState>> {
        if let Some(boxes) = self
            .other_boxes
            .get(request_id)
            .filter(|b| b.len() == questions.len())
        {
            return boxes.clone();
        }
        let mut boxes = Vec::new();
        for (qi, q) in questions.iter().enumerate() {
            let multi = q
                .get("multiSelect")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let placeholder = if multi {
                "Something else? Type it here"
            } else {
                "Or type your own answer"
            };
            let other = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            let id = request_id.to_string();
            cx.subscribe_in(
                &other,
                window,
                move |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.question_next(window, cx),
                    InputEvent::Change => {
                        if !multi {
                            this.other_typed(&id, qi, cx);
                        }
                        cx.notify();
                    }
                    _ => {}
                },
            )
            .detach();
            boxes.push(other);
        }
        self.other_boxes
            .insert(request_id.to_string(), boxes.clone());
        boxes
    }

    /// Typing an answer to a single-choice question drops its picked option.
    fn other_typed(&mut self, request_id: &str, question: usize, cx: &mut Context<Self>) {
        let multi = self
            .transcript
            .pending()
            .iter()
            .find(|p| p.request_id == request_id)
            .and_then(|p| {
                Self::questions(&p.request.input)
                    .get(question)?
                    .get("multiSelect")?
                    .as_bool()
            })
            .unwrap_or(false);
        let typed = self
            .other_boxes
            .get(request_id)
            .and_then(|b| b.get(question))
            .is_some_and(|o| !o.read(cx).value().trim().is_empty());
        if !multi
            && typed
            && let Some(p) = self
                .answers
                .get_mut(request_id)
                .and_then(|a| a.get_mut(question))
        {
            p.clear();
        }
    }

    /// Picks an option of an AskUserQuestion request. A single-choice pick clears the
    /// typed answer and moves on to the next question.
    pub(crate) fn pick_option(
        &mut self,
        request_id: &str,
        question: usize,
        option: usize,
        multi: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picks = self.answers.entry(request_id.to_string()).or_default();
        if picks.len() <= question {
            picks.resize(question + 1, Vec::new());
        }
        let chosen = &mut picks[question];
        if multi {
            if let Some(i) = chosen.iter().position(|&o| o == option) {
                chosen.remove(i);
            } else {
                chosen.push(option);
            }
        } else {
            *chosen = vec![option];
            if let Some(other) = self
                .other_boxes
                .get(request_id)
                .and_then(|b| b.get(question))
                .cloned()
            {
                other.update(cx, |o, cx| o.set_value("", window, cx));
            }
            let count = self
                .transcript
                .pending()
                .iter()
                .find(|p| p.request_id == request_id)
                .map(|p| Self::questions(&p.request.input).len())
                .unwrap_or(0);
            if question + 1 < count {
                self.question_step
                    .insert(request_id.to_string(), question + 1);
            }
        }
        cx.notify();
    }

    /// Shows another question of the waiting question card.
    pub(crate) fn question_go(&mut self, step: usize, cx: &mut Context<Self>) {
        let Some(pending) = self.transcript.pending().first() else {
            return;
        };
        let count = Self::questions(&pending.request.input).len();
        if step < count {
            self.question_step.insert(pending.request_id.clone(), step);
            cx.notify();
        }
    }

    /// The next question, or, on the last one, sends the answers.
    pub(crate) fn question_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.transcript.pending().first().cloned() else {
            return;
        };
        let count = Self::questions(&pending.request.input).len();
        let step = self
            .question_step
            .get(&pending.request_id)
            .copied()
            .unwrap_or(0);
        if step + 1 < count {
            self.question_go(step + 1, cx);
        } else {
            self.submit_answers(window, cx);
        }
    }

    /// The answers given so far to a question card: question text → answer, for the
    /// questions that have one (picked options and the typed answer, joined).
    pub(crate) fn collect_answers(
        &self,
        request_id: &str,
        input: &Value,
        cx: &App,
    ) -> serde_json::Map<String, Value> {
        let picks = self.answers.get(request_id).cloned().unwrap_or_default();
        let boxes = self.other_boxes.get(request_id);
        let mut answers = serde_json::Map::new();
        for (qi, q) in Self::questions(input).iter().enumerate() {
            let question = q
                .get("question")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let options = q
                .get("options")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut labels: Vec<String> = picks
                .get(qi)
                .into_iter()
                .flatten()
                .filter_map(|&o| options.get(o)?.get("label")?.as_str().map(str::to_string))
                .collect();
            if let Some(typed) = boxes
                .and_then(|b| b.get(qi))
                .map(|o| o.read(cx).value().trim().to_string())
                .filter(|t| !t.is_empty())
            {
                labels.push(typed);
            }
            if !labels.is_empty() {
                answers.insert(question, Value::String(labels.join(", ")));
            }
        }
        answers
    }

    /// Sends the answers to the waiting AskUserQuestion request.
    pub fn submit_answers(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.transcript.pending().first().cloned() else {
            return;
        };
        let Some(process) = self.process.clone() else {
            return;
        };
        let answers = self.collect_answers(&pending.request_id, &pending.request.input, cx);
        if answers.is_empty() {
            return;
        }
        let mut input = pending.request.input.clone();
        input["answers"] = Value::Object(answers);
        let answer = PermissionAnswer::Allow {
            input,
            remember: Vec::new(),
        };
        self.send_permission_answer(process.as_ref(), &pending.request_id, &answer);
        self.sync_scroller(cx);
        cx.notify();
    }

    // Slash commands.

    /// The whole slash command menu: the chat's own commands, the ones configured for
    /// the agent, the agent's own, then configured skills; the first of each name wins.
    pub(crate) fn menu_commands(&self) -> Vec<CommandInfo> {
        let info = |c: agent::SlashCommand, kind| CommandInfo {
            name: c.name,
            description: c.description,
            argument_hint: c.argument_hint,
            kind,
        };
        let app = |name: &str, description: &str, hint: &str| CommandInfo {
            name: name.into(),
            description: description.into(),
            argument_hint: hint.into(),
            kind: CommandKind::App,
        };
        let mut all = vec![app("clear", "Start a new chat", "")];
        if self.capabilities().models && !self.models.is_empty() {
            all.push(app("model", "Choose the model", "<model>"));
        }
        // A configured command without a prompt is the agent's own, when it has one.
        all.extend(
            self.extra
                .commands()
                .into_iter()
                .filter(|c| {
                    self.extra.expands(&c.name) || !self.commands.iter().any(|a| a.name == c.name)
                })
                .map(|c| info(c, CommandKind::Configured)),
        );
        all.extend(self.commands.iter().cloned());
        all.extend(
            self.extra
                .skills()
                .into_iter()
                .map(|c| info(c, CommandKind::Skill)),
        );
        let mut seen = std::collections::HashSet::new();
        all.retain(|c| seen.insert(c.name.clone()));
        all
    }

    /// Commands matching what's typed (`/` and no space yet), or the models after
    /// `/model `.
    pub(crate) fn matching_commands(&self, cx: &App) -> Vec<CommandInfo> {
        let text = self.composer.read(cx).value();
        let Some(prefix) = text.strip_prefix('/') else {
            return Vec::new();
        };
        if let Some(wanted) = prefix.strip_prefix("model ")
            && !wanted.contains(char::is_whitespace)
            && self.capabilities().models
        {
            let wanted = wanted.to_lowercase();
            return self
                .models
                .iter()
                .filter(|m| {
                    m.value.to_lowercase().contains(&wanted)
                        || m.display_name.to_lowercase().contains(&wanted)
                })
                .take(8)
                .map(|m| CommandInfo {
                    name: format!("model {}", m.value),
                    description: m.display_name.clone(),
                    argument_hint: String::new(),
                    kind: CommandKind::App,
                })
                .collect();
        }
        if prefix.contains(char::is_whitespace) {
            return Vec::new();
        }
        let prefix = prefix.to_lowercase();
        let all = self.menu_commands();
        let mut found: Vec<CommandInfo> = all
            .iter()
            .filter(|c| c.name.to_lowercase().starts_with(&prefix))
            .cloned()
            .collect();
        found.extend(
            all.iter()
                .filter(|c| {
                    !c.name.to_lowercase().starts_with(&prefix)
                        && c.name.to_lowercase().contains(&prefix)
                })
                .cloned(),
        );
        found.truncate(24);
        found
    }

    /// Updates skill directories and disabled skill names and rescans `/` commands.
    pub fn set_extra_skills(
        &mut self,
        skill_dirs: Vec<String>,
        disabled_skills: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if self.template.skill_dirs == skill_dirs
            && self.template.disabled_skills == disabled_skills
        {
            return;
        }
        self.template.skill_dirs = skill_dirs;
        self.template.disabled_skills = disabled_skills;
        self.extra = agent::ExtraCommands::load(&self.template);
        cx.notify();
    }

    pub(crate) fn complete_command(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = format!("/{name} ");
        self.composer.update(cx, |c, cx| {
            c.set_value(text, window, cx);
            c.focus(window, cx);
        });
        // Typing goes after the command, not before it.
        window.dispatch_action(Box::new(MoveToEnd), cx);
        self.command_ix = 0;
        cx.notify();
    }

    // Images.

    pub fn attach_image(&mut self, name: String, image: Image, cx: &mut Context<Self>) {
        let media_type = match image.format {
            ImageFormat::Png => "image/png",
            ImageFormat::Jpeg => "image/jpeg",
            ImageFormat::Gif => "image/gif",
            ImageFormat::Webp => "image/webp",
            _ => {
                self.transcript.push_notice(
                    NoticeKind::Warning,
                    format!("{name}: only PNG, JPEG, GIF and WebP images can be sent."),
                );
                self.sync_scroller(cx);
                cx.notify();
                return;
            }
        };
        use base64::Engine as _;
        let data = ImageData {
            media_type: media_type.into(),
            data: base64::engine::general_purpose::STANDARD.encode(image.bytes()),
        };
        self.attachments.push(Attachment {
            name,
            image: Arc::new(image),
            data,
        });
        cx.notify();
    }

    pub fn attach_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut others = Vec::new();
        for path in paths {
            let format = match path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("png") => Some(ImageFormat::Png),
                Some("jpg" | "jpeg") => Some(ImageFormat::Jpeg),
                Some("gif") => Some(ImageFormat::Gif),
                Some("webp") => Some(ImageFormat::Webp),
                _ => None,
            };
            match format.and_then(|f| Some((f, std::fs::read(&path).ok()?))) {
                Some((format, bytes)) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.attach_image(name, Image::from_bytes(format, bytes), cx);
                }
                // Other files go in as @-mentions, which Claude Code reads.
                None => others.push(format!(
                    "@{}",
                    crate::chat_core::tools::display_path(&path.to_string_lossy(), &self.cwd)
                )),
            }
        }
        if !others.is_empty() {
            self.composer.update(cx, |c, cx| {
                let mut text = c.value().to_string();
                if !text.is_empty() && !text.ends_with(' ') {
                    text.push(' ');
                }
                text.push_str(&others.join(" "));
                text.push(' ');
                c.set_value(text, window, cx);
                c.focus(window, cx);
            });
        }
    }

    pub(crate) fn pick_images(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = this.update_in(cx, |this, window, cx| this.attach_paths(paths, window, cx));
            }
        })
        .detach();
    }

    pub(crate) fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| this.set_cwd(path, window, cx));
            }
        })
        .detach();
    }

    // Places: projects, environments, extra folders.

    /// Updates the host-configured environments list shown in the environment picker.
    pub fn set_configured_environments(
        &mut self,
        envs: Vec<ConfiguredEnvironment>,
        cx: &mut Context<Self>,
    ) {
        if self.configured_environments.as_ref() != Some(&envs) {
            self.configured_environments = Some(envs);
            cx.notify();
        }
    }

    /// Updates the list of onboarded providers and their models.
    pub fn set_available_providers(
        &mut self,
        mut providers: Vec<ProviderModels>,
        active_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        for incoming in &mut providers {
            if let Some(existing) = self
                .available_providers
                .iter()
                .find(|p| p.id == incoming.id)
                && existing.models.len() > incoming.models.len()
            {
                incoming.models = existing.models.clone();
            }
            if active_id.as_deref() == Some(incoming.id.as_str())
                && self.models.len() > incoming.models.len()
            {
                incoming.models = self.models.clone();
            }
        }
        let same_list = self.available_providers.len() == providers.len()
            && self
                .available_providers
                .iter()
                .zip(&providers)
                .all(|(a, b)| a.id == b.id && a.name == b.name && a.models == b.models);
        if !same_list || self.active_provider_id != active_id {
            let active_changed = self.active_provider_id != active_id;
            self.available_providers = providers;
            self.active_provider_id = active_id.clone();
            if active_changed || self.preview_provider_id.is_none() {
                self.preview_provider_id = active_id;
            }
            self.probe_provider_models(cx);
            cx.notify();
        }
    }

    /// Probes inactive local providers (`Claude` / `Acp`) once in the background so their full
    /// live model lists are ready in the Provider -> Models menu even before switching to them.
    fn probe_provider_models(&mut self, cx: &mut Context<Self>) {
        for prov in &self.available_providers {
            if self.active_provider_id.as_deref() == Some(prov.id.as_str()) {
                continue;
            }
            if !matches!(prov.agent.kind, AgentKind::Claude | AgentKind::Acp)
                || !prov.agent.environment.is_local()
            {
                continue;
            }
            if load_cached_provider_models(&prov.agent).is_some() {
                continue;
            }
            if !self.probed_providers.insert(prov.id.clone()) {
                continue;
            }
            let prov_id = prov.id.clone();
            let mut probe_opts = prov.agent.clone();
            probe_opts.mcp_config = None;
            cx.spawn(async move |this, cx| {
                let spawned = cx
                    .background_spawn({
                        let opts = probe_opts.clone();
                        async move { agent::spawn(&opts) }
                    })
                    .await;
                let Ok((process, _events)) = spawned else {
                    return;
                };
                let reply = process.initialize().await;
                process.kill();
                let Ok(Ok(val)) = reply else {
                    return;
                };
                let parsed = parse_initialize_models(&val);
                if parsed.is_empty() {
                    return;
                }
                save_cached_provider_models(&probe_opts, &parsed);
                let _ = this.update(cx, |this, cx| {
                    if let Some(p) = this
                        .available_providers
                        .iter_mut()
                        .find(|p| p.id == prov_id)
                    {
                        p.models = parsed.clone();
                    }
                    if this.active_provider_id.as_deref() == Some(prov_id.as_str()) {
                        this.models = parsed;
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(crate) fn set_preview_provider(&mut self, id: String, cx: &mut Context<Self>) {
        if self.preview_provider_id.as_deref() != Some(&id) {
            self.preview_provider_id = Some(id);
            cx.notify();
        }
    }

    /// Whether the user can still switch providers (only before the conversation has started).
    /// Note: ACP and Claude processes emit a `session_id` immediately on startup before any
    /// user message is sent, so we check actual conversation turns/activity rather than `session_id`.
    pub fn can_switch_provider(&self) -> bool {
        !self.resumed_session
            && self.queued.is_empty()
            && self.held.is_empty()
            && !self.transcript.is_busy()
            && !self.transcript.entries().iter().any(|e| {
                matches!(
                    e,
                    Entry::User { .. }
                        | Entry::Text { .. }
                        | Entry::Thinking { .. }
                        | Entry::Tool(_)
                        | Entry::TurnEnd(_)
                )
            })
    }

    /// Switches to `provider_id` + `model_value` before the first message is sent.
    pub fn switch_provider(
        &mut self,
        provider_id: &str,
        model_value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_switch_provider() {
            return;
        }
        let Some(entry) = self
            .available_providers
            .iter()
            .find(|p| p.id == provider_id)
            .cloned()
        else {
            return;
        };
        self.active_provider_id = Some(entry.id.clone());
        self.preview_provider_id = Some(entry.id.clone());
        let mut agent = entry.agent;
        agent.model = if model_value == "default" || model_value.is_empty() {
            None
        } else {
            Some(model_value.to_string())
        };
        self.set_agent(agent, window, cx);
        if !entry.models.is_empty() {
            self.models = entry.models;
        }
        self.model = (!model_value.is_empty()).then(|| model_value.to_string());
        cx.emit(ChatEvent::ProviderSelected(entry.id));
        cx.notify();
    }

    /// Recent projects and SSH hosts, read off the main thread.
    fn refresh_places(&mut self, cx: &mut Context<Self>) {
        let claude = history::claude_dir_for(&self.template.env);
        let load_ssh = self.configured_environments.is_none();
        cx.spawn(async move |this, cx| {
            let (projects, hosts) = cx
                .background_spawn(async move {
                    (
                        history::recent_projects(claude, 12),
                        if load_ssh {
                            crate::chat_core::environment::ssh_hosts()
                        } else {
                            Vec::new()
                        },
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.recent_projects = projects;
                if load_ssh {
                    this.ssh_hosts = hosts;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens a project on this computer (a new conversation).
    pub fn open_project(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.environment.is_local() && self.environment != Environment::Cloud {
            self.environment = Environment::Local;
        }
        self.set_cwd(path, window, cx);
        self.refresh_places(cx);
        self.refresh_plugins(cx);
    }

    /// Runs Claude Code somewhere else (a new conversation). SSH starts in the host's home
    /// folder, or the last folder used there.
    pub fn set_environment(
        &mut self,
        environment: Environment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.environment == environment {
            return;
        }
        let cwd = match &environment {
            Environment::Ssh { host } => PathBuf::from(
                self.remote_folders
                    .iter()
                    .find(|(h, _)| h == host)
                    .map(|(_, f)| f.clone())
                    .unwrap_or_else(|| "~".into()),
            ),
            Environment::Local | Environment::Cloud => self.local_cwd.clone(),
        };
        self.environment = environment;
        self.remote_folder = None;
        self.set_cwd(cwd, window, cx);
    }

    /// Opens a folder on the SSH host.
    pub fn open_remote_folder(
        &mut self,
        folder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Environment::Ssh { host } = self.environment.clone() else {
            return;
        };
        let folder = folder.trim().trim_end_matches('/').to_string();
        let folder = if folder.is_empty() {
            "~".to_string()
        } else {
            folder
        };
        self.remote_folders
            .retain(|(h, f)| !(h == &host && f == &folder));
        self.remote_folders.insert(0, (host, folder.clone()));
        self.remote_folder = None;
        self.set_cwd(PathBuf::from(folder), window, cx);
    }

    /// Shows the box for typing a folder on the SSH host.
    pub(crate) fn ask_remote_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.cwd.to_string_lossy().into_owned();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("~/code/project")
                .default_value(current)
        });
        cx.subscribe_in(
            &input,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let folder = input.read(cx).value().to_string();
                    this.open_remote_folder(folder, window, cx);
                }
            },
        )
        .detach();
        input.update(cx, |i, cx| i.focus(window, cx));
        self.remote_folder = Some(input);
        cx.notify();
    }

    /// Gives Claude more folders (on this computer) to read and edit.
    pub fn add_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.capabilities().add_dirs {
            return;
        }
        if !self.environment.is_local() {
            self.transcript.push_notice(
                NoticeKind::Warning,
                "Extra folders work for local sessions only.",
            );
            self.sync_scroller(cx);
            cx.notify();
            return;
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Add".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = this.update(cx, |this, cx| {
                    let before = this.add_dirs.len();
                    for p in paths {
                        if p != this.cwd && !this.add_dirs.contains(&p) {
                            this.add_dirs.push(p);
                        }
                    }
                    if this.add_dirs.len() != before {
                        this.restart_when_idle(cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn remove_folder(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.add_dirs.len() {
            self.add_dirs.remove(ix);
            self.restart_when_idle(cx);
            cx.notify();
        }
    }

    /// Styles the markdown in the message box (bold, code, headings…) as it's typed.
    pub(crate) fn highlight_composer(&mut self, cx: &mut Context<Self>) {
        use crate::chat_core::markdown_marks::{Mark, marks};
        use gpui_kit::component::ActiveTheme as _;
        let theme = cx.theme().clone();
        let tint = hsla(0., 0., 0.5, 0.12);
        let text = self.composer.read(cx).value().to_string();
        let styled: Vec<(std::ops::Range<usize>, HighlightStyle)> = marks(&text)
            .into_iter()
            .map(|(range, mark)| {
                let style = match mark {
                    Mark::Heading | Mark::Bold => HighlightStyle {
                        font_weight: Some(FontWeight::BOLD),
                        ..Default::default()
                    },
                    Mark::Italic => HighlightStyle {
                        font_style: Some(FontStyle::Italic),
                        ..Default::default()
                    },
                    Mark::Strike => HighlightStyle {
                        strikethrough: Some(StrikethroughStyle {
                            thickness: px(1.),
                            color: Some(theme.muted_foreground),
                        }),
                        ..Default::default()
                    },
                    Mark::Code | Mark::CodeBlock => HighlightStyle {
                        background_color: Some(tint),
                        ..Default::default()
                    },
                    Mark::Link => HighlightStyle {
                        color: Some(theme.link),
                        underline: Some(UnderlineStyle {
                            thickness: px(1.),
                            color: Some(theme.link),
                            wavy: false,
                        }),
                        ..Default::default()
                    },
                    Mark::Quote => HighlightStyle {
                        color: Some(theme.muted_foreground),
                        font_style: Some(FontStyle::Italic),
                        ..Default::default()
                    },
                    Mark::Syntax => HighlightStyle {
                        color: Some(theme.muted_foreground.opacity(0.7)),
                        ..Default::default()
                    },
                };
                (range, style)
            })
            .collect();
        // The input draws one style per range: split overlapping marks (`**` inside a
        // heading, code in a quote) into pieces with the styles merged, inner on top.
        let decorations = flatten(&styled)
            .into_iter()
            .map(|(range, style)| TextDecoration::new(range, style))
            .collect();
        self.composer
            .update(cx, |c, cx| c.set_decorations(decorations, cx));
    }

    /// Opens the slash command list.
    pub fn show_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| {
            if c.value().is_empty() {
                c.set_value("/", window, cx);
            }
            c.focus(window, cx);
        });
        self.command_ix = 0;
        cx.notify();
    }

    /// Moves the conversation to a new Claude Code cloud session: it starts from a summary
    /// of what was said here (the cloud can't read this computer's transcript), working on
    /// the project's Git repository.
    pub fn continue_in_cloud(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.environment == Environment::Cloud {
            return;
        }
        let mut lines = Vec::new();
        for e in self.transcript.entries() {
            match e {
                Entry::User { text, .. } if !text.trim().is_empty() => {
                    lines.push(format!("Me: {}", text.trim()))
                }
                Entry::Text { text, .. } if !text.trim().is_empty() => {
                    lines.push(format!("Claude: {}", text.trim()))
                }
                _ => {}
            }
        }
        // The latest part matters most; keep the message a reasonable size.
        let mut history = String::new();
        for line in lines.iter().rev() {
            if history.len() + line.len() > 12_000 {
                history.insert_str(0, "…\n\n");
                break;
            }
            history.insert_str(0, &format!("{line}\n\n"));
        }
        let title = self.title();
        let folder = self
            .cwd
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let message = if history.is_empty() {
            None
        } else {
            Some(format!(
                "This continues a conversation I started on my computer in {folder}. Here is what we said:\n\n{}\n\nPick up where we left off.",
                history.trim_end()
            ))
        };
        self.environment = Environment::Cloud;
        self.cloud_description = Some(title);
        self.new_chat(window, cx);
        if let Some(message) = message {
            self.send_text(message, Vec::new(), cx);
        }
    }

    // Plugins and MCP servers.

    pub(crate) fn refresh_plugins(&mut self, cx: &mut Context<Self>) {
        if (!self.environment.is_local() && self.environment != Environment::Cloud)
            || !self.capabilities().plugins
        {
            self.plugins.clear();
            return;
        }
        let program = self.template.program.clone();
        let vars = self.template.env.clone();
        let cwd = self.cwd.clone();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move { plugins::list(program.as_deref(), &vars, &cwd) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(found) = found {
                    this.plugins = found;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Asks for the MCP servers' status; asks again while some are still connecting.
    fn refresh_mcp(&mut self, attempt: u32, cx: &mut Context<Self>) {
        if !self.capabilities().plugins {
            return;
        }
        let Some(process) = self.process.clone() else {
            return;
        };
        let generation = self.generation;
        let reply = process.mcp_status();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(reply)) = reply.await else { return };
            let again = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return false;
                }
                this.mcp = plugins::parse_mcp(&reply);
                cx.notify();
                this.mcp.iter().any(|m| m.status == "pending")
            });
            if matches!(again, Ok(true)) && attempt < 6 {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = this.update(cx, |this, cx| this.refresh_mcp(attempt + 1, cx));
            }
        })
        .detach();
    }

    /// Turns a plugin on or off (in the user's Claude Code settings), then reloads plugins
    /// in the running session.
    pub fn set_plugin_enabled(&mut self, id: String, enabled: bool, cx: &mut Context<Self>) {
        let program = self.template.program.clone();
        let vars = self.template.env.clone();
        let cwd = self.cwd.clone();
        if let Some(p) = self.plugins.iter_mut().find(|p| p.id == id) {
            p.enabled = enabled;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    plugins::set_enabled(program.as_deref(), &vars, &cwd, &id, enabled)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(e) = result {
                    this.transcript.push_notice(
                        NoticeKind::Error,
                        format!("Couldn't change the plugin: {e}"),
                    );
                    this.sync_scroller(cx);
                }
                this.refresh_plugins(cx);
                this.reload_plugins(cx);
            });
        })
        .detach();
    }

    fn reload_plugins(&mut self, cx: &mut Context<Self>) {
        let Some(process) = self.process.clone() else {
            return;
        };
        let reply = process.reload_plugins();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(reply)) = reply.await {
                let _ = this.update(cx, |this, cx| {
                    this.apply_initialize(&serde_json::json!({ "commands": reply.get("commands").cloned().unwrap_or_default() }), cx);
                    this.mcp = plugins::parse_mcp(&reply);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn set_mcp_enabled(&mut self, name: String, enabled: bool, cx: &mut Context<Self>) {
        let Some(process) = self.process.clone() else {
            return;
        };
        let reply = process.mcp_toggle(&name, enabled);
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(e)) = result {
                    this.transcript
                        .push_notice(NoticeKind::Error, format!("Couldn't change {name}: {e}"));
                    this.sync_scroller(cx);
                }
                this.refresh_mcp(0, cx);
            });
        })
        .detach();
    }

    pub fn reconnect_mcp(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(process) = self.process.clone() else {
            return;
        };
        if let Some(m) = self.mcp.iter_mut().find(|m| m.name == name) {
            m.status = "pending".into();
        }
        cx.notify();
        let reply = process.mcp_reconnect(&name);
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(e)) = result {
                    this.transcript
                        .push_notice(NoticeKind::Error, format!("Couldn't reconnect {name}: {e}"));
                    this.sync_scroller(cx);
                }
                this.refresh_mcp(0, cx);
            });
        })
        .detach();
    }

    // Voice input.

    pub fn can_dictate(&self) -> bool {
        self.dictation_program.is_some()
    }

    /// Starts listening, or stops and keeps the words in the composer.
    pub fn toggle_dictation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = &self.dictation {
            d.stop();
            return;
        }
        let Some(program) = self.dictation_program.clone() else {
            return;
        };
        let (d, mut events) = match Dictation::start(&program, &[]) {
            Ok(started) => started,
            Err(e) => {
                self.transcript.push_notice(
                    NoticeKind::Error,
                    format!("Couldn't start voice input: {e:#}"),
                );
                self.sync_scroller(cx);
                cx.notify();
                return;
            }
        };
        self.dictation = Some(Arc::new(d));
        self.dictation_prefix = self.composer.read(cx).value().to_string();
        self.listening = true;
        self.focus_composer(window, cx);
        cx.notify();
        self._dictation_task = Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.next().await {
                let done = this
                    .update_in(cx, |this, window, cx| {
                        match event {
                            DictationEvent::Listening => {}
                            DictationEvent::Partial(words) | DictationEvent::Final(words) => {
                                let text = dictation::join(&this.dictation_prefix, &words);
                                this.composer
                                    .update(cx, |c, cx| c.set_value(text, window, cx));
                                this.highlight_composer(cx);
                            }
                            DictationEvent::Error(e) => {
                                this.transcript
                                    .push_notice(NoticeKind::Warning, format!("Voice input: {e}"));
                                this.sync_scroller(cx);
                            }
                            DictationEvent::Ended => {
                                this.dictation = None;
                                this.listening = false;
                                cx.notify();
                                return true;
                            }
                        }
                        cx.notify();
                        false
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        }));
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

/// A message that starts with a slash command: its name and the rest (trimmed).
fn slash_command(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start().strip_prefix('/')?;
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    let name = &text[..end];
    (!name.is_empty() && !name.contains('/')).then(|| (name, text[end..].trim()))
}

fn parse_initialize_models(reply: &Value) -> Vec<ModelChoice> {
    let get = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    reply
        .get("models")
        .and_then(Value::as_array)
        .map(|models| {
            models
                .iter()
                .map(|m| ModelChoice {
                    value: get(m, "value"),
                    display_name: get(m, "displayName"),
                    description: get(m, "description"),
                    resolved: m
                        .get("resolvedModel")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    efforts: m
                        .get("supportedEffortLevels")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(|e| e.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .filter(|m| !m.value.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn provider_models_cache_path() -> Option<PathBuf> {
    crate::chat_core::env::home().map(|h| h.join(".bellona").join("provider_models_cache.json"))
}

fn provider_models_cache_key(agent: &AgentOptions) -> Option<String> {
    if !matches!(agent.kind, AgentKind::Claude | AgentKind::Acp) {
        return None;
    }
    let prog = agent
        .program
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    Some(format!("{:?}:{prog}", agent.kind))
}

fn provider_models_memory_cache() -> &'static std::sync::Mutex<HashMap<String, Vec<ModelChoice>>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<HashMap<String, Vec<ModelChoice>>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        let initial = provider_models_cache_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<HashMap<String, Vec<ModelChoice>>>(&raw).ok())
            .unwrap_or_default();
        std::sync::Mutex::new(initial)
    })
}

fn load_cached_provider_models(agent: &AgentOptions) -> Option<Vec<ModelChoice>> {
    let key = provider_models_cache_key(agent)?;
    let guard = provider_models_memory_cache().lock().ok()?;
    guard.get(&key).filter(|m| !m.is_empty()).cloned()
}

fn save_cached_provider_models(agent: &AgentOptions, models: &[ModelChoice]) {
    if models.is_empty() {
        return;
    }
    let Some(key) = provider_models_cache_key(agent) else {
        return;
    };
    let snapshot = {
        let Ok(mut guard) = provider_models_memory_cache().lock() else {
            return;
        };
        if guard.get(&key).is_some_and(|existing| existing == models) {
            return;
        }
        guard.insert(key, models.to_vec());
        guard.clone()
    };
    if let Some(path) = provider_models_cache_path() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&snapshot) {
            let _ = std::fs::write(path, json);
        }
    }
}

pub fn default_models_for(agent: &AgentOptions) -> Vec<ModelChoice> {
    if let Some(cached) = load_cached_provider_models(agent) {
        return cached;
    }
    let efforts = vec!["low".into(), "medium".into(), "high".into()];
    let choice = |value: &str, display_name: &str, description: &str| ModelChoice {
        value: value.into(),
        display_name: display_name.into(),
        description: description.into(),
        resolved: None,
        efforts: efforts.clone(),
    };
    let prog = agent
        .program
        .as_ref()
        .map(|p| p.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match agent.kind {
        AgentKind::Claude => vec![
            choice("default", "Default (recommended)", "Claude Code default"),
            choice("sonnet", "Sonnet", "Balanced speed and intelligence"),
            choice("opus", "Opus", "Most capable reasoning"),
            choice("haiku", "Haiku", "Fastest responses"),
        ],
        AgentKind::Codex => {
            let mut models = load_codex_cached_models();
            if models.is_empty() {
                models = vec![
                    choice("default", "Default (recommended)", "Codex default"),
                    choice(
                        "gpt-5.3-codex",
                        "GPT-5.3 Codex",
                        "Latest agentic coding model",
                    ),
                    choice("gpt-5.2-codex", "GPT-5.2 Codex", "Fast coding model"),
                    choice("o3", "o3", "Deep reasoning"),
                ];
            } else {
                models.insert(
                    0,
                    choice("default", "Default (recommended)", "Codex CLI default"),
                );
            }
            models
        }
        AgentKind::Acp
            if prog.contains("gemini") || prog.contains("agy") || prog.contains("antigravity") =>
        {
            vec![
                choice("default", "Default (recommended)", "Agent default"),
                choice(
                    "gemini-2.5-pro",
                    "Gemini 2.5 Pro",
                    "Best reasoning & coding",
                ),
                choice("gemini-2.5-flash", "Gemini 2.5 Flash", "Fast responses"),
            ]
        }
        AgentKind::Acp => vec![choice("default", "Default (recommended)", "Agent default")],
        AgentKind::CodeRabbit | AgentKind::Cli => Vec::new(),
    }
}

/// Reads Codex's live model catalog from `~/.codex/models_cache.json` (populated by Codex CLI/App Server).
fn load_codex_cached_models() -> Vec<ModelChoice> {
    let Some(home) = crate::chat_core::env::home() else {
        return Vec::new();
    };
    let path = home.join(".codex").join("models_cache.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    let Some(items) = json.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut indexed: Vec<(i64, ModelChoice)> = items
        .iter()
        .filter(|m| m.get("visibility").and_then(Value::as_str) == Some("list"))
        .filter_map(|m| {
            let slug = m.get("slug").and_then(Value::as_str)?.trim().to_string();
            if slug.is_empty() {
                return None;
            }
            let display_name = m
                .get("display_name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| slug.clone());
            let description = m
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let efforts = m
                .get("supported_reasoning_levels")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|e| e.get("effort").and_then(Value::as_str).map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let priority = m.get("priority").and_then(Value::as_i64).unwrap_or(999);
            Some((
                priority,
                ModelChoice {
                    value: slug,
                    display_name,
                    description,
                    resolved: None,
                    efforts,
                },
            ))
        })
        .collect();
    indexed.sort_by_key(|(prio, _)| *prio);
    indexed.into_iter().map(|(_, m)| m).collect()
}
