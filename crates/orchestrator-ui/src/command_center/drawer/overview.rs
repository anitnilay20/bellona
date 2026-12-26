//! The drawer's Overview tab (§5.3): four tiles and what's going on, for the Captain, a
//! Mate or a Bot. A tile with nothing to show is left out rather than filled in.

use bellona_components::DesignButton as _;
use bellona_components::Pressable as _;
use gpui_kit::component::{
    Theme,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Token},
    model::{Coordinator, Snapshot, Stage, UnixSecs, Worker, WorkerLineKind, WorkerStatus},
    text,
};

use super::{CommandCenter, DrawerTab, Who};
use crate::components::{Gates, agent_color, bar, color, mono_chip, tip};

/// A tile: its label over its value, and an optional bar under it.
fn tile(
    label: &str,
    value: impl Into<SharedString>,
    under: Option<AnyElement>,
    theme: &Theme,
) -> Div {
    v_flex()
        .w(px(216.))
        .p_2p5()
        .gap_1()
        .rounded(px(12.))
        .bg(theme.popover)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .child(label.to_string()),
        )
        .child(div().text_sm().truncate().child(value.into()))
        .children(under)
}

fn tiles(items: Vec<Div>) -> Div {
    div().flex().flex_wrap().gap_2().children(items)
}

fn section(label: &str, theme: &Theme) -> Div {
    div()
        .pt_2()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.muted_foreground)
        .child(label.to_string())
}

impl CommandCenter {
    pub(super) fn drawer_overview(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        gates: Gates,
        who: &Who,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = match who {
            Who::Captain => self.captain_overview(s, now, theme, cx),
            Who::Mate(id) => match s.coordinator(id) {
                Some(c) => self.mate_overview(s, now, c, gates, theme, cx),
                None => div(),
            },
            Who::Bot { mate, bot } => match s
                .coordinator(mate)
                .and_then(|c| c.workers.iter().find(|w| &w.slug == bot).map(|w| (c, w)))
            {
                Some((c, w)) => self.bot_overview(s, c, w, theme, cx),
                None => div(),
            },
        };
        div()
            .id("drawer-overview")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(body.px_3().pb_3().pt_1().gap_2())
            .into_any_element()
    }

