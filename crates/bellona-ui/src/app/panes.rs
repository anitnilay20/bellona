//! The Chats and IDE panes: Claude Code's chat (`chat-ui`) and the code editor
//! (`ide-ui`), created on first use for the active project, and the glue that lets
//! them use the app's own terminal and browser islands.
//!
//! - A file clicked in the chat opens in the IDE (at its line).
//! - Claude's shell commands stream into the terminal's "Agent Output" tab.
//! - A local dev server Claude starts opens in the browser island.
//! - The IDE's ⌘J and language server installs use the terminal island.

use std::path::PathBuf;
use std::time::Duration;

use chat_ui::{ChatEvent, ChatOptions, ChatView};
use gpui_kit::{BorrowAppContext, Context, Entity, Window};
use ide_ui::{IdeEvent, IdeWorkspace, PanelOptions as IdePanelOptions};
use orchestrator_ui::{
    OrchestratorEvent, OrchestratorView, PanelOptions as OrchestratorPanelOptions,
};
use terminal_ui::{TerminalPanel, TerminalView};

use bellona_core::settings::AgentConnection;
use chat_ui::chat_core::Environment;
use uuid::Uuid;

use crate::app::App;
use crate::app::agents::{self, ProjectAgent};

/// A project's IDE and terminal while another project is picked.
#[derive(Default)]
pub(crate) struct ParkedPanes {
    ide: Option<Entity<IdeWorkspace>>,
    terminal: Option<Entity<TerminalPanel>>,
    log_tab: Option<Entity<TerminalView>>,
}
use crate::router::{Route, Router, SettingRoutes};
use crate::settings::SettingsStore;

