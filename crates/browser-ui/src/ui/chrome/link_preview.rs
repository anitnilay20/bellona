//! The address of a hovered link, shown in a small pill over the bottom left of the
//! page (there is no status bar).

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::ui::{
    browser::BrowserWindow,
    island::{IslandColors, RADIUS_SMALL, squircle},
};

impl BrowserWindow {
    pub(in crate::ui) fn render_link_preview(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let link = self.hovered_link.clone()?;
        let colors = IslandColors::get(cx);
        Some(
            div()
                .absolute()
                .bottom_2()
                .left_2()
                .max_w(relative(0.6))
                .px_2p5()
                .py_1()
                .rounded(px(RADIUS_SMALL))
                .shadow(colors.shadow(1.))
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(squircle(RADIUS_SMALL, colors.surface, Some(colors.border)))
                .child(div().relative().truncate().child(link)),
        )
    }
}
