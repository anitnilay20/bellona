//! The Live feed: what just happened, at every level, one post each (see
//! [`orchestrator_core::posts`]). A worker's burst of updates, a coordinator's decision,
//! answer or escalation, and the orchestrator's replies share one list, newest first, each
//! led by a one-sentence summary. Clicking a post opens that agent's chat in a panel on the
//! right. New posts wait behind an "↑ n new updates" pill instead of moving the list, and
//! Pause feed freezes it.
//!
//! Keys: `/` search, `j`/`k` move, `Enter`/`Space` open the chat, `o` open the worker,
//! `t` open the task, `p` pause or resume, `Esc` closes the panel, then clears the search,
//! then the filters.

mod filter;
mod list;
mod panel;

// Shared by the list, the panel and the filter menu.
use bellona_components::{DesignButton as _, DesignInput as _};
use filter::agent_pill;
use list::{project_name, worker_label};

use bellona_components::Pressable;
use bellona_components::motion;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Disableable as _, Icon, Selectable as _, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    popover::{Popover, PopoverState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::Token,
    model::{Actor, NeedAnswer, Snapshot, SourceKind, UnixSecs, WorkerLine, WorkerLineKind},
    posts::{self, Post, PostFilter, PostStatus, Source, StatusFilter},
    runtime::DispatchRequest,
    screens, text,
};

use super::{CommandCenter, Screen};
use crate::components::{CoordinatorAvatar, agent_color, color, identity, pill, tip};

/// The chat panel's slide in and out.
const PANEL_SLIDE: Duration = Duration::from_millis(280);

/// How many of each worker's latest lines the feed reads.
const LIVE_LINES: usize = 150;
/// The post column, and its width beside the chat panel.
const COLUMN: f32 = 760.;
const NARROW: f32 = 620.;
const PANEL: f32 = 520.;
/// The least the list needs beside an open item.
const LIST_MIN: f32 = 420.;

/// The Live feed's state: each worker's lines, the filter, which posts are shown, the
/// paused list, the open chat and the focused post.
pub(super) struct LiveState {
    /// Each worker's lines, oldest first, by (coordinator, worker).
    lines: HashMap<(String, String), Vec<WorkerLine>>,
    filter: PostFilter,
    /// The posts on screen; one not in it waits behind the new-updates pill. `None` until
    /// the first read, when everything shows.
    accepted: Option<HashSet<String>>,
    /// While paused: the list as it was.
    frozen: Option<Vec<Post>>,
    /// The post whose chat the panel shows.
    open: Option<String>,
    /// The post `j`/`k` are on.
    focused: Option<String>,
    epoch: u64,
    ticks: u64,
    search: Entity<InputState>,
    reply: Entity<InputState>,
    handle: FocusHandle,
    /// Give the list the keys on the next frame.
    focus_next: bool,
    /// The feed's width last frame: too narrow for the list beside an open item, the item
    /// shows alone.
    width: std::rc::Rc<std::cell::Cell<f32>>,
    /// The posts the feed showed first: any other one arrived live and gets the
    /// fading outline.
    initial: std::cell::RefCell<Option<HashSet<String>>>,
    /// The post whose panel showed last frame, and the one sliding out since when.
    shown_open: Option<String>,
    closing: Option<(String, std::time::Instant)>,
}

