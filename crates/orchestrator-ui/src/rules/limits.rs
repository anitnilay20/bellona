//! Budgets, limits, level-ups, autonomy and accounts.

use super::*;
use bellona_components::DesignButton as _;

impl RulesView {
    /// Changes `scope`'s budget with `f`, adding it at no cap first. A budget left without
    /// a cap is dropped.
    pub(super) fn edit_budget(
        &mut self,
        scope: String,
        label: String,
        f: fn(&mut Budget),
        cx: &mut Context<Self>,
    ) {
        self.update_policy(cx, |p| {
            let ix = match p.budgets.iter().position(|b| b.scope == scope) {
                Some(ix) => ix,
                None => {
                    p.budgets.push(Budget {
                        scope,
                        label,
                        cap_usd: 0.0,
                        used_usd: 0.0,
                        pause: true,
                    });
                    p.budgets.len() - 1
                }
            };
            f(&mut p.budgets[ix]);
            p.budgets.retain(|b| b.cap_usd > 0.0);
        });
    }

    /// Changes the shown project's policy with `f`.
    pub(super) fn update_policy(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut ProjectPolicy),
    ) {
        let Some(store) = Store::global(cx).cloned() else {
            return;
        };
        let policy = {
            let s = store.read();
            let Some(project) = self.project_id(&s) else {
                return;
            };
            let mut policy = s.policy(&project);
            f(&mut policy);
            policy
        };
        self.run("Saved", cx, |rt| rt.set_policy(policy));
    }

    pub(super) fn budgets(
        &self,
        s: &Snapshot,
        policy: &ProjectPolicy,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        // The project, with or without a cap, then every other capped scope.
        let mut scopes: Vec<(String, String)> = vec![(
            policy.project.clone(),
            s.project(&policy.project)
                .map_or(policy.project.clone(), |p| p.name.clone()),
        )];
        for b in &policy.budgets {
            if !scopes.iter().any(|(id, _)| *id == b.scope) {
                scopes.push((b.scope.clone(), b.label.clone()));
            }
        }
        let header = h_flex()
            .gap_3()
            .py_1()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(div().w(px(150.)).child("Scope"))
            .child(div().w(px(150.)).child("Daily cap"))
            .child(div().w(px(190.)).child("Used today"))
            .child(div().child("On limit"));
        let this = cx.entity().downgrade();
        v_flex()
            .child(header)
            .children(scopes.into_iter().enumerate().map(|(ix, (scope, label))| {
                let budget = policy.budgets.iter().find(|b| b.scope == scope).cloned();
                let edit = |f: fn(&mut Budget)| {
                    let (scope, label) = (scope.clone(), label.clone());
                    cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                        this.edit_budget(scope.clone(), label.clone(), f, cx)
                    })
                };
                let cap = budget.as_ref().map_or(0.0, |b| b.cap_usd);
                let used = budget.as_ref().map_or(0.0, |b| b.used_usd);
                let pct = if cap > 0.0 {
                    ((used / cap) * 100.0).round().clamp(0.0, 100.0) as u8
                } else {
                    0
                };
                let fill = color(
                    if pct >= 90 {
                        Token::Bad
                    } else if pct >= 70 {
                        Token::Warn
                    } else {
                        Token::Ok
                    },
                    theme,
                );
                h_flex()
                    .gap_3()
                    .min_h(px(36.))
                    .items_center()
                    .text_sm()
                    .child(div().w(px(150.)).truncate().child(label.clone()))
                    .child(
                        h_flex()
                            .w(px(150.))
                            .gap_1()
                            .items_center()
                            .child(
                                Button::new(("cap-down", ix))
                                    .icon_sm()
                                    .dim()
                                    .ghost()
                                    .icon(IconName::Minus)
                                    .tooltip("Lower the cap")
                                    .disabled(cap <= 0.0)
                                    .cursor_pointer()
                                    .on_click(edit(|b| {
                                        b.cap_usd = (b.cap_usd - CAP_STEP).max(0.0)
                                    })),
                            )
                            .child(div().w(px(52.)).text_center().child(if cap > 0.0 {
                                format!("${cap:.0}")
                            } else {
                                "none".into()
                            }))
                            .child(
                                Button::new(("cap-up", ix))
                                    .icon_sm()
                                    .dim()
                                    .ghost()
                                    .icon(IconName::Plus)
                                    .tooltip("Raise the cap")
                                    .cursor_pointer()
                                    .on_click(edit(|b| b.cap_usd += CAP_STEP)),
                            ),
                    )
                    .child(
                        h_flex()
                            .w(px(190.))
                            .gap_2()
                            .items_center()
                            .child(bar(pct, px(110.), fill, theme))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("${used:.2}")),
                            ),
                    )
                    .child(
                        segmented(
                            format!("on-limit-{ix}"),
                            ["Pause".to_string(), "Ask me".to_string()],
                            budget.as_ref().map(|b| if b.pause { 0 } else { 1 }),
                            {
                                let (this, scope, label) =
                                    (this.clone(), scope.clone(), label.clone());
                                move |pick, _, cx| {
                                    let (scope, label) = (scope.clone(), label.clone());
                                    let _ = this.update(cx, |this, cx| {
                                        let f: fn(&mut Budget) = if pick == 0 {
                                            |b| b.pause = true
                                        } else {
                                            |b| b.pause = false
                                        };
                                        this.edit_budget(scope, label, f, cx)
                                    });
                                }
                            },
                        )
                        .when(budget.is_none(), |g| g.disabled(true)),
                    )
            }))
    }

    pub(super) fn limits(
        &self,
        policy: &ProjectPolicy,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let this = cx.entity().downgrade();
        let switch =
            |id: &'static str, label: &'static str, on: bool, f: fn(&mut ProjectPolicy, bool)| {
                let this = this.clone();
                Switch::new(id)
                    .checked(on)
                    .label(label)
                    .cursor_pointer()
                    .on_click(move |on: &bool, _, cx| {
                        let on = *on;
                        let _ = this.update(cx, |this, cx| this.update_policy(cx, |p| f(p, on)));
                    })
            };
        v_flex()
            .gap_2()
            .child(
                row(format!("{} at once", crate::words::words().bots()), theme).child(segmented(
                    "max-parallel",
                    PARALLEL.iter().map(u8::to_string),
                    PARALLEL
                        .iter()
                        .position(|n| *n == policy.max_parallel_workers),
                    {
                        let this = this.clone();
                        move |ix, _, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.update_policy(cx, |p| p.max_parallel_workers = PARALLEL[ix])
                            });
                        }
                    },
                )),
            )
            .child(
                div()
                    .pt_2()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Cleanup"),
            )
            .child(switch(
                "archive-on-merge",
                "Archive a worktree when its PR merges",
                policy.archive_on_merge,
                |p, on| p.archive_on_merge = on,
            ))
            .child(switch(
                "delete-branch-on-merge",
                "Delete the branch after merge (merged branches only)",
                policy.delete_branch_on_merge,
                |p, on| p.delete_branch_on_merge = on,
            ))
    }

    /// Open level-up items for this project (spec §7G: the card lives in Autonomy).
    pub(super) fn level_ups(
        &self,
        s: &Snapshot,
        project: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let this = cx.entity().downgrade();
        let ups: Vec<_> = s
            .needs
            .iter()
            .filter(|n| {
                n.kind == NeedKind::Level
                    && n.asker.project == project
                    && n.state == NeedState::Open
            })
            .cloned()
            .collect();
        v_flex().gap_2().children(ups.into_iter().map(move |n| {
            let buttons = n.options.iter().enumerate().map(|(ix, option)| {
                let (this, id) = (this.clone(), n.id.clone());
                let button = Button::new(SharedString::from(format!("level-{}-{ix}", n.id)))
                    .sm()
                    .label(option.clone())
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        let id = id.clone();
                        let _ = this.update(cx, |this, cx| {
                            let at = Store::global(cx).map_or(0, |s| s.now());
                            let answer = NeedAnswer {
                                option: Some(ix),
                                text: None,
                                by: Actor::user(),
                                at,
                            };
                            let done = if ix == 0 {
                                "Saved as a rule"
                            } else {
                                "Answered"
                            };
                            this.run(done, cx, |rt| rt.answer(&id, answer, false));
                        });
                    });
                if ix == n.recommended {
                    button.primary()
                } else {
                    button.outline()
                }
            });
            v_flex()
                .p_3()
                .gap_2()
                .rounded(px(13.))
                .border_1()
                .border_color(color(Token::Warn, theme))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(pill(NeedKind::Level.label(), Token::Warn, theme))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(orchestrator_core::text::question_title(&n.question)),
                        ),
                )
                .children(
                    n.why
                        .text
                        .clone()
                        .map(|t| div().text_xs().text_color(theme.muted_foreground).child(t)),
                )
                .child(h_flex().gap_2().children(buttons))
        }))
    }

    pub(super) fn autonomy(
        &self,
        s: &Snapshot,
        policy: &ProjectPolicy,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let level_ups = self.level_ups(s, &policy.project, theme, cx);
        let this = cx.entity().downgrade();
        let labels = STALE_MIN
            .iter()
            .map(|m| m.map_or("Off".to_string(), |m| format!("{m} min")));
        let never = rules::NEVER_AUTO_ANSWER;
        v_flex()
            .gap_2()
            .child(level_ups)
            .child(
                row("Auto-answer stale items", theme).child(segmented(
                    "auto-answer",
                    labels,
                    STALE_MIN
                        .iter()
                        .position(|m| *m == policy.auto_answer_after_min),
                    move |ix, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.update_policy(cx, |p| p.auto_answer_after_min = STALE_MIN[ix])
                        });
                    },
                )),
            )
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                "When an item waits this long, its recommended option is sent for you. Never for:",
            ))
            .child(
                h_flex().flex_wrap().gap_1().children(
                    never
                        .iter()
                        .map(|k| pill(k.plural(), Token::MutedForeground, theme).opacity(0.7)),
                ),
            )
    }

    pub(super) fn accounts(
        &self,
        s: &Snapshot,
        policy: &ProjectPolicy,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        // Agents this project uses, plus any already pinned.
        let mut agents: Vec<String> = s
            .coordinators
            .iter()
            .filter(|c| c.project == policy.project && !c.agent.is_empty())
            .map(|c| c.agent.clone())
            .chain(policy.accounts.iter().map(|a| a.agent.clone()))
            .collect();
        agents.sort();
        agents.dedup();
        let this = cx.entity().downgrade();
        let set_pin = |agent: String, fallback: bool| {
            let this = this.clone();
            move |account: Option<String>| {
                let (this, agent) = (this.clone(), agent.clone());
                move |cx: &mut App| {
                    let (agent, account) = (agent.clone(), account.clone());
                    let _ = this.update(cx, |this, cx| {
                        this.update_policy(cx, |p| {
                            let pin = match p.accounts.iter().position(|a| a.agent == agent) {
                                Some(ix) => &mut p.accounts[ix],
                                None => {
                                    p.accounts.push(AccountPin {
                                        agent,
                                        ..Default::default()
                                    });
                                    p.accounts.last_mut().expect("just pushed")
                                }
                            };
                            if fallback {
                                pin.fallback = account;
                            } else {
                                pin.account = account;
                            }
                        })
                    });
                }
            }
        };
        let window_action = {
            let this = this.clone();
            segmented(
                "on-window",
                WindowAction::ALL.iter().map(|a| a.label().to_string()),
                WindowAction::ALL
                    .iter()
                    .position(|a| *a == policy.on_window_limit),
                move |ix, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.update_policy(cx, |p| p.on_window_limit = WindowAction::ALL[ix])
                    });
                },
            )
        };
        v_flex()
            .gap_2()
            .when(agents.is_empty(), |el| {
                el.child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("No agents work in this project yet."),
                )
            })
            .children(agents.into_iter().enumerate().map(|(ix, agent)| {
                let accounts: Vec<_> = s.accounts.iter().filter(|a| a.agent == agent).collect();
                let pin = policy.accounts.iter().find(|a| a.agent == agent);
                let names: Vec<String> = accounts
                    .iter()
                    .map(|a| text::account_name(text::agent_name(&a.agent), &a.label))
                    .collect();
                let ids: Vec<String> = accounts.iter().map(|a| a.id.clone()).collect();
                let picker = |id: String, current: Option<&String>, fallback: bool| {
                    let selected = current
                        .and_then(|c| ids.iter().position(|i| i == c))
                        .map_or(Some(0), |ix| Some(ix + 1));
                    let set = set_pin(agent.clone(), fallback);
                    let ids = ids.clone();
                    segmented(
                        id,
                        std::iter::once(if fallback { "None" } else { "Default" }.to_string())
                            .chain(names.iter().cloned()),
                        selected,
                        move |ix, _, cx| {
                            let account = ix.checked_sub(1).map(|i| ids[i].clone());
                            set(account)(cx)
                        },
                    )
                };
                v_flex()
                    .py_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text::agent_name(&agent).to_string()),
                    )
                    .child(row("Account", theme).child(picker(
                        format!("pin-{ix}"),
                        pin.and_then(|p| p.account.as_ref()),
                        false,
                    )))
                    .child(row("Fallback", theme).child(picker(
                        format!("fallback-{ix}"),
                        pin.and_then(|p| p.fallback.as_ref()),
                        true,
                    )))
            }))
            .child(row("When a window runs out", theme).child(window_action))
    }
}
