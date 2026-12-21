//! Quest detail (§6D): the header with objectives, the stage track, one column per
//! coordinator with its events, the PR table, and the quest's actions in the top bar.

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    list::ListItem,
    popover::Popover,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::{self, Token},
    model::{CiState, PullRequest, Quest, ReviewState, Snapshot, Stage, UnixSecs, WorkerStatus},
    runtime::{PauseScope, QuestCommand},
    screens::{self, PrRow},
    text,
};

use super::{CommandCenter, Screen};
use crate::components::{CoordinatorAvatar, color, identity, mono_chip, pill};

impl CommandCenter {
    /// The top bar's controls on a screen over Home: the quest's actions on Quest detail.
    pub(super) fn screen_controls(
        &self,
        s: &Snapshot,
        screen: &Screen,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let controls = h_flex().flex_none().gap_1().items_center();
        if let Screen::Coordinator(id) = screen {
            let id = id.clone();
            return controls.child(
                Button::new("coordinator-guards")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Settings)
                    .label("Boundaries")
                    .tooltip("Change its folders, guards and brief")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit_coordinator(&id, window, cx)
                    })),
            );
        }
        let Screen::Quest(id) = screen else {
            return controls;
        };
        let Some(q) = s.quest(id) else {
            return controls;
        };
        let paused = q.paused;
        let quest = q.id.clone();
        let cancelled = q.side == Some(orchestrator_core::model::SideState::Failed);
        controls
            .child(
                Button::new("quest-pause")
                    .xsmall()
                    .ghost()
                    .icon(if paused {
                        IconName::Play
                    } else {
                        IconName::Pause
                    })
                    .label(if paused { "Resume" } else { "Pause" })
                    .tooltip(if paused {
                        "Resume this quest's workers"
                    } else {
                        "Hold this quest's workers where they are"
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let scope = PauseScope::Quest(quest.clone());
                        this.run(cx, |rt| {
                            if paused {
                                rt.resume(scope)
                            } else {
                                rt.pause(scope)
                            }
                        });
                    })),
            )
            .when(q.stage < Stage::Merged && !cancelled, |el| {
                el.child(self.reprioritize_menu(q, cx))
                    .child(self.reassign_menu(s, q, theme, cx))
                    .child(self.cancel_menu(q, theme, cx))
            })
    }

    fn quest_command(&mut self, quest: &str, command: QuestCommand, cx: &mut Context<Self>) {
        let done = match &command {
            QuestCommand::Reprioritize { first: true } => "Moved ahead of queued work".into(),
            QuestCommand::Reprioritize { first: false } => "Moved behind queued work".into(),
            QuestCommand::Reassign { from, to } => format!("{from}'s part handed to {to}"),
            QuestCommand::Cancel => "Quest cancelled".to_string(),
        };
        if self.run(cx, |rt| rt.quest_command(quest, command)) {
            self.show_toast(done, cx);
        }
    }

    fn reprioritize_menu(&self, q: &Quest, cx: &mut Context<Self>) -> Popover {
        let this = cx.entity().downgrade();
        let quest = q.id.clone();
        Popover::new("quest-reprioritize")
            .p(px(4.))
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("quest-reprioritize-button")
                    .xsmall()
                    .ghost()
                    .label("Reprioritize")
                    .dropdown_caret(true),
            )
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let item = |id: &'static str, label: &'static str, first: bool| {
                    let (this, popover, quest) = (this.clone(), popover.clone(), quest.clone());
                    ListItem::new(id)
                        .px_2()
                        .py_1()
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |p, cx| p.dismiss(window, cx));
                            let _ = this.update(cx, |this, cx| {
                                this.quest_command(&quest, QuestCommand::Reprioritize { first }, cx)
                            });
                        })
                        .child(div().text_sm().child(label))
                };
                v_flex()
                    .w(px(220.))
                    .child(item("quest-first", "Move ahead of queued work", true))
                    .child(item("quest-last", "Move behind queued work", false))
            })
    }

    /// For each coordinator on the quest, the others in its project that could take over.
    fn reassign_menu(
        &self,
        s: &Snapshot,
        q: &Quest,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Popover {
        let this = cx.entity().downgrade();
        let quest = q.id.clone();
        let options: Vec<(String, Vec<String>)> = q
            .coordinators
            .iter()
            .map(|from| {
                let to = screens::reassign_candidates(s, q, from)
                    .into_iter()
                    .map(|c| c.id.clone())
                    .collect();
                (from.clone(), to)
            })
            .collect();
        let muted = theme.muted_foreground;
        Popover::new("quest-reassign")
            .p(px(4.))
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("quest-reassign-button")
                    .xsmall()
                    .ghost()
                    .label("Reassign coordinator")
                    .dropdown_caret(true),
            )
            .content(move |_, _, cx| {
                let popover = cx.entity();
                v_flex()
                    .id("quest-reassign-list")
                    .w(px(240.))
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .children(options.iter().map(|(from, to)| {
                        v_flex()
                            .child(
                                div()
                                    .px_2()
                                    .pt_1()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(format!("Hand {from}'s part to"))
                                    .when(to.is_empty(), |el| {
                                        el.child(" · no one else in its project")
                                    }),
                            )
                            .children(to.iter().map(|to| {
                                let (this, popover, quest) =
                                    (this.clone(), popover.clone(), quest.clone());
                                let command = QuestCommand::Reassign {
                                    from: from.clone(),
                                    to: to.clone(),
                                };
                                ListItem::new(SharedString::from(format!(
                                    "quest-reassign-{from}-{to}"
                                )))
                                .px_2()
                                .py_1()
                                .on_click(move |_, window, cx| {
                                    popover.update(cx, |p, cx| p.dismiss(window, cx));
                                    let command = command.clone();
                                    let _ = this.update(cx, |this, cx| {
                                        this.quest_command(&quest, command, cx)
                                    });
                                })
                                .child(div().text_sm().child(to.clone()))
                            }))
                    }))
            })
    }

    /// Cancel asks once: workers stop and PRs close.
    fn cancel_menu(&self, q: &Quest, theme: &Theme, cx: &mut Context<Self>) -> Popover {
        let this = cx.entity().downgrade();
        let quest = q.id.clone();
        let muted = theme.muted_foreground;
        Popover::new("quest-cancel")
            .p(px(10.))
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("quest-cancel-button")
                    .xsmall()
                    .ghost()
                    .label("Cancel quest"),
            )
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let (this, quest) = (this.clone(), quest.clone());
                v_flex()
                    .w(px(240.))
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Cancel this quest?"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Its workers stop and its open PRs close. Merged work stays."),
                    )
                    .child(
                        h_flex().justify_end().child(
                            Button::new("quest-cancel-confirm")
                                .xsmall()
                                .danger()
                                .label("Cancel quest")
                                .on_click(move |_, window, cx| {
                                    popover.update(cx, |p, cx| p.dismiss(window, cx));
                                    let _ = this.update(cx, |this, cx| {
                                        this.quest_command(&quest, QuestCommand::Cancel, cx)
                                    });
                                }),
                        ),
                    )
            })
    }

    pub(super) fn quest_view(
        &self,
        s: &Snapshot,
        id: &str,
        now: UnixSecs,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(q) = s.quest(id) else {
            return missing("This quest is gone.", theme);
        };
        v_flex()
            .id("quest")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap_4()
            .child(quest_header(s, q, theme))
            .child(stage_track(q, theme))
            .child(self.quest_columns(s, q, theme, cx))
            .child(pr_table(q, theme))
            .child(self.quest_actions(s, q, now, cx))
            .into_any_element()
    }

    fn quest_columns(&self, s: &Snapshot, q: &Quest, theme: &Theme, cx: &mut Context<Self>) -> Div {
        h_flex()
            .gap_3()
            .items_start()
            .children(screens::quest_columns(s, q).into_iter().map(|(c, events)| {
                let coordinator = s.coordinator(c);
                let linked = coordinator
                    .and_then(|c| s.project(&c.project))
                    .is_some_and(|p| p.linked);
                let agent =
                    coordinator.map_or(String::new(), |c| text::agent_name(&c.agent).to_string());
                let workers = coordinator.map_or(0, |c| {
                    c.workers
                        .iter()
                        .filter(|w| w.quest.as_deref() == Some(q.id.as_str()))
                        .count()
                });
                let accent = identity(c, theme);
                let id = c.to_string();
                v_flex()
                    .flex_1()
                    .min_w(px(220.))
                    .p_3()
                    .gap_2()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(accent.opacity(0.6))
                    .when(linked, |el| el.border_dashed())
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(CoordinatorAvatar::new(c, px(24.)))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(accent)
                                            .child(c.to_string()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(format!(
                                                "{agent} · {workers} {}",
                                                if workers == 1 { "worker" } else { "workers" }
                                            )),
                                    ),
                            )
                            .when(linked, |el| {
                                el.child(pill("other orchestrator", Token::MutedForeground, theme))
                            })
                            .when(coordinator.is_some() && !linked, |el| {
                                el.child(
                                    Button::new(SharedString::from(format!("quest-open-{id}")))
                                        .xsmall()
                                        .ghost()
                                        .label("Open")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_coordinator(id.clone(), cx)
                                        })),
                                )
                            }),
                    )
                    .child(event_list(s, &events, theme))
            }))
    }

    fn quest_actions(&self, s: &Snapshot, q: &Quest, now: UnixSecs, cx: &mut Context<Self>) -> Div {
        // The worker to open: a waiting or running one on this quest, else any.
        let worker = s
            .workers()
            .filter(|(_, w)| w.quest.as_deref() == Some(q.id.as_str()))
            .min_by_key(|(c, w)| match derive::effective_status(s, c, w) {
                st if st.is_waiting() => 0,
                WorkerStatus::Running => 1,
                st if st.is_finished() => 3,
                _ => 2,
            })
            .map(|(c, w)| (c.id.clone(), w.slug.clone()));
        let need = screens::quest_need(s, q, now).map(|n| n.id.clone());
        h_flex()
            .gap_2()
            .when_some(worker, |el, (c, w)| {
                el.child(
                    Button::new("quest-open-worker")
                        .small()
                        .outline()
                        .label(format!("Open {w} chat"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_worker(c.clone(), w.clone(), cx)
                        })),
                )
            })
            .when_some(need, |el, need| {
                el.child(
                    Button::new("quest-answer")
                        .small()
                        .primary()
                        .label("Answer the blocking question")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_inbox_at(Some(&need), cx);
                            window.focus(&this.needs_focus, cx);
                        })),
                )
            })
    }
}

