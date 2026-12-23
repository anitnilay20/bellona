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
    Anchor, AnyElement, App as GpuiApp, Axis, BorrowAppContext, ClickEvent, Context, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString, Styled, Window, deferred,
    div, px,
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
        // A narrow window shows the Command Center's sidebar as a column of icons.
        let cc_narrow = active == Route::Orchestrator
            && window.viewport_size().width < px(super::cc_rail::NARROW);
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
                            .app_icon(crate::assets::APP_ICON)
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
                        if cc_narrow && !self.cc_wide {
                            row.child(self.render_cc_rail(cx).into_any_element())
                        } else {
                            row.child(
                                self.render_context_sidebar(active, cc_narrow, cx)
                                    .into_any_element(),
                            )
                        }
                    })
                    .child(center_area),
            )
    }
}

impl App {
    fn render_context_sidebar(
        &self,
        active: Route,
        cc_narrow: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
        let cc_snapshot = (active == Route::Orchestrator)
            .then(|| super::command_center::snapshot(cx))
            .flatten();
        let cc_summary = (active == Route::Orchestrator)
            .then(|| {
                self.command_center
                    .as_ref()
                    .map(|cc| cc.read(cx).sidebar_summary(cx))
            })
            .flatten();
        let settings = &cx.global::<SettingsStore>().settings;

        let sidebar_title = match active {
            Route::Chats => "Chats",
            Route::Orchestrator => "Command Center",
            Route::Ide => "Workspace",
            Route::Setup => "Setup",
            Route::Settings(_) => "Settings",
        };

        let close_sidebar = {
            let app = app_for_close.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut GpuiApp| {
                app.update(cx, |this, cx| {
                    this.sidebar_open = false;
                    cx.notify();
                });
            }
        };
        let mut sb = Sidebar::new(sidebar_title).on_close(close_sidebar.clone());
        // On a narrow window the Command Center's collapse goes back to its icons.
        let collapse = {
            let app = app_for_close.clone();
            move |ev: &ClickEvent, window: &mut Window, cx: &mut GpuiApp| {
                if cc_narrow {
                    app.update(cx, |this, cx| {
                        this.cc_wide = false;
                        cx.notify();
                    });
                } else {
                    close_sidebar(ev, window, cx);
                }
            }
        };
        // The Command Center's sidebar has no header: collapse and the orchestrator's
        // state sit in its footer.
        if let Some(summary) = cc_summary.as_ref() {
            sb = sb.headless(true).width(px(224.0)).footer(
                h_flex()
                    .gap(px(6.0))
                    .items_center()
                    .child(
                        IconButton::new(
                            "collapse-sidebar-btn",
                            IconName::PanelLeft,
                            "Collapse Sidebar",
                        )
                        .on_click(collapse),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("Orchestrator · {}", summary.orchestrator)),
                    ),
            );
        }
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
                        SidebarRow::new("sb-no-proj", IconName::Folder, "Add a project").on_click(
                            |_, _, cx| {
                                crate::setup_route::open_setup(
                                    crate::setup_route::SetupStart::NewProject,
                                    cx,
                                );
                            },
                        ),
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
                        SidebarRow::new("sb-orch-empty", IconName::Plus, "Add a project").on_click(
                            |_, _, cx| {
                                crate::setup_route::open_setup(
                                    crate::setup_route::SetupStart::NewProject,
                                    cx,
                                );
                            },
                        ),
                    );
                } else if let Some(snapshot) = cc_snapshot {
                    // No header and no section labels (calm Command Center): the links
                    // first, a hairline, then each project with its coordinators nested
                    // under it. Counts show only above 0; idle coordinators wait behind
                    // "n idle hidden".
                    let cc = self.command_center.clone();
                    let summary = cc_summary.clone().unwrap_or_default();
                    let (links, screen) = cc.as_ref().map_or((Vec::new(), None), |cc| {
                        let cc = cc.read(cx);
                        (cc.home_links(cx), Some(cc.screen()))
                    });
                    let warn = cx.theme().warning;
                    let warn_fg = cx.theme().warning_foreground;
                    for (lix, link) in links.into_iter().enumerate() {
                        let cc = cc.clone();
                        sb = sb.child(
                            SidebarRow::new(("sb-cc-home", lix), link.icon, link.label)
                                .active(link.active)
                                .on_click(move |_, _, cx| {
                                    if let Some(cc) = &cc {
                                        cc.update(cx, |cc, cx| cc.open_home(link.map, cx));
                                    }
                                }),
                        );
                    }
                    let live_cc = cc.clone();
                    sb = sb.child(
                        SidebarRow::new("sb-cc-live", IconName::Zap, "Live feed")
                            .when(summary.running > 0, |row| {
                                row.trailing(format!("{} running", summary.running))
                            })
                            .active(screen == Some(orchestrator_ui::Screen::Live))
                            .on_click(move |_, _, cx| {
                                if let Some(cc) = &live_cc {
                                    cc.update(cx, |cc, cx| cc.open_live(cx));
                                }
                            }),
                    );
                    let open_needs = self.needs_count;
                    let needs_cc = cc.clone();
                    let recap_cc = cc.clone();
                    sb = sb
                        .child(
                            SidebarRow::new("sb-cc-needs", IconName::Inbox, "Needs you")
                                .when(open_needs > 0, |row| {
                                    // The amber badge: the same number as the title bar's pill.
                                    let fg = if warn_fg.s > 0.3 { warn_fg } else { warn };
                                    row.trailing_element(
                                        div()
                                            .px(px(5.0))
                                            .rounded(radius::BADGE)
                                            .bg(fg.opacity(0.16))
                                            .text_color(fg)
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(open_needs.to_string()),
                                    )
                                })
                                .active(screen == Some(orchestrator_ui::Screen::Inbox))
                                .on_click(move |_, _, cx| {
                                    if let Some(cc) = &needs_cc {
                                        cc.update(cx, |cc, cx| cc.open_inbox_page(cx));
                                    }
                                }),
                        )
                        .child({
                            let cc = recap_cc;
                            SidebarRow::new("sb-cc-recap", IconName::CalendarDays, "Daily recap")
                                .active(screen == Some(orchestrator_ui::Screen::Recap))
                                .on_click(move |_, _, cx| {
                                    if let Some(cc) = &cc {
                                        cc.update(cx, |cc, cx| {
                                            cc.open_page(orchestrator_ui::Screen::Recap, cx)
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
                            div()
                                .mx(px(6.0))
                                .my(px(6.0))
                                .h(px(1.0))
                                .bg(cx.theme().border),
                        );
                    let theme = cx.theme().clone();
                    for (pix, project) in snapshot.projects.iter().enumerate() {
                        let rows: Vec<&orchestrator_ui::SidebarCoordinator> = summary
                            .coordinators
                            .iter()
                            .filter(|c| c.project == project.id)
                            .collect();
                        let folded = self.cc_folded.contains(&project.id);
                        let app = cx.entity().clone();
                        let pid = project.id.clone();
                        sb = sb.child(
                            SidebarRow::new(
                                ("sb-cc-proj", pix),
                                if folded {
                                    IconName::ChevronRight
                                } else {
                                    IconName::ChevronDown
                                },
                                project.name.clone(),
                            )
                            .strong(true)
                            .when(!rows.is_empty(), |row| {
                                row.trailing(format!(
                                    "{} {}",
                                    rows.len(),
                                    if rows.len() == 1 {
                                        "coordinator"
                                    } else {
                                        "coordinators"
                                    }
                                ))
                            })
                            .on_click(move |_, _, cx| {
                                app.update(cx, |this, cx| {
                                    if !this.cc_folded.remove(&pid) {
                                        this.cc_folded.insert(pid.clone());
                                    }
                                    cx.notify();
                                });
                            }),
                        );
                        if folded {
                            continue;
                        }
                        if rows.is_empty() {
                            sb = sb.child(
                                div()
                                    .pl(px(34.0))
                                    .py(px(4.0))
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("No coordinators yet"),
                            );
                        }
                        let idle = rows.iter().filter(|c| c.idle).count();
                        for (cix, c) in rows.iter().enumerate() {
                            if c.idle && !summary.show_idle {
                                continue;
                            }
                            let cc = cc.clone();
                            let id = c.id.clone();
                            // Filled while it has workers, a ring while it's idle.
                            let dot = div().size(px(8.0)).rounded_full().map(|d| {
                                if c.workers > 0 {
                                    d.bg(c.color)
                                } else {
                                    d.border_1().border_color(c.color)
                                }
                            });
                            let mark =
                                orchestrator_ui::coordinator_mark(c.needs_you, c.failing, &theme);
                            sb = sb.child(
                                SidebarRow::new(
                                    SharedString::from(format!("sb-cc-coord-{pix}-{cix}")),
                                    dot,
                                    c.title.clone(),
                                )
                                .indent(px(18.0))
                                .when(c.workers > 0, |row| row.trailing(c.workers.to_string()))
                                .when_some(mark, |row, mark| row.trailing_element(mark))
                                .on_click(move |_, _, cx| {
                                    if let Some(cc) = &cc {
                                        let id = id.clone();
                                        cc.update(cx, |cc, cx| cc.open_coordinator(id, cx));
                                    }
                                }),
                            );
                        }
                        if idle > 0 {
                            let cc = cc.clone();
                            sb = sb.child(
                                SidebarRow::new(
                                    ("sb-cc-idle", pix),
                                    if summary.show_idle {
                                        IconName::EyeOff
                                    } else {
                                        IconName::Eye
                                    },
                                    if summary.show_idle {
                                        format!("Hide {idle} idle")
                                    } else {
                                        format!("{idle} idle hidden")
                                    },
                                )
                                .indent(px(18.0))
                                .muted(true)
                                .on_click(move |_, _, cx| {
                                    if let Some(cc) = &cc {
                                        cc.update(cx, |cc, cx| cc.toggle_inactive(cx));
                                    }
                                }),
                            );
                        }
                        if !project.linked {
                            let cc = cc.clone();
                            let pid = project.id.clone();
                            sb = sb.child(
                                SidebarRow::new(
                                    ("sb-cc-new-coord", pix),
                                    IconName::Plus,
                                    "New coordinator",
                                )
                                .indent(px(18.0))
                                .muted(true)
                                .on_click(move |_, window, cx| {
                                    if let Some(cc) = &cc {
                                        cc.update(cx, |cc, cx| {
                                            cc.new_coordinator(&pid, window, cx)
                                        });
                                    }
                                }),
                            );
                        }
                    }
                }
            }
            Route::Ide => {
                if let Some(files) = ide_sidebar {
                    sb = sb.fill(true).child(files);
                } else if settings.active_project.is_none() {
                    sb = sb.child(
                        SidebarRow::new("sb-ide-empty", IconName::Folder, "No active project")
                            .on_click(|_, _, cx| {
                                crate::setup_route::open_setup(
                                    crate::setup_route::SetupStart::NewProject,
                                    cx,
                                );
                            }),
                    );
                }
            }
            Route::Setup => {}
            Route::Settings(tab) => {
                sb = sb
                    .child(section_label("Agents", cx))
                    .child(
                        SidebarRow::new("sb-set-agents", IconName::Bot, "Connected agents")
                            .active(tab == SettingRoutes::Agents)
                            .trailing(settings.agents.len().to_string())
                            .on_click(|_, _, cx| {
                                cx.update_global::<Router, _>(|r, _| {
                                    r.push(Route::Settings(SettingRoutes::Agents));
                                });
                            }),
                    )
                    .child(section_label("Projects", cx))
                    .child(
                        SidebarRow::new("sb-set-projects", IconName::Folder, "All projects")
                            .active(tab == SettingRoutes::Projects)
                            .trailing(settings.projects.len().to_string())
                            .on_click(|_, _, cx| {
                                cx.update_global::<Router, _>(|r, _| {
                                    r.push(Route::Settings(SettingRoutes::Projects));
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
                    .child(section_label("Environments", cx))
                    .child(
                        SidebarRow::new("sb-set-envs", IconName::Server, "Hosts & cloud")
                            .active(tab == SettingRoutes::Environments)
                            .trailing(settings.environments.len().to_string())
                            .on_click(|_, _, cx| {
                                cx.update_global::<Router, _>(|r, _| {
                                    r.push(Route::Settings(SettingRoutes::Environments));
                                });
                            }),
                    )
                    .child(section_label("Tools", cx))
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
            let row = SidebarRow::new("sb-no-agent", IconName::Bot, "Add an agent").on_click(
                |_, _, cx| {
                    crate::setup_route::open_setup(
                        crate::setup_route::SetupStart::Agents { manual: false },
                        cx,
                    );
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
        use crate::setup_route::{SetupStart, open_setup};
        let (title, body, action, start) = if settings.projects.is_empty() {
            (
                "Add a project to chat",
                "The chat works in a project's folder, with one of the project's agents.",
                "Add a project",
                SetupStart::NewProject,
            )
        } else if agents::project_agents(settings).is_empty() {
            (
                "This project has no agents",
                "The chat runs one of the project's agents: Claude Code, Codex, CodeRabbit, an \
                 ACP agent or any other CLI. Add one, then allow it in the project.",
                "Add an agent",
                SetupStart::Agents { manual: false },
            )
        } else {
            (
                "No agent here can chat yet",
                "This project's agents can't chat yet: HTTP API agents, protocol agents not on \
                 stdio and some cloud providers aren't supported. Add a CLI or ACP agent, \
                 then allow it in the project.",
                "Add an agent",
                SetupStart::Agents { manual: false },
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
                    .on_click(move |_, _, cx| open_setup(start.clone(), cx)),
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
