//! The browser: owns the tabs and routes actions and page events. It is either a whole
//! window's root view ([`BrowserMode::Window`]) or a panel inside another view
//! ([`BrowserMode::Panel`]).
//!
//! Rendering of each strip of chrome lives in `ui::chrome`, the settings page in
//! `ui::settings_page` and the passkey prompts in `ui::passkey_prompt`.

use bellona_components::DesignButton as _;
use browser_core::{Session, closed_tabs::ClosedTab, downloads, omnibox, settings::ThemeChoice};
use futures::StreamExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, TitleBar, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, InputState},
    notification::Notification,
    v_flex,
};
use gpui_kit::*;

use super::{
    island::{IslandColors, RADIUS_CONTENT, squircle},
    load_progress::{self, LoadProgress},
    passkey_prompt::PendingPasskey,
    settings_page::SettingsPage,
    tab::{SETTINGS_URL, Tab, TabContent},
    theme,
};
use crate::{
    actions::*,
    blocker::{self, Blocker},
    engine::{self, EventSender, PageEvent, TabId, WebViewConfig, content_blocker},
    state::{AppState, PasskeyMode},
};

/// Longest a new tab waits for the content blocker before loading anyway.
const DEFER_LIMIT: std::time::Duration = std::time::Duration::from_secs(4);

const ZOOM_STEPS: &[f64] = &[
    0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0,
];

/// Where a browser lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserMode {
    /// A window's root view: its tab strip is the title bar, it names the window after
    /// the page, applies the theme setting app-wide, and closing the last tab closes the
    /// window.
    Window,
    /// A panel inside another view: a plain tab strip, the host app's theme and window
    /// title are left alone, and closing the last tab opens the home page (and emits
    /// [`BrowserEvent::LastTabClosed`]).
    Panel,
}

/// Set-up for [`BrowserWindow::panel`].
#[derive(Clone, Debug, Default)]
pub struct PanelOptions {
    /// The tabs to open (the home page when empty).
    pub urls: Vec<String>,
    pub active: usize,
    /// Save this panel's tabs as the session that "continue where you left off" restores.
    pub save_session: bool,
}

impl PanelOptions {
    pub fn url(url: impl Into<String>) -> Self {
        Self {
            urls: vec![url.into()],
            ..Default::default()
        }
    }
}

/// What a browser tells its host (subscribe with `cx.subscribe`).
#[derive(Clone, Debug, PartialEq)]
pub enum BrowserEvent {
    /// The active tab's title changed, or another tab became active.
    TitleChanged(String),
    /// The active tab's address changed.
    UrlChanged(String),
    /// The last tab was closed. A window closes; a panel opens the home page, so the host
    /// may hide it.
    LastTabClosed,
    /// An AI agent opened a page here; the host may show a hidden panel.
    AgentOpened,
}

pub struct BrowserWindow {
    pub(super) focus_handle: FocusHandle,
    mode: BrowserMode,
    save_session: bool,
    /// False while the host hides a panel: its web views stay hidden.
    visible: bool,
    /// For panels: whether pages were last told the host's theme is dark.
    web_dark: Option<bool>,
    pub(super) tabs: Vec<Tab>,
    pub(super) active: usize,
    pub(super) address: Entity<InputState>,
    pub(super) find_input: Entity<InputState>,
    pub(super) find_open: bool,
    pub(super) hovered_link: Option<String>,
    pub(super) events: EventSender,
    pub(super) pending_passkey: Option<PendingPasskey>,
    applied_theme: Option<ThemeChoice>,
    pub(super) omnibox: super::omnibox::OmniboxState,
    /// The content blocker generation attached to this window's tabs.
    blocker_generation: u64,
    /// Reload this tab once new blocker rules are attached (after toggling a site).
    reload_after_blocker: Option<TabId>,
    /// Tabs that stopped waiting for the blocker and loaded unprotected; reloaded once
    /// the rules arrive.
    loaded_unprotected: Vec<TabId>,
    /// Whether the progress-bar ticker is running.
    progress_ticking: bool,
    _subscriptions: Vec<Subscription>,
}

impl BrowserWindow {
    /// Opens a window with `urls` as tabs (the home page when empty).
    /// A browser that is `window`'s root view, with `urls` as tabs (the home page when
    /// empty).
    pub fn new(
        urls: Vec<String>,
        active: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        Self::create(BrowserMode::Window, urls, active, true, window, cx)
    }

    /// A browser to place inside another view. Size it like any element (it fills its
    /// parent); call [`set_visible`](Self::set_visible) when you stop rendering it, since
    /// web pages are native views that otherwise stay on screen.
    pub fn panel(options: PanelOptions, window: &mut Window, cx: &mut App) -> Entity<Self> {
        Self::create(
            BrowserMode::Panel,
            options.urls,
            options.active,
            options.save_session,
            window,
            cx,
        )
    }

