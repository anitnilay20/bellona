use bellona_components::DesignButton as _;
use gpui_kit::component::{
    IconName,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::*;

use super::truncate;
use crate::{state::AppState, ui::browser::BrowserWindow};

impl BrowserWindow {
    pub(in crate::ui) fn render_bookmarks_bar(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let bookmarks: Vec<_> = AppState::get(cx).library.bar_bookmarks().cloned().collect();
        if bookmarks.is_empty() {
            return None;
        }
        Some(
            h_flex()
                .id("bookmarks-bar")
                .px_3()
                .pb_1()
                .gap_1()
                .overflow_x_scroll()
                .children(bookmarks.into_iter().enumerate().map(|(ix, b)| {
                    let url = b.url.clone();
                    Button::new(("bookmark-item", ix))
                        .sm()
                        .quiet()
                        .ghost()
                        .icon(IconName::Star)
                        .label(truncate(&b.label(), 28))
                        .tooltip(b.url.clone())
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                            // ⌘-click opens in a background tab, like other browsers.
                            if ev.modifiers().secondary(cx) {
                                this.open_url_in_new_tab(url.clone(), false, window, cx);
                            } else {
                                this.navigate(&url, window, cx);
                            }
                        }))
                })),
        )
    }
}
