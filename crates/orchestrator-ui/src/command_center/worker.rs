//! A worker's screen (§6F): the coordinator's workers on the left, then its header and
//! the host's chat for it, with its brief and what it last reported beside the chat.
//! Without a chat from the host: its brief, what it last reported and its history from
//! the runtime (what it wrote and reported, and what happened to it), and a composer
//! that writes to it.

use std::rc::Rc;

use gpui_kit::component::{Theme, h_flex, input::Input, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Token},
    model::{Snapshot, UnixSecs, WorkerLine, WorkerLineKind},
    screens, text,
};

use super::{CommandCenter, quest::missing};
use crate::components::{color, pill};
use crate::worker_header::{WorkerList, thread_label, worker_header};

impl CommandCenter {
    pub(super) fn worker_view(
        &self,
        s: &Snapshot,
        coordinator: &str,
        worker: &str,
        now: UnixSecs,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(header) = worker_header(coordinator, worker, cx) else {
            return missing(
                format!("This {} is gone.", crate::words::words().bot),
                theme,
            );
        };
        let found = s
            .coordinator(coordinator)
            .and_then(|c| c.workers.iter().find(|w| w.slug == worker));
        let quest = found
            .and_then(|w| w.quest.as_deref())
            .and_then(|id| s.quest(id));
        // What it last reported: its progress line and its checks.
        let report = found
            .filter(|w| w.progress.is_some() || w.checks.is_some())
            .map(|w| {
                v_flex()
                    .max_w(px(560.))
                    .gap_1p5()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme.border)
                    .text_sm()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("Latest from this {}", crate::words::words().bot))
                            .when_some(w.last_activity_at, |el, at| {
                                el.child(screens::ago(at, now))
                            }),
                    )
                    .when_some(w.progress.clone(), |el, progress| el.child(progress))
                    .when_some(w.checks.as_ref(), |el, checks| {
                        let (label, tone) = derive::checks_pill(checks);
                        el.child(
                            h_flex()
                                .gap_2()
                                .items_start()
                                .child(pill(label, tone, theme))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(checks.summary.clone()),
                                ),
                        )
                    })
            });
        let started = quest
            .and_then(|q| q.events.iter().map(|e| e.at).min())
            .unwrap_or_default();
        let brief = quest.map_or(String::new(), |q| format!("Your part of “{}”.", q.title));
        let this = cx.entity().downgrade();
        let ask = {
            let this = this.clone();
            let coordinator = coordinator.to_string();
            Rc::new(move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    this.open_coordinator(coordinator.clone(), cx)
                });
            })
        };
        let select = {
            let coordinator = coordinator.to_string();
            move |slug: &str, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    this.screens.pop();
                    this.open_worker(coordinator.clone(), slug.to_string(), cx);
                });
            }
        };
        let list = v_flex()
            .w(px(240.))
            .h_full()
            .flex_none()
            .p_2()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(
                WorkerList::new(coordinator)
                    .selected(worker)
                    .on_select(select),
            );
        if let Some(chat) = self.chat_for(coordinator, worker) {
            // Its chat, with what it's for and its latest report beside.
            let about = v_flex()
                .id("worker-about")
                .w(px(300.))
                .h_full()
                .flex_none()
                .overflow_y_scroll()
                .p_3()
                .gap_2()
                .border_l_1()
                .border_color(theme.border)
                .child(thread_label(coordinator, started, cx))
                .when(!brief.is_empty(), |el| {
                    el.child(
                        div()
                            .p_3()
                            .rounded(px(12.))
                            .bg(theme.muted)
                            .text_sm()
                            .child(brief.clone()),
                    )
                })
                .children(report.map(|r| r.max_w_full()))
                .when(
                    found.is_some_and(|w| w.progress.is_none() && w.checks.is_none()),
                    |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("It hasn't reported progress or checks yet."),
                        )
                    },
                );
            return h_flex()
                .size_full()
                .child(list)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(header.on_ask_coordinator(ask))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_h_0()
                                .child(div().flex_1().min_w_0().h_full().child(chat))
                                .child(about),
                        ),
                )
                .into_any_element();
        }
        h_flex()
            .size_full()
            .child(list)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(header.on_ask_coordinator(ask))
                    .child(
                        v_flex()
                            .id("worker-thread")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p_4()
                            .gap_2()
                            .child(thread_label(coordinator, started, cx))
                            .child(
                                div()
                                    .max_w(px(560.))
                                    .p_3()
                                    .rounded(px(12.))
                                    .bg(theme.muted)
                                    .text_sm()
                                    .child(brief),
                            )
                            .children(report)
                            .child(
                                div()
                                    .pt_4()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("History, newest first"),
                            )
                            .when(self.worker_history.is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_sm()
                                        .text_color(theme.muted_foreground)
                                        .child("Nothing from this worker yet."),
                                )
                            })
                            .children(
                                self.worker_history
                                    .iter()
                                    .rev()
                                    .map(|line| history_line(line, theme)),
                            ),
                    )
                    .when_some(self.error.clone(), |el, error| {
                        el.child(
                            div()
                                .mx_3()
                                .mb_1()
                                .text_xs()
                                .text_color(color(Token::Bad, theme))
                                .child(error),
                        )
                    })
                    .child(
                        v_flex()
                            .mx_3()
                            .mb_3()
                            .px_3()
                            .py_2()
                            .gap_1()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(theme.input)
                            .child(
                                Input::new(&self.worker_input)
                                    .appearance(false)
                                    .aria_label(format!("Message {worker}")),
                            )
                            .child(div().text_xs().text_color(theme.muted_foreground).child(
                                "A running worker gets it when its turn ends; a \
                                         finished one picks up again in its worktree.",
                            )),
                    ),
            )
            .into_any_element()
    }
}

