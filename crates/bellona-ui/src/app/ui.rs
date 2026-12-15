use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::{ResizeHandleContext, ResizeHandleState};
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App as GpuiApp, Axis, BorrowAppContext, Context, FontWeight, IntoElement,
    ParentElement, Render, Styled, Window, deferred, div, px,
};

use crate::app::App;
use crate::assets::BellonaIcon;
use crate::components::{Sidebar, SidebarRow, radius};
use crate::rail::NavRail;
use crate::router::{Route, Router, SettingRoutes};
use crate::settings::SettingsStore;
use crate::theme::ISLAND_GAP;

impl Render for App {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app_for_toggle = cx.entity().clone();
        let app_for_browser = cx.entity().clone();
        let app_for_terminal = cx.entity().clone();
        let active = cx.global::<Router>().active_route();
        let border_color = cx.theme().border;

        let main_island = div()
            .flex_1()
            .size_full()
            .min_w_0()
            .min_h_0()
            .rounded(radius::ISLAND)
            .border_1()
            .border_color(border_color)
            .p(px(20.0))
            .child(self.render_main_pane(active));

        let half_gap = ISLAND_GAP / 2.0;
        let browser_visible = (self.browser_anim > 0.0 || self.browser_open) && self.browser_panel.is_some();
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
                            .child(
                                resizable_panel()
                                    .size_range(px(280.0)..px(4000.0))
                                    .child(div().size_full().pr(half_gap).child(main_island)),
                            )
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

        let terminal_visible = (self.terminal_anim > 0.0 || self.terminal_open) && self.terminal_panel.is_some();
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
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                crate::topbar::TopBar::new(active.title())
                    .sidebar_collapsed(!self.sidebar_open)
                    .browser_open(self.browser_open)
                    .terminal_open(self.terminal_open)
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
                    .child(NavRail::new().active(active).on_select(
                        |route, _window, cx| {
                            cx.update_global::<Router, _>(|router, _| {
                                router.push(route);
                            });
                        },
                    ))
                    .when(self.sidebar_open, |row| {
                        row.child(self.render_context_sidebar(active, cx))
                    })
                    .child(center_area),
            )
    }
}

