//! The Coordinator view (§6E): who it is and what it may do, then tabs for its active
//! quests (with a worker table), questions, decision log, links and memory. The right
//! island holds the host's side chat with it. Status in its lists is a dot (its words on
//! hover); explanations are tooltips on the labels they explain.

use crate::words::words;
use bellona_components::DesignButton as _;
use bellona_components::Pressable;
use gpui_kit::component::{
    Selectable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Token},
    model::{ActorKind, Coordinator, EventKind, NeedState, Snapshot, UnixSecs},
    screens::{self, CoordinatorTab},
    text,
};

use super::{CommandCenter, quest::missing};
use crate::components::{
    CoordinatorAvatar, Gates, agent_color, bar, color, identity, mono_chip, pill, tip,
};

impl CommandCenter {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn coordinator_view(
        &mut self,
        s: &Snapshot,
        id: &str,
        now: UnixSecs,
        gates: Gates,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(c) = s.coordinator(id) else {
            return missing(format!("This {} is gone.", words().mate), theme);
        };
        let tab = self.coordinator_tab;
        let body = match tab {
            CoordinatorTab::ActiveQuests => self.active_quests_tab(s, c, now, theme, cx),
            CoordinatorTab::Questions => self.questions_tab(s, c, now, theme, cx),
            CoordinatorTab::DecisionLog => decision_log_tab(s, c, theme),
            CoordinatorTab::Links => self.links_tab(s, c, now, theme, cx),
            CoordinatorTab::Memory => memory_tab(s, c, now, theme),
        };
        let chat = self.side_chat(s, &c.id, theme, window, cx);
        h_flex()
            .size_full()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(coordinator_header(s, c, gates, theme))
                    .child(self.coordinator_tabs(s, c, now, theme, cx))
                    .child(
                        div()
                            .id("coordinator-tab-body")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px_4()
                            .py_3()
                            .child(body),
                    ),
            )
            .child(
                v_flex()
                    .w(px(300.))
                    .h_full()
                    .flex_none()
                    .bg(theme.sidebar)
                    .child(chat),
            )
            .into_any_element()
    }

    /// The host's chat with this coordinator, made once and kept; a placeholder without a
    /// factory.
    /// The chat with the coordinator: the host's, if it gave one, else the built-in one.
    fn side_chat(
        &mut self,
        s: &Snapshot,
        id: &str,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(factory) = self.chat_factory.clone() {
            let view = self
                .chats
                .entry(id.to_string())
                .or_insert_with(|| factory(id, window, cx))
                .clone();
            return view.into_any_element();
        }
        self.coordinator_chat(id, s, theme, cx).into_any_element()
    }

    fn coordinator_tabs(
        &self,
        s: &Snapshot,
        c: &Coordinator,
        now: UnixSecs,
        _theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let count = |tab: CoordinatorTab| -> Option<usize> {
            match tab {
                CoordinatorTab::ActiveQuests => Some(derive::active_quests(s, c).len()),
                CoordinatorTab::Questions => Some(
                    screens::waiting_workers(s, c).len()
                        + screens::passed_up(s, c)
                            .iter()
                            .filter(|n| derive::open_needs(s, now).iter().any(|o| o.id == n.id))
                            .count(),
                ),
                _ => None,
            }
        };
        h_flex()
            .px_4()
            .py_1()
            .gap_1()
            .children(CoordinatorTab::ALL.into_iter().map(|tab| {
                let label = match count(tab) {
                    Some(n) if n > 0 => format!("{} · {n}", tab.label()),
                    _ => tab.label().to_string(),
                };
                Button::new(SharedString::from(format!("coordinator-tab-{tab:?}")))
                    .sm()
                    .quiet()
                    .ghost()
                    .selected(tab == self.coordinator_tab)
                    .label(label)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.coordinator_tab = tab;
                        cx.notify();
                    }))
            }))
    }

    /// Each quest: its title (opens Quest detail) and stage, then its workers.
    fn active_quests_tab(
        &self,
        s: &Snapshot,
        c: &Coordinator,
        now: UnixSecs,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let quests = derive::active_quests(s, c);
        v_flex()
            .gap_4()
            .when(quests.is_empty(), |el| {
                el.child(empty(
                    &format!(
                        "No active quest. It's idle until the {} routes one here.",
                        words().captain
                    ),
                    theme,
                ))
            })
            .children(quests.into_iter().map(|q| {
                let id = q.id.clone();
                let (stage, tone) =
                    derive::quest_side_pill(q).unwrap_or((q.stage.label(), Token::MutedForeground));
                let workers: Vec<_> = c
                    .workers
                    .iter()
                    .filter(|w| w.quest.as_deref() == Some(q.id.as_str()))
                    .collect();
                // Opening a quest shows what's going on: the chat of the worker on it now
                // (a live one, the latest to act), else Quest detail.
                let live = workers
                    .iter()
                    .filter(|w| !derive::effective_status(s, c, w).is_finished())
                    .max_by_key(|w| w.last_activity_at.unwrap_or(0))
                    .or_else(|| {
                        workers
                            .iter()
                            .max_by_key(|w| w.last_activity_at.unwrap_or(0))
                    })
                    .map(|w| w.slug.clone());
                let coordinator = c.id.clone();
                let detail_id = q.id.clone();
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new(SharedString::from(format!("coord-quest-{}", q.id)))
                                    .sm()
                                    .quiet()
                                    .ghost()
                                    .label(q.title.clone())
                                    .tooltip(if live.is_some() {
                                        format!(
                                            "Open the {}'s chat: what it's doing now",
                                            words().bot
                                        )
                                    } else {
                                        "Open the quest".to_string()
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| match &live {
                                        Some(worker) => this.open_worker(
                                            coordinator.clone(),
                                            worker.clone(),
                                            cx,
                                        ),
                                        None => this.open_quest(id.clone(), cx),
                                    })),
                            )
                            .child(
                                h_flex()
                                    .gap_1p5()
                                    .items_center()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .when(tone != Token::MutedForeground, |el| {
                                        el.child(dot(color(tone, theme)))
                                    })
                                    .child(stage),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new(SharedString::from(format!(
                                    "coord-quest-detail-{}",
                                    q.id
                                )))
                                .sm()
                                .quiet()
                                .ghost()
                                .label("Quest details")
                                .cursor_pointer()
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.open_quest(detail_id.clone(), cx),
                                )),
                            ),
                    )
                    .child(self.worker_table(s, c, &workers, now, theme, cx))
            }))
    }

    /// Worker · Status · Agent · model · Worktree · Disk · Context window · Last activity.
    fn worker_table(
        &self,
        s: &Snapshot,
        c: &Coordinator,
        workers: &[&orchestrator_core::model::Worker],
        now: UnixSecs,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        // The worktree path takes what's left (it truncates); the rest keep their width,
        // so a narrow window never squeezes the worker's name.
        const WIDTHS: [f32; 8] = [130., 120., 150., 0., 64., 170., 84., 56.];
        let cell = |ix: usize| {
            let el = div().min_w_0().px_2();
            if WIDTHS[ix] == 0. {
                el.flex_1()
            } else {
                el.w(px(WIDTHS[ix])).flex_none()
            }
        };
        let mono = theme.mono_font_family.clone();
        v_flex()
            .p_2()
            .rounded(px(12.))
            .bg(theme.sidebar)
            .child(
                h_flex()
                    .pb_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .children(
                        [
                            "Worker",
                            "Status",
                            "Agent · model",
                            "Worktree",
                            "Disk",
                            "Context window",
                            "Last activity",
                            "",
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(ix, h)| {
                            cell(ix).child(if ix == 0 { words().bot } else { h.to_string() })
                        }),
                    ),
            )
            .children(workers.iter().map(|w| {
                let status = derive::effective_status(s, c, w);
                let style = derive::unit_style(status);
                // Only a live worker compacts.
                let ctx_warn = w.ctx_pct >= 80 && !status.is_finished();
                let (coordinator, worker) = (c.id.clone(), w.slug.clone());
                let (row_coordinator, row_worker) = (c.id.clone(), w.slug.clone());
                let row = h_flex()
                    .items_center()
                    .text_sm()
                    .child(
                        cell(0).child(
                            div()
                                .truncate()
                                .font_family(mono.clone())
                                .text_xs()
                                .child(w.slug.clone()),
                        ),
                    )
                    .child(
                        cell(1).child(
                            h_flex()
                                .gap_1p5()
                                .items_center()
                                .text_xs()
                                .child(status_dot(
                                    SharedString::from(format!("coord-status-{}", w.slug)),
                                    dot_color(style.ring.unwrap_or(Token::MutedForeground), theme),
                                    status.label(),
                                ))
                                .child(div().truncate().child(status.label())),
                        ),
                    );
                let row = row
                    .child(
                        cell(2).child(
                            h_flex()
                                .gap_1()
                                .items_center()
                                .text_xs()
                                .child(
                                    div()
                                        .flex_none()
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(agent_color(&w.agent, theme)),
                                )
                                .child(div().truncate().child(match &w.model {
                                    Some(m) => format!("{} · {m}", text::agent_name(&w.agent)),
                                    None => text::agent_name(&w.agent).to_string(),
                                })),
                        ),
                    )
                    .child(
                        cell(3)
                            .truncate()
                            .text_xs()
                            .font_family(mono.clone())
                            .text_color(theme.muted_foreground)
                            .child(w.worktree.clone().unwrap_or_else(|| "—".into())),
                    )
                    .child(
                        cell(4)
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(text::bytes(w.disk_bytes)),
                    )
                    .child(
                        cell(5).child(
                            h_flex()
                                .gap_1()
                                .items_center()
                                .text_xs()
                                .child(bar(
                                    w.ctx_pct,
                                    px(56.),
                                    if ctx_warn {
                                        color(Token::Warn, theme)
                                    } else {
                                        theme.sidebar_foreground
                                    },
                                    theme,
                                ))
                                .child(format!("{}%", w.ctx_pct))
                                .when(ctx_warn, |el| {
                                    el.child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(color(Token::Warn, theme))
                                            .child("compaction soon"),
                                    )
                                }),
                        ),
                    )
                    .child(
                        cell(6).text_xs().text_color(theme.muted_foreground).child(
                            w.last_activity_at
                                .map_or("—".into(), |at| screens::ago(at, now)),
                        ),
                    )
                    .child(
                        cell(7).child(
                            Button::new(SharedString::from(format!("coord-worker-{}", w.slug)))
                                .sm()
                                .quiet()
                                .ghost()
                                .label("Chat")
                                .tooltip(format!("Open this {}'s chat", words().bot))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_worker(coordinator.clone(), worker.clone(), cx)
                                })),
                        ),
                    );
                // What it last said it's doing, and how its checks went.
                let report = (w.progress.is_some() || w.checks.is_some()).then(|| {
                    h_flex()
                        .px_2()
                        .gap_2()
                        .items_center()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .when_some(w.checks.as_ref(), |el, checks| {
                            let (label, tone) = derive::checks_pill(checks);
                            el.child(pill(label, tone, theme))
                        })
                        .when_some(w.progress.clone(), |el, progress| {
                            el.child(div().flex_1().min_w_0().truncate().child(progress))
                        })
                });
                v_flex()
                    .id(SharedString::from(format!("coord-worker-row-{}", w.slug)))
                    .py_1p5()
                    .gap_1()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|st| st.bg(theme.secondary))
                    .press()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_worker(row_coordinator.clone(), row_worker.clone(), cx)
                    }))
                    .child(row)
                    .children(report)
            }))
    }

    /// Workers waiting on it, then what it passed up to you: open ones link to the Inbox.
    fn questions_tab(
        &self,
        s: &Snapshot,
        c: &Coordinator,
        now: UnixSecs,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let waiting = screens::waiting_workers(s, c);
        let passed = screens::passed_up(s, c);
        let open: Vec<String> = derive::open_needs(s, now)
            .into_iter()
            .map(|n| n.id.clone())
            .collect();
        v_flex()
            .gap_4()
            .child(
                section(
                    &format!("Pending from its {}", words().bots()),
                    &format!(
                        "Answered by the {}; they reach you only when a rule says so.",
                        words().mate
                    ),
                    theme,
                )
                .when(waiting.is_empty(), |el| {
                    el.child(empty(&format!("No {} is waiting.", words().bot), theme))
                })
                .children(waiting.into_iter().map(|w| {
                    let status = derive::effective_status(s, c, w);
                    row(theme)
                        .child(status_dot(
                            SharedString::from(format!("coord-waiting-{}", w.slug)),
                            color(Token::Warn, theme),
                            status.label(),
                        ))
                        .child(mono_chip(w.slug.clone(), theme))
                        .child(
                            div()
                                .flex_1()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!("asked {} · not sent to you", c.id)),
                        )
                })),
            )
            .child(
                section(
                    "Passed up to you",
                    &format!(
                        "Escalated by this {} through the {}.",
                        words().mate,
                        words().captain
                    ),
                    theme,
                )
                .when(passed.is_empty(), |el| {
                    el.child(empty("Nothing so far.", theme))
                })
                .children(passed.into_iter().map(|n| {
                    let is_open = open.contains(&n.id);
                    let id = n.id.clone();
                    row(theme)
                        .child(status_dot(
                            SharedString::from(format!("coord-passed-{}", n.id)),
                            color(derive::kind_tone(n.kind), theme),
                            n.kind.label(),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(orchestrator_core::text::question_title(&n.question)),
                        )
                        .map(|el| {
                            if is_open {
                                el.child(
                                    Button::new(SharedString::from(format!(
                                        "coord-answer-{}",
                                        n.id
                                    )))
                                    .sm()
                                    .label("Answer in inbox")
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_inbox_at(Some(&id), cx);
                                        window.focus(&this.needs_focus, cx);
                                    })),
                                )
                            } else {
                                el.child(
                                    div()
                                        .flex_none()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(screens::receipt(n)),
                                )
                            }
                        })
                })),
            )
    }

    /// Contracts, the paths it holds, quests it shares, and open conflicts.
    fn links_tab(
        &self,
        s: &Snapshot,
        c: &Coordinator,
        now: UnixSecs,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let contracts = screens::coordinator_events(s, c, EventKind::Contract);
        let shared = screens::shared_quests(s, c);
        let conflicts = screens::conflicts(s, c, now);
        v_flex()
            .gap_4()
            .child(
                section(
                    "Contracts",
                    &format!("Interfaces agreed with other {}.", words().mates()),
                    theme,
                )
                .when(contracts.is_empty(), |el| el.child(empty("None.", theme)))
                .children(contracts.into_iter().map(|(q, e)| {
                    row(theme)
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("contract"),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(e.text.clone()))
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!("{} · acked {}", q.title, text::clock(e.at))),
                        )
                })),
            )
            .child(
                section(
                    "File leases",
                    &format!(
                        "Paths only this {}'s {} write.",
                        words().mate,
                        words().bots()
                    ),
                    theme,
                )
                .child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .children(c.scope.iter().map(|g| mono_chip(g.clone(), theme))),
                ),
            )
            .child(
                section(
                    "Shared quests",
                    &format!("Work split with other {}.", words().mates()),
                    theme,
                )
                .when(shared.is_empty(), |el| el.child(empty("None.", theme)))
                .children(shared.into_iter().map(|(q, others)| {
                    let id = q.id.clone();
                    row(theme)
                        .child(
                            Button::new(SharedString::from(format!("coord-shared-{}", q.id)))
                                .sm()
                                .quiet()
                                .ghost()
                                .label(q.title.clone())
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_quest(id.clone(), cx)
                                })),
                        )
                        .child(div().flex_1())
                        .children(others.into_iter().map(|o| {
                            div()
                                .text_xs()
                                .text_color(identity(o, theme))
                                .child(o.to_string())
                        }))
                })),
            )
            .child(
                section("Conflicts", "Overlapping writes waiting on you.", theme)
                    .when(conflicts.is_empty(), |el| el.child(empty("None.", theme)))
                    .children(conflicts.into_iter().map(|n| {
                        let id = n.id.clone();
                        row(theme)
                            .child(status_dot(
                                SharedString::from(format!("coord-conflict-dot-{}", n.id)),
                                color(Token::Bad, theme),
                                "Conflict",
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(orchestrator_core::text::question_title(&n.question)),
                            )
                            .child(
                                Button::new(SharedString::from(format!("coord-conflict-{}", n.id)))
                                    .sm()
                                    .label("Answer in inbox")
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_inbox_at(Some(&id), cx);
                                        window.focus(&this.needs_focus, cx);
                                    })),
                            )
                    })),
            )
    }
}

