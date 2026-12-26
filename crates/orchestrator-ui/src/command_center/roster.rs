//! The coordinator roster (§5.4): a 3-column grid of coordinator cards.

use bellona_components::Pressable;
use gpui_kit::component::{Theme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Token},
    model::{Coordinator, Snapshot, UnixSecs, WorkerStatus},
    text,
};

use super::{CommandCenter, map::stat_bars};
use crate::components::{
    CoordinatorAvatar, Gates, agent_color, bar, color, identity, mono_chip, pill, tip, units,
};

impl CommandCenter {
    pub(super) fn roster_view(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut coordinators: Vec<&Coordinator> = s.coordinators.iter().collect();
        coordinators.sort_by(|a, b| a.project.cmp(&b.project).then(a.id.cmp(&b.id)));
        let cards: Vec<AnyElement> = coordinators
            .into_iter()
            .map(|c| {
                self.roster_card(s, c, now, gates, theme, cx)
                    .into_any_element()
            })
            .collect();
        let mut rows = Vec::new();
        let mut cards = cards.into_iter().peekable();
        while cards.peek().is_some() {
            let row: Vec<AnyElement> = cards.by_ref().take(3).collect();
            let missing = 3 - row.len();
            rows.push(
                h_flex()
                    .gap(px(10.))
                    .items_start()
                    .children(
                        row.into_iter()
                            .map(|card| div().flex_1().min_w_0().child(card)),
                    )
                    .children((0..missing).map(|_| div().flex_1())),
            );
        }
        v_flex()
            .id("roster")
            .flex_1()
            .min_w_0()
            .h_full()
            .p_3()
            .gap(px(10.))
            .overflow_y_scroll()
            .children(rows)
    }

    fn roster_card(
        &self,
        s: &Snapshot,
        c: &Coordinator,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let project = s
            .project(&c.project)
            .map_or(c.project.clone(), |p| p.name.clone());
        let emote = derive::emote(s, c, now);
        let quests = derive::active_quests(s, c);
        let running = c
            .workers
            .iter()
            .filter(|w| derive::effective_status(s, c, w) == WorkerStatus::Running)
            .count();
        let hovered = self.roster_hover.as_deref() == Some(c.id.as_str());
        let show_stats = gates.stats && (hovered || gates.detailed);
        let blocking = derive::blocking(s, c, now);
        let id = c.id.clone();
        let hover_id = c.id.clone();
        v_flex()
            .id(SharedString::from(format!("roster-{}", c.id)))
            .p(px(10.))
            .gap_2()
            .rounded(px(13.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                let next = hovered.then(|| hover_id.clone());
                if this.roster_hover != next {
                    this.roster_hover = next;
                    cx.notify();
                }
            }))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(CoordinatorAvatar::new(c.id.clone(), px(26.)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(identity(&c.id, theme))
                                    .child(
                                        orchestrator_core::coordinators::display_name(c)
                                            .to_string(),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(format!(
                                        "{project} › {}",
                                        orchestrator_core::coordinators::area(c)
                                    )),
                            ),
                    )
                    .when(gates.levels, |el| {
                        el.child(
                            div()
                                .id(SharedString::from(format!("roster-level-{}", c.id)))
                                .tooltip(tip(text::XP_DEFINITION))
                                .child(pill(text::level_text(c), Token::MutedForeground, theme)),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("roster-emote-{}", c.id)))
                            .tooltip(tip(text::emote_label(emote)))
                            .child(if gates.glyphs {
                                pill(
                                    emote.glyph(),
                                    emote.fill().unwrap_or(Token::MutedForeground),
                                    theme,
                                )
                            } else {
                                div().size(px(8.)).rounded_full().bg(color(
                                    emote.fill().unwrap_or(Token::MutedForeground),
                                    theme,
                                ))
                            }),
                    ),
            )
            .when(gates.levels, |el| {
                el.child(bar(c.xp_pct, px(140.), theme.sidebar_foreground, theme))
            })
            .child(
                v_flex()
                    .gap_1()
                    .when(quests.is_empty(), |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("No active quest · idle"),
                        )
                    })
                    .children(quests.iter().map(|q| {
                        let (label, tone) = derive::quest_side_pill(q)
                            .unwrap_or((q.stage.label(), Token::MutedForeground));
                        h_flex()
                            .gap_2()
                            .items_center()
                            .text_xs()
                            .child(div().flex_1().min_w_0().truncate().child(q.title.clone()))
                            .child(pill(label, tone, theme))
                    })),
            )
            .child(
                h_flex().gap_2().items_center().child(units(s, c)).child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!(
                            "{} · {running} running",
                            crate::words::words().n_bots(c.workers.len())
                        )),
                ),
            )
            .when_some(blocking, |el, (tone, line)| {
                let glyph = if tone == Token::Bad { "⚠" } else { "!" };
                el.child(
                    h_flex()
                        .id(SharedString::from(format!("roster-blocking-{}", c.id)))
                        .gap_1()
                        .items_center()
                        .text_xs()
                        .text_color(color(tone, theme))
                        .when(tone == Token::Warn, |el| {
                            el.press().hover(|s| s.opacity(0.8)).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let need = Self::store(cx).and_then(|store| {
                                        derive::open_needs(&store.read(), store.now())
                                            .into_iter()
                                            .find(|n| n.coordinator == id)
                                            .map(|n| n.id.clone())
                                    });
                                    this.open_inbox_at(need.as_deref(), cx);
                                },
                            ))
                        })
                        .child(div().font_weight(FontWeight::BOLD).child(glyph))
                        .child(div().truncate().child(line)),
                )
            })
            .when(show_stats, |el| {
                el.child(stat_bars(derive::stats(s, c), theme))
            })
            .when(gates.detailed, |el| {
                el.child(v_flex().gap_1().children(c.workers.iter().map(|w| {
                    let status = derive::effective_status(s, c, w);
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_xs()
                        .child(mono_chip(w.slug.clone(), theme))
                        .child(
                            div()
                                .size(px(6.))
                                .rounded_full()
                                .bg(agent_color(&w.agent, theme)),
                        )
                        .child(text::agent_name(&w.agent).to_string())
                        .child(div().flex_1())
                        .child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(status.label()),
                        )
                })))
            })
    }
}