impl App {
    fn render_context_sidebar(&self, active: Route, cx: &mut Context<Self>) -> impl IntoElement {
        let app_for_close = cx.entity().clone();
        let settings = &cx.global::<SettingsStore>().settings;

        let sidebar_title = match active {
            Route::Chats => "Chats",
            Route::Orchestrator => "Command Map",
            Route::Ide => "Workspace",
            Route::Settings(_) => "Settings",
        };

        let mut sb = Sidebar::new(sidebar_title).on_close(move |_, _, cx| {
            app_for_close.update(cx, |this, cx| {
                this.sidebar_open = false;
                cx.notify();
            });
        });

        let section_label = |label: &'static str, cx: &Context<Self>| {
            div()
                .px(px(6.0))
                .pt(px(4.0))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().muted_foreground)
                .child(label)
        };

        match active {
            Route::Chats => {
                sb = sb.child(section_label("Projects", cx));
                if settings.projects.is_empty() {
                    sb = sb.child(
                        SidebarRow::new("sb-no-proj", IconName::Folder, "Onboard a project")
                            .on_click(|_, _, cx| {
                                cx.update_global::<Router, _>(|r, _| {
                                    r.push(Route::Settings(SettingRoutes::ProjectOnboarding));
                                });
                            }),
                    );
                } else {
                    for (idx, proj) in settings.projects.iter().enumerate() {
                        let proj_id = proj.id;
                        let is_active = settings.active_project == Some(proj_id);
                        sb = sb.child(
                            SidebarRow::new(
                                ("sb-chat-proj", idx),
                                IconName::Folder,
                                proj.name.clone(),
                            )
                            .active(is_active)
                            .trailing(format!("{} agents", proj.available_agents.len()))
                            .on_click(move |_, _, cx| {
                                cx.update_global::<SettingsStore, _>(|store, _| {
                                    store.update(|s| s.active_project = Some(proj_id));
                                });
                            }),
                        );
                    }
                }
            }
            Route::Orchestrator => {
                sb = sb.child(section_label("Projects", cx));
                if settings.projects.is_empty() {
                    sb = sb.child(
                        SidebarRow::new("sb-orch-empty", IconName::Plus, "Onboard Project")
                            .on_click(|_, _, cx| {
                                cx.update_global::<Router, _>(|r, _| {
                                    r.push(Route::Settings(SettingRoutes::ProjectOnboarding));
                                });
                            }),
                    );
                } else {
                    for (idx, proj) in settings.projects.iter().enumerate() {
                        let proj_id = proj.id;
                        let is_active = settings.active_project == Some(proj_id);
                        sb = sb.child(
                            SidebarRow::new(
                                ("sb-orch-proj", idx),
                                IconName::Globe,
                                proj.name.clone(),
                            )
                            .active(is_active)
                            .on_click(move |_, _, cx| {
                                cx.update_global::<SettingsStore, _>(|store, _| {
                                    store.update(|s| s.active_project = Some(proj_id));
                                });
                            }),
                        );
                    }
                }
            }
            Route::Ide => {
                sb = sb.child(section_label("Files", cx));
                if let Some(proj) = settings
                    .active_project
                    .and_then(|id| settings.projects.iter().find(|p| p.id == id))
                {
                    for (idx, loc) in proj.project_locations.iter().enumerate() {
                        sb = sb.child(SidebarRow::new(
                            ("sb-ide-root", idx),
                            IconName::Folder,
                            loc.display().to_string(),
                        ));
                    }
                } else {
                    sb = sb.child(
                        SidebarRow::new("sb-ide-empty", IconName::Folder, "No active project")
                            .on_click(|_, _, cx| {
                                cx.update_global::<Router, _>(|r, _| {
                                    r.push(Route::Settings(SettingRoutes::ProjectOnboarding));
                                });
                            }),
                    );
                }
            }
            Route::Settings(tab) => {
                sb = sb
                    .child(section_label("Onboarding", cx))
                    .child(
                        SidebarRow::new(
                            "sb-set-agents",
                            IconName::Bot,
                            "Agent Onboarding",
                        )
                        .active(tab == SettingRoutes::AgentOnboarding)
                        .trailing(settings.agents.len().to_string())
                        .on_click(|_, _, cx| {
                            cx.update_global::<Router, _>(|r, _| {
                                r.push(Route::Settings(SettingRoutes::AgentOnboarding));
                            });
                        }),
                    )
                    .child(
                        SidebarRow::new(
                            "sb-set-projects",
                            IconName::Folder,
                            "Project Onboarding",
                        )
                        .active(tab == SettingRoutes::ProjectOnboarding)
                        .trailing(settings.projects.len().to_string())
                        .on_click(|_, _, cx| {
                            cx.update_global::<Router, _>(|r, _| {
                                r.push(Route::Settings(SettingRoutes::ProjectOnboarding));
                            });
                        }),
                    )
                    .child(section_label("Integrations", cx))
                    .child(
                        SidebarRow::new(
                            "sb-set-browser",
                            IconName::Globe,
                            "Browser",
                        )
                        .active(tab == SettingRoutes::Browser)
                        .on_click(|_, _, cx| {
                            cx.update_global::<Router, _>(|r, _| {
                                r.push(Route::Settings(SettingRoutes::Browser));
                            });
                        }),
                    )
                    .child(
                        SidebarRow::new(
                            "sb-set-terminal",
                            Icon::new(BellonaIcon::Terminal),
                            "Terminal",
                        )
                        .active(tab == SettingRoutes::Terminal)
                        .on_click(|_, _, cx| {
                            cx.update_global::<Router, _>(|r, _| {
                                r.push(Route::Settings(SettingRoutes::Terminal));
                            });
                        }),
                    );
            }
        }

        sb
    }

    fn render_main_pane(&self, active: Route) -> impl IntoElement {
        match active {
            Route::Chats | Route::Orchestrator | Route::Ide => {
                div().child(active.title()).into_any_element()
            }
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
                let pill = div()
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
