//! The detail card for the selected map item.

use super::*;
use bellona_components::DesignButton as _;

impl CommandCenter {
    /// The node's detail card (top right, 300 px), clear of the dock and the decision
    /// card at the bottom.
    pub(super) fn detail_card(
        &self,
        s: &Snapshot,
        c: &Coordinator,
        gates: Gates,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let project = s
            .project(&c.project)
            .map_or(c.project.clone(), |p| p.name.clone());
        let account = s
            .account(&c.account)
            .map_or(String::new(), |a| format!(" ({})", a.label));
        let (trees, bytes) = derive::worktrees(c);
        let stats = derive::stats(s, c);
        let id = c.id.clone();
        let ask_id = c.id.clone();
        let edit_id = c.id.clone();
        let split = (c.project.clone(), c.id.clone(), c.title.clone());
        let accent = identity(&c.id, theme);
        div()
            .absolute()
            .right(px(12.))
            .top(px(12.))
            .w(px(300.))
            .p_3()
            .rounded(px(14.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_lg()
            .child(
                v_flex()
                    .gap_2()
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
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(accent)
                                                    .child(
                                                        orchestrator_core::coordinators::display_name(c)
                                                            .to_string(),
                                                    ),
                                            )
                                            .when(gates.levels, |el| {
                                                el.child(
                                                    div()
                                                        .id("detail-level")
                                                        .tooltip(tip(text::XP_DEFINITION))
                                                        .child(pill(
                                                            text::level_text(c),
                                                            Token::MutedForeground,
                                                            theme,
                                                        )),
                                                )
                                            }),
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
                            .child(
                                Button::new("detail-close").icon_sm().dim()
                                    .ghost()
                                    .icon(IconName::Close)
                                    .tooltip("Close")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.map.selected = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .flex_wrap()
                            .child(pill(
                                format!("default · {}{account}", text::agent_name(&c.agent)),
                                Token::MutedForeground,
                                theme,
                            ))
                            .child(pill(
                                format!("budget {}%", c.budget_pct),
                                Token::MutedForeground,
                                theme,
                            ))
                            .child(pill(c.autonomy.label(), Token::MutedForeground, theme))
                            .child(pill(
                                format!(
                                    "{trees} {} · {}",
                                    if trees == 1 { "worktree" } else { "worktrees" },
                                    text::bytes(bytes)
                                ),
                                Token::MutedForeground,
                                theme,
                            )),
                    )
                    .child(v_flex().gap_1().children(c.workers.iter().map(|w| {
                        let (open_c, open_w) = (c.id.clone(), w.slug.clone());
                        let status = derive::effective_status(s, c, w);
                        let style = derive::unit_style(status);
                        // What it last reported, under its row.
                        // A finished worker's last report is its result: up to three lines.
                        let finished = matches!(
                            w.status,
                            WorkerStatus::Completed
                                | WorkerStatus::Failed
                                | WorkerStatus::Terminated
                        );
                        let report = (w.progress.is_some() || w.checks.is_some()).then(|| {
                            h_flex()
                                .pl(px(16.))
                                .gap_1p5()
                                .items_start()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .when_some(w.checks.as_ref(), |el, checks| {
                                    let (label, tone) = derive::checks_pill(checks);
                                    el.child(pill(label, tone, theme))
                                })
                                .when_some(w.progress.clone(), |el, progress| {
                                    el.child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .line_clamp(3)
                                            .when(finished, |el| el.text_color(theme.foreground))
                                            .child(if finished {
                                                format!("Result: {progress}")
                                            } else {
                                                progress
                                            }),
                                    )
                                })
                        });
                        let row = h_flex()
                            .gap_2()
                            .items_center()
                            .text_xs()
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
                                    .w(px(44.))
                                    .flex_none()
                                    .child(text::agent_name(&w.agent).to_string()),
                            )
                            .child(
                                div()
                                    .w(px(70.))
                                    .flex_none()
                                    .text_right()
                                    .text_color(theme.muted_foreground)
                                    .child(status.label()),
                            );
                        v_flex()
                            .id(SharedString::from(format!("detail-worker-{}", w.slug)))
                            .gap(px(2.))
                            .px_1()
                            .py(px(2.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|st| st.bg(theme.muted))
                            .tooltip(tip("Open this worker: its chat and what it's doing"))
                            .press()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_worker(open_c.clone(), open_w.clone(), cx)
                            }))
                            .child(row)
                            .children(report)
                    })))
                    .when(c.guards.any(), |el| el.child(guard_pills(&c.guards, theme)))
                    .when(gates.stats, |el| el.child(stat_bars(stats, theme)))
                    .child(
                        h_flex()
                            .gap_1()
                            .flex_wrap()
                            .child(
                                Button::new("detail-guards").sm()
                                    .label("Boundaries")
                                    .tooltip("Change its folders, guards and brief")
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.edit_coordinator(&edit_id, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("detail-split").sm()
                                    .label("Split…")
                                    .tooltip("Move some of its folders to a new coordinator")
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
                            .child(
                                Button::new("detail-open").sm()
                                    .label("Open coordinator")
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_coordinator(id.clone(), cx)
                                    })),
                            )
                            .child(
                                Button::new("detail-ask").sm().quiet()
                                    .ghost()
                                    .label("Ask orchestrator about it")
                                    .tooltip("It answers in the conversation above its message box")
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.ask_about(&ask_id, cx)
                                    })),
                            ),
                    ),
            )
    }
}

