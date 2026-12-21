use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::components::{RailButton, radius};
use crate::rail::{NavRail, RailIcon};
use crate::router::Route;

fn render_rail_icon(icon: RailIcon) -> AnyElement {
    match icon {
        RailIcon::Kit(name) => name.into_any_element(),
        RailIcon::Custom(icon) => Icon::new(icon).size(px(16.0)).into_any_element(),
    }
}

impl RenderOnce for NavRail {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let border_color = cx.theme().border;
        let bg = cx.theme().background;
        let fg = cx.theme().foreground;
        let on_select = self.on_select;
        let active = self.active;
        let last_idx = self.items.len().saturating_sub(1);
        let top_items: Vec<_> = self.items.iter().take(last_idx).cloned().collect();
        let bottom_item = self.items.last().cloned();

        v_flex()
            .w(px(36.0))
            .h_full()
            .flex_shrink_0()
            .bg(bg)
            .items_center()
            .justify_between()
            .py(px(2.0))
            .child(
                v_flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("rail-logo")
                            .w(px(36.0))
                            .h(px(36.0))
                            .rounded(radius::CONTROL)
                            .overflow_hidden()
                            .border_1()
                            .border_color(border_color)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .tooltip(|_, cx| {
                                cx.new(|_| Tooltip::new("Bellona — Command Center")).into()
                            })
                            .child(match self.app_icon {
                                Some(src) => img(src)
                                    .size_full()
                                    .object_fit(ObjectFit::Cover)
                                    .into_any_element(),
                                None => div()
                                    .text_color(fg)
                                    .child(IconName::Sparkles)
                                    .into_any_element(),
                            })
                            .when_some(on_select.clone(), |el, cb| {
                                el.on_click(move |_, window, cx| {
                                    cb(Route::Orchestrator, window, cx);
                                })
                            }),
                    )
                    .child(div().h(px(4.0)))
                    .children(top_items.into_iter().map(|item| {
                        let cb = on_select.clone();
                        let route = item.route;
                        let is_active =
                            std::mem::discriminant(&active) == std::mem::discriminant(&route);
                        RailButton::new(item.id, render_rail_icon(item.icon))
                            .active(is_active)
                            .tooltip(item.tooltip)
                            .when_some(cb, |btn, handler| {
                                btn.on_click(move |_, window, cx| handler(route, window, cx))
                            })
                    })),
            )
            .when_some(bottom_item, |col, item| {
                let cb = on_select.clone();
                let route = item.route;
                let is_active = std::mem::discriminant(&active) == std::mem::discriminant(&route);
                col.child(
                    v_flex().items_center().child(
                        RailButton::new(item.id, render_rail_icon(item.icon))
                            .active(is_active)
                            .tooltip(item.tooltip)
                            .when_some(cb, |btn, handler| {
                                btn.on_click(move |_, window, cx| handler(route, window, cx))
                            }),
                    ),
                )
            })
    }
}
