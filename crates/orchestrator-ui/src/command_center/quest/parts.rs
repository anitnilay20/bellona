//! Stateless pieces of the quest screen.

use super::*;

/// Title, source, projects, started · spend, the paused pill; objectives on the right.
pub(super) fn quest_header(s: &Snapshot, q: &Quest, theme: &Theme) -> Div {
    h_flex()
        .gap_4()
        .items_start()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1p5()
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(q.title.clone()),
                )
                .child(
                    h_flex()
                        .gap_1p5()
                        .flex_wrap()
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!("{:?} · {}", q.source_kind, q.source)),
                        )
                        .children(q.projects.iter().map(|p| {
                            let linked = s.project(p).is_some_and(|p| p.linked);
                            mono_chip(
                                if linked {
                                    format!("{p} · linked")
                                } else {
                                    p.clone()
                                },
                                theme,
                            )
                        }))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(screens::quest_started(q)),
                        )
                        .when(q.paused, |el| {
                            el.child(pill("paused by you", Token::SidebarForeground, theme))
                        })
                        .when_some(derive::quest_side_pill(q), |el, (label, tone)| {
                            el.child(pill(label, tone, theme))
                        }),
                ),
        )
        .when(!q.prs.is_empty(), |el| {
            el.child(
                v_flex()
                    .flex_none()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Objectives"),
                    )
                    .children(q.prs.iter().map(|pr| objective(pr, theme))),
            )
        })
}

/// `#1842 ▮▮▮▯`: opened, CI green, approved, merged.
pub(super) fn objective(pr: &PullRequest, theme: &Theme) -> Div {
    let (filled, tone) = screens::objective(pr);
    let fill = color(tone, theme);
    let fill = if tone == Token::MutedForeground {
        theme.sidebar_foreground
    } else {
        fill
    };
    h_flex()
        .gap_1()
        .items_center()
        .child(
            div()
                .w(px(44.))
                .text_xs()
                .font_family(theme.mono_font_family.clone())
                .child(format!("#{}", pr.num)),
        )
        .children((0..4).map(|i| {
            div()
                .w(px(16.))
                .h(px(6.))
                .rounded(px(2.))
                .bg(if i < filled { fill } else { theme.muted })
        }))
}

/// Seven labelled segments, plus the CI summary on the right.
pub(super) fn stage_track(q: &Quest, theme: &Theme) -> Div {
    let tones = screens::stage_track(q);
    let current = orchestrator_core::text::stage_index(q.stage);
    let closed = q.stage == Stage::Closed;
    h_flex()
        .gap_3()
        .items_end()
        .child(
            h_flex()
                .flex_1()
                .gap_1()
                .children(
                    Stage::ALL
                        .iter()
                        .zip(tones)
                        .enumerate()
                        .map(|(i, (stage, tone))| {
                            v_flex()
                                .flex_1()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .when(i == current, |el| {
                                            el.font_weight(FontWeight::SEMIBOLD)
                                        })
                                        .when(i != current, |el| {
                                            el.text_color(theme.muted_foreground)
                                        })
                                        // Closed without merging: the last step says so.
                                        .child(if closed && *stage == Stage::Merged {
                                            Stage::Closed.label()
                                        } else {
                                            stage.label()
                                        }),
                                )
                                .child(div().h(px(6.)).rounded(px(3.)).bg(match tone {
                                    Token::Border => theme.muted,
                                    other => color(other, theme),
                                }))
                        }),
                ),
        )
        .when_some(screens::ci_summary(q), |el, (text, tone)| {
            el.child(pill(text, tone, theme))
        })
}