impl App {
    /// The chat for the active project, created on first use with the project's agent.
    /// `None` while the project has no agent the chat can run (nothing is started).
    pub(crate) fn ensure_chat(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<ChatView>> {
        let settings = &cx.global::<SettingsStore>().settings;
        let configured_envs = configured_chat_environments(settings);
        let disabled_skills = settings.disabled_skills.clone();
        let active_pick = self.chat_agent_pick(cx).map(|p| p.id.to_string());
        let providers = self.configured_chat_providers(cx);
        if let Some(chat) = &self.chat {
            let chat = chat.clone();
            let skill_dirs = resolved_skill_dirs(
                &cx.global::<SettingsStore>().settings,
                self.chat_agent.as_ref(),
                Vec::new(),
            );
            chat.update(cx, |c, cx| {
                c.set_configured_environments(configured_envs, cx);
                c.set_extra_skills(skill_dirs, disabled_skills, cx);
                c.set_available_providers(providers, active_pick, cx);
            });
            return Some(chat);
        }
        let picked = self.chat_agent_pick(cx)?;
        let agent = picked.chat.ok()?;
        let cwd = self.active_cwd(cx);
        self.pane_cwd = Some(cwd.clone());
        let mut options = ChatOptions::new(cwd);
        let settings = &cx.global::<SettingsStore>().settings;
        let agent_conn = settings.agents.get(&picked.id).cloned();
        options.configured_environments = Some(configured_envs);
        options.available_providers = providers;
        options.active_provider_id = Some(picked.id.to_string());
        let mut chosen_env = agent.environment;
        if chosen_env == Environment::Local
            && let Some(active_id) = settings.active_environment
            && let Some(entry) = settings.environments.iter().find(|e| e.id == active_id)
        {
            match &entry.kind {
                bellona_core::settings::EnvironmentKind::Local => {}
                bellona_core::settings::EnvironmentKind::Ssh { host, user, .. } => {
                    let target = if user.trim().is_empty() {
                        host.trim().to_string()
                    } else {
                        format!("{}@{}", user.trim(), host.trim())
                    };
                    if !target.is_empty() {
                        chosen_env = Environment::Ssh { host: target };
                    }
                }
                bellona_core::settings::EnvironmentKind::Cloud { .. } => {
                    chosen_env = Environment::Cloud;
                }
            }
        }
        if matches!(chosen_env, Environment::Ssh { .. }) {
            options.cwd = PathBuf::from("~");
            options.agent.cwd = options.cwd.clone();
        }
        options.agent.kind = agent.kind;
        options.agent.name = agent.name;
        options.agent.program = agent.program;
        options.agent.env = agent.env;
        options.agent.extra_args = agent.extra_args;
        options.agent.commands = agent.commands;
        options.agent.skill_dirs =
            resolved_skill_dirs(settings, agent_conn.as_ref(), agent.skill_dirs);
        options.agent.global_skill_dir =
            bellona_core::config_dir::config_root().map(|root| root.join("skills"));
        options.agent.disabled_skills = settings.disabled_skills.clone();
        options.agent.remote_program = agent.remote_program;
        options.agent.environment = chosen_env;
        options.file_links = true;
        // The app's context sidebar lists the conversations.
        options.conversations = false;
        // The project is picked in the app's top bar.
        options.project_picker = false;
        // Claude gets the app's IDE, terminal and browser tools (the socket first).
        self.sync_mcp(cx);
        let disabled_mcp = cx
            .global::<SettingsStore>()
            .settings
            .disabled_mcp_servers
            .clone();
        options.agent.mcp_config = self.chat_mcp_config_with_registry(&disabled_mcp);
        self.chat_agent = agent_conn;
        let chat = chat_ui::panel(options, window, cx);
        cx.subscribe_in(&chat, window, |this, _, event: &ChatEvent, window, cx| {
            this.on_chat_event(event, window, cx)
        })
        .detach();
        // The title controls and the conversations list are drawn here.
        cx.observe(&chat, |_, _, cx| cx.notify()).detach();
        self.chat = Some(chat.clone());
        Some(chat)
    }

    /// The agent the chat runs for the active project (see [`agents::pick`]).
    pub(crate) fn chat_agent_pick(&self, cx: &gpui_kit::App) -> Option<ProjectAgent> {
        let settings = &cx.global::<SettingsStore>().settings;
        let picked = settings
            .active_project
            .and_then(|p| self.chat_picks.get(&p).copied());
        agents::pick(agents::project_agents(settings), picked)
    }

    /// Starts a brand-new conversation with the chosen agent.
    pub(crate) fn start_new_chat_with_agent(
        &mut self,
        agent: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pick_chat_agent(agent, window, cx);
        if let Some(chat) = &self.chat {
            chat.update(cx, |chat, cx| chat.new_chat(window, cx));
        }
    }

    /// Runs another of the active project's agents in the chat (a new conversation).
    pub(crate) fn pick_chat_agent(
        &mut self,
        agent: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(project) = cx.global::<SettingsStore>().settings.active_project {
            self.chat_picks.insert(project, agent);
        }
        self.sync_chat_agent(false, window, cx);
        cx.notify();
    }

    /// Restarts the chat when its agent changed (picked, edited, or another project's),
    /// or when `moved` to another project folder; stops it when the project has no agent
    /// the chat can run.
    fn sync_chat_agent(&mut self, moved: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.chat.clone() else {
            return;
        };
        let settings = &cx.global::<SettingsStore>().settings;
        let picked = self.chat_agent_pick(cx);
        let connection = picked
            .as_ref()
            .and_then(|p| settings.agents.get(&p.id).cloned());
        // A renamed agent keeps running.
        let key = |c: &Option<AgentConnection>| c.as_ref().map(|c| (c.id, c.agent_type.clone()));
        if !moved && key(&connection) == key(&self.chat_agent) {
            // New commands or skill folders apply without a restart.
            let extra = |c: &Option<AgentConnection>| {
                c.as_ref()
                    .map(|c| (c.commands.clone(), c.skill_dirs.clone()))
            };
            if extra(&connection) != extra(&self.chat_agent)
                && let Some(Ok(agent)) = picked.map(|p| p.chat)
            {
                chat.update(cx, |chat, cx| {
                    chat.set_commands(agent.commands, agent.skill_dirs, cx)
                });
            }
            self.chat_agent = connection;
            return;
        }
        self.chat_agent = connection;
        match picked.and_then(|p| p.chat.ok()) {
            Some(mut agent) => {
                agent.cwd = self.active_cwd(cx);
                // The socket moved with the project (`sync_mcp` runs first).
                let disabled_mcp = cx
                    .global::<SettingsStore>()
                    .settings
                    .disabled_mcp_servers
                    .clone();
                let config = self.chat_mcp_config_with_registry(&disabled_mcp);
                chat.update(cx, |chat, cx| {
                    chat.set_mcp_config(config);
                    chat.set_agent(agent, window, cx);
                });
            }
            None => chat.update(cx, |chat, cx| chat.stop_agent(cx)),
        }
    }

    /// The IDE for the active project, created on first use. Its Files/Search sidebar is
    /// drawn in the app's context sidebar, and its terminal is the app's terminal island.
    pub(crate) fn ensure_ide(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<IdeWorkspace> {
        if let Some(ide) = &self.ide {
            return ide.clone();
        }
        let cwd = self.active_cwd(cx);
        self.pane_cwd.get_or_insert(cwd.clone());
        let ide = IdeWorkspace::panel(
            IdePanelOptions::new(cwd).sidebar(false).terminal(true),
            window,
            cx,
        );
        cx.subscribe_in(&ide, window, |this, _, event: &IdeEvent, window, cx| {
            this.on_ide_event(event, window, cx)
        })
        .detach();
        cx.observe(&ide, |_, _, cx| cx.notify()).detach();
        self.ide = Some(ide.clone());
        ide
    }

    /// The 2.5D Command Map for the active project, created on first use.
    pub(crate) fn ensure_orchestrator(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<OrchestratorView> {
        if let Some(orch) = &self.orchestrator {
            return orch.clone();
        }
        let orch = orchestrator_ui::panel(self.orchestrator_options(cx), cx);
        cx.subscribe_in(
            &orch,
            window,
            |this, _, event: &OrchestratorEvent, window, cx| {
                this.on_orchestrator_event(event, window, cx)
            },
        )
        .detach();
        cx.observe(&orch, |_, _, cx| cx.notify()).detach();
        self.orchestrator = Some(orch.clone());
        orch
    }

    fn orchestrator_options(&self, cx: &gpui_kit::App) -> OrchestratorPanelOptions {
        let s = &cx.global::<SettingsStore>().settings;
        if let Some(project) = s
            .active_project
            .and_then(|id| s.projects.iter().find(|p| p.id == id))
        {
            let mut options = OrchestratorPanelOptions::new(
                &project.name,
                project.project_locations.first().cloned(),
            );
            options.saved_domains = bellona_core::settings::load_project_domains(project.id)
                .unwrap_or_else(|err| {
                    tracing::warn!(project_id = %project.id, %err, "Could not load saved domains");
                    Vec::new()
                });
            options.all_projects = s
                .projects
                .iter()
                .filter_map(|p| Some((p.name.clone(), p.project_locations.first()?.clone())))
                .collect();
            options.ssh_hosts = s
                .environments
                .iter()
                .filter_map(|e| match &e.kind {
                    bellona_core::settings::EnvironmentKind::Ssh { host, user, .. } => {
                        let h = host.trim();
                        if h.is_empty() {
                            None
                        } else if user.trim().is_empty() {
                            Some(h.to_string())
                        } else {
                            Some(format!("{}@{h}", user.trim()))
                        }
                    }
                    _ => None,
                })
                .collect();
            return options;
        }
        OrchestratorPanelOptions::default()
    }

    /// The settings changed: when the active project's folder did, the chat starts over
    /// there and the IDE opens there next time it shows; when its agent did, the chat
    /// restarts with it.
    pub(crate) fn sync_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self.active_cwd(cx);
        let moved = self.pane_cwd.as_ref().is_some_and(|c| *c != cwd);
        if moved && let Some(old) = self.pane_cwd.replace(cwd.clone()) {
            self.switch_panes(old, cwd, window, cx);
        }
        if let Some(orch) = &self.orchestrator {
            let options = self.orchestrator_options(cx);
            orch.update(cx, |o, cx| o.set_project_options(options, cx));
        }
        self.sync_chat_agent(moved, window, cx);
        cx.notify();
    }

    /// Parks the IDE and terminal of the project left behind and brings back the new
    /// project's, if it had any. An open terminal stays open, in the new project.
    fn switch_panes(
        &mut self,
        old: PathBuf,
        new: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let leaving = ParkedPanes {
            ide: self.ide.take(),
            terminal: self.terminal_panel.take(),
            log_tab: self.log_tab.take(),
        };
        if leaving.ide.is_some() || leaving.terminal.is_some() {
            self.parked.insert(old, leaving);
        }
        let back = self.parked.remove(&new).unwrap_or_default();
        self.ide = back.ide;
        self.terminal_panel = back.terminal;
        self.log_tab = back.log_tab;
        if self.terminal_open {
            self.ensure_terminal_panel(window, cx);
        }
    }

    fn on_chat_event(&mut self, event: &ChatEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ChatEvent::TitleChanged => cx.notify(),
            ChatEvent::OpenFile { path, line } => self.open_in_ide(path.clone(), *line, window, cx),
            ChatEvent::Command {
                id,
                command,
                output,
                failed,
            } => {
                let header = format!("\x1b[1;36m$\x1b[0m \x1b[1m{command}\x1b[0m\n");
                let text = match output {
                    None => {
                        self.agent_commands.insert(id.clone());
                        header
                    }
                    Some(output) => {
                        // A quick command reports only its end.
                        let mut text = if self.agent_commands.remove(id) {
                            String::new()
                        } else {
                            header
                        };
                        text.push_str(output.trim_end());
                        if !output.trim_end().is_empty() {
                            text.push('\n');
                        }
                        text.push_str(if *failed {
                            "\x1b[31m✗ failed\x1b[0m\n\n"
                        } else {
                            "\x1b[32m✓ done\x1b[0m\n\n"
                        });
                        text
                    }
                };
                self.log_agent_output(&text, window, cx);
            }
            ChatEvent::LocalServer(url) => self.open_in_browser(url, window, cx),
            ChatEvent::ProviderSelected(id_str) => {
                if let Ok(id) = Uuid::parse_str(id_str) {
                    let settings = &cx.global::<SettingsStore>().settings;
                    if let Some(project) = settings.active_project {
                        self.chat_picks.insert(project, id);
                    }
                    self.chat_agent = settings.agents.get(&id).cloned();
                    cx.notify();
                }
            }
        }
    }

    fn on_ide_event(&mut self, event: &IdeEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            IdeEvent::ToggleTerminal => self.toggle_terminal(window, cx),
            IdeEvent::RunCommand { command, recheck } => {
                self.run_ide_command(command.clone(), *recheck, window, cx)
            }
            IdeEvent::ToggleSidebar => {
                self.sidebar_open = !self.sidebar_open;
                cx.notify();
            }
            IdeEvent::ShowSidebar => {
                self.sidebar_open = true;
                cx.notify();
            }
            IdeEvent::ActiveFileChanged(_) | IdeEvent::Saved(_) => cx.notify(),
        }
    }

