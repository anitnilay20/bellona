//! A lightweight IDE for GPUI Kit apps: a file tree, code editor tabs (GPUI Kit's
//! editor: tree-sitter highlighting, search, undo), language servers for completion,
//! hover, go to definition and diagnostics, quick open (⌘P), project search (⌘⇧F), a
//! terminal (⌘J, the host's) and a settings tab for language servers.
//!
//! # Use it in your app
//!
//! ```ignore
//! gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(|cx| {
//!     gpui_kit::init(cx);
//!     ide_ui::init(ide_ui::Options::new("My IDE"), cx);
//!     ide_ui::open_window(std::env::current_dir().unwrap(), cx);
//! });
//! ```
//!
//! An IDE is either a whole window ([`open_window`]) or a panel inside one of your views
//! ([`panel`]): both are an [`IdeWorkspace`] that emits [`IdeEvent`]s.
//!
//! # Language servers
//!
//! Servers aren't bundled: the IDE uses the ones installed on the computer, found on the
//! login shell's `PATH` (so nvm's node, `~/.cargo/bin` and Homebrew work even when the
//! app starts from the Dock). The settings tab shows what's installed, offers install
//! commands for what's missing (run in the host's terminal), and keeps per-server
//! settings in a JSON file. One server runs per project root, started when a file needs
//! it. See [`ide_core::language`] for the built-in table.
//!
//! # AI agents
//!
//! [`agent`] is an MCP server (off by default; Settings turns it on) through which
//! agents like Claude Code read the project, search it, ask the language servers, and
//! edit files. Under the default permission each edit shows its diff in the IDE and waits
//! for the user to allow it.
//!
//! # Layout
//!
//! - [`ide_core`]: languages and servers, the LSP client, settings, finding programs,
//!   project files and search. No GPUI.
//! - [`ui`]: the workspace, documents (editor + LSP bridge), file tree, quick open,
//!   search, settings, and the language server store.
//! - [`agent`]: the MCP server for AI agents.
//! - [`actions`](mod@actions): actions, key bindings and menus.

pub mod actions;
pub mod agent;
pub use ide_core;
pub mod ui;

use std::path::PathBuf;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

pub use ui::{
    Document, DocumentEvent, IdeEvent, IdeMode, IdeWorkspace, LspStore, PanelOptions,
    SettingsEvent, SettingsSection, SettingsView,
};

/// IDE settings (a GPUI global).
#[derive(Clone, Debug)]
pub struct IdeSettings {
    /// Where the settings file (`settings.json`) and the agent server's token live.
    pub data_dir: PathBuf,
}

impl Default for IdeSettings {
    fn default() -> Self {
        Self {
            data_dir: ide_core::config::default_data_dir(),
        }
    }
}

impl Global for IdeSettings {}

/// The agent settings the menu bar was last drawn with.
struct MenuAgent(ide_core::AgentConfig);

impl Global for MenuAgent {}

/// Set-up for [`init`].
#[derive(Clone, Debug)]
pub struct Options {
    /// Shown in the app menu ("Quit My IDE").
    pub app_name: SharedString,
    pub settings: IdeSettings,
    /// Bind the IDE's shortcuts (⌘P, ⌘S, ⌘W, ⌘J, …), in the IDE's key context.
    pub key_bindings: bool,
    /// Replace the app's menu bar with the IDE's. Off: merge [`actions::menus`] into your
    /// own.
    pub menus: bool,
}

impl Options {
    pub fn new(app_name: impl Into<SharedString>) -> Self {
        Self {
            app_name: app_name.into(),
            settings: IdeSettings::default(),
            key_bindings: true,
            menus: true,
        }
    }

    pub fn settings(mut self, settings: IdeSettings) -> Self {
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
        Self::new("GPUI IDE")
    }
}

/// Sets up the IDE: settings, the language server store, key
/// bindings and (optionally) the menu bar. Call it once, after `gpui_kit::init`.
pub fn init(options: Options, cx: &mut App) {
    ui::lsp_store::init(options.settings.data_dir.clone(), cx);
    agent::init(options.settings.data_dir.clone(), cx);
    cx.set_global(options.settings);
    if options.key_bindings {
        actions::bind_keys(cx);
    }
    if options.menus {
        let app_name = options.app_name.clone();
        let agent = LspStore::global(cx).read(cx).config().agent.clone();
        cx.set_menus(actions::menus_with(&app_name, &agent));
        // Keep the Agent menu's check marks current.
        let store = LspStore::global(cx);
        cx.observe(&store, move |store, cx| {
            let agent = store.read(cx).config().agent.clone();
            if cx.try_global::<MenuAgent>().is_none_or(|m| m.0 != agent) {
                cx.set_global(MenuAgent(agent.clone()));
                cx.set_menus(actions::menus_with(&app_name, &agent));
            }
        })
        .detach();
    }
    if options.key_bindings || options.menus {
        actions::handle_agent_actions(cx);
        cx.on_action(|_: &actions::Quit, cx| cx.quit());
        cx.on_action(|_: &actions::OpenFolder, cx| {
            let paths = cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: None,
            });
            cx.spawn(async move |cx| {
                if let Ok(Ok(Some(paths))) = paths.await
                    && let Some(path) = paths.into_iter().next()
                {
                    let _ = cx.update(|cx| open_window(path, cx));
                }
            })
            .detach();
        });
    }
}

/// Opens an IDE window on a folder.
pub fn open_window(path: impl Into<PathBuf>, cx: &mut App) {
    open_window_with(path, |_, _, _| {}, cx);
}

/// Opens an IDE window on a folder, then lets `f` set it up (open files, the settings
/// tab, …).
pub fn open_window_with(
    path: impl Into<PathBuf>,
    f: impl FnOnce(&mut IdeWorkspace, &mut Window, &mut Context<IdeWorkspace>) + 'static,
    cx: &mut App,
) {
    let path = path.into();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(820.)), cx)),
        window_min_size: Some(size(px(640.), px(400.))),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
        let ide = IdeWorkspace::new(path, window, cx);
        IdeWorkspace::guard_window_close(&ide, window, cx);
        window.focus(&ide.focus_handle(cx), cx);
        ide.update(cx, |ide, cx| f(ide, window, cx));
        ide
    })
    .detach_and_log_err(cx);
}

/// An IDE to place inside one of your views.
///
/// ```ignore
/// let ide = ide_ui::panel(ide_ui::PanelOptions::new(repo_path), window, cx);
/// // in render: div().flex_1().child(ide.clone())
/// ```
pub fn panel(options: PanelOptions, window: &mut Window, cx: &mut App) -> Entity<IdeWorkspace> {
    IdeWorkspace::panel(options, window, cx)
}

/// Checks the language servers again (after an install from [`IdeEvent::RunCommand`]
/// with `recheck` ends).
pub fn recheck_language_servers(cx: &mut App) {
    LspStore::global(cx).update(cx, |store, cx| store.recheck(cx));
}