/// A coordinator's guards, as pills: what it never changes, what it skips, its caps.
pub(crate) fn guard_pills(g: &orchestrator_core::model::Guards, theme: &Theme) -> Div {
    let mut pills = Vec::new();
    if !g.protected.is_empty() {
        pills.push((format!("never · {}", g.protected.join(", ")), Token::Bad));
    }
    if !g.exclude.is_empty() {
        pills.push((format!("skips · {}", g.exclude.join(", ")), Token::Warn));
    }
    if let Some(cap) = g.autonomy_cap {
        pills.push((format!("cap · {}", cap.label()), Token::MutedForeground));
    }
    if let Some(usd) = g.budget_usd {
        pills.push((format!("≤ ${usd}/day"), Token::MutedForeground));
    }
    if let Some(n) = g.max_workers {
        pills.push((
            format!("≤ {n} worker{}", if n == 1 { "" } else { "s" }),
            Token::MutedForeground,
        ));
    }
    if g.ask_before_merge {
        pills.push(("asks before merge".to_string(), Token::MutedForeground));
    }
    if let Some(env) = &g.environment {
        pills.push((format!("runs on · {env}"), Token::MutedForeground));
    }
    h_flex()
        .gap_1()
        .flex_wrap()
        .children(pills.into_iter().map(|(t, tone)| pill(t, tone, theme)))
}

/// Health, Stamina and Fuel (Full only).
pub(crate) fn stat_bars(stats: derive::Stats, theme: &Theme) -> Div {
    let row = |label: &str, pct: u8, note: Option<&str>| {
        h_flex()
            .gap_2()
            .items_center()
            .text_xs()
            .child(
                div()
                    .w(px(54.))
                    .text_color(theme.muted_foreground)
                    .child(label.to_string()),
            )
            .child(bar(
                pct,
                px(120.),
                if pct < 25 {
                    theme.danger
                } else {
                    theme.sidebar_foreground
                },
                theme,
            ))
            .child(div().text_color(theme.muted_foreground).child(match note {
                Some(n) => format!("{pct}% · {n}"),
                None => format!("{pct}%"),
            }))
    };
    let fuel_note = match stats.fuel.limited_by {
        derive::FuelLimit::Budget => "budget",
        derive::FuelLimit::Window => "window",
    };
    v_flex()
        .gap_1()
        .child(row("Health", stats.health, Some("CI")))
        .child(row("Stamina", stats.stamina, Some("context")))
        .child(row("Fuel", stats.fuel.pct, Some(fuel_note)))
}