    fn on_orchestrator_event(
        &mut self,
        event: &OrchestratorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            OrchestratorEvent::OpenDomainChat { .. } => {
                cx.update_global::<Router, _>(|router, _| {
                    router.push(Route::Chats);
                });
                let _ = self.ensure_chat(window, cx);
                cx.notify();
            }
            OrchestratorEvent::OpenIde => {
                cx.update_global::<Router, _>(|router, _| {
                    router.push(Route::Ide);
                });
                let _ = self.ensure_ide(window, cx);
                cx.notify();
            }
            OrchestratorEvent::OpenProjectOnboarding => {
                cx.update_global::<Router, _>(|router, _| {
                    router.push(Route::Settings(SettingRoutes::ProjectOnboarding));
                });
                cx.notify();
            }
            OrchestratorEvent::OpenArtifactInBrowser(path) => {
                let url = format!("file://{}", path.display());
                self.open_in_browser(&url, window, cx);
            }
        }
    }

    /// Shows the IDE with `path` open; `line` is 1-based.
    pub(crate) fn open_in_ide(
        &mut self,
        path: PathBuf,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.update_global::<Router, _>(|router, _| {
            if router.active_route() != Route::Ide {
                router.push(Route::Ide);
            }
        });
        let ide = self.ensure_ide(window, cx);
        ide.update(cx, |ide, cx| match line {
            Some(line) => ide.open_at(path, line.saturating_sub(1), 0, 0, window, cx),
            None => {
                ide.open_file(path, window, cx);
            }
        });
        cx.notify();
    }

    /// Appends to the terminal's read-only "Agent Output" tab without opening the
    /// terminal island (the top bar's terminal button shows it).
    fn log_agent_output(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        // The terminal panel is dropped when its last tab closes, and its tabs with it.
        let log = self
            .log_tab
            .clone()
            .filter(|_| self.terminal_panel.is_some());
        let log = match log {
            Some(log) => log,
            None => {
                let cwd = self.active_cwd(cx);
                let panel = self.ensure_terminal_panel(window, cx);
                let log = panel.update(cx, |p, cx| {
                    p.open_log_tab("Agent Output", Some(cwd), window, cx)
                });
                self.log_tab = Some(log.clone());
                // Opening the tab focuses it; typing stays in the chat.
                if let Some(chat) = self.chat.clone() {
                    chat.update(cx, |chat, cx| chat.focus_composer(window, cx));
                }
                log
            }
        };
        log.update(cx, |v, cx| v.append_log(text, cx));
    }

    /// Opens a local address in the browser island, showing it.
    fn open_in_browser(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let had_panel = self.browser_panel.is_some();
        if !self.browser_open {
            self.toggle_browser(window, cx);
        }
        let panel = self.ensure_browser_panel(window, cx);
        // A new panel starts with an empty tab: use it.
        panel.update(cx, |b, cx| b.open(url, had_panel, window, cx));
        cx.notify();
    }

    /// Runs an IDE command (a language server install) in a new tab of the terminal
    /// island; checks the servers again when it ends, if asked.
    fn run_ide_command(
        &mut self,
        command: String,
        recheck: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = self.pane_cwd.clone().unwrap_or_else(|| self.active_cwd(cx));
        let view = self.open_terminal_task_tab(cwd, window, cx);
        cx.spawn(async move |_, cx| {
            // A new shell takes a moment to show its prompt.
            let mut receiver = None;
            for _ in 0..100 {
                match view.update(cx, |v, cx| v.run(&command, cx)) {
                    Ok(rx) => {
                        receiver = Some(rx);
                        break;
                    }
                    Err(terminal_core::RunError::Exited) => return,
                    Err(_) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await
                    }
                }
            }
            if let Some(rx) = receiver
                && rx.await.is_ok()
                && recheck
            {
                cx.update(ide_ui::recheck_language_servers);
            }
        })
        .detach();
    }

    /// Settings → IDE: "Edit JSON" opens the language server settings file in the IDE;
    /// an install runs in the terminal island, then the servers are checked again.
    pub(crate) fn on_ide_settings_event(
        &mut self,
        event: &ide_ui::SettingsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ide_ui::SettingsEvent::OpenFile(path) => {
                self.open_in_ide(path.clone(), None, window, cx)
            }
            ide_ui::SettingsEvent::RunCommand(command) => {
                self.run_ide_command(command.clone(), true, window, cx)
            }
        }
    }
}

