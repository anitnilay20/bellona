//! The orchestrator's Command Center for GPUI Kit apps: the health line, the Quest board
//! and the items waiting on you, over `orchestrator_core`'s model.
//!
//! # Use it in your app
//!
//! ```ignore
//! gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(|cx| {
//!     gpui_kit::init(cx);
//!     orchestrator_ui::init(orchestrator_ui::Options::new("My App").data_dir(dir), cx);
//!     // Hand it your runtime and feed its events back with `store::apply`.
//!     orchestrator_ui::store::install(Store::new(snapshot, Clock::System).with_runtime(rt), cx);
//!     orchestrator_ui::open_window(cx);
//! });
//! ```
//!
//! With the `fixtures` feature, [`open_fixtures_window`] shows the design's scenarios
//! with a Simulate button and no real agents.
//!
//! # Layout
//!
//! - [`orchestrator_core`]: the model, derived values, palette, runtime seam, agent
//!   tools. No GPUI.
//! - [`store`]: the shared snapshot, clock and runtime.
//! - [`command_center`]: the view, with the Inbox, Quest detail and the Coordinator view
//!   as [`Screen`]s over it.
//! - [`worker_header`]: what a host places around its worker chat.
//! - [`actions`](mod@actions), [`settings`], [`settings_page`], [`agent`].

pub mod actions;
pub mod agent;
pub mod command_center;
pub mod components;
#[cfg(feature = "fixtures")]
pub mod gallery;
mod iso;
pub mod pieces;
pub mod rules;
pub mod settings;
pub mod settings_page;
pub mod sound;
pub mod store;
pub mod words;
pub mod worker_header;

use std::path::PathBuf;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

pub use command_center::{
    AgentChoice, ChatFactory, CommandCenter, CommandCenterEvent, HomeLink, LogoSignals,
    ModelChoice, Screen, SidebarCoordinator, SidebarSummary, coordinator_mark, set_agent_choices,
};
pub use rules::{RULE_SECTIONS, RulesView};
pub use settings::{OrchestratorSettings, update_settings};
pub use settings_page::{SETTINGS_PAGES, SettingsPage};
pub use store::{Clock, Store};

pub use orchestrator_core;

/// Set-up for [`init`].
#[derive(Clone, Debug)]
pub struct Options {
    /// Shown in the app menu ("Quit My App").
    pub app_name: SharedString,
    /// Where `settings.json` is kept. `None`: settings aren't saved.
    pub data_dir: Option<PathBuf>,
    /// Bind the Command Center's shortcuts. They apply only inside its key contexts,
    /// except ⌘⇧I (Inbox).
    pub key_bindings: bool,
    /// Replace the app's menu bar with the Command Center's. Off: merge
    /// [`actions::menus`] into your own.
    pub menus: bool,
    /// The app's mark (an image asset path), shown for the orchestrator on the maps.
    pub logo: Option<SharedString>,
}

impl Options {
    pub fn new(app_name: impl Into<SharedString>) -> Self {
        Self {
            app_name: app_name.into(),
            data_dir: None,
            key_bindings: true,
            menus: true,
            logo: None,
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

    /// Shows this image (an asset path) for the orchestrator on the maps.
    pub fn logo(mut self, logo: impl Into<SharedString>) -> Self {
        self.logo = Some(logo.into());
        self
    }
}

impl Default for Options {
    fn default() -> Self {
        Self::new("Command Center")
    }
}

/// Sets up the Command Center: settings, an empty [`Store`] (until the host installs
/// its own), key bindings and (optionally) the menu bar. Call it once, after
/// `gpui_kit::init`.
pub fn init(options: Options, cx: &mut App) {
    let settings = options
        .data_dir
        .as_deref()
        .map(OrchestratorSettings::load)
        .unwrap_or_default();
    cx.set_global(settings);
    cx.set_global(Brand(options.logo.clone()));
    cx.set_global(components::ReduceMotion::system());
    if Store::global(cx).is_none() {
        cx.set_global(Store::new(Default::default(), Clock::System));
    }
    if options.key_bindings {
        actions::bind_keys(cx);
    }
    if options.menus {
        cx.set_menus(actions::menus(&options.app_name));
        cx.on_action(|_: &actions::Quit, cx| cx.quit());
        cx.set_global(StandaloneMenus);
    }
}

/// The app's mark, from [`Options::logo`].
struct Brand(Option<SharedString>);

impl Global for Brand {}

/// The app's mark (an image asset path), if the host gave one.
pub(crate) fn logo(cx: &App) -> Option<SharedString> {
    cx.try_global::<Brand>().and_then(|b| b.0.clone())
}

/// Set when [`init`] installed the menu bar: the standalone app opens its own settings
/// window.
struct StandaloneMenus;

impl Global for StandaloneMenus {}

fn window_options(cx: &mut App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(800.)), cx)),
        window_min_size: Some(size(px(720.), px(420.))),
        ..TitleBar::window_options()
    }
}