/// Avatar, `project › area`, Lv; scope; then agent · account, autonomy, budget, XP,
/// worktrees.
fn coordinator_header(s: &Snapshot, c: &Coordinator, gates: Gates, theme: &Theme) -> Div {
    let account = s.account(&c.account);
    let (wt, wt_bytes) = derive::worktrees(c);
    let label = |t: &str| {
        div()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(t.to_string())
    };
    let budget_fill = if c.budget_pct >= 100 {
        color(Token::Warn, theme)
    } else {
        theme.sidebar_foreground
    };
    v_flex()
        .px_4()
        .py_3()
        .gap_2()
        .child(
            h_flex()
                .gap_3()
                .items_center()
                .child(CoordinatorAvatar::new(c.id.clone(), px(36.)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(format!("{} › {}", c.project, c.title)),
                                )
                                .when(gates.levels, |el| {
                                    el.child(
                                        div()
                                            .id("coordinator-level")
                                            .tooltip(tip(text::XP_DEFINITION))
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(text::level_text(c)),
                                    )
                                }),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .flex_wrap()
                                .items_center()
                                .child(
                                    div()
                                        .id("coordinator-scope")
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .tooltip(tip(
                                            "The paths its workers write. The coordinator itself \
                                             never writes code and has no worktree of its own.",
                                        ))
                                        .child("Scope"),
                                )
                                .children(c.scope.iter().map(|g| mono_chip(g.clone(), theme))),
                        ),
                ),
        )
        .child(
            h_flex()
                .gap_4()
                .flex_wrap()
                .items_center()
                .text_xs()
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(label("Default agent"))
                        .child(
                            div()
                                .size(px(6.))
                                .rounded_full()
                                .bg(agent_color(&c.agent, theme)),
                        )
                        // The usage window: on hover.
                        .child(match account {
                            Some(a) => div()
                                .id("coordinator-account")
                                .tooltip(tip(format!(
                                    "{}% of its {} h usage window used",
                                    a.window_pct, a.window_hours
                                )))
                                .child(format!("{} · {}", text::agent_name(&c.agent), a.label))
                                .into_any_element(),
                            None => text::agent_name(&c.agent).to_string().into_any_element(),
                        }),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(label("Autonomy"))
                        .child(c.autonomy.label()),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(label("Budget today"))
                        .child(bar(c.budget_pct, px(70.), budget_fill, theme))
                        .child(format!("{}%", c.budget_pct)),
                )
                .when(gates.levels, |el| {
                    el.child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .child(label("XP"))
                            .child(bar(c.xp_pct, px(70.), theme.sidebar_foreground, theme))
                            .child(format!("{}%", c.xp_pct)),
                    )
                })
                // Its workers' worktrees: the size on hover.
                .child(
                    div()
                        .id("coordinator-worktrees")
                        .text_color(theme.muted_foreground)
                        .tooltip(tip(format!(
                            "Its {}' worktrees take {} on disk",
                            words().bots(),
                            text::bytes(wt_bytes)
                        )))
                        .child(format!(
                            "{wt} {}",
                            if wt == 1 { "worktree" } else { "worktrees" }
                        )),
                ),
        )
}

