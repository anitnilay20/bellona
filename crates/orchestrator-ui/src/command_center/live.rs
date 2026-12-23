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

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Icon, Selectable as _, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    list::ListItem,
    popover::Popover,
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
use crate::components::{CoordinatorAvatar, agent_color, color, identity, pill};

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
            },
            subs,
        )
    }
}

/// A post's status as a pill tone.
fn tone(status: PostStatus) -> Token {
    match status {
        PostStatus::NeedsYou | PostStatus::Paused => Token::Warn,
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
            _ => "Ask the orchestrator…".to_string(),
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
        let running = s
            .workers()
            .filter(|(c, w)| {
                orchestrator_core::derive::effective_status(s, c, w)
                    == orchestrator_core::model::WorkerStatus::Running
            })
            .count();
        let list = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.live_stories(&base, running, paused, theme, cx))
            .child(self.live_filters(s, &base, &shown, theme, cx))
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
                                        .primary()
                                        .xsmall()
                                        .icon(IconName::ArrowUp)
                                        .label(format!(
                                            "{pending} new {}",
                                            if pending == 1 { "update" } else { "updates" }
                                        ))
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
                el.child(self.live_panel(s, &post, now, alone, theme, cx))
            })
            .into_any_element()
    }

    /// The stories strip: everyone, the orchestrator, each coordinator that spoke and each
    /// worker that posted today (newest first), then the live status and Pause.
    fn live_stories(
        &self,
        base: &[Post],
        running: usize,
        paused: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let f = &self.live.filter;
        let everyone = f.worker.is_none() && f.coordinator.is_none() && !f.orchestrator;
        let mut stories: Vec<AnyElement> = vec![
            story(
                "live-story-all",
                avatar_text("all", theme),
                "everyone",
                None,
                everyone,
                theme,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let f = &mut this.live.filter;
                f.worker = None;
                f.coordinator = None;
                f.orchestrator = false;
                cx.notify();
            }))
            .into_any_element(),
        ];
        if base.iter().any(|p| p.source == Source::Orchestrator) {
            stories.push(
                story(
                    "live-story-orch",
                    glyph(IconName::Sparkles, theme.foreground, theme),
                    "orchestrator",
                    None,
                    f.orchestrator,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let f = &mut this.live.filter;
                    f.orchestrator = !f.orchestrator;
                    f.worker = None;
                    f.coordinator = None;
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        let mut coords: Vec<String> = Vec::new();
        for p in base.iter().filter(|p| p.source == Source::Coordinator) {
            if let Some(c) = &p.coordinator
                && !coords.contains(c)
            {
                coords.push(c.clone());
            }
        }
        for (ix, c) in coords.into_iter().enumerate() {
            let selected = f.coordinator.as_deref() == Some(c.as_str()) && f.worker.is_none();
            let id = c.clone();
            stories.push(
                story(
                    SharedString::from(format!("live-story-c{ix}")),
                    glyph(IconName::ShieldCheck, identity(&c, theme), theme),
                    &c,
                    None,
                    selected,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.live.filter.orchestrator = false;
                    this.live_toggle_coordinator(id.clone(), cx)
                }))
                .into_any_element(),
            );
        }
        let mut workers: Vec<(String, String, PostStatus)> = Vec::new();
        for p in base.iter().filter(|p| p.source == Source::Worker) {
            if let (Some(c), Some(w)) = (&p.coordinator, &p.worker)
                && !workers.iter().any(|(wc, ww, _)| wc == c && ww == w)
            {
                workers.push((c.clone(), w.clone(), p.status));
            }
        }
        for (ix, (c, w, status)) in workers.into_iter().enumerate() {
            let label = w.strip_prefix(&format!("{c}-")).unwrap_or(&w).to_string();
            let selected = f.worker.as_ref() == Some(&(c.clone(), w.clone()));
            let ring = match status {
                PostStatus::Failed | PostStatus::Conflict => color(Token::Bad, theme),
                PostStatus::NeedsYou | PostStatus::Paused => color(Token::Warn, theme),
                PostStatus::Done => color(Token::Ok, theme),
                _ => theme.sidebar_foreground,
            };
            let key = (c.clone(), w.clone());
            stories.push(
                story(
                    SharedString::from(format!("live-story-w{ix}")),
                    CoordinatorAvatar::new(c.clone(), px(34.)).into_any_element(),
                    &label,
                    Some(ring),
                    selected,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let f = &mut this.live.filter;
                    f.worker = (f.worker.as_ref() != Some(&key)).then(|| key.clone());
                    f.coordinator = None;
                    f.orchestrator = false;
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        h_flex()
            .px(px(16.))
            .py(px(12.))
            .gap_3()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .id("live-stories")
                    .flex_1()
                    .min_w_0()
                    .gap(px(10.))
                    .overflow_x_scroll()
                    .children(stories),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1p5()
                    .items_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().size(px(6.)).rounded_full().bg(if paused {
                        color(Token::Warn, theme)
                    } else {
                        color(Token::Ok, theme)
                    }))
                    .child(if paused {
                        "Paused · updates queue up".to_string()
                    } else {
                        format!(
                            "Live · {running} running · {} {}",
                            base.len(),
                            if base.len() == 1 { "update" } else { "updates" }
                        )
                    }),
            )
            .child(
                Button::new("live-pause")
                    .xsmall()
                    .ghost()
                    .icon(if paused {
                        IconName::Play
                    } else {
                        IconName::Pause
                    })
                    .label(if paused { "Resume feed" } else { "Pause feed" })
                    .tooltip("Freeze the list (p)")
                    .on_click(cx.listener(|this, _, _, cx| this.live_toggle_pause(cx))),
            )
    }

    /// The filter row: source and status chips (counted over everything), coordinator,
    /// task and agent menus, search, and how many workers show.
    fn live_filters(
        &self,
        s: &Snapshot,
        base: &[Post],
        shown: &[Post],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let (status_counts, source_counts) = posts::counts(base);
        let f = self.live.filter.clone();
        let chip = |id: SharedString, label: &str, count: Option<usize>, on: bool| {
            Button::new(id)
                .xsmall()
                .outline()
                .selected(on)
                .label(match count {
                    Some(n) => format!("{label}  {n}"),
                    None => label.to_string(),
                })
        };
        let sources = [
            (None, "Everything"),
            (Some(Source::Orchestrator), "Orchestrator"),
            (Some(Source::Coordinator), "Coordinators"),
            (Some(Source::Worker), "Workers"),
        ];
        let mut row = h_flex()
            .px(px(16.))
            .py(px(10.))
            .gap_1p5()
            .flex_wrap()
            .items_center();
        for (ix, (source, label)) in sources.into_iter().enumerate() {
            let count = source.map(|s| source_counts.get(&s).copied().unwrap_or(0));
            row = row.child(
                chip(
                    SharedString::from(format!("live-src-{ix}")),
                    label,
                    count,
                    f.source == source,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.live.filter.source = source;
                    cx.notify();
                })),
            );
        }
        row = row.child(divider(theme)).child(
            chip(
                "live-st-all".into(),
                "All",
                Some(base.len()),
                f.status.is_none(),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.live.filter.status = None;
                cx.notify();
            })),
        );
        for (ix, st) in StatusFilter::ALL.into_iter().enumerate() {
            row = row.child(
                chip(
                    SharedString::from(format!("live-st-{ix}")),
                    st.label(),
                    Some(status_counts.get(&st).copied().unwrap_or(0)),
                    f.status == Some(st),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let f = &mut this.live.filter;
                    f.status = (f.status != Some(st)).then_some(st);
                    cx.notify();
                })),
            );
        }
        row = row.child(divider(theme));
        // The menus list what the posts have.
        let mut coordinators: Vec<(String, String)> = Vec::new();
        let mut quests: Vec<(String, String)> = Vec::new();
        let mut agents: Vec<(String, String)> = Vec::new();
        for p in base {
            if let Some(c) = &p.coordinator
                && !coordinators.iter().any(|(id, _)| id == c)
            {
                coordinators.push((c.clone(), c.clone()));
            }
            if let Some(q) = &p.quest
                && !quests.iter().any(|(id, _)| id == q)
                && let Some(quest) = s.quest(q)
            {
                quests.push((q.clone(), quest.title.clone()));
            }
            if let Some(a) = &p.agent
                && !agents.iter().any(|(id, _)| id == a)
            {
                agents.push((a.clone(), text::agent_name(a).to_string()));
            }
        }
        let workers = |posts: &[Post]| {
            posts
                .iter()
                .filter_map(|p| p.worker.as_ref().zip(p.coordinator.as_ref()))
                .collect::<HashSet<_>>()
                .len()
        };
        row.child(self.live_menu(
            "coordinator",
            "Coordinator",
            f.coordinator.clone(),
            coordinators,
            |f, v| {
                f.coordinator = v;
                f.worker = None;
            },
            cx,
        ))
        .child(self.live_menu(
            "task",
            "Task",
            f.quest.clone(),
            quests,
            |f, v| f.quest = v,
            cx,
        ))
        .child(self.live_menu(
            "agent",
            "Agent",
            f.agent.clone(),
            agents,
            |f, v| f.agent = v,
            cx,
        ))
        .child(
            div()
                .w(px(220.))
                .child(Input::new(&self.live.search).xsmall().cleanable(true)),
        )
        .child(div().flex_1())
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("{} of {} workers", workers(shown), workers(base))),
        )
    }

    /// The posts, under day separators, in a centred column; or why there are none.
    #[allow(clippy::too_many_arguments)]
    fn live_list(
        &self,
        s: &Snapshot,
        base: &[Post],
        shown: &[Post],
        now: UnixSecs,
        narrow: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let today = text::local_day(now);
        let mut column = v_flex()
            .w_full()
            .max_w(px(if narrow { NARROW } else { COLUMN }))
            .gap(px(10.))
            .py_3();
        if base.is_empty() {
            column = column.child(empty(
                "Nothing has happened yet",
                "Updates appear here the moment a worker starts. Give the orchestrator a task from the Command Center.",
                None,
                theme,
            ));
        } else if shown.is_empty() {
            column = column.child(empty(
                "Nothing matches these filters",
                "",
                Some(
                    Button::new("live-clear")
                        .small()
                        .outline()
                        .label("Clear filters")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.live.filter = PostFilter::default();
                            this.live
                                .search
                                .update(cx, |i, cx| i.set_value("", window, cx));
                            cx.notify();
                        }))
                        .into_any_element(),
                ),
                theme,
            ));
        }
        let mut day = None;
        for (ix, p) in shown.iter().enumerate() {
            let d = text::local_day(p.last_at);
            if day != Some(d) {
                day = Some(d);
                column = column.child(separator(
                    if d == today { "Today" } else { "Yesterday" },
                    theme,
                ));
            }
            column = column.child(self.live_card(s, ix, p, now, theme, cx));
        }
        if !base.is_empty() {
            column = column.child(
                div()
                    .id("live-recap")
                    .pt_2()
                    .text_xs()
                    .text_center()
                    .text_color(theme.muted_foreground)
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child("Older history lives in each chat and the Daily recap")
                    .on_click(cx.listener(|this, _, _, cx| this.open_page(Screen::Recap, cx))),
            );
        }
        div()
            .id("live-list")
            .size_full()
            .overflow_y_scroll()
            .bg(theme.background)
            .child(h_flex().w_full().justify_center().px_4().child(column))
    }

    /// One post: who and in what state, the summary, then the task, agent and where, with
    /// how many updates; a click opens its chat.
    fn live_card(
        &self,
        s: &Snapshot,
        ix: usize,
        p: &Post,
        now: UnixSecs,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let open = self.live.open.as_deref() == Some(p.id.as_str());
        let focused = self.live.focused.as_deref() == Some(p.id.as_str());
        let (glyph_el, who): (AnyElement, Vec<(String, bool)>) = match p.source {
            Source::Worker => (
                CoordinatorAvatar::new(p.coordinator.clone().unwrap_or_default(), px(22.))
                    .into_any_element(),
                vec![
                    (p.coordinator.clone().unwrap_or_default(), false),
                    (p.worker.clone().unwrap_or_default(), true),
                ],
            ),
            Source::Coordinator => {
                let c = p.coordinator.clone().unwrap_or_default();
                (
                    glyph(IconName::ShieldCheck, identity(&c, theme), theme),
                    vec![(project_name(s, &p.project), false), (c, false)],
                )
            }
            Source::Orchestrator => (
                glyph(IconName::Sparkles, theme.foreground, theme),
                vec![("orchestrator".into(), false)],
            ),
        };
        let mut header = h_flex().gap_2().items_center().min_w_0().child(glyph_el);
        for (i, (name, mono)) in who.into_iter().enumerate() {
            if i > 0 {
                header = header.child(div().text_color(theme.muted_foreground).child("›"));
            }
            header = header.child(
                div()
                    .text_sm()
                    .truncate()
                    .when(mono, |el| el.font_family(theme.mono_font_family.clone()))
                    .when(!mono, |el| el.font_weight(FontWeight::MEDIUM))
                    .child(name),
            );
        }
        header = header
            .when(p.status != PostStatus::Said, |el| {
                el.child(pill(p.status.label(), tone(p.status), theme))
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(screens::ago(p.last_at, now)),
            );
        let quest = p
            .quest
            .as_ref()
            .and_then(|q| s.quest(q))
            .map(|q| (q.id.clone(), q.title.clone()));
        let count = p.count();
        let unit = match (p.source == Source::Worker, count == 1) {
            (true, true) => "update",
            (true, false) => "updates",
            (false, true) => "message",
            (false, false) => "messages",
        };
        let took = p.last_at - p.started_at;
        let meta = h_flex()
            .gap_1p5()
            .items_center()
            .flex_wrap()
            .text_xs()
            .when_some(quest, |el, (id, title)| {
                el.child(
                    div()
                        .id(SharedString::from(format!("live-task-{ix}")))
                        .max_w(px(260.))
                        .truncate()
                        .px_1p5()
                        .py(px(1.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.muted))
                        .child(title)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_quest(id.clone(), cx)
                        })),
                )
            })
            .when_some(p.agent.clone(), |el, a| el.child(agent_pill(&a, theme)))
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(p.place.clone()),
            )
            .child(div().flex_1())
            .child(div().text_color(theme.muted_foreground).child(format!(
                "{count} {unit}{}{}",
                if took >= 60 {
                    format!(" · {}", text::minutes(took))
                } else {
                    String::new()
                },
                if open { "" } else { " · click to read" }
            )));
        let post = p.clone();
        div()
            .id(SharedString::from(format!("live-post-{}", p.id)))
            .w_full()
            .px(px(14.))
            .py(px(10.))
            .rounded(px(14.))
            .border_1()
            .border_color(if open {
                theme.foreground
            } else if focused {
                theme.sidebar_foreground
            } else {
                theme.border
            })
            .bg(theme.sidebar)
            .cursor_pointer()
            .hover(|s| s.border_color(theme.sidebar_foreground))
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(header)
                    .child(div().text_sm().line_height(relative(1.5)).child(
                        StyledText::new(format!("{} {}", p.verb, p.sentence)).with_highlights([(
                            0..p.verb.len(),
                            HighlightStyle {
                                font_weight: Some(FontWeight::SEMIBOLD),
                                ..Default::default()
                            },
                        )]),
                    ))
                    .child(meta),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.live_open(&post, window, cx)))
    }

    /// The chat panel: the agent, its context, its thread and a message box.
    fn live_panel(
        &self,
        s: &Snapshot,
        p: &Post,
        now: UnixSecs,
        alone: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let (glyph_el, name, mono, sub, full, note) = match p.source {
            Source::Worker => {
                let c = p.coordinator.clone().unwrap_or_default();
                let w = p.worker.clone().unwrap_or_default();
                let lines = self.live.lines.get(&(c.clone(), w.clone()));
                let took = lines
                    .and_then(|l| Some(l.last()?.at - l.first()?.at))
                    .unwrap_or(0);
                (
                    CoordinatorAvatar::new(c.clone(), px(26.)).into_any_element(),
                    w,
                    true,
                    format!(
                        "{c} › worker · {} updates · {}",
                        lines.map_or(0, Vec::len),
                        text::minutes(took)
                    ),
                    "Open worker",
                    format!(
                        "You are stepping in below the coordinator; {c} sees this too. Worker questions go to {c}, not to you."
                    ),
                )
            }
            Source::Coordinator => {
                let c = p.coordinator.clone().unwrap_or_default();
                (
                    glyph(IconName::ShieldCheck, identity(&c, theme), theme),
                    format!("{c} coordinator"),
                    false,
                    format!("{} › {c} · {}", project_name(s, &p.project), p.place),
                    "Open full",
                    format!(
                        "{c} answers here and in its own chat; what it can't decide comes to your Inbox."
                    ),
                )
            }
            Source::Orchestrator => (
                glyph(IconName::Sparkles, theme.foreground, theme),
                "Orchestrator".into(),
                false,
                p.place.clone(),
                "Open orchestrator chat",
                "The orchestrator answers and routes; coordinators' workers do the work.".into(),
            ),
        };
        let header = h_flex()
            .px_3()
            .py_2()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(glyph_el)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .when(mono, |el| el.font_family(theme.mono_font_family.clone()))
                                    .child(name),
                            )
                            .when(p.status != PostStatus::Said, |el| {
                                el.child(pill(p.status.label(), tone(p.status), theme))
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(sub),
                    ),
            )
            .child({
                let post = p.clone();
                Button::new("live-full")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Maximize)
                    .label(full)
                    .on_click(cx.listener(move |this, _, _, cx| this.live_open_full(&post, cx)))
            })
            .child(
                Button::new("live-close")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Close)
                    .tooltip("Close (Esc)")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.live.open = None;
                        cx.notify();
                    })),
            );
        let quest = p.quest.as_ref().and_then(|q| s.quest(q));
        let worktree = (p.source == Source::Worker)
            .then(|| {
                p.coordinator
                    .as_ref()
                    .and_then(|c| s.coordinator(c))
                    .and_then(|c| {
                        c.workers
                            .iter()
                            .find(|w| Some(&w.slug) == p.worker.as_ref())
                    })
                    .and_then(|w| w.worktree.clone())
            })
            .flatten();
        let context = h_flex()
            .px_3()
            .py_1p5()
            .gap_1p5()
            .flex_wrap()
            .items_center()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .when_some(quest, |el, q| {
                el.child(pill(q.title.clone(), Token::MutedForeground, theme))
            })
            .when_some(p.agent.clone(), |el, a| el.child(agent_pill(&a, theme)))
            .when_some(worktree, |el, wt| {
                el.child(
                    div()
                        .font_family(theme.mono_font_family.clone())
                        .truncate()
                        .max_w(px(220.))
                        .child(posts::depath(&wt)),
                )
            })
            .child(if p.source == Source::Worker {
                format!("runs on {}", p.place)
            } else {
                p.place.split(" · ").next().unwrap_or_default().to_string()
            });
        let thread = self.live_thread(s, p, now, theme);
        let answers = p
            .need
            .clone()
            .filter(|_| !p.options.is_empty())
            .map(|need| {
                h_flex().px_3().pt_2().gap_1p5().flex_wrap().children(
                    p.options.iter().enumerate().map(|(i, o)| {
                        let need = need.clone();
                        let b = Button::new(SharedString::from(format!("live-answer-{i}")))
                            .xsmall()
                            .label(o.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.live_answer(need.clone(), i, cx)
                            }));
                        if i == p.recommended {
                            b.primary()
                        } else {
                            b.outline()
                        }
                    }),
                )
            });
        // What the orchestrator offers to hand out (what discovery found): started here as
        // from its chat.
        let start =
            p.id.strip_prefix("t:")
                .and_then(|id| s.talk.iter().find(|l| l.id == id))
                .map(|l| l.tasks.clone())
                .filter(|t| !t.is_empty())
                .map(|tasks| {
                    let n = tasks.len();
                    h_flex().px_3().pt_2().gap_1p5().child(
                        Button::new("live-start-tasks")
                            .xsmall()
                            .primary()
                            .label(if n == 1 {
                                "Start it".to_string()
                            } else {
                                format!("Start these {n} tasks")
                            })
                            .tooltip("Give each task to the coordinator shown")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.start_tasks(tasks.clone(), cx)
                            })),
                    )
                });
        let agent = p
            .agent
            .as_deref()
            .map(text::agent_name)
            .unwrap_or("Orchestrator");
        let composer = v_flex()
            .p_3()
            .gap_1p5()
            .border_t_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(div().flex_1().child(Input::new(&self.live.reply).small()))
                    .child(pill(agent.to_string(), Token::MutedForeground, theme))
                    .child(
                        Button::new("live-send")
                            .small()
                            .primary()
                            .label("Send")
                            .tooltip("Send (Enter)")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.live_send(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(note),
            );
        v_flex()
            .when(alone, |el| el.flex_1().min_w_0())
            .when(!alone, |el| el.w(px(PANEL)).flex_none())
            .h_full()
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .child(header)
            .child(context)
            .child(
                div()
                    .id("live-thread")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(thread),
            )
            .children(answers)
            .children(start)
            .child(composer)
    }

    /// The thread in the panel: a worker's instruction, its updates as rows and its reply;
    /// a chat's messages as bubbles.
    fn live_thread(&self, s: &Snapshot, p: &Post, now: UnixSecs, theme: &Theme) -> Div {
        let mut col = v_flex().p_3().gap_2();
        if p.source != Source::Worker {
            for m in &p.messages {
                col = col.child(bubble(&m.author, m.at, &m.text, m.from_user, theme));
            }
            return col.child(separator(
                &format!(
                    "{} {} shown · older ones in the full chat",
                    p.messages.len(),
                    if p.messages.len() == 1 {
                        "message"
                    } else {
                        "messages"
                    }
                ),
                theme,
            ));
        }
        let c = p.coordinator.clone().unwrap_or_default();
        let w = p.worker.clone().unwrap_or_default();
        let lines = self
            .live
            .lines
            .get(&(c.clone(), w.clone()))
            .cloned()
            .unwrap_or_default();
        let task = p
            .quest
            .as_ref()
            .and_then(|q| s.quest(q))
            .map(|q| q.title.clone())
            .unwrap_or_else(|| "Its task".into());
        let start = lines.first().map_or(p.started_at, |l| l.at);
        col = col.child(bubble(
            &format!("from {c} coordinator"),
            start,
            &task,
            true,
            theme,
        ));
        let reply = lines
            .iter()
            .rposition(|l| l.kind == WorkerLineKind::Finished)
            .filter(|&i| !lines[i].text.trim().is_empty());
        for (i, l) in lines.iter().enumerate() {
            match l.kind {
                WorkerLineKind::User | WorkerLineKind::Answer => {
                    col = col.child(bubble("You", l.at, &l.text, true, theme));
                }
                _ if Some(i) == reply => {}
                _ => col = col.child(tool_row(l, theme)),
            }
        }
        if let Some(i) = reply {
            col = col.child(bubble(&w, lines[i].at, &lines[i].text, false, theme));
        }
        let took = lines.last().map_or(now, |l| l.at) - start;
        col.child(separator(
            &format!("Worked for {}", text::minutes(took)),
            theme,
        ))
    }

    /// A dropdown chip: its name ▾, or the chosen value, with a list to pick from.
    #[allow(clippy::too_many_arguments)]
    fn live_menu(
        &self,
        key: &'static str,
        all: &'static str,
        current: Option<String>,
        options: Vec<(String, String)>,
        set: fn(&mut PostFilter, Option<String>),
        cx: &mut Context<Self>,
    ) -> Popover {
        let label = current
            .as_ref()
            .and_then(|id| options.iter().find(|(o, _)| o == id))
            .map_or(all.to_string(), |(_, name)| name.clone());
        let this = cx.entity().downgrade();
        Popover::new(SharedString::from(format!("live-{key}")))
            .p(px(4.))
            .anchor(Anchor::TopLeft)
            .trigger(
                Button::new(SharedString::from(format!("live-{key}-button")))
                    .xsmall()
                    .outline()
                    .selected(current.is_some())
                    .label(label)
                    .dropdown_caret(true),
            )
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let choices: Vec<(Option<String>, String)> =
                    std::iter::once((None, format!("Any {}", all.to_lowercase())))
                        .chain(
                            options
                                .iter()
                                .map(|(id, name)| (Some(id.clone()), name.clone())),
                        )
                        .collect();
                v_flex().min_w(px(200.)).max_w(px(480.)).children(
                    choices.into_iter().enumerate().map(|(ix, (value, name))| {
                        let this = this.clone();
                        let popover = popover.clone();
                        ListItem::new(SharedString::from(format!("live-{key}-{ix}")))
                            .cursor_pointer()
                            .px_2()
                            .py_1()
                            .selected(value == current)
                            .on_click(move |_, window, cx| {
                                popover.update(cx, |p, cx| p.dismiss(window, cx));
                                let value = value.clone();
                                let _ = this.update(cx, |this, cx| {
                                    set(&mut this.live.filter, value);
                                    cx.notify();
                                });
                            })
                            .child(div().text_sm().truncate().child(name))
                    }),
                )
            })
    }
}

