mod launch_step;
mod preview;
mod rules_step;
mod safety_steps;
mod scan_step;

use bellona_components::Pressable;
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
            .pressable()
            .px(px(10.0))
            .py(px(5.0))
            .rounded(radius::PILL)
            .bg(if active { t.secondary } else { t.background })
            .border_1()
            .border_color(if active { t.ring } else { t.border })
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
                                            .pressable()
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
                                            .press()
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
