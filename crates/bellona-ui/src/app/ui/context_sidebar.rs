//! The context sidebar beside the rail: what each screen lists (projects,
//! conversations, agents, settings pages).

use super::*;
use bellona_components::DesignButton as _;

impl App {
    pub(super) fn render_context_sidebar(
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
            .then(|| super::super::command_center::snapshot(cx))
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
                            .child(format!(
                                "{} · {}",
                                orchestrator_ui::orchestrator_core::agent::shown().captain,
                                summary.orchestrator
                            )),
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
                        .content(bellona_components::motion::menu_content(
                            "sb-new-chat-popover-in",
                            false,
                            move |_, _window, cx| {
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
                                    .children(usable_agents.iter().enumerate().map(
                                        |(ix, agent)| {
                                            let id = agent.id;
                                            let name = agent.name.clone();
                                            let is_default = agent.default;
                                            let app = app_for_new.clone();
                                            let st = pop_state.clone();
                                            ListItem::new(("new-chat-agent", ix))
                                                .w_full()
                                                .px(px(10.0))
                                                .py(px(8.0))
                                                .rounded(radius::CONTROL)
                                                .cursor_pointer()
                                                .on_click(move |_, window, cx| {
                                                    st.update(cx, |s, cx| s.dismiss(window, cx));
                                                    app.update(cx, |this, cx| {
                                                        this.start_new_chat_with_agent(
                                                            id, window, cx,
                                                        );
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
                                                                        .text_color(
                                                                            t.muted_foreground,
                                                                        ),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_size(px(13.))
                                                                        .text_color(t.foreground)
                                                                        .child(name),
                                                                ),
                                                        )
                                                        .when(is_default, |row| {
                                                            row.child(
                                                                div()
                                                                    .text_size(px(12.))
                                                                    .text_color(t.muted_foreground)
                                                                    .child("Default"),
                                                            )
                                                        }),
                                                )
                                        },
                                    ))
                                    .into_any_element()
                            },
                        )),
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
                    // The project switcher heads the Command Center's sidebar.
                    sb = sb.child(div().pb_1().child(self.render_project_picker(cx)));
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
                                    // The amber badge: the same number and look as the
                                    // title bar's "waiting on you" chip (solid warn). Themes
                                    // whose warning is a tint keep the tinted badge.
                                    let (bg, fg) = if warn.a >= 0.5 {
                                        (warn, warn_fg)
                                    } else {
                                        (warn_fg.opacity(0.16), warn_fg)
                                    };
                                    row.trailing_element(
                                        div()
                                            .px(px(5.0))
                                            .rounded(radius::BADGE)
                                            .bg(bg)
                                            .text_color(fg)
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            // Rolls when the count changes.
                                            .child(bellona_components::motion::rolling_count(
                                                "sidebar-needs",
                                                open_needs,
                                                px(15.0),
                                                cx,
                                            )),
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
                                row.trailing(
                                    orchestrator_ui::orchestrator_core::agent::shown()
                                        .n_mates(rows.len()),
                                )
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
                                    .child(format!(
                                        "No {} yet",
                                        orchestrator_ui::orchestrator_core::agent::shown().mates()
                                    )),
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
                                    format!(
                                        "New {}",
                                        orchestrator_ui::orchestrator_core::agent::shown().mate
                                    ),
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
                    .child(settings_link(
                        "sb-set-appearance",
                        IconName::Palette,
                        "Appearance",
                        SettingRoutes::Appearance,
                        tab,
                    ))
                    .child(settings_link(
                        "sb-set-about",
                        IconName::Info,
                        "About Bellona",
                        SettingRoutes::About,
                        tab,
                    ))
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
    pub(super) fn render_conversations(&self, cx: &mut Context<Self>) -> Option<Vec<AnyElement>> {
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
    pub(super) fn render_chat_agents(&self, cx: &mut Context<Self>) -> (Vec<AnyElement>, bool) {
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
    pub(super) fn render_no_chat_agent(&self, cx: &mut Context<Self>) -> AnyElement {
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
                    .sm()
                    .strong()
                    .primary()
                    .label(action)
                    .cursor_pointer()
                    .on_click(move |_, _, cx| open_setup(start.clone(), cx)),
            )
            .into_any_element()
    }
}
