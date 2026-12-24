//! A safety toggle card: switch · title · scope pill · one plain sentence · which agents
//! it applies to (dimmed when exempt, with the reason). Unavailable: dimmed, never hidden.

use gpui_kit::component::{ActiveTheme as _, Disableable as _, switch::Switch};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Monogram, ToggleHandler, tip};
use crate::style::{R_CARD, pill};

/// One agent in the "Applies to" row; `exempt` says why it isn't covered.
#[derive(Clone)]
pub struct AppliesTo {
    pub monogram: Monogram,
    pub name: String,
    pub exempt: Option<String>,
}

#[derive(IntoElement)]
pub struct SafetyToggleCard {
    id: SharedString,
    title: SharedString,
    scope: SharedString,
    sentence: SharedString,
    /// `None`: not available here (the reason goes in `scope`).
    on: Option<bool>,
    applies: Vec<AppliesTo>,
    on_toggle: Option<ToggleHandler>,
}

impl SafetyToggleCard {
    pub fn new(
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        scope: impl Into<SharedString>,
        sentence: impl Into<SharedString>,
        on: Option<bool>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            scope: scope.into(),
            sentence: sentence.into(),
            on,
            applies: Vec::new(),
            on_toggle: None,
        }
    }

    pub fn applies(mut self, applies: Vec<AppliesTo>) -> Self {
        self.applies = applies;
        self
    }

    pub fn on_toggle(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(std::rc::Rc::new(f));
        self
    }
}

impl RenderOnce for SafetyToggleCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let id = self.id.clone();
        let available = self.on.is_some();
        let exempt_note: Vec<String> = self
            .applies
            .iter()
            .filter_map(|a| a.exempt.as_ref().map(|why| format!("{} {why}", a.name)))
            .collect();
        div()
            .id(self.id)
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .rounded(px(R_CARD))
            .bg(theme.muted)
            .border_1()
            .border_color(theme.border)
            .when(!available, |el| el.opacity(0.6))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Switch::new(SharedString::from(format!("{id}-switch")))
                            .checked(self.on.unwrap_or(false))
                            .disabled(!available)
                            .when_some(self.on_toggle.filter(|_| available), |s, f| {
                                s.cursor_pointer()
                                    .on_click(move |on: &bool, w, cx| f(*on, w, cx))
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.title),
                    )
                    .child(pill(self.scope, theme.muted_foreground, theme.popover)),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(self.sentence),
            )
            .when(!self.applies.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Applies to")
                        .children(self.applies.into_iter().enumerate().map(|(i, a)| {
                            let why = a
                                .exempt
                                .clone()
                                .map(|w| format!("{} · {w}", a.name))
                                .unwrap_or_else(|| a.name.clone());
                            div()
                                .id(SharedString::from(format!("{id}-ap-{i}")))
                                .when(a.exempt.is_some(), |el| el.opacity(0.35))
                                .tooltip(tip(why))
                                .child(a.monogram.size(18.))
                        }))
                        .when(!exempt_note.is_empty(), |el| {
                            el.child(div().ml_1().child(format!("· {}", exempt_note.join(", "))))
                        }),
                )
            })
    }
}