    /// Status, quests in flight, Mates, spend today; what's happening right now; the
    /// project rules.
    fn captain_overview(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let w = crate::words::words();
        let in_flight: Vec<_> = s
            .quests
            .iter()
            .filter(|q| q.stage > Stage::Intake && !q.stage.is_done())
            .collect();
        let (state, _) = super::super::chrome::orchestrator_state(s);
        let state = match state {
            "thinking…" => "routing",
            other => other,
        };
        let mut items = vec![
            tile("Status", state, None, theme),
            tile("Quests in flight", in_flight.len().to_string(), None, theme),
            tile(
                &capitalized(&w.mates()),
                s.coordinators.len().to_string(),
                None,
                theme,
            ),
        ];
        if s.spend_today_usd > 0.0 {
            items.push(tile(
                "Spend today",
                format!("${:.2}", s.spend_today_usd),
                None,
                theme,
            ));
        }
        let needs = derive::open_needs(s, now).len();
        let mut lines: Vec<String> = Vec::new();
        if needs > 0 {
            lines.push(format!("{needs} waiting on you"));
        }
        let routing = derive::dispatcher_routing(s);
        if routing > 0 {
            lines.push(format!("Routing {routing}"));
        }
        for q in in_flight.iter().take(4) {
            let who = q.coordinators.join(", ");
            lines.push(if who.is_empty() {
                format!("{} · {}", q.title, q.stage.label())
            } else {
                format!("{} · {} · {who}", q.title, q.stage.label())
            });
        }
        if lines.is_empty() {
            lines.push("Nothing running.".into());
        }
        v_flex()
            .child(tiles(items))
            .child(section("Right now", theme))
            .child(v_flex().gap_1().children(lines.into_iter().map(|l| {
                h_flex()
                    .gap_2()
                    .items_center()
                    .text_sm()
                    .child(
                        div()
                            .flex_none()
                            .size(px(5.))
                            .rounded_full()
                            .bg(theme.muted_foreground),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(l))
            })))
            .child(
                h_flex().pt_2().child(
                    Button::new("drawer-rules")
                        .sm()
                        .quiet()
                        .ghost()
                        .label("Project rules")
                        .tooltip("What it may do without asking, and how it routes")
                        .cursor_pointer()
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(super::super::CommandCenterEvent::OpenRules)
                        })),
                ),
            )
    }

    /// Owned paths; default agent, autonomy, budget today, Bots; what waits on you; its
    /// Bots (each opens its own drawer).
    fn mate_overview(
        &self,
        s: &Snapshot,
        now: UnixSecs,
        c: &Coordinator,
        gates: Gates,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let w = crate::words::words();
        let running = c
            .workers
            .iter()
            .filter(|x| x.status == WorkerStatus::Running)
            .count();
        let items = vec![
            tile(
                "Default agent",
                text::agent_name(&c.agent).to_string(),
                None,
                theme,
            ),
            tile("Autonomy", c.autonomy.label(), None, theme),
            tile(
                "Budget today",
                format!("{}%", c.budget_pct),
                Some(
                    bar(
                        c.budget_pct,
                        px(190.),
                        if c.budget_pct >= 90 {
                            theme.danger
                        } else {
                            theme.sidebar_foreground
                        },
                        theme,
                    )
                    .into_any_element(),
                ),
                theme,
            ),
            tile(
                &capitalized(&w.bots()),
                if c.workers.is_empty() {
                    "none".to_string()
                } else {
                    format!("{running} running · {}", c.workers.len())
                },
                None,
                theme,
            ),
        ];
        let need = derive::open_needs(s, now)
            .into_iter()
            .find(|n| n.coordinator == c.id)
            .map(|n| (n.id.clone(), n.question.clone()));
        let edit_id = c.id.clone();
        let split = (c.project.clone(), c.id.clone(), c.title.clone());
        v_flex()
            .when(!c.scope.is_empty(), |el| {
                el.child(section("Owned paths", theme).pt_0()).child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .children(c.scope.iter().map(|p| mono_chip(p.clone(), theme))),
                )
            })
            .child(tiles(items))
            .when_some(need, |el, (id, question)| {
                el.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .p_2()
                        .rounded(px(10.))
                        .bg(color(Token::Warn, theme).opacity(0.14))
                        .child(
                            div()
                                .flex_none()
                                .size(px(7.))
                                .rounded_full()
                                .bg(color(Token::Warn, theme)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .line_clamp(2)
                                .child(question),
                        )
                        .child(
                            Button::new("drawer-need-answer")
                                .sm()
                                .strong()
                                .primary()
                                .label("Answer")
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.answer_from_bubble(&id, window, cx)
                                })),
                        ),
                )
            })
            .when(!c.workers.is_empty(), |el| {
                el.child(section(&capitalized(&w.bots()), theme)).child(
                    v_flex()
                        .gap_0p5()
                        .children(c.workers.iter().map(|x| worker_row(s, c, x, theme, cx))),
                )
            })
            .when(c.guards.any(), |el| {
                el.child(super::super::map::guard_pills(&c.guards, theme))
            })
            .when(gates.stats, |el| {
                el.child(super::super::map::stat_bars(derive::stats(s, c), theme))
            })
            .child(
                h_flex()
                    .pt_2()
                    .gap_1()
                    .child(
                        Button::new("drawer-guards")
                            .sm()
                            .quiet()
                            .ghost()
                            .label("Boundaries")
                            .tooltip("Change its folders, guards and brief")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit_coordinator(&edit_id, window, cx)
                            })),
                    )
                    .child(
                        Button::new("drawer-split")
                            .sm()
                            .quiet()
                            .ghost()
                            .label("Split…")
                            .tooltip(format!("Move some of its folders to a new {}", w.mate))
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let (project, coordinator, title) = split.clone();
                                cx.emit(super::super::CommandCenterEvent::SplitCoordinator {
                                    project,
                                    coordinator,
                                    title,
                                })
                            })),
                    )
                    .child({
                        let ask_id = c.id.clone();
                        Button::new("drawer-ask-captain")
                            .sm()
                            .quiet()
                            .ghost()
                            .label(format!("Ask the {} about it", w.captain))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ask_about(&ask_id, cx);
                                this.show_drawer(Who::Captain, Some(DrawerTab::Chat), window, cx);
                            }))
                    }),
            )
    }

    /// Mate › quest; status, agent and model, worktree, context window; Open the Mate;
    /// its latest steps.
    fn bot_overview(
        &self,
        s: &Snapshot,
        c: &Coordinator,
        w: &Worker,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let words = crate::words::words();
        let status = derive::effective_status(s, c, w);
        let quest = w.quest.as_deref().and_then(|q| s.quest(q));
        let mate_name = orchestrator_core::coordinators::display_name(c).to_string();
        let mut items = vec![
            tile("Status", status.label(), None, theme),
            tile(
                "Agent and model",
                match &w.model {
                    Some(m) => format!("{} · {m}", text::agent_name(&w.agent)),
                    None => text::agent_name(&w.agent).to_string(),
                },
                None,
                theme,
            ),
        ];
        if let Some(tree) = &w.worktree {
            let name = std::path::Path::new(tree)
                .file_name()
                .map_or_else(|| tree.clone(), |n| n.to_string_lossy().into_owned());
            let size = (w.disk_bytes > 0).then(|| format!(" · {}", text::bytes(w.disk_bytes)));
            items.push(tile(
                "Worktree",
                format!("{name}{}", size.unwrap_or_default()),
                None,
                theme,
            ));
        }
        items.push(tile(
            "Context window",
            format!("{}%", w.ctx_pct),
            Some(
                bar(
                    w.ctx_pct,
                    px(190.),
                    if w.ctx_pct >= 85 {
                        theme.danger
                    } else {
                        theme.sidebar_foreground
                    },
                    theme,
                )
                .into_any_element(),
            ),
            theme,
        ));
        let mate = Who::Mate(c.id.clone());
        let mate_again = mate.clone();
        let steps: Vec<_> = self
            .worker_history
            .iter()
            .rev()
            // What it did, not what was said to it or its running text.
            .filter(|l| {
                !matches!(
                    l.kind,
                    WorkerLineKind::User | WorkerLineKind::Answer | WorkerLineKind::Output
                )
            })
            .take(6)
            .collect();
        v_flex()
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        div()
                            .id("drawer-crumb-mate")
                            .cursor_pointer()
                            .hover(|st| st.text_color(theme.foreground))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.show_drawer(mate.clone(), None, window, cx)
                            }))
                            .child(mate_name.clone()),
                    )
                    .when_some(quest, |el, q| {
                        el.child("›")
                            .child(div().min_w_0().truncate().child(q.title.clone()))
                    }),
            )
            .child(tiles(items))
            .child(
                h_flex().gap_1().child(
                    Button::new("drawer-open-mate")
                        .sm()
                        .quiet()
                        .ghost()
                        .label(format!("Open {mate_name}"))
                        .tooltip(format!("This {}'s {}", words.bot, words.mate))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_drawer(mate_again.clone(), None, window, cx)
                        })),
                ),
            )
            .when(!steps.is_empty(), |el| {
                el.child(section("Latest steps", theme))
                    .child(v_flex().gap_1().children(steps.into_iter().map(|l| {
                        h_flex()
                            .gap_2()
                            .items_center()
                            .text_xs()
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(5.))
                                    .rounded_full()
                                    .bg(theme.muted_foreground),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(theme.mono_font_family.clone())
                                    .child(l.text.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(theme.muted_foreground)
                                    .child(text::clock(l.at)),
                            )
                    })))
            })
    }
}