fn configured_chat_environments(
    settings: &bellona_core::settings::BellonaSettings,
) -> Vec<chat_ui::ConfiguredEnvironment> {
    settings
        .environments
        .iter()
        .filter_map(|env| match &env.kind {
            bellona_core::settings::EnvironmentKind::Local => {
                Some(chat_ui::ConfiguredEnvironment {
                    label: env.name.clone(),
                    subtitle: Some("Local machine".into()),
                    environment: Environment::Local,
                })
            }
            bellona_core::settings::EnvironmentKind::Ssh {
                host, user, port, ..
            } => {
                let h = host.trim();
                if h.is_empty() {
                    return None;
                }
                let target = if user.trim().is_empty() {
                    h.to_string()
                } else {
                    format!("{}@{h}", user.trim())
                };
                Some(chat_ui::ConfiguredEnvironment {
                    label: env.name.clone(),
                    subtitle: Some(format!("SSH · {target}:{port}")),
                    environment: Environment::Ssh { host: target },
                })
            }
            bellona_core::settings::EnvironmentKind::Cloud { provider, org, .. } => {
                Some(chat_ui::ConfiguredEnvironment {
                    label: env.name.clone(),
                    subtitle: Some(match org {
                        Some(o) => format!("{} · {o}", provider.label()),
                        None => provider.label().to_string(),
                    }),
                    environment: Environment::Cloud,
                })
            }
        })
        .collect()
}

