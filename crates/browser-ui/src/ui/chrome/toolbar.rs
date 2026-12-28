use bellona_components::DesignButton as _;
use browser_core::omnibox;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    list::ListItem,
    popover::Popover,
    scroll::ScrollableElement as _,
    spinner::Spinner,
    v_flex,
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
                Button::new("back").icon_sm().dim()
                    .ghost()
                    .icon(IconName::ArrowLeft)
                    .tooltip("Back")
                    .disabled(is_settings)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, w, cx| this.go_back(&GoBack, w, cx))),
            )
            .child(
                Button::new("forward").icon_sm().dim()
                    .ghost()
                    .icon(IconName::ArrowRight)
                    .tooltip("Forward")
                    .disabled(is_settings)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, w, cx| this.go_forward(&GoForward, w, cx))),
            )
            .child(if loading {
                Button::new("stop").icon_sm().dim()
                    .ghost()
                    .icon(IconName::Close)
                    .tooltip("Stop")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, w, cx| this.stop_loading(&StopLoading, w, cx)))
            } else {
                Button::new("reload").icon_sm().dim()
                    .ghost()
                    .icon(IconName::RotateCw)
                    .tooltip("Reload")
                    .disabled(is_settings)
                    .cursor_pointer()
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
                                        Button::new("zoom-badge").sm().quiet()
                                            .ghost()
                                            .label(format!("{:.0}%", zoom * 100.0))
                                            .tooltip("Reset zoom")
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, w, cx| {
                                                this.zoom_reset(&ZoomReset, w, cx)
                                            })),
                                    )
                                })
                                .when(blocking_on && is_web, |el| {
                                    el.child(
                                        Button::new("site-blocking").icon_sm().dim()
                                            .ghost()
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
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, w, cx| this.toggle_site_blocking(w, cx))),
                                    )
                                })
                                .when(!is_settings, |el| {
                                    el.child(
                                        Button::new("bookmark").icon_sm().dim()
                                            .ghost()
                                            .icon(if bookmarked { IconName::StarFill } else { IconName::Star })
                                            .tooltip("Bookmark this page")
                                            .cursor_pointer()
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
                let tab = self.active_tab().id;
                let active = crate::agent::recently_active(tab, cx);
                let tip: SharedString = match crate::agent::agent_use(tab, cx) {
                    Some(used) => used.line().into(),
                    None => "AI agents can control this browser".into(),
                };
                el.child(
                    Button::new("agent").icon_sm().dim()
                        .ghost()
                        .icon(gpui_kit::assets::IconName::Bot)
                        .selected(active)
                        .tooltip(tip)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, w, cx| this.open_settings(&OpenSettings, w, cx))),
                )
            })
            .child(
                Button::new("settings").icon_sm().dim()
                    .ghost()
                    .icon(IconName::Settings)
                    .tooltip("Settings")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, w, cx| this.open_settings(&OpenSettings, w, cx))),
            )
            .child(
                Popover::new("browser-menu-popover")
                    .p(px(6.0))
                    .anchor(Anchor::TopRight)
                    .trigger(
                        Button::new("menu").icon_sm().dim()
                            .ghost()
                            .cursor_pointer()
                            .icon(IconName::Ellipsis),
                    )
                    .content(bellona_components::motion::menu_content("browser-menu-popover-in", false, move |_, _window, cx| {
                        let t = cx.theme();
                        let pop_state = cx.entity().clone();
                        let action_row = |id: &'static str,
                                          label: &'static str,
                                          action_fn: fn() -> Box<dyn gpui_kit::Action>| {
                            let st = pop_state.clone();
                            ListItem::new(id)
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(px(RADIUS_CONTROL))
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    st.update(cx, |s, cx| s.dismiss(window, cx));
                                    window.dispatch_action(action_fn(), cx);
                                })
                                .child(div().text_size(px(13.)).text_color(t.foreground).child(label))
                        };
                        let mut col = v_flex()
                            .min_w(px(230.0))
                            .max_h(px(420.0))
                            .overflow_y_scrollbar()
                            .gap(px(2.0))
                            .child(action_row("br-new-tab", "New Tab", || Box::new(NewTab)))
                            .child(action_row("br-new-win", "New Window", || Box::new(NewWindow)))
                            .child(action_row("br-reopen", "Reopen Closed Tab", || Box::new(ReopenClosedTab)))
                            .child(action_row("br-find", "Find in Page…", || Box::new(Find)))
                            .child(div().my(px(4.0)).h(px(1.0)).w_full().bg(t.border))
                            .child(action_row("br-zoom-in", "Zoom In", || Box::new(ZoomIn)))
                            .child(action_row("br-zoom-out", "Zoom Out", || Box::new(ZoomOut)))
                            .child(action_row("br-zoom-rst", "Actual Size", || Box::new(ZoomReset)))
                            .child(div().my(px(4.0)).h(px(1.0)).w_full().bg(t.border))
                            .child(action_row("br-bm", "Bookmark This Page", || Box::new(ToggleBookmark)))
                            .child(action_row("br-bm-bar", "Show/Hide Bookmarks Bar", || Box::new(ToggleBookmarksBar)))
                            .child(action_row("br-dev", "Developer Tools", || Box::new(ToggleDevtools)))
                            .child(action_row("br-settings", "Settings", || Box::new(OpenSettings)))
                            .child(div().my(px(4.0)).h(px(1.0)).w_full().bg(t.border))
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.muted_foreground)
                                    .child("Recent History"),
                            );
                        if history.is_empty() {
                            col = col.child(
                                div()
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .text_xs()
                                    .text_color(t.muted_foreground)
                                    .child("No history yet"),
                            );
                        }
                        for (ix, (label, url)) in history.iter().cloned().enumerate() {
                            let browser = browser.clone();
                            let st = pop_state.clone();
                            col = col.child(
                                ListItem::new(("br-hist", ix))
                                    .w_full()
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .rounded(px(RADIUS_CONTROL))
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        st.update(cx, |s, cx| s.dismiss(window, cx));
                                        browser.update(cx, |b, cx| b.navigate(&url, window, cx));
                                    })
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .text_color(t.foreground)
                                            .truncate()
                                            .child(label),
                                    ),
                            );
                        }
                        if !recently_closed.is_empty() {
                            col = col
                                .child(div().my(px(4.0)).h(px(1.0)).w_full().bg(t.border))
                                .child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(4.0))
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.muted_foreground)
                                        .child("Recently Closed"),
                                );
                            for (ix, label) in recently_closed.iter().cloned().enumerate() {
                                let browser = browser.clone();
                                let st = pop_state.clone();
                                col = col.child(
                                    ListItem::new(("br-closed", ix))
                                        .w_full()
                                        .px(px(10.0))
                                        .py(px(8.0))
                                        .rounded(px(RADIUS_CONTROL))
                                        .cursor_pointer()
                                        .on_click(move |_, window, cx| {
                                            st.update(cx, |s, cx| s.dismiss(window, cx));
                                            browser.update(cx, |b, cx| {
                                                b.reopen_closed(Some(ix), window, cx)
                                            });
                                        })
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .text_color(t.foreground)
                                                .truncate()
                                                .child(label),
                                        ),
                                );
                            }
                        }
                        col.into_any_element()
                    })),
            )
    }
}
