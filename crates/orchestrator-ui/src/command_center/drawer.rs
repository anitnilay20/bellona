//! The side drawer (Talking on the map, §5): one drawer for the Captain, a Mate or a
//! Bot, docked right of the map. The map shrinks beside it and stays live. Three tabs:
//! Overview, Quests (Task for a Bot) and Chat. Opening another one swaps the content in
//! place; the drawer remembers each one's last tab for the session.

mod chat;
mod overview;
mod quests;

use bellona_components::DesignButton as _;
use bellona_components::motion;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Theme,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Token},
    model::{Snapshot, UnixSecs, WorkerStatus},
};

use super::{CommandCenter, Screen};
use crate::components::{Gates, agent_color, identity, status_chip_with, tip};

/// Who a drawer, a bubble or a spotlight is about.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Who {
    Captain,
    Mate(String),
    Bot { mate: String, bot: String },
}

impl Who {
    /// The map's key for its piece: `orchestrator`, the Mate's id, or
    /// `worker:<mate>:<bot>`.
    pub fn key(&self) -> String {
        match self {
            Self::Captain => "orchestrator".into(),
            Self::Mate(id) => id.clone(),
            Self::Bot { mate, bot } => format!("worker:{mate}:{bot}"),
        }
    }

    /// The Mate it belongs to (a Mate's own id).
    pub fn mate(&self) -> Option<&str> {
        match self {
            Self::Captain => None,
            Self::Mate(id) | Self::Bot { mate: id, .. } => Some(id),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum DrawerTab {
    Overview,
    Quests,
    Chat,
}

impl DrawerTab {
    const ALL: [Self; 3] = [Self::Overview, Self::Quests, Self::Chat];

    fn label(self, who: &Who) -> &'static str {
        match (self, who) {
            (Self::Overview, _) => "Overview",
            (Self::Quests, Who::Bot { .. }) => "Task",
            (Self::Quests, _) => "Quests",
            (Self::Chat, _) => "Chat",
        }
    }

    /// The tab it opens on the first time: the Captain's chat, the others' overview.
    fn first(who: &Who) -> Self {
        match who {
            Who::Captain => Self::Chat,
            _ => Self::Overview,
        }
    }
}

/// The drawer's width, and the margin around it.
pub(super) const WIDTH: f32 = 480.0;
const MARGIN: f32 = 8.0;
/// Opening slides it 28 px in from the right over 300 ms; closing takes 200 ms.
const SLIDE: f32 = 28.0;
const OPEN: std::time::Duration = std::time::Duration::from_millis(300);
const CLOSE: std::time::Duration = std::time::Duration::from_millis(200);

/// An open drawer.
pub(super) struct Drawer {
    pub who: Who,
    pub tab: DrawerTab,
    /// When it opened ([`motion::clock`]), for the slide.
    opened: f32,
    /// Bumped by each swap and tab change, for the cross-fade and the rows rising in.
    swaps: u64,
    tab_changes: u64,
    /// Messages after this arrive with their rise; the ones there already don't.
    pub since: UnixSecs,
    /// Where focus goes back on close.
    opener: Option<FocusHandle>,
    /// The chat turn whose spotlight or plan "Show on the map" put back.
    pub shown_turn: Option<String>,
}

impl CommandCenter {
    /// Opens `who`'s drawer, or closes it when it's the one open (a second click on the
    /// same piece or row).
    pub(super) fn toggle_drawer(&mut self, who: Who, window: &mut Window, cx: &mut Context<Self>) {
        if self.drawer.as_ref().is_some_and(|d| d.who == who) {
            self.close_drawer(window, cx);
        } else {
            self.show_drawer(who, None, window, cx);
        }
    }

    /// Opens `who`'s drawer on `tab` (else its last tab, else its first). With a drawer
    /// open, the content swaps in place.
    pub(super) fn show_drawer(
        &mut self,
        who: Who,
        tab: Option<DrawerTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = Self::store(cx).map_or(0, |s| s.now());
        let tab = tab
            .or_else(|| self.drawer_tabs.get(&who).copied())
            .unwrap_or_else(|| DrawerTab::first(&who));
        if let Some(d) = self.drawer.as_mut() {
            self.drawer_tabs.insert(d.who.clone(), d.tab);
            if d.who != who {
                d.swaps += 1;
                d.since = now;
                d.shown_turn = None;
            } else if d.tab != tab {
                d.tab_changes += 1;
            }
            d.who = who.clone();
            d.tab = tab;
        } else {
            self.drawer_closing = None;
            self.drawer = Some(Drawer {
                who: who.clone(),
                tab,
                opened: motion::clock(),
                swaps: 0,
                tab_changes: 0,
                since: now,
                opener: window.focused(cx),
                shown_turn: None,
            });
            // Focus moves into the drawer, on its tabs.
            window.focus(&self.drawer_focus, cx);
        }
        self.map.selected = None;
        self.drawer_scroll.scroll_to_bottom();
        if let Who::Bot { mate, bot } = &who {
            self.follow_drawer_worker(mate.clone(), bot.clone(), cx);
        }
        self.set_drawer_placeholder(window, cx);
        cx.notify();
    }

    /// Closes the drawer; focus goes back to what opened it.
    pub(super) fn close_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.drawer.take() else {
            return;
        };
        self.drawer_tabs.insert(d.who.clone(), d.tab);
        match &d.opener {
            Some(f) => window.focus(f, cx),
            None => window.focus(&self.needs_focus, cx),
        }
        self.drawer_closing = Some((d, motion::clock()));
        cx.notify();
    }

    fn set_drawer_tab(&mut self, tab: DrawerTab, cx: &mut Context<Self>) {
        if let Some(d) = self.drawer.as_mut()
            && d.tab != tab
        {
            d.tab = tab;
            d.tab_changes += 1;
            self.drawer_scroll.scroll_to_bottom();
            cx.notify();
        }
    }

    /// A drawer is open beside the map (for the host: under 1280 px its sidebar folds to
    /// icons while it is).
    pub fn drawer_open(&self, cx: &App) -> bool {
        self.drawer.is_some()
            && self.screen() == Screen::Home
            && self.shown(cx) == super::Shown::Map
    }

    /// The drawer's Chat tab is showing: the dock steps aside, its input is in the drawer.
    pub(super) fn drawer_on_chat(&self, cx: &App) -> bool {
        self.drawer_open(cx)
            && self
                .drawer
                .as_ref()
                .is_some_and(|d| d.tab == DrawerTab::Chat)
    }

    /// Keeps a Bot's latest steps current while its drawer shows (every second).
    fn follow_drawer_worker(&mut self, mate: String, bot: String, cx: &mut Context<Self>) {
        self.worker_chat = None;
        cx.emit(super::CommandCenterEvent::OpenWorkerChat {
            coordinator: mate.clone(),
            worker: bot.clone(),
        });
        self.worker_history.clear();
        self.history_epoch += 1;
        let epoch = self.history_epoch;
        let who = Who::Bot {
            mate: mate.clone(),
            bot: bot.clone(),
        };
        cx.spawn(async move |this, cx| {
            loop {
                let open = this.update(cx, |this, cx| {
                    if this.history_epoch != epoch
                        || this.drawer.as_ref().map(|d| &d.who) != Some(&who)
                    {
                        return false;
                    }
                    let history = Self::store(cx)
                        .and_then(|s| s.runtime())
                        .map(|r| r.worker_history(&mate, &bot, super::HISTORY_LINES))
                        .unwrap_or_default();
                    if history != this.worker_history {
                        this.worker_history = history;
                        cx.notify();
                    }
                    true
                });
                if !matches!(open, Ok(true)) {
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
            }
        })
        .detach();
    }

    /// The drawer beside the map: it grows from the right as it opens (the map shrinks
    /// with it over the same 300 ms) and its content slides 28 px in and fades. Closing
    /// plays it back in 200 ms.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn drawer_panel(
        &mut self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let k = if let Some(d) = &self.drawer {
            motion::e_out(motion::once(window, cx, d.opened, OPEN))
        } else if let Some((_, at)) = &self.drawer_closing {
            let t = motion::once(window, cx, *at, CLOSE);
            if t >= 1.0 {
                self.drawer_closing = None;
                return None;
            }
            motion::e_out(1.0 - t)
        } else {
            return None;
        };
        let inner = match &self.drawer {
            Some(_) => self.drawer_surface(s, now, gates, theme, window, cx),
            // Closing: the last frame's look isn't kept, so it leaves as an empty surface.
            None => v_flex()
                .size_full()
                .rounded(px(16.))
                .bg(theme.sidebar)
                .into_any_element(),
        };
        Some(
            div()
                .id("cc-drawer")
                .relative()
                .flex_none()
                .h_full()
                .w(px((WIDTH + MARGIN) * k))
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .top(px(MARGIN))
                        .bottom(px(MARGIN))
                        .right(px(MARGIN - SLIDE * (1.0 - k)))
                        .w(px(WIDTH))
                        .opacity(k)
                        .child(inner),
                )
                .into_any_element(),
        )
    }

