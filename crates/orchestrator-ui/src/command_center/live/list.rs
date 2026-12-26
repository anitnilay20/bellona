//! The Live feed's posts: the list, one post's card, and the empty states.

use super::*;
use bellona_components::DesignButton as _;

impl CommandCenter {
    /// The posts, under day separators, in a centred column; or why there are none.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn live_list(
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
        if !s.plans.is_empty() {
            let mut plan_rows = v_flex().gap_1p5();
            for p in s.plans.iter().rev().take(8) {
                let status = p.status.label();
                let line_id = p.line_id.clone();
                let count = p.steps.len();
                plan_rows = plan_rows.child(
                    h_flex()
                        .id(SharedString::from(format!("live-plan-{}", p.id)))
                        .px_3()
                        .py_2()
                        .gap_2()
                        .items_center()
                        .rounded(px(10.))
                        .bg(theme.popover)
                        .cursor_pointer()
                        .hover(|st| st.bg(theme.muted.opacity(0.6)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_drawer(
                                super::super::drawer::Who::Captain,
                                Some(super::super::drawer::DrawerTab::Chat),
                                window,
                                cx,
                            );
                            if let Some(lid) = &line_id {
                                this.plans.draw(lid);
                            }
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(p.title.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(if count == 0 {
                                    status.to_string()
                                } else {
                                    format!("{count} step{} · {status}", if count == 1 { "" } else { "s" })
                                }),
                        ),
                );
            }
            column = column.child(
                v_flex()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.muted_foreground)
                            .child("Plans"),
                    )
                    .child(plan_rows),
            );
        }
        if base.is_empty() {
            column = column.child(bellona_components::motion::appear(
                empty(
                    "Nothing has happened yet",
                    &format!(
                        "Updates appear here the moment {} starts. Give the {} a task from the Command Center.",
                        crate::words::words().a_bot(),
                        crate::words::words().captain
                    ),
                    None,
                    theme,
                ),
                "live-empty",
                cx,
            ));
        } else if shown.is_empty() {
            let nothing = empty(
                "Nothing matches these filters",
                "",
                Some(
                    Button::new("live-clear")
                        .sm()
                        .label("Clear filters")
                        .cursor_pointer()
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
            );
            column = column.child(bellona_components::motion::appear(
                nothing,
                "live-nothing-matches",
                cx,
            ));
        }
        let mut day = None;
        // Posts fade in and rise when the feed shows or the filter changes, the first
        // six 40 ms apart; one that arrives live also gets an outline that fades.
        let filter_key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            format!("{:?}", self.live.filter).hash(&mut h);
            h.finish()
        };
        let initial = self
            .live
            .initial
            .borrow_mut()
            .get_or_insert_with(|| shown.iter().map(|p| p.id.clone()).collect())
            .clone();
        let accent_text = theme.ring;
        for (ix, p) in shown.iter().enumerate() {
            let d = text::local_day(p.last_at);
            if day != Some(d) {
                day = Some(d);
                column = column.child(separator(
                    if d == today { "Today" } else { "Yesterday" },
                    theme,
                ));
            }
            let card = self.live_card(s, ix, p, now, theme, cx);
            let card = if initial.contains(&p.id) || !motion::allowed(cx) {
                card.into_any_element()
            } else {
                card.with_animation(
                    SharedString::from(format!("live-new-{}", p.id)),
                    Animation::new(Duration::from_millis(2400)),
                    move |el, delta| el.border_color(accent_text.opacity(1.0 - delta)),
                )
                .into_any_element()
            };
            column = column.child(motion::arrive(
                div().w_full().child(card),
                SharedString::from(format!("live-post-{}-{filter_key}", p.id)),
                8.0,
                motion::T_ARRIVE,
                Duration::from_millis(40 * ix.min(6) as u64),
                motion::e_spring,
                cx,
            ));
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
                    .press()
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
    pub(super) fn live_card(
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
                vec![(crate::words::words().captain, false)],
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
                        .press()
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
            .rounded(px(12.))
            // No strokes: an open post sits on `s2`, a focused one gets the
            // focus ring, and hover lifts it 1 px onto `s2`.
            .bg(if open { theme.secondary } else { theme.sidebar })
            .when(focused && !open, |el| {
                el.border_2().border_color(theme.ring)
            })
            .relative()
            .cursor_pointer()
            .hover(|s| s.bg(theme.secondary).top(px(-1.)))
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
            .press()
            .on_click(cx.listener(move |this, _, window, cx| this.live_open(&post, window, cx)))
    }
}

pub(super) fn empty(title: &str, body: &str, action: Option<AnyElement>, theme: &Theme) -> Div {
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

pub(super) fn project_name(s: &Snapshot, id: &str) -> String {
    s.projects
        .iter()
        .find(|p| p.id == id)
        .map_or_else(|| id.to_string(), |p| p.name.clone())
}

/// A worker's short name: without its coordinator's prefix.
pub(super) fn worker_label(coordinator: &str, worker: &str) -> String {
    worker
        .strip_prefix(&format!("{coordinator}-"))
        .unwrap_or(worker)
        .to_string()
}