    fn create(
        mode: BrowserMode,
        urls: Vec<String>,
        active: usize,
        save_session: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|cx| {
            let focus_handle = cx.focus_handle();
            let address =
                cx.new(|cx| InputState::new(window, cx).placeholder("Search or type a URL"));
            let find_input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in page"));
            let subscriptions = vec![
                cx.subscribe_in(&address, window, Self::on_address_event),
                cx.subscribe_in(&find_input, window, Self::on_find_event),
                cx.observe_global_in::<AppState>(window, |this, window, cx| {
                    this.on_state_changed(window, cx)
                }),
                cx.observe_global_in::<Blocker>(window, |this, _, cx| this.on_blocker_changed(cx)),
                cx.observe_window_activation(window, |_, window, cx| {
                    if window.is_window_active() {
                        crate::agent::window_activated(window.window_handle(), cx);
                    }
                }),
                // With several panels in a window, agents use the one used last.
                cx.on_focus_in(&focus_handle, window, |_, _, cx| {
                    crate::agent::browser_focused(cx.entity_id(), cx);
                }),
                cx.observe_window_appearance(window, |this, window, cx| {
                    if this.mode == BrowserMode::Window
                        && AppState::settings(cx).theme == ThemeChoice::System
                    {
                        this.applied_theme = None;
                        this.on_state_changed(window, cx);
                    }
                }),
            ];

            let (tx, mut rx) = engine::channel();
            cx.spawn_in(window, async move |this, cx| {
                while let Some((tab_id, event)) = rx.next().await {
                    let alive = this
                        .update_in(cx, |this, window, cx| {
                            this.handle_page_event(tab_id, event, window, cx)
                        })
                        .is_ok();
                    if !alive {
                        break;
                    }
                }
            })
            .detach();

            let mut this = Self {
                focus_handle,
                mode,
                save_session,
                visible: true,
                web_dark: None,
                tabs: Vec::new(),
                active: 0,
                address,
                find_input,
                find_open: false,
                hovered_link: None,
                events: tx,
                pending_passkey: None,
                applied_theme: None,
                omnibox: Default::default(),
                blocker_generation: Blocker::get(cx).generation,
                reload_after_blocker: None,
                loaded_unprotected: Vec::new(),
                progress_ticking: false,
                _subscriptions: subscriptions,
            };
            this.on_state_changed(window, cx);
            crate::agent::register_window(window.window_handle(), cx.entity().downgrade(), cx);

            let urls = if urls.is_empty() {
                vec![AppState::settings(cx).homepage_url()]
            } else {
                urls
            };
            let active = active.min(urls.len() - 1);
            for (ix, url) in urls.into_iter().enumerate() {
                this.open_url_in_new_tab(url, ix == active, window, cx);
            }
            this
        })
    }

    // ------------------------------------------------------------------ tabs

    pub(super) fn active_tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub(super) fn tab_ix(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn alloc_id(&mut self) -> TabId {
        engine::next_tab_id()
    }

    fn insert_tab(
        &mut self,
        tab: Tab,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ix = if self.tabs.is_empty() {
            0
        } else {
            self.active + 1
        };
        let webview = tab.webview().cloned();
        self.tabs.insert(ix, tab);
        if (activate || self.tabs.len() == 1) && self.visible {
            self.activate(ix, window, cx);
        } else {
            if activate || self.tabs.len() == 1 {
                self.active = ix;
            } else if ix <= self.active {
                self.active += 1;
            }
            if let Some(w) = webview {
                w.update(cx, |w, _| w.hide());
            }
            self.save_session(cx);
        }
        cx.notify();
    }

    pub(super) fn open_url_in_new_tab(
        &mut self,
        url: String,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if url == SETTINGS_URL {
            self.open_settings(&OpenSettings, window, cx);
            return;
        }
        let id = self.alloc_id();
        // Until the first rules are compiled, hold the load so ads don't slip through.
        let blocker_state = Blocker::get(cx);
        let defer = blocker_state.is_busy()
            && blocker_state.lists.is_empty()
            && blocker::active_for(&url, cx);
        let deferred_url = defer.then(|| url.clone());
        if defer {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(DEFER_LIMIT).await;
                let _ = this.update(cx, |this, cx| {
                    if this.load_deferred(Some(id), cx) {
                        this.loaded_unprotected.push(id);
                    }
                });
            })
            .detach();
        }
        let state = AppState::get(cx);
        let settings = &state.settings;
        let config = WebViewConfig {
            url: if defer { String::new() } else { url.clone() },
            developer_tools: settings.developer_tools,
            swipe_navigation: settings.swipe_navigation,
            builtin_passkeys: matches!(
                state.passkey_mode(),
                PasskeyMode::BuiltIn | PasskeyMode::Hybrid
            ),
            zoom: settings.default_zoom,
            download_dir: state.download_dir.clone(),
        };
        let zoom = settings.default_zoom;
        let web_theme = self.web_theme(cx);
        let webview = engine::create_webview(id, config, &self.events, window, cx);
        let _ = webview.read(cx).set_theme(web_theme);
        if self.mode == BrowserMode::Window {
            engine::round_corners(webview.read(cx).raw(), RADIUS_CONTENT as f64);
        }
        content_blocker::apply(webview.read(cx).raw(), &Blocker::get(cx).lists);
        let tab = Tab {
            id,
            content: TabContent::Web(webview),
            title: String::new(),
            url,
            loading: true,
            progress: (!defer).then(LoadProgress::start),
            zoom,
            deferred_url,
        };
        self.insert_tab(tab, activate, window, cx);
        self.ensure_progress_ticker(cx);
    }

    pub(super) fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        for (i, tab) in self.tabs.iter().enumerate() {
            if let Some(w) = tab.webview()
                && i != ix
            {
                w.update(cx, |w, _| w.hide());
            }
        }
        self.active = ix;
        self.hovered_link = None;
        if let Some(w) = self.tabs[ix].webview().cloned()
            && self.visible
        {
            w.update(cx, |w, _| w.show());
        }
        self.sync_address(window, cx);
        self.update_window_title(window, cx);
        cx.emit(BrowserEvent::UrlChanged(self.tabs[ix].url.clone()));
        self.save_session(cx);
        cx.notify();
    }

    pub(super) fn close_tab_at(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let id = self.tabs[ix].id;
        crate::agent::forget_tab(id, cx);
        self.abandon_passkey_for_tab(id, window, cx);
        let closing = &self.tabs[ix];
        let closed = ClosedTab {
            url: if closing.is_settings() {
                SETTINGS_URL.into()
            } else {
                closing.url.clone()
            },
            title: closing.title.clone(),
            index: ix,
        };
        cx.global_mut::<AppState>().closed_tabs.push(closed);
        if self.tabs.len() == 1 {
            cx.emit(BrowserEvent::LastTabClosed);
            if self.mode == BrowserMode::Window {
                window.remove_window();
                return;
            }
            // A panel keeps a tab: the home page replaces the closed one.
            let home = AppState::settings(cx).homepage_url();
            self.open_url_in_new_tab(home, true, window, cx);
            if self.tabs.len() == 1 {
                return;
            }
        }
        let tab = self.tabs.remove(ix);
        if let Some(w) = tab.webview() {
            w.update(cx, |w, _| w.hide());
        }
        drop(tab);
        let next = if ix < self.active || self.active >= self.tabs.len() {
            self.active.saturating_sub(1)
        } else {
            self.active
        };
        self.activate(next.min(self.tabs.len() - 1), window, cx);
    }

    /// Reopens the most recently closed tab, or entry `which` of the recently closed
    /// list, at its old position.
    pub(super) fn reopen_closed(
        &mut self,
        which: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let closed = &mut cx.global_mut::<AppState>().closed_tabs;
        let Some(tab) = (match which {
            Some(ix) => closed.take(ix),
            None => closed.pop(),
        }) else {
            return;
        };
        let before = self.tabs.len();
        self.open_url_in_new_tab(tab.url, true, window, cx);
        if self.tabs.len() > before {
            // New tabs open next to the active one; move it back where it was.
            let from = self.active;
            let to = tab.index.min(self.tabs.len() - 1);
            let moved = self.tabs.remove(from);
            self.tabs.insert(to, moved);
            self.active = to;
            self.save_session(cx);
        }
        cx.notify();
    }

    fn reopen_closed_tab(
        &mut self,
        _: &ReopenClosedTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reopen_closed(None, window, cx);
    }

    fn update_window_title(&self, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.active_tab().label();
        if self.mode == BrowserMode::Window {
            window.set_window_title(&format!("{label} — GPUI Browser"));
        }
        cx.emit(BrowserEvent::TitleChanged(label.to_string()));
    }

    /// The `prefers-color-scheme` pages get: the theme setting in a window, the host
    /// app's theme in a panel.
    fn web_theme(&self, cx: &App) -> wry::Theme {
        match self.mode {
            BrowserMode::Window => theme::web_theme(AppState::settings(cx).theme),
            BrowserMode::Panel if cx.theme().is_dark() => wry::Theme::Dark,
            BrowserMode::Panel => wry::Theme::Light,
        }
    }

    fn set_web_theme(&self, web_theme: wry::Theme, cx: &App) {
        for tab in &self.tabs {
            if let Some(w) = tab.webview() {
                let _ = w.read(cx).set_theme(web_theme);
            }
        }
    }

    // ------------------------------------------------------------ for hosts

    pub fn mode(&self) -> BrowserMode {
        self.mode
    }

    /// Shows or hides the panel's web pages. Hide it when you stop rendering it (a
    /// collapsed sidebar, another tab of your UI): pages are native views drawn above
    /// GPUI and stay where they were last placed otherwise.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if let Some(w) = self
            .tabs
            .get(self.active)
            .and_then(|t| t.webview())
            .cloned()
        {
            w.update(cx, |w, _| if visible { w.show() } else { w.hide() });
        }
        cx.notify();
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Gives the keyboard back to the app after a click at `position` (window
    /// coordinates) that is not on a page shown in this panel.
    ///
    /// A page takes the keyboard when it is clicked, and GPUI focus usually brings it
    /// back. When it does not (the page was hidden or dropped while it held the keyboard),
    /// every app field shows its caret but typing goes to the page, which beeps.
    pub fn release_keyboard_unless_on_page(&self, position: Point<Pixels>, cx: &App) {
        let pages: Vec<_> = self.tabs.iter().filter_map(|t| t.webview()).collect();
        let on_page = pages.iter().any(|w| {
            let w = w.read(cx);
            w.visible() && w.bounds().contains(&position)
        });
        if !on_page && let Some(page) = pages.first() {
            // Makes the app's own view the first responder; a no-op when it already is.
            let _ = page.read(cx).raw().focus_parent();
        }
    }

    /// Opens an address or search terms, in the active tab or a new one.
    pub fn open(
        &mut self,
        input: &str,
        new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if new_tab {
            if let Some(url) = omnibox::resolve(input, AppState::settings(cx).search_engine) {
                self.open_url_in_new_tab(url, true, window, cx);
            }
        } else {
            self.navigate(input, window, cx);
        }
    }

    /// The active tab's address and title.
    pub fn current_page(&self) -> (String, String) {
        let tab = self.active_tab();
        (tab.url.clone(), tab.label().to_string())
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    fn save_session(&self, cx: &App) {
        if !self.save_session {
            return;
        }
        let urls: Vec<String> = self
            .tabs
            .iter()
            .filter(|t| !t.url.is_empty())
            .map(|t| {
                if t.is_settings() {
                    SETTINGS_URL.to_string()
                } else {
                    t.url.clone()
                }
            })
            .collect();
        let _ = cx;
        Session {
            urls,
            active: self.active,
        }
        .save();
    }

    // ------------------------------------------------------------ navigation

    pub(super) fn navigate(&mut self, input: &str, window: &mut Window, cx: &mut Context<Self>) {
        let engine = AppState::settings(cx).search_engine;
        let Some(url) = omnibox::resolve(input, engine) else {
            return;
        };
        if url == SETTINGS_URL {
            self.open_settings(&OpenSettings, window, cx);
            return;
        }
        let Some(webview) = self.active_tab().webview().cloned() else {
            // The settings tab can't show web pages: open one next to it.
            self.open_url_in_new_tab(url, true, window, cx);
            return;
        };
        let tab = &mut self.tabs[self.active];
        tab.url = url.clone();
        tab.loading = true;
        Self::begin_progress(tab);
        webview.update(cx, |w, _| w.load_url(&url));
        self.ensure_progress_ticker(cx);
        webview.read(cx).focus_handle(cx).focus(window, cx);
        let _ = webview.read(cx).focus();
        self.sync_address(window, cx);
        cx.notify();
    }

    /// Loads `url` in the tab at `ix` without moving focus (for agents). Returns false
    /// for the settings tab, which can't show pages.
    pub(super) fn load_in_tab(
        &mut self,
        ix: usize,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(webview) = self.tabs[ix].webview().cloned() else {
            return false;
        };
        let tab = &mut self.tabs[ix];
        tab.url = url.clone();
        tab.loading = true;
        tab.deferred_url = None;
        Self::begin_progress(tab);
        webview.update(cx, |w, _| w.load_url(&url));
        self.ensure_progress_ticker(cx);
        if ix == self.active && !self.address.focus_handle(cx).is_focused(window) {
            self.sync_address(window, cx);
        }
        cx.notify();
        true
    }

    /// Shows the progress bar for a load starting in `tab` (restarting a fading one).
    fn begin_progress(tab: &mut Tab) {
        if tab.is_settings() {
            return;
        }
        let fading = tab
            .progress
            .is_some_and(|p| p.opacity(std::time::Instant::now()) < 1.);
        if tab.progress.is_none() || fading {
            tab.progress = Some(LoadProgress::start());
        }
    }

    /// Runs the progress-bar animation until no tab has a bar showing.
    pub(super) fn ensure_progress_ticker(&mut self, cx: &mut Context<Self>) {
        if self.progress_ticking || self.tabs.iter().all(|t| t.progress.is_none()) {
            return;
        }
        self.progress_ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(load_progress::TICK).await;
                let keep = this
                    .update(cx, |this, cx| this.tick_progress(cx))
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    /// Advances every tab's bar; returns whether any is still showing.
    fn tick_progress(&mut self, cx: &mut Context<Self>) -> bool {
        let now = std::time::Instant::now();
        let mut any = false;
        let mut active_changed = false;
        for (ix, tab) in self.tabs.iter_mut().enumerate() {
            let Some(mut progress) = tab.progress else {
                continue;
            };
            let estimate = tab
                .webview()
                .and_then(|w| engine::load_progress(w.read(cx).raw()));
            let keep = progress.step(tab.loading, estimate, now);
            let next = keep.then_some(progress);
            if next != tab.progress && ix == self.active {
                active_changed = true;
            }
            tab.progress = next;
            any |= keep;
        }
        if active_changed {
            cx.notify();
        }
        if !any {
            self.progress_ticking = false;
        }
        any
    }

    pub(super) fn sync_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            return;
        }
        let url = if self.active_tab().is_settings() {
            SETTINGS_URL.to_string()
        } else {
            self.active_tab().url.clone()
        };
        self.address.update(cx, |input, cx| {
            if input.value().as_ref() != url {
                input.set_value(url, window, cx);
            }
        });
    }

    /// Attaches newly compiled blocker rules to every tab.
    fn on_blocker_changed(&mut self, cx: &mut Context<Self>) {
        let blocker = Blocker::get(cx);
        if blocker.generation != self.blocker_generation {
            self.blocker_generation = blocker.generation;
            let lists = blocker.lists.clone();
            for tab in &self.tabs {
                if let Some(w) = tab.webview() {
                    content_blocker::apply(w.read(cx).raw(), &lists);
                }
            }
            self.load_deferred(None, cx);
            if !lists.is_empty() {
                for id in std::mem::take(&mut self.loaded_unprotected) {
                    if let Some(w) = self
                        .tabs
                        .iter()
                        .find(|t| t.id == id)
                        .and_then(|t| t.webview())
                    {
                        let _ = w.read(cx).raw().reload();
                    }
                }
            }
            if let Some(id) = self.reload_after_blocker.take()
                && let Some(w) = self
                    .tabs
                    .iter()
                    .find(|t| t.id == id)
                    .and_then(|t| t.webview())
            {
                let _ = w.read(cx).raw().reload();
            }
        }
        cx.notify();
    }

    /// Starts loads held back for the content blocker: one tab's, or all of them.
    fn load_deferred(&mut self, only: Option<TabId>, cx: &mut Context<Self>) -> bool {
        let mut loaded = false;
        for tab in &mut self.tabs {
            if only.is_some_and(|id| id != tab.id) {
                continue;
            }
            if let (Some(url), Some(w)) = (tab.deferred_url.take(), tab.webview()) {
                w.update(cx, |w, _| w.load_url(&url));
                loaded = true;
            }
        }
        loaded
    }

    /// Turns ad blocking off or on for the active tab's site, then reloads it once the
    /// rules are rebuilt.
    pub(super) fn toggle_site_blocking(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (id, url) = (self.active_tab().id, self.active_tab().url.clone());
        let Some(allowed) = blocker::toggle_site(&url, cx) else {
            return;
        };
        self.reload_after_blocker = Some(id);
        let site = browser_core::adblock::site_of(&url).unwrap_or_default();
        let message = if allowed {
            format!("Ads and trackers are allowed on {site}. Reloading…")
        } else {
            format!("Blocking ads and trackers on {site} again. Reloading…")
        };
        window.push_notification(Notification::info(message), cx);
    }

    fn on_state_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A panel follows the host app's theme (see render) instead of the setting.
        let choice = AppState::settings(cx).theme;
        if self.mode == BrowserMode::Window && self.applied_theme != Some(choice) {
            self.applied_theme = Some(choice);
            theme::apply(choice, window, cx);
            self.set_web_theme(theme::web_theme(choice), cx);
        }
        cx.notify();
    }

    fn record_visit(&self, ix: usize, cx: &mut App) {
        let (title, url) = (self.tabs[ix].title.clone(), self.tabs[ix].url.clone());
        if AppState::settings(cx).save_history {
            cx.global_mut::<AppState>()
                .library
                .record_visit(&title, &url);
        }
    }

    fn handle_page_event(
        &mut self,
        tab_id: TabId,
        event: PageEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.tab_ix(tab_id) else {
            return;
        };
        let is_active = ix == self.active;
        let address_focused = self.address.focus_handle(cx).is_focused(window);
        let sync = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if is_active && !address_focused {
                this.sync_address(window, cx);
            }
        };

        match event {
            PageEvent::LoadStarted(url) | PageEvent::LoadFinished(url)
                if self.tabs[ix].deferred_url.is_some() && url == "about:blank" => {}
            PageEvent::LoadStarted(url) => {
                // The page that asked for a passkey is going away.
                self.abandon_passkey_for_tab(tab_id, window, cx);
                let tab = &mut self.tabs[ix];
                tab.loading = true;
                tab.url = url;
                Self::begin_progress(tab);
                self.ensure_progress_ticker(cx);
                crate::agent::load_started(tab_id, cx);
                sync(self, window, cx);
            }
            PageEvent::LoadFinished(url) => {
                let tab = &mut self.tabs[ix];
                tab.loading = false;
                tab.url = url;
                self.record_visit(ix, cx);
                self.save_session(cx);
                sync(self, window, cx);
            }
            PageEvent::UrlChanged(url) => {
                if is_active {
                    cx.emit(BrowserEvent::UrlChanged(url.clone()));
                }
                self.tabs[ix].url = url;
                self.record_visit(ix, cx);
                sync(self, window, cx);
            }
            PageEvent::Title(title) => {
                self.tabs[ix].title = title.clone();
                let url = self.tabs[ix].url.clone();
                if AppState::settings(cx).save_history {
                    cx.global_mut::<AppState>()
                        .library
                        .update_title(&url, &title);
                }
                if is_active {
                    self.update_window_title(window, cx);
                }
            }
            PageEvent::Hover(link) => {
                if is_active {
                    self.hovered_link = link;
                }
            }
            PageEvent::Shortcut(code) => {
                if let (true, Some(action)) = (is_active, page_shortcut(&code)) {
                    self.run_action(action.as_ref(), window, cx);
                }
            }
            PageEvent::OpenInNewTab(url) => {
                let background = AppState::settings(cx).open_new_tabs_in_background;
                self.open_url_in_new_tab(url, !background, window, cx);
            }
            PageEvent::DownloadStarted(path) => {
                let name = downloads::file_name(&path);
                window.push_notification(Notification::info(format!("Downloading {name}")), cx);
            }
            PageEvent::DownloadFinished(path, ok) => {
                let name = path
                    .as_deref()
                    .map(downloads::file_name)
                    .unwrap_or_else(|| "file".into());
                let note = if ok {
                    Notification::success(format!("Downloaded {name}"))
                } else {
                    Notification::error(format!("Download of {name} failed"))
                };
                window.push_notification(note, cx);
            }
            PageEvent::Passkey(message) => self.handle_passkey_message(tab_id, message, window, cx),
        }
        cx.notify();
    }

    /// Runs a browser action directly, without going through focus-based dispatch.
    fn run_action(&mut self, action: &dyn Action, window: &mut Window, cx: &mut Context<Self>) {
        macro_rules! route {
            ($($ty:ident => $method:ident),* $(,)?) => {
                $(if let Some(a) = action.as_any().downcast_ref::<$ty>() {
                    return self.$method(a, window, cx);
                })*
            };
        }
        route!(
            NewTab => new_tab, CloseTab => close_tab, ReopenClosedTab => reopen_closed_tab, NextTab => next_tab, PrevTab => prev_tab,
            FocusAddress => focus_address, Reload => reload, GoBack => go_back,
            GoForward => go_forward, GoHome => go_home, ZoomIn => zoom_in, ZoomOut => zoom_out,
            ZoomReset => zoom_reset, Find => find, ToggleDevtools => toggle_devtools,
            ToggleBookmark => toggle_bookmark, ToggleBookmarksBar => toggle_bookmarks_bar,
            OpenSettings => open_settings,
        );
    }

    fn on_address_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => self.update_suggestions(window, cx),
            InputEvent::PressEnter { secondary, .. }
                if self.accept_suggestion(None, *secondary, window, cx) => {}
            InputEvent::PressEnter { secondary, .. } => {
                let text = input.read(cx).value().to_string();
                if *secondary {
                    let engine = AppState::settings(cx).search_engine;
                    if let Some(url) = omnibox::resolve(&text, engine) {
                        self.open_url_in_new_tab(url, true, window, cx);
                    }
                } else {
                    self.navigate(&text, window, cx);
                }
            }
            InputEvent::Focus => input.update(cx, |input, cx| input.select_all(window, cx)),
            InputEvent::Blur => {
                self.sync_address(window, cx);
                self.clear_suggestions_soon(cx);
            }
        }
    }

    fn on_find_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let InputEvent::PressEnter { shift, .. } = event {
            let query = input.read(cx).value().to_string();
            self.find_in_page(&query, *shift, cx);
        }
    }

    pub(super) fn find_in_page(&self, query: &str, backwards: bool, cx: &App) {
        let Some(webview) = self.active_tab().webview() else {
            return;
        };
        if query.is_empty() {
            return;
        }
        let query = serde_json::to_string(query).unwrap_or_default();
        let js = format!("window.find({query}, false, {backwards}, true, false, false, false);");
        let _ = webview.read(cx).evaluate_script(&js);
    }

    fn set_zoom(&mut self, zoom: f64, cx: &mut Context<Self>) {
        let tab = &mut self.tabs[self.active];
        tab.zoom = zoom.clamp(0.25, 5.0);
        let z = tab.zoom;
        if let Some(w) = tab.webview() {
            let _ = w.read(cx).set_zoom(z);
        }
        cx.notify();
    }

    // --------------------------------------------------------------- actions

    pub(super) fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        let home = AppState::settings(cx).homepage_url();
        self.open_url_in_new_tab(home, true, window, cx);
        self.focus_address(&FocusAddress, window, cx);
    }

    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        self.close_tab_at(self.active, window, cx);
    }

    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        let ix = (self.active + 1) % self.tabs.len();
        self.activate(ix, window, cx);
    }

    fn prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        let ix = (self.active + self.tabs.len() - 1) % self.tabs.len();
        self.activate(ix, window, cx);
    }

    fn focus_address(&mut self, _: &FocusAddress, window: &mut Window, cx: &mut Context<Self>) {
        // The page may hold the native keyboard focus without GPUI knowing (an
        // autofocused field, say). Hiding the view gives the keyboard back to GPUI.
        if let Some(w) = self.active_tab().webview() {
            let w = w.read(cx);
            let _ = w.set_visible(false);
            let _ = w.set_visible(true);
        }
        self.address.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    pub(super) fn reload(&mut self, _: &Reload, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(w) = self.active_tab().webview() {
            let _ = w.read(cx).raw().reload();
        }
    }

    pub(super) fn stop_loading(&mut self, _: &StopLoading, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(w) = self.active_tab().webview() {
            let _ = w.read(cx).evaluate_script("window.stop();");
        }
        self.tabs[self.active].loading = false;
        cx.notify();
    }

    pub(super) fn go_back(&mut self, _: &GoBack, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(w) = self.active_tab().webview().cloned() {
            w.update(cx, |w, _| {
                let _ = w.back();
            });
        }
    }

    pub(super) fn go_forward(&mut self, _: &GoForward, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(w) = self.active_tab().webview().cloned() {
            w.update(cx, |w, _| {
                let _ = w.forward();
            });
        }
    }

    fn go_home(&mut self, _: &GoHome, window: &mut Window, cx: &mut Context<Self>) {
        let home = AppState::settings(cx).homepage_url();
        self.navigate(&home, window, cx);
    }

    fn zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        let z = self.active_tab().zoom;
        let next = ZOOM_STEPS
            .iter()
            .copied()
            .find(|s| *s > z + 0.001)
            .unwrap_or(z);
        self.set_zoom(next, cx);
    }

    fn zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        let z = self.active_tab().zoom;
        let next = ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|s| *s < z - 0.001)
            .unwrap_or(z);
        self.set_zoom(next, cx);
    }

    pub(super) fn zoom_reset(&mut self, _: &ZoomReset, _: &mut Window, cx: &mut Context<Self>) {
        self.set_zoom(1.0, cx);
    }

    fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_tab().is_settings() {
            return;
        }
        self.find_open = true;
        self.find_input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    pub(super) fn close_find(
        &mut self,
        _: &CloseFind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.find_open {
            cx.propagate();
            return;
        }
        self.find_open = false;
        if let Some(w) = self.active_tab().webview() {
            let _ = w
                .read(cx)
                .evaluate_script("window.getSelection && window.getSelection().removeAllRanges();");
            w.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn toggle_devtools(&mut self, _: &ToggleDevtools, window: &mut Window, cx: &mut Context<Self>) {
        if !AppState::settings(cx).developer_tools {
            window.push_notification(
                Notification::info("Developer tools are turned off in Settings."),
                cx,
            );
            return;
        }
        if let Some(w) = self.active_tab().webview() {
            let raw = w.read(cx).handle();
            if raw.raw().is_devtools_open() {
                raw.raw().close_devtools();
            } else {
                raw.raw().open_devtools();
            }
        }
    }

    pub(super) fn toggle_bookmark(
        &mut self,
        _: &ToggleBookmark,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.active_tab();
        if tab.is_settings() || tab.url.is_empty() {
            return;
        }
        let (title, url) = (tab.label().to_string(), tab.url.clone());
        let added = cx
            .global_mut::<AppState>()
            .library
            .toggle_bookmark(&title, &url);
        let msg = if added {
            "Bookmark added"
        } else {
            "Bookmark removed"
        };
        window.push_notification(Notification::info(msg), cx);
        cx.notify();
    }

    fn toggle_bookmarks_bar(
        &mut self,
        _: &ToggleBookmarksBar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        AppState::update_settings(cx, |s| s.show_bookmarks_bar = !s.show_bookmarks_bar);
    }

    pub(super) fn open_settings(
        &mut self,
        _: &OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.tabs.iter().position(Tab::is_settings) {
            self.activate(ix, window, cx);
            return;
        }
        let id = self.alloc_id();
        let page = SettingsPage::new(window, cx);
        let tab = Tab {
            id,
            content: TabContent::Settings(page),
            title: "Settings".into(),
            url: SETTINGS_URL.into(),
            loading: false,
            progress: None,
            zoom: 1.0,
            deferred_url: None,
        };
        self.insert_tab(tab, true, window, cx);
    }
}

impl Focusable for BrowserWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<BrowserEvent> for BrowserWindow {}

impl Render for BrowserWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        if self.mode == BrowserMode::Panel && self.web_dark != Some(theme.is_dark()) {
            self.web_dark = Some(theme.is_dark());
            self.set_web_theme(self.web_theme(cx), cx);
        }
        let settings = AppState::settings(cx).clone();
        let colors = IslandColors::get(cx);
        let (page, page_fill) = match &self.active_tab().content {
            // White under the page while it loads, like an empty document.
            TabContent::Web(w) => (w.clone().into_any_element(), gpui_kit::white()),
            TabContent::Settings(page) => (page.clone().into_any_element(), theme.background),
        };
        // The page is the main island: squircle corners (the native web view gets the
        // same continuous curve), a hairline and a soft shadow. Floating panels (find,
        // link preview) are deferred so they draw above the native web view.
        // While an agent drives this tab, the page island glows in the accent color.
        let agent_active = crate::agent::recently_active(self.active_tab().id, cx);
        let accent = hsla(211. / 360., 1., 0.55, 1.);
        let mut shadow = colors.shadow(1.);
        if agent_active {
            shadow.push(BoxShadow {
                color: accent.opacity(0.9),
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(2.),
                inset: false,
            });
            shadow.push(BoxShadow {
                color: accent.opacity(0.45),
                offset: point(px(0.), px(0.)),
                blur_radius: px(14.),
                spread_radius: px(1.),
                inset: false,
            });
        }
        let inner = div()
            .relative()
            .size_full()
            .when(self.mode == BrowserMode::Window, |d| {
                d.rounded(px(RADIUS_CONTENT)).shadow(shadow).child(squircle(
                    RADIUS_CONTENT,
                    page_fill,
                    None,
                ))
            })
            .when(self.mode == BrowserMode::Panel, |d| d.bg(page_fill))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .p(px(if self.active_tab().is_settings() {
                        4.
                    } else {
                        0.
                    }))
                    .child(page),
            )
            .children(
                self.render_find_bar(cx)
                    .map(|el| deferred(el).with_priority(1)),
            )
            .children(
                self.render_link_preview(cx)
                    .map(|el| deferred(el).with_priority(1)),
            )
            .children(
                self.render_progress_bar(cx)
                    .map(|el| deferred(el).with_priority(1)),
            );

        let content = match self.mode {
            BrowserMode::Window => div().flex_1().min_h_0().px_2().pb_2().child(inner),
            BrowserMode::Panel => div().flex_1().min_h_0().child(inner),
        };

        v_flex()
            .id("browser")
            .key_context(BROWSER_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::reopen_closed_tab))
            .on_action(cx.listener(Self::suggestion_down))
            .on_action(cx.listener(Self::suggestion_up))
            .on_action(cx.listener(Self::dismiss_suggestions))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::prev_tab))
            .on_action(cx.listener(Self::focus_address))
            .on_action(cx.listener(Self::reload))
            .on_action(cx.listener(Self::stop_loading))
            .on_action(cx.listener(Self::go_back))
            .on_action(cx.listener(Self::go_forward))
            .on_action(cx.listener(Self::go_home))
            .on_action(cx.listener(Self::zoom_in))
            .on_action(cx.listener(Self::zoom_out))
            .on_action(cx.listener(Self::zoom_reset))
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(Self::close_find))
            .on_action(cx.listener(Self::toggle_devtools))
            .on_action(cx.listener(Self::toggle_bookmark))
            .on_action(cx.listener(Self::toggle_bookmarks_bar))
            .on_action(cx.listener(Self::open_settings))
            .size_full()
            .bg(colors.window)
            .text_color(theme.foreground)
            .map(|el| match self.mode {
                BrowserMode::Window => el.child(
                    TitleBar::new()
                        .bg(colors.window)
                        .border_b_0()
                        .h(px(44.))
                        .child(self.render_tab_strip(cx)),
                ),
                BrowserMode::Panel => el.child(
                    h_flex()
                        .flex_shrink_0()
                        .h(px(40.))
                        .px_2()
                        .pt_1()
                        .child(self.render_tab_strip(cx)),
                ),
            })
            .child(self.render_toolbar(window, cx))
            .when(settings.show_bookmarks_bar, |el| {
                el.children(self.render_bookmarks_bar(cx))
            })
            .children(self.render_agent_bar(cx))
            .child(content)
    }
}

