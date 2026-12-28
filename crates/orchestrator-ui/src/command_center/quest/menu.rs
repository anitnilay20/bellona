//! The quest screen's controls and More menu.

use super::*;
use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;

impl CommandCenter {
    /// The top bar's controls on a screen over Home: the quest's actions on Quest detail.
    pub(crate) fn screen_controls(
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
                    .sm()
                    .quiet()
                    .ghost()
                    .icon(IconName::Settings)
                    .label("Boundaries")
                    .tooltip("Change its folders, guards and brief")
                    .cursor_pointer()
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
                    .sm()
                    .quiet()
                    .ghost()
                    .icon(if paused {
                        IconName::Play
                    } else {
                        IconName::Pause
                    })
                    .label(if paused { "Resume" } else { "Pause" })
                    .tooltip(if paused {
                        format!("Resume this quest's {}", crate::words::words().bots())
                    } else {
                        format!(
                            "Hold this quest's {} where they are",
                            crate::words::words().bots()
                        )
                    })
                    .cursor_pointer()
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
                            .sm()
                            .quiet()
                            .ghost()
                            .icon(IconName::Check)
                            .label("Close")
                            .tooltip("Done with it: take it off the open work without merging")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.quest_command(&quest, QuestCommand::Close, cx);
                            })),
                    )
                },
            )
            .when(q.stage < Stage::Merged && !cancelled, |el| {
                el.child(self.quest_more_menu(s, q, theme, cx))
            })
    }

    /// The quest's ⋯ menu: Move ahead / behind queued work, Reassign coordinator… (the
    /// coordinators that could take each part, closest matches first, narrowed by search:
    /// a project can have hundreds), and Cancel quest… (in `bad`, asks once: workers stop
    /// and PRs close).
    pub(super) fn quest_more_menu(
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
        let bad = color(Token::Bad, theme);
        Popover::new("quest-more")
            .p(px(4.))
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("quest-more-button").icon_sm().dim()
                    .ghost()
                    .icon(IconName::Ellipsis)
                    .tooltip("More: reprioritize, reassign, cancel")
                    .cursor_pointer(),
            )
            .content(bellona_components::motion::menu_content("quest-more-in", false, move |_, window, cx| {
                let popover = cx.entity();
                let mode = window.use_keyed_state("quest-more-mode", cx, |_, _| MoreMenu::List);
                let current = *mode.read(cx);
                // A row that runs a quest command and closes the menu.
                let command_row = |id: SharedString, label: String, command: QuestCommand| {
                    let (this, popover, quest) = (this.clone(), popover.clone(), quest.clone());
                    ListItem::new(id)
                        .cursor_pointer()
                        .px_2()
                        .py_1()
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |p, cx| p.dismiss(window, cx));
                            let command = command.clone();
                            let _ = this.update(cx, |this, cx| {
                                this.quest_command(&quest, command, cx)
                            });
                        })
                        .child(div().text_sm().truncate().child(label))
                };
                // A row that switches what the menu shows.
                let go = |id: &'static str, label: SharedString, to: MoreMenu, tint: Option<Hsla>| {
                    let mode = mode.clone();
                    ListItem::new(id)
                        .cursor_pointer()
                        .px_2()
                        .py_1()
                        .on_click(move |_, _, cx| {
                            mode.update(cx, |m, cx| {
                                *m = to;
                                cx.notify();
                            });
                        })
                        .child(
                            div()
                                .text_sm()
                                .when_some(tint, |el, c| el.text_color(c))
                                .child(label),
                        )
                };
                match current {
                    MoreMenu::List => v_flex()
                        .w(px(240.))
                        .child(command_row(
                            "quest-first".into(),
                            "Move ahead of queued work".into(),
                            QuestCommand::Reprioritize { first: true },
                        ))
                        .child(command_row(
                            "quest-last".into(),
                            "Move behind queued work".into(),
                            QuestCommand::Reprioritize { first: false },
                        ))
                        .child(go(
                            "quest-reassign",
                            format!("Reassign {}…", crate::words::words().mate).into(),
                            MoreMenu::Reassign,
                            None,
                        ))
                        .child(go("quest-cancel", "Cancel quest…".into(), MoreMenu::Cancel, Some(bad))),
                    MoreMenu::Reassign => v_flex()
                        .w(px(280.))
                        .child(go("quest-more-back", "‹ Back".into(), MoreMenu::List, Some(muted)))
                        .when(unassigned, |el| {
                            el.child(div().p_2().text_sm().text_color(muted).child(
                                "No coordinator has this yet. Pick one under \u{201c}Waiting for you\u{201d} \
                                 on this page, or in the Inbox.",
                            ))
                        })
                        .when(many, |el| {
                            el.child(div().p_1().child(Input::new(&filter).field_sm().small().cleanable(true)))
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
                                            command_row(
                                                SharedString::from(format!(
                                                    "quest-reassign-{from}-{to}"
                                                )),
                                                to.clone(),
                                                QuestCommand::Reassign {
                                                    from: from.clone(),
                                                    to: to.clone(),
                                                },
                                            )
                                        }))
                                        .when(*hidden > 0, |el| {
                                            el.child(
                                                div()
                                                    .px_2()
                                                    .py_1()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(format!(
                                                        "{hidden} more: search to narrow"
                                                    )),
                                            )
                                        })
                                })),
                        ),
                    MoreMenu::Cancel => {
                        let (this, quest, popover) = (this.clone(), quest.clone(), popover.clone());
                        v_flex()
                            .w(px(240.))
                            .p_1p5()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Cancel this quest?"),
                            )
                            .child(div().text_xs().text_color(muted).child(format!(
                                "Its {} stop and its open PRs close. Merged work stays.",
                                crate::words::words().bots()
                            )))
                            .child(
                                h_flex()
                                    .gap_1()
                                    .justify_end()
                                    .child(go("quest-cancel-back", "Keep it".into(), MoreMenu::List, None))
                                    .child(
                                        Button::new("quest-cancel-confirm").sm()
                                            .danger()
                                            .label("Cancel quest")
                                            .cursor_pointer()
                                            .on_click(move |_, window, cx| {
                                                popover.update(cx, |p, cx| p.dismiss(window, cx));
                                                let _ = this.update(cx, |this, cx| {
                                                    this.quest_command(
                                                        &quest,
                                                        QuestCommand::Cancel,
                                                        cx,
                                                    )
                                                });
                                            }),
                                    ),
                            )
                    }
                }
            }))
    }
}
