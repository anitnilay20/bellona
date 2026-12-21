//! The screen around the transcript: title bar, sessions sidebar, permission and
//! question cards, the task list, the composer with its pickers, and the status line.

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants as _};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::message_scroller::MessageScroller;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, TitleBar,
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

use super::chat_view::{
    ChatView, CommandInfo, CommandKind, ConfiguredEnvironment, MODES, mode_label,
};
use super::entries::{format_cost, format_duration, markdown, render_todos};
use super::markdown_entry::ComposerResize;
use crate::actions::COMPOSER_CONTEXT;
use crate::chat_core::env;
use crate::chat_core::environment::Environment;
use crate::chat_core::tools;

/// `⌘` on macOS, `Ctrl+` elsewhere.
pub(crate) fn cmd(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{key}")
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let context = self.key_context(cx);
        let root = v_flex()
            .id("chat")
            .relative()
            .key_context(context.as_str())
            .track_focus(&self.focus_handle(cx))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(bellona_components::DotGridCanvas);
        let root = self.register_actions(root, cx);
        let root = self.register_format_actions(root, cx);
        root.when(self.title_bar, |el| {
            el.child(TitleBar::new().child(self.render_title(cx)))
        })
        .child(
            h_flex()
                .flex_1()
                .min_h_0()
                .when(
                    self.show_sidebar && self.capabilities().saved_sessions,
                    |el| el.child(self.render_sidebar(window, cx)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .children(self.render_find_bar(cx))
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .child(self.render_transcript(window, cx)),
                        )
                        .children(self.render_banner(cx))
                        .child(self.render_bottom(window, cx)),
                )
                .when(self.show_changes, |el| el.child(self.render_changes(cx))),
        )
    }
}

impl ChatView {
    /// The title bar's contents (conversations toggle, title, Changes, the session menu,
    /// New chat), for a host that draws its own title bar with [`super::ChatOptions::title_bar`]
    /// off. Re-render when the chat notifies (`cx.observe`).
    pub fn title_controls(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.render_title(cx).into_any_element()
    }