impl LiveState {
    pub(super) fn new(
        window: &mut Window,
        cx: &mut Context<CommandCenter>,
    ) -> (Self, Vec<Subscription>) {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search  /"));
        let reply = cx.new(|cx| InputState::new(window, cx).placeholder("Message…"));
        let subs = vec![
            cx.subscribe(
                &search,
                |this: &mut CommandCenter, _, e: &InputEvent, cx| {
                    if let InputEvent::Change = e {
                        this.live.filter.search = this.live.search.read(cx).value().to_string();
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &reply,
                window,
                |this: &mut CommandCenter, _, e: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { shift: false, .. } = e {
                        this.live_send(window, cx);
                    }
                },
            ),
        ];
        (
            Self {
                lines: HashMap::new(),
                filter: PostFilter::default(),
                accepted: None,
                frozen: None,
                open: None,
                focused: None,
                epoch: 0,
                ticks: 0,
                search,
                reply,
                handle: cx.focus_handle(),
                focus_next: false,
                width: std::rc::Rc::new(std::cell::Cell::new(f32::MAX)),
                initial: Default::default(),
                shown_open: None,
                closing: None,
            },
            subs,
        )
    }
}

/// A post's status as a pill tone.
fn tone(status: PostStatus) -> Token {
    match status {
        PostStatus::NeedsYou | PostStatus::Paused | PostStatus::Blocked => Token::Warn,
        PostStatus::Failed | PostStatus::Conflict => Token::Bad,
        PostStatus::Done => Token::Ok,
        _ => Token::MutedForeground,
    }
}

impl CommandCenter {
    /// Opens the live feed, as a page of its own (from a host's sidebar).
    pub fn open_live(&mut self, cx: &mut Context<Self>) {
        self.live.focus_next = true;
        self.open_page(Screen::Live, cx);
    }

    /// Opens the live feed on the feed thread `id` (a post card on the board).
    pub(super) fn open_live_post(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_live(cx);
        let post = Self::store(cx).and_then(|store| {
            posts::feed_posts(&store.read())
                .into_iter()
                .find(|p| p.id == id)
        });
        if let Some(post) = post {
            self.live.open = None;
            self.live_open(&post, window, cx);
        }
    }

    /// The sidebar's coordinator row while the feed shows: filters to it (again: clears).
    pub(super) fn live_toggle_coordinator(&mut self, id: String, cx: &mut Context<Self>) {
        let f = &mut self.live.filter;
        f.coordinator = (f.coordinator.as_deref() != Some(id.as_str())).then_some(id);
        f.worker = None;
        cx.notify();
    }

    /// Every post now, newest first.
    fn live_posts(&self, s: &Snapshot) -> Vec<Post> {
        posts::posts(s, &self.live.lines, now())
    }

    /// While the feed shows, keeps every worker's lines current (every second and a half,
    /// from the runtime), and the times fresh (every 30 s).
    pub(super) fn follow_live(&mut self, cx: &mut Context<Self>) {
        if self.screens.last() != Some(&Screen::Live) {
            return;
        }
        self.live.epoch += 1;
        let epoch = self.live.epoch;
        cx.spawn(async move |this, cx| {
            loop {
                let open = this.update(cx, |this, cx| {
                    if this.live.epoch != epoch || this.screens.last() != Some(&Screen::Live) {
                        return false;
                    }
                    let Some(store) = Self::store(cx) else {
                        return true;
                    };
                    let workers: Vec<(String, String)> = store
                        .read()
                        .workers()
                        .map(|(c, w)| (c.id.clone(), w.slug.clone()))
                        .collect();
                    let Some(rt) = store.runtime() else {
                        return true;
                    };
                    let lines: HashMap<(String, String), Vec<WorkerLine>> = workers
                        .into_iter()
                        .map(|(c, w)| {
                            let history = rt.worker_history(&c, &w, LIVE_LINES);
                            ((c, w), history)
                        })
                        .collect();
                    this.live.ticks += 1;
                    let changed = lines != this.live.lines;
                    if changed {
                        this.live.lines = lines;
                    }
                    if this.live.accepted.is_none() {
                        let s = store.read();
                        this.live.accepted =
                            Some(this.live_posts(&s).into_iter().map(|p| p.id).collect());
                    }
                    if changed || this.live.ticks % 20 == 0 {
                        cx.notify();
                    }
                    true
                });
                if !matches!(open, Ok(true)) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
            }
        })
        .detach();
    }

    /// Shows the posts waiting behind the pill, at the top.
    fn live_show_new(&mut self, cx: &mut Context<Self>) {
        if let Some(store) = Self::store(cx) {
            let ids: Vec<String> = self
                .live_posts(&store.read())
                .into_iter()
                .map(|p| p.id)
                .collect();
            self.live.accepted.get_or_insert_default().extend(ids);
        }
        cx.notify();
    }

