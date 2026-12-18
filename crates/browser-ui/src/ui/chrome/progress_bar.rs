//! The thin load-progress bar along the top edge of the page island.

use std::time::Instant;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::ui::{browser::BrowserWindow, island::RADIUS_CONTENT};

impl BrowserWindow {
    pub(in crate::ui) fn render_progress_bar(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let progress = self.active_tab().progress?;
        let opacity = progress.opacity(Instant::now());
        let dark = cx.theme().mode.is_dark();
        // System blue, as Safari uses.
        let accent = if dark {
            hsla(211. / 360., 1., 0.52, 1.)
        } else {
            hsla(211. / 360., 1., 0.5, 1.)
        };
        // Inset from the island's curved corners so the bar never sticks out of them.
        let inset = px(RADIUS_CONTENT * 0.5);
        Some(
            div()
                .absolute()
                .top_0()
                .left(inset)
                .right(inset)
                .h(px(2.5))
                .child(
                    div()
                        .h_full()
                        .w(relative(progress.fraction()))
                        .rounded_full()
                        .bg(accent)
                        .opacity(opacity)
                        .shadow(vec![BoxShadow {
                            color: accent.opacity(0.55 * opacity),
                            offset: point(px(0.), px(0.)),
                            blur_radius: px(4.),
                            spread_radius: px(0.),
                            inset: false,
                        }]),
                ),
        )
    }
}
