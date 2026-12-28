//! About Bellona: the product icon (handoff 6.2: 64–96 px, Idle), the name and the
//! version.

use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::{
    AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, Render, Styled, Window,
    div, px,
};

use bellona_components::BellonaLogo;

pub struct AboutPage {
    logo: Entity<BellonaLogo>,
}

impl AboutPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let logo = cx.new(|cx| BellonaLogo::new(px(80.), window, cx).idle_only());
        Self { logo }
    }
}

impl Render for AboutPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_2()
            .child(self.logo.clone())
            .child(
                div()
                    .mt_2()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Bellona"),
            )
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(format!("Version {}", env!("CARGO_PKG_VERSION"))),
            )
            .child(
                div()
                    .mt_2()
                    .text_color(theme.muted_foreground)
                    .child("Runs your coding agents in parallel, safely."),
            )
    }
}