/// Its decisions (with the rule that made it, if one did), then what it passed up.
fn decision_log_tab(s: &Snapshot, c: &Coordinator, theme: &Theme) -> Div {
    let decisions = screens::coordinator_events(s, c, EventKind::Decision);
    let passed = screens::passed_up(s, c);
    v_flex()
        .gap_4()
        .child(
            section("Decisions", "What it decided without you.", theme)
                .when(decisions.is_empty(), |el| {
                    el.child(empty("None yet.", theme))
                })
                .children(decisions.into_iter().map(|(q, e)| {
                    row(theme)
                        .child(
                            div()
                                .flex_none()
                                .w(px(40.))
                                .text_xs()
                                .font_family(theme.mono_font_family.clone())
                                .text_color(theme.muted_foreground)
                                .child(text::clock(e.at)),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().child(e.text.clone()))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(q.title.clone()),
                                ),
                        )
                        .when(e.by.kind == ActorKind::Rule, |el| {
                            el.child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!(
                                        "by rule {}",
                                        e.by.id.clone().unwrap_or_default()
                                    )),
                            )
                        })
                })),
        )
        .child(
            section("Passed up", "Decisions it handed to you.", theme)
                .when(passed.is_empty(), |el| el.child(empty("None.", theme)))
                .children(passed.into_iter().map(|n| {
                    row(theme)
                        .child(
                            div()
                                .flex_none()
                                .w(px(40.))
                                .text_xs()
                                .font_family(theme.mono_font_family.clone())
                                .text_color(theme.muted_foreground)
                                .child(text::clock(n.created_at)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(orchestrator_core::text::question_title(&n.question)),
                        )
                        .map(|el| {
                            if n.state == NeedState::Open {
                                el.child(status_dot(
                                    SharedString::from(format!("coord-log-{}", n.id)),
                                    color(Token::Warn, theme),
                                    "Waiting on you",
                                ))
                            } else {
                                el.child(
                                    div()
                                        .flex_none()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(screens::receipt(n)),
                                )
                            }
                        })
                })),
        )
}