/// Opens the Command Center in a window of its own, over the installed [`Store`].
pub fn open_window(cx: &mut App) {
    let options = window_options(cx);
    gpui_kit::open_window(options, cx, |window, cx| {
        let view = cx.new(|cx| CommandCenter::new(true, window, cx));
        subscribe_settings(&view, window, cx);
        view
    })
    .detach_and_log_err(cx);
}

/// Opens the Command Center over `scenario`'s fixtures, with the scenario picker and the
/// Simulate button. Replaces the installed [`Store`].
#[cfg(feature = "fixtures")]
pub fn open_fixtures_window(scenario: orchestrator_core::fixtures::Scenario, cx: &mut App) {
    open_fixtures_window_at(scenario, Screen::Home, cx);
}

/// [`open_fixtures_window`], opened on `screen` (Back returns to the Command Center).
#[cfg(feature = "fixtures")]
pub fn open_fixtures_window_at(
    scenario: orchestrator_core::fixtures::Scenario,
    screen: Screen,
    cx: &mut App,
) {
    store::install(Store::fixtures(scenario), cx);
    let options = window_options(cx);
    gpui_kit::open_window(options, cx, move |window, cx| {
        let looked = Store::global(cx).map_or(0, |s| s.read().workspace.last_looked_at);
        let view = cx.new(|cx| {
            let mut view = CommandCenter::new(true, window, cx).with_simulation(scenario);
            view.show_digest(looked, cx);
            if screen != Screen::Home {
                view.navigate(screen, cx);
            }
            view
        });
        subscribe_settings(&view, window, cx);
        view
    })
    .detach_and_log_err(cx);
}

/// In the standalone app, the settings action opens a settings window.
fn subscribe_settings(view: &Entity<CommandCenter>, window: &mut Window, cx: &mut App) {
    if cx.try_global::<StandaloneMenus>().is_none() {
        return;
    }
    window
        .subscribe(view, cx, |_, event, _, cx| match event {
            CommandCenterEvent::OpenSettings => open_settings_window(cx),
            CommandCenterEvent::OpenRules => open_rules_window(cx),
            // The standalone window shows its own worker preview and has no dock badge.
            // There's no onboarding, linking or system notification outside a host.
            CommandCenterEvent::OpenWorkerChat { .. }
            | CommandCenterEvent::Navigated(_)
            | CommandCenterEvent::NeedsCountChanged(_)
            | CommandCenterEvent::OpenProjectOnboarding
            | CommandCenterEvent::LinkOrchestrator
            | CommandCenterEvent::RequestLink { .. }
            | CommandCenterEvent::SplitCoordinator { .. }
            | CommandCenterEvent::ScanProject { .. }
            | CommandCenterEvent::Notify { .. } => {}
        })
        .detach();
}

/// Opens [`SettingsPage`] in a window of its own.
pub fn open_settings_window(cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(760.), px(560.)), cx)),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, SettingsPage::new).detach_and_log_err(cx);
}

/// Opens [`RulesView`] in a window of its own.
pub fn open_rules_window(cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(900.), px(640.)), cx)),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        let view = cx.new(|cx| RulesView::new(window, cx));
        cx.new(|_| RulesWindow { view })
    })
    .detach_and_log_err(cx);
}

/// [`RulesView`] under a title bar.
struct RulesWindow {
    view: Entity<RulesView>,
}

impl Render for RulesWindow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui_kit::component::v_flex()
            .size_full()
            .child(TitleBar::new().child("Project rules"))
            .child(div().flex_1().min_h_0().child(self.view.clone()))
    }
}

/// The Command Center as a panel inside one of your views. Settings requests arrive as
/// [`CommandCenterEvent::OpenSettings`].
pub fn command_center(window: &mut Window, cx: &mut App) -> Entity<CommandCenter> {
    cx.new(|cx| CommandCenter::new(false, window, cx))
}
