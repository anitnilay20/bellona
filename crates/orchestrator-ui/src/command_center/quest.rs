//! Quest detail (§6D): the header with objectives, the stage track, what's waiting on the
//! user (answerable here), what each agent on it is doing (the orchestrator's dispatch log,
//! then each coordinator's workers with their live output), the pull requests beside
//! that, and the quest's actions in the top bar.

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    list::ListItem,
    popover::Popover,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    coordinators,
    derive::{self, Token},
    model::{
        Actor, CiState, NeedAnswer, PullRequest, Quest, ReviewState, Snapshot, Stage, UnixSecs,
        WorkerStatus,
    },
    runtime::{PauseScope, QuestCommand},
    screens::{self, PrRow},
    text,
};

use super::{CommandCenter, Screen};

/// Coordinators the Reassign menu lists at once.
const REASSIGN_ROWS: usize = 40;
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
        let cancelled = q.side == Some(orchestrator_core::model::SideState::Cancelled);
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
            // Finished, and nothing more to do with it: closing takes it off the open work.
            .when(
                q.stage >= Stage::Review && !q.stage.is_done() && !cancelled,
                |el| {
                    let quest = q.id.clone();
                    el.child(
                        Button::new("quest-close")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Check)
                            .label("Close")
                            .tooltip("Done with it: take it off the open work without merging")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.quest_command(&quest, QuestCommand::Close, cx);
                            })),
                    )
                },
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
            QuestCommand::Close => "Quest closed".to_string(),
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
                        .cursor_pointer()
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

    /// For each coordinator on the quest, the others in its project that could take over:
    /// the closest matches to the task first, narrowed by the search field (a project can
    /// have hundreds of coordinators).
    fn reassign_menu(
        &self,
        s: &Snapshot,
        q: &Quest,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Popover {
        let this = cx.entity().downgrade();
        let quest = q.id.clone();
        let query = self.reassign_filter.read(cx).value().trim().to_lowercase();
        let options: Vec<(String, Vec<String>, usize)> = q
            .coordinators
            .iter()
            .map(|from| {
                let all = screens::reassign_candidates(s, q, from);
                let project = s.coordinator(from).map_or("", |c| c.project.as_str());
                let mut ranked: Vec<String> =
                    coordinators::suggest(s, project, &q.title, REASSIGN_ROWS)
                        .into_iter()
                        .filter(|c| all.iter().any(|a| a.id == c.id))
                        .map(|c| c.id.clone())
                        .collect();
                let mut rest: Vec<String> = all
                    .iter()
                    .map(|c| c.id.clone())
                    .filter(|id| !ranked.contains(id))
                    .collect();
                rest.sort();
                ranked.extend(rest);
                let matching: Vec<String> = ranked
                    .into_iter()
                    .filter(|id| {
                        query.is_empty()
                            || id.to_lowercase().contains(&query)
                            || s.coordinator(id)
                                .is_some_and(|c| c.title.to_lowercase().contains(&query))
                    })
                    .collect();
                let hidden = matching.len().saturating_sub(REASSIGN_ROWS);
                let shown = matching.into_iter().take(REASSIGN_ROWS).collect();
                (from.clone(), shown, hidden)
            })
            .collect();
        let many = options.iter().any(|(_, to, hidden)| to.len() + hidden > 8) || !query.is_empty();
        let unassigned = q.coordinators.is_empty();
        let filter = self.reassign_filter.clone();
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
                    .w(px(280.))
                    .when(unassigned, |el| {
                        el.child(div().p_2().text_sm().text_color(muted).child(
                            "No coordinator has this yet. Pick one under \u{201c}Waiting for you\u{201d} \
                             on this page, or in the Inbox.",
                        ))
                    })
                    .when(many, |el| {
                        el.child(div().p_1().child(Input::new(&filter).small().cleanable(true)))
                    })
                    .child(
                        v_flex()
                            .id("quest-reassign-list")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .children(options.iter().map(|(from, to, hidden)| {
                                v_flex()
                                    .child(
                                        div()
                                            .px_2()
                                            .pt_1()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(format!("Hand {from}'s part to"))
                                            .when(to.is_empty(), |el| {
                                                el.child(" · no one else matches")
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
                                        ))).cursor_pointer()
                                        .px_2()
                                        .py_1()
                                        .on_click(move |_, window, cx| {
                                            popover.update(cx, |p, cx| p.dismiss(window, cx));
                                            let command = command.clone();
                                            let _ = this.update(cx, |this, cx| {
                                                this.quest_command(&quest, command, cx)
                                            });
                                        })
                                        .child(div().text_sm().truncate().child(to.clone()))
                                    }))
                                    .when(*hidden > 0, |el| {
                                        el.child(
                                            div()
                                                .px_2()
                                                .py_1()
                                                .text_xs()
                                                .text_color(muted)
                                                .child(format!("{hidden} more: search to narrow")),
                                        )
                                    })
                            })),
                    )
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
            .children(self.quest_waiting(s, q, now, theme, cx))
            .child(
                h_flex()
                    .gap_4()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_3()
                            .child(section_title("Activity", theme))
                            .child(dispatch_log(s, q, theme))
                            .children(self.quest_agents(s, q, now, theme, cx)),
                    )
                    .child(
                        v_flex()
                            .w(px(360.))
                            .flex_none()
                            .gap_3()
                            .child(pr_list(q, theme)),
                    ),
            )
            .child(self.quest_actions(s, q, now, cx))
            .into_any_element()
    }

    /// What blocks the quest on the user, with its choices as buttons: picking one answers
    /// it here.
    fn quest_waiting(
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
                .border_1()
                .border_color(theme.warning.opacity(0.6))
                .bg(theme.warning.opacity(0.08))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(pill("Waiting for you", Token::Warn, theme))
                        .when_some(need.why.text.clone(), |el, why| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(why),
                            )
                        }),
                )
                .child(div().text_sm().child(need.question.clone()))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .children(need.options.iter().enumerate().map(|(i, option)| {
                            let id = id.clone();
                            Button::new(SharedString::from(format!("quest-need-{i}")))
                                .small()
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
                                .small()
                                .ghost()
                                .label("Reply in the Inbox…")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_inbox_at(Some(&id), cx);
                                    window.focus(&this.needs_focus, cx);
                                }))
                        }),
                ),
        )
    }

    /// One card per coordinator on the quest, each worker in it with what its agent is
    /// writing, live. Nothing yet: why not.
    fn quest_agents(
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
                    .border_1()
                    .border_color(theme.border)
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

    fn coordinator_card(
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
        v_flex()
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
                        el.child(pill("other orchestrator", Token::MutedForeground, theme))
                    })
                    .when(coordinator.is_some() && !linked, |el| {
                        el.child(
                            Button::new(SharedString::from(format!("quest-open-{id}")))
                                .xsmall()
                                .ghost()
                                .label("Open coordinator")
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
                v_flex()
                    .gap_1p5()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .font_family(theme.mono_font_family.clone())
                                    .child(w.slug.clone()),
                            )
                            .child(pill(status_label(status), status_tone(status), theme))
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
                                .xsmall()
                                .outline()
                                .label("Open chat")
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
                                    .map(|line| super::worker::history_line(line, theme)),
                            ),
                    )
            }))
            .when(!events.is_empty(), |el| {
                el.child(
                    v_flex()
                        .gap_1()
                        .pt_2()
                        .border_t_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Events"),
                        )
                        .child(event_list(s, &events, theme)),
                )
            })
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

