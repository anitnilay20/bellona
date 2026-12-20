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
//! - [`OrchestratorView`]: the older isometric command map over `bellona-core`, kept
//!   until the Command Center replaces it in Bellona.

pub mod actions;
pub mod agent;
mod artifacts;
pub mod backend;
pub mod command_center;
pub mod components;
pub mod diff_drawer;
#[cfg(feature = "fixtures")]
pub mod gallery;
pub mod rules;
pub mod settings;
pub mod settings_page;
pub mod sound;
mod state;
pub mod store;
mod ui;
pub mod worker_header;

use std::path::PathBuf;
use std::time::Duration;

use bellona_core::DiscoveredDomain;
use gpui_kit::component::TitleBar;
use gpui_kit::*;
use orchestrator_core::{ArtifactItem, discover_project_artifacts};

pub use command_center::{ChatFactory, CommandCenter, CommandCenterEvent, Screen};
pub use rules::{RULE_SECTIONS, RulesView};
pub use settings::{OrchestratorSettings, update_settings};
pub use settings_page::{SETTINGS_PAGES, SettingsPage};
pub use store::{Clock, Store};

use crate::backend::ProjectSnapshot;

pub use diff_drawer::DiffReviewState;
pub use orchestrator_core;
pub use state::{
    CameraAnim, CoordinatorCluster, DragMode, HoveredUnit, IsoGridCanvas, OrchestratorState,
    PlateSprites, UnitAvatar, render_iso_plate, render_minimap,
};

pub enum OrchestratorEvent {
    OpenDomainChat { domain_name: String },
    OpenIde,
    OpenProjectOnboarding,
    OpenArtifactInBrowser(PathBuf),
}

#[derive(Clone, Debug, Default)]
pub struct PanelOptions {
    pub project_name: String,
    pub project_cwd: Option<PathBuf>,
    pub saved_domains: Vec<DiscoveredDomain>,
    pub all_projects: Vec<(String, PathBuf)>,
    pub ssh_hosts: Vec<String>,
}

impl PanelOptions {
    pub fn new(project_name: impl Into<String>, project_cwd: Option<PathBuf>) -> Self {
        Self {
            project_name: project_name.into(),
            project_cwd,
            saved_domains: Vec::new(),
            all_projects: Vec::new(),
            ssh_hosts: Vec::new(),
        }
    }

    fn snapshot(&self) -> ProjectSnapshot {
        ProjectSnapshot::load_with_domains(
            &self.project_name,
            self.project_cwd.as_deref(),
            &self.saved_domains,
        )
    }
}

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

/// The isometric command map (the older view, over `bellona-core`), for a host pane.
pub fn panel(
    options: PanelOptions,
    _window: &mut Window,
    cx: &mut App,
) -> Entity<OrchestratorView> {
    cx.new(|cx| OrchestratorView::new(options, cx))
}

/// Interactive 2.5D Orchestrator Command Map backed by the active project's real domains.
pub struct OrchestratorView {
    pub orch: OrchestratorState,
    pub(crate) options: PanelOptions,
    pub snapshot: ProjectSnapshot,
    pub artifacts: Vec<ArtifactItem>,
    pub show_artifacts: bool,
    pub selected_artifact: usize,
    pub show_inactive: bool,
    pub status_banner: Option<(bool, String)>,
    pub diff_review: Option<DiffReviewState>,
}

impl EventEmitter<OrchestratorEvent> for OrchestratorView {}

impl OrchestratorView {
    pub fn new(options: PanelOptions, cx: &mut Context<Self>) -> Self {
        let snapshot = options.snapshot();

        cx.spawn(async move |this, cx| {
            loop {
                let is_fast = this
                    .read_with(cx, |view, _| view.orch.is_transitioning())
                    .unwrap_or(false);
                cx.background_executor()
                    .timer(Duration::from_millis(if is_fast { 8 } else { 33 }))
                    .await;
                let alive = this
                    .update(cx, |view, cx| {
                        view.orch.tick_ambient();
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();

        let artifacts = snapshot
            .project_cwd
            .as_deref()
            .map(discover_project_artifacts)
            .unwrap_or_default();

        Self {
            options,
            orch: OrchestratorState::from_snapshot(&snapshot),
            snapshot,
            artifacts,
            show_artifacts: false,
            selected_artifact: 0,
            show_inactive: false,
            status_banner: None,
            diff_review: None,
        }
    }

    pub fn is_cluster_active(&self, c_idx: usize) -> bool {
        let Some(c) = self.orch.clusters.get(c_idx) else {
            return false;
        };
        let name = c.name.as_ref();
        let safe_dom: String = name
            .to_ascii_lowercase()
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
            .collect();
        self.snapshot.worktrees.iter().any(|w| {
            w.domain.eq_ignore_ascii_case(&safe_dom) || w.domain.eq_ignore_ascii_case(name)
        }) || self
            .snapshot
            .active_domains
            .iter()
            .any(|d| d.eq_ignore_ascii_case(name) || d.eq_ignore_ascii_case(&safe_dom))
            || self.snapshot.decision_gates.iter().any(|g| {
                g.domain.eq_ignore_ascii_case(name) || g.domain.eq_ignore_ascii_case(&safe_dom)
            })
            || self.snapshot.tool_approvals.iter().any(|a| {
                a.domain.eq_ignore_ascii_case(name) || a.domain.eq_ignore_ascii_case(&safe_dom)
            })
            || self.snapshot.contracts.iter().any(|ct| {
                matches!(ct.status.as_str(), "pending" | "proposed")
                    && (ct.source_coordinator.eq_ignore_ascii_case(name)
                        || ct.target_coordinator.eq_ignore_ascii_case(name))
            })
    }

    pub fn refresh_snapshot(&mut self, cx: &mut Context<Self>) {
        let prev_multi = self.snapshot.multi_project_enabled;
        let prev_count = self.snapshot.coordinators.len();
        self.snapshot = self.options.snapshot();
        if self.snapshot.multi_project_enabled != prev_multi
            || self.snapshot.coordinators.len() != prev_count
        {
            self.orch = OrchestratorState::from_snapshot(&self.snapshot);
        }
        cx.notify();
    }

    pub fn refresh_artifacts(&mut self, cx: &mut Context<Self>) {
        self.artifacts = self
            .snapshot
            .project_cwd
            .as_deref()
            .map(discover_project_artifacts)
            .unwrap_or_default();
        if self.selected_artifact >= self.artifacts.len() {
            self.selected_artifact = 0;
        }
        cx.notify();
    }

    pub fn set_project(
        &mut self,
        project_name: impl Into<String>,
        project_cwd: Option<&std::path::Path>,
        cx: &mut Context<Self>,
    ) {
        self.set_project_options(
            PanelOptions::new(project_name, project_cwd.map(PathBuf::from)),
            cx,
        );
    }

    pub fn set_project_options(&mut self, options: PanelOptions, cx: &mut Context<Self>) {
        self.options = options;
        self.snapshot = self.options.snapshot();
        self.orch = OrchestratorState::from_snapshot(&self.snapshot);
        self.refresh_artifacts(cx);
    }

    pub fn focus_cluster(&mut self, idx: usize, cx: &mut Context<Self>) {
        let anim_id = self.orch.semantic_zoom_to(idx);
        self.run_camera_anim(anim_id, cx);
        cx.notify();
    }

    pub fn run_camera_anim(&self, anim_id: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(8))
                    .await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        if view.orch.anim_gen != anim_id {
                            return false;
                        }
                        let more = view.orch.tick_anim();
                        cx.notify();
                        more
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }
}
