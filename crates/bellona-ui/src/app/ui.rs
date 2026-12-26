mod context_sidebar;

use std::rc::Rc;
use std::time::Duration;

use bellona_components::motion;

use gpui_kit::assets::IconName;
use gpui_kit::base::{ResizeHandleContext, ResizeHandleState};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App as GpuiApp, Axis, BorrowAppContext, ClickEvent, Context, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString, Styled, Window, deferred,
    div, px,
};

use crate::app::agents;
use crate::app::settings_sidebar::settings_link;
use crate::app::{App, ToggleSidebar};
use crate::assets::BellonaIcon;
use crate::components::{IconButton, Sidebar, SidebarRow, radius};
use crate::rail::NavRail;
use crate::router::{Route, Router, SettingRoutes};
use crate::settings::SettingsStore;
use crate::theme::ISLAND_GAP;
use crate::topbar::TopBar;

impl Render for App {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app_for_toggle = cx.entity().clone();
        let app_for_browser = cx.entity().clone();
        let app_for_terminal = cx.entity().clone();
        let app_for_browser_full_width = cx.entity().clone();
        let app_for_rail = cx.entity().clone();
        let active = cx.global::<Router>().active_route();
        self.update_logo(cx);
        let screen: SharedString = match active {
            Route::Settings(_) => "settings".into(),
            other => format!("{other:?}").into(),
        };
        // A narrow window shows the Command Center's sidebar as a column of icons; so
        // does one under 1280 px while a drawer is open beside the map.
        let width = window.viewport_size().width;
        let drawer_open = self
            .command_center
            .as_ref()
            .is_some_and(|c| c.read(cx).drawer_open(cx));
        let cc_narrow = active == Route::Orchestrator
            && (width < px(super::cc_rail::NARROW) || (drawer_open && width < px(1280.)));
        let border_color = cx.theme().border;

        // The chat, IDE, and Command Center fill the island edge to edge.
        let full_bleed = matches!(
            active,
            Route::Chats | Route::Ide | Route::Orchestrator | Route::Setup
        );
        let main_pane = self.render_main_pane(active, window, cx);
        let extra_controls: Option<AnyElement> = match active {
            Route::Chats => self
                .chat
                .clone()
                .map(|c| c.update(cx, |chat, cx| chat.title_controls(cx))),
            Route::Orchestrator => self
                .command_center
                .clone()
                .map(|c| c.update(cx, |cc, cx| cc.title_controls(cx).into_any_element())),
            _ => None,
        };
        let main_island = div()
            .flex_1()
            .size_full()
            .min_w_0()
            .min_h_0()
            .rounded(radius::ISLAND)
            .border_1()
            .border_color(border_color)
            .map(|island| {
                if full_bleed {
                    island.overflow_hidden()
                } else {
                    island.p(px(20.0))
                }
            })
            .child(main_pane);

        let half_gap = ISLAND_GAP / 2.0;
        let browser_visible =
            (self.browser_anim > 0.0 || self.browser_open) && self.browser_panel.is_some();
        let top_workspace = if browser_visible {
            let browser = self.browser_panel.as_ref().unwrap();
            let browser_island = div()
                .size_full()
                .min_w_0()
                .min_h_0()
                .rounded(radius::ISLAND)
                .border_1()
                .border_color(border_color)
                .overflow_hidden()
                .child(browser.clone());

            if self.browser_open && self.browser_anim >= 1.0 {
                div()
                    .flex_1()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .child(
                        h_resizable("workspace-browser-split")
                            .with_handle_appearance(Rc::new(island_resize_handle))
                            .when(!self.browser_full_width, |this| {
                                this.child(
                                    resizable_panel()
                                        .size_range(px(280.0)..px(4000.0))
                                        .child(div().size_full().pr(half_gap).child(main_island)),
                                )
                            })
                            .child(
                                resizable_panel()
                                    .size_range(px(280.0)..px(4000.0))
                                    .child(div().size_full().pl(half_gap).child(browser_island)),
                            ),
                    )
                    .into_any_element()
            } else {
                h_flex()
                    .flex_1()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .gap(ISLAND_GAP)
                    .child(main_island)
                    .child(
                        div()
                            .w(px(520.0 * self.browser_anim))
                            .h_full()
                            .flex_shrink_0()
                            .overflow_hidden()
                            .child(div().w(px(520.0)).h_full().child(browser_island)),
                    )
                    .into_any_element()
            }
        } else {
            main_island.into_any_element()
        };

