use std::time::{Duration, Instant};

use bellona_core::{
    AI_DOMAIN_SCAN_PROMPT, RoutingRule, generate_rule_suggestions_streaming_with_binary,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, Size, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{
    OnboardingStep, OnboardingView, ScanState, agent_provider_key, provider_accent, provider_short,
};
use crate::components::{DotGridCanvas, IconButton, SquircleCard, radius};
use crate::router::{Route, Router, SettingRoutes};
use crate::settings::SettingsStore;

impl OnboardingView {
    fn render_step_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        match self.step {
            OnboardingStep::ProjectScan => self.render_step_2(cx).into_any_element(),
            OnboardingStep::AgentRules => self.render_step_3(cx).into_any_element(),
            OnboardingStep::SecurityCompression => self.render_step_4(cx).into_any_element(),
            OnboardingStep::RolesAndIcons => self.render_step_5(cx).into_any_element(),
            OnboardingStep::ReviewLaunch => self.render_step_6(cx).into_any_element(),
        }
    }

    fn ob_pill(
        id: (&'static str, usize),
        label: impl Into<SharedString>,
        active: bool,
        dot: Option<Rgba>,
        t: &gpui_kit::component::Theme,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .cursor_pointer()
            .px(px(10.0))
            .py(px(5.0))
            .rounded(radius::PILL)
            .bg(if active { t.secondary } else { t.background })
            .border_1()
            .border_color(if active { t.foreground } else { t.border })
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_xs()
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if active {
                t.foreground
            } else {
                t.sidebar_foreground
            })
            .when_some(dot, |this, d| {
                this.child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(d))
            })
            .child(label.into())
    }

    fn render_step_2(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let scan_label = self.scan_agent_label(cx);
        let scanning = self.scan_state == ScanState::Running;
        let status_color = match self.scan_state {
            ScanState::InvalidFolder => cx.theme().danger_foreground,
            ScanState::Ready(_) => cx.theme().success_foreground,
            _ => cx.theme().muted_foreground,
        };
        let mut agents: Vec<_> = cx
            .global::<SettingsStore>()
            .settings
            .agents
            .values()
            .cloned()
            .collect();
        agents.sort_by(|a, b| a.name.cmp(&b.name));
        let active_scan_id = self.scan_agent_id.or_else(|| agents.first().map(|a| a.id));
        let view_entity = cx.entity().clone();

        SquircleCard::new()
            .padding(px(18.0))
            .child(
                v_flex()
                    .gap(px(14.0))
                    .child(
                        v_flex()
                            .gap(px(4.0))
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(cx.theme().foreground).child("Project Location & AI Domain Scan"))
                            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(format!("{scan_label} inspects your repository manifests and modules to propose Coordinator domains."))),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(px(8.0))
                            .items_center()
                            .child(div().flex_1().min_w_0().child(Input::new(&self.project_path_input)))
                            .child(
                                IconButton::new("pick-project-folder", IconName::Folder, "Browse Project Folder")
                                    .padding(px(8.0))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.pick_project_folder(window, cx);
                                    })),
                            )
                            .child(if agents.len() > 1 {
                                let t = cx.theme();
                                h_flex()
                                    .items_center()
                                    .rounded(radius::CONTROL)
                                    .bg(t.primary)
                                    .child(
                                        Button::new("scan-project-btn")
                                            .primary()
                                            .label(if scanning { "Scanning..." } else { "Scan Project" })
                                            .disabled(scanning)
                                            .rounded(ButtonRounded::None)
                                            .rounded_l(radius::CONTROL)
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.scan_project(window, cx);
                                                cx.notify();
                                            })),
                                    )
                                    .child(div().w(px(1.0)).h(px(18.0)).bg(t.primary_foreground.opacity(0.25)))
                                    .child(
                                        Popover::new("scan-agent-popover")
                                            .p(px(6.0))
                                            .anchor(Anchor::TopRight)
                                            .trigger(
                                                Button::new("scan-agent-menu-btn")
                                                    .primary()
                                                    .compact()
                                                    .icon(IconName::ChevronDown)
                                                    .rounded(ButtonRounded::None)
                                                    .rounded_r(radius::CONTROL)
                                                    .cursor_pointer()
                                                    .tooltip("Choose scan agent"),
                                            )
                                            .content(move |_, _window, cx| {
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
                                                            .child("Scan with Agent"),
                                                    )
                                                    .children(agents.clone().into_iter().enumerate().map(|(ix, agent)| {
                                                        let selected = active_scan_id == Some(agent.id);
                                                        let agent_id = agent.id;
                                                        let prov_label = provider_short(agent_provider_key(&agent));
                                                        let view = view_entity.clone();
                                                        let st = pop_state.clone();
                                                        ListItem::new(("scan-agent-opt", ix))
                                                            .w_full()
                                                            .px(px(8.0))
                                                            .py(px(6.0))
                                                            .rounded(radius::CONTROL)
                                                            .selected(selected)
                                                            .cursor_pointer()
                                                            .on_click(move |_, window, cx| {
                                                                st.update(cx, |s, cx| s.dismiss(window, cx));
                                                                view.update(cx, |this, cx| {
                                                                    this.scan_agent_id = Some(agent_id);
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
                                                                            .child(div().text_xs().text_color(t.foreground).child(agent.name))
                                                                            .child(div().text_xs().text_color(t.muted_foreground).child(prov_label)),
                                                                    )
                                                                    .when(selected, |row| {
                                                                        row.child(Icon::new(IconName::Check).size_3().text_color(t.foreground))
                                                                    }),
                                                            )
                                                    }))
                                                    .into_any_element()
                                            }),
                                    )
                                    .into_any_element()
                            } else {
                                Button::new("scan-project-btn")
                                    .primary()
                                    .label(if scanning { "Scanning..." } else { "Scan Project" })
                                    .disabled(scanning)
                                    .rounded(ButtonRounded::Size(radius::CONTROL))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.scan_project(window, cx);
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            }),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .justify_between()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().text_xs().text_color(status_color).child(self.scan_status.clone()))
                            .child(
                                h_flex()
                                    .gap(px(6.0))
                                    .items_center()
                                    .child(
                                        div()
                                            .id("open-scan-log-btn")
                                            .cursor_pointer()
                                            .px(px(8.0))
                                            .py(px(4.0))
                                            .rounded(radius::PILL)
                                            .bg(cx.theme().background)
                                            .border_1()
                                            .border_color(cx.theme().border)
                                            .text_size(px(11.0))
                                            .text_color(cx.theme().sidebar_foreground)
                                            .child("View Output")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.open_output_terminal(cx);
                                            })),
                                    )
                                    .when(self.show_prompt_editor, |this| {
                                        this.child(
                                            div()
                                                .id("reset-scan-prompt")
                                                .cursor_pointer()
                                                .px(px(8.0))
                                                .py(px(4.0))
                                                .rounded(radius::PILL)
                                                .bg(cx.theme().background)
                                                .border_1()
                                                .border_color(cx.theme().border)
                                                .text_size(px(11.0))
                                                .text_color(cx.theme().muted_foreground)
                                                .child("Reset")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.scan_prompt_input.update(cx, |st, cx| {
                                                        st.set_value(AI_DOMAIN_SCAN_PROMPT, window, cx);
                                                    });
                                                    cx.notify();
                                                })),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id("toggle-scan-prompt")
                                            .cursor_pointer()
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(radius::PILL)
                                            .bg(cx.theme().background)
                                            .border_1()
                                            .border_color(if self.show_prompt_editor { cx.theme().foreground } else { cx.theme().border })
                                            .text_size(px(11.0))
                                            .text_color(cx.theme().sidebar_foreground)
                                            .child(if self.show_prompt_editor { "Hide Prompt" } else { "Edit Scan Prompt" })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_prompt_editor = !this.show_prompt_editor;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .when(self.show_prompt_editor, |this| {
                        this.child(
                            v_flex()
                                .w_full()
                                .flex_shrink_0()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(148.0))
                                        .overflow_hidden()
                                        .rounded(radius::CONTROL)
                                        .child(Textarea::new(&self.scan_prompt_input).h_full()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(cx.theme().muted_foreground)
                                        .child("+ Structured JSON output instruction is appended automatically at scan time."),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id("ob-domains-scroll")
                            .max_h(px(250.0))
                            .overflow_y_scroll()
                            .grid()
                            .grid_cols(2)
                            .gap(px(8.0))
                            .children(self.domains.iter().map(|d| {
                                v_flex()
                                    .p(px(10.0))
                                    .rounded(radius::CONTROL)
                                    .bg(cx.theme().background)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .gap(px(2.0))
                                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(cx.theme().foreground).child(d.name.clone()))
                                    .child(div().text_size(px(11.0)).text_color(cx.theme().muted_foreground).child(d.glob_scope.clone()))
                            })),
                    ),
            )
    }

    fn suggest_rules_with_ai(&mut self, cx: &mut Context<Self>) {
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

    fn render_step_3(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(cx.theme().foreground).child("Connect Providers & Routing Instructions"))
                            .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Instructions here sit directly on each Coordinator as its dispatch prompt.")),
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
                                                Button::new("suggest-agent-menu-btn")
                                                    .ghost()
                                                    .compact()
                                                    .with_size(Size::XSmall)
                                                    .icon(IconName::ChevronDown)
                                                    .rounded(ButtonRounded::None)
                                                    .rounded_r(radius::PILL)
                                                    .cursor_pointer()
                                                    .tooltip("Choose agent for suggestions"),
                                            )
                                            .content(move |_, _window, cx| {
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
                                                            .px(px(8.0))
                                                            .py(px(6.0))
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
                                                                            .child(div().text_xs().text_color(t.foreground).child(agent.name))
                                                                            .child(div().text_xs().text_color(t.muted_foreground).child(prov_label)),
                                                                    )
                                                                    .when(selected, |row| {
                                                                        row.child(Icon::new(IconName::Check).size_3().text_color(t.foreground))
                                                                    }),
                                                            )
                                                    }))
                                                    .into_any_element()
                                            }),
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
                            .child(div().flex_1().min_w_0().child(Input::new(&self.rule_input)))
                            .child({
                                let ob_entity = cx.entity().clone();
                                let connected = self.connected.clone();
                                let cur_prov = self.new_rule_provider.clone();
                                Popover::new("rule-prov-popover")
                                    .anchor(Anchor::BottomRight)
                                    .trigger(
                                        Button::new("rule-prov-dropdown")
                                            .outline()
                                            .compact()
                                            .with_size(Size::Small)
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
                                    .content(move |_, _, cx| {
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
                                                        .px(px(8.0))
                                                        .py(px(6.0))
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
                                                                        .child(div().text_xs().text_color(t.foreground).child(provider_short(&pid))),
                                                                )
                                                                .when(active, |row| {
                                                                    row.child(Icon::new(IconName::Check).size_3().text_color(t.foreground))
                                                                }),
                                                        )
                                                }))
                                    })
                            })
                            .child(
                                Button::new("add-custom-rule")
                                    .primary()
                                    .compact()
                                    .with_size(Size::Small)
                                    .label("Add")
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

    fn render_step_4(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let log_text = if self.show_raw_example {
            "   Compiling bellona-core v0.1.0\n   Compiling bellona-ui v0.1.0\nrunning 14 tests\ntest compressor::tests::compresses_cargo_test_noise ... ok\ntest discovery::tests::discovers_domains ... ok\ntest sandbox::tests::glob_gate_blocks_out_of_scope ... ok\ntest result: ok. 14 passed; 0 failed"
        } else {
            "[tokf-compressed · saved ~68% context tokens]\nrunning 14 tests\ntest result: ok. 14 passed; 0 failed"
        };

        SquircleCard::new()
            .padding(px(18.0))
            .child(
                v_flex()
                    .gap(px(14.0))
                    .child(
                        v_flex()
                            .gap(px(4.0))
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(cx.theme().foreground).child("Security & Token Compression"))
                            .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Build logs & test runners waste LLM context. Bellona's compressor strips noise before sending output to agents—saving 60–80% tokens while keeping full raw logs in your PTY tab.")),
                    )
                    .child(
                        div()
                            .grid()
                            .grid_cols(3)
                            .gap(px(10.0))
                            .child(self.guardrail_toggle("tog-comp", "Token Compressor", "Saves ~68% output tokens", self.compression_enabled, cx.theme(), cx.listener(|this, _, _, cx| {
                                this.compression_enabled = !this.compression_enabled;
                                cx.notify();
                            })))
                            .child(self.guardrail_toggle("tog-seat", "macOS Seatbelt", "Confines writes to worktree", self.seatbelt_enabled, cx.theme(), cx.listener(|this, _, _, cx| {
                                this.seatbelt_enabled = !this.seatbelt_enabled;
                                cx.notify();
                            })))
                            .child(self.guardrail_toggle("tog-cow", "APFS CoW Clone", "Zero Cargo/npm lock waits", self.cow_enabled, cx.theme(), cx.listener(|this, _, _, cx| {
                                this.cow_enabled = !this.cow_enabled;
                                cx.notify();
                            }))),
                    )
                    .child(
                        v_flex()
                            .gap(px(8.0))
                            .child(
                                h_flex()
                                    .justify_between()
                                    .items_center()
                                    .child(div().text_xs().font_weight(FontWeight::MEDIUM).text_color(cx.theme().sidebar_foreground).child("Compression Preview"))
                                    .child(
                                        h_flex()
                                            .gap(px(6.0))
                                            .child(Self::ob_pill(("prev-comp", 0), "Compressed (LLM)", !self.show_raw_example, None, cx.theme()).on_click(cx.listener(|this, _, _, cx| {
                                                this.show_raw_example = false;
                                                cx.notify();
                                            })))
                                            .child(Self::ob_pill(("prev-raw", 1), "Raw PTY", self.show_raw_example, None, cx.theme()).on_click(cx.listener(|this, _, _, cx| {
                                                this.show_raw_example = true;
                                                cx.notify();
                                            }))),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .overflow_hidden()
                                    .p(px(12.0))
                                    .rounded(radius::CONTROL)
                                    .bg(cx.theme().background)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .text_xs()
                                    .font_family("Menlo")
                                    .text_color(cx.theme().sidebar_foreground)
                                    .child(log_text),
                            ),
                    ),
            )
    }

    fn guardrail_toggle(
        &self,
        id: &'static str,
        title: &'static str,
        desc: &'static str,
        on: bool,
        t: &gpui_kit::component::Theme,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .cursor_pointer()
            .p(px(12.0))
            .rounded(radius::CONTROL)
            .bg(t.background)
            .border_1()
            .border_color(if on { t.success_foreground } else { t.border })
            .on_click(on_click)
            .child(
                v_flex()
                    .gap(px(4.0))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.foreground)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(if on {
                                        t.success_foreground
                                    } else {
                                        t.muted_foreground
                                    })
                                    .child(if on { "ON" } else { "OFF" }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(t.muted_foreground)
                            .child(desc),
                    ),
            )
    }

    fn render_step_5(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let can_restyle = self.suggest_provider(cx) != "rovo";
        let rows = [
            (
                0usize,
                "Root Unit",
                &self.role_orch_input,
                IconName::Sparkles,
                self.svg_paths.orchestrator.as_ref(),
            ),
            (
                1usize,
                "Domain Unit",
                &self.role_coord_input,
                IconName::ShieldCheck,
                self.svg_paths.coordinator.as_ref(),
            ),
            (
                2usize,
                "Task Unit",
                &self.role_worker_input,
                IconName::Bot,
                self.svg_paths.worker.as_ref(),
            ),
        ];

        SquircleCard::new()
            .padding(px(18.0))
            .child(
                v_flex()
                    .gap(px(12.0))
                    .child(
                        v_flex()
                            .gap(px(4.0))
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(cx.theme().foreground).child("Name Your Units & Icons"))
                            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(if !can_restyle {
                                "Rename each tier, or upload a .svg to use as its piece on the tabletop map. AI restyling is unavailable for Rovo.".to_string()
                            } else {
                                format!("Rename each tier, or upload a .svg to use as its piece on the tabletop map. Restyle AI has {} redraw it as a 2.5D piece in Bellona's style.", self.suggest_agent_label(cx))
                            })),
                    )
                    .child(
                        v_flex()
                            .gap(px(10.0))
                            .children(rows.into_iter().map(|(idx, label, input_ent, icon, svg_path)| {
                                let restyled = self.svg_restyled[idx];
                                let svg_label: SharedString = match svg_path {
                                    Some(p) => p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "custom.svg".into()).into(),
                                    None => "Default icon".into(),
                                };
                                v_flex()
                                    .gap(px(6.0))
                                    .p(px(12.0))
                                    .rounded(radius::CONTROL)
                                    .bg(cx.theme().background)
                                    .border_1()
                                    .border_color(if restyled { cx.theme().warning_foreground } else { cx.theme().border })
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .items_center()
                                            .child(div().text_size(px(11.0)).font_weight(FontWeight::MEDIUM).text_color(cx.theme().muted_foreground).child(label))
                                            .child(div().text_size(px(11.0)).text_color(if restyled { cx.theme().warning_foreground } else { cx.theme().muted_foreground }).child(svg_label)),
                                    )
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(10.0))
                                            .child(
                                                div()
                                                    .w(px(34.0))
                                                    .h(px(34.0))
                                                    .flex_shrink_0()
                                                    .rounded(radius::PILL)
                                                    .bg(cx.theme().muted)
                                                    .border_1()
                                                    .border_color(cx.theme().border)
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_color(cx.theme().warning_foreground)
                                                    .child(match svg_path {
                                                        Some(p) => img(p.to_path_buf())
                                                            .size(px(24.0))
                                                            .object_fit(ObjectFit::Contain)
                                                            .into_any_element(),
                                                        None => icon.into_any_element(),
                                                    }),
                                            )
                                            .child(div().flex_1().min_w_0().child(Input::new(input_ent)))
                                            .child(
                                                div()
                                                    .id(("upload-svg", idx))
                                                    .flex_shrink_0()
                                                    .cursor_pointer()
                                                    .px(px(10.0))
                                                    .py(px(7.0))
                                                    .rounded(radius::CONTROL)
                                                    .bg(cx.theme().muted)
                                                    .border_1()
                                                    .border_color(cx.theme().border)
                                                    .text_xs()
                                                    .text_color(cx.theme().foreground)
                                                    .hover(|s| s.bg(cx.theme().accent))
                                                    .child(if svg_path.is_some() { "Replace .svg" } else { "Upload .svg" })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.pick_svg_for_role(idx, cx);
                                                    })),
                                            )
                                            .when(svg_path.is_some() && can_restyle, |this| {
                                                let busy = self.svg_restyling[idx];
                                                this.child(
                                                    div()
                                                        .id(("restyle-svg", idx))
                                                        .flex_shrink_0()
                                                        .cursor_pointer()
                                                        .px(px(10.0))
                                                        .py(px(7.0))
                                                        .rounded(radius::CONTROL)
                                                        .bg(if restyled { cx.theme().success } else { cx.theme().foreground })
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(if restyled { cx.theme().success_foreground } else { cx.theme().sidebar })
                                                        .child(if busy {
                                                            "Restyling..."
                                                        } else if restyled {
                                                            "Restyled ✓"
                                                        } else {
                                                            "Restyle AI"
                                                        })
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.restyle_svg_for_role(idx, cx);
                                                            cx.notify();
                                                        })),
                                                )
                                            }),
                                    )
                            })),
                    )
                    .when_some(self.svg_restyle_note.clone(), |this, note| {
                        this.child(div().text_xs().text_color(cx.theme().muted_foreground).child(note))
                    }),
            )
    }

    fn render_step_6(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let path_str = self.project_path_input.read(cx).value().to_string();
        SquircleCard::new().padding(px(18.0)).child(
            v_flex()
                .gap(px(14.0))
                .child(
                    v_flex()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(cx.theme().foreground)
                                .child("Review & Launch Project"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(self.scan_status.clone()),
                        ),
                )
                .child(
                    div()
                        .grid()
                        .grid_cols(2)
                        .gap(px(10.0))
                        .child(self.summary_box("Workspace", path_str, cx.theme()))
                        .child(
                            self.summary_box(
                                "Connected Providers",
                                self.connected
                                    .iter()
                                    .map(|p| provider_short(p))
                                    .collect::<Vec<_>>()
                                    .join(" · "),
                                cx.theme(),
                            ),
                        )
                        .child(self.summary_box(
                            "Command Hierarchy",
                            format!(
                                "{} → {} → {}",
                                self.role_orch_name, self.role_coord_name, self.role_worker_name
                            ),
                            cx.theme(),
                        ))
                        .child(self.summary_box(
                            "Domains & Rules",
                            format!(
                                "{} · {}",
                                super::counted_label(self.domains.len(), "domain"),
                                super::counted_label(self.routing_rules.len(), "routing rule")
                            ),
                            cx.theme(),
                        )),
                ),
        )
    }

    fn summary_box(
        &self,
        label: &'static str,
        value: impl Into<SharedString>,
        t: &gpui_kit::component::Theme,
    ) -> impl IntoElement {
        v_flex()
            .p(px(12.0))
            .rounded(radius::CONTROL)
            .bg(t.background)
            .border_1()
            .border_color(t.border)
            .gap(px(4.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(t.muted_foreground)
                    .child(label),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.foreground)
                    .child(value.into()),
            )
    }

    fn render_live_preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let step_idx = self.step.index();
        let show_domains = !self.domains.is_empty();
        let show_workers = step_idx >= 1;

        // Preview up to 6 representative Coordinators (2 rows of 3) even on 100+ domain monorepos
        let preview_coords: Vec<(String, Rgba, usize)> = if step_idx == 4 || self.domains.len() < 4
        {
            let mut list: Vec<(String, Rgba, usize)> = self
                .domains
                .iter()
                .take(6)
                .enumerate()
                .map(|(i, d)| {
                    let prov = self
                        .connected
                        .get(i % self.connected.len().max(1))
                        .map(String::as_str)
                        .unwrap_or(self.initial_provider);
                    (d.name.clone(), provider_accent(prov, cx.theme()), 2)
                })
                .collect();
            if step_idx == 5 {
                let extra = [
                    "API Layer",
                    "Auth Gate",
                    "Storage",
                    "Verify",
                    "CLI",
                    "Telemetry",
                ];
                for (i, name) in extra.iter().enumerate() {
                    if list.len() >= 6 {
                        break;
                    }
                    let prov = self
                        .connected
                        .get((list.len() + i) % self.connected.len())
                        .map(String::as_str)
                        .unwrap_or(self.initial_provider);
                    list.push(((*name).to_string(), provider_accent(prov, cx.theme()), 2));
                }
            }
            list
        } else {
            self.domains
                .iter()
                .take(6)
                .enumerate()
                .map(|(i, d)| {
                    let prov = self
                        .connected
                        .get(i % self.connected.len().max(1))
                        .map(String::as_str)
                        .unwrap_or(self.initial_provider);
                    (d.name.clone(), provider_accent(prov, cx.theme()), 2)
                })
                .collect()
        };

        let total_workers: usize = preview_coords.iter().map(|c| c.2).sum();
        let root_accent = provider_accent(self.initial_provider, cx.theme());
        let pulse = self.pulse_phase;
        let coord_count = self.domains.len().max(preview_coords.len());
        let coords_for_canvas = preview_coords.clone();
        let orch_label = self.role_orch_name.clone();
        let worker_label = self.role_worker_name.clone();
        let plate_fill = cx.theme().secondary;
        let orch_svg = self.svg_paths.orchestrator.clone();
        let coord_svg = self.svg_paths.coordinator.clone();
        let worker_svg = self.svg_paths.worker.clone();
        let has_orch_svg = orch_svg.is_some();
        let has_coord_svg = coord_svg.is_some();
        let has_worker_svg = worker_svg.is_some();
        let worker_count = if show_workers { total_workers } else { 0 };

        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(radius::ISLAND)
            .bg(cx.theme().muted)
            .border_1()
            .border_color(cx.theme().border)
            .overflow_hidden()
            .child(
                h_flex()
                    .px(px(14.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .justify_between()
                    .items_center()
                    .child(
                        h_flex()
                            .gap(px(8.0))
                            .items_center()
                            .child(
                                div()
                                    .w(px(8.0))
                                    .h(px(8.0))
                                    .rounded_full()
                                    .bg(cx.theme().success_foreground),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(cx.theme().foreground)
                                    .child(format!(
                                        "Live Preview · {} ({} · {})",
                                        self.role_orch_name,
                                        super::counted_label(coord_count, &self.role_coord_name),
                                        super::counted_label(worker_count, &self.role_worker_name)
                                    )),
                            ),
                    )
                    .when(self.compression_enabled && step_idx >= 3, |this| {
                        this.child(
                            div()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded(radius::BADGE)
                                .bg(cx.theme().success)
                                .text_size(px(11.0))
                                .text_color(cx.theme().success_foreground)
                                .child("~68% token save"),
                        )
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(DotGridCanvas)
                    .child(
                        canvas(
                            move |bounds, _, _| (bounds, coords_for_canvas.clone()),
                            move |bounds, (_, coords), window, _| {
                                let w = f32::from(bounds.size.width);
                                let _h = f32::from(bounds.size.height);
                                let ox = f32::from(bounds.origin.x);
                                let oy = f32::from(bounds.origin.y);
                                let root_x = ox + w * 0.5;
                                let root_y = oy + 68.0;

                                if show_domains && !coords.is_empty() {
                                    let cols = coords.len().clamp(1, 3);
                                    for (i, (_, accent, w_count)) in coords.iter().enumerate() {
                                        let row = i / cols;
                                        let col = i % cols;
                                        let spread = 155.0_f32;
                                        let stagger = if row % 2 == 1 { 22.0 } else { -22.0 };
                                        let cx = root_x
                                            + (col as f32 - (cols as f32 - 1.0) * 0.5) * spread
                                            + stagger;
                                        let cy = oy + 185.0 + (row as f32) * 125.0;

                                        // Edge Root -> Coordinator
                                        let mut pb = PathBuilder::stroke(px(1.6));
                                        pb.move_to(point(px(root_x), px(root_y + 18.0)));
                                        pb.curve_to(
                                            point(px(cx), px(cy - 20.0)),
                                            point(px(root_x), px((root_y + cy) * 0.5)),
                                        );
                                        if let Ok(path) = pb.build() {
                                            let mut c = *accent;
                                            c.a = 0.45;
                                            window.paint_path(path, c);
                                        }

                                        // Pulse packet
                                        let t = (pulse + i as f32 * 0.17) % 1.0;
                                        let omt = 1.0 - t;
                                        let px_x = omt * omt * root_x
                                            + 2.0 * omt * t * root_x
                                            + t * t * cx;
                                        let px_y = omt * omt * (root_y + 18.0)
                                            + 2.0 * omt * t * ((root_y + cy) * 0.5)
                                            + t * t * (cy - 20.0);
                                        window.paint_quad(
                                            fill(
                                                Bounds::centered_at(
                                                    point(px(px_x), px(px_y)),
                                                    size(px(6.0), px(6.0)),
                                                ),
                                                *accent,
                                            )
                                            .corner_radii(px(3.0)),
                                        );

                                        // Workers under Coordinator
                                        if show_workers {
                                            for wi in 0..*w_count {
                                                let wx = cx
                                                    + (wi as f32 - (*w_count as f32 - 1.0) * 0.5)
                                                        * 44.0;
                                                let wy = cy + 52.0;
                                                let mut wpb = PathBuilder::stroke(px(1.2));
                                                wpb.move_to(point(px(cx), px(cy + 14.0)));
                                                wpb.line_to(point(px(wx), px(wy - 10.0)));
                                                if let Ok(wp) = wpb.build() {
                                                    let mut wc = *accent;
                                                    wc.a = 0.35;
                                                    window.paint_path(wp, wc);
                                                }
                                                if !has_worker_svg {
                                                    paint_preview_diamond(
                                                        window,
                                                        wx,
                                                        wy,
                                                        15.0,
                                                        9.0,
                                                        plate_fill.into(),
                                                        *accent,
                                                    );
                                                }
                                            }
                                        }

                                        if !has_coord_svg {
                                            paint_preview_diamond(
                                                window,
                                                cx,
                                                cy,
                                                30.0,
                                                17.0,
                                                plate_fill.into(),
                                                *accent,
                                            );
                                        }
                                    }
                                }

                                if !has_orch_svg {
                                    paint_preview_diamond(
                                        window,
                                        root_x,
                                        root_y,
                                        42.0,
                                        23.0,
                                        plate_fill.into(),
                                        root_accent,
                                    );
                                }
                            },
                        )
                        .size_full(),
                    )
                    // Unit SVG / Icon overlays for Root, Coordinators, and Workers
                    .child(
                        div()
                            .absolute()
                            .top(px(50.0))
                            .left(relative(0.5))
                            .ml(px(-12.0))
                            .w(px(24.0))
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(match orch_svg.as_ref() {
                                Some(p) => img(p.to_path_buf())
                                    .size(px(24.0))
                                    .object_fit(ObjectFit::Contain)
                                    .into_any_element(),
                                None => div()
                                    .text_size(px(16.0))
                                    .text_color(root_accent)
                                    .child(IconName::Sparkles)
                                    .into_any_element(),
                            }),
                    )
                    .when(show_domains && !preview_coords.is_empty(), |this| {
                        let cols = preview_coords.len().clamp(1, 3);
                        let mut el = this;
                        for (i, (_, accent, w_count)) in preview_coords.iter().enumerate() {
                            let row = i / cols;
                            let col = i % cols;
                            let stagger = if row % 2 == 1 { 22.0 } else { -22.0 };
                            let offset_x =
                                (col as f32 - (cols as f32 - 1.0) * 0.5) * 155.0 + stagger;
                            let cy = 185.0 + (row as f32) * 125.0;
                            let col_accent = *accent;

                            el = el.child(
                                div()
                                    .absolute()
                                    .top(px(cy - 11.0))
                                    .left(relative(0.5))
                                    .ml(px(offset_x - 10.0))
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(match coord_svg.as_ref() {
                                        Some(p) => img(p.to_path_buf())
                                            .size(px(20.0))
                                            .object_fit(ObjectFit::Contain)
                                            .into_any_element(),
                                        None => div()
                                            .text_size(px(13.0))
                                            .text_color(col_accent)
                                            .child(IconName::ShieldCheck)
                                            .into_any_element(),
                                    }),
                            );

                            if show_workers {
                                for wi in 0..*w_count {
                                    let w_off_x = offset_x
                                        + (wi as f32 - (*w_count as f32 - 1.0) * 0.5) * 44.0;
                                    let wy = cy + 52.0;
                                    el = el.child(
                                        div()
                                            .absolute()
                                            .top(px(wy - 7.0))
                                            .left(relative(0.5))
                                            .ml(px(w_off_x - 7.0))
                                            .w(px(14.0))
                                            .h(px(14.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(match worker_svg.as_ref() {
                                                Some(p) => img(p.to_path_buf())
                                                    .size(px(14.0))
                                                    .object_fit(ObjectFit::Contain)
                                                    .into_any_element(),
                                                None => div()
                                                    .text_size(px(10.0))
                                                    .text_color(col_accent)
                                                    .child(IconName::Bot)
                                                    .into_any_element(),
                                            }),
                                    );
                                }
                            }
                        }
                        el
                    })
                    // Text label overlay for Root
                    .child(
                        div()
                            .absolute()
                            .top(px(84.0))
                            .left(px(0.0))
                            .right(px(0.0))
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded(radius::BADGE)
                                    .bg(cx.theme().sidebar)
                                    .border_1()
                                    .border_color(root_accent)
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(cx.theme().foreground)
                                    .child(orch_label),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .px(px(14.0))
                    .py(px(9.0))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .justify_between()
                    .text_size(px(11.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "Unit labels: {} / {} / {}",
                        self.role_orch_name, self.role_coord_name, worker_label
                    ))
                    .child(if step_idx == 5 {
                        "Full 6-Coordinator topology ready"
                    } else {
                        "Updates live as you configure"
                    }),
            )
    }
}

impl Render for OnboardingView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let idx = self.step.index();
        let is_last = idx == OnboardingStep::all().len() - 1;
        let blocked = is_last && !self.scan_state.can_launch(&self.project_path(cx));

        v_flex()
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .gap(px(14.0))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .gap(px(10.0))
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(cx.theme().foreground)
                                    .child("Project Onboarding"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(
                                        "Scan domains, set routing rules & customize your units",
                                    ),
                            ),
                    )
                    .child(h_flex().flex_wrap().gap(px(6.0)).children(
                        OnboardingStep::all().iter().copied().map(|s| {
                            let active = s == self.step;
                            Self::ob_pill(
                                ("ob-step", s.index()),
                                s.label(),
                                active,
                                None,
                                cx.theme(),
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.step = s;
                                    cx.notify();
                                },
                            ))
                        }),
                    )),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .gap(px(16.0))
                    .items_stretch()
                    .overflow_hidden()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .id("ob-step-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .pr(px(4.0))
                                    .child(self.render_step_body(cx)),
                            )
                            .child(
                                h_flex()
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        div()
                                            .id("ob-back")
                                            .cursor_pointer()
                                            .px(px(14.0))
                                            .py(px(8.0))
                                            .rounded(radius::CONTROL)
                                            .bg(cx.theme().muted)
                                            .border_1()
                                            .border_color(cx.theme().border)
                                            .text_xs()
                                            .text_color(if idx == 0 {
                                                cx.theme().muted_foreground
                                            } else {
                                                cx.theme().foreground
                                            })
                                            .child("Back")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if idx > 0 {
                                                    this.step = OnboardingStep::all()[idx - 1];
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!(
                                                "Step {} / {}",
                                                idx + 1,
                                                OnboardingStep::all().len()
                                            )),
                                    )
                                    .child(
                                        div()
                                            .id("ob-next")
                                            .when(!blocked, |button| {
                                                button
                                                    .cursor_pointer()
                                                    .hover(|style| style.opacity(0.85))
                                            })
                                            .when(blocked, |button| button.opacity(0.6))
                                            .px(px(16.0))
                                            .py(px(8.0))
                                            .rounded(radius::CONTROL)
                                            .bg(cx.theme().foreground)
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(cx.theme().sidebar)
                                            .child(if blocked {
                                                if self.scan_state == ScanState::InvalidFolder {
                                                    "Choose a project folder"
                                                } else {
                                                    "Waiting for scan..."
                                                }
                                            } else if is_last {
                                                "Launch Project"
                                            } else {
                                                "Continue"
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if blocked {
                                                    return;
                                                }
                                                if is_last {
                                                    this.finish_and_launch(cx);
                                                } else {
                                                    this.step = OnboardingStep::all()[idx + 1];
                                                    cx.notify();
                                                }
                                            })),
                                    ),
                            ),
                    )
                    .child(self.render_live_preview(cx)),
            )
    }
}