fn section_title(text: &'static str, theme: &Theme) -> Div {
    div()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.foreground)
        .child(text)
}

/// The orchestrator's log for the quest: dispatched, where it went and why, what it waits
/// for, workers that couldn't start.
fn dispatch_log(s: &Snapshot, q: &Quest, theme: &Theme) -> Div {
    let events: Vec<&orchestrator_core::model::QuestEvent> = q.events.iter().take(12).collect();
    v_flex()
        .p_3()
        .gap_2()
        .rounded(px(12.))
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("Orchestrator · dispatch log"),
        )
        .child(event_list(s, &events, theme))
}

pub(super) fn status_label(status: WorkerStatus) -> &'static str {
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

pub(super) fn status_tone(status: WorkerStatus) -> Token {
    match status {
        WorkerStatus::Running => Token::Info,
        WorkerStatus::Completed => Token::Ok,
        WorkerStatus::Failed | WorkerStatus::Conflict => Token::Bad,
        s if s.is_waiting() => Token::Warn,
        _ => Token::MutedForeground,
    }
}

/// The pull requests, narrow enough to sit beside the activity: number and repo, branch,
/// then CI · CodeRabbit · merge.
fn pr_list(q: &Quest, theme: &Theme) -> Div {
    let mono = theme.mono_font_family.clone();
    let rows = screens::pr_rows(q);
    v_flex()
        .gap_2()
        .child(section_title("Pull requests", theme))
        .child(
            v_flex()
                .p_2()
                .gap_1()
                .rounded(px(12.))
                .border_1()
                .border_color(theme.border)
                .when(rows.is_empty(), |el| {
                    el.child(
                        div()
                            .p_1()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("None yet. They show here once a worker opens one."),
                    )
                })
                .children(rows.into_iter().enumerate().map(|(i, r)| {
                    let row = v_flex()
                        .gap_1()
                        .p_1()
                        .when(i > 0, |el| el.border_t_1().border_color(theme.border));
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
