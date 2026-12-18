//! Find in page: a small floating island over the top right of the page.

use gpui_kit::component::{
    IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
};
use gpui_kit::*;

use crate::{
    actions::CloseFind,
    ui::{
        browser::BrowserWindow,
        island::{IslandColors, RADIUS_CONTROL, squircle},
    },
};

impl BrowserWindow {
    pub(in crate::ui) fn render_find_bar(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        if !self.find_open || self.active_tab().is_settings() {
            return None;
        }
        let colors = IslandColors::get(cx);
        let step = |backwards: bool| {
            cx.listener(
                move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    let query = this.find_input.read(cx).value().to_string();
                    this.find_in_page(&query, backwards, cx);
                },
            )
        };
        Some(
            h_flex()
                .absolute()
                .top_3()
                .right_3()
                .w(px(340.))
                .h(px(40.))
                .pl_3()
                .pr_1()
                .gap_0p5()
                .items_center()
                .rounded(px(RADIUS_CONTROL))
                .shadow(colors.shadow(2.))
                .occlude()
                .child(squircle(
                    RADIUS_CONTROL,
                    colors.surface,
                    Some(colors.border),
                ))
                .child(
                    div()
                        .flex_1()
                        .child(Input::new(&self.find_input).small().appearance(false)),
                )
                .child(
                    Button::new("find-prev")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronUp)
                        .tooltip("Previous match")
                        .on_click(step(true)),
                )
                .child(
                    Button::new("find-next")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronDown)
                        .tooltip("Next match")
                        .on_click(step(false)),
                )
                .child(
                    Button::new("find-close")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip("Close")
                        .on_click(cx.listener(|this, _, w, cx| this.close_find(&CloseFind, w, cx))),
                ),
        )
    }
}
