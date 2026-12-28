use bellona_components::DesignButton as _;
use bellona_components::Pressable;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    spinner::Spinner,
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::{
    actions::NewTab,
    ui::{
        browser::BrowserWindow,
        island::{IslandColors, RADIUS_SMALL, squircle},
    },
};

impl BrowserWindow {
    pub(in crate::ui) fn render_tab_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let colors = IslandColors::get(cx);

        h_flex()
            .id("tab-strip")
            .flex_1()
            .min_w_0()
            .h_full()
            .gap_1()
            .items_center()
            .overflow_x_scroll()
            .children(self.tabs.iter().enumerate().map(|(ix, tab)| {
                let active = ix == self.active;
                let id = tab.id;
                // A tab an AI agent uses says so: a bot badge, lit while it acts.
                let used = crate::agent::agent_use(id, cx);
                let acting = used.is_some() && crate::agent::recently_active(id, cx);
                let icon = if tab.loading {
                    Spinner::new().xsmall().into_any_element()
                } else if used.is_some() {
                    Icon::new(IconName::Bot)
                        .text_color(if acting {
                            crate::agent::AGENT_ACCENT
                        } else {
                            muted
                        })
                        .into_any_element()
                } else if tab.is_settings() {
                    IconName::Settings.into_any_element()
                } else {
                    IconName::Globe.into_any_element()
                };
                h_flex()
                    .id(("tab", id))
                    .relative()
                    .flex_shrink_0()
                    .w(px(200.))
                    .h(px(30.))
                    .px_2()
                    .gap_2()
                    .items_center()
                    .rounded(px(RADIUS_SMALL))
                    .text_sm()
                    .text_color(if active { fg } else { muted })
                    .when(active, |el| {
                        el.shadow(colors.shadow(0.5)).child(squircle(
                            RADIUS_SMALL,
                            colors.surface,
                            Some(colors.border),
                        ))
                    })
                    .when(!active, |el| el.hover(|s| s.bg(colors.hover)))
                    .child(div().flex_shrink_0().size_4().child(icon))
                    .child(div().flex_1().min_w_0().truncate().child(tab.label()))
                    .when_some(used, |el, used| {
                        let line = used.line();
                        el.tooltip(move |_, cx| cx.new(|_| Tooltip::new(line.clone())).into())
                    })
                    .child(
                        Button::new(("close-tab", id))
                            .icon_sm()
                            .dim()
                            .ghost()
                            .icon(IconName::Close)
                            .tooltip("Close tab")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if let Some(ix) = this.tab_ix(id) {
                                    this.close_tab_at(ix, window, cx);
                                }
                            })),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            if let Some(ix) = this.tab_ix(id) {
                                this.close_tab_at(ix, window, cx);
                            }
                        }),
                    )
                    .press()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(ix) = this.tab_ix(id) {
                            this.activate(ix, window, cx);
                        }
                    }))
            }))
            .child(
                div().child(
                    bellona_components::IconButton::new("new-tab", IconName::Plus, "New tab")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.new_tab(&NewTab, window, cx)),
                        ),
                ),
            )
    }
}