    fn render_title(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let changed = self.changed_files();
        let changes_btn: AnyElement = if changed == 0 {
            bellona_components::IconButton::new(
                "toggle-changes",
                Lucide::GitCompare,
                format!("Changes ({})", cmd("⇧C")),
            )
            .icon_size(px(14.))
            .selected(self.show_changes)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_changes(cx)))
            .into_any_element()
        } else {
            Button::new("toggle-changes")
                .ghost()
                .xsmall()
                .icon(Lucide::GitCompare)
                .label(changed.to_string())
                .selected(self.show_changes)
                .cursor_pointer()
                .tooltip(format!("Changes ({})", cmd("⇧C")))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_changes(cx)))
                .into_any_element()
        };

        let right_controls = h_flex()
            .items_center()
            .gap_1()
            .child(changes_btn)
            .child(self.render_session_menu(cx))
            .child(
                Button::new("new-chat")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Plus)
                    .label("New chat")
                    .cursor_pointer()
                    .tooltip(cmd("N"))
                    .on_click(cx.listener(|this, _, window, cx| this.new_chat(window, cx))),
            );

        if !self.title_bar {
            return right_controls.into_any_element();
        }

        h_flex()
            .w_full()
            .pr_2()
            .gap_1()
            .when(
                self.conversations && self.capabilities().saved_sessions,
                |el| {
                    el.child(
                        bellona_components::IconButton::new(
                            "toggle-sidebar",
                            IconName::PanelLeft,
                            format!("Conversations ({})", cmd("\\")),
                        )
                        .icon_size(px(14.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_sidebar = !this.show_sidebar;
                            cx.notify();
                        })),
                    )
                },
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(self.title()),
            )
            .child(div().flex_1())
            .child(right_controls)
            .into_any_element()
    }

    /// Local, an SSH host, or Cloud.
    fn render_environment_picker(&mut self, cx: &mut Context<Self>) -> AnyElement {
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
                    .ghost()
                    .xsmall()
                    .icon(environment_icon(&current))
                    .label(trigger_label)
                    .dropdown_caret(true)
                    .cursor_pointer()
                    .tooltip("Where agent runs"),
            )
            .content(move |_, _window, cx| {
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
                            .px(px(8.0))
                            .py(px(6.0))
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
                                                            .text_xs()
                                                            .text_color(t.foreground)
                                                            .child(item.label.clone()),
                                                    )
                                                    .when_some(
                                                        item.subtitle.clone(),
                                                        |col, sub| {
                                                            col.child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(t.muted_foreground)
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
            })
            .into_any_element()
    }

    /// The project folder: recent ones, or another (⌘O). On SSH, folders on that host.
    fn render_project_picker(&mut self, cx: &mut Context<Self>) -> AnyElement {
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
                    .ghost()
                    .xsmall()
                    .icon(IconName::Folder)
                    .label(folder)
                    .dropdown_caret(true)
                    .cursor_pointer()
                    .tooltip(tooltip),
            )
            .content(move |_, _window, cx| {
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
                                .px(px(8.0))
                                .py(px(6.0))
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
                                                        .text_xs()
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
                                .px(px(8.0))
                                .py(px(6.0))
                                .rounded(bellona_components::radius::CONTROL)
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    st.update(cx, |s, cx| s.dismiss(window, cx));
                                    let _ =
                                        w.update(cx, |this, cx| this.ask_remote_folder(window, cx));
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
                                                .text_xs()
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
                            .px(px(8.0))
                            .py(px(6.0))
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
                                                    .text_xs()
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
                            .px(px(8.0))
                            .py(px(6.0))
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
                                            .text_xs()
                                            .text_color(t.foreground)
                                            .child("Open folder…"),
                                    ),
                            ),
                    )
                    .into_any_element()
            })
            .into_any_element()
    }

    /// Continue in cloud, new session, new session in a project or environment.
    fn render_session_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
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
                    .ghost()
                    .compact()
                    .with_size(gpui_kit::component::Size::Medium)
                    .rounded(ButtonRounded::Size(bellona_components::radius::PILL))
                    .cursor_pointer()
                    .icon(Lucide::Ellipsis)
                    .tooltip("Session"),
            )
            .content(move |_, _window, cx| {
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
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(bellona_components::radius::CONTROL)
                            .when(!in_cloud, |item| {
                                item.cursor_pointer().on_click(move |_, window, cx| {
                                    s1.update(cx, |s, cx| s.dismiss(window, cx));
                                    let _ = w1
                                        .update(cx, |this, cx| this.continue_in_cloud(window, cx));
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
                                            .text_xs()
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
                            .px(px(8.0))
                            .py(px(6.0))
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
                                            .text_xs()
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
                            .px(px(8.0))
                            .py(px(5.0))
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
                                            .text_xs()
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
                        .px(px(8.0))
                        .py(px(5.0))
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
                                        .text_xs()
                                        .text_color(t.foreground)
                                        .child("Choose folder…"),
                                ),
                        ),
                )
                .into_any_element()
            })
            .into_any_element()
    }

    fn render_transcript(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        if self.transcript.entries().is_empty() {
            return self.render_welcome(window, cx);
        }
        let view = cx.entity().downgrade();
        MessageScroller::new(
            "transcript",
            self.scroller.clone(),
            move |ix, window, cx| {
                view.upgrade()
                    .map(|v| v.update(cx, |this, cx| this.render_row(ix, window, cx)))
                    .unwrap_or_else(|| div().into_any_element())
            },
        )
        .with_bottom_fade(theme.background)
        .into_any_element()
    }

    fn render_welcome(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let folder = self
            .cwd
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut col = v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .px_6();
        if let Some(error) = &self.startup_error {
            return col
                .child(
                    div()
                        .size_8()
                        .text_color(theme.danger)
                        .child(Lucide::CircleAlert),
                )
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::MEDIUM)
                        .child(format!("{} didn't start", self.agent_name())),
                )
                .child(
                    div()
                        .max_w(px(560.))
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(error.clone()),
                )
                .child(
                    Button::new("retry")
                        .outline()
                        .small()
                        .label("Try again")
                        .on_click(cx.listener(|this, _, window, cx| this.new_chat(window, cx))),
                )
                .into_any_element();
        }
        col = col
            .child(match crate::logo(cx) {
                Some(logo) => img(logo)
                    .size_12()
                    .rounded(px(10.))
                    .object_fit(ObjectFit::Cover)
                    .into_any_element(),
                None => div()
                    .size_10()
                    .text_color(theme.primary)
                    .child(Lucide::Sparkles)
                    .into_any_element(),
            })
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("What should we work on in {folder}?")),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(if self.starting {
                        format!("Starting {}…", self.agent_name())
                    } else {
                        env::tildify(&self.cwd)
                    }),
            );
        let suggestions = [
            "Explain how this project is organized",
            "Find and fix a bug in the tests",
            "Review the uncommitted changes",
        ];
        let mut row = h_flex().gap_2().flex_wrap().justify_center().pt_2();
        for (i, s) in suggestions.iter().enumerate() {
            let text = s.to_string();
            row = row.child(
                Button::new(("suggestion", i))
                    .outline()
                    .small()
                    .label(*s)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send_text(text.clone(), Vec::new(), cx)
                    })),
            );
        }
        col.child(row).into_any_element()
    }

    fn render_bottom(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let todos = self.transcript.todos().to_vec();
        let show_todos = !todos.is_empty()
            && todos.iter().any(|t| t.status != "completed")
            && self.is_open("todos", true);
        h_flex().w_full().justify_center().px_4().pb_3().child(
            v_flex()
                .w_full()
                .max_w(px(760.))
                .gap_2()
                .when(show_todos, |el| {
                    let done = todos.iter().filter(|t| t.status == "completed").count();
                    el.child(
                        v_flex()
                            .p_2()
                            .gap_1()
                            .rounded_lg()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.popover)
                            .child(
                                h_flex()
                                    .id("todos-header")
                                    .gap_2()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(div().size_3p5().child(Lucide::ListTodo))
                                    .child(format!("Tasks · {done} of {} done", todos.len()))
                                    .child(div().flex_1())
                                    .child(div().size_3().cursor_pointer().child(Lucide::X))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.toggle("todos", cx)),
                                    ),
                            )
                            .child(render_todos(&todos, cx)),
                    )
                })
                .children(self.render_request(window, cx))
                .children(self.render_remote_folder(cx))
                .children(self.render_mentions(cx))
                .child(self.render_commands(cx))
                .child(self.render_composer(window, cx))
                .child(self.render_status(cx)),
        )
    }

    /// The box for a folder on the SSH host.
    fn render_remote_folder(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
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
                .child(div().flex_1().child(Input::new(&input).small()))
                .child(
                    Button::new("remote-open")
                        .small()
                        .primary()
                        .label("Open")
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
                        .small()
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.remote_folder = None;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    /// The first waiting permission request, question or plan.
    fn render_request(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pending = self.transcript.pending().first().cloned()?;
        let count = self.transcript.pending().len();
        let agent = self.agent_name();
        let theme = cx.theme().clone();
        let request = &pending.request;
        let input = &request.input;
        let card = v_flex()
            .p_3()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(theme.warning)
            .bg(theme.popover)
            .text_sm();
        let counter = (count > 1).then(|| {
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("1 of {count}"))
        });

        if request.tool_name == "AskUserQuestion" {
            return Some(self.render_questions(&pending, counter, window, cx));
        }

        if request.tool_name == "ExitPlanMode" {
            let plan = input
                .get("plan")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            return Some(
                card.child(
                    h_flex()
                        .gap_2()
                        .child(div().size_4().text_color(theme.warning).child(Lucide::Map))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child("Ready to code? Here's Claude's plan"),
                        )
                        .child(div().flex_1())
                        .children(counter),
                )
                .child(
                    div()
                        .id("plan")
                        .max_h(px(320.))
                        .overflow_y_scroll()
                        .child(markdown("plan-card", &plan, false)),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.))
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(
                                    "For changes, type feedback below, then Keep planning (Esc).",
                                ),
                        )
                        .child(
                            Button::new("plan-no")
                                .ghost()
                                .small()
                                .label("Keep planning")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.answer_request(false, false, window, cx)
                                })),
                        )
                        .child(
                            Button::new("plan-ask")
                                .outline()
                                .small()
                                .label("Approve, ask before edits")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.approve_plan("default", window, cx)
                                })),
                        )
                        .child(
                            Button::new("plan-yes")
                                .primary()
                                .small()
                                .label("Approve, accept edits")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.approve_plan("acceptEdits", window, cx)
                                })),
                        ),
                )
                .into_any_element(),
            );
        }

        let summary = tools::summarize(&request.tool_name, input, &self.cwd, false);
        let title = match summary.kind {
            tools::ToolKind::Bash => format!("Allow {agent} to run this command?"),
            tools::ToolKind::Edit => format!("Allow {agent} to edit {}?", summary.subject),
            tools::ToolKind::Write => format!("Allow {agent} to write {}?", summary.subject),
            tools::ToolKind::Web => format!("Allow {agent} to fetch {}?", summary.subject),
            tools::ToolKind::Mcp => format!(
                "Allow {agent} to use {} ({})?",
                summary.verb,
                summary.detail.clone().unwrap_or_default()
            ),
            _ => format!(
                "Allow {agent} to use {}?",
                request
                    .display_name
                    .clone()
                    .unwrap_or_else(|| request.tool_name.clone())
            ),
        };
        let mut card = card.child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .size_4()
                        .text_color(theme.warning)
                        .child(Lucide::ShieldAlert),
                )
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(div().flex_1())
                .children(counter),
        );
        if let Some(d) = &request.description
            && summary.kind != tools::ToolKind::Edit
        {
            card = card.child(div().text_color(theme.muted_foreground).child(d.clone()));
        }
        match summary.kind {
            tools::ToolKind::Bash => {
                let command = input
                    .get("command")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                card = card.child(
                    div()
                        .id("request-command")
                        .max_h(px(200.))
                        .overflow_y_scroll()
                        .px_2()
                        .py_1p5()
                        .rounded_md()
                        .bg(theme.muted.opacity(0.5))
                        .font_family(theme.mono_font_family.clone())
                        .text_xs()
                        .child(command),
                );
            }
            tools::ToolKind::Edit | tools::ToolKind::Write => {
                if let Some(diff) = tools::file_diff(&request.tool_name, input, None, &self.cwd) {
                    card = card.child(
                        div()
                            .id("request-diff")
                            .max_h(px(260.))
                            .overflow_y_scroll()
                            .child(self.render_diff(&diff, "request", cx)),
                    );
                }
            }
            _ => {
                if input.as_object().is_some_and(|o| !o.is_empty())
                    && !matches!(summary.kind, tools::ToolKind::Web)
                {
                    card = card.child(
                        div()
                            .id("request-input")
                            .max_h(px(160.))
                            .overflow_y_scroll()
                            .px_2()
                            .py_1p5()
                            .rounded_md()
                            .bg(theme.muted.opacity(0.5))
                            .font_family(theme.mono_font_family.clone())
                            .text_xs()
                            .child(serde_json::to_string_pretty(input).unwrap_or_default()),
                    );
                }
            }
        }
        if let Some(reason) = &request.reason {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(reason.clone()),
            );
        }
        let always = always_label(&request.suggestions);
        Some(
            card.child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.))
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("To deny with instructions, type them below first."),
                    )
                    .child(
                        Button::new("deny")
                            .ghost()
                            .small()
                            .label("Deny  Esc")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.answer_request(false, false, window, cx)
                            })),
                    )
                    .when_some(always, |el, label| {
                        el.child(
                            Button::new("always")
                                .outline()
                                .small()
                                .label(super::entries::one_line(&label, 36))
                                .tooltip(format!("{label} ({})", cmd("⇧↵")))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.answer_request(true, true, window, cx)
                                })),
                        )
                    })
                    .child(
                        Button::new("allow")
                            .primary()
                            .small()
                            .label(format!("Allow  {}", cmd("↵")))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.answer_request(true, false, window, cx)
                            })),
                    ),
            )
            .into_any_element(),
        )
    }

    /// An AskUserQuestion card: one question at a time, each with its options and a box
    /// for an answer of your own; Back / Next move between questions, Submit sends.
    fn render_questions(
        &mut self,
        pending: &crate::chat_core::transcript::PendingPermission,
        counter: Option<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let id = pending.request_id.clone();
        let questions = ChatView::questions(&pending.request.input);
        let count = questions.len().max(1);
        let boxes = self.other_boxes(&id, &questions, window, cx);
        let step = self
            .question_step
            .get(&id)
            .copied()
            .unwrap_or(0)
            .min(count - 1);
        let picks = self.answers.get(&id).cloned().unwrap_or_default();
        let answers = self.collect_answers(&id, &pending.request.input, cx);
        let answered = |qi: usize| {
            questions
                .get(qi)
                .and_then(|q| q.get("question")?.as_str())
                .is_some_and(|q| answers.contains_key(q))
        };

        let mut card = v_flex()
            .id("question-card")
            .p_3()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(theme.warning)
            .bg(theme.popover)
            .text_sm()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .size_4()
                            .text_color(theme.warning)
                            .child(Lucide::MessageCircleQuestionMark),
                    )
                    .child(div().font_weight(FontWeight::MEDIUM).child(if count > 1 {
                        format!("Claude has {count} questions")
                    } else {
                        "Claude has a question".to_string()
                    }))
                    .child(div().flex_1())
                    .when(count > 1, |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!("{} of {count}", step + 1)),
                        )
                    })
                    .children(counter),
            );

        // Steps: one chip per question, named by its header; click to jump.
        if count > 1 {
            let mut steps = h_flex().gap_1().flex_wrap();
            for (qi, q) in questions.iter().enumerate() {
                let header = q
                    .get("header")
                    .and_then(Value::as_str)
                    .filter(|h| !h.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("Question {}", qi + 1));
                let current = qi == step;
                let done = answered(qi);
                steps = steps.child(
                    h_flex()
                        .id(("question-step", qi))
                        .test_support()
                        .role(Role::Tab)
                        .aria_label(header.clone())
                        .aria_selected(current)
                        .gap_1()
                        .px_2()
                        .py_0p5()
                        .rounded_full()
                        .text_xs()
                        .cursor_pointer()
                        .border_1()
                        .when(current, |el| {
                            el.border_color(theme.primary)
                                .text_color(theme.foreground)
                                .bg(theme.primary.opacity(0.08))
                        })
                        .when(!current, |el| {
                            el.border_color(theme.border)
                                .text_color(theme.muted_foreground)
                                .hover(|s| s.text_color(theme.foreground))
                        })
                        .child(
                            div()
                                .size_3()
                                .flex_none()
                                .when(done, |el| el.text_color(theme.success))
                                .child(if done {
                                    Lucide::CircleCheck
                                } else {
                                    Lucide::Circle
                                }),
                        )
                        .child(header)
                        .on_click(cx.listener(move |this, _, _, cx| this.question_go(qi, cx))),
                );
            }
            card = card.child(steps);
        }

        if let Some(q) = questions.get(step) {
            let multi = q
                .get("multiSelect")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mut options = v_flex().gap_1();
            for (oi, o) in q
                .get("options")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .iter()
                .enumerate()
            {
                let label = o
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let description = o
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let selected = picks.get(step).is_some_and(|p| p.contains(&oi));
                let icon = match (multi, selected) {
                    (true, true) => Lucide::SquareCheck,
                    (true, false) => Lucide::Square,
                    (false, true) => Lucide::CircleDot,
                    (false, false) => Lucide::Circle,
                };
                let rid = id.clone();
                options = options.child(
                    h_flex()
                        .id(SharedString::from(format!("q{step}-o{oi}")))
                        .test_support()
                        .role(if multi {
                            Role::CheckBox
                        } else {
                            Role::RadioButton
                        })
                        .aria_label(label.clone())
                        .aria_toggled(if selected {
                            Toggled::True
                        } else {
                            Toggled::False
                        })
                        .gap_2p5()
                        .items_start()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .border_1()
                        .cursor_pointer()
                        .when(selected, |el| {
                            el.border_color(theme.primary)
                                .bg(theme.primary.opacity(0.06))
                        })
                        .when(!selected, |el| {
                            el.border_color(theme.border)
                                .hover(|s| s.bg(theme.muted.opacity(0.5)))
                        })
                        .child(
                            div()
                                .mt(px(2.))
                                .size_4()
                                .flex_none()
                                .text_color(if selected {
                                    theme.primary
                                } else {
                                    theme.muted_foreground
                                })
                                .child(icon),
                        )
                        .child(
                            v_flex()
                                .min_w_0()
                                .gap_0p5()
                                .child(div().font_weight(FontWeight::MEDIUM).child(label))
                                .when(!description.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(description),
                                    )
                                }),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_option(&rid, step, oi, multi, window, cx)
                        })),
                );
            }
            card = card
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            div().text_base().font_weight(FontWeight::MEDIUM).child(
                                q.get("question")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                            ),
                        )
                        .when(multi, |el| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("Pick any that apply"),
                            )
                        }),
                )
                .child(options)
                .children(boxes.get(step).map(|other| {
                    Input::new(other)
                        .prefix(
                            div()
                                .size_3p5()
                                .text_color(theme.muted_foreground)
                                .child(Lucide::PenLine),
                        )
                        .into_any_element()
                }));
        }

        let last = step + 1 >= count;
        let any = !answers.is_empty();
        card.child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.))
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(if last {
                            "Enter in the box submits."
                        } else {
                            "Enter in the box goes to the next question."
                        }),
                )
                .child(
                    Button::new("q-skip")
                        .ghost()
                        .small()
                        .label("Skip")
                        .tooltip("Answer none of these")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.answer_request(false, false, window, cx)
                        })),
                )
                .when(step > 0, |el| {
                    el.child(
                        Button::new("q-back")
                            .outline()
                            .small()
                            .icon(Lucide::ChevronLeft)
                            .label("Back")
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.question_go(step - 1, cx)),
                            ),
                    )
                })
                .when(!last, |el| {
                    el.child(
                        Button::new("q-next")
                            .primary()
                            .small()
                            .label("Next")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.question_next(window, cx)),
                            ),
                    )
                })
                .when(last, |el| {
                    el.child(
                        Button::new("q-submit")
                            .primary()
                            .small()
                            .label("Submit")
                            .disabled(!any)
                            .tooltip(if any {
                                "Send your answers"
                            } else {
                                "Answer at least one question"
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.submit_answers(window, cx)),
                            ),
                    )
                }),
        )
        .into_any_element()
    }

    fn render_commands(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let found = self.matching_commands(cx);
        if found.is_empty() {
            return div().into_any_element();
        }
        let theme = cx.theme().clone();
        let selected = self.command_ix.min(found.len() - 1);
        let mut items = v_flex()
            .w_full()
            .max_h(px(300.))
            .overflow_y_scrollbar()
            .gap(px(1.0));
        for (i, c) in found.into_iter().enumerate() {
            let name = c.name.clone();
            let icon = command_icon(&c);
            items = items.child(
                ListItem::new(("command", i))
                    .w_full()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(bellona_components::radius::PILL)
                    .selected(i == selected)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.complete_command(&name, window, cx)
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(8.0))
                            .text_xs()
                            .child(Icon::new(icon).size(px(13.0)).flex_none().text_color(
                                if i == selected {
                                    theme.foreground
                                } else {
                                    theme.muted_foreground
                                },
                            ))
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child(c.name.clone()),
                            )
                            .when(!c.argument_hint.is_empty(), |el| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(c.argument_hint.clone()),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(c.description.clone()),
                            )
                            .when(!c.kind.tag().is_empty(), |el| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(bellona_components::radius::BADGE)
                                        .border_1()
                                        .border_color(theme.border)
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(c.kind.tag()),
                                )
                            }),
                    ),
            );
        }
        v_flex()
            .p(px(4.0))
            .rounded(bellona_components::radius::CONTROL)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_md()
            .child(items)
            .into_any_element()
    }

    fn render_composer(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let busy = self.transcript.is_busy();
        let mode = self.current_mode();
        let mode_color = match mode.as_str() {
            "acceptEdits" => theme.info,
            "plan" => theme.success,
            "bypassPermissions" => theme.danger,
            _ => theme.muted_foreground,
        };
        let weak = cx.entity().downgrade();

        let mut attachments = h_flex().gap_2().flex_wrap();
        for (i, a) in self.attachments.iter().enumerate() {
            attachments = attachments.child(
                h_flex()
                    .id(("attachment", i))
                    .gap_1()
                    .p_1()
                    .pr_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .child(img(a.image.clone()).size_8().rounded_sm())
                    .child(div().max_w(px(140.)).truncate().child(a.name.clone()))
                    .child(
                        div()
                            .id(("remove-attachment", i))
                            .size_3()
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .child(Lucide::X)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if i < this.attachments.len() {
                                    this.attachments.remove(i);
                                }
                                cx.notify();
                            })),
                    ),
            );
        }

        for (i, dir) in self.add_dirs.iter().enumerate() {
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| dir.display().to_string());
            attachments = attachments.child(
                h_flex()
                    .id(("folder", i))
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .tooltip({
                        let path = env::tildify(dir);
                        move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(format!(
                                "Claude can also work in {path}"
                            ))
                            .build(window, cx)
                        }
                    })
                    .child(
                        div()
                            .size_3p5()
                            .text_color(theme.muted_foreground)
                            .child(Lucide::Folder),
                    )
                    .child(div().max_w(px(160.)).truncate().child(name))
                    .child(
                        div()
                            .id(("remove-folder", i))
                            .size_3()
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .child(Lucide::X)
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_folder(i, cx))),
                    ),
            );
        }

        // The + menu.
        let plus_button = self.render_plus_menu(cx);
        let caps = self.capabilities();

        // Mode picker.
        let mode_weak = weak.clone();
        let current = mode.clone();
        let mode_button = Popover::new("mode-popover")
            .p(px(6.0))
            .anchor(Anchor::BottomLeft)
            .trigger(
                Button::new("mode")
                    .ghost()
                    .xsmall()
                    .label(mode_label(&mode))
                    .text_color(mode_color)
                    .dropdown_caret(true)
                    .cursor_pointer()
                    .tooltip("Permission mode (⇧Tab)"),
            )
            .content(move |_, _window, cx| {
                let t = cx.theme();
                let pop_state = cx.entity().clone();
                v_flex()
                    .min_w(px(280.0))
                    .max_h(px(320.0))
                    .overflow_y_scrollbar()
                    .gap(px(2.0))
                    .children(
                        MODES
                            .iter()
                            .copied()
                            .chain(["bypassPermissions"])
                            .enumerate()
                            .map(|(ix, m)| {
                                let w = mode_weak.clone();
                                let st = pop_state.clone();
                                let checked = current == m;
                                let description = match m {
                                    "default" => "Ask before edits and commands",
                                    "acceptEdits" => {
                                        "Edit files without asking; ask before commands"
                                    }
                                    "plan" => "Read and plan; no changes",
                                    _ => "Run everything without asking (careful)",
                                };
                                ListItem::new(("mode-opt", ix))
                                    .w_full()
                                    .px(px(8.0))
                                    .py(px(6.0))
                                    .rounded(bellona_components::radius::CONTROL)
                                    .selected(checked)
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        st.update(cx, |s, cx| s.dismiss(window, cx));
                                        let _ = w.update(cx, |this, cx| this.set_mode(m, cx));
                                    })
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .justify_between()
                                            .items_center()
                                            .gap(px(10.0))
                                            .child(
                                                v_flex()
                                                    .gap(px(1.0))
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.foreground)
                                                            .child(mode_label(m)),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(t.muted_foreground)
                                                            .child(description),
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
                            }),
                    )
                    .into_any_element()
            });

        // Provider -> Model picker:
        // Before the first message is sent (`can_switch_provider`), Step 1 (left column) lets the
        // user choose from all onboarded providers and Step 2 (right column) shows only the models
        // belonging to that provider. Once a conversation has started, provider switching is locked
        // and only models of the active provider are shown.
        let can_switch_provider = self.can_switch_provider();
        let show_model_picker =
            caps.models || (can_switch_provider && self.available_providers.len() > 1);
        let active_prov_name = self
            .active_provider_id
            .as_deref()
            .and_then(|id| self.available_providers.iter().find(|p| p.id == id))
            .map(|p| p.name.clone());
        let base_model_label = self
            .current_model()
            .map(|m| m.display_name.clone())
            .unwrap_or_else(|| short_model(&self.transcript.info().init.model));
        let model_label = if !caps.models {
            active_prov_name.unwrap_or_else(|| self.agent_name())
        } else if self.available_providers.len() > 1 {
            if let Some(prov_name) = active_prov_name {
                format!("{prov_name} · {base_model_label}")
            } else {
                base_model_label
            }
        } else {
            base_model_label
        };
        let multi_providers = self.available_providers.len() > 1;
        let model_weak = weak.clone();
        let model_button = Popover::new("model-popover")
            .p(px(6.0))
            .anchor(Anchor::BottomLeft)
            .trigger(
                Button::new("model")
                    .ghost()
                    .xsmall()
                    .icon(Lucide::Cpu)
                    .label(model_label)
                    .dropdown_caret(true)
                    .cursor_pointer()
                    .tooltip(if can_switch_provider && multi_providers {
                        "Provider & Model"
                    } else {
                        "Model"
                    }),
            )
            .content(move |_, _window, cx| {
                let t = cx.theme();
                let pop_state = cx.entity().clone();
                let Some(chat_entity) = model_weak.upgrade() else {
                    return div().into_any_element();
                };
                let (
                    can_switch_provider,
                    providers,
                    active_provider_id,
                    preview_provider_id,
                    models,
                    chosen,
                ) = {
                    let view = chat_entity.read(cx);
                    (
                        view.can_switch_provider(),
                        view.available_providers.clone(),
                        view.active_provider_id.clone(),
                        view.preview_provider_id.clone(),
                        view.models.clone(),
                        view.current_model().map(|m| m.value.clone()),
                    )
                };

                if can_switch_provider && providers.len() > 1 {
                    let preview_id = preview_provider_id
                        .filter(|id| providers.iter().any(|p| &p.id == id))
                        .or_else(|| {
                            active_provider_id
                                .clone()
                                .filter(|id| providers.iter().any(|p| &p.id == id))
                        })
                        .or_else(|| providers.first().map(|p| p.id.clone()));

                    let mut left_col = v_flex()
                        .w(px(184.0))
                        .max_h(px(340.0))
                        .overflow_y_scrollbar()
                        .border_r_1()
                        .border_color(t.border)
                        .pr(px(6.0))
                        .gap(px(2.0))
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(4.0))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.muted_foreground)
                                .child("Provider"),
                        );

                    for (ix, prov) in providers.iter().enumerate() {
                        let is_previewed = preview_id.as_deref() == Some(prov.id.as_str());
                        let is_active_prov =
                            active_provider_id.as_deref() == Some(prov.id.as_str());
                        let has_models =
                            (is_active_prov && !models.is_empty()) || !prov.models.is_empty();
                        let prov_id = prov.id.clone();
                        let w = model_weak.clone();
                        let st = pop_state.clone();
                        left_col = left_col.child(
                            ListItem::new(("provider-opt", ix))
                                .w_full()
                                .px(px(8.0))
                                .py(px(6.0))
                                .rounded(bellona_components::radius::CONTROL)
                                .selected(is_previewed)
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    if !has_models && is_previewed {
                                        st.update(cx, |s, cx| s.dismiss(window, cx));
                                        if !is_active_prov {
                                            let _ = w.update(cx, |this, cx| {
                                                this.switch_provider(&prov_id, "", window, cx);
                                            });
                                        }
                                    } else {
                                        let _ = w.update(cx, |this, cx| {
                                            this.set_preview_provider(prov_id.clone(), cx);
                                        });
                                        st.update(cx, |_, cx| cx.notify());
                                    }
                                })
                                .child(
                                    h_flex()
                                        .w_full()
                                        .justify_between()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(7.0))
                                                .min_w_0()
                                                .flex_1()
                                                .child(
                                                    Icon::new(Lucide::Bot)
                                                        .size(px(13.0))
                                                        .text_color(if is_active_prov {
                                                            t.primary
                                                        } else {
                                                            t.muted_foreground
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(t.foreground)
                                                        .truncate()
                                                        .child(prov.name.clone()),
                                                ),
                                        )
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .when(is_active_prov, |row| {
                                                    row.child(
                                                        div()
                                                            .size(px(6.0))
                                                            .rounded_full()
                                                            .bg(t.primary),
                                                    )
                                                })
                                                .child(
                                                    Icon::new(Lucide::ChevronRight)
                                                        .size_3()
                                                        .text_color(t.muted_foreground),
                                                ),
                                        ),
                                ),
                        );
                    }

                    let selected_prov = preview_id
                        .as_deref()
                        .and_then(|id| providers.iter().find(|p| p.id == id))
                        .or_else(|| providers.first());

                    let mut right_col = v_flex()
                        .min_w(px(236.0))
                        .max_h(px(340.0))
                        .overflow_y_scrollbar()
                        .gap(px(2.0));

                    if let Some(prov) = selected_prov {
                        let is_active_prov =
                            active_provider_id.as_deref() == Some(prov.id.as_str());
                        let prov_models = if is_active_prov && models.len() > prov.models.len() {
                            &models
                        } else {
                            &prov.models
                        };
                        right_col = right_col.child(
                            div()
                                .px(px(8.0))
                                .py(px(4.0))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.muted_foreground)
                                .child(format!("{} · Models", prov.name)),
                        );

                        if prov_models.is_empty() {
                            let w = model_weak.clone();
                            let st = pop_state.clone();
                            let prov_id = prov.id.clone();
                            let prov_name = prov.name.clone();
                            right_col = right_col.child(
                                ListItem::new("prov-no-model-opt")
                                    .w_full()
                                    .px(px(8.0))
                                    .py(px(6.0))
                                    .rounded(bellona_components::radius::CONTROL)
                                    .selected(is_active_prov)
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        st.update(cx, |s, cx| s.dismiss(window, cx));
                                        if !is_active_prov {
                                            let _ = w.update(cx, |this, cx| {
                                                this.switch_provider(&prov_id, "", window, cx);
                                            });
                                        }
                                    })
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .justify_between()
                                            .items_center()
                                            .gap(px(10.0))
                                            .child(
                                                v_flex()
                                                    .gap(px(1.0))
                                                    .min_w_0()
                                                    .flex_1()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.foreground)
                                                            .truncate()
                                                            .child(format!("Use {prov_name}")),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(t.muted_foreground)
                                                            .truncate()
                                                            .child("No model selection needed"),
                                                    ),
                                            )
                                            .when(is_active_prov, |row| {
                                                row.child(
                                                    Icon::new(Lucide::Check)
                                                        .size_3()
                                                        .text_color(t.foreground),
                                                )
                                            }),
                                    ),
                            );
                        } else {
                            for (ix, m) in prov_models.iter().enumerate() {
                                let w = model_weak.clone();
                                let st = pop_state.clone();
                                let prov_id = prov.id.clone();
                                let value = m.value.clone();
                                let checked =
                                    is_active_prov && chosen.as_deref() == Some(m.value.as_str());
                                right_col = right_col.child(
                                    ListItem::new(("prov-model-opt", ix))
                                        .w_full()
                                        .px(px(8.0))
                                        .py(px(6.0))
                                        .rounded(bellona_components::radius::CONTROL)
                                        .selected(checked)
                                        .cursor_pointer()
                                        .on_click(move |_, window, cx| {
                                            st.update(cx, |s, cx| s.dismiss(window, cx));
                                            let _ = w.update(cx, |this, cx| {
                                                if is_active_prov {
                                                    this.set_model(&value, cx);
                                                } else {
                                                    this.switch_provider(
                                                        &prov_id, &value, window, cx,
                                                    );
                                                }
                                            });
                                        })
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .justify_between()
                                                .items_center()
                                                .gap(px(10.0))
                                                .child(
                                                    v_flex()
                                                        .gap(px(1.0))
                                                        .min_w_0()
                                                        .flex_1()
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(t.foreground)
                                                                .truncate()
                                                                .child(m.display_name.clone()),
                                                        )
                                                        .when(!m.description.is_empty(), |col| {
                                                            col.child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(t.muted_foreground)
                                                                    .truncate()
                                                                    .child(m.description.clone()),
                                                            )
                                                        }),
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
                        }
                    }

                    return h_flex()
                        .items_start()
                        .gap(px(6.0))
                        .child(left_col)
                        .child(right_col)
                        .into_any_element();
                }

                let active_prov = active_provider_id
                    .as_deref()
                    .and_then(|id| providers.iter().find(|p| p.id == id));
                let active_title = active_prov.map(|p| format!("{} · Models", p.name));
                let active_models = active_prov
                    .filter(|p| p.models.len() > models.len())
                    .map(|p| p.models.clone())
                    .unwrap_or(models);
                let mut list = v_flex()
                    .min_w(px(260.0))
                    .max_h(px(360.0))
                    .overflow_y_scrollbar()
                    .gap(px(2.0));
                if let Some(title) = active_title {
                    list = list.child(
                        div()
                            .px(px(8.0))
                            .py(px(4.0))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.muted_foreground)
                            .child(title),
                    );
                }
                list = list.children(active_models.iter().enumerate().map(|(ix, m)| {
                    let w = model_weak.clone();
                    let st = pop_state.clone();
                    let value = m.value.clone();
                    let checked = chosen.as_deref() == Some(&m.value);
                    ListItem::new(("model-opt", ix))
                        .w_full()
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(bellona_components::radius::CONTROL)
                        .selected(checked)
                        .cursor_pointer()
                        .on_click(move |_, window, cx| {
                            st.update(cx, |s, cx| s.dismiss(window, cx));
                            let _ = w.update(cx, |this, cx| this.set_model(&value, cx));
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .justify_between()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    v_flex()
                                        .gap(px(1.0))
                                        .min_w_0()
                                        .flex_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t.foreground)
                                                .truncate()
                                                .child(m.display_name.clone()),
                                        )
                                        .when(!m.description.is_empty(), |col| {
                                            col.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.muted_foreground)
                                                    .truncate()
                                                    .child(m.description.clone()),
                                            )
                                        }),
                                )
                                .when(checked, |row| {
                                    row.child(
                                        Icon::new(Lucide::Check).size_3().text_color(t.foreground),
                                    )
                                }),
                        )
                }));
                if !can_switch_provider && providers.len() > 1 {
                    list = list.child(
                        div()
                            .px(px(8.0))
                            .pt(px(4.0))
                            .text_xs()
                            .text_color(t.muted_foreground)
                            .child("Provider is locked once a chat starts"),
                    );
                }
                list.into_any_element()
            });

        // Effort picker (when the model has levels, or standard levels when agent supports effort).
        let mut efforts = self
            .current_model()
            .map(|m| m.efforts.clone())
            .unwrap_or_default();
        if efforts.is_empty() && caps.effort {
            efforts = vec!["low".into(), "medium".into(), "high".into()];
        }
        let effort = self.effort.clone();
        let effort_weak = weak.clone();
        let effort_button = (!efforts.is_empty()).then(|| {
            Popover::new("effort-popover")
                .p(px(6.0))
                .anchor(Anchor::BottomLeft)
                .trigger(
                    Button::new("effort")
                        .ghost()
                        .xsmall()
                        .icon(Lucide::Gauge)
                        .label(
                            effort
                                .clone()
                                .map(|e| capitalize(&e))
                                .unwrap_or_else(|| "Auto".into()),
                        )
                        .dropdown_caret(true)
                        .cursor_pointer()
                        .tooltip("Effort: how hard the model thinks"),
                )
                .content(move |_, _window, cx| {
                    let t = cx.theme();
                    let pop_state = cx.entity().clone();
                    let mut opts: Vec<(Option<String>, String)> =
                        vec![(None, "Auto (model default)".into())];
                    for level in &efforts {
                        opts.push((Some(level.clone()), capitalize(level)));
                    }
                    v_flex()
                        .min_w(px(200.0))
                        .max_h(px(300.0))
                        .overflow_y_scrollbar()
                        .gap(px(2.0))
                        .children(opts.into_iter().enumerate().map(|(ix, (val, label))| {
                            let w = effort_weak.clone();
                            let st = pop_state.clone();
                            let checked = effort == val;
                            ListItem::new(("effort-opt", ix))
                                .w_full()
                                .px(px(8.0))
                                .py(px(6.0))
                                .rounded(bellona_components::radius::CONTROL)
                                .selected(checked)
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    st.update(cx, |s, cx| s.dismiss(window, cx));
                                    let _ = w.update(cx, |this, cx| {
                                        this.set_effort(val.clone(), cx);
                                    });
                                })
                                .child(
                                    h_flex()
                                        .w_full()
                                        .justify_between()
                                        .items_center()
                                        .gap(px(10.0))
                                        .child(
                                            div().text_xs().text_color(t.foreground).child(label),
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
                })
        });

        let can_send =
            !self.composer.read(cx).value().trim().is_empty() || !self.attachments.is_empty();
        let send_button = if busy && !can_send {
            Button::new("stop")
                .small()
                .danger()
                .icon(Lucide::Square)
                .tooltip("Stop (Esc)")
                .on_click(cx.listener(|this, _, _, cx| this.interrupt(cx)))
        } else {
            Button::new("send")
                .small()
                .primary()
                .icon(Lucide::ArrowUp)
                .disabled(!can_send)
                .tooltip(if busy {
                    "Send (Claude reads it after the current step)"
                } else {
                    "Send (Enter)"
                })
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
        };

        let paste_weak = weak.clone();
        // On the top border: drag to make the box taller, double-click to go back to
        // growing with what's typed.
        let resize_handle = div()
            .id("composer-resize")
            .test_support()
            .absolute()
            .top(px(-4.))
            .left_0()
            .right_0()
            .h(px(8.))
            .flex()
            .justify_center()
            .cursor(CursorStyle::ResizeUpDown)
            .group("composer-resize")
            .tooltip(|window, cx| {
                gpui_kit::component::tooltip::Tooltip::new("Drag to resize · double-click to reset")
                    .build(window, cx)
            })
            .on_drag(ComposerResize, |drag, _, _, cx| cx.new(|_| drag.clone()))
            .on_click(cx.listener(|this, e: &ClickEvent, _, cx| {
                if e.click_count() == 2 {
                    this.set_composer_rows(None, cx);
                }
            }))
            .child(
                div()
                    .mt(px(2.))
                    .w(px(36.))
                    .h(px(4.))
                    .rounded_full()
                    .bg(theme.border)
                    .opacity(if self.composer_rows.is_some() {
                        0.6
                    } else {
                        0.
                    })
                    .group_hover("composer-resize", |s| s.opacity(1.)),
            );
        v_flex()
            .id("composer")
            .test_support()
            .relative()
            .w_full()
            .p_2()
            .gap_1()
            .rounded_xl()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_sm()
            .drag_over::<ExternalPaths>(|s, _, _, cx| s.border_color(cx.theme().drag_border))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.attach_paths(paths.paths().to_vec(), window, cx)
            }))
            .when(
                !self.attachments.is_empty() || !self.add_dirs.is_empty(),
                |el| el.child(attachments),
            )
            .child(resize_handle)
            .child(
                div()
                    .key_context(COMPOSER_CONTEXT)
                    .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        let cmds = this.matching_commands(cx);
                        let files = if cmds.is_empty() {
                            this.matching_files(cx)
                        } else {
                            Vec::new()
                        };
                        if cmds.is_empty() && files.is_empty() {
                            return;
                        }
                        let plain = !ev.keystroke.modifiers.shift
                            && !ev.keystroke.modifiers.control
                            && !ev.keystroke.modifiers.platform
                            && !ev.keystroke.modifiers.alt;
                        match ev.keystroke.key.as_str() {
                            "up" => {
                                if !cmds.is_empty() {
                                    this.command_ix = this.command_ix.saturating_sub(1);
                                } else {
                                    this.mention_ix = this.mention_ix.saturating_sub(1);
                                }
                                cx.stop_propagation();
                                cx.notify();
                            }
                            "down" => {
                                if !cmds.is_empty() {
                                    this.command_ix =
                                        (this.command_ix + 1).min(cmds.len().saturating_sub(1));
                                } else {
                                    this.mention_ix =
                                        (this.mention_ix + 1).min(files.len().saturating_sub(1));
                                }
                                cx.stop_propagation();
                                cx.notify();
                            }
                            "tab" | "enter" if plain => {
                                if !cmds.is_empty() {
                                    if let Some(c) =
                                        cmds.get(this.command_ix.min(cmds.len().saturating_sub(1)))
                                    {
                                        this.complete_command(&c.name.clone(), window, cx);
                                        cx.stop_propagation();
                                    }
                                } else if let Some(f) =
                                    files.get(this.mention_ix.min(files.len().saturating_sub(1)))
                                {
                                    this.complete_mention(&f.clone(), window, cx);
                                    cx.stop_propagation();
                                }
                            }
                            _ => {}
                        }
                    }))
                    .on_drag_move(cx.listener(
                        |this, e: &DragMoveEvent<ComposerResize>, window, cx| {
                            this.drag_composer(e.bounds, e.event.position.y, window, cx)
                        },
                    ))
                    .child(Textarea::new(&self.composer).appearance(false).on_paste(
                        move |item: &ClipboardItem, _, cx| {
                            let images: Vec<Image> = item
                                .entries()
                                .iter()
                                .filter_map(|e| match e {
                                    ClipboardEntry::Image(image) => Some(image.clone()),
                                    _ => None,
                                })
                                .collect();
                            if images.is_empty() {
                                return false;
                            }
                            let _ = paste_weak.update(cx, |this, cx| {
                                for (i, image) in images.into_iter().enumerate() {
                                    this.attach_image(
                                        format!("Pasted image {}", this.attachments.len() + i + 1),
                                        image,
                                        cx,
                                    );
                                }
                            });
                            true
                        },
                    )),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(plus_button)
                    .when(caps.permission_modes, |el| el.child(mode_button))
                    .when(show_model_picker, |el| el.child(model_button))
                    .children(effort_button.filter(|_| caps.effort))
                    .child(div().flex_1())
                    .children(self.can_dictate().then(|| {
                        let listening = self.listening;
                        Button::new("dictate")
                            .xsmall()
                            .icon(if listening {
                                Lucide::Square
                            } else {
                                Lucide::Mic
                            })
                            .when(listening, |b| b.danger().label("Stop"))
                            .when(!listening, |b| b.ghost())
                            .tooltip(if listening {
                                format!("Stop dictating ({})", cmd("⇧D"))
                            } else {
                                format!("Dictate ({})", cmd("⇧D"))
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.toggle_dictation(window, cx)
                                }),
                            )
                    }))
                    .child(send_button),
            )
    }

    /// Add files or photos, add folder, slash commands, plugins and permission mode.
    fn render_plus_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        let focus = self.focus_handle(cx);
        let local = self.environment.is_local();
        let can_dictate = self.can_dictate();
        let has_commands = !self.menu_commands().is_empty();
        let plugins = self.plugins.clone();
        let servers = self.mcp.clone();
        let mode = self.current_mode();
        let attention = servers.iter().filter(|m| m.needs_attention()).count();
        let caps = self.capabilities();
        let plugins_label = if attention > 0 {
            format!(
                "Plugins · {attention} need{} attention",
                if attention == 1 { "s" } else { "" }
            )
        } else {
            "Plugins".to_string()
        };
        let _ = (focus, mode, plugins_label);
        Popover::new("plus-popover")
            .p(px(6.0))
            .anchor(Anchor::BottomLeft)
            .trigger(
                Button::new("plus")
                    .ghost()
                    .xsmall()
                    .cursor_pointer()
                    .icon(Lucide::Plus)
                    .tooltip("Add files, folders and more"),
            )
            .content(move |_, _window, cx| {
                let t = cx.theme();
                let pop_state = cx.entity().clone();
                let w1 = weak.clone();
                let s1 = pop_state.clone();
                let mut col = v_flex()
                    .min_w(px(250.0))
                    .max_h(px(400.0))
                    .overflow_y_scrollbar()
                    .gap(px(2.0))
                    .child(
                        ListItem::new("plus-attach")
                            .w_full()
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(bellona_components::radius::CONTROL)
                            .cursor_pointer()
                            .on_click(move |_, window, cx| {
                                s1.update(cx, |s, cx| s.dismiss(window, cx));
                                let _ = w1.update(cx, |this, cx| this.pick_images(window, cx));
                            })
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        Icon::new(Lucide::Paperclip)
                                            .size(px(13.0))
                                            .text_color(t.muted_foreground),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(t.foreground)
                                            .child("Add files or photos"),
                                    ),
                            ),
                    );
                if caps.add_dirs {
                    let w = weak.clone();
                    let st = pop_state.clone();
                    col = col.child(
                        ListItem::new("plus-add-folder")
                            .w_full()
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(bellona_components::radius::CONTROL)
                            .when(local, |item| {
                                item.cursor_pointer().on_click(move |_, window, cx| {
                                    st.update(cx, |s, cx| s.dismiss(window, cx));
                                    let _ = w.update(cx, |this, cx| this.add_folder(window, cx));
                                })
                            })
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        Icon::new(Lucide::FolderPlus)
                                            .size(px(13.0))
                                            .text_color(t.muted_foreground),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if local {
                                                t.foreground
                                            } else {
                                                t.muted_foreground
                                            })
                                            .child("Add folder"),
                                    ),
                            ),
                    );
                }
                if has_commands {
                    let w = weak.clone();
                    let st = pop_state.clone();
                    col = col.child(
                        ListItem::new("plus-commands")
                            .w_full()
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(bellona_components::radius::CONTROL)
                            .cursor_pointer()
                            .on_click(move |_, window, cx| {
                                st.update(cx, |s, cx| s.dismiss(window, cx));
                                let _ = w.update(cx, |this, cx| this.show_commands(window, cx));
                            })
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        Icon::new(Lucide::SquareSlash)
                                            .size(px(13.0))
                                            .text_color(t.muted_foreground),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(t.foreground)
                                            .child("Slash commands"),
                                    ),
                            ),
                    );
                }
                if can_dictate {
                    let w = weak.clone();
                    let st = pop_state.clone();
                    col = col.child(
                        ListItem::new("plus-dictate")
                            .w_full()
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(bellona_components::radius::CONTROL)
                            .cursor_pointer()
                            .on_click(move |_, window, cx| {
                                st.update(cx, |s, cx| s.dismiss(window, cx));
                                let _ = w.update(cx, |this, cx| this.toggle_dictation(window, cx));
                            })
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        Icon::new(Lucide::Mic)
                                            .size(px(13.0))
                                            .text_color(t.muted_foreground),
                                    )
                                    .child(
                                        div().text_xs().text_color(t.foreground).child("Dictate"),
                                    ),
                            ),
                    );
                }
                if caps.plugins && (!plugins.is_empty() || !servers.is_empty()) {
                    col = col
                        .child(div().my(px(4.0)).h(px(1.0)).w_full().bg(t.border))
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(4.0))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.muted_foreground)
                                .child("Plugins & MCP"),
                        );
                    for (ix, p) in plugins.iter().enumerate() {
                        let w = weak.clone();
                        let st = pop_state.clone();
                        let (id, enabled, locked) = (p.id.clone(), p.enabled, p.locked);
                        col = col.child(
                            ListItem::new(("plus-plugin", ix))
                                .w_full()
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(bellona_components::radius::CONTROL)
                                .selected(enabled)
                                .when(!locked, |item| {
                                    item.cursor_pointer().on_click(move |_, window, cx| {
                                        st.update(cx, |s, cx| s.dismiss(window, cx));
                                        let _ = w.update(cx, |this, cx| {
                                            this.set_plugin_enabled(id.clone(), !enabled, cx)
                                        });
                                    })
                                })
                                .child(
                                    h_flex()
                                        .w_full()
                                        .justify_between()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(t.foreground)
                                                .child(p.name.clone()),
                                        )
                                        .when(enabled, |row| {
                                            row.child(
                                                Icon::new(Lucide::Check)
                                                    .size_3()
                                                    .text_color(t.foreground),
                                            )
                                        }),
                                ),
                        );
                    }
                    for (ix, m) in servers.iter().enumerate() {
                        let w = weak.clone();
                        let st = pop_state.clone();
                        let (name, status) = (m.name.clone(), m.status.clone());
                        let connected = status == "connected";
                        col = col.child(
                            ListItem::new(("plus-mcp", ix))
                                .w_full()
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(bellona_components::radius::CONTROL)
                                .selected(connected)
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    st.update(cx, |s, cx| s.dismiss(window, cx));
                                    let _ = w.update(cx, |this, cx| match status.as_str() {
                                        "failed" => this.reconnect_mcp(name.clone(), cx),
                                        "disabled" => this.set_mcp_enabled(name.clone(), true, cx),
                                        "needs-auth" => {}
                                        _ => this.set_mcp_enabled(name.clone(), false, cx),
                                    });
                                })
                                .child(
                                    h_flex()
                                        .w_full()
                                        .justify_between()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div().text_xs().text_color(t.foreground).child(
                                                format!("{} — {}", m.name, m.status_label()),
                                            ),
                                        )
                                        .when(connected, |row| {
                                            row.child(
                                                Icon::new(Lucide::Check)
                                                    .size_3()
                                                    .text_color(t.foreground),
                                            )
                                        }),
                                ),
                        );
                    }
                }
                col.into_any_element()
            })
            .into_any_element()
    }

    fn render_status(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let busy = self.transcript.is_busy();
        let mut left = h_flex().gap_2().min_w_0();
        if self.listening {
            left = left
                .child(div().size_3().text_color(theme.danger).child(Lucide::Mic))
                .child(ShimmerText::new("Listening…").id("listening"));
        } else if busy || self.starting {
            let elapsed = self
                .turn_started
                .map(|t| t.elapsed().as_secs())
                .unwrap_or(0);
            let label = if self.starting {
                format!("Starting {}…", self.agent_name())
            } else if !self.transcript.pending().is_empty() {
                "Waiting for you".to_string()
            } else {
                self.transcript
                    .activity()
                    .map(str::to_string)
                    .unwrap_or_else(|| "Working…".to_string())
            };
            left = left
                .child(ShimmerText::new(label).id("activity"))
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(format_duration(elapsed)),
                )
                .when(self.transcript.thinking_tokens() > 0, |el| {
                    el.child(div().text_color(theme.muted_foreground).child(format!(
                        "· thinking {}",
                        tokens(self.transcript.thinking_tokens())
                    )))
                })
                .child(
                    div()
                        .text_color(theme.muted_foreground.opacity(0.7))
                        .child("· Esc to stop"),
                );
        }
        let mut right = h_flex().gap_3().flex_none();
        if self.capabilities().context_usage {
            right = right.children(self.render_context_meter(cx));
        }
        let cost = self.transcript.cost_usd();
        if cost > 0.0 {
            right = right.child(div().child(format_cost(cost)));
        }
        if let Some(id) = &self.session_id {
            let id = id.clone();
            right = right.child(
                div()
                    .id("session-id")
                    .cursor_pointer()
                    .hover(|s| s.text_color(theme.foreground))
                    .child(id.chars().take(8).collect::<String>())
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(format!(
                            "Session {id}\nClick to copy `claude --resume {id}`"
                        ))
                        .build(window, cx)
                    })
                    .on_click({
                        let id = self.session_id.clone().unwrap_or_default();
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(format!(
                                "claude --resume {id}"
                            )))
                        }
                    }),
            );
        }
        h_flex()
            .min_h(px(24.))
            .gap_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                h_flex()
                    .flex_none()
                    .gap_0p5()
                    .children(
                        self.capabilities()
                            .environments
                            .then(|| self.render_environment_picker(cx)),
                    )
                    .when(self.project_picker, |el| {
                        el.child(self.render_project_picker(cx))
                    }),
            )
            .child(left)
            .child(div().flex_1())
            .child(right.pr_2())
    }
}

