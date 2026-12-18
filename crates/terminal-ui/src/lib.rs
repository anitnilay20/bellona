//! A terminal for GPUI Kit apps: shells in pseudo-terminals (portable-pty), an
//! xterm-compatible screen with scrollback (alacritty_terminal), drawn cell by cell in
//! GPUI with colors from the app's theme.
//!
//! Tabs grouped by git worktree, smooth scrollback, ⌘F search, copy and paste, mouse
//! selection (double-click for words, triple for lines), mouse reporting for programs
//! that want it (vim, htop, tmux), bracketed paste and input methods.
//!
//! # Use it in your app
//!
//! ```ignore
//! // GPUI Kit's icons (tabs and the worktree sidebar use them).
//! gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(|cx| {
//!     gpui_kit::init(cx);
//!     gpui_terminal::init(gpui_terminal::Options::default(), cx);
//!     gpui_terminal::open_window(std::env::current_dir().unwrap(), cx);
//! });
//! ```
//!
//! A terminal is either a whole window ([`open_window`]) or a panel inside one of your
//! views ([`panel`]): both are a [`TerminalPanel`] (tabs and worktrees) that emits
//! [`TerminalPanelEvent`]s. For a single terminal without tabs, use [`TerminalView`].
//!
//! # Layout
//!
//! - [`terminal_core`]: PTY sessions, the screen, key and mouse encoding, colors,
//!   search and worktrees. No GPUI.
//! - `ui`: the cell renderer, the terminal view and the tabbed panel.
//! - [`actions`](mod@actions): actions and key bindings.
//! - [`agent`]: an MCP server so AI agents can run commands in terminals (off by
//!   default; commands wait for the user's approval).

pub mod actions;
pub mod agent;
pub use terminal_core;
mod ui;

use std::path::PathBuf;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

pub use ui::{
    Decision, PanelOptions, TerminalEvent, TerminalMode, TerminalPanel, TerminalPanelEvent,
    TerminalView,
};

/// Terminal settings, shared by every terminal in the app (a GPUI global). Change them
/// with [`update_settings`]; open terminals pick changes up on their next frame.
#[derive(Clone, Debug)]
pub struct TerminalSettings {
    /// A monospace font.
    pub font_family: SharedString,
    pub font_size: f32,
    /// What ⌘0 goes back to.
    pub default_font_size: f32,
    /// Line height as a multiple of the font size.
    pub line_height: f32,
    /// Lines kept above the screen.
    pub scrollback: usize,
    /// Option (Alt) sends ESC-prefixed keys, as shells' word motions expect. Off:
    /// Option types special characters (macOS input).
    pub option_as_meta: bool,
    /// The program to run. `None`: `$SHELL` (or /bin/zsh), as a login shell.
    pub shell: Option<String>,
    /// Mark prompts and commands in zsh, so commands run through the API (and agents)
    /// show as typed and report their exit code. Off: they're wrapped in `printf`s.
    pub shell_integration: bool,
    /// The MCP server for AI agents (off by default).
    pub agent: agent::AgentSettings,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            font_family: if cfg!(target_os = "macos") {
                "Menlo".into()
            } else {
                "DejaVu Sans Mono".into()
            },
            font_size: 13.,
            default_font_size: 13.,
            line_height: 1.3,
            scrollback: 10_000,
            option_as_meta: true,
            shell: None,
            shell_integration: true,
            agent: agent::AgentSettings::default(),
        }
    }
}

impl Global for TerminalSettings {}

impl TerminalSettings {
    /// The current settings (the defaults before [`init`]).
    pub fn get(cx: &App) -> &Self {
        static DEFAULT: std::sync::OnceLock<TerminalSettings> = std::sync::OnceLock::new();
        cx.try_global::<Self>()
            .unwrap_or_else(|| DEFAULT.get_or_init(Self::default))
    }
}

/// Set-up for [`init`].
#[derive(Clone, Debug)]
pub struct Options {
    /// Shown in the app menu ("Quit My App").
    pub app_name: SharedString,
    pub settings: TerminalSettings,
    /// Bind the terminal's shortcuts (⌘T, ⌘W, ⌘F, ⌘C, ⌘V, …). Terminal keys are bound
    /// in the terminal's key context, so they apply only while a terminal has focus.
    pub key_bindings: bool,
    /// Replace the app's menu bar with the terminal's. Off: merge [`actions::menus`]
    /// into your own.
    pub menus: bool,
}

impl Options {
    pub fn new(app_name: impl Into<SharedString>) -> Self {
        Self {
            app_name: app_name.into(),
            settings: TerminalSettings::default(),
            key_bindings: true,
            menus: true,
        }
    }

    pub fn settings(mut self, settings: TerminalSettings) -> Self {
        self.settings = settings;
        self
    }

    pub fn key_bindings(mut self, on: bool) -> Self {
        self.key_bindings = on;
        self
    }

    pub fn menus(mut self, on: bool) -> Self {
        self.menus = on;
        self
    }
}

impl Default for Options {
    fn default() -> Self {
        Self::new("GPUI Terminal")
    }
}

/// Sets up terminals: settings, key bindings and (optionally) the menu bar. Call it
/// once, after `gpui_kit::init`.
pub fn init(options: Options, cx: &mut App) {
    cx.set_global(options.settings);
    agent::init(cx);
    if options.key_bindings {
        actions::bind_keys(cx);
    }
    if options.menus {
        cx.set_global(MenuBar(options.app_name.clone()));
        cx.set_menus(actions::menus_with(
            &options.app_name,
            &TerminalSettings::get(cx).agent,
        ));
    }
    if options.key_bindings || options.menus {
        cx.on_action(|_: &actions::Quit, cx| cx.quit());
        actions::handle_agent_actions(cx);
        // A new window starts in the home folder, like Terminal.app.
        cx.on_action(|_: &actions::NewWindow, cx| {
            open_window(
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| "/".into()),
                cx,
            )
        });
    }
}

/// The app name the terminal's menu bar was installed with (when it was).
#[derive(Clone)]
struct MenuBar(SharedString);

impl Global for MenuBar {}

/// Changes the settings and redraws open terminals.
pub fn update_settings(cx: &mut App, f: impl FnOnce(&mut TerminalSettings)) {
    let mut settings = TerminalSettings::get(cx).clone();
    f(&mut settings);
    cx.set_global(settings);
    agent::sync(cx);
    // Keep the Agent menu's check marks current.
    if let Some(MenuBar(app_name)) = cx.try_global::<MenuBar>().cloned() {
        cx.set_menus(actions::menus_with(
            &app_name,
            &TerminalSettings::get(cx).agent,
        ));
    }
    cx.refresh_windows();
}

/// Opens a terminal window in `path`, with a tab group for each of its repository's
/// worktrees.
pub fn open_window(path: impl Into<PathBuf>, cx: &mut App) {
    let path = path.into();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(960.), px(620.)), cx)),
        window_min_size: Some(size(px(360.), px(220.))),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
        let terminal = TerminalPanel::new(path, window, cx);
        window.focus(&terminal.focus_handle(cx), cx);
        terminal
    })
    .detach_and_log_err(cx);
}

/// A tabbed terminal to place inside one of your views.
///
/// ```ignore
/// let terminal = gpui_terminal::panel(PanelOptions::new(repo_path), window, cx);
/// // in render: div().flex_1().child(terminal.clone())
/// ```
pub fn panel(options: PanelOptions, window: &mut Window, cx: &mut App) -> Entity<TerminalPanel> {
    TerminalPanel::panel(options, window, cx)
}
