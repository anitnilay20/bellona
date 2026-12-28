//! Managing past conversations from the sidebar: searching them (titles and messages),
//! renaming, forking (a copy to take another way) and moving them to the Trash.

use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;
use bellona_components::Pressable;
use std::time::{Duration, SystemTime};

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::chat_view::ChatView;
use crate::chat_core::history::{self, SessionSummary};
use crate::chat_core::transcript::{NoticeKind, Transcript};

impl ChatView {
    /// The sidebar's search box, made on first use.
    pub(crate) fn session_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(input) = &self.session_search {
            return input.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search conversations"));
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, _, cx| {
            if let InputEvent::Change = event {
                let query = input.read(cx).value().to_string();
                this.search_sessions(query, cx);
            }
        })
        .detach();
        self.session_search = Some(input.clone());
        input
    }

    /// Filters the sidebar (after a short pause in typing; message search reads files).
    fn search_sessions(&mut self, query: String, cx: &mut Context<Self>) {
        if query.trim().is_empty() {
            self.session_filter = None;
            self._search_task = None;
            cx.notify();
            return;
        }
        let sessions = self.sessions.clone();
        self._search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let found = cx
                .background_spawn(async move { history::search_sessions(&sessions, &query) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.session_filter = Some(found);
                cx.notify();
            });
        }));
    }

    /// The sessions the sidebar shows, in order.
    fn shown_sessions(&self) -> Vec<SessionSummary> {
        match &self.session_filter {
            None => self.sessions.clone(),
            Some(ids) => ids
                .iter()
                .filter_map(|id| self.sessions.iter().find(|s| &s.id == id).cloned())
                .collect(),
        }
    }

    /// Shows a box in place of the session's title.
    pub fn start_rename(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.iter().find(|s| s.id == id).cloned() else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(session.title.clone()));
        cx.subscribe_in(
            &input,
            window,
            move |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    let title = input.read(cx).value().trim().to_string();
                    this.finish_rename(Some(title), window, cx);
                }
                InputEvent::Blur => this.finish_rename(None, window, cx),
                _ => {}
            },
        )
        .detach();
        input.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        self.renaming = Some((id, input));
        cx.notify();
    }

    /// Saves the new title (`None` or empty: leaves it).
    fn finish_rename(
        &mut self,
        title: Option<String>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((id, _)) = self.renaming.take() else {
            return;
        };
        if let Some(title) = title.filter(|t| !t.is_empty())
            && let Some(session) = self.sessions.iter_mut().find(|s| s.id == id)
        {
            match history::rename_session(session, &title) {
                Ok(()) => {
                    session.title = title;
                    cx.emit(super::ChatEvent::TitleChanged);
                }
                Err(e) => {
                    self.transcript.push_notice(
                        NoticeKind::Error,
                        format!("Couldn't rename the conversation: {e}"),
                    );
                    self.sync_scroller(cx);
                }
            }
        }
        cx.notify();
    }

    /// A copy of a conversation to take another way: the same messages, a new session
    /// (`--fork-session`), the original left as it was.
    pub fn fork_session(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.project_dir().map(|d| d.join(format!("{id}.jsonl")));
        cx.spawn_in(window, async move |this, cx| {
            let events = match path {
                Some(path) => cx
                    .background_spawn(async move { history::load_events(&path) })
                    .await
                    .unwrap_or_default(),
                None => Vec::new(),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.open_fork(id, events, window, cx);
            });
        })
        .detach();
    }

    fn open_fork(
        &mut self,
        id: String,
        events: Vec<crate::chat_core::Event>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_chat(window, cx);
        self.transcript = Transcript::from_history(events);
        self.mark_reported();
        self.transcript.push_notice(
            NoticeKind::Info,
            "Forked: a copy of that conversation. Changes here don't touch the original.",
        );
        let count = self.transcript.entries().len();
        self.scroller.update(cx, |s, cx| {
            s.reset(count, cx);
            s.scroll_to_end(cx);
        });
        self.fork_next = true;
        self.start(Some(id), cx);
        self.refresh_changes(cx);
        cx.emit(super::ChatEvent::TitleChanged);
        cx.notify();
    }

    /// Moves a conversation to the Trash, after asking.
    pub fn trash_session(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.iter().find(|s| s.id == id).cloned() else {
            return;
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Move “{}” to the Trash?", session.title),
            Some("Its transcript file goes to the Trash; you can put it back from there."),
            &["Move to Trash", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(e) = history::trash_session(&session) {
                    this.transcript.push_notice(
                        NoticeKind::Error,
                        format!("Couldn't move the conversation to the Trash: {e}"),
                    );
                    this.sync_scroller(cx);
                    return;
                }
                this.sessions.retain(|s| s.id != session.id);
                if let Some(f) = &mut this.session_filter {
                    f.retain(|s| s != &session.id);
                }
                if this.session_id.as_deref() == Some(&session.id) {
                    this.new_chat(window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn render_sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let now = SystemTime::now();
        let search = self.session_search(window, cx);
        let sessions = self.shown_sessions();
        let mut list = v_flex()
            .id("sessions")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_2()
            .gap_0p5();
        if sessions.is_empty() {
            let note = match (&self.environment, &self.session_filter) {
                (_, Some(_)) => "No conversations match.".to_string(),
                (crate::chat_core::Environment::Ssh { host }, _) => {
                    format!("Past conversations on {host} aren't listed here.")
                }
                _ => "No conversations in this folder yet.".to_string(),
            };
            list = list.child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(note),
            );
        }
        let weak = cx.entity().downgrade();
        for (i, session) in sessions.into_iter().enumerate() {
            let active = self.session_id.as_deref() == Some(&session.id);
            let age = now
                .duration_since(session.modified)
                .map(|d| super::render::ago(d.as_secs()))
                .unwrap_or_default();
            let id = session.id.clone();
            let group: SharedString = format!("session-{i}").into();
            let renaming = self
                .renaming
                .as_ref()
                .filter(|(r, _)| r == &session.id)
                .map(|(_, input)| input.clone());
            let title: AnyElement = match renaming {
                Some(input) => Input::new(&input).field_sm().small().into_any_element(),
                None => div()
                    .text_sm()
                    .truncate()
                    .child(session.title.clone())
                    .into_any_element(),
            };
            let menu = {
                let (w, id) = (weak.clone(), session.id.clone());
                Popover::new(("session-actions-popover", i))
                    .p(px(6.0))
                    .anchor(Anchor::TopRight)
                    .trigger(
                        Button::new(("session-actions", i))
                            .icon_sm()
                            .dim()
                            .ghost()
                            .icon(Lucide::Ellipsis)
                            .cursor_pointer()
                            .tooltip("Rename, fork or delete"),
                    )
                    .content(bellona_components::motion::menu_content(
                        "session-actions-popover-in",
                        false,
                        move |_, _window, cx| {
                            let t = cx.theme();
                            let pop_state = cx.entity().clone();
                            let (w1, i1, s1) = (w.clone(), id.clone(), pop_state.clone());
                            let (w2, i2, s2) = (w.clone(), id.clone(), pop_state.clone());
                            let (w3, i3, s3) = (w.clone(), id.clone(), pop_state.clone());
                            v_flex()
                                .min_w(px(180.0))
                                .gap(px(2.0))
                                .child(
                                    ListItem::new("sess-rename")
                                        .w_full()
                                        .px(px(10.0))
                                        .py(px(8.0))
                                        .rounded(bellona_components::radius::CONTROL)
                                        .cursor_pointer()
                                        .on_click(move |_, window, cx| {
                                            s1.update(cx, |s, cx| s.dismiss(window, cx));
                                            let _ = w1.update(cx, |this, cx| {
                                                this.start_rename(i1.clone(), window, cx)
                                            });
                                        })
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    Icon::new(Lucide::Pencil)
                                                        .size(px(13.0))
                                                        .text_color(t.muted_foreground),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(13.))
                                                        .text_color(t.foreground)
                                                        .child("Rename"),
                                                ),
                                        ),
                                )
                                .child(
                                    ListItem::new("sess-fork")
                                        .w_full()
                                        .px(px(10.0))
                                        .py(px(8.0))
                                        .rounded(bellona_components::radius::CONTROL)
                                        .cursor_pointer()
                                        .on_click(move |_, window, cx| {
                                            s2.update(cx, |s, cx| s.dismiss(window, cx));
                                            let _ = w2.update(cx, |this, cx| {
                                                this.fork_session(i2.clone(), window, cx)
                                            });
                                        })
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    Icon::new(Lucide::GitFork)
                                                        .size(px(13.0))
                                                        .text_color(t.muted_foreground),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(13.))
                                                        .text_color(t.foreground)
                                                        .child("Fork"),
                                                ),
                                        ),
                                )
                                .child(div().my(px(4.0)).h(px(1.0)).w_full().bg(t.border))
                                .child(
                                    ListItem::new("sess-trash")
                                        .w_full()
                                        .px(px(10.0))
                                        .py(px(8.0))
                                        .rounded(bellona_components::radius::CONTROL)
                                        .cursor_pointer()
                                        .on_click(move |_, window, cx| {
                                            s3.update(cx, |s, cx| s.dismiss(window, cx));
                                            let _ = w3.update(cx, |this, cx| {
                                                this.trash_session(i3.clone(), window, cx)
                                            });
                                        })
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    Icon::new(Lucide::Trash)
                                                        .size(px(13.0))
                                                        .text_color(t.muted_foreground),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(13.))
                                                        .text_color(t.foreground)
                                                        .child("Move to Trash"),
                                                ),
                                        ),
                                )
                                .into_any_element()
                        },
                    ))
            };
            list = list.child(
                h_flex()
                    .id(("session", i))
                    .test_support()
                    .aria_label(SharedString::from(session.title.clone()))
                    .group(group.clone())
                    .pl_2()
                    .pr_1()
                    .py_1()
                    .gap_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(active, |el| {
                        el.bg(theme.sidebar_accent)
                            .text_color(theme.sidebar_accent_foreground)
                    })
                    .when(!active, |el| {
                        el.hover(|s| s.bg(theme.sidebar_accent.opacity(0.6)))
                    })
                    .child(
                        v_flex().flex_1().min_w_0().child(title).child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(age),
                        ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .opacity(0.)
                            .group_hover(group, |s| s.opacity(1.))
                            .child(menu),
                    )
                    .press()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_session(id.clone(), window, cx)
                    })),
            );
        }
        v_flex()
            .w(px(260.))
            .flex_none()
            .h_full()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.muted_foreground)
                            .child("CONVERSATIONS"),
                    )
                    .child(
                        bellona_components::IconButton::new(
                            "sidebar-new",
                            IconName::Plus,
                            format!("New chat ({})", super::render::cmd("N")),
                        )
                        .icon_size(px(14.))
                        .on_click(cx.listener(|this, _, window, cx| this.new_chat(window, cx))),
                    ),
            )
            .child(
                div().px_2().pb_2().child(
                    Input::new(&search)
                        .field_sm()
                        .small()
                        .cleanable(true)
                        .prefix(
                            div()
                                .size_3p5()
                                .text_color(theme.muted_foreground)
                                .child(Lucide::Search),
                        ),
                ),
            )
            .child(list)
            .into_any_element()
    }
}