/// Events down a 1 px line: time · tone dot · verb and text · by.
pub(super) fn event_list(
    s: &Snapshot,
    events: &[&orchestrator_core::model::QuestEvent],
    theme: &Theme,
) -> Div {
    v_flex()
        .pl_2()
        .border_l_1()
        .border_color(theme.border)
        .gap_2()
        .when(events.is_empty(), |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Nothing yet."),
            )
        })
        .children(events.iter().map(|e| {
            let tone = text::event_tone(e);
            let accent = match tone {
                Token::SidebarForeground => theme.foreground,
                other => color(other, theme),
            };
            v_flex()
                .gap(px(1.))
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .text_xs()
                        .child(
                            div()
                                .font_family(theme.mono_font_family.clone())
                                .text_color(theme.muted_foreground)
                                .child(text::clock(e.at)),
                        )
                        .child(div().size(px(6.)).rounded_full().bg(color(tone, theme)))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(accent)
                                .child(e.verb.clone()),
                        ),
                )
                .child(div().text_sm().child(e.text.clone()))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(text::actor_text(s, &e.by)),
                )
        }))
}

/// The orchestrator's log for the quest: dispatched, where it went and why, what it waits
/// for, workers that couldn't start.
pub(super) fn dispatch_log(s: &Snapshot, q: &Quest, theme: &Theme) -> Div {
    let events: Vec<&orchestrator_core::model::QuestEvent> = q.events.iter().take(12).collect();
    v_flex()
        .p_3()
        .gap_2()
        .rounded(px(12.))
        .bg(theme.sidebar)
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("{} · dispatch log", crate::words::words().captain)),
        )
        .child(event_list(s, &events, theme))
}

pub(crate) fn status_label(status: WorkerStatus) -> &'static str {
    match status {
        WorkerStatus::Queued => "starting",
        WorkerStatus::Running => "working",
        WorkerStatus::WaitingApproval => "waiting for approval",
        WorkerStatus::WaitingDecision => "waiting for an answer",
        WorkerStatus::PausedBudget => "paused: budget",
        WorkerStatus::PausedByUser => "paused by you",
        WorkerStatus::Conflict => "conflict",
        WorkerStatus::Completed => "done",
        WorkerStatus::Terminated => "stopped",
        WorkerStatus::Failed => "failed",
    }
}

/// The pull requests, narrow enough to sit beside the activity: number and repo, branch,
/// then CI · CodeRabbit · merge.
pub(super) fn pr_list(q: &Quest, theme: &Theme) -> Div {
    let mono = theme.mono_font_family.clone();
    let rows = screens::pr_rows(q);
    v_flex()
        .gap_2()
        .child(section_title("Pull requests", theme))
        .child(
            v_flex()
                .p_2()
                .gap_2()
                .rounded(px(12.))
                .bg(theme.sidebar)
                .when(rows.is_empty(), |el| {
                    el.child(
                        div()
                            .p_1()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "None yet. They show here once {} opens one.",
                                crate::words::words().a_bot()
                            )),
                    )
                })
                .children(rows.into_iter().map(|r| {
                    let row = v_flex().gap_1().p_1();
                    match r {
                        PrRow::Pr(pr) => {
                            let (ci, ci_tone) = ci_cell(pr.ci);
                            let (cr, cr_tone) = review_cell(pr);
                            let (merge, merge_tone) = screens::merge_state(pr);
                            row.child(
                                h_flex()
                                    .gap_2()
                                    .text_sm()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(format!("#{}", pr.num)),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_color(theme.muted_foreground)
                                            .child(pr.repo.clone()),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .min_w_0()
                                    .text_xs()
                                    .child(
                                        div()
                                            .truncate()
                                            .font_family(mono.clone())
                                            .child(pr.branch.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_color(identity(&pr.coordinator, theme))
                                            .child(pr.coordinator.clone()),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .flex_wrap()
                                    .child(pill(format!("CI {ci}"), ci_tone, theme))
                                    .child(pill(cr, cr_tone, theme))
                                    .child(pill(merge, merge_tone, theme)),
                            )
                        }
                        PrRow::NoPr(c) => row.child(
                            h_flex()
                                .gap_2()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(div().text_color(identity(c, theme)).child(c.to_string()))
                                .child("no PR yet"),
                        ),
                    }
                })),
        )
}
