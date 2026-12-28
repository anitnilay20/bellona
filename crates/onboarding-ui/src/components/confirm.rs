//! The destructive confirm: an overlay, a consequence line, what's affected, a choice.
//! Cancel is the default; Enter never triggers the destructive button (the view maps
//! Enter and Esc to Cancel while it's open).

use bellona_components::DesignButton as _;
use bellona_components::Pressable;
use gpui_kit::component::{ActiveTheme as _, button::Button};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Handler, Monogram};
use crate::style::{R_PANEL, bad, bad_bg, kbd};

#[derive(IntoElement)]
pub struct ConfirmDialog {
    id: SharedString,
    monogram: Option<Monogram>,
    title: SharedString,
    consequence: SharedString,
    affected: Option<AnyElement>,
    danger_label: SharedString,
    on_cancel: Option<Handler>,
    on_confirm: Option<Handler>,
}

impl ConfirmDialog {
    pub fn new(
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        consequence: impl Into<SharedString>,
        danger_label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            monogram: None,
            title: title.into(),
            consequence: consequence.into(),
            affected: None,
            danger_label: danger_label.into(),
            on_cancel: None,
            on_confirm: None,
        }
    }

    pub fn monogram(mut self, m: Monogram) -> Self {
        self.monogram = Some(m);
        self
    }

    /// The inset card listing what's affected and any choice.
    pub fn affected(mut self, el: impl IntoElement) -> Self {
        self.affected = Some(el.into_any_element());
        self
    }

    pub fn on_cancel(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_cancel = Some(std::rc::Rc::new(f));
        self
    }

    pub fn on_confirm(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_confirm = Some(std::rc::Rc::new(f));
        self
    }
}

impl RenderOnce for ConfirmDialog {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let id = self.id.clone();
        let cancel = self.on_cancel.clone();
        div()
            .id(SharedString::from(format!("{id}-overlay")))
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(hsla(0., 0., 0., 0.45))
            .occlude()
            .when_some(cancel, |el, f| {
                el.on_mouse_down(MouseButton::Left, move |_, w, cx| f(w, cx))
            })
            .child(
                div()
                    .id(self.id)
                    .w(px(460.))
                    .p(px(18.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .rounded(px(R_PANEL))
                    .bg(theme.popover)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when_some(self.monogram, |el, m| el.child(m))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.title),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(self.consequence),
                    )
                    .when_some(self.affected, |el, a| {
                        el.child(
                            div()
                                .p_3()
                                .rounded(px(10.))
                                .bg(theme.background)
                                .border_1()
                                .border_color(theme.border)
                                .text_sm()
                                .child(a),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .items_center()
                            .gap_2()
                            .when_some(self.on_cancel, |el, f| {
                                el.child(
                                    Button::new(SharedString::from(format!("{id}-cancel")))
                                        .sm()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .child("Cancel")
                                                .child(kbd("esc", &theme)),
                                        )
                                        .cursor_pointer()
                                        .on_click(move |_, w, cx| f(w, cx)),
                                )
                            })
                            .when_some(self.on_confirm, |el, f| {
                                el.child(
                                    div()
                                        .id(SharedString::from(format!("{id}-confirm")))
                                        .h(px(28.))
                                        .px_3()
                                        .flex()
                                        .items_center()
                                        .rounded(px(8.))
                                        .cursor_pointer()
                                        .bg(bad_bg(&theme))
                                        .text_color(bad(&theme))
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .hover(|s| s.opacity(0.85))
                                        .press()
                                        .on_click(move |_, w, cx| f(w, cx))
                                        .child(self.danger_label),
                                )
                            }),
                    ),
            )
    }
}
