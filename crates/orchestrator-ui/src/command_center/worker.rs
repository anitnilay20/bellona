//! The standalone window's stand-in for a worker's chat (§6F): the coordinator's workers on
//! the left, then the pieces a host places around its own chat, from
//! [`crate::worker_header`]. In Bellona the real chat sits where the placeholder is.

use std::rc::Rc;

use gpui_kit::component::{Theme, h_flex, v_flex};
use gpui_kit::*;
use orchestrator_core::model::Snapshot;

use super::{CommandCenter, quest::missing};
use crate::worker_header::{WorkerList, composer_note, thread_label, worker_header};

impl CommandCenter {
    pub(super) fn worker_view(
        &self,
        s: &Snapshot,
        coordinator: &str,
        worker: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(header) = worker_header(coordinator, worker, cx) else {
            return missing("This worker is gone.", theme);
        };
        let quest = s
            .coordinator(coordinator)
            .and_then(|c| c.workers.iter().find(|w| w.slug == worker))
            .and_then(|w| w.quest.as_deref())
            .and_then(|id| s.quest(id));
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
        h_flex()
            .size_full()
            .child(
                v_flex()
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
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(header.on_ask_coordinator(ask))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_h_0()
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
                            .child(
                                div()
                                    .pt_4()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("The app's chat with this worker continues here."),
                            ),
                    )
                    .child(composer_note(cx))
                    .child(
                        div()
                            .mx_3()
                            .mb_3()
                            .h(px(40.))
                            .px_3()
                            .flex()
                            .items_center()
                            .rounded(px(12.))
                            .border_1()
                            .border_color(theme.border)
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(format!("Message {worker}…")),
                    ),
            )
            .into_any_element()
    }
}