    /// The drawer's surface: header, tabs, then the tab (and, on Chat, its composer).
    fn drawer_surface(
        &mut self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(d) = self.drawer.as_ref() else {
            return div().into_any_element();
        };
        let (who, tab, swaps, tab_changes) = (d.who.clone(), d.tab, d.swaps, d.tab_changes);
        // Gone from the map (a finished Bot cleared, a Mate removed): back to the Captain.
        let exists = match &who {
            Who::Captain => true,
            Who::Mate(id) => s.coordinator(id).is_some(),
            Who::Bot { mate, bot } => s
                .coordinator(mate)
                .is_some_and(|c| c.workers.iter().any(|w| &w.slug == bot)),
        };
        if !exists {
            return v_flex()
                .size_full()
                .rounded(px(16.))
                .bg(theme.sidebar)
                .p_4()
                .gap_2()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("It's no longer on the map.")
                .child(
                    Button::new("drawer-gone-close")
                        .sm()
                        .label("Close")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.close_drawer(window, cx))),
                )
                .into_any_element();
        }
        let header = self.drawer_header(s, &who, theme, cx);
        let tabs = self.drawer_tabs_row(s, now, &who, tab, theme, cx);
        let body = match tab {
            DrawerTab::Overview => self.drawer_overview(s, now, gates, &who, theme, cx),
            DrawerTab::Quests => self.drawer_quests(s, now, &who, theme, cx),
            DrawerTab::Chat => self.drawer_chat(s, &who, theme, window, cx),
        };
        // A tab's rows rise 8 px and fade in (t-base); a swap cross-fades the content.
        let body = motion::appear(
            div().flex().flex_col().flex_1().min_h_0().child(body),
            SharedString::from(format!("drawer-tab-{swaps}-{tab_changes}-{tab:?}")),
            cx,
        );
        let content = motion::fade(
            v_flex().flex_1().min_h_0().child(tabs).child(body),
            SharedString::from(format!("drawer-swap-{swaps}")),
            cx,
        );
        v_flex()
            .id("cc-drawer-surface")
            .size_full()
            .rounded(px(16.))
            .bg(theme.sidebar)
            .overflow_hidden()
            // Scrolls and clicks inside stay off the map.
            .occlude()
            .child(header)
            .child(content)
            .into_any_element()
    }

    /// 52 px: avatar, name, role, status chip, then Open full screen and Close.
    fn drawer_header(&self, s: &Snapshot, who: &Who, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let w = crate::words::words();
        let (avatar, name, role): (AnyElement, String, String) = match who {
            Who::Captain => {
                let logo = crate::logo(cx);
                (
                    div()
                        .size(px(26.))
                        .rounded(px(8.))
                        .overflow_hidden()
                        .bg(theme.popover)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(match logo {
                            Some(logo) => img(logo)
                                .size_full()
                                .object_fit(ObjectFit::Cover)
                                .into_any_element(),
                            None => "✦".into_any_element(),
                        })
                        .into_any_element(),
                    w.captain.clone(),
                    s.workspace.name.clone(),
                )
            }
            Who::Mate(id) => {
                let c = s.coordinator(id);
                (
                    square(identity(id, theme)),
                    c.map_or(id.clone(), |c| {
                        orchestrator_core::coordinators::display_name(c).to_string()
                    }),
                    w.mate.clone(),
                )
            }
            Who::Bot { mate, bot } => {
                let agent = s
                    .coordinator(mate)
                    .and_then(|c| c.workers.iter().find(|x| &x.slug == bot))
                    .map(|x| x.agent.clone())
                    .unwrap_or_default();
                (
                    square(agent_color(&agent, theme)),
                    bot.clone(),
                    w.bot.clone(),
                )
            }
        };
        let full = who.clone();
        h_flex()
            .h(px(52.))
            .flex_none()
            .px_3()
            .gap_2()
            .items_center()
            .child(avatar)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(name),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(role),
                    ),
            )
            .child(status_chip(s, who, theme))
            .child(
                Button::new("drawer-full")
                    .icon_sm()
                    .dim()
                    .ghost()
                    .icon(IconName::Maximize)
                    .tooltip("Open full screen")
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.drawer_full_screen(&full, window, cx)
                    })),
            )
            .child(
                Button::new("drawer-close")
                    .icon_sm()
                    .dim()
                    .ghost()
                    .icon(IconName::Close)
                    .tooltip("Close (Esc)")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.close_drawer(window, cx))),
            )
    }

    /// The Chat screen for the Captain (its full conversation), the Mate's screen, the
    /// Bot's screen.
    fn drawer_full_screen(&mut self, who: &Who, window: &mut Window, cx: &mut Context<Self>) {
        let who = who.clone();
        self.close_drawer(window, cx);
        self.drawer_closing = None;
        match who {
            Who::Captain => {
                self.talk_open = true;
                self.open_feed(orchestrator_core::text::FeedFilter::All, cx);
            }
            Who::Mate(id) => self.navigate(Screen::Coordinator(id), cx),
            Who::Bot { mate, bot } => self.open_worker(mate, bot, cx),
        }
    }

    /// Overview · Quests (Task) · Chat, as a tablist: arrows move, Home and End jump.
    fn drawer_tabs_row(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        who: &Who,
        current: DrawerTab,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let count = self
            .drawer_quest_rows(s, now, who)
            .iter()
            .filter(|q| !q.stage.is_done())
            .count();
        let ring = theme.ring;
        h_flex()
            .id("drawer-tabs")
            .track_focus(&self.drawer_focus)
            .flex_none()
            .mx_3()
            .mb_1()
            .p(px(2.))
            .gap_1()
            .rounded(px(10.))
            .border_1()
            .border_color(transparent_black())
            .focus_visible(move |st| st.border_color(ring))
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                let Some(d) = this.drawer.as_ref() else {
                    return;
                };
                let ix = DrawerTab::ALL.iter().position(|t| *t == d.tab).unwrap_or(0);
                let next = match ev.keystroke.key.as_str() {
                    "right" => (ix + 1) % 3,
                    "left" => (ix + 2) % 3,
                    "home" => 0,
                    "end" => 2,
                    _ => return,
                };
                this.set_drawer_tab(DrawerTab::ALL[next], cx);
                cx.stop_propagation();
            }))
            .children(DrawerTab::ALL.into_iter().map(|tab| {
                let selected = tab == current;
                h_flex()
                    .id(SharedString::from(format!("drawer-tab-{tab:?}")))
                    .h(px(28.))
                    .px_2p5()
                    .gap_1p5()
                    .items_center()
                    .rounded(px(8.))
                    .text_sm()
                    .cursor_pointer()
                    .when(selected, |el| {
                        el.bg(theme.popover).font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!selected, |el| {
                        el.text_color(theme.muted_foreground)
                            .hover(|st| st.bg(theme.muted.opacity(0.5)))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.set_drawer_tab(tab, cx)))
                    .child(tab.label(who))
                    .when(tab == DrawerTab::Quests && count > 0, |el| {
                        el.child(
                            div()
                                .px(px(5.))
                                .rounded(px(6.))
                                .bg(theme.muted)
                                .text_size(px(11.))
                                .text_color(theme.muted_foreground)
                                .child(count.to_string()),
                        )
                    })
            }))
    }
}