fn environment_icon(env: &Environment) -> Lucide {
    match env {
        Environment::Local => Lucide::Monitor,
        Environment::Ssh { .. } => Lucide::Server,
        Environment::Cloud => Lucide::Cloud,
    }
}

/// A label for "always allow", from what Claude Code suggests.
fn always_label(suggestions: &[Value]) -> Option<String> {
    let first = suggestions.first()?;
    match first.get("type").and_then(Value::as_str) {
        Some("setMode") if first.get("mode").and_then(Value::as_str) == Some("acceptEdits") => {
            Some("Allow all edits this session".into())
        }
        Some("addRules") => {
            let rule = first.pointer("/rules/0")?;
            let tool = rule.get("toolName").and_then(Value::as_str).unwrap_or("");
            match rule.get("ruleContent").and_then(Value::as_str) {
                Some(content) => Some(format!("Always allow {tool}({content})")),
                None => Some(format!("Always allow {tool}")),
            }
        }
        Some("addDirectories") => Some("Allow this folder".into()),
        _ => Some("Always allow".into()),
    }
}

pub(crate) fn tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        n.to_string()
    }
}

pub(crate) fn ago(secs: u64) -> String {
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", secs / 60),
        3600..=86_399 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86_400),
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// `claude-sonnet-5-5` → `Sonnet 5.5`.
fn short_model(id: &str) -> String {
    let rest = id.strip_prefix("claude-").unwrap_or(id);
    let mut parts = rest.split('-');
    let Some(family) = parts.next().filter(|f| !f.is_empty()) else {
        return "Model".into();
    };
    let version: Vec<&str> = parts.take_while(|p| p.len() <= 2).collect();
    format!("{} {}", capitalize(family), version.join("."))
        .trim()
        .to_string()
}