fn provider_key_for_agent(
    agent: Option<&bellona_core::settings::AgentConnection>,
) -> Option<&'static str> {
    let agent = agent?;
    // A custom name or a parent directory can mention a different provider.
    if agents::local_program(agent).is_some_and(|program| {
        let name = agents::program_name(&program);
        name == "rovo" || name.eq_ignore_ascii_case("acli")
    }) {
        return Some("rovo");
    }
    let name = agent.name.to_lowercase();
    let binary = match &agent.agent_type {
        bellona_core::settings::AgentConnectionType::LocalCli { binary, .. } => {
            binary.to_lowercase()
        }
        _ => String::new(),
    };
    if binary.contains("claude") || name.contains("claude") {
        Some("anthropic")
    } else if binary.contains("codex") || name.contains("codex") {
        Some("openai")
    } else if binary.contains("agy") || name.contains("antigravity") {
        Some("antigravity")
    } else if binary.contains("gemini") || name.contains("gemini") {
        Some("gemini")
    } else if name.contains("rovo") {
        Some("rovo")
    } else {
        None
    }
}

fn resolved_skill_dirs(
    settings: &bellona_core::settings::BellonaSettings,
    agent: Option<&bellona_core::settings::AgentConnection>,
    mut base_dirs: Vec<String>,
) -> Vec<String> {
    let prov_key = provider_key_for_agent(agent);
    if let Some(conn) = agent {
        for dir in &conn.skill_dirs {
            if !base_dirs.contains(dir) {
                base_dirs.push(dir.clone());
            }
        }
    }
    if let Some(pk) = prov_key {
        let dir = bellona_core::skills::provider_skills_dir(pk)
            .to_string_lossy()
            .to_string();
        if !base_dirs.contains(&dir) {
            base_dirs.push(dir);
        }
    }
    for src in &settings.skill_sources {
        if !src.enabled {
            continue;
        }
        let matches = match &src.scope {
            bellona_core::skills::SkillTargetScope::Global => true,
            bellona_core::skills::SkillTargetScope::Project { project_id } => {
                settings.active_project == Some(*project_id)
            }
            bellona_core::skills::SkillTargetScope::Provider { provider } => {
                prov_key.is_some_and(|pk| pk.eq_ignore_ascii_case(provider))
            }
        };
        if matches && !base_dirs.contains(&src.path) {
            base_dirs.push(src.path.clone());
        }
    }
    base_dirs
}