/// The brief, then a note per finished quest with its archived chat's size.
fn memory_tab(s: &Snapshot, c: &Coordinator, now: UnixSecs, theme: &Theme) -> Div {
    let memory = &c.memory;
    v_flex()
        .gap_4()
        .child(
            section(
                "Brief",
                &format!(
                    "Sent to the {} with every quest it routes here.",
                    words().captain
                ),
                theme,
            )
            .when(memory.brief.is_empty(), |el| {
                el.child(empty(
                    "Nothing yet. It writes one when its first quest finishes.",
                    theme,
                ))
            })
            .children(
                memory
                    .brief
                    .split("\n\n")
                    .filter(|p| !p.trim().is_empty())
                    .map(|p| div().max_w(px(640.)).text_sm().child(p.trim().to_string())),
            ),
        )
        .child(
            section(
                "Handoff notes",
                "When a quest finishes, its chat is compacted into a note and archived.",
                theme,
            )
            .when(memory.notes.is_empty(), |el| {
                el.child(empty("None yet.", theme))
            })
            .children(memory.notes.iter().map(|note| {
                let quest = s
                    .quest(&note.quest)
                    .map_or(note.quest.clone(), |q| q.title.clone());
                row(theme)
                    .items_start()
                    .child(
                        v_flex()
                            .w(px(200.))
                            .flex_none()
                            .child(div().truncate().child(quest))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(screens::ago(note.finished_at, now)),
                            ),
                    )
                    .child(div().flex_1().min_w_0().child(note.note.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(match note.chat_bytes {
                                Some(b) => format!("chat archived · {}", text::bytes(b)),
                                None => "chat deleted".into(),
                            }),
                    )
            })),
        )
}

