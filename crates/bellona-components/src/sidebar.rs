use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{IconButton, radius};

/// Reusable collapsible context sidebar shell used by every page (`Chats`, `Orchestrator`, `Ide`, `Settings`).
#[derive(IntoElement)]
pub struct Sidebar {
    title: SharedString,
    width: Pixels,
    header_action: Option<AnyElement>,
    footer: Option<AnyElement>,
    on_close: Option<crate::ClickHandler>,
    fill: bool,
    headless: bool,
    children: Vec<AnyElement>,
}

impl Sidebar {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            width: px(248.0),
            header_action: None,
            footer: None,
            on_close: None,
            fill: false,
            headless: false,
            children: Vec::new(),
        }
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    pub fn header_action(mut self, action: impl IntoElement) -> Self {
        self.header_action = Some(action.into_any_element());
        self
    }

    pub fn footer(mut self, footer: impl IntoElement) -> Self {
        self.footer = Some(footer.into_any_element());
        self
    }

    /// The body is one child that fills it and scrolls itself (a file tree, a virtual
    /// list), with no padding, instead of a padded, scrolling column of rows.
    pub fn fill(mut self, fill: bool) -> Self {
        self.fill = fill;
        self
    }

    /// No header row: the rows start at the top (the collapse button goes in the footer).
    pub fn headless(mut self, headless: bool) -> Self {
        self.headless = headless;
        self
    }

    pub fn on_close(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_close = Some(Rc::new(handler));
        self
    }
}

impl ParentElement for Sidebar {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Sidebar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let on_close = self.on_close;

        v_flex()
            .w(self.width)
            .h_full()
            .flex_shrink_0()
            .rounded(radius::ISLAND)
            .bg(t.sidebar)
            .border_1()
            .border_color(t.border)
            .overflow_hidden()
            .when(!self.headless, |col| {
                col.child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .items_center()
                        .px(px(12.0))
                        .py(px(10.0))
                        .border_b_1()
                        .border_color(t.border)
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.foreground)
                                .child(self.title),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(4.0))
                                .when_some(self.header_action, |row, act| row.child(act))
                                .child(
                                    IconButton::new(
                                        "collapse-sidebar-btn",
                                        IconName::PanelLeft,
                                        "Collapse Sidebar",
                                    )
                                    .when_some(on_close, |btn, cb| {
                                        btn.on_click(move |ev, win, cx| cb(ev, win, cx))
                                    }),
                                ),
                        ),
                )
            })
            .map(|col| {
                if self.fill {
                    col.child(
                        v_flex()
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .children(self.children),
                    )
                } else {
                    col.child(
                        v_flex()
                            .id("context-sidebar-body")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p(px(10.0))
                            .gap(px(6.0))
                            .children(self.children),
                    )
                }
            })
            .when_some(self.footer, |col, footer| {
                col.child(
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .border_t_1()
                        .border_color(t.border)
                        .child(footer),
                )
            })
    }
}