/// One of a Mate's Bots: status, name in mono, agent, status word. Opens the Bot.
fn worker_row(
    s: &Snapshot,
    c: &Coordinator,
    w: &Worker,
    theme: &Theme,
    cx: &mut Context<CommandCenter>,
) -> Stateful<Div> {
    let status = derive::effective_status(s, c, w);
    let style = derive::unit_style(status);
    let who = Who::Bot {
        mate: c.id.clone(),
        bot: w.slug.clone(),
    };
    h_flex()
        .id(SharedString::from(format!("drawer-bot-{}", w.slug)))
        .gap_2()
        .items_center()
        .px_1p5()
        .py_1()
        .rounded(px(8.))
        .text_xs()
        .cursor_pointer()
        .hover(|st| st.bg(theme.muted.opacity(0.5)))
        .tooltip(tip(format!("Open this {}", crate::words::words().bot)))
        .press()
        .on_click(
            cx.listener(move |this, _, window, cx| this.show_drawer(who.clone(), None, window, cx)),
        )
        .child(
            div()
                .flex_none()
                .size(px(8.))
                .rounded(px(2.))
                .bg(color(style.fill, theme))
                .when_some(style.ring, |el, r| {
                    el.border_1().border_color(color(r, theme))
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(mono_chip(w.slug.clone(), theme)),
        )
        .child(
            div()
                .flex_none()
                .size(px(6.))
                .rounded_full()
                .bg(agent_color(&w.agent, theme)),
        )
        .child(
            div()
                .w(px(52.))
                .flex_none()
                .child(text::agent_name(&w.agent).to_string()),
        )
        .child(
            div()
                .w(px(76.))
                .flex_none()
                .text_right()
                .text_color(theme.muted_foreground)
                .child(status.label()),
        )
}

/// "mates" → "Mates".
pub(super) fn capitalized(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}
