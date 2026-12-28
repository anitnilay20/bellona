//! Step 1, Project Scan: the scan, its log and the domains it found.

use super::*;
use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;

impl OnboardingView {
    pub(super) fn render_step_2(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                            .child(div().flex_1().min_w_0().child(Input::new(&self.project_path_input).field()))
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
                                        Button::new("scan-project-btn").md().strong()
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
                                                Button::new("scan-agent-menu-btn").icon_md().strong()
                                                    .primary()
                                                    .compact()
                                                    .icon(IconName::ChevronDown)
                                                    .rounded(ButtonRounded::None)
                                                    .rounded_r(radius::CONTROL)
                                                    .cursor_pointer()
                                                    .tooltip("Choose scan agent"),
                                            )
                                            .content(bellona_components::motion::menu_content("scan-agent-popover-in", false, move |_, _window, cx| {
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
                                                            .px(px(10.0))
                                                            .py(px(8.0))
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
                                Button::new("scan-project-btn").md().strong()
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
                    // While the scan runs: placeholder bars with a slow shimmer.
                    .when(scanning, |el| {
                        let base = cx.theme().secondary;
                        let band = cx.theme().foreground.opacity(0.08);
                        el.child(
                            v_flex()
                                .w_full()
                                .gap(px(6.0))
                                .children([(0, 0.9), (1, 0.7), (2, 0.5)].map(|(i, w)| {
                                    bellona_components::motion::shimmer(
                                        ("scan-shimmer", i),
                                        relative(w).into(),
                                        px(8.0),
                                        base,
                                        band,
                                        cx,
                                    )
                                })),
                        )
                    })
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
                                            .pressable()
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
                                                .pressable()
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
                                            .pressable()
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
                                        .child(Textarea::new(&self.scan_prompt_input).field().h_full()),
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
}
