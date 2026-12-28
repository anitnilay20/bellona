//! The digest bar (spec §5 main island 2): `Since you left (09:40) · 4 PRs merged · …`
//! with Open feed and Dismiss, on the muted surface.

use bellona_components::DesignButton as _;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::text::Digest;

use super::{Handler, theme};

#[derive(IntoElement)]
pub struct DigestBar {
    text: String,
    on_open_feed: Option<Handler>,
    on_dismiss: Option<Handler>,
}

impl DigestBar {
    pub fn new(digest: &Digest) -> Self {
        Self {
            text: digest.text(),
            on_open_feed: None,
            on_dismiss: None,
        }
    }

    pub fn on_open_feed(mut self, f: Handler) -> Self {
        self.on_open_feed = Some(f);
        self
    }

    pub fn on_dismiss(mut self, f: Handler) -> Self {
        self.on_dismiss = Some(f);
        self
    }
}

impl RenderOnce for DigestBar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        h_flex()
            .h(px(32.))
            .px_3()
            .gap_2()
            .items_center()
            .rounded(px(10.))
            .bg(theme.muted)
            .text_sm()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(self.text),
            )
            .when_some(self.on_open_feed, |el, f| {
                el.child(
                    Button::new("digest-open-feed")
                        .sm()
                        .quiet()
                        .ghost()
                        .label("Open feed")
                        .cursor_pointer()
                        .on_click(move |_, w, cx| f(w, cx)),
                )
            })
            .when_some(self.on_dismiss, |el, f| {
                el.child(
                    Button::new("digest-dismiss")
                        .sm()
                        .quiet()
                        .ghost()
                        .label("Dismiss")
                        .cursor_pointer()
                        .on_click(move |_, w, cx| f(w, cx)),
                )
            })
    }
}
