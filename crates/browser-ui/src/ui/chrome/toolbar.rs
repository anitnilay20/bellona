use browser_core::omnibox;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    menu::{DropdownMenu as _, PopupMenuItem},
    spinner::Spinner,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::truncate;
use crate::{
    actions::*,
    blocker,
    state::AppState,
    ui::{
        browser::BrowserWindow,
        island::{IslandColors, RADIUS_CONTROL, squircle},
    },
};

impl BrowserWindow {
    pub(in crate::ui) fn render_toolbar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let address_focused = self.address.focus_handle(cx).is_focused(window);
        let colors = IslandColors::get(cx);
        let tab = self.active_tab();
        let (loading, zoom, is_settings) = (tab.loading, tab.zoom, tab.is_settings());
        let state = AppState::get(cx);
        let bookmarked = state.library.is_bookmarked(&tab.url);
        let blocking_on = state.settings.block_ads || state.settings.block_trackers;
        let is_web = tab.url.starts_with("http://") || tab.url.starts_with("https://");
        let site_blocked = blocker::active_for(&tab.url, cx);
        let site = browser_core::adblock::site_of(&tab.url).unwrap_or_default();
        let history: Vec<(String, String)> = state
            .library
            .history
            .iter()
            .take(12)
            .map(|e| (truncate(&e.label(), 48), e.url.clone()))
            .collect();
        let recently_closed: Vec<String> = state
            .closed_tabs
            .recent()
            .take(8)
            .map(|t| truncate(&t.label(), 48))
            .collect();
        // Drawn after everything else so it sits above the page (and the native web view).
        let suggestions = (!self.omnibox.suggestions.is_empty())
            .then(|| deferred(self.render_suggestions(cx)).with_priority(1));
        let theme = cx.theme();
        let browser = cx.entity();

        let site_icon = if loading {
            Spinner::new().xsmall().into_any_element()
        } else if is_settings {
            IconName::Settings.into_any_element()
        } else if omnibox::is_secure(&tab.url) {
            IconName::Globe.into_any_element()
        } else {
            IconName::TriangleAlert.into_any_element()
        };

