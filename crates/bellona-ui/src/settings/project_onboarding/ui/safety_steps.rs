//! Steps 3 and 4: security and token compression, then roles and icons.

use super::*;
use bellona_components::{DesignButton as _, DesignInput as _};
use orchestrator_ui::orchestrator_core::agent::NAME_SETS;

impl OnboardingView {
    pub(super) fn render_step_4(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                            .child(
                                bellona_components::hint_label(
                                    "hint-security-token-compression",
                                    "Security & Token Compression",
                                    "Build logs & test runners waste LLM context. Bellona's compressor strips noise before sending output to agents—saving 60–80% tokens while keeping full raw logs in your PTY tab.",
                                    cx,
                                )
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(cx.theme().foreground),
                            ),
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

    pub(super) fn guardrail_toggle(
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
            .pressable()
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

    /// Ready-made names for the three tiers, one click each. Captain · Mate · Bot comes
    /// first: the names Bellona uses for them itself.
    fn name_set_chips(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = [
            self.role_orch_name.as_str(),
            self.role_coord_name.as_str(),
            self.role_worker_name.as_str(),
        ];
        h_flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(cx.theme().muted_foreground)
                    .child("Names"),
            )
            .children(NAME_SETS.iter().enumerate().map(|(i, set)| {
                let names = set.names;
                Button::new(("name-set", i))
                    .sm()
                    .when(current == names, |b| b.strong())
                    .label(names.join(" · "))
                    .tooltip(set.theme)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.use_names(names, window, cx);
                    }))
            }))
    }

    fn use_names(&mut self, names: [&'static str; 3], window: &mut Window, cx: &mut Context<Self>) {
        let inputs = [
            self.role_orch_input.clone(),
            self.role_coord_input.clone(),
            self.role_worker_input.clone(),
        ];
        for (input, name) in inputs.into_iter().zip(names) {
            input.update(cx, |st, cx| st.set_value(name, window, cx));
        }
        self.role_orch_name = names[0].into();
        self.role_coord_name = names[1].into();
        self.role_worker_name = names[2].into();
        cx.notify();
    }

    pub(super) fn render_step_5(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                            .child({
                                let hint = if !can_restyle {
                                    "Rename each tier, or upload a .svg to use as its piece on the tabletop map. AI restyling is unavailable for Rovo.".to_string()
                                } else {
                                    format!("Rename each tier, or upload a .svg to use as its piece on the tabletop map. Restyle AI has {} redraw it as a 2.5D piece in Bellona's style.", self.suggest_agent_label(cx))
                                };
                                bellona_components::hint_label("hint-name-your-units", "Name Your Units & Icons", hint, cx)
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(cx.theme().foreground)
                            }),
                    )
                    .child(self.name_set_chips(cx))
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
                                            .child(div().flex_1().min_w_0().child(Input::new(input_ent).field()))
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
                                                    .press()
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
                                                        .pressable()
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
}
