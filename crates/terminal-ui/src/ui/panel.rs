//! Terminal tabs grouped by worktree: a whole window, or a panel inside a host's view.
//!
//! Each worktree of the repository (see [`worktree::discover`]) has its own tabs, which
//! start in that worktree's folder. A sidebar lists the worktrees when there is more
//! than one; the tab strip shows the active worktree's tabs.

use bellona_components::DesignButton as _;
use bellona_components::Pressable;
use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, IconName, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex,
    popover::Popover,
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{
    island::{IslandColors, RADIUS_CONTENT, RADIUS_SMALL, squircle},
    theme,
    view::{TerminalEvent, TerminalView},
};
use crate::{
    actions::*,
    terminal_core::{SessionOptions, Worktree, worktree},
};

/// Whether the terminal is a whole window or a panel inside a host's view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalMode {
    /// Owns its window: draws the title bar and closes the window with its last tab.
    Window,
    /// A part of a host's view: no title bar; closing the last tab opens a new one.
    Panel,
}

/// What a [`TerminalPanel`] tells its host.
#[derive(Clone, Debug, PartialEq)]
pub enum TerminalPanelEvent {
    /// The active tab's title changed (or another tab became active).
    TitleChanged(String),
    /// The last tab closed (a panel opens a fresh one right after).
    LastTabClosed,
}

/// Set-up for [`TerminalPanel::panel`].
#[derive(Clone, Debug)]
pub struct PanelOptions {
    /// A folder in the repository; its worktrees become groups of tabs, and the first
    /// tab opens here.
    pub path: PathBuf,
    /// Group tabs by git worktree. Off: one group, `path`.
    pub worktrees: bool,
}

impl PanelOptions {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            worktrees: true,
        }
    }

    pub fn worktrees(mut self, on: bool) -> Self {
        self.worktrees = on;
        self
    }
}

struct Tab {
    id: usize,
    view: Entity<TerminalView>,
    /// Rang while in the background.
    bell: bool,
    _subscription: Subscription,
}

struct Group {
    worktree: Worktree,
    tabs: Vec<Tab>,
    active: usize,
}

pub struct TerminalPanel {
    focus_handle: FocusHandle,
    mode: TerminalMode,
    root_path: PathBuf,
    groups: Vec<Group>,
    active_group: usize,
    next_tab_id: usize,
    worktree_menu_open: bool,
    worktree_menu_items: Vec<Worktree>,
    /// The window title last set, and a pending update (Window mode). Shells retitle on
    /// every prompt and command; setting the native title that often stalls drawing, so
    /// updates are coalesced.
    window_title: String,
    title_update: Option<Task<()>>,
}

impl EventEmitter<TerminalPanelEvent> for TerminalPanel {}

impl TerminalPanel {
    /// A terminal that fills a window (see [`crate::open_window`]).
    pub fn new(path: PathBuf, window: &mut Window, cx: &mut App) -> Entity<Self> {
        Self::create(TerminalMode::Window, PanelOptions::new(path), window, cx)
    }

    /// A terminal to place inside one of your views.
    pub fn panel(options: PanelOptions, window: &mut Window, cx: &mut App) -> Entity<Self> {
        Self::create(TerminalMode::Panel, options, window, cx)
    }