        let ring = theme.ring;
        h_flex()
            .px_3()
            .pt_0p5()
            .pb_2()
            .gap_1()
            .items_center()
            .child(
                Button::new("back")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowLeft)
                    .tooltip("Back")
                    .disabled(is_settings)
                    .on_click(cx.listener(|this, _, w, cx| this.go_back(&GoBack, w, cx))),
            )
            .child(
                Button::new("forward")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowRight)
                    .tooltip("Forward")
                    .disabled(is_settings)
                    .on_click(cx.listener(|this, _, w, cx| this.go_forward(&GoForward, w, cx))),
            )
            .child(if loading {
                Button::new("stop")
                    .ghost()
                    .small()
                    .icon(IconName::Close)
                    .tooltip("Stop")
                    .on_click(cx.listener(|this, _, w, cx| this.stop_loading(&StopLoading, w, cx)))
            } else {
                Button::new("reload")
                    .ghost()
                    .small()
                    .icon(IconName::RotateCw)
                    .tooltip("Reload")
                    .disabled(is_settings)
                    .on_click(cx.listener(|this, _, w, cx| this.reload(&Reload, w, cx)))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .relative()
                    .key_context(OMNIBOX_CONTEXT)
                    .mx_1()
                    .h(px(34.))
                    .pl_1()
                    .flex()
                    .items_center()
                    .rounded(px(RADIUS_CONTROL))
                    .shadow(colors.shadow(0.75))
                    .child(squircle(
                        RADIUS_CONTROL,
                        colors.surface,
                        Some(if address_focused { ring.opacity(0.6) } else { colors.border }),
                    ))
                    .child(
                    Input::new(&self.address)
                        .appearance(false)
                        .prefix(div().size_4().child(site_icon))
                        .suffix(
                            h_flex()
                                .gap_1()
                                .when((zoom - 1.0).abs() > 0.001, |el| {
                                    el.child(
                                        Button::new("zoom-badge")
                                            .ghost()
                                            .xsmall()
                                            .label(format!("{:.0}%", zoom * 100.0))
                                            .tooltip("Reset zoom")
                                            .on_click(cx.listener(|this, _, w, cx| {
                                                this.zoom_reset(&ZoomReset, w, cx)
                                            })),
                                    )
                                })
                                .when(blocking_on && is_web, |el| {
                                    el.child(
                                        Button::new("site-blocking")
                                            .ghost()
                                            .xsmall()
                                            .icon(if site_blocked {
                                                gpui_kit::assets::IconName::ShieldCheck
                                            } else {
                                                gpui_kit::assets::IconName::ShieldOff
                                            })
                                            .tooltip(if site_blocked {
                                                format!("Blocking ads and trackers on {site}. Click to allow them.")
                                            } else {
                                                format!("Ads and trackers allowed on {site}. Click to block them.")
                                            })
                                            .on_click(cx.listener(|this, _, w, cx| this.toggle_site_blocking(w, cx))),
                                    )
                                })
                                .when(!is_settings, |el| {
                                    el.child(
                                        Button::new("bookmark")
                                            .ghost()
                                            .xsmall()
                                            .icon(if bookmarked { IconName::StarFill } else { IconName::Star })
                                            .tooltip("Bookmark this page")
                                            .on_click(cx.listener(|this, _, w, cx| {
                                                this.toggle_bookmark(&ToggleBookmark, w, cx)
                                            })),
                                    )
                                }),
                        ),
                )
                .children(suggestions),
            )
            .when(crate::agent::is_running(cx), |el| {
                let active = crate::agent::recently_active(self.active_tab().id, cx);
                el.child(
                    Button::new("agent")
                        .ghost()
                        .small()
                        .icon(gpui_kit::assets::IconName::Bot)
                        .selected(active)
                        .tooltip(if active {
                            "An AI agent is using this tab"
                        } else {
                            "AI agents can control this browser"
                        })
                        .on_click(cx.listener(|this, _, w, cx| this.open_settings(&OpenSettings, w, cx))),
                )
            })
            .child(
                Button::new("settings")
                    .ghost()
                    .small()
                    .icon(IconName::Settings)
                    .tooltip("Settings")
                    .on_click(cx.listener(|this, _, w, cx| this.open_settings(&OpenSettings, w, cx))),
            )
            .child(
                Button::new("menu")
                    .ghost()
                    .small()
                    .icon(IconName::Ellipsis)
                    .dropdown_menu(move |menu, _, _| {
                        let mut menu = menu
                            .menu("New Tab", Box::new(NewTab))
                            .menu("New Window", Box::new(NewWindow))
                            .menu("Reopen Closed Tab", Box::new(ReopenClosedTab))
                            .menu("Find in Page…", Box::new(Find))
                            .separator()
                            .menu("Zoom In", Box::new(ZoomIn))
                            .menu("Zoom Out", Box::new(ZoomOut))
                            .menu("Actual Size", Box::new(ZoomReset))
                            .separator()
                            .menu("Bookmark This Page", Box::new(ToggleBookmark))
                            .menu("Show/Hide Bookmarks Bar", Box::new(ToggleBookmarksBar))
                            .menu("Developer Tools", Box::new(ToggleDevtools))
                            .menu("Settings", Box::new(OpenSettings))
                            .separator()
                            .label("Recent History");
                        if history.is_empty() {
                            menu = menu.item(PopupMenuItem::new("No history yet").disabled(true));
                        }
                        for (label, url) in history.iter().cloned() {
                            let browser = browser.clone();
                            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                browser.update(cx, |b, cx| b.navigate(&url, window, cx));
                            }));
                        }
                        if !recently_closed.is_empty() {
                            menu = menu.separator().label("Recently Closed");
                            for (ix, label) in recently_closed.iter().cloned().enumerate() {
                                let browser = browser.clone();
                                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                    browser.update(cx, |b, cx| b.reopen_closed(Some(ix), window, cx));
                                }));
                            }
                        }
                        menu
                    }),
            )
    }
}
