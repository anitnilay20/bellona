use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::{ResizeHandleContext, ResizeHandleState};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App as GpuiApp, Axis, BorrowAppContext, Context, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Styled, Window, deferred, div, px,
};

use crate::app::agents;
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
        let border_color = cx.theme().border;

        // The chat, IDE, and 2.5D Command Map fill the island edge to edge.
        let full_bleed = matches!(active, Route::Chats | Route::Ide | Route::Orchestrator);
        let main_pane = self.render_main_pane(active, window, cx);
        let extra_controls: Option<AnyElement> = match active {
            Route::Chats => self
                .chat
                .clone()
                .map(|c| c.update(cx, |chat, cx| chat.title_controls(cx))),
            Route::Orchestrator if self.classic_map => self
                .orchestrator
                .clone()
                .map(|o| o.update(cx, |orch, cx| orch.title_controls(cx))),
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
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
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
                TopBar::new(active.title())
                    .project(self.render_project_picker(cx))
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
                            .active(active)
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
        // Drawn from the chat and IDE entities, before `settings` borrows `cx`.
        let conversations = (active == Route::Chats)
            .then(|| self.render_conversations(cx))
            .flatten();
        let ide_sidebar = (active == Route::Ide)
            .then(|| self.ide.clone())
            .flatten()
            .map(|ide| ide.update(cx, |ide, cx| ide.sidebar(cx)));
        let new_chat = self.chat.clone();
        let agent_rows = (active == Route::Chats).then(|| self.render_chat_agents(cx));
        let has_agent = agent_rows.as_ref().is_some_and(|(_, picked)| *picked);
        let cc_snapshot = (active == Route::Orchestrator && !self.classic_map)
            .then(|| super::command_center::snapshot(cx))
            .flatten();
        let app_entity = cx.entity().clone();
        let settings = &cx.global::<SettingsStore>().settings;

        let sidebar_title = match active {
            Route::Chats => "Chats",
            Route::Orchestrator if self.classic_map => "Command Map",
            Route::Orchestrator => "Command Center",
            Route::Ide => "Workspace",
            Route::Settings(_) => "Settings",
        };

        let mut sb = Sidebar::new(sidebar_title).on_close(move |_, _, cx| {
            app_for_close.update(cx, |this, cx| {
                this.sidebar_open = false;
                cx.notify();
            });
        });
        if let (Route::Chats, Some(chat)) = (active, new_chat) {
            let usable_agents: Vec<_> = agents::project_agents(settings)
                .into_iter()
                .filter(|a| a.chat.is_ok())
                .collect();
            if usable_agents.len() > 1 {
                let app_for_new = cx.entity().clone();
                sb = sb.header_action(
                    Popover::new("sb-new-chat-popover")
                        .p(px(6.0))
                        .anchor(Anchor::TopRight)
                        .trigger(IconButton::new(
                            "sb-new-chat",
                            IconName::Plus,
                            "New chat with agent…",
                        ))
                        .content(move |_, _window, cx| {
                            let t = cx.theme();
                            let pop_state = cx.entity().clone();
                            v_flex()
                                .min_w(px(210.0))
                                .max_h(px(280.0))
                                .overflow_y_scrollbar()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(4.0))
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.muted_foreground)
                                        .child("New chat with…"),
                                )
                                .children(usable_agents.iter().enumerate().map(|(ix, agent)| {
                                    let id = agent.id;
                                    let name = agent.name.clone();
                                    let is_default = agent.default;
                                    let app = app_for_new.clone();
                                    let st = pop_state.clone();
                                    ListItem::new(("new-chat-agent", ix))
                                        .w_full()
                                        .px(px(8.0))
                                        .py(px(6.0))
                                        .rounded(radius::CONTROL)
                                        .cursor_pointer()
                                        .on_click(move |_, window, cx| {
                                            st.update(cx, |s, cx| s.dismiss(window, cx));
                                            app.update(cx, |this, cx| {
                                                this.start_new_chat_with_agent(id, window, cx);
                                            });
                                        })
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .justify_between()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap(px(8.0))
                                                        .child(
                                                            Icon::new(IconName::Bot)
                                                                .size(px(13.0))
                                                                .text_color(t.muted_foreground),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(t.foreground)
                                                                .child(name),
                                                        ),
                                                )
                                                .when(is_default, |row| {
                                                    row.child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(t.muted_foreground)
                                                            .child("Default"),
                                                    )
                                                }),
                                        )
                                }))
                                .into_any_element()
                        }),
                );
            } else {
                sb = sb.header_action(
                    IconButton::new("sb-new-chat", IconName::Plus, "New chat (⌘N)").on_click(
                        move |_, window, cx| {
                            chat.update(cx, |chat, cx| chat.new_chat(window, cx));
                        },
                    ),
                );
            }
        }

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
                // The project is picked in the top bar.
                if settings.projects.is_empty() {
                    sb = sb.child(section_label("Projects", cx)).child(
                        SidebarRow::new("sb-no-proj", IconName::Folder, "Onboard a project")
                            .on_click(|_, _, cx| {
                                cx.update_global::<Router, _>(|r, _| {
                                    r.push(Route::Settings(SettingRoutes::ProjectOnboarding));
                                });
                            }),
                    );
                }
                if !has_agent
                    && !settings.projects.is_empty()
                    && let Some((rows, _)) = agent_rows
                {
                    sb = sb.child(section_label("Agents", cx)).children(rows);
                }
                if let Some(rows) = conversations.filter(|rows| has_agent && !rows.is_empty()) {
                    sb = sb.child(section_label("Conversations", cx)).children(rows);
                }
            }
            Route::Orchestrator => {
                if settings.projects.is_empty() {
                    sb = sb.child(section_label("Projects", cx)).child(
                        SidebarRow::new("sb-orch-empty", IconName::Plus, "Onboard Project")
                            .on_click(|_, _, cx| {
                                cx.update_global::<Router, _>(|r, _| {
                                    r.push(Route::Settings(SettingRoutes::ProjectOnboarding));
                                });
                            }),
                    );
                } else if let Some(snapshot) = cc_snapshot {
                    // Projects and their coordinators; a coordinator opens its view.
                    let cc = self.command_center.clone();
                    sb = sb.child(section_label("Projects", cx));
                    for (pix, project) in snapshot.projects.iter().enumerate() {
                        sb = sb.child(SidebarRow::new(
                            ("sb-cc-proj", pix),
                            IconName::Folder,
                            project.name.clone(),
                        ));
                        let coordinators = snapshot
                            .coordinators
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| c.project == project.id);
                        for (cix, c) in coordinators {
                            let cc = cc.clone();
                            let id = c.id.clone();
                            sb = sb.child(
                                SidebarRow::new(
                                    ("sb-cc-coord", cix),
                                    IconName::Bot,
                                    c.title.clone(),
                                )
                                .trailing(c.workers.len().to_string())
                                .on_click(move |_, _, cx| {
                                    if let Some(cc) = &cc {
                                        let id = id.clone();
                                        cc.update(cx, |cc, cx| cc.open_coordinator(id, cx));
                                    }
                                }),
                            );
                        }
                    }
                    let open_needs = self.needs_count;
                    let recap_cc = cc.clone();
                    sb = sb
                        .child(section_label("Views", cx))
                        .child(
                            SidebarRow::new("sb-cc-needs", IconName::Inbox, "Needs you")
                                .trailing(open_needs.to_string())
                                .on_click(move |_, _, cx| {
                                    if let Some(cc) = &cc {
                                        cc.update(cx, |cc, cx| cc.open_inbox_at(None, cx));
                                    }
                                }),
                        )
                        .child({
                            let cc = recap_cc;
                            SidebarRow::new("sb-cc-recap", IconName::CalendarDays, "Daily recap")
                                .on_click(move |_, _, cx| {
                                    if let Some(cc) = &cc {
                                        cc.update(cx, |cc, cx| {
                                            cc.navigate(orchestrator_ui::Screen::Recap, cx)
                                        });
                                    }
                                })
                        })
                        .child(
                            SidebarRow::new("sb-cc-rules", IconName::ListChecks, "Project rules")
                                .on_click(|_, _, cx| {
                                    cx.update_global::<Router, _>(|r, _| {
                                        r.push(Route::Settings(SettingRoutes::Rules))
                                    });
                                }),
                        )
                        .child(
                            SidebarRow::new("sb-cc-classic", IconName::Map, "Classic Command Map")
                                .on_click(move |_, _, cx| {
                                    app_entity.update(cx, |this, cx| {
                                        this.classic_map = true;
                                        cx.notify();
                                    });
                                }),
                        );
                } else if let Some(orch) = self.orchestrator.clone() {
                    let back = app_entity.clone();
                    sb = sb.child(
                        SidebarRow::new("sb-cc-back", IconName::LayoutDashboard, "Command Center")
                            .on_click(move |_, _, cx| {
                                back.update(cx, |this, cx| {
                                    this.classic_map = false;
                                    cx.notify();
                                });
                            }),
                    );
                    let view = orch.read(cx);
                    let expanded = view.orch.expanded_cluster;
                    let clusters: Vec<(usize, String, String)> = view
                        .orch
                        .clusters
                        .iter()
                        .enumerate()
                        .map(|(ix, c)| (ix, c.name.to_string(), c.count_badge.to_string()))
                        .collect();
                    if !clusters.is_empty() {
                        sb = sb.child(section_label("Coordinators", cx)).children(
                            clusters.into_iter().map(|(ix, name, badge)| {
                                let orch = orch.clone();
                                SidebarRow::new(("sb-orch-dom", ix), IconName::Bot, name)
                                    .active(expanded == Some(ix))
                                    .trailing(badge)
                                    .on_click(move |_, _, cx| {
                                        orch.update(cx, |o, cx| o.focus_cluster(ix, cx));
                                    })
                            }),
                        );
                    }
                    sb = sb
                        .child(section_label("Views", cx))
                        .child(
                            SidebarRow::new(
                                "sb-orch-chats",
                                IconName::MessageSquare,
                                "Chat & Threads",
                            )
                            .on_click(|_, _, cx| {
                                cx.update_global::<Router, _>(|r, _| r.push(Route::Chats));
                            }),
                        )
                        .child(
                            SidebarRow::new("sb-orch-ide", IconName::Code, "Workspace IDE")
                                .on_click(|_, _, cx| {
                                    cx.update_global::<Router, _>(|r, _| r.push(Route::Ide));
                                }),
                        );
                }
            }
            Route::Ide => {
                if let Some(files) = ide_sidebar {
                    sb = sb.fill(true).child(files);
                } else if settings.active_project.is_none() {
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
                        SidebarRow::new("sb-set-agents", IconName::Bot, "Agent Onboarding")
                            .active(tab == SettingRoutes::AgentOnboarding)
                            .trailing(settings.agents.len().to_string())
                            .on_click(|_, _, cx| {
                                cx.update_global::<Router, _>(|r, _| {
                                    r.push(Route::Settings(SettingRoutes::AgentOnboarding));
                                });
                            }),
                    )
                    .child(
                        SidebarRow::new("sb-set-projects", IconName::Folder, "Project Onboarding")
                            .active(tab == SettingRoutes::ProjectOnboarding)
                            .trailing(settings.projects.len().to_string())
                            .on_click(|_, _, cx| {
                                cx.update_global::<Router, _>(|r, _| {
                                    r.push(Route::Settings(SettingRoutes::ProjectOnboarding));
                                });
                            }),
                    )
                    .child(self.settings_integration(
                        "sb-set-rules",
                        Icon::new(IconName::ListChecks),
                        "Project Rules",
                        SettingRoutes::Rules,
                        tab,
                        cx,
                    ))
                    .child(
                        SidebarRow::new("sb-set-envs", IconName::Server, "Environments")
                            .active(tab == SettingRoutes::Environments)
                            .trailing(settings.environments.len().to_string())
                            .on_click(|_, _, cx| {
                                cx.update_global::<Router, _>(|r, _| {
                                    r.push(Route::Settings(SettingRoutes::Environments));
                                });
                            }),
                    )
                    .child(
                        SidebarRow::new("sb-set-skills", IconName::Sparkles, "Skills")
                            .active(tab == SettingRoutes::Skills)
                            .on_click(|_, _, cx| {
                                cx.update_global::<Router, _>(|r, _| {
                                    r.push(Route::Settings(SettingRoutes::Skills));
                                });
                            }),
                    )
                    .child(
                        SidebarRow::new(
                            "sb-set-mcp-roles",
                            IconName::ShieldCheck,
                            "MCP & Role Bindings",
                        )
                        .active(tab == SettingRoutes::McpRegistry)
                        .on_click(|_, _, cx| {
                            cx.update_global::<Router, _>(|r, _| {
                                r.push(Route::Settings(SettingRoutes::McpRegistry));
                            });
                        }),
                    )
                    .child({
                        let alert_count = settings
                            .active_project
                            .and_then(|id| settings.projects.iter().find(|p| p.id == id))
                            .and_then(|p| p.project_locations.first())
                            .map(|root| {
                                bellona_core::ProjectAutomationsFile::load(root)
                                    .unread_failure_alerts()
                            })
                            .unwrap_or(0);
                        let mut row =
                            SidebarRow::new("sb-set-automations", IconName::Zap, "Automations")
                                .active(tab == SettingRoutes::Automations)
                                .on_click(|_, _, cx| {
                                    cx.update_global::<Router, _>(|r, _| {
                                        r.push(Route::Settings(SettingRoutes::Automations));
                                    });
                                });
                        if alert_count > 0 {
                            row = row.trailing(format!("!{alert_count}"));
                        }
                        row
                    })
                    .child(
                        SidebarRow::new("sb-set-migration", IconName::FileText, "Config Importer")
                            .active(tab == SettingRoutes::Migration)
                            .on_click(|_, _, cx| {
                                cx.update_global::<Router, _>(|r, _| {
                                    r.push(Route::Settings(SettingRoutes::Migration));
                                });
                            }),
                    )
                    .child(section_label("Preferences", cx))
                    .child(
                        SidebarRow::new("sb-set-appearance", IconName::Palette, "Appearance")
                            .active(tab == SettingRoutes::Appearance)
                            .on_click(|_, _, cx| {
                                cx.update_global::<Router, _>(|r, _| {
                                    r.push(Route::Settings(SettingRoutes::Appearance));
                                });
                            }),
                    )
                    .child(section_label("Integrations", cx))
                    .child(self.settings_integration(
                        "sb-set-browser",
                        Icon::new(IconName::Globe),
                        "Browser",
                        SettingRoutes::Browser,
                        tab,
                        cx,
                    ))
                    .child(self.settings_integration(
                        "sb-set-terminal",
                        Icon::new(BellonaIcon::Terminal),
                        "Terminal",
                        SettingRoutes::Terminal,
                        tab,
                        cx,
                    ))
                    .child(self.settings_integration(
                        "sb-set-chat",
                        Icon::new(BellonaIcon::Chat),
                        "Chat",
                        SettingRoutes::Chat,
                        tab,
                        cx,
                    ))
                    .child(self.settings_integration(
                        "sb-set-ide",
                        Icon::new(IconName::Code),
                        "IDE",
                        SettingRoutes::Ide,
                        tab,
                        cx,
                    ));
            }
        }

        sb
    }

    /// This project's saved conversations, for the Chats sidebar.
    fn render_conversations(&self, cx: &mut Context<Self>) -> Option<Vec<AnyElement>> {
        let chat = self.chat.clone()?;
        let view = chat.read(cx);
        let current = view.session_id().map(str::to_string);
        let rows = view
            .sessions()
            .iter()
            .take(40)
            .enumerate()
            .map(|(ix, session)| {
                let (chat, id) = (chat.clone(), session.id.clone());
                let title = if session.title.is_empty() {
                    "Untitled".to_string()
                } else {
                    session.title.clone()
                };
                SidebarRow::new(("sb-chat-session", ix), IconName::MessageSquare, title)
                    .active(current.as_deref() == Some(session.id.as_str()))
                    .on_click(move |_, window, cx| {
                        let id = id.clone();
                        chat.update(cx, |chat, cx| chat.open_session(id, window, cx));
                    })
                    .into_any_element()
            })
            .collect();
        Some(rows)
    }

    /// The active project's agents, for the Chats sidebar (and whether the chat runs one).
    /// The chat runs the active row; the ones it can't run say why.
    fn render_chat_agents(&self, cx: &mut Context<Self>) -> (Vec<AnyElement>, bool) {
        let settings = &cx.global::<SettingsStore>().settings;
        let agents = agents::project_agents(settings);
        let running = self.chat_agent_pick(cx).map(|agent| agent.id);
        if agents.is_empty() {
            let row = SidebarRow::new("sb-no-agent", IconName::Bot, "Onboard an agent").on_click(
                |_, _, cx| {
                    cx.update_global::<Router, _>(|r, _| {
                        r.push(Route::Settings(SettingRoutes::AgentOnboarding))
                    });
                },
            );
            return (vec![row.into_any_element()], false);
        }
        let app = cx.entity().clone();
        let rows = agents
            .into_iter()
            .enumerate()
            .map(|(ix, agent)| {
                let trailing = match &agent.chat {
                    Err(why) => Some(*why),
                    Ok(_) => agent.default.then_some("Default"),
                };
                let mut row = SidebarRow::new(("sb-chat-agent", ix), IconName::Bot, agent.name)
                    .active(running == Some(agent.id));
                if let Some(text) = trailing {
                    row = row.trailing(text);
                }
                if agent.chat.is_ok() {
                    let (app, id) = (app.clone(), agent.id);
                    row = row.on_click(move |_, window, cx| {
                        app.update(cx, |this, cx| this.pick_chat_agent(id, window, cx));
                    });
                }
                row.into_any_element()
            })
            .collect();
        // Saved conversations are listed for agents that keep them (Claude Code).
        let saved = self
            .chat_agent_pick(cx)
            .and_then(|agent| agent.chat.ok())
            .is_some_and(|options| options.kind.capabilities().saved_sessions);
        (rows, running.is_some() && saved)
    }

    /// In place of the chat when the active project has no agent the chat can run.
    fn render_no_chat_agent(&self, cx: &mut Context<Self>) -> AnyElement {
        let settings = &cx.global::<SettingsStore>().settings;
        let (title, body, action, route) = if settings.projects.is_empty() {
            (
                "Onboard a project to chat",
                "The chat works in a project's folder, with one of the project's agents.",
                "Onboard a project",
                SettingRoutes::ProjectOnboarding,
            )
        } else if agents::project_agents(settings).is_empty() {
            (
                "This project has no agents",
                "The chat runs one of the project's agents: Claude Code, Codex, CodeRabbit, an \
                 ACP agent or any other CLI. Onboard one, then add it to the project.",
                "Onboard an agent",
                SettingRoutes::AgentOnboarding,
            )
        } else {
            (
                "No agent here can chat yet",
                "This project's agents can't chat yet: HTTP API agents, protocol agents not on \
                 stdio and some cloud providers aren't supported. Onboard a CLI or ACP agent, \
                 then add it to the project.",
                "Onboard an agent",
                SettingRoutes::AgentOnboarding,
            )
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .p(px(24.0))
            .child(
                Icon::new(IconName::Bot)
                    .size(px(28.0))
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .max_w(px(420.0))
                    .text_sm()
                    .text_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(body),
            )
            .child(
                Button::new("chat-onboard-agent")
                    .small()
                    .primary()
                    .label(action)
                    .on_click(move |_, _, cx| {
                        cx.update_global::<Router, _>(|r, _| r.push(Route::Settings(route)));
                    }),
            )
            .into_any_element()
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
            Route::Orchestrator if self.classic_map => {
                self.ensure_orchestrator(window, cx).into_any_element()
            }
            Route::Orchestrator => self.ensure_command_center(window, cx).into_any_element(),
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