fn command_icon(c: &CommandInfo) -> Lucide {
    let lower = c.name.to_lowercase();
    if lower == "clear" || lower == "new" {
        return Lucide::Trash;
    }
    if lower.starts_with("model") {
        return Lucide::Cpu;
    }
    if lower.contains("browser") {
        return Lucide::Globe;
    }
    if lower.contains("plan") {
        return Lucide::ListTodo;
    }
    if lower.contains("review") {
        return Lucide::GitPullRequest;
    }
    if lower.contains("schedule") || lower.contains("timer") {
        return Lucide::Clock;
    }
    if lower.contains("compact") {
        return Lucide::Minimize2;
    }
    match c.kind {
        CommandKind::Skill => Lucide::Sparkles,
        CommandKind::Configured => Lucide::SlidersHorizontal,
        CommandKind::App => Lucide::Terminal,
        CommandKind::Agent => Lucide::Bot,
    }
}

#[cfg(test)]
mod tests {
    use super::{ago, always_label, short_model, tokens};
    use serde_json::json;

    #[test]
    fn labels() {
        assert_eq!(short_model("claude-sonnet-5-5"), "Sonnet 5.5");
        assert_eq!(short_model("claude-opus-4-8"), "Opus 4.8");
        assert_eq!(always_label(&[json!({"type": "addRules", "rules": [{"toolName": "Bash", "ruleContent": "rm main.rs"}]})]).unwrap(), "Always allow Bash(rm main.rs)");
        let text = super::super::entries::hard_breaks("a\nb\n\n```\nx\ny\n```\n- c\n- d");
        assert_eq!(text, "a  \nb\n\n```\nx\ny\n```\n- c  \n- d");
        assert_eq!(
            always_label(&[json!({"type": "setMode", "mode": "acceptEdits"})]).unwrap(),
            "Allow all edits this session"
        );
        assert_eq!(always_label(&[]), None);
        assert_eq!(ago(7200), "2h ago");
        assert_eq!(tokens(12_345), "12.3k");
    }
}
