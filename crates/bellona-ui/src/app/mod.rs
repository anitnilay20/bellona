mod agents;
mod cc_rail;
mod command_center;
pub(crate) use command_center::active_project_slug;
mod mcp;
pub(crate) mod orchestrator;
mod panes;
mod project_picker;
mod settings_sidebar;
mod setup;
mod ui;

use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use browser_ui::{BrowserWindow, PanelOptions as BrowserPanelOptions};
use chat_ui::ChatView;
use gpui_kit::{App as GpuiApp, AppContext, Context, Entity, Global, Task, Window, actions};

actions!(bellona_app, [ToggleSidebar]);
use ide_ui::IdeWorkspace;
use terminal_ui::{PanelOptions as TerminalPanelOptions, TerminalPanel, TerminalView};

use crate::router::Router;
use crate::settings::{Settings, SettingsStore};

pub type TerminalLogCallback = Rc<dyn Fn(Option<String>, &mut GpuiApp)>;
pub type TerminalTaskCallback =
    Rc<dyn Fn(PathBuf, &mut Window, &mut GpuiApp) -> Option<Entity<TerminalView>>>;

/// Global sink allowing any view or background task to open/stream lines into
/// the bottom read-only Agent Output terminal tab.
pub struct TerminalLogSink(pub TerminalLogCallback);

impl Global for TerminalLogSink {}

/// Global sink allowing any view to open a new interactive terminal tab in `cwd`
/// (returning the `Entity<TerminalView>` so the caller can run a task in it).
pub struct TerminalTaskSink(pub TerminalTaskCallback);

impl Global for TerminalTaskSink {}

const PANEL_ANIM_DURATION_MS: f32 = 160.0;
const PANEL_ANIM_FRAME_MS: u64 = 16;

#[derive(Clone, Copy)]
enum PanelKind {
    Browser,
    Terminal,
}

pub struct App {
    pub sidebar_open: bool,
    pub browser_open: bool,
    pub browser_anim: f32,
    browser_anim_task: Option<Task<()>>,
    browser_reset_on_close: bool,
    pub browser_panel: Option<Entity<BrowserWindow>>,
    pub terminal_open: bool,
    pub terminal_anim: f32,
    terminal_anim_task: Option<Task<()>>,
    terminal_reset_on_close: bool,
    pub terminal_panel: Option<Entity<TerminalPanel>>,
    pub log_tab: Option<Entity<TerminalView>>,
    pub settings_view: Entity<Settings>,
    browser_full_width: bool,
    /// Claude Code's chat (the Chats route), created on first use.
    pub chat: Option<Entity<ChatView>>,
    /// The code editor (the IDE route), created on first use.
    pub ide: Option<Entity<IdeWorkspace>>,
    /// The Command Center (the Orchestrator route), created on first use.
    pub command_center: Option<Entity<orchestrator_ui::CommandCenter>>,
    /// Its runtime over `bellona-core`, installed at start (`app/command_center.rs`).
    core_runtime: Option<std::sync::Arc<orchestrator::CoreRuntime>>,
    /// Items waiting on the user, for the sidebar.
    needs_count: usize,
    /// The live logo at the top of the rail.
    logo: Entity<bellona_components::BellonaLogo>,
    /// The first-paint splash (the logo playing Launch), over the window until it fades.
    splash: Option<Entity<bellona_components::splash::Splash>>,
    /// What the logo last saw, to play Launch on a dispatch and All done on a merge.
    logo_seen: Option<orchestrator_ui::LogoSignals>,
    /// Projects folded shut in the Command Center's sidebar.
    cc_folded: std::collections::HashSet<String>,
    /// The full Command Center sidebar on a narrow window, instead of its icons.
    cc_wide: bool,
    /// The project folder the chat, IDE and terminal were opened on.
    pane_cwd: Option<PathBuf>,
    /// Other projects' IDE and terminal, kept while another project is picked so their
    /// open files and shells are still there on the way back.
    parked: std::collections::HashMap<PathBuf, panes::ParkedPanes>,
    /// Claude's shell commands whose start is in the Agent Output tab.
    agent_commands: std::collections::HashSet<String>,
    /// The unified MCP server's socket for the active project (`app/mcp.rs`).
    mcp_socket: Option<bellona_core::McpSocketHandle>,
    mcp_root: Option<PathBuf>,
    /// The agent picked in the Chats sidebar, per project.
    chat_picks: std::collections::HashMap<uuid::Uuid, uuid::Uuid>,
    /// The onboarded agent the chat runs (`None`: stopped).
    chat_agent: Option<bellona_core::settings::AgentConnection>,
    /// The setup flow (the Setup route), created on first use (`app/setup.rs`).
    pub setup: Option<Entity<onboarding_ui::setup::SetupView>>,
    /// The Terminal tab showing setup's scan output, while it follows the scan.
    setup_log: Option<Entity<TerminalView>>,
}

