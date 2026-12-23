//! A complete web browser for GPUI Kit apps, built on gpui-webview and wry.
//!
//! Tabs, an address bar with suggestions and inline completion, bookmarks and history,
//! a settings page, passkeys (a built-in authenticator), ad and tracker blocking,
//! Safari import, a page-load progress bar, and an MCP server AI agents can use to
//! drive it.
//!
//! # Use it in your app
//!
//! ```ignore
//! gpui_kit::application()
//!     // The browser uses icons outside GPUI Kit's default bundle.
//!     .with_assets(gpui_kit::assets::AllAssets)
//!     .run(|cx| {
//!         gpui_kit::init(cx);
//!         gpui_browser::init(gpui_browser::Options::new("My App"), cx);
//!         gpui_browser::open_window(vec!["https://example.com".into()], 0, cx);
//!     });
//! ```
//!
//! A browser is either a whole window ([`open_window`]) or a panel inside one of your
//! views ([`panel`]). Both are a [`BrowserWindow`] entity that emits [`BrowserEvent`]s.
//!
//! # Layout
//!
//! - [`browser_core`]: settings, library, sessions, omnibox, passkeys, ad block lists,
//!   importers and the MCP protocol. No GPUI or wry.
//! - `engine`: wry web views and the page ↔ app message bridge.
//! - `agent`: runs the MCP server and carries out agent commands.
//! - `blocker`: compiles filter lists into WebKit content rules.
//! - `state`: app-wide state shared by browser windows (a GPUI global).
//! - `ui`: the browser window, its chrome, the settings page and passkey prompts.
//! - [`actions`](mod@actions): actions, key bindings and the menu bar.

pub mod actions;
mod agent;
/// The browser's agent tools, for another MCP server to serve (see [`agent::dispatch`]).
pub use agent::dispatch as agent_dispatch;
pub use agent::{AgentUse, set_panel_opener as set_agent_panel_opener};
mod blocker;
pub use browser_core;
mod engine;
mod state;
mod ui;

use std::path::PathBuf;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

use actions::{NewWindow, Quit, ReopenClosedTab};
use browser_core::{Session, omnibox, settings::StartupBehavior};
use state::AppState;

pub use browser_core::Settings;
pub use ui::settings_page::{SETTINGS_PAGES, SettingsPage};
pub use ui::{BrowserEvent, BrowserMode, BrowserWindow, PanelOptions};

/// Set-up for [`init`].
#[derive(Clone, Debug)]
pub struct Options {
    /// Shown in the app menu ("Quit My App").
    pub app_name: SharedString,
    /// Where settings, history, passkeys and the rest are kept. `None` uses
    /// `~/Library/Application Support/gpui-browser` (the XDG data dir on Linux).
    pub data_dir: Option<PathBuf>,
    /// Bind the browser's shortcuts (⌘T, ⌘L, ⌘W, ⌘R, ⌘F, …) app-wide.
    pub key_bindings: bool,
    /// Replace the app's menu bar with the browser's. Off: merge
    /// [`actions::menus`] into your own.
    pub menus: bool,
}

impl Options {
    pub fn new(app_name: impl Into<SharedString>) -> Self {
        Self {
            app_name: app_name.into(),
            data_dir: None,
            key_bindings: true,
            menus: true,
        }
    }

    pub fn data_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.data_dir = Some(dir.into());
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
        Self::new("GPUI Browser")
    }
}

/// Sets up the browser: loads settings and the library, starts the content blocker and
/// (when enabled in settings) the agent server, and registers actions. Call it once,
/// after `gpui_kit::init`, before opening browser windows.
pub fn init(options: Options, cx: &mut App) {
    if let Some(dir) = options.data_dir
        && !browser_core::paths::set_data_dir(dir)
    {
        eprintln!("gpui-browser: data_dir was set after the browser read its files; ignoring it");
    }
    AppState::init(cx);
    blocker::Blocker::init(cx);
    agent::Agent::init(cx);
    if options.key_bindings {
        actions::bind_keys(cx);
    }
    if options.menus {
        cx.set_menus(actions::menus(&options.app_name));
    }
    if options.key_bindings || options.menus {
        // Both bind Quit (⌘Q / the app menu); without either, quitting is the app's call.
        cx.on_action(|_: &Quit, cx| cx.quit());
    }
    cx.on_action(|_: &NewWindow, cx| open_window(Vec::new(), 0, cx));
    // Reached only when no browser window handles it, e.g. after the last one closed.
    cx.on_action(|_: &ReopenClosedTab, cx| {
        if let Some(tab) = cx.global_mut::<AppState>().closed_tabs.pop() {
            open_window(vec![tab.url], 0, cx);
        }
    });
}

/// Opens a browser window with `urls` as tabs (the home page when empty), showing the
/// tab at `active`.
pub fn open_window(urls: Vec<String>, active: usize, cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(840.)), cx)),
        window_min_size: Some(size(px(480.), px(320.))),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
        let browser = BrowserWindow::new(urls, active, window, cx);
        window.focus(&browser.focus_handle(cx), cx);
        browser
    })
    .detach_and_log_err(cx);
}

/// A browser panel to place inside one of your views (see [`BrowserWindow::panel`]).
///
/// ```ignore
/// let browser = gpui_browser::panel(PanelOptions::url("https://example.com"), window, cx);
/// // in render: div().flex_1().child(browser.clone())
/// ```
pub fn panel(options: PanelOptions, window: &mut Window, cx: &mut App) -> Entity<BrowserWindow> {
    BrowserWindow::panel(options, window, cx)
}

/// Opens the first window as the settings ask: the last session's tabs, or the home page.
pub fn open_startup_window(cx: &mut App) {
    let settings = AppState::settings(cx);
    if settings.startup == StartupBehavior::RestoreSession {
        let session = Session::load();
        if !session.urls.is_empty() {
            return open_window(session.urls, session.active, cx);
        }
    }
    open_window(Vec::new(), 0, cx);
}

/// Turns what someone typed (an address, or words to search for with the search engine
/// from settings) into a URL.
pub fn resolve_input(input: &str, cx: &App) -> Option<String> {
    omnibox::resolve(input, AppState::settings(cx).search_engine)
}

/// The current settings.
pub fn settings(cx: &App) -> &Settings {
    AppState::settings(cx)
}

/// Changes settings, saves them, and applies them to open windows.
pub fn update_settings(cx: &mut App, f: impl FnOnce(&mut Settings)) {
    AppState::update_settings(cx, f)
}
