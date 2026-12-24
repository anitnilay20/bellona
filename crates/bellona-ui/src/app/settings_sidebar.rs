//! The settings sidebar's rows: plain links to one page, and the integrations, where
//! the one that is open unfolds to list its pages, which pick the page its settings
//! show.

use bellona_components::Pressable;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, BorrowAppContext, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};

use crate::app::App;
use crate::components::{SidebarRow, radius};
use crate::router::{Route, Router, SettingRoutes};
use crate::settings::Settings;

/// A settings sidebar row that opens `route` (no sub-pages), lit while it is open.
pub(crate) fn settings_link(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    route: SettingRoutes,
    open_tab: SettingRoutes,
) -> SidebarRow {
    SidebarRow::new(id, icon, label)
        .active(open_tab == route)
        .on_click(move |_, _, cx| {
            cx.update_global::<Router, _>(|r, _| r.push(Route::Settings(route)));
        })
}

impl App {
    pub(crate) fn settings_integration(
        &self,
        id: &'static str,
        icon: impl IntoElement,
        label: &'static str,
        route: SettingRoutes,
        open_tab: SettingRoutes,
        cx: &Context<Self>,
    ) -> AnyElement {
        let open = open_tab == route;
        let t = cx.theme();
        let (fg, muted, hover_bg, active_bg, border) = (
            t.foreground,
            t.muted_foreground,
            t.accent,
            t.secondary,
            t.border,
        );
        let pages = Settings::sub_pages(route);
        let label_fg = if open { fg } else { muted };

        let header =
            h_flex()
                .id(id)
                .w_full()
                .items_center()
                .gap(px(8.0))
                .px(px(8.0))
                .py(px(5.0))
                .rounded(radius::PILL)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .child(div().text_color(label_fg).text_size(px(13.0)).child(icon))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(label_fg)
                        .truncate()
                        .child(label),
                )
                .when(!pages.is_empty(), |this| {
                    this.child(div().text_color(muted).text_size(px(12.0)).child(Icon::new(
                        if open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        },
                    )))
                })
                .press()
                .on_click(move |_, _, cx| {
                    cx.update_global::<Router, _>(|r, _| r.push(Route::Settings(route)));
                });

        let unfolded = (open && !pages.is_empty()).then(|| {
            let settings = self.settings_view.clone();
            let selected = settings.read(cx).selected_sub_page(route, cx);
            v_flex()
                .ml(px(14.0))
                .my(px(2.0))
                .pl(px(6.0))
                .gap(px(1.0))
                .border_l_1()
                .border_color(border)
                .children(pages.into_iter().enumerate().map(|(ix, title)| {
                    let active = ix == selected;
                    let settings = settings.clone();
                    div()
                        .id((id, ix))
                        .w_full()
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(radius::PILL)
                        .cursor_pointer()
                        .text_xs()
                        .truncate()
                        .text_color(if active { fg } else { muted })
                        .when(active, |s| s.bg(active_bg))
                        .hover(move |s| s.bg(hover_bg))
                        .child(title)
                        .press()
                        .on_click(move |_, _, cx| {
                            settings
                                .update(cx, |settings, cx| settings.select_sub_page(route, ix, cx));
                        })
                }))
        });

        v_flex()
            .w_full()
            .child(header)
            .children(unfolded)
            .into_any_element()
    }
}