/// A section title; what it means is a tooltip on it.
fn section(title: &str, detail: &str, _theme: &Theme) -> Div {
    v_flex().gap_1p5().child(
        h_flex().child(
            div()
                .id(SharedString::from(format!("coord-section-{title}")))
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .tooltip(tip(detail.to_string()))
                .child(title.to_string()),
        ),
    )
}

fn row(theme: &Theme) -> Div {
    h_flex()
        .gap_2()
        .items_center()
        .px_3()
        .py_2()
        .rounded(px(10.))
        .bg(theme.sidebar)
        .text_sm()
}

/// A 7 px status dot.
fn dot(c: Hsla) -> Div {
    div().flex_none().size(px(7.)).rounded_full().bg(c)
}

/// A status dot whose words show on hover.
fn status_dot(id: SharedString, c: Hsla, words: impl Into<SharedString>) -> Stateful<Div> {
    dot(c).id(id).tooltip(tip(words))
}

/// A list dot's colour: the status tone; working and quiet ones are grey.
fn dot_color(tone: Token, theme: &Theme) -> Hsla {
    match tone {
        Token::MutedForeground | Token::Border => theme.muted_foreground.opacity(0.6),
        Token::SidebarForeground | Token::Foreground | Token::Info => theme.sidebar_foreground,
        other => color(other, theme),
    }
}

fn empty(text: &str, theme: &Theme) -> Div {
    div()
        .text_sm()
        .text_color(theme.muted_foreground)
        .child(text.to_string())
}