    fn live_toggle_pause(&mut self, cx: &mut Context<Self>) {
        if self.live.frozen.take().is_none()
            && let Some(store) = Self::store(cx)
        {
            let s = store.read();
            let accepted = self.live.accepted.clone();
            let shown = self
                .live_posts(&s)
                .into_iter()
                .filter(|p| accepted.as_ref().is_none_or(|a| a.contains(&p.id)))
                .collect();
            self.live.frozen = Some(shown);
        }
        cx.notify();
    }

    /// Opens `post`'s chat in the panel (again: closes it).
    fn live_open(&mut self, post: &Post, window: &mut Window, cx: &mut Context<Self>) {
        if self.live.open.as_deref() == Some(post.id.as_str()) {
            self.live.open = None;
            cx.notify();
            return;
        }
        self.live.open = Some(post.id.clone());
        self.live.focused = Some(post.id.clone());
        let placeholder = match (post.source, &post.worker, &post.coordinator) {
            (Source::Worker, Some(w), _) => format!("Message {w}…"),
            (Source::Coordinator, _, Some(c)) => format!("Ask {c}…"),
            _ => format!("Ask the {}…", crate::words::words().captain),
        };
        self.live.reply.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.set_placeholder(placeholder, window, cx);
        });
        cx.notify();
    }

    /// Sends the panel's message to the agent it shows.
    fn live_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.live.reply.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some(post) = self.live_open_post(cx) else {
            return;
        };
        let request = || DispatchRequest {
            text: text.clone(),
            attachments: Vec::new(),
            source_kind: SourceKind::Text,
            picks: Default::default(),
        };
        let sent = match (post.source, &post.coordinator, &post.worker) {
            (Source::Worker, Some(c), Some(w)) => self.run(cx, |rt| rt.message_worker(c, w, &text)),
            (Source::Coordinator, Some(c), _) => {
                self.run(cx, |rt| rt.ask_coordinator(c, request()))
            }
            _ => self.run(cx, |rt| rt.ask(request())),
        };
        if sent {
            self.live
                .reply
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.show_toast("Sent", cx);
        }
    }

    /// Answers the open post's Inbox item with its choice `option`.
    fn live_answer(&mut self, need: String, option: usize, cx: &mut Context<Self>) {
        if self.copy_instead(&need, option, cx) {
            return;
        }
        let answer = NeedAnswer {
            option: Some(option),
            text: None,
            by: Actor::user(),
            at: now(),
        };
        if self.run(cx, |rt| rt.answer(&need, answer, false)) {
            self.show_toast("Answered", cx);
        }
    }

    fn live_open_post(&self, cx: &App) -> Option<Post> {
        let id = self.live.open.clone()?;
        let store = Self::store(cx)?;
        let s = store.read();
        self.live
            .frozen
            .iter()
            .flatten()
            .find(|p| p.id == id)
            .cloned()
            .or_else(|| self.live_posts(&s).into_iter().find(|p| p.id == id))
    }

    /// The posts on screen before filtering, those that pass the filter, and how many
    /// wait behind the pill.
    fn live_shown(&self, s: &Snapshot) -> (Vec<Post>, Vec<Post>, usize) {
        let all = self.live_posts(s);
        let accepted = self.live.accepted.as_ref();
        let base: Vec<Post> = match &self.live.frozen {
            Some(frozen) => frozen.clone(),
            None => all
                .iter()
                .filter(|p| accepted.is_none_or(|a| a.contains(&p.id)))
                .cloned()
                .collect(),
        };
        let pending = all
            .iter()
            .filter(|p| accepted.is_some_and(|a| !a.contains(&p.id)))
            .count();
        let title = |q: &str| s.quest(q).map(|q| q.title.clone());
        let shown = base
            .iter()
            .filter(|p| self.live.filter.keeps(p, title))
            .cloned()
            .collect();
        (base, shown, pending)
    }

    /// The keys (see the module doc). Typing in the search or the message box keeps its
    /// keys, except Esc.
    fn live_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = e.keystroke.key.as_str();
        let typing = self.live.search.focus_handle(cx).is_focused(window)
            || self.live.reply.focus_handle(cx).is_focused(window);
        if e.keystroke.modifiers.platform || e.keystroke.modifiers.control {
            return;
        }
        if typing {
            return;
        }
        let Some(store) = Self::store(cx) else {
            return;
        };
        let shown = {
            let s = store.read();
            self.live_shown(&s).1
        };
        let at = self
            .live
            .focused
            .as_ref()
            .and_then(|id| shown.iter().position(|p| p.id == *id));
        let focused = at.and_then(|i| shown.get(i)).cloned();
        match key {
            "/" => window.focus(&self.live.search.focus_handle(cx), cx),
            "j" | "down" => {
                let next = at.map_or(0, |i| (i + 1).min(shown.len().saturating_sub(1)));
                self.live.focused = shown.get(next).map(|p| p.id.clone());
            }
            "k" | "up" => {
                let prev = at.map_or(0, |i| i.saturating_sub(1));
                self.live.focused = shown.get(prev).map(|p| p.id.clone());
            }
            "enter" | "space" => {
                if let Some(p) = focused {
                    self.live_open(&p, window, cx);
                }
            }
            "o" => {
                if let Some(p) = focused {
                    self.live_open_full(&p, cx);
                }
            }
            "t" => {
                if let Some(q) = focused.and_then(|p| p.quest) {
                    self.open_quest(q, cx);
                }
            }
            "p" => self.live_toggle_pause(cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Esc on the feed: closes the chat panel, else clears the search, else the filters.
    /// `false` when there was nothing to undo (Esc then goes back).
    pub(super) fn live_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let done = if self.live.open.take().is_some() {
            true
        } else if !self.live.filter.search.is_empty() {
            self.live.filter.search.clear();
            self.live
                .search
                .update(cx, |i, cx| i.set_value("", window, cx));
            true
        } else if !self.live.filter.is_empty() {
            self.live.filter = PostFilter::default();
            true
        } else {
            false
        };
        if done {
            window.focus(&self.live.handle, cx);
            cx.notify();
        }
        done
    }

    /// The full chat for `post`: the worker's page, the coordinator's, or the
    /// orchestrator's conversation.
    fn live_open_full(&mut self, post: &Post, cx: &mut Context<Self>) {
        match (post.source, &post.coordinator, &post.worker) {
            (Source::Worker, Some(c), Some(w)) => self.open_worker(c.clone(), w.clone(), cx),
            (Source::Coordinator, Some(c), _) => self.navigate(Screen::Coordinator(c.clone()), cx),
            _ => {
                self.talk_open = true;
                self.open_page(Screen::Home, cx);
            }
        }
    }

    pub(super) fn live_view(
        &mut self,
        s: &Snapshot,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if std::mem::take(&mut self.live.focus_next) {
            window.focus(&self.live.handle, cx);
        }
        let now = now();
        let (base, shown, pending) = self.live_shown(s);
        let open = self
            .live
            .open
            .as_ref()
            .and_then(|id| base.iter().find(|p| p.id == *id))
            .cloned();
        let paused = self.live.frozen.is_some();
        let narrow = open.is_some();
        let list = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            // Posts only: the agents and every filter are in the top bar's Filter menu;
            // what is set shows here as removable chips.
            .children(
                self.live_chips(s, theme, cx)
                    .map(|row| bellona_components::motion::appear(row, "live-chips-row", cx)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(self.live_list(s, &base, &shown, now, narrow, theme, cx))
                    .when(pending > 0 && !paused, |el| {
                        el.child(
                            h_flex()
                                .absolute()
                                .top(px(10.))
                                .w_full()
                                .justify_center()
                                .child(
                                    Button::new("live-new")
                                        .sm()
                                        .strong()
                                        .primary()
                                        .icon(IconName::ArrowUp)
                                        .label(format!(
                                            "{pending} new {}",
                                            if pending == 1 { "update" } else { "updates" }
                                        ))
                                        .cursor_pointer()
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.live_show_new(cx)),
                                        ),
                                ),
                        )
                    }),
            );
        // Beside an open item the list needs room of its own; without it the item shows
        // alone (its close button brings the list back), as when a browser is open beside.
        let alone = open.is_some() && self.live.width.get() < PANEL + LIST_MIN;
        let width = self.live.width.clone();
        // Closing plays the opening in reverse: the panel slides 28 px right and fades,
        // 280 ms, then leaves.
        match &open {
            Some(post) => {
                self.live.shown_open = Some(post.id.clone());
                self.live.closing = None;
            }
            None => {
                if let Some(prev) = self.live.shown_open.take()
                    && motion::allowed(cx)
                {
                    self.live.closing = Some((prev, std::time::Instant::now()));
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(PANEL_SLIDE).await;
                        let _ = this.update(cx, |this, cx| {
                            this.live.closing = None;
                            cx.notify();
                        });
                    })
                    .detach();
                }
            }
        }
        let closing = self
            .live
            .closing
            .as_ref()
            .filter(|(_, at)| at.elapsed() < PANEL_SLIDE)
            .and_then(|(id, _)| base.iter().find(|p| p.id == *id))
            .cloned();
        h_flex()
            .id("live")
            .key_context("LiveFeed")
            .track_focus(&self.live.handle)
            .on_key_down(cx.listener(Self::live_key))
            .relative()
            .size_full()
            .min_w_0()
            .child(
                canvas(
                    move |bounds, window, _| {
                        let now = f32::from(bounds.size.width);
                        if (now - width.get()).abs() > 1.0 {
                            width.set(now);
                            window.on_next_frame(|window, _| window.refresh());
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when(!alone, |el| el.child(list))
            .when_some(open, |el, post| {
                // The chat panel fades in and slides 28 px from the right, 280 ms, e-out.
                let id = SharedString::from(format!("live-panel-in-{}", post.id));
                el.child(motion::move_in(
                    self.live_panel(s, &post, now, alone, theme, cx),
                    id,
                    (28.0, 0.0),
                    PANEL_SLIDE,
                    Duration::ZERO,
                    motion::e_out,
                    cx,
                ))
            })
            .when_some(closing, |el, post| {
                let id = SharedString::from(format!("live-panel-out-{}", post.id));
                el.child(
                    self.live_panel(s, &post, now, false, theme, cx)
                        .with_animation(id, Animation::new(PANEL_SLIDE), |el, d| {
                            let e = motion::e_out(d);
                            el.relative().left(px(28.0 * e)).opacity(1.0 - e)
                        }),
                )
            })
            .into_any_element()
    }

    /// The Live feed's part of the top bar, in order: the Live/Paused toggle (a mint dot
    /// while live, grey while paused; the tooltip carries the running count), Search
    /// (`/`), and Filter.
    pub(super) fn live_top_controls(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let paused = self.live.frozen.is_some();
        let running = Self::store(cx).map_or(0, |s| super::chrome::running_workers(&s.read()));
        let toggle = Button::new("live-pause")
            .sm()
            .quiet()
            .ghost()
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(div().size(px(7.)).rounded_full().bg(if paused {
                        theme.muted_foreground
                    } else {
                        color(Token::Ok, theme)
                    }))
                    .child(if paused { "Paused" } else { "Live" }),
            )
            .tooltip(if paused {
                format!("{running} running · updates queue up · p resumes")
            } else {
                format!("{running} running · p pauses")
            })
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.live_toggle_pause(cx)));
        let search = div().w(px(180.)).child(
            Input::new(&self.live.search)
                .field_sm()
                .small()
                .cleanable(true),
        );
        vec![
            toggle.into_any_element(),
            search.into_any_element(),
            self.live_filter_button(theme, cx).into_any_element(),
        ]
    }
}

fn now() -> UnixSecs {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as UnixSecs)
}

fn glyph(icon: IconName, tint: Hsla, theme: &Theme) -> AnyElement {
    div()
        .flex_none()
        .size(px(22.))
        .rounded(px(7.))
        .bg(theme.muted)
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(icon).size(px(13.)).text_color(tint))
        .into_any_element()
}

fn separator(label: &str, theme: &Theme) -> Div {
    h_flex()
        .w_full()
        .gap_2()
        .items_center()
        .child(div().flex_1().h(px(1.)).bg(theme.border))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(label.to_string()),
        )
        .child(div().flex_1().h(px(1.)).bg(theme.border))
}
