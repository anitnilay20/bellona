//! The verification result row: probing, ok, warn, fail. Every row that isn't ok ends
//! with the fix as a button, never only text.

use bellona_components::DesignButton as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    spinner::Spinner,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Handler;
use crate::style::{R_CONTROL, bad, bad_bg, ok, ok_bg, warn, warn_bg};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyTone {
    Probing,
    Ok,
    Warn,
    Fail,
}

#[derive(IntoElement)]
pub struct VerifyRow {
    id: SharedString,
    tone: VerifyTone,
    text: SharedString,
    /// The fix (`Open Terminal`, `Pick the binary…`) and what it does.
    fix: Option<(SharedString, Handler)>,
    retest: Option<Handler>,
}

impl VerifyRow {
    pub fn new(
        id: impl Into<SharedString>,
        tone: VerifyTone,
        text: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            tone,
            text: text.into(),
            fix: None,
            retest: None,
        }
    }

    pub fn fix(
        mut self,
        label: impl Into<SharedString>,
        f: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.fix = Some((label.into(), std::rc::Rc::new(f)));
        self
    }

    pub fn retest(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.retest = Some(std::rc::Rc::new(f));
        self
    }
}

impl RenderOnce for VerifyRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (fg, bg) = match self.tone {
            VerifyTone::Probing => (theme.sidebar_foreground, theme.sidebar),
            VerifyTone::Ok => (ok(&theme), ok_bg(&theme)),
            VerifyTone::Warn => (warn(&theme), warn_bg(&theme)),
            VerifyTone::Fail => (bad(&theme), bad_bg(&theme)),
        };
        let glyph = match self.tone {
            VerifyTone::Probing => None,
            VerifyTone::Ok => Some("✓"),
            VerifyTone::Warn => Some("!"),
            VerifyTone::Fail => Some("×"),
        };
        let id = self.id.clone();
        div()
            .id(self.id)
            .min_h(px(34.))
            .px(px(10.))
            .py(px(7.))
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(R_CONTROL))
            .bg(bg)
            .text_color(fg)
            .text_size(px(11.5))
            .map(|el| match glyph {
                None => el.child(Spinner::new().xsmall().color(fg)),
                Some(g) => el.child(div().flex_none().font_weight(FontWeight::BOLD).child(g)),
            })
            .child(div().flex_1().min_w_0().child(self.text))
            .when_some(self.fix, |el, (label, f)| {
                el.child(
                    Button::new(SharedString::from(format!("{id}-fix")))
                        .sm()
                        .label(label)
                        .cursor_pointer()
                        .on_click(move |_, w, cx| f(w, cx)),
                )
            })
            .when_some(self.retest, |el, f| {
                el.child(
                    Button::new(SharedString::from(format!("{id}-retest")))
                        .sm()
                        .quiet()
                        .ghost()
                        .label("Re-test")
                        .cursor_pointer()
                        .on_click(move |_, w, cx| f(w, cx)),
                )
            })
    }
}