/// A history line's tag (label and tone), and whether its text is muted.
pub(super) fn line_tag(kind: WorkerLineKind) -> (Option<(&'static str, Token)>, bool) {
    match kind {
        WorkerLineKind::Output => (None, false),
        WorkerLineKind::Progress => (Some(("Progress", Token::Info)), false),
        WorkerLineKind::ChecksPassed => (Some(("Checks passed", Token::Ok)), false),
        WorkerLineKind::ChecksFailed => (Some(("Checks failed", Token::Bad)), false),
        WorkerLineKind::Answer => (Some(("You answered", Token::Warn)), false),
        WorkerLineKind::User => (Some(("You", Token::Foreground)), false),
        WorkerLineKind::Failed => (Some(("Failed", Token::Bad)), false),
        WorkerLineKind::Started | WorkerLineKind::Finished | WorkerLineKind::Note => (None, true),
    }
}

/// One entry of a worker's history: when, and what it was.
pub(super) fn history_line(line: &WorkerLine, theme: &Theme) -> Div {
    let (tag, muted) = line_tag(line.kind);
    let tag = tag.map(|(label, tone)| pill(label, tone, theme));
    h_flex()
        .max_w(px(720.))
        .gap_2()
        .items_start()
        .text_sm()
        .child(
            div()
                .w(px(44.))
                .flex_none()
                .pt(px(2.))
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text::clock(line.at)),
        )
        .children(tag)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .when(muted, |el| el.text_color(theme.muted_foreground))
                .child(markdown_line(line)),
        )
}

/// What an agent wrote, as markdown (its directives read as their titles).
fn markdown_line(line: &WorkerLine) -> AnyElement {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    line.text.hash(&mut h);
    let id = SharedString::from(format!("worker-line-{}-{:x}", line.at, h.finish()));
    gpui_kit::component::text::TextView::markdown(
        id,
        orchestrator_core::text::agent_line(&line.text),
    )
    .selectable(true)
    .on_link_click(|url, _, _, cx| bellona_components::links::open(url, cx))
    .into_any_element()
}
