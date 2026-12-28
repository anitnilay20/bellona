//! Step 2, Agent Rules: routing rules, and suggesting them with AI.

use super::*;
use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;

impl OnboardingView {
    pub(super) fn render_step_3(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let available_suggestions: Vec<(usize, RoutingRule)> = self
            .suggested_rules
            .iter()
            .enumerate()
            .filter(|(_, sug)| {
                let is_conn = self.connected.iter().any(|c| c == &sug.provider);
                let already_added = self
                    .routing_rules
                    .iter()
                    .any(|r| r.instruction == sug.instruction);
                is_conn && !already_added
            })
            .map(|(i, s)| (i, s.clone()))
            .collect();

        SquircleCard::new()
            .padding(px(18.0))
            .child(
                v_flex()
                    .gap(px(12.0))
                    .child(
                        v_flex()
                            .gap(px(4.0))
                            .child(
                                bellona_components::hint_label(
                                    "hint-connect-providers-routing-instructions",
                                    "Connect Providers & Routing Instructions",
                                    "Instructions here sit directly on each Coordinator as its dispatch prompt.",
                                    cx,
                                )
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(cx.theme().foreground),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .children({
                                let mut agents: Vec<_> = cx
                                    .global::<SettingsStore>()
                                    .settings
                                    .agents
                                    .values()
                                    .cloned()
                                    .collect();
                                agents.sort_by(|a, b| a.name.cmp(&b.name));
                                agents.into_iter().enumerate().map(|(idx, agent)| {
                                    let on = self.selected_agent_ids.contains(&agent.id);
                                    let prov_key = agent_provider_key(&agent);
                                    let agent_id = agent.id;
                                    Self::ob_pill(
                                        ("conn-agent", idx),
                                        format!("{} {}", agent.name, if on { "✓" } else { "+" }),
                                        on,
                                        Some(provider_accent(prov_key, cx.theme())),
                                        cx.theme(),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_project_agent(agent_id, prov_key);
                                        cx.notify();
                                    }))
                                })
                            })
                            .child(
                                div()
                                    .id("link-onboard-agent")
                                    .cursor_pointer()
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(radius::PILL)
                                    .bg(cx.theme().secondary)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(cx.theme().foreground)
                                    .child("+ Onboard another agent ->")
                                    .pressable()
                                    .on_click(|_, _window, cx| {
                                        cx.update_global::<Router, _>(|router, _| {
                                            router.push(Route::Settings(
                                                SettingRoutes::AgentOnboarding,
                                            ));
                                        });
                                    }),
                            ),
                    )
                    .child({
                        let mut agents: Vec<_> = cx
                            .global::<SettingsStore>()
                            .settings
                            .agents
                            .values()
                            .cloned()
                            .collect();
                        agents.sort_by(|a, b| a.name.cmp(&b.name));
                        let active_suggest_id =
                            self.suggest_agent_id.or_else(|| agents.first().map(|a| a.id));
                        let view_entity = cx.entity().clone();
                        let t = cx.theme();
                        let available = self.suggest_provider(cx) != "rovo";
                        let suggest_button = div()
                            .id("ai-suggest-rules")
                            .px(px(10.0))
                            .py(px(5.0))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.muted_foreground)
                            .when(!available, |el| el.child("Suggestions unavailable for Rovo"))
                            .when(available, |el| {
                                el.cursor_pointer()
                                    .text_color(t.warning_foreground)
                                    .child(IconName::Sparkles)
                                    .child(if self.suggesting_rules { "Suggesting..." } else { "Suggest with AI" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.suggest_rules_with_ai(cx);
                                        cx.notify();
                                    }))
                            });

                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .child(if agents.len() > 1 {
                                h_flex()
                                    .items_center()
                                    .rounded(radius::PILL)
                                    .bg(t.secondary)
                                    .border_1()
                                    .border_color(t.border)
                                    .child(suggest_button.rounded_l(radius::PILL))
                                    .child(div().w(px(1.0)).h(px(14.0)).bg(t.border))
                                    .child(
                                        Popover::new("suggest-agent-popover")
                                            .p(px(6.0))
                                            .anchor(Anchor::TopLeft)
                                            .trigger(
                                                Button::new("suggest-agent-menu-btn").icon_sm().dim()
                                                    .ghost()
                                                    .compact()
                                                    .icon(IconName::ChevronDown)
                                                    .rounded(ButtonRounded::None)
                                                    .rounded_r(radius::PILL)
                                                    .cursor_pointer()
                                                    .tooltip("Choose agent for suggestions"),
                                            )
                                            .content(bellona_components::motion::menu_content("suggest-agent-popover-in", false, move |_, _window, cx| {
                                                let t = cx.theme();
                                                let pop_state = cx.entity().clone();
                                                v_flex()
                                                    .min_w(px(210.0))
                                                    .gap(px(2.0))
                                                    .child(
                                                        div()
                                                            .px(px(8.0))
                                                            .py(px(4.0))
                                                            .text_xs()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(t.muted_foreground)
                                                            .child("Suggest with Agent"),
                                                    )
                                                    .children(agents.clone().into_iter().enumerate().map(|(ix, agent)| {
                                                        let selected = active_suggest_id == Some(agent.id);
                                                        let agent_id = agent.id;
                                                        let prov_label = provider_short(agent_provider_key(&agent));
                                                        let view = view_entity.clone();
                                                        let st = pop_state.clone();
                                                        ListItem::new(("suggest-agent-opt", ix))
                                                            .w_full()
                                                            .px(px(10.0))
                                                            .py(px(8.0))
                                                            .rounded(radius::CONTROL)
                                                            .selected(selected)
                                                            .cursor_pointer()
                                                            .on_click(move |_, window, cx| {
                                                                st.update(cx, |s, cx| s.dismiss(window, cx));
                                                                view.update(cx, |this, cx| {
                                                                    this.suggest_agent_id = Some(agent_id);
                                                                    cx.notify();
                                                                });
                                                            })
                                                            .child(
                                                                h_flex()
                                                                    .w_full()
                                                                    .justify_between()
                                                                    .items_center()
                                                                    .gap(px(10.0))
                                                                    .child(
                                                                        h_flex()
                                                                            .items_center()
                                                                            .gap(px(8.0))
                                                                            .child(div().text_size(px(13.)).text_color(t.foreground).child(agent.name))
                                                                            .child(div().text_size(px(12.)).text_color(t.muted_foreground).child(prov_label)),
                                                                    )
                                                                    .when(selected, |row| {
                                                                        row.child(Icon::new(IconName::Check).size_3().text_color(t.foreground))
                                                                    }),
                                                            )
                                                    }))
                                                    .into_any_element()
                                            })),
                                    )
                                    .into_any_element()
                            } else {
                                suggest_button
                                    .rounded(radius::PILL)
                                    .bg(t.secondary)
                                    .border_1()
                                    .border_color(t.border)
                                    .into_any_element()
                            })
                            .children(available_suggestions.into_iter().map(|(idx, sug)| {
                                let tag = sug.tag.clone();
                                let prov_short = provider_short(&sug.provider);
                                div()
                                    .id(("preset-rule", idx))
                                    .cursor_pointer()
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(radius::PILL)
                                    .bg(cx.theme().background)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .text_size(px(11.0))
                                    .text_color(cx.theme().sidebar_foreground)
                                    .hover(|s| s.border_color(cx.theme().border).text_color(cx.theme().foreground))
                                    .child(format!("+ {tag} → {prov_short}"))
                                    .press()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this
                                            .routing_rules
                                            .iter()
                                            .any(|r| r.instruction == sug.instruction)
                                        {
                                            this.routing_rules.push(sug.clone());
                                            cx.notify();
                                        }
                                    }))
                            }))
                    })
                    .when_some(self.suggest_status.clone(), |this, status| {
                        this.child(div().text_size(px(11.0)).text_color(cx.theme().muted_foreground).child(status))
                    })
                    .child(
                        v_flex()
                            .id("rules-scroll")
                            .max_h(px(190.0))
                            .overflow_y_scroll()
                            .gap(px(6.0))
                            .children(self.routing_rules.iter().enumerate().map(|(idx, r)| {
                                h_flex()
                                    .justify_between()
                                    .items_center()
                                    .p(px(10.0))
                                    .rounded(radius::CONTROL)
                                    .bg(cx.theme().background)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .gap(px(8.0))
                                    .child(
                                        h_flex()
                                            .gap(px(8.0))
                                            .items_center()
                                            .flex_1()
                                            .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(provider_accent(&r.provider, cx.theme())))
                                            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(cx.theme().foreground).child(provider_short(&r.provider)))
                                            .child(div().text_xs().text_color(cx.theme().sidebar_foreground).child(r.instruction.clone())),
                                    )
                                    .child(
                                        div()
                                            .id(("del-rule", idx))
                                            .cursor_pointer()
                                            .px(px(6.0))
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .hover(|s| s.text_color(cx.theme().danger_foreground))
                                            .child("✕")
                                            .press()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if idx < this.routing_rules.len() {
                                                    this.routing_rules.remove(idx);
                                                    cx.notify();
                                                }
                                            })),
                                    )
                            })),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(px(8.0))
                            .items_center()
                            .child(div().flex_1().min_w_0().child(Input::new(&self.rule_input).field()))
                            .child({
                                let ob_entity = cx.entity().clone();
                                let connected = self.connected.clone();
                                let cur_prov = self.new_rule_provider.clone();
                                Popover::new("rule-prov-popover")
                                    .anchor(Anchor::BottomRight)
                                    .trigger(
                                        Button::new("rule-prov-dropdown").sm()
                                            .compact()
                                            .rounded(ButtonRounded::Medium)
                                            .tooltip("Select Provider for Custom Rule")
                                            .child(
                                                h_flex()
                                                    .gap(px(6.0))
                                                    .items_center()
                                                    .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(provider_accent(&self.new_rule_provider, cx.theme())))
                                                    .child(provider_short(&self.new_rule_provider))
                                                    .child(div().text_size(px(12.0)).text_color(cx.theme().muted_foreground).child(IconName::ChevronDown)),
                                            ),
                                    )
                                    .content(bellona_components::motion::menu_content("rule-prov-popover-in", true, move |_, _, cx| {
                                        let pop = cx.entity().clone();
                                        let provs = connected.clone();
                                        let cp = cur_prov.clone();
                                        let oe = ob_entity.clone();
                                            v_flex()
                                                .w(px(180.0))
                                                .max_h(px(260.0))
                                                .overflow_y_scrollbar()
                                                .gap(px(2.0))
                                                .children(provs.into_iter().enumerate().map(|(idx, pid)| {
                                                    let active = cp == pid;
                                                    let pid_owned = pid.clone();
                                                    let oe_i = oe.clone();
                                                    let pop_i = pop.clone();
                                                    let t = cx.theme();
                                                    ListItem::new(("rule-prov-opt", idx))
                                                        .w_full()
                                                        .px(px(10.0))
                                                        .py(px(8.0))
                                                        .rounded(radius::CONTROL)
                                                        .selected(active)
                                                        .cursor_pointer()
                                                        .on_click(move |_, window, cx| {
                                                            oe_i.update(cx, |this, cx| {
                                                                this.new_rule_provider = pid_owned.clone();
                                                                cx.notify();
                                                            });
                                                            pop_i.update(cx, |s, cx| s.dismiss(window, cx));
                                                        })
                                                        .child(
                                                            h_flex()
                                                                .w_full()
                                                                .justify_between()
                                                                .items_center()
                                                                .gap(px(8.0))
                                                                .child(
                                                                    h_flex()
                                                                        .gap(px(8.0))
                                                                        .items_center()
                                                                        .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(provider_accent(&pid, t)))
                                                                        .child(div().text_size(px(13.)).text_color(t.foreground).child(provider_short(&pid))),
                                                                )
                                                                .when(active, |row| {
                                                                    row.child(Icon::new(IconName::Check).size_3().text_color(t.foreground))
                                                                }),
                                                        )
                                                }))
                                    }))
                            })
                            .child(
                                Button::new("add-custom-rule").sm().strong()
                                    .primary()
                                    .compact()
                                    .label("Add")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let txt = this.rule_input.read(cx).value().to_string();
                                        if !txt.trim().is_empty() {
                                            this.routing_rules.push(RoutingRule {
                                                tag: "Custom".into(),
                                                instruction: txt.trim().to_string(),
                                                provider: this.new_rule_provider.clone(),
                                            });
                                            this.rule_input.update(cx, |st, cx| st.set_value("", window, cx));
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            )
    }

    pub(super) fn suggest_rules_with_ai(&mut self, cx: &mut Context<Self>) {
        if self.suggest_provider(cx) == "rovo" {
            return;
        }
        if self.suggesting_rules {
            self.open_output_terminal(cx);
            return;
        }
        self.suggesting_rules = true;
        self.open_output_terminal(cx);
        let prov = self.suggest_provider(cx);
        let bin_override = self.suggest_agent_binary(cx);
        let label = self.suggest_agent_label(cx);
        self.push_terminal_line(format!("── Suggest Routing Rules ({label}) ──"), cx);
        self.suggest_status = Some(format!("Generating suggestions via {label}...").into());
        let connected = self.connected.clone();
        let domain_list: Vec<String> = self
            .domains
            .iter()
            .take(25)
            .map(|d| format!("{} ({})", d.name, d.glob_scope))
            .collect();

        enum SuggestMsg {
            Line(String),
            Done(Result<Vec<RoutingRule>, String>),
        }

        let (tx, rx) = std::sync::mpsc::channel::<SuggestMsg>();
        std::thread::spawn(move || {
            let res = generate_rule_suggestions_streaming_with_binary(
                prov,
                bin_override.as_deref(),
                &connected,
                &domain_list,
                |line| {
                    let _ = tx.send(SuggestMsg::Line(line.to_string()));
                },
            )
            .map_err(|e| e.to_string());
            let _ = tx.send(SuggestMsg::Done(res));
        });

        cx.spawn(async move |this, cx| {
            let mut last_tick = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let mut finished = false;
                let tick_elapsed = last_tick.elapsed() >= Duration::from_secs(1);
                if tick_elapsed {
                    last_tick = Instant::now();
                }
                let alive = this
                    .update(cx, |view, cx| {
                        let mut changed = tick_elapsed;
                        while let Ok(msg) = rx.try_recv() {
                            changed = true;
                            match msg {
                                SuggestMsg::Line(l) => view.push_terminal_line(l, cx),
                                SuggestMsg::Done(res) => {
                                    view.suggesting_rules = false;
                                    match res {
                                        Ok(generated) if !generated.is_empty() => {
                                            view.suggest_status = Some(
                                                format!(
                                                    "Generated {} suggestions ✓",
                                                    generated.len()
                                                )
                                                .into(),
                                            );
                                            view.suggested_rules = generated;
                                        }
                                        Ok(_) => {
                                            view.suggest_status =
                                                Some("AI returned 0 suggestions".into());
                                        }
                                        Err(e) => {
                                            view.push_terminal_line(format!("error: {e}"), cx);
                                            view.suggest_status =
                                                Some(format!("Suggest failed: {e}").into());
                                        }
                                    }
                                    finished = true;
                                }
                            }
                        }
                        if changed {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !alive || finished {
                    break;
                }
            }
        })
        .detach();
    }
}
