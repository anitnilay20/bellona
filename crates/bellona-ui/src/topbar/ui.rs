use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon, TitleBar, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::assets::BellonaIcon;
use crate::components::{IconButton, radius};
use crate::topbar::TopBar;

impl RenderOnce for TopBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let bg = t.background;
        let card = t.muted;
        let border = t.border;
        let fg = t.foreground;
        let green = t.green;
        let yellow = t.yellow;
        let red = t.red;
        let collapsed = self.sidebar_collapsed;
        let browser_open = self.browser_open;
        let terminal_open = self.terminal_open;
        let on_toggle = self.on_toggle_sidebar;
        let on_toggle_browser = self.on_toggle_browser;
        let on_toggle_terminal = self.on_toggle_terminal;
        let on_browser_full_width = self.on_browser_full_width;

        TitleBar::new().h(px(44.0)).bg(bg).border_b_0().child(
            h_flex()
                .w_full()
                .h_full()
                .justify_between()
                .items_center()
                .pr(px(12.0))
                .child(
                    h_flex()
                        .gap(px(10.0))
                        .items_center()
                        .when(collapsed, |row| {
                            row.child(
                                IconButton::new("open-sb", IconName::PanelLeft, "Open Sidebar")
                                    .when_some(on_toggle, |btn, cb| {
                                        btn.on_click(move |ev, win, cx| cb(ev, win, cx))
                                    }),
                            )
                        })
                        .when(!collapsed, |row| row.child(div().w(px(220.0))))
                        .child(div().w(px(1.0)).h_full().bg(cx.theme().border))
                        .when_some(self.on_back, |row, back| {
                            row.child(
                                IconButton::new(
                                    "topbar-back",
                                    IconName::ChevronLeft,
                                    "Back to the Command Center",
                                )
                                .on_click(move |ev, win, cx| back(ev, win, cx)),
                            )
                        })
                        .when_some(self.project, |row, picker| {
                            row.child(picker).child(
                                div()
                                    .ml(px(-6.0))
                                    .text_size(px(13.0))
                                    .text_color(cx.theme().muted_foreground.opacity(0.5))
                                    .child("/"),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg)
                                .child(self.title),
                        )
                        .when_some(self.fps, |row, fps| {
                            let fps_color = if fps >= 55 {
                                green
                            } else if fps >= 25 {
                                yellow
                            } else {
                                red
                            };
                            row.child(
                                div()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(radius::BADGE)
                                    .bg(card)
                                    .border_1()
                                    .border_color(border)
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fps_color)
                                    .child(format!("{fps} FPS")),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .when_some(self.extra_controls, |row, controls| {
                            row.child(controls)
                                .child(div().w(px(1.0)).h(px(16.0)).mx(px(2.0)).bg(border))
                        })
                        .child(
                            IconButton::new(
                                "terminal-sb",
                                Icon::new(BellonaIcon::Terminal),
                                if terminal_open {
                                    "Close Terminal"
                                } else {
                                    "Open Terminal"
                                },
                            )
                            .when(terminal_open, |btn| btn.color(fg))
                            .when_some(on_toggle_terminal, |btn, cb| {
                                btn.on_click(move |ev, win, cx| cb(ev, win, cx))
                            }),
                        )
                        .when(self.browser_open, |this| {
                            this.child(
                                IconButton::new(
                                    "browser-full-wdith",
                                    IconName::Maximize,
                                    "Expand Browser Window",
                                )
                                .when(browser_open, |btn| btn.color(fg))
                                .when_some(on_browser_full_width, |btn, cb| {
                                    btn.on_click(move |ev, win, cx| cb(ev, win, cx))
                                }),
                            )
                        })
                        .child(
                            IconButton::new(
                                "browser-sb",
                                IconName::Globe,
                                if browser_open {
                                    "Close Browser"
                                } else {
                                    "Open Browser"
                                },
                            )
                            .when(browser_open, |btn| btn.color(fg))
                            .when_some(on_toggle_browser, |btn, cb| {
                                btn.on_click(move |ev, win, cx| cb(ev, win, cx))
                            }),
                        ),
                ),
        )
    }
}
