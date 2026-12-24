//! The coordinator card, agents and waiting state on a quest.

use super::*;
use bellona_components::DesignButton as _;

impl CommandCenter {
    pub(super) fn coordinator_card(
        &self,
        s: &Snapshot,
        q: &Quest,
        cid: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let coordinator = s.coordinator(cid);
        let linked = coordinator
            .and_then(|c| s.project(&c.project))
            .is_some_and(|p| p.linked);
        let accent = identity(cid, theme);
        let workers: Vec<_> = coordinator
            .map(|c| {
                c.workers
                    .iter()
                    .filter(|w| w.quest.as_deref() == Some(q.id.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        let agent = coordinator.map_or(String::new(), |c| text::agent_name(&c.agent).to_string());
        let id = cid.to_string();
        let events: Vec<_> = screens::quest_columns(s, q)
            .into_iter()
            .find(|(c, _)| *c == cid)
            .map(|(_, e)| e)
            .unwrap_or_default();
        let earlier_key = (q.id.clone(), cid.to_string());
        let earlier_open = EARLIER_OPEN.with(|o| o.borrow().contains(&earlier_key));
        let earlier = events.len().saturating_sub(RECENT_EVENTS);
        // Newest first: the last three, unless "Earlier" is open.
        let shown_events: Vec<_> = if earlier_open {
            events.clone()
        } else {
            events.iter().take(RECENT_EVENTS).copied().collect()
        };
        // The column is marked by a 2 px top edge in the coordinator's colour.
        v_flex()
            .p_3()
            .gap_2()
            .rounded(px(12.))
            .bg(theme.sidebar)
            .border_t_2()
            .border_color(accent)
            .when(linked, |el| el.border_dashed())
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(CoordinatorAvatar::new(cid, px(24.)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(accent)
                                    .child(cid.to_string()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(format!(
                                        "{agent} · {} {}",
                                        workers.len(),
                                        if workers.len() == 1 {
                                            "worker"
                                        } else {
                                            "workers"
                                        }
                                    )),
                            ),
                    )
                    .when(linked, |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("other orchestrator"),
                        )
                    })
                    .when(coordinator.is_some() && !linked, |el| {
                        el.child(
                            Button::new(SharedString::from(format!("quest-open-{id}")))
                                .sm()
                                .quiet()
                                .ghost()
                                .label("Open coordinator")
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_coordinator(id.clone(), cx)
                                })),
                        )
                    }),
            )
            .when(workers.is_empty(), |el| {
                el.child(div().text_xs().text_color(theme.muted_foreground).child(
                    "Starting a worker: making its worktree, then handing it the task. \
                             Its output shows here.",
                ))
            })
            .children(workers.into_iter().map(|w| {
                let status = coordinator.map_or(w.status, |c| derive::effective_status(s, c, w));
                let lines = self
                    .quest_history
                    .get(&(cid.to_string(), w.slug.clone()))
                    .cloned()
                    .unwrap_or_default();
                let (c, slug) = (cid.to_string(), w.slug.clone());
                let scroll = SharedString::from(format!("quest-out-{cid}-{}", w.slug));
                let dot_id = SharedString::from(format!("quest-dot-{cid}-{}", w.slug));
                v_flex()
                    .gap_1p5()
                    .pt_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            // Status is a dot; its words on hover.
                            .child(
                                div()
                                    .id(dot_id)
                                    .flex_none()
                                    .size(px(7.))
                                    .rounded_full()
                                    .bg(status_dot(status, theme))
                                    .tooltip(tip(status_label(status))),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .font_family(theme.mono_font_family.clone())
                                    .child(w.slug.clone()),
                            )
                            .when_some(w.progress.clone(), |el, p| {
                                el.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(p),
                                )
                            })
                            .child(div().flex_1())
                            .child(
                                Button::new(SharedString::from(format!(
                                    "quest-chat-{cid}-{}",
                                    w.slug
                                )))
                                .sm()
                                .label("Open chat")
                                .cursor_pointer()
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_worker(c.clone(), slug.clone(), cx)
                                    },
                                )),
                            ),
                    )
                    .child(
                        v_flex()
                            .id(scroll)
                            .max_h(px(280.))
                            .overflow_y_scroll()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .bg(theme.secondary.opacity(0.5))
                            .when(lines.is_empty(), |el| {
                                el.child(div().text_xs().text_color(theme.muted_foreground).child(
                                    if status == WorkerStatus::Queued {
                                        "Starting: making its worktree…"
                                    } else {
                                        "No output yet."
                                    },
                                ))
                            })
                            .children(
                                lines
                                    .iter()
                                    .map(|line| super::super::worker::history_line(line, theme)),
                            ),
                    )
            }))
            .when(!events.is_empty(), |el| {
                let toggle_id = SharedString::from(format!("quest-earlier-{cid}"));
                el.child(
                    v_flex()
                        .gap_1()
                        .pt_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Events"),
                        )
                        .child(event_list(s, &shown_events, theme))
                        .when(earlier > 0, |el| {
                            el.child(
                                h_flex().child(
                                    Button::new(toggle_id)
                                        .sm()
                                        .quiet()
                                        .ghost()
                                        .label(if earlier_open {
                                            "Show only the latest".to_string()
                                        } else {
                                            format!(
                                                "Earlier · {earlier} {}",
                                                if earlier == 1 { "event" } else { "events" }
                                            )
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            EARLIER_OPEN.with(|o| {
                                                let mut o = o.borrow_mut();
                                                if !o.remove(&earlier_key) {
                                                    o.insert(earlier_key.clone());
                                                }
                                            });
                                            cx.notify();
                                        })),
                                ),
                            )
                        }),
                )
            })
    }

    /// One card per coordinator on the quest, each worker in it with what its agent is
    /// writing, live. Nothing yet: why not.
    pub(super) fn quest_agents(
        &self,
        s: &Snapshot,
        q: &Quest,
        now: UnixSecs,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let mut coordinators: Vec<String> = q.coordinators.clone();
        for (c, w) in s.workers() {
            if w.quest.as_deref() == Some(q.id.as_str()) && !coordinators.contains(&c.id) {
                coordinators.push(c.id.clone());
            }
        }
        if coordinators.is_empty() {
            let why = if screens::quest_need(s, q, now).is_some() {
                "No agent is on this yet: it starts when you answer above."
            } else if q.stage <= Stage::Planning {
                "No agent is on this yet. The orchestrator is still picking a coordinator."
            } else {
                "No agent worked on this."
            };
            return vec![
                div()
                    .p_3()
                    .rounded(px(12.))
                    .bg(theme.sidebar)
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(why),
            ];
        }
        coordinators
            .iter()
            .map(|cid| self.coordinator_card(s, q, cid, theme, cx))
            .collect()
    }

    /// What blocks the quest on the user, with its choices as buttons: picking one answers
    /// it here.
    pub(super) fn quest_waiting(
        &self,
        s: &Snapshot,
        q: &Quest,
        now: UnixSecs,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let need = screens::quest_need(s, q, now)?;
        let id = need.id.clone();
        Some(
            v_flex()
                .p_3()
                .gap_2()
                .rounded(px(12.))
                .bg(theme.sidebar)
                .child(
                    h_flex().gap_2().items_center().child(
                        // Why it waits on you: on hover.
                        pill("Waiting for you", Token::Warn, theme)
                            .id("quest-waiting")
                            .when_some(need.why.text.clone(), |el, why| el.tooltip(tip(why))),
                    ),
                )
                .child(div().text_sm().child(need.question.clone()))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .children(need.options.iter().enumerate().map(|(i, option)| {
                            let id = id.clone();
                            Button::new(SharedString::from(format!("quest-need-{i}")))
                                .sm()
                                .max_w_full()
                                .min_w_0()
                                .tooltip(option.clone())
                                .map(|b| {
                                    if i == need.recommended {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    }
                                })
                                .label(option.clone())
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.copy_instead(&id, i, cx) {
                                        return;
                                    }
                                    let answer = NeedAnswer {
                                        option: Some(i),
                                        text: None,
                                        by: Actor::user(),
                                        at: Self::store(cx).map_or(0, |s| s.now()),
                                    };
                                    if this.run(cx, |rt| rt.answer(&id, answer, false)) {
                                        this.show_toast("Sent", cx);
                                    }
                                }))
                        }))
                        .child({
                            let id = id.clone();
                            Button::new("quest-need-reply")
                                .sm()
                                .quiet()
                                .ghost()
                                .label("Reply in the Inbox…")
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_inbox_at(Some(&id), cx);
                                    window.focus(&this.needs_focus, cx);
                                }))
                        }),
                ),
        )
    }
}