fn now() -> UnixSecs {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as UnixSecs)
}

fn project_name(s: &Snapshot, id: &str) -> String {
    s.projects
        .iter()
        .find(|p| p.id == id)
        .map_or_else(|| id.to_string(), |p| p.name.clone())
}

/// An agent's pill: its identity dot and name.
fn agent_pill(agent: &str, theme: &Theme) -> Div {
    h_flex()
        .gap_1()
        .items_center()
        .px_1p5()
        .py(px(1.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .size(px(6.))
                .rounded_full()
                .bg(agent_color(agent, theme)),
        )
        .child(text::agent_name(agent).to_string())
}

/// A story: a ring (its status) around an avatar, and a short label.
fn story(
    id: impl Into<ElementId>,
    avatar: AnyElement,
    label: &str,
    ring: Option<Hsla>,
    selected: bool,
    theme: &Theme,
) -> Stateful<Div> {
    v_flex()
        .id(id)
        .flex_none()
        .w(px(56.))
        .gap_1()
        .items_center()
        .cursor_pointer()
        .child(
            div()
                .size(px(48.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .border_2()
                .border_color(if selected {
                    theme.foreground
                } else {
                    theme.foreground.opacity(0.)
                })
                .child(
                    div()
                        .size(px(42.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_2()
                        .border_color(ring.unwrap_or(theme.border))
                        .child(avatar),
                ),
        )
        .child(
            div()
                .w_full()
                .text_center()
                .text_size(px(10.))
                .truncate()
                .text_color(if selected {
                    theme.foreground
                } else {
                    theme.muted_foreground
                })
                .child(label.to_string()),
        )
}

fn avatar_text(text: &str, theme: &Theme) -> AnyElement {
    div()
        .size(px(34.))
        .rounded_full()
        .bg(theme.muted)
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .text_color(theme.foreground)
        .child(text.to_string())
        .into_any_element()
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

fn divider(theme: &Theme) -> Div {
    div().w(px(1.)).h(px(16.)).mx_1().bg(theme.border)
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

fn empty(title: &str, body: &str, action: Option<AnyElement>, theme: &Theme) -> Div {
    v_flex()
        .pt(px(48.))
        .gap_2()
        .items_center()
        .text_center()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_string()),
        )
        .when(!body.is_empty(), |el| {
            el.child(
                div()
                    .max_w(px(420.))
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(body.to_string()),
            )
        })
        .children(action)
}

/// A message: who and when, then what they said; the user's (and instructions to the
/// agent) on the right.
fn bubble(author: &str, at: UnixSecs, body: &str, right: bool, theme: &Theme) -> Div {
    v_flex()
        .w_full()
        .gap_0p5()
        .when(right, |el| el.items_end())
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("{author} · {}", text::clock(at))),
        )
        .child(
            div()
                .max_w(px(420.))
                .px_2p5()
                .py_1p5()
                .rounded(px(10.))
                .text_sm()
                .bg(if right { theme.muted } else { theme.background })
                .border_1()
                .border_color(theme.border)
                .child({
                    // Markdown, so its links can be clicked: they open in Bellona's browser.
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    (author, body).hash(&mut h);
                    gpui_kit::component::text::TextView::markdown(
                        SharedString::from(format!("live-bubble-{at}-{:x}", h.finish())),
                        // Each line its own, as written.
                        posts::depath(body).replace('\n', "  \n"),
                    )
                    .selectable(true)
                    .on_link_click(|url, _, _, cx| bellona_components::links::open(url, cx))
                }),
        )
}

/// One update in a worker's thread: when, and what it said; failures in red.
fn tool_row(l: &WorkerLine, theme: &Theme) -> Div {
    let bad = matches!(
        l.kind,
        WorkerLineKind::Failed | WorkerLineKind::ChecksFailed
    );
    h_flex()
        .gap_2()
        .items_start()
        .child(
            div()
                .w(px(40.))
                .flex_none()
                .text_size(px(10.5))
                .font_family(theme.mono_font_family.clone())
                .text_color(theme.muted_foreground)
                .child(text::clock(l.at)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .line_clamp(4)
                .text_color(if bad {
                    color(Token::Bad, theme)
                } else {
                    theme.sidebar_foreground
                })
                .child(posts::depath(&text::plain(&l.text))),
        )
}