impl App {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Router>(|_, cx| cx.notify()).detach();
        Self::remember_last_route(cx);
        cx.observe_global_in::<SettingsStore>(window, |this, window, cx| {
            // The socket first: the chat restarts with its address.
            this.sync_mcp(cx);
            this.sync_project(window, cx);
            cx.notify();
        })
        .detach();

        // Settings → IDE: "Edit JSON" and install buttons go to the app's IDE.
        let settings_view = cx.new(|cx| Settings::new(window, cx));
        cx.subscribe_in(
            &settings_view,
            window,
            |this, _, event: &ide_ui::SettingsEvent, window, cx| {
                this.on_ide_settings_event(event, window, cx)
            },
        )
        .detach();
        // Settings › Agents and Projects: Add, Edit, Open Terminal…
        cx.subscribe_in(
            &settings_view,
            window,
            |this, _, event: &onboarding_ui::host::SetupEvent, window, cx| {
                this.on_setup_event(event, window, cx)
            },
        )
        .detach();

        let win_handle = window.window_handle();
        let app_entity = cx.entity().clone();
        cx.set_global(TerminalLogSink(Rc::new(move |line, cx| {
            let app_entity = app_entity.clone();
            let _ = win_handle.update(cx, move |_, window, cx| {
                app_entity.update(cx, |this, cx| {
                    this.push_readonly_log(line, window, cx);
                });
            });
        })));

        let app_entity_task = cx.entity().clone();
        cx.set_global(TerminalTaskSink(Rc::new(move |cwd, window, cx| {
            Some(
                app_entity_task.update(cx, |this, cx| this.open_terminal_task_tab(cwd, window, cx)),
            )
        })));

        Self::handle_inbox_globally(window, cx);