impl App {
    fn configured_chat_providers(&self, cx: &gpui_kit::App) -> Vec<chat_ui::ProviderModels> {
        let settings = &cx.global::<SettingsStore>().settings;
        let cwd = self.active_cwd(cx);
        let mcp_config = self.chat_mcp_config_with_registry(&settings.disabled_mcp_servers);
        agents::project_agents(settings)
            .into_iter()
            .filter_map(|p| {
                let agent = p.chat.ok()?;
                let conn = settings.agents.get(&p.id);
                let mut opts = chat_ui::AgentOptions::new(cwd.clone());
                if matches!(agent.environment, Environment::Ssh { .. }) {
                    opts.cwd = PathBuf::from("~");
                }
                opts.kind = agent.kind;
                opts.name = agent.name;
                opts.program = agent.program;
                opts.env = agent.env;
                opts.extra_args = agent.extra_args;
                opts.commands = agent.commands;
                opts.skill_dirs = resolved_skill_dirs(settings, conn, agent.skill_dirs);
                opts.disabled_skills = settings.disabled_skills.clone();
                opts.remote_program = agent.remote_program;
                opts.environment = agent.environment;
                opts.mcp_config = mcp_config.clone();
                let models = chat_ui::default_models_for(&opts);
                Some(chat_ui::ProviderModels {
                    id: p.id.to_string(),
                    name: p.name,
                    agent: opts,
                    models,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bellona_core::settings::{AgentConnectionType, BellonaSettings, RpcTransport};
    use bellona_core::skills::provider_skills_dir;

    fn local(binary: &str) -> AgentConnection {
        AgentConnection {
            id: Uuid::new_v4(),
            name: "Work assistant".into(),
            agent_type: AgentConnectionType::LocalCli {
                binary: binary.into(),
                args: vec!["acp".into()],
                env: Default::default(),
                command_template: None,
            },
            commands: Vec::new(),
            skill_dirs: Vec::new(),
        }
    }

    #[test]
    fn rovo_skill_folder_follows_the_executable() {
        let settings = BellonaSettings::default();
        let mut stdio = local("rovo");
        stdio.agent_type = AgentConnectionType::Protocol {
            transport: RpcTransport::Stdio,
            endpoint: r#""/opt/my tools/rovo" acp"#.into(),
        };
        stdio.name = "Claude alternative".into();
        for agent in [local("rovo"), local("/opt/codex/rovo"), stdio] {
            assert_eq!(
                resolved_skill_dirs(&settings, Some(&agent), Vec::new()),
                [provider_skills_dir("rovo").to_string_lossy()]
            );
        }
    }

    #[test]
    fn rovo_skill_matching_uses_whole_program_names() {
        let key = |binary| provider_key_for_agent(Some(&local(binary)));
        assert_eq!(key("/opt/tools/acli"), Some("rovo"));
        assert_eq!(key("/opt/ACLI"), Some("rovo"));
        assert_eq!(key("/opt/claude/acli"), Some("rovo"));
        assert_eq!(key("/opt/rovo/codex"), Some("openai"));
        assert_eq!(key("/opt/acli/tools"), None);
        assert_eq!(key("my-acli"), None);
        assert_eq!(key("my-rovo"), None);
        assert_eq!(key("/opt/ROVO"), None);
    }
}