impl BrowserWindow {
    /// Over a page an AI agent is using: who it is and why it's here, until closed.
    fn render_agent_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let tab = self.active_tab().id;
        let used = crate::agent::banner(tab, cx)?;
        let theme = cx.theme();
        let accent = crate::agent::AGENT_ACCENT;
        let acting = crate::agent::recently_active(tab, cx);
        Some(
            h_flex()
                .id("agent-bar")
                .flex_shrink_0()
                .mx_2()
                .mb_1()
                .px_2()
                .py_1()
                .gap_2()
                .items_center()
                .rounded(px(6.))
                .bg(accent.opacity(if acting { 0.16 } else { 0.08 }))
                .text_xs()
                .text_color(theme.foreground)
                .child(Icon::new(IconName::Bot).xsmall().text_color(accent))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_weight(FontWeight::MEDIUM)
                                .child(used.who().to_string()),
                        )
                        .child(div().min_w_0().truncate().child(match &used.why {
                            Some(why) => format!("is using this tab: {why}"),
                            None => "is using this tab".to_string(),
                        })),
                )
                .child(
                    Button::new("agent-bar-hide")
                        .icon_sm()
                        .dim()
                        .ghost()
                        .icon(IconName::Close)
                        .tooltip("Hide (the tab keeps its badge)")
                        .cursor_pointer()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            crate::agent::hide_banner(tab, cx);
                            cx.notify();
                        })),
                ),
        )
    }
}

use gpui_kit::prelude::FluentBuilder as _;