        // The socket's listener may not get to clean up before the process ends.
        cx.on_app_quit(|this, _| {
            this.stop_mcp();
            async {}
        })
        .detach();
        let app = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = app.update(cx, |this, cx| {
                this.ensure_core_runtime(cx);
                this.sync_mcp(cx);
            });
        });

        // A page an agent opens shows in this window's browser panel, beside its chat,
        // instead of in a browser window of its own.
        let app = cx.entity().downgrade();
        let handle = window.window_handle();
        browser_ui::set_agent_panel_opener(
            move |url, cx| {
                let Some(app) = app.upgrade() else {
                    return false;
                };
                handle
                    .update(cx, |_, window, cx| {
                        app.update(cx, |this, cx| this.open_in_browser(&url, window, cx))
                    })
                    .is_ok()
            },
            cx,
        );
        // Links clicked anywhere in Bellona open there too. Sign-in pages open in the
        // system's browser instead (`links::in_app`): providers turn embedded browsers away.
        let app = cx.entity().downgrade();
        bellona_components::links::set_opener(
            move |url, cx| {
                let Some(app) = app.upgrade() else {
                    return false;
                };
                handle
                    .update(cx, |_, window, cx| {
                        app.update(cx, |this, cx| this.open_in_browser(&url, window, cx))
                    })
                    .is_ok()
            },
            cx,
        );
        let mut sign_in_pages = orchestrator::signin::pages();
        cx.spawn(async move |_, cx| {
            use futures::StreamExt as _;
            while let Some(url) = sign_in_pages.next().await {
                cx.update(|cx| bellona_components::links::open(&url, cx));
            }
        })
        .detach();

        let logo = cx.new(|cx| {
            bellona_components::BellonaLogo::new(gpui_kit::px(30.0), window, cx)
                .interactive("Bellona")
        });
        let splash = bellona_components::splash::Splash::new(window, cx);
        bellona_components::logo::launch(cx);

        Self {
            logo,
            splash,
            logo_seen: None,
            sidebar_open: true,
            browser_open: false,
            browser_anim: 0.0,
            browser_anim_task: None,
            browser_reset_on_close: false,
            browser_panel: None,
            terminal_open: false,
            terminal_anim: 0.0,
            terminal_anim_task: None,
            terminal_reset_on_close: false,
            terminal_panel: None,
            log_tab: None,
            settings_view,
            browser_full_width: false,
            chat: None,
            ide: None,
            command_center: None,
            core_runtime: None,
            needs_count: 0,
            cc_folded: Default::default(),
            cc_wide: false,
            pane_cwd: None,
            parked: Default::default(),
            agent_commands: Default::default(),
            mcp_socket: None,
            mcp_root: None,
            chat_picks: Default::default(),
            chat_agent: None,
            setup: None,
            setup_log: None,
        }
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    fn active_cwd(&self, cx: &GpuiApp) -> PathBuf {
        let s = &cx.global::<SettingsStore>().settings;
        s.active_project
            .and_then(|id| s.projects.iter().find(|p| p.id == id))
            .and_then(|p| p.project_locations.first().cloned())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }

    fn ensure_browser_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<BrowserWindow> {
        if let Some(panel) = &self.browser_panel {
            return panel.clone();
        }
        let panel = browser_ui::panel(BrowserPanelOptions::default(), window, cx);
        cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &browser_ui::BrowserEvent, window, cx| match event {
                browser_ui::BrowserEvent::LastTabClosed => {
                    this.browser_open = false;
                    this.browser_reset_on_close = true;
                    this.animate_panel(PanelKind::Browser, false, cx);
                    cx.notify();
                }
                // An agent opened a page: shown, if the panel was hidden.
                browser_ui::BrowserEvent::AgentOpened if !this.browser_open => {
                    this.toggle_browser(window, cx);
                }
                _ => {}
            },
        )
        .detach();
        self.browser_panel = Some(panel.clone());
        panel
    }

    fn ensure_terminal_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalPanel> {
        if let Some(panel) = &self.terminal_panel {
            return panel.clone();
        }
        let cwd = self.active_cwd(cx);
        self.pane_cwd.get_or_insert(cwd.clone());
        let panel = terminal_ui::panel(TerminalPanelOptions::new(cwd).worktrees(false), window, cx);
        cx.subscribe(
            &panel,
            |this, _, event: &terminal_ui::TerminalPanelEvent, cx| {
                if matches!(event, terminal_ui::TerminalPanelEvent::LastTabClosed) {
                    this.terminal_open = false;
                    this.terminal_reset_on_close = true;
                    this.animate_panel(PanelKind::Terminal, false, cx);
                    cx.notify();
                }
            },
        )
        .detach();
        self.terminal_panel = Some(panel.clone());
        panel
    }

    fn animate_panel(&mut self, kind: PanelKind, opening: bool, cx: &mut Context<Self>) {
        let start = match kind {
            PanelKind::Browser => self.browser_anim,
            PanelKind::Terminal => self.terminal_anim,
        };
        let target = if opening { 1.0 } else { 0.0 };
        let started_at = Instant::now();

        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(PANEL_ANIM_FRAME_MS))
                    .await;
                let t = (started_at.elapsed().as_secs_f32() * 1000.0 / PANEL_ANIM_DURATION_MS)
                    .clamp(0.0, 1.0);
                // Cubic ease-out for snappy settle.
                let eased = 1.0 - (1.0 - t).powi(3);
                let val = start + (target - start) * eased;
                let done = t >= 1.0;

                let ok = this.update(cx, |app, cx| {
                    match kind {
                        PanelKind::Browser => {
                            app.browser_anim = val;
                            if done && !app.browser_open {
                                if let Some(panel) = &app.browser_panel {
                                    panel.update(cx, |b, cx| b.set_visible(false, cx));
                                }
                                if app.browser_reset_on_close {
                                    app.browser_panel = None;
                                    app.browser_reset_on_close = false;
                                }
                            }
                        }
                        PanelKind::Terminal => {
                            app.terminal_anim = val;
                            if done && !app.terminal_open && app.terminal_reset_on_close {
                                app.terminal_panel = None;
                                app.terminal_reset_on_close = false;
                            }
                        }
                    }
                    cx.notify();
                });

                if done || ok.is_err() {
                    break;
                }
            }
        });

        match kind {
            PanelKind::Browser => self.browser_anim_task = Some(task),
            PanelKind::Terminal => self.terminal_anim_task = Some(task),
        }
    }

    pub fn toggle_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browser_open = !self.browser_open;
        if self.browser_open {
            self.browser_reset_on_close = false;
            let panel = self.ensure_browser_panel(window, cx);
            panel.update(cx, |b, cx| b.set_visible(true, cx));
        }
        self.animate_panel(PanelKind::Browser, self.browser_open, cx);
        cx.notify();
    }

    pub fn toggle_browser_full_width(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.browser_full_width = !self.browser_full_width;
        self.animate_panel(PanelKind::Browser, true, cx);
        cx.notify();
    }

    pub fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal_open = !self.terminal_open;
        if self.terminal_open {
            self.terminal_reset_on_close = false;
            self.ensure_terminal_panel(window, cx);
        }
        self.animate_panel(PanelKind::Terminal, self.terminal_open, cx);
        cx.notify();
    }

    pub fn open_terminal_task_tab(
        &mut self,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        self.terminal_open = true;
        self.terminal_anim = 1.0;
        self.terminal_anim_task = None;
        self.terminal_reset_on_close = false;
        let panel = self.ensure_terminal_panel(window, cx);
        let view = panel.update(cx, |p, cx| p.open_tab(Some(cwd), window, cx));
        cx.notify();
        view
    }

    pub fn push_readonly_log(
        &mut self,
        line: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminal_open = true;
        self.terminal_anim = 1.0;
        self.terminal_anim_task = None;
        let cwd = self.active_cwd(cx);
        let panel = self.ensure_terminal_panel(window, cx);
        let log_view = panel.update(cx, |p, cx| {
            p.open_log_tab("Agent Output", Some(cwd), window, cx)
        });
        if let Some(text) = line {
            log_view.update(cx, |v, cx| v.append_log(&text, cx));
        }
        self.log_tab = Some(log_view);
        cx.notify();
    }
}