/// A screen whose subject has gone (a cancelled quest, a removed coordinator).
pub(super) fn missing(text: &'static str, theme: &Theme) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_sm()
        .text_color(theme.muted_foreground)
        .child(text)
        .into_any_element()
}

/// Title, source, projects, started · spend, the paused pill; objectives on the right.
fn quest_header(s: &Snapshot, q: &Quest, theme: &Theme) -> Div {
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
                        .child(pill(
                            format!("{:?} · {}", q.source_kind, q.source),
                            Token::Info,
                            theme,
                        ))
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
fn objective(pr: &PullRequest, theme: &Theme) -> Div {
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
fn stage_track(q: &Quest, theme: &Theme) -> Div {
    let tones = screens::stage_track(q);
    let current = Stage::ALL.iter().position(|s| *s == q.stage).unwrap_or(0);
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
                                        .child(stage.label()),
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
fn event_list(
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

fn ci_cell(ci: CiState) -> (&'static str, Token) {
    match ci {
        CiState::Green => ("passing", Token::Ok),
        CiState::Failing => ("failing", Token::Bad),
        CiState::Pending => ("running", Token::MutedForeground),
    }
}

fn review_cell(pr: &PullRequest) -> (String, Token) {
    match pr.review {
        ReviewState::Approved => ("approved".into(), Token::Ok),
        ReviewState::Pending => ("pending".into(), Token::MutedForeground),
        ReviewState::ChangesRequested => (
            match pr.findings {
                Some(n) => format!("changes requested · {n}"),
                None => "changes requested".into(),
            },
            Token::MutedForeground,
        ),
    }
}

/// PR · Repo · Branch (and coordinator) · CI · CodeRabbit · Merge. Parts without a PR yet
/// are a muted row.
fn pr_table(q: &Quest, theme: &Theme) -> Div {
    const WIDTHS: [f32; 6] = [64., 170., 0., 90., 150., 120.];
    let cell = |ix: usize| {
        let el = div().min_w_0().px_2();
        if WIDTHS[ix] == 0. {
            el.flex_1()
        } else {
            el.w(px(WIDTHS[ix])).flex_none()
        }
    };
    let row = || {
        h_flex()
            .py_1p5()
            .items_center()
            .border_t_1()
            .border_color(theme.border)
            .text_sm()
    };
    let header = h_flex()
        .pb_1()
        .text_xs()
        .text_color(theme.muted_foreground)
        .children(
            ["PR", "Repo", "Branch", "CI checks", "CodeRabbit", "Merge"]
                .into_iter()
                .enumerate()
                .map(|(ix, h)| cell(ix).child(h)),
        );
    let mono = theme.mono_font_family.clone();
    v_flex()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child("Pull requests"),
        )
        .child(
            v_flex()
                .p_2()
                .rounded(px(12.))
                .border_1()
                .border_color(theme.border)
                .child(header)
                .children(screens::pr_rows(q).into_iter().map(|r| {
                    match r {
                        PrRow::Pr(pr) => {
                            let (ci, ci_tone) = ci_cell(pr.ci);
                            let (cr, cr_tone) = review_cell(pr);
                            let (merge, merge_tone) = screens::merge_state(pr);
                            row()
                                .child(cell(0).child(format!("#{}", pr.num)))
                                .child(
                                    cell(1)
                                        .truncate()
                                        .text_color(theme.muted_foreground)
                                        .child(pr.repo.clone()),
                                )
                                .child(
                                    cell(2).child(
                                        h_flex()
                                            .gap_2()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .truncate()
                                                    .font_family(mono.clone())
                                                    .text_xs()
                                                    .child(pr.branch.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .text_xs()
                                                    .text_color(identity(&pr.coordinator, theme))
                                                    .child(pr.coordinator.clone()),
                                            ),
                                    ),
                                )
                                .child(cell(3).child(pill(ci, ci_tone, theme)))
                                .child(cell(4).child(pill(cr, cr_tone, theme)))
                                .child(cell(5).child(pill(merge, merge_tone, theme)))
                        }
                        PrRow::NoPr(c) => row()
                            .text_color(theme.muted_foreground)
                            .child(cell(0).child("—"))
                            .child(cell(1).child("—"))
                            .child(
                                cell(2).child(
                                    h_flex().gap_2().child("no PR yet").child(
                                        div()
                                            .text_xs()
                                            .text_color(identity(c, theme))
                                            .child(c.to_string()),
                                    ),
                                ),
                            )
                            .child(cell(3))
                            .child(cell(4))
                            .child(cell(5)),
                    }
                })),
        )
}