    fn create(
        mode: TerminalMode,
        options: PanelOptions,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let path = std::fs::canonicalize(&options.path).unwrap_or(options.path);
        let worktrees = if options.worktrees {
            worktree::discover(&path)
        } else {
            vec![Worktree::new(&path)]
        };
        // Start in the worktree `path` is in (the deepest one, for nested worktrees).
        let active_group = worktrees
            .iter()
            .enumerate()
            .filter(|(_, w)| path.starts_with(&w.path))
            .max_by_key(|(_, w)| w.path.components().count())
            .map(|(ix, _)| ix)
            .unwrap_or(0);
        let panel = cx.new(|cx| {
            // Agents act on the panel the user used last.
            cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active() {
                    crate::agent::panel_used(cx.entity_id(), cx);
                }
            })
            .detach();
            let focus_handle = cx.focus_handle();
            cx.on_focus_in(&focus_handle, window, |_, _, cx| {
                crate::agent::panel_used(cx.entity_id(), cx)
            })
            .detach();
            let mut this = Self {
                focus_handle,
                mode,
                root_path: path.clone(),
                groups: worktrees
                    .into_iter()
                    .map(|worktree| Group {
                        worktree,
                        tabs: Vec::new(),
                        active: 0,
                    })
                    .collect(),
                active_group,
                next_tab_id: 0,
                worktree_menu_open: false,
                worktree_menu_items: Vec::new(),
                window_title: String::new(),
                title_update: None,
            };
            this.open_tab(Some(path), window, cx);
            this
        });
        crate::agent::register_panel(window.window_handle(), panel.downgrade(), cx);
        panel
    }

    pub fn mode(&self) -> TerminalMode {
        self.mode
    }

    /// The worktrees tabs are grouped by.
    pub fn worktrees(&self) -> Vec<Worktree> {
        self.groups.iter().map(|g| g.worktree.clone()).collect()
    }

    pub fn active_worktree(&self) -> &Worktree {
        &self.groups[self.active_group].worktree
    }

    /// The terminal in front.
    pub fn active_terminal(&self) -> Option<Entity<TerminalView>> {
        let group = &self.groups[self.active_group];
        group.tabs.get(group.active).map(|t| t.view.clone())
    }

    /// Opens a tab and shows it: in `cwd`, in the worktree group holding it, or in the
    /// active worktree's folder.
    pub fn new_terminal(
        &mut self,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        if let Some(cwd) = &cwd
            && let Some(g) = self
                .groups
                .iter()
                .enumerate()
                .filter(|(_, g)| cwd.starts_with(&g.worktree.path))
                .max_by_key(|(_, g)| g.worktree.path.components().count())
                .map(|(g, _)| g)
        {
            self.active_group = g;
        }
        self.open_tab(cwd, window, cx)
    }

    /// Every terminal, worktree by worktree.
    pub fn terminals(&self) -> Vec<Entity<TerminalView>> {
        self.groups
            .iter()
            .flat_map(|g| g.tabs.iter().map(|t| t.view.clone()))
            .collect()
    }

    /// Every terminal with the worktree it belongs to.
    pub fn terminals_by_worktree(&self) -> Vec<(Worktree, Entity<TerminalView>)> {
        self.groups
            .iter()
            .flat_map(|g| g.tabs.iter().map(|t| (g.worktree.clone(), t.view.clone())))
            .collect()
    }

    /// Closes the terminal with this [`TerminalView::id`].
    pub fn close_terminal(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.groups.iter().enumerate().find_map(|(g, group)| {
            group
                .tabs
                .iter()
                .position(|t| t.view.read(cx).id() == id)
                .map(|i| (g, i))
        });
        if let Some((g, i)) = found {
            self.close_tab_at(g, i, window, cx);
        }
    }

    /// Shows the worktree at `ix`, opening a tab there if it has none.
    pub fn activate_worktree(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.groups.len() {
            return;
        }
        self.active_group = ix;
        if self.groups[ix].tabs.is_empty() {
            self.open_tab(None, window, cx);
        } else {
            self.focus_active(window, cx);
            self.title_changed(window, cx);
        }
        cx.notify();
    }

    /// The active tab's title.
    pub fn title(&self, cx: &App) -> String {
        self.active_terminal()
            .map(|t| t.read(cx).title())
            .unwrap_or_default()
    }

    pub fn tab_count(&self) -> usize {
        self.groups.iter().map(|g| g.tabs.len()).sum()
    }

    pub fn open_tab(
        &mut self,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        let group = &self.groups[self.active_group];
        let cwd = cwd.unwrap_or_else(|| group.worktree.path.clone());
        let view = TerminalView::new(SessionOptions::new(cwd), window, cx);
        view.update(cx, |view, _| view.framed = true);
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let subscription = cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
            this.on_terminal_event(id, event, window, cx)
        });
        let group = &mut self.groups[self.active_group];
        group.tabs.push(Tab {
            id,
            view: view.clone(),
            bell: false,
            _subscription: subscription,
        });
        group.active = group.tabs.len() - 1;
        self.focus_active(window, cx);
        self.title_changed(window, cx);
        cx.notify();
        view
    }

    /// Opens or focuses a read-only log-streaming tab (no PTY shell, keyboard input disabled).
    pub fn open_log_tab(
        &mut self,
        title: impl Into<String>,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        let title = title.into();
        let group = &mut self.groups[self.active_group];
        if let Some((ix, view)) = group.tabs.iter().enumerate().find_map(|(i, t)| {
            let v = t.view.read(cx);
            (v.is_read_only() && v.title() == title).then(|| (i, t.view.clone()))
        }) {
            group.active = ix;
            self.focus_active(window, cx);
            self.title_changed(window, cx);
            cx.notify();
            return view;
        }
        let cwd = cwd.unwrap_or_else(|| group.worktree.path.clone());
        let view = TerminalView::new_read_only(title, cwd, window, cx);
        view.update(cx, |view, _| view.framed = true);
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let subscription = cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
            this.on_terminal_event(id, event, window, cx)
        });
        let group = &mut self.groups[self.active_group];
        group.tabs.push(Tab {
            id,
            view: view.clone(),
            bell: false,
            _subscription: subscription,
        });
        group.active = group.tabs.len() - 1;
        self.focus_active(window, cx);
        self.title_changed(window, cx);
        cx.notify();
        view
    }

    fn on_terminal_event(
        &mut self,
        id: usize,
        event: &TerminalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TerminalEvent::TitleChanged => {
                if self.active_terminal().is_some_and(|t| {
                    self.find(id)
                        .is_some_and(|(g, i)| self.groups[g].tabs[i].view == t)
                }) {
                    self.title_changed(window, cx);
                }
            }
            TerminalEvent::Bell => {
                if let Some((g, i)) = self.find(id)
                    && (g != self.active_group || i != self.groups[g].active)
                {
                    self.groups[g].tabs[i].bell = true;
                }
            }
            TerminalEvent::CommandStarted | TerminalEvent::CommandFinished(_) => return,
            // Redraw the tab strip and sidebar, which mark terminals waiting for the user.
            TerminalEvent::ApprovalChanged => {}
            // The shell is gone: close its tab, like other terminals do.
            TerminalEvent::Exited => {
                if let Some((g, i)) = self.find(id) {
                    self.close_tab_at(g, i, window, cx);
                }
            }
        }
        cx.notify();
    }

    fn find(&self, id: usize) -> Option<(usize, usize)> {
        self.groups
            .iter()
            .enumerate()
            .find_map(|(g, group)| group.tabs.iter().position(|t| t.id == id).map(|i| (g, i)))
    }

    fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.active_terminal() {
            window.focus(&view.focus_handle(cx), cx);
        }
    }

    fn title_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.title(cx);
        if self.mode == TerminalMode::Window
            && self.title_update.is_none()
            && self.window_title(cx) != self.window_title
        {
            self.title_update = Some(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.title_update = None;
                    let title = this.window_title(cx);
                    if title != this.window_title {
                        window.set_window_title(&title);
                        this.window_title = title;
                    }
                });
            }));
        }
        cx.emit(TerminalPanelEvent::TitleChanged(title));
    }

    /// "{tab title} — {worktree}", for the window's title.
    fn window_title(&self, cx: &App) -> String {
        let worktree = self.active_worktree().name();
        match self.title(cx) {
            title if title.is_empty() => worktree,
            title => format!("{title} — {worktree}"),
        }
    }

    fn activate_tab(&mut self, g: usize, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active_group = g;
        self.groups[g].active = i;
        self.groups[g].tabs[i].bell = false;
        self.focus_active(window, cx);
        self.title_changed(window, cx);
        cx.notify();
    }

    fn close_tab_at(&mut self, g: usize, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let group = &mut self.groups[g];
        group.tabs.remove(i);
        if group.active >= group.tabs.len() {
            group.active = group.tabs.len().saturating_sub(1);
        } else if group.active > i {
            group.active -= 1;
        }
        if self.tab_count() == 0 {
            cx.emit(TerminalPanelEvent::LastTabClosed);
            match self.mode {
                TerminalMode::Window => return window.remove_window(),
                TerminalMode::Panel => {
                    self.open_tab(None, window, cx);
                    return;
                }
            }
        }
        // An emptied worktree hands focus to the nearest one with tabs.
        if g == self.active_group && self.groups[g].tabs.is_empty() {
            let next = (0..self.groups.len())
                .filter(|&ix| !self.groups[ix].tabs.is_empty())
                .min_by_key(|&ix| ix.abs_diff(g));
            if let Some(next) = next {
                self.active_group = next;
            }
        }
        self.focus_active(window, cx);
        self.title_changed(window, cx);
        cx.notify();
    }

    fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        self.open_tab(None, window, cx);
    }

    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        let g = self.active_group;
        if !self.groups[g].tabs.is_empty() {
            self.close_tab_at(g, self.groups[g].active, window, cx);
        }
    }

    fn cycle_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let g = self.active_group;
        let len = self.groups[g].tabs.len() as isize;
        if len > 1 {
            let i = (self.groups[g].active as isize + step).rem_euclid(len) as usize;
            self.activate_tab(g, i, window, cx);
        }
    }

    fn cycle_worktree(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.groups.len() as isize;
        if len > 1 {
            let g = (self.active_group as isize + step).rem_euclid(len) as usize;
            self.activate_worktree(g, window, cx);
        }
    }

    fn render_tab_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, fg, accent, agent_color) = (
            theme.muted_foreground,
            theme.foreground,
            theme.yellow,
            theme.blue,
        );
        let colors = IslandColors::get(cx);
        let g = self.active_group;
        let group = &self.groups[g];
        h_flex()
            .id("terminal-tab-strip")
            .flex_1()
            .min_w_0()
            .h_full()
            .gap_1()
            .items_center()
            .overflow_x_scroll()
            .children(group.tabs.iter().enumerate().map(|(i, tab)| {
                let active = i == group.active;
                let view = tab.view.read(cx);
                let busy = view.is_busy();
                let agent =
                    view.has_pending_approval() || crate::agent::recently_active(view.id(), cx);
                let label = view.title();
                let id = tab.id;
                h_flex()
                    .id(("terminal-tab", id))
                    .relative()
                    .flex_shrink_0()
                    .w(px(180.))
                    .h(px(30.))
                    .px_2()
                    .gap_2()
                    .items_center()
                    .rounded(px(RADIUS_SMALL))
                    .text_sm()
                    .text_color(if active { fg } else { muted })
                    .when(active, |el| {
                        el.shadow(colors.shadow(0.5)).child(squircle(
                            RADIUS_SMALL,
                            colors.surface,
                            Some(colors.border),
                        ))
                    })
                    .when(!active, |el| el.hover(|s| s.bg(colors.hover)))
                    .child(div().flex_shrink_0().size_4().map(|el| {
                        if agent {
                            el.text_color(agent_color)
                                .child(gpui_kit::assets::IconName::Bot)
                        } else if busy {
                            el.child(IconName::Loader)
                        } else {
                            el.child(IconName::SquareTerminal)
                        }
                    }))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .when(tab.bell, |el| {
                        el.child(div().flex_shrink_0().size(px(6.)).rounded_full().bg(accent))
                    })
                    .child(
                        Button::new(("close-terminal-tab", id))
                            .icon_sm()
                            .dim()
                            .ghost()
                            .icon(IconName::Close)
                            .tooltip("Close tab")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if let Some((g, i)) = this.find(id) {
                                    this.close_tab_at(g, i, window, cx);
                                }
                            })),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            if let Some((g, i)) = this.find(id) {
                                this.close_tab_at(g, i, window, cx);
                            }
                        }),
                    )
                    .press()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some((g, i)) = this.find(id) {
                            this.activate_tab(g, i, window, cx);
                        }
                    }))
            }))
            .child({
                let panel_entity = cx.entity().clone();
                let items = self.worktree_menu_items.clone();
                Popover::new("terminal-worktree-popover")
                    .p(px(6.0))
                    .mouse_button(MouseButton::Right)
                    .anchor(Anchor::TopLeft)
                    .open(self.worktree_menu_open)
                    .on_open_change(cx.listener(|this, open, _, cx| {
                        this.worktree_menu_open = *open;
                        if *open {
                            this.worktree_menu_items = worktree::discover(&this.root_path);
                        }
                        cx.notify();
                    }))
                    .trigger(
                        bellona_components::IconButton::new(
                            "new-terminal-tab",
                            IconName::Plus,
                            "New tab (Right-click for worktrees)",
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.worktree_menu_open = false;
                            this.new_tab(&NewTab, window, cx);
                        })),
                    )
                    .content(bellona_components::motion::menu_content(
                        "terminal-worktree-popover-in",
                        false,
                        move |_, _window, cx| {
                            let t = cx.theme();
                            let state_entity = cx.entity().clone();
                            v_flex()
                                .w(px(300.0))
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(4.0))
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.muted_foreground)
                                        .child("Open in Worktree"),
                                )
                                .child(
                                    v_flex()
                                        .w_full()
                                        .max_h(px(280.0))
                                        .pr(px(10.0))
                                        .overflow_y_scrollbar()
                                        .gap(px(2.0))
                                        .children(items.clone().into_iter().enumerate().map(
                                            |(ix, wt)| {
                                                let label = wt.name().to_string();
                                                let path = wt.path.clone();
                                                let panel = panel_entity.clone();
                                                let pop_state = state_entity.clone();
                                                h_flex()
                                                    .id(("wt-menu-item", ix))
                                                    .w_full()
                                                    .min_w_0()
                                                    .justify_between()
                                                    .items_center()
                                                    .gap(px(12.0))
                                                    .px(px(8.0))
                                                    .py(px(6.0))
                                                    .rounded(bellona_components::radius::PILL)
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(t.accent))
                                                    .press()
                                                    .on_click(move |_, window, cx| {
                                                        pop_state.update(cx, |s, cx| {
                                                            s.dismiss(window, cx)
                                                        });
                                                        panel.update(cx, |this, cx| {
                                                            this.worktree_menu_open = false;
                                                            this.open_tab(
                                                                Some(path.clone()),
                                                                window,
                                                                cx,
                                                            );
                                                        });
                                                    })
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .text_xs()
                                                            .text_color(t.foreground)
                                                            .child(label),
                                                    )
                                                    .when_some(wt.branch.clone(), |row, branch| {
                                                        row.child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .text_right()
                                                                .text_xs()
                                                                .text_color(t.muted_foreground)
                                                                .truncate()
                                                                .child(branch),
                                                        )
                                                    })
                                            },
                                        )),
                                )
                                .into_any_element()
                        },
                    ))
            })
            .child(div().flex_1())
            .children(self.render_waiting_notice(cx))
            .children(self.render_agent_chip(cx))
    }

    /// A terminal out of sight is waiting for the user to allow an agent's command: say
    /// where, and go there on click.
    fn render_waiting_notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let front = self.active_terminal();
        let (g, i, label) = self.groups.iter().enumerate().find_map(|(g, group)| {
            group.tabs.iter().enumerate().find_map(|(i, tab)| {
                let view = tab.view.read(cx);
                (view.has_pending_approval() && front.as_ref() != Some(&tab.view)).then(|| {
                    (
                        g,
                        i,
                        format!(
                            "Agent waiting: {} › {}",
                            group.worktree.name(),
                            view.title()
                        ),
                    )
                })
            })
        })?;
        Some(
            div().flex_shrink_1().min_w_0().max_w(px(320.)).child(
                Button::new("agent-waiting")
                    .sm()
                    .icon(gpui_kit::assets::IconName::Bot)
                    .label(label)
                    .tooltip("An agent asked to run something in another tab. Click to see it.")
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if g < this.groups.len() && i < this.groups[g].tabs.len() {
                            this.activate_tab(g, i, window, cx);
                        }
                    })),
            ),
        )
    }

    /// While the agent server runs: what agents may do, and a click to change it.
    fn render_agent_chip(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        use crate::agent::{AgentStatus, Permission};
        let permission = crate::TerminalSettings::get(cx).agent.permission;
        let (label, tooltip): (SharedString, SharedString) = match crate::agent::status(cx) {
            AgentStatus::Off => return None,
            AgentStatus::Running { port } => (
                format!("Agents: {}", permission.label().to_lowercase()).into(),
                format!("MCP server on 127.0.0.1:{port}. Click to change what agents may do.")
                    .into(),
            ),
            AgentStatus::Failed(err) => (
                "Agents: off".into(),
                format!("The MCP server didn't start: {err}").into(),
            ),
        };
        Some(
            div().flex_shrink_0().child(
                Button::new("agent-access")
                    .sm()
                    .quiet()
                    .ghost()
                    .icon(gpui_kit::assets::IconName::Bot)
                    .label(label)
                    .tooltip(tooltip)
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let next = match permission {
                            Permission::ReadOnly => Permission::Ask,
                            Permission::Ask => Permission::Full,
                            Permission::Full => Permission::ReadOnly,
                        };
                        crate::agent::set_permission(next, cx);
                    })),
            ),
        )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.groups.len() < 2 {
            return None;
        }
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let colors = IslandColors::get(cx);
        Some(
            v_flex()
                .id("worktrees")
                .flex_shrink_0()
                .w(px(200.))
                .h_full()
                .pl_2()
                .pb_2()
                .gap_0p5()
                .overflow_y_scroll()
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(muted)
                        .child("Worktrees"),
                )
                .children(self.groups.iter().enumerate().map(|(g, group)| {
                    let active = g == self.active_group;
                    let path = group.worktree.path.display().to_string();
                    let bell = group.tabs.iter().any(|t| t.bell);
                    let waiting = group
                        .tabs
                        .iter()
                        .any(|t| t.view.read(cx).has_pending_approval());
                    v_flex()
                        .id(("worktree", g))
                        .relative()
                        .px_2()
                        .py_1p5()
                        .rounded(px(RADIUS_SMALL))
                        .text_color(if active { fg } else { muted })
                        .when(active, |el| {
                            el.shadow(colors.shadow(0.5)).child(squircle(
                                RADIUS_SMALL,
                                colors.surface,
                                Some(colors.border),
                            ))
                        })
                        .when(!active, |el| el.hover(|s| s.bg(colors.hover)))
                        .tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx))
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .text_sm()
                                .child(div().flex_shrink_0().size_4().child(IconName::FolderOpen))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(group.worktree.name()),
                                )
                                .when(waiting, |el| {
                                    el.child(
                                        div()
                                            .size_4()
                                            .text_color(theme.blue)
                                            .child(gpui_kit::assets::IconName::Bot),
                                    )
                                })
                                .when(bell, |el| {
                                    el.child(div().size(px(6.)).rounded_full().bg(theme.yellow))
                                })
                                .when(!group.tabs.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(group.tabs.len().to_string()),
                                    )
                                }),
                        )
                        .children(group.worktree.branch.clone().map(|branch| {
                            div()
                                .pl_6()
                                .text_xs()
                                .text_color(muted)
                                .truncate()
                                .child(branch)
                        }))
                        .press()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.activate_worktree(g, window, cx)
                        }))
                })),
        )
    }
}

