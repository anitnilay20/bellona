//! Step 5, Map & Launch: the summary before launching.

use super::*;

impl OnboardingView {
    pub(super) fn render_step_6(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                                super::super::counted_label(self.domains.len(), "domain"),
                                super::super::counted_label(
                                    self.routing_rules.len(),
                                    "routing rule"
                                )
                            ),
                            cx.theme(),
                        )),
                ),
        )
    }

    pub(super) fn summary_box(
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
}
