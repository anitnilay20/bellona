//! The rule row (spec §7G): a toggle · the sentence with its target in bold · the
//! structured form as a mono chip · `used 12× this week` or `never fired`.
//!
//! Bellona 2: the structured form shows only while the row is hovered or focused (and
//! always on a group's first row); it fades in over 160 ms.

use std::time::Duration;

use bellona_components::motion;
use gpui_kit::component::{h_flex, switch::Switch};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{model::Rule, text};

use super::{ToggleHandler, mono_chip, theme};

#[derive(IntoElement)]
pub struct RuleRow {
    id: SharedString,
    enabled: bool,
    sentence: (String, String, String),
    form: String,
    usage: String,
    on_toggle: Option<ToggleHandler>,
    /// Show the structured form: the row is hovered or focused, or first in its group.
    show_form: bool,
    /// The form was revealed by hover or focus, so it fades in (the first row's doesn't).
    reveal: bool,
}

impl RuleRow {
    pub fn new(rule: &Rule) -> Self {
        Self {
            id: format!("rule-{}", rule.id).into(),
            enabled: rule.enabled,
            sentence: text::rule_sentence_parts(rule),
            form: text::rule_form(rule),
            usage: text::rule_usage(rule),
            on_toggle: None,
            show_form: true,
            reveal: false,
        }
    }

    /// Show the structured form (`reveal`: it just appeared on hover or focus, so it
    /// fades in).
    pub fn show_form(mut self, show: bool, reveal: bool) -> Self {
        self.show_form = show;
        self.reveal = reveal;
        self
    }

    pub fn on_toggle(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(std::rc::Rc::new(f));
        self
    }
}

impl RenderOnce for RuleRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let form_id = SharedString::from(format!("{}-form", self.id));
        let theme = theme(cx);
        let (before, target, after) = self.sentence;
        h_flex()
            .id(self.id.clone())
            .min_h(px(36.))
            .gap_2()
            .items_center()
            .text_sm()
            .when(!self.enabled, |el| el.opacity(0.6))
            .child(
                Switch::new(SharedString::from(format!("{}-switch", self.id)))
                    .checked(self.enabled)
                    .when_some(self.on_toggle, |s, f| {
                        s.cursor_pointer()
                            .on_click(move |on: &bool, w, cx| f(*on, w, cx))
                    }),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .flex_shrink(1.)
                    .child(before)
                    .when(!target.is_empty(), |el| {
                        el.child(div().font_weight(FontWeight::SEMIBOLD).child(target))
                    })
                    .child(after),
            )
            .when(self.show_form && !self.form.is_empty(), |el| {
                let chip = mono_chip(self.form, &theme);
                if self.reveal {
                    el.child(motion::arrive(
                        chip,
                        form_id,
                        3.0,
                        motion::T_MENU,
                        Duration::ZERO,
                        motion::e_out,
                        cx,
                    ))
                } else {
                    el.child(chip)
                }
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(self.usage),
            )
    }
}