use gpui_kit::component::tooltip::Tooltip;

impl Focusable for TerminalPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.active_terminal()
            .map(|t| t.focus_handle(cx))
            .unwrap_or_else(|| self.focus_handle.clone())
    }
}

impl Render for TerminalPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = IslandColors::get(cx);
        let fg = cx.theme().foreground;
        let fill = theme::hsla(theme::palette(cx).background);
        let terminal = self.active_terminal();
        // While an agent uses the terminal in front, its island glows.
        let mut shadow = colors.shadow(1.);
        if terminal
            .as_ref()
            .is_some_and(|t| crate::agent::recently_active(t.read(cx).id(), cx))
        {
            let accent = cx.theme().blue;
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
        let content = div().flex_1().min_w_0().min_h_0().px_2().pb_2().child(
            div()
                .relative()
                .size_full()
                .rounded(px(RADIUS_CONTENT))
                .shadow(shadow)
                .child(squircle(RADIUS_CONTENT, fill, None))
                .children(terminal.map(|t| div().absolute().top_0().left_0().size_full().child(t))),
        );
        v_flex()
            .id("terminal-panel")
            .key_context(PANEL_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(|this, _: &NextTab, w, cx| this.cycle_tab(1, w, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, w, cx| this.cycle_tab(-1, w, cx)))
            .on_action(cx.listener(|this, _: &NextWorktree, w, cx| this.cycle_worktree(1, w, cx)))
            .on_action(cx.listener(|this, _: &PrevWorktree, w, cx| this.cycle_worktree(-1, w, cx)))
            .size_full()
            .bg(colors.window)
            .text_color(fg)
            .map(|el| match self.mode {
                TerminalMode::Window => el.child(
                    TitleBar::new()
                        .bg(colors.window)
                        .border_b_0()
                        .h(px(44.))
                        .child(self.render_tab_strip(cx)),
                ),
                TerminalMode::Panel => el.child(
                    h_flex()
                        .flex_shrink_0()
                        .h(px(40.))
                        .px_2()
                        .pt_1()
                        .child(self.render_tab_strip(cx)),
                ),
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .children(self.render_sidebar(cx))
                    .child(content),
            )
    }
}