        let terminal_visible =
            (self.terminal_anim > 0.0 || self.terminal_open) && self.terminal_panel.is_some();
        let center_area = if terminal_visible {
            let terminal = self.terminal_panel.as_ref().unwrap();
            let terminal_island = div()
                .size_full()
                .min_w_0()
                .min_h_0()
                .rounded(radius::ISLAND)
                .border_1()
                .border_color(border_color)
                .overflow_hidden()
                .child(terminal.clone());

            if self.terminal_open && self.terminal_anim >= 1.0 {
                div()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .min_h_0()
                    .child(
                        v_resizable("workspace-terminal-split")
                            .with_handle_appearance(Rc::new(island_resize_handle))
                            .child(
                                resizable_panel()
                                    .size_range(px(200.0)..px(4000.0))
                                    .child(div().size_full().pb(half_gap).child(top_workspace)),
                            )
                            .child(
                                resizable_panel()
                                    .size(px(280.0))
                                    .size_range(px(140.0)..px(700.0))
                                    .child(div().size_full().pt(half_gap).child(terminal_island)),
                            ),
                    )
                    .into_any_element()
            } else {
                v_flex()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .min_h_0()
                    .gap(ISLAND_GAP)
                    .child(top_workspace)
                    .child(
                        div()
                            .w_full()
                            .h(px(280.0 * self.terminal_anim))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .child(div().w_full().h(px(280.0)).child(terminal_island)),
                    )
                    .into_any_element()
            }
        } else {
            top_workspace
        };

        v_flex()
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            // Handoff 2.3: body text is 13 px with a 1.45 line height. The rem stays at
            // the kit's 16 px so control heights (button 32, row 34) keep their size;
            // labels that set their own size (titles 14, section labels 11–12) keep it.
            .text_size(px(13.))
            .line_height(gpui_kit::relative(1.45))
            // A click anywhere outside a web page gives the keyboard back to the app, in
            // case a page kept it (fields would show a caret but typing would beep).
            .capture_any_mouse_down(cx.listener(|this, e: &gpui_kit::MouseDownEvent, _, cx| {
                if let Some(panel) = &this.browser_panel {
                    panel
                        .read(cx)
                        .release_keyboard_unless_on_page(e.position, cx);
                }
            }))
            // ⌘⇧I opens the Command Center's inbox from anywhere in the app.
            .on_action(cx.listener(
                |this, _: &orchestrator_ui::actions::OpenInbox, window, cx| {
                    this.open_inbox(window, cx)
                },
            ))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.toggle_sidebar(cx);
            }))
            .child(
                // No project switcher or slashes up here: the switcher is at the top of
                // the Command Center's sidebar, and other screens get a back arrow.
                TopBar::new(active.title())
                    .when(
                        !matches!(active, Route::Orchestrator | Route::Setup),
                        |bar| {
                            bar.on_back(|_, _, cx| {
                                cx.update_global::<Router, _>(|router, _| {
                                    router.push(Route::Orchestrator);
                                });
                            })
                        },
                    )
                    .when_some(extra_controls, |bar, controls| bar.extra_controls(controls))
                    .sidebar_collapsed(!self.sidebar_open)
                    .browser_open(self.browser_open)
                    .terminal_open(self.terminal_open)
                    .browser_full_wdith(self.browser_full_width)
                    .on_toggle_sidebar(move |_, _, cx| {
                        app_for_toggle.update(cx, |this, cx| {
                            this.sidebar_open = !this.sidebar_open;
                            cx.notify();
                        });
                    })
                    .on_toggle_terminal(move |_, window, cx| {
                        app_for_terminal.update(cx, |this, cx| {
                            this.toggle_terminal(window, cx);
                        });
                    })
                    .on_toggle_browser(move |_, window, cx| {
                        app_for_browser.update(cx, |this, cx| {
                            this.toggle_browser(window, cx);
                        });
                    })
                    .on_browser_full_width(move |_, window, cx| {
                        app_for_browser_full_width.update(cx, |this, cx| {
                            this.toggle_browser_full_width(window, cx);
                        });
                    })
                    .on_quit(|_, _, cx| {
                        cx.quit();
                    }),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .px(ISLAND_GAP)
                    .pb(ISLAND_GAP)
                    .gap(ISLAND_GAP)
                    .child(
                        NavRail::new()
                            .logo(self.logo.clone().into())
                            .active(active)
                            .badge(Route::Orchestrator, self.needs_count)
                            .on_select(move |route, _window, cx| {
                                let again = cx.global::<Router>().active_route() == route;
                                cx.update_global::<Router, _>(|router, _| {
                                    router.push(route);
                                });
                                // The logo again: back to the Command Center's home.
                                if again && route == Route::Orchestrator {
                                    app_for_rail
                                        .update(cx, |this, cx| this.command_center_home(cx));
                                }
                            }),
                    )
                    // Setup is full-screen: no context sidebar.
                    .when(self.sidebar_open && active != Route::Setup, |row| {
                        let sidebar = if cc_narrow && !self.cc_wide {
                            self.render_cc_rail(cx).into_any_element()
                        } else {
                            self.render_context_sidebar(active, cc_narrow, cx)
                                .into_any_element()
                        };
                        // Screen change: the islands fade in and rise, main 60 ms after.
                        row.child(motion::arrive(
                            div().h_full().flex_none().flex().child(sidebar),
                            SharedString::from(format!("island-side-{screen}")),
                            8.0,
                            motion::T_ARRIVE,
                            Duration::ZERO,
                            motion::e_spring,
                            cx,
                        ))
                    })
                    .child(motion::arrive(
                        div()
                            .flex_1()
                            .h_full()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .child(center_area),
                        SharedString::from(format!("island-main-{screen}")),
                        8.0,
                        motion::T_ARRIVE,
                        Duration::from_millis(60),
                        motion::e_spring,
                        cx,
                    )),
            )
            // First paint: the logo plays Launch over the window, then fades.
            .children(self.splash.clone())
    }
}

