//! The Worker view (§6F). The host's chat stays as it is; it places these around it:
//!
//! - [`worker_header`] above the thread (40 px, path, worktree, status, model, context,
//!   Ask coordinator);
//! - [`thread_label`] on the first message (`from billing coordinator · 09:31`);
//! - [`WorkerQuestion`] for a question the worker asked its coordinator;
//! - [`composer_note`] above the composer;
//! - [`WorkerList`] at the top of its sidebar (the coordinator's workers).
//!
//! Each reads the installed [`Store`].

use bellona_components::Pressable;
use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{derive, model::UnixSecs, text};

use crate::components::{WorkerHeader, color, identity, theme};
use crate::store::Store;

/// The header for `worker` under `coordinator`, or `None` if the store doesn't know it.
/// Wire Ask coordinator with [`WorkerHeader::on_ask_coordinator`].
pub fn worker_header(coordinator: &str, worker: &str, cx: &App) -> Option<WorkerHeader> {
    let store = Store::global(cx)?;
    let s = store.read();
    let c = s.coordinator(coordinator)?;
    let w = c.workers.iter().find(|w| w.slug == worker)?;
    Some(WorkerHeader::new(&s, c, w))
}

/// `from billing coordinator · 09:31`, above the worker's first message.
pub fn thread_label(coordinator: &str, at: UnixSecs, cx: &App) -> Div {
    let theme = theme(cx);
    h_flex()
        .gap_1()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child("from")
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(identity(coordinator, &theme))
                .child(coordinator.to_string()),
        )
        .child(format!(
            "{} · {}",
            crate::words::words().mate,
            text::clock(at)
        ))
}

/// The note above the composer when the user writes to a worker directly.
pub fn composer_note(cx: &App) -> Div {
    let theme = theme(cx);
    div()
        .px_3()
        .py_1()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(format!(
            "You are stepping in below the {}; it will see this message too.",
            crate::words::words().mate
        ))
}

/// A question the worker asked its coordinator, in the thread: bordered `info`, with
/// `asked the web coordinator · not sent to you`, the answer and how long it took.
#[derive(IntoElement)]
pub struct WorkerQuestion {
    coordinator: String,
    question: String,
    answer: Option<String>,
    answered_in_secs: Option<i64>,
}

impl WorkerQuestion {
    pub fn new(coordinator: impl Into<String>, question: impl Into<String>) -> Self {
        Self {
            coordinator: coordinator.into(),
            question: question.into(),
            answer: None,
            answered_in_secs: None,
        }
    }

    pub fn answer(mut self, answer: impl Into<String>, in_secs: i64) -> Self {
        self.answer = Some(answer.into());
        self.answered_in_secs = Some(in_secs);
        self
    }
}

impl RenderOnce for WorkerQuestion {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        let info = color(derive::Token::Info, &theme);
        v_flex()
            .gap_1()
            .p_3()
            .rounded(px(12.))
            .border_1()
            .border_color(info.opacity(0.6))
            .bg(info.opacity(0.06))
            .child(div().text_xs().text_color(info).child(format!(
                "asked the {} {} · not sent to you",
                self.coordinator,
                crate::words::words().mate
            )))
            .child(div().text_sm().child(self.question))
            .when_some(self.answer, |el, answer| {
                el.child(
                    div()
                        .text_sm()
                        .pl_2()
                        .border_l_2()
                        .border_color(theme.border)
                        .child(answer),
                )
            })
            .when_some(self.answered_in_secs, |el, secs| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(if secs < 60 {
                            format!("answered in {secs} s")
                        } else {
                            format!("answered in {}", text::minutes(secs))
                        }),
                )
            })
    }
}

/// Called with the picked worker's slug.
pub type SelectHandler = Rc<dyn Fn(&str, &mut Window, &mut App)>;

/// A coordinator's workers with a status dot each; the selected one highlighted.
#[derive(IntoElement)]
pub struct WorkerList {
    coordinator: String,
    selected: Option<String>,
    on_select: Option<SelectHandler>,
}

impl WorkerList {
    pub fn new(coordinator: impl Into<String>) -> Self {
        Self {
            coordinator: coordinator.into(),
            selected: None,
            on_select: None,
        }
    }

    pub fn selected(mut self, worker: impl Into<String>) -> Self {
        self.selected = Some(worker.into());
        self
    }

    pub fn on_select(mut self, f: impl Fn(&str, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for WorkerList {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        let rows: Vec<(String, derive::UnitStyle, String)> = Store::global(cx)
            .and_then(|store| {
                let s = store.read();
                let c = s.coordinator(&self.coordinator)?;
                Some(
                    c.workers
                        .iter()
                        .map(|w| {
                            let status = derive::effective_status(&s, c, w);
                            (
                                w.slug.clone(),
                                derive::unit_style(status),
                                status.label().to_string(),
                            )
                        })
                        .collect(),
                )
            })
            .unwrap_or_default();
        v_flex()
            .gap(px(2.))
            .child(
                div()
                    .px_2()
                    .pb_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "{}'s {}",
                        self.coordinator,
                        crate::words::words().bots()
                    )),
            )
            .children(rows.into_iter().map(|(slug, style, status)| {
                let selected = self.selected.as_deref() == Some(slug.as_str());
                let f = self.on_select.clone();
                let target = slug.clone();
                h_flex()
                    .id(SharedString::from(format!("worker-list-{slug}")))
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .items_center()
                    .text_sm()
                    .when(selected, |el| el.bg(theme.sidebar_accent))
                    .when_some(f, |el, f| {
                        el.pressable().on_click(move |_, w, cx| f(&target, w, cx))
                    })
                    .child(
                        div()
                            .flex_none()
                            .size(px(8.))
                            .rounded(px(2.))
                            .bg(color(style.fill, &theme))
                            .when_some(style.ring, |el, ring| {
                                el.border_1().border_color(color(ring, &theme))
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(theme.mono_font_family.clone())
                            .text_xs()
                            .child(slug),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(status),
                    )
            }))
    }
}
