//! The chat's pickers: environment, project, past sessions and the remote folder.

use super::*;
use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;

impl ChatView {
    /// Local, an SSH host, or Cloud.
    pub(super) fn render_environment_picker(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        let current = self.environment.clone();
        let items: Vec<ConfiguredEnvironment> =
            if let Some(configured) = &self.configured_environments {
                configured.clone()
            } else {
                let mut fallback = vec![
                    ConfiguredEnvironment {
                        label: "Local — this computer".into(),
                        subtitle: None,
                        environment: Environment::Local,
                    },
                    ConfiguredEnvironment {
                        label: "Cloud — a claude.ai/code session".into(),
                        subtitle: None,
                        environment: Environment::Cloud,
                    },
                ];
                for host in &self.ssh_hosts {
                    fallback.push(ConfiguredEnvironment {
                        label: host.clone(),
                        subtitle: Some("SSH".into()),
                        environment: Environment::Ssh { host: host.clone() },
                    });
                }
                fallback
            };
        let trigger_label = items
            .iter()
            .find(|item| item.environment == current)
            .map(|item| item.label.clone())
            .unwrap_or_else(|| current.label());

        Popover::new("environment-popover")
            .p(px(6.0))
            .anchor(Anchor::BottomLeft)
            .trigger(
                Button::new("environment")
                    .sm()
                    .quiet()
                    .ghost()
                    .icon(environment_icon(&current))
                    .label(trigger_label)
                    .dropdown_caret(true)
                    .cursor_pointer()
                    .tooltip("Where agent runs"),
            )
            .content(bellona_components::motion::menu_content(
                "environment-popover-in",
                true,
                move |_, _window, cx| {
                    let t = cx.theme();
                    let pop_state = cx.entity().clone();
                    if items.is_empty() {
                        return div()
                            .min_w(px(220.0))
                            .px(px(8.0))
                            .py(px(6.0))
                            .text_xs()
                            .text_color(t.muted_foreground)
                            .child("No environments configured")
                            .into_any_element();
                    }
                    v_flex()
                        .min_w(px(240.0))
                        .max_h(px(360.0))
                        .overflow_y_scrollbar()
                        .gap(px(2.0))
                        .children(items.iter().enumerate().map(|(ix, item)| {
                            let checked = item.environment == current;
                            let env = item.environment.clone();
                            let w = weak.clone();
                            let st = pop_state.clone();
                            let icon = environment_icon(&env);
                            ListItem::new(("env-picker-item", ix))
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(bellona_components::radius::CONTROL)
                                .selected(checked)
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    st.update(cx, |s, cx| s.dismiss(window, cx));
                                    let _ = w.update(cx, |this, cx| {
                                        this.set_environment(env.clone(), window, cx);
                                    });
                                })
                                .child(
                                    h_flex()
                                        .w_full()
                                        .justify_between()
                                        .items_center()
                                        .gap(px(10.0))
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(Icon::new(icon).size(px(13.0)).text_color(
                                                    if checked {
                                                        t.foreground
                                                    } else {
                                                        t.muted_foreground
                                                    },
                                                ))
                                                .child(
                                                    v_flex()
                                                        .gap(px(1.0))
                                                        .child(
                                                            div()
                                                                .text_size(px(13.))
                                                                .text_color(t.foreground)
                                                                .child(item.label.clone()),
                                                        )
                                                        .when_some(
                                                            item.subtitle.clone(),
                                                            |col, sub| {
                                                                col.child(
                                                                    div()
                                                                        .text_size(px(12.))
                                                                        .text_color(
                                                                            t.muted_foreground,
                                                                        )
                                                                        .child(sub),
                                                                )
                                                            },
                                                        ),
                                                ),
                                        )
                                        .when(checked, |row| {
                                            row.child(
                                                Icon::new(Lucide::Check)
                                                    .size_3()
                                                    .text_color(t.foreground),
                                            )
                                        }),
                                )
                        }))
                        .into_any_element()
                },
            ))
            .into_any_element()
    }

    /// The project folder: recent ones, or another (⌘O). On SSH, folders on that host.
    pub(super) fn render_project_picker(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        let cwd = self.cwd.clone();
        let folder = cwd
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| cwd.display().to_string());
        let environment = self.environment.clone();
        let recent = self.recent_projects.clone();
        let remote: Vec<String> = match &environment {
            Environment::Ssh { host } => self
                .remote_folders
                .iter()
                .filter(|(h, _)| h == host)
                .map(|(_, f)| f.clone())
                .collect(),
            _ => Vec::new(),
        };
        let tooltip = match &environment {
            Environment::Ssh { host } => format!("{host}:{}", cwd.display()),
            _ => env::tildify(&cwd),
        };
        Popover::new("project-folder-popover")
            .p(px(6.0))
            .anchor(Anchor::BottomLeft)
            .trigger(
                Button::new("folder")
                    .sm()
                    .quiet()
                    .ghost()
                    .icon(IconName::Folder)
                    .label(folder)
                    .dropdown_caret(true)
                    .cursor_pointer()
                    .tooltip(tooltip),
            )
            .content(bellona_components::motion::menu_content(
                "project-folder-popover-in",
                true,
                move |_, _window, cx| {
                    let t = cx.theme();
                    let pop_state = cx.entity().clone();
                    let mut col = v_flex()
                        .min_w(px(280.0))
                        .max_h(px(380.0))
                        .overflow_y_scrollbar()
                        .gap(px(2.0));
                    if let Environment::Ssh { host } = &environment {
                        col = col.child(
                            div()
                                .px(px(8.0))
                                .py(px(4.0))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.muted_foreground)
                                .child(format!("Folders on {host}")),
                        );
                        for (ix, f) in std::iter::once("~".to_string())
                            .chain(remote.iter().filter(|f| *f != "~").cloned())
                            .enumerate()
                        {
                            let w = weak.clone();
                            let st = pop_state.clone();
                            let checked = cwd.to_string_lossy() == f;
                            let target = f.clone();
                            let label = if f == "~" { "Home (~)".to_string() } else { f };
                            col = col.child(
                                ListItem::new(("remote-folder-opt", ix))
                                    .w_full()
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .rounded(bellona_components::radius::CONTROL)
                                    .selected(checked)
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        st.update(cx, |s, cx| s.dismiss(window, cx));
                                        let _ = w.update(cx, |this, cx| {
                                            this.open_remote_folder(target.clone(), window, cx)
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
                                                        Icon::new(Lucide::Folder)
                                                            .size(px(13.0))
                                                            .text_color(t.muted_foreground),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(13.))
                                                            .text_color(t.foreground)
                                                            .child(label),
                                                    ),
                                            )
                                            .when(checked, |row| {
                                                row.child(
                                                    Icon::new(Lucide::Check)
                                                        .size_3()
                                                        .text_color(t.foreground),
                                                )
                                            }),
                                    ),
                            );
                        }
                        let w = weak.clone();
                        let st = pop_state.clone();
                        return col
                            .child(div().my(px(4.0)).h(px(1.0)).w_full().bg(t.border))
                            .child(
                                ListItem::new("remote-folder-custom")
                                    .w_full()
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .rounded(bellona_components::radius::CONTROL)
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        st.update(cx, |s, cx| s.dismiss(window, cx));
                                        let _ = w.update(cx, |this, cx| {
                                            this.ask_remote_folder(window, cx)
                                        });
                                    })
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                Icon::new(Lucide::FolderOpen)
                                                    .size(px(13.0))
                                                    .text_color(t.muted_foreground),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(13.))
                                                    .text_color(t.foreground)
                                                    .child("Type a folder…"),
                                            ),
                                    ),
                            )
                            .into_any_element();
                    }

                    col = col.child(
                        div()
                            .px(px(8.0))
                            .py(px(4.0))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.muted_foreground)
                            .child("Recent projects"),
                    );
                    if recent.is_empty() {
                        col = col.child(
                            div()
                                .px(px(8.0))
                                .py(px(6.0))
                                .text_xs()
                                .text_color(t.muted_foreground)
                                .child("None yet"),
                        );
                    }
                    for (ix, path) in recent.iter().enumerate() {
                        let w = weak.clone();
                        let st = pop_state.clone();
                        let p = path.clone();
                        let checked = *path == cwd;
                        col = col.child(
                            ListItem::new(("recent-proj-opt", ix))
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(bellona_components::radius::CONTROL)
                                .selected(checked)
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    st.update(cx, |s, cx| s.dismiss(window, cx));
                                    let _ = w.update(cx, |this, cx| {
                                        this.open_project(p.clone(), window, cx)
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
                                                .min_w_0()
                                                .flex_1()
                                                .child(
                                                    Icon::new(Lucide::Folder)
                                                        .size(px(13.0))
                                                        .text_color(t.muted_foreground),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(13.))
                                                        .text_color(t.foreground)
                                                        .truncate()
                                                        .child(env::tildify(path)),
                                                ),
                                        )
                                        .when(checked, |row| {
                                            row.child(
                                                Icon::new(Lucide::Check)
                                                    .size_3()
                                                    .text_color(t.foreground),
                                            )
                                        }),
                                ),
                        );
                    }
                    let w = weak.clone();
                    let st = pop_state.clone();
                    col.child(div().my(px(4.0)).h(px(1.0)).w_full().bg(t.border))
                        .child(
                            ListItem::new("pick-folder-opt")
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(bellona_components::radius::CONTROL)
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    st.update(cx, |s, cx| s.dismiss(window, cx));
                                    let _ = w.update(cx, |this, cx| this.pick_folder(window, cx));
                                })
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            Icon::new(Lucide::FolderOpen)
                                                .size(px(13.0))
                                                .text_color(t.muted_foreground),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .text_color(t.foreground)
                                                .child("Open folder…"),
                                        ),
                                ),
                        )
                        .into_any_element()
                },
            ))
            .into_any_element()
    }

    /// Continue in cloud, new session, new session in a project or environment.
    pub(super) fn render_session_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        let focus = self.focus_handle(cx);
        let in_cloud = self.environment == Environment::Cloud;
        let recent = self.recent_projects.clone();
        let _ = focus;
        Popover::new("session-menu-popover")
            .p(px(6.0))
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("session-menu")
                    .icon_md()
                    .dim()
                    .ghost()
                    .compact()
                    .rounded(ButtonRounded::Size(bellona_components::radius::PILL))
                    .cursor_pointer()
                    .icon(Lucide::Ellipsis)
                    .tooltip("Session"),
            )
            .content(bellona_components::motion::menu_content(
                "session-menu-popover-in",
                false,
                move |_, _window, cx| {
                    let t = cx.theme();
                    let pop_state = cx.entity().clone();
                    let w1 = weak.clone();
                    let s1 = pop_state.clone();
                    let w2 = weak.clone();
                    let s2 = pop_state.clone();
                    let w3 = weak.clone();
                    let s3 = pop_state.clone();
                    let mut col = v_flex()
                        .min_w(px(260.0))
                        .max_h(px(400.0))
                        .overflow_y_scrollbar()
                        .gap(px(2.0))
                        .child(
                            ListItem::new("sess-cloud")
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(bellona_components::radius::CONTROL)
                                .when(!in_cloud, |item| {
                                    item.cursor_pointer().on_click(move |_, window, cx| {
                                        s1.update(cx, |s, cx| s.dismiss(window, cx));
                                        let _ = w1.update(cx, |this, cx| {
                                            this.continue_in_cloud(window, cx)
                                        });
                                    })
                                })
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            Icon::new(Lucide::Cloud)
                                                .size(px(13.0))
                                                .text_color(t.muted_foreground),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(if in_cloud {
                                                    t.muted_foreground
                                                } else {
                                                    t.foreground
                                                })
                                                .child("Continue in cloud"),
                                        ),
                                ),
                        )
                        .child(
                            ListItem::new("sess-new")
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(bellona_components::radius::CONTROL)
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    s2.update(cx, |s, cx| s.dismiss(window, cx));
                                    let _ = w2.update(cx, |this, cx| this.new_chat(window, cx));
                                })
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            Icon::new(Lucide::Plus)
                                                .size(px(13.0))
                                                .text_color(t.muted_foreground),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .text_color(t.foreground)
                                                .child("New session"),
                                        ),
                                ),
                        )
                        .child(div().my(px(4.0)).h(px(1.0)).w_full().bg(t.border))
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(4.0))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.muted_foreground)
                                .child("New session in"),
                        );
                    for (ix, path) in recent.iter().enumerate() {
                        let w = weak.clone();
                        let st = pop_state.clone();
                        let p = path.clone();
                        col = col.child(
                            ListItem::new(("sess-in-proj", ix))
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(bellona_components::radius::CONTROL)
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    st.update(cx, |s, cx| s.dismiss(window, cx));
                                    let _ = w.update(cx, |this, cx| {
                                        this.open_project(p.clone(), window, cx)
                                    });
                                })
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            Icon::new(Lucide::Folder)
                                                .size(px(13.0))
                                                .text_color(t.muted_foreground),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .text_color(t.foreground)
                                                .truncate()
                                                .child(env::tildify(path)),
                                        ),
                                ),
                        );
                    }
                    col.child(
                        ListItem::new("sess-choose-folder")
                            .w_full()
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(bellona_components::radius::CONTROL)
                            .cursor_pointer()
                            .on_click(move |_, window, cx| {
                                s3.update(cx, |s, cx| s.dismiss(window, cx));
                                let _ = w3.update(cx, |this, cx| this.pick_folder(window, cx));
                            })
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        Icon::new(Lucide::FolderOpen)
                                            .size(px(13.0))
                                            .text_color(t.muted_foreground),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .text_color(t.foreground)
                                            .child("Choose folder…"),
                                    ),
                            ),
                    )
                    .into_any_element()
                },
            ))
            .into_any_element()
    }

    /// The box for a folder on the SSH host.
    pub(super) fn render_remote_folder(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let input = self.remote_folder.clone()?;
        let Environment::Ssh { host } = &self.environment else {
            return None;
        };
        let theme = cx.theme().clone();
        Some(
            h_flex()
                .p_2()
                .gap_2()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .text_sm()
                .child(div().flex_none().child(format!("Folder on {host}:")))
                .child(div().flex_1().child(Input::new(&input).field_sm().small()))
                .child(
                    Button::new("remote-open")
                        .sm()
                        .strong()
                        .primary()
                        .label("Open")
                        .cursor_pointer()
                        .on_click({
                            let input = input.clone();
                            cx.listener(move |this, _, window, cx| {
                                let folder = input.read(cx).value().to_string();
                                this.open_remote_folder(folder, window, cx);
                            })
                        }),
                )
                .child(
                    Button::new("remote-cancel")
                        .sm()
                        .quiet()
                        .ghost()
                        .label("Cancel")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.remote_folder = None;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }
}

pub(super) fn environment_icon(env: &Environment) -> Lucide {
    match env {
        Environment::Local => Lucide::Monitor,
        Environment::Ssh { .. } => Lucide::Server,
        Environment::Cloud => Lucide::Cloud,
    }
}
