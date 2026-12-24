//! A routing rule as a sentence: ordinal · when → agent. Suggestions are dashed, carry a
//! short why, and apply only when accepted.

use bellona_components::DesignButton as _;
use bellona_components::Pressable;
use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Handler, Monogram, tip};
use crate::style::{R_CONTROL, mono};

#[derive(IntoElement)]
pub struct RuleChip {
    id: SharedString,
    ordinal: Option<usize>,
    when: SharedString,
    agent: (Monogram, SharedString),
    why: Option<SharedString>,
    missing: bool,
    on_remove: Option<Handler>,
    on_accept: Option<Handler>,
    on_dismiss: Option<Handler>,
}

impl RuleChip {
    pub fn new(
        id: impl Into<SharedString>,
        when: impl Into<SharedString>,
        agent_monogram: Monogram,
        agent_name: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            ordinal: None,
            when: when.into(),
            agent: (agent_monogram, agent_name.into()),
            why: None,
            missing: false,
            on_remove: None,
            on_accept: None,
            on_dismiss: None,
        }
    }

    pub fn ordinal(mut self, n: usize) -> Self {
        self.ordinal = Some(n);
        self
    }

    /// A suggestion from the scan, with why it was suggested.
    pub fn suggestion(mut self, why: impl Into<SharedString>) -> Self {
        self.why = Some(why.into());
        self
    }

    /// Its agent isn't allowed here (or no longer exists).
    pub fn missing(mut self, missing: bool) -> Self {
        self.missing = missing;
        self
    }

    pub fn on_remove(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_remove = Some(std::rc::Rc::new(f));
        self
    }

    pub fn on_accept(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_accept = Some(std::rc::Rc::new(f));
        self
    }

    pub fn on_dismiss(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(std::rc::Rc::new(f));
        self
    }
}

impl RenderOnce for RuleChip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let id = self.id.clone();
        let suggested = self.why.is_some();
        let (m, name) = self.agent;
        div()
            .id(self.id)
            .min_h(px(36.))
            .px_3()
            .py_1()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(R_CONTROL))
            .border_1()
            .text_size(px(12.5))
            .map(|el| {
                if suggested {
                    el.border_dashed().border_color(theme.border)
                } else {
                    el.bg(theme.muted).border_color(theme.border)
                }
            })
            .when_some(self.ordinal, |el, n| {
                el.child(
                    mono(n.to_string(), &theme)
                        .flex_none()
                        .text_color(theme.muted_foreground),
                )
            })
            .when(suggested, |el| {
                el.child(
                    div()
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child("✦"),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(div().min_w_0().truncate().child(self.when))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(theme.muted_foreground)
                                    .child("→"),
                            )
                            .child(m.size(18.))
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .when(self.missing, |el| el.line_through())
                                    .child(name),
                            ),
                    )
                    .when_some(self.why, |el, why| {
                        el.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(why),
                        )
                    }),
            )
            .when_some(self.on_accept, |el, f| {
                el.child(
                    Button::new(SharedString::from(format!("{id}-accept")))
                        .sm()
                        .label("Accept")
                        .cursor_pointer()
                        .on_click(move |_, w, cx| f(w, cx)),
                )
            })
            .when_some(self.on_dismiss, |el, f| {
                el.child(
                    Button::new(SharedString::from(format!("{id}-dismiss")))
                        .sm()
                        .quiet()
                        .ghost()
                        .label("Dismiss")
                        .cursor_pointer()
                        .on_click(move |_, w, cx| f(w, cx)),
                )
            })
            .when_some(self.on_remove, |el, f| {
                el.child(
                    div()
                        .id(SharedString::from(format!("{id}-remove")))
                        .flex_none()
                        .px_1()
                        .cursor_pointer()
                        .text_color(theme.muted_foreground)
                        .hover(|s| s.text_color(theme.foreground))
                        .tooltip(tip("Remove this rule"))
                        .press()
                        .on_click(move |_, w, cx| f(w, cx))
                        .child("×"),
                )
            })
    }
}
