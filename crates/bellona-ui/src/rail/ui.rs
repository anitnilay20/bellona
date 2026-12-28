use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::components::{RailButton, radius};
use crate::rail::{NavRail, RailIcon};

fn render_rail_icon(icon: RailIcon) -> AnyElement {
    match icon {
        RailIcon::Kit(name) => name.into_any_element(),
        RailIcon::Custom(icon) => Icon::new(icon).size(px(16.0)).into_any_element(),
    }
}

impl RenderOnce for NavRail {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bg = cx.theme().background;
        let fg = cx.theme().foreground;
        let on_select = self.on_select;
        let active = self.active;
        let badge = self.badge;
        // The vivid one of the theme's two warning colors, with the background on it.
        let (warn_base, warn_fg) = (cx.theme().warning, cx.theme().warning_foreground);
        let stands_out = |c: Hsla| (c.l - bg.l).abs();
        let tint = warn_base.a < 0.5;
        let warn = if warn_fg.s > 0.3 && (tint || stands_out(warn_fg) > stands_out(warn_base)) {
            warn_fg
        } else {
            warn_base
        };
        let warn_on: Hsla = gpui_kit::rgb(0x1f1600).into();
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
                    .child(match self.logo {
                        // The live logo: not a way to navigate; hover darts it, a click rolls it.
                        Some(logo) => div().size(px(36.0)).child(logo).into_any_element(),
                        None => div()
                            .id("rail-logo")
                            .size(px(36.0))
                            .rounded(radius::CONTROL)
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(|_, cx| cx.new(|_| Tooltip::new("Bellona")).into())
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
                            .into_any_element(),
                    })
                    .child(div().h(px(4.0)))
                    .children(top_items.into_iter().map(|item| {
                        let cb = on_select.clone();
                        let route = item.route;
                        let is_active =
                            std::mem::discriminant(&active) == std::mem::discriminant(&route);
                        let count = badge.filter(|(r, _)| *r == route).map(|(_, n)| n);
                        div()
                            .relative()
                            .child(
                                RailButton::new(item.id, render_rail_icon(item.icon))
                                    .active(is_active)
                                    .tooltip(item.tooltip)
                                    .when_some(cb, |btn, handler| {
                                        btn.on_click(move |_, window, cx| {
                                            handler(route, window, cx)
                                        })
                                    }),
                            )
                            .when_some(count, |el, n| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top(px(-2.0))
                                        .right(px(-2.0))
                                        .min_w(px(14.0))
                                        .h(px(14.0))
                                        .px(px(3.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_full()
                                        .bg(warn)
                                        .text_color(warn_on)
                                        .text_size(px(9.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(bellona_components::motion::rolling_count(
                                            "rail-needs",
                                            n,
                                            px(14.0),
                                            cx,
                                        )),
                                )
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