fn paint_preview_diamond(
    window: &mut Window,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    fill_color: Rgba,
    stroke_color: Rgba,
) {
    // 2.5D thickness base
    let mut base = PathBuilder::fill();
    base.move_to(point(px(cx - rx), px(cy)));
    base.line_to(point(px(cx), px(cy + ry)));
    base.line_to(point(px(cx + rx), px(cy)));
    base.line_to(point(px(cx + rx), px(cy + 6.0)));
    base.line_to(point(px(cx), px(cy + ry + 6.0)));
    base.line_to(point(px(cx - rx), px(cy + 6.0)));
    base.close();
    if let Ok(p) = base.build() {
        let mut side = stroke_color;
        side.a = 0.28;
        window.paint_path(p, side);
    }

    // Top diamond fill
    let mut top = PathBuilder::fill();
    top.move_to(point(px(cx), px(cy - ry)));
    top.line_to(point(px(cx + rx), px(cy)));
    top.line_to(point(px(cx), px(cy + ry)));
    top.line_to(point(px(cx - rx), px(cy)));
    top.close();
    if let Ok(p) = top.build() {
        window.paint_path(p, fill_color);
    }

    // Top diamond stroke
    let mut border = PathBuilder::stroke(px(1.5));
    border.move_to(point(px(cx), px(cy - ry)));
    border.line_to(point(px(cx + rx), px(cy)));
    border.line_to(point(px(cx), px(cy + ry)));
    border.line_to(point(px(cx - rx), px(cy)));
    border.close();
    if let Ok(p) = border.build() {
        window.paint_path(p, stroke_color);
    }
}