impl App {
    /// Puts the waiting count, pause and busy state on the rail logo, and plays
    /// Launch when a quest is dispatched and All done when one merges.
    fn update_logo(&mut self, cx: &mut Context<Self>) {
        let signals = orchestrator_ui::CommandCenter::logo_signals(cx);
        let state =
            bellona_components::LogoState::from(self.needs_count, signals.paused, signals.working);
        self.logo.update(cx, |logo, cx| logo.set_state(state, cx));
        if let Some(seen) = self.logo_seen.replace(signals) {
            if signals.dispatched > seen.dispatched {
                bellona_components::logo::launch(cx);
            } else if signals.merged > seen.merged {
                bellona_components::logo::all_done(cx);
            }
        }
    }

    fn render_main_pane(
        &mut self,
        active: Route,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match active {
            Route::Chats => {
                // The chat is kept (stopped) while this project has no agent for it.
                let chat = self
                    .chat_agent_pick(cx)
                    .and_then(|_| self.ensure_chat(window, cx));
                let Some(chat) = chat else {
                    return self.render_no_chat_agent(cx);
                };
                chat.into_any_element()
            }
            Route::Ide => self.ensure_ide(window, cx).into_any_element(),
            Route::Orchestrator => self.ensure_command_center(window, cx).into_any_element(),
            Route::Setup => self.ensure_setup(window, cx).into_any_element(),
            Route::Settings(_) => self.settings_view.clone().into_any_element(),
        }
    }
}

/// Custom resize handle for island splits: no resting hairline between islands,
/// showing a pill indicator only when hovered, pressed, or dragged.
fn island_resize_handle(
    handle: &ResizeHandleContext,
    _window: &mut Window,
    cx: &mut GpuiApp,
) -> Option<AnyElement> {
    let axis = handle.axis();
    let (active, length) = match handle.state() {
        ResizeHandleState::Idle => (false, px(0.0)),
        ResizeHandleState::Hovered => (true, px(32.0)),
        ResizeHandleState::Pressed | ResizeHandleState::Dragging => (true, px(48.0)),
    };
    let indicator_color = cx.theme().muted_foreground;

    Some(
        div()
            .flex_none()
            .flex()
            .map(|d| match axis {
                Axis::Horizontal => d.w(px(1.0)).h_full().items_center(),
                Axis::Vertical => d.h(px(1.0)).w_full().items_start().justify_center(),
            })
            .when(active, |slot| {
                let pill =
                    div()
                        .flex_none()
                        .rounded_full()
                        .bg(indicator_color)
                        .map(|p| match axis {
                            Axis::Horizontal => p.w(px(4.0)).h(length).ml(px(-1.5)),
                            Axis::Vertical => p.h(px(4.0)).w(length).mt(px(-1.5)),
                        });
                slot.child(deferred(pill).with_priority(1))
            })
            .into_any_element(),
    )
}
