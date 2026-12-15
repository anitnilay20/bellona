use gpui_kit::assets::IconName;
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    BorrowAppContext, Context, FontWeight, IntoElement, ParentElement, Render, Styled, Window, div,
    px,
};

use crate::app::App;
use crate::components::{Sidebar, SidebarRow, radius};
use crate::rail::NavRail;
use crate::router::{Route, Router, SettingRoutes};
use crate::settings::SettingsStore;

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

        let top_workspace = if self.browser_open {
            if let Some(browser) = &self.browser_panel {
                let browser_island = div()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .rounded(radius::ISLAND)
                    .border_1()
                    .border_color(border_color)
                    .overflow_hidden()
                    .child(browser.clone());

                div()
                    .flex_1()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .child(
                        h_resizable("workspace-browser-split")
                            .child(
                                resizable_panel()
                                    .size_range(px(280.0)..px(4000.0))
                                    .child(main_island),
                            )
                            .child(
                                resizable_panel()
                                    .size_range(px(280.0)..px(4000.0))
                                    .child(browser_island),
                            ),
                    )
                    .into_any_element()
            } else {
                main_island.into_any_element()
            }
        } else {
            main_island.into_any_element()
        };

        let center_area = if self.terminal_open {
            if let Some(terminal) = &self.terminal_panel {
                let terminal_island = div()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .rounded(radius::ISLAND)
                    .border_1()
                    .border_color(border_color)
                    .overflow_hidden()
                    .child(terminal.clone());

                div()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .min_h_0()
                    .child(
                        v_resizable("workspace-terminal-split")
                            .child(
                                resizable_panel()
                                    .size_range(px(200.0)..px(4000.0))
                                    .child(top_workspace),
                            )
                            .child(
                                resizable_panel()
                                    .size(px(280.0))
                                    .size_range(px(140.0)..px(700.0))
                                    .child(terminal_island),
                            ),
                    )
                    .into_any_element()
            } else {
                top_workspace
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
                    .px(px(8.0))
                    .pb(px(8.0))
                    .gap(px(8.0))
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