/// A 12 px rounded square in an entity's colour (Mates and Bots).
fn square(c: Hsla) -> AnyElement {
    div()
        .size(px(26.))
        .flex()
        .items_center()
        .justify_center()
        .child(div().size(px(12.)).rounded(px(3.)).bg(c))
        .into_any_element()
}

/// The header's status chip: the Captain free / routing / holding; a Mate needs you
/// (solid yellow) / working / idle; a Bot running (mint), failed or conflict (rose),
/// waiting on you (yellow), or neutral.
fn status_chip(s: &Snapshot, who: &Who, theme: &Theme) -> AnyElement {
    let tinted = |text: &str, tone: Token| {
        status_chip_with(text.to_string(), tone, theme).into_any_element()
    };
    match who {
        Who::Captain => {
            if s.workspace.paused.is_some() {
                tinted("holding", Token::MutedForeground)
            } else if s.talk.last().is_some_and(|l| l.pending) || derive::dispatcher_routing(s) > 0
            {
                tinted("routing", Token::Info)
            } else {
                tinted("free", Token::Ok)
            }
        }
        Who::Mate(id) => {
            let needs = s.needs.iter().any(|n| {
                &n.coordinator == id && n.state == orchestrator_core::model::NeedState::Open
            });
            if needs {
                // The one solid-yellow chip: something waits on you.
                crate::components::waiting_chip("needs you", theme)
                    .id("drawer-needs-chip")
                    .tooltip(tip("Something here waits on you"))
                    .into_any_element()
            } else if s
                .coordinator(id)
                .is_some_and(|c| c.workers.iter().any(|w| w.status == WorkerStatus::Running))
            {
                tinted("working", Token::Ok)
            } else {
                tinted("idle", Token::MutedForeground)
            }
        }
        Who::Bot { mate, bot } => {
            let Some((c, w)) = s
                .coordinator(mate)
                .and_then(|c| c.workers.iter().find(|w| &w.slug == bot).map(|w| (c, w)))
            else {
                return tinted("gone", Token::MutedForeground);
            };
            let status = derive::effective_status(s, c, w);
            let tone = match status {
                WorkerStatus::Running => Token::Ok,
                WorkerStatus::Failed | WorkerStatus::Conflict => Token::Bad,
                st if st.is_waiting() => Token::Warn,
                _ => Token::MutedForeground,
            };
            tinted(status.label(), tone)
        }
    }
}
