//! The icon and colour pickers and the SSH preset list.

use super::*;
use bellona_components::DesignButton as _;

impl EnvironmentsSettingsPage {
    pub(super) fn render_icon_picker(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let current_icon = self.selected_icon.clone();
        let current_color = self.selected_color.clone();
        let preview_color = color_for_key(Some(&current_color), theme);

        h_flex()
            .gap(px(10.0))
            .child(
                v_flex()
                    .flex_1()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Icon"),
                    )
                    .child(
                        Popover::new("env-icon-popover")
                            .p(px(6.0))
                            .anchor(Anchor::TopLeft)
                            .trigger(
                                Button::new("env-icon-dropdown")
                                    .sm()
                                    .cursor_pointer()
                                    .icon(icon_for_key(&current_icon))
                                    .label(icon_label_for_key(&current_icon))
                                    .dropdown_caret(true),
                            )
                            .content(bellona_components::motion::menu_content(
                                "env-icon-popover-in",
                                false,
                                move |_, _window, cx| {
                                    let t = cx.theme();
                                    let pop_state = cx.entity().clone();
                                    v_flex()
                                        .min_w(px(200.0))
                                        .max_h(px(300.0))
                                        .overflow_y_scrollbar()
                                        .gap(px(2.0))
                                        .children(ENVIRONMENT_ICONS.iter().enumerate().map(
                                            |(ix, (key, label, icon))| {
                                                let w = weak.clone();
                                                let st = pop_state.clone();
                                                let key_owned = (*key).to_string();
                                                let checked = current_icon == *key;
                                                ListItem::new(("env-icon-opt", ix))
                                                    .w_full()
                                                    .px(px(10.0))
                                                    .py(px(8.0))
                                                    .rounded(radius::CONTROL)
                                                    .selected(checked)
                                                    .cursor_pointer()
                                                    .on_click(move |_, window, cx| {
                                                        st.update(cx, |s, cx| {
                                                            s.dismiss(window, cx)
                                                        });
                                                        let _ = w.update(cx, |this, cx| {
                                                            this.selected_icon = key_owned.clone();
                                                            cx.notify();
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
                                                                        Icon::new(*icon)
                                                                            .size(px(14.0))
                                                                            .text_color(
                                                                                t.foreground,
                                                                            ),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_size(px(13.))
                                                                            .text_color(
                                                                                t.foreground,
                                                                            )
                                                                            .child(*label),
                                                                    ),
                                                            )
                                                            .when(checked, |row| {
                                                                row.child(
                                                                    Icon::new(IconName::Check)
                                                                        .size_3()
                                                                        .text_color(t.foreground),
                                                                )
                                                            }),
                                                    )
                                            },
                                        ))
                                        .into_any_element()
                                },
                            )),
                    ),
            )
            .child({
                let weak = cx.entity().downgrade();
                let current_color = self.selected_color.clone();
                v_flex()
                    .flex_1()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Icon Color"),
                    )
                    .child(
                        Popover::new("env-color-popover")
                            .p(px(6.0))
                            .anchor(Anchor::TopLeft)
                            .trigger(
                                Button::new("env-color-dropdown")
                                    .sm()
                                    .cursor_pointer()
                                    .dropdown_caret(true)
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .w(px(10.0))
                                                    .h(px(10.0))
                                                    .rounded_full()
                                                    .bg(preview_color),
                                            )
                                            .child(color_label_for_key(&current_color)),
                                    ),
                            )
                            .content(bellona_components::motion::menu_content(
                                "env-color-popover-in",
                                false,
                                move |_, _window, cx| {
                                    let t = cx.theme();
                                    let pop_state = cx.entity().clone();
                                    v_flex()
                                        .min_w(px(190.0))
                                        .max_h(px(300.0))
                                        .overflow_y_scrollbar()
                                        .gap(px(2.0))
                                        .children(ENVIRONMENT_COLORS.iter().enumerate().map(
                                            |(ix, (key, label))| {
                                                let w = weak.clone();
                                                let st = pop_state.clone();
                                                let key_owned = (*key).to_string();
                                                let checked = current_color == *key;
                                                let swatch = color_for_key(Some(key), t);
                                                ListItem::new(("env-color-opt", ix))
                                                    .w_full()
                                                    .px(px(10.0))
                                                    .py(px(8.0))
                                                    .rounded(radius::CONTROL)
                                                    .selected(checked)
                                                    .cursor_pointer()
                                                    .on_click(move |_, window, cx| {
                                                        st.update(cx, |s, cx| {
                                                            s.dismiss(window, cx)
                                                        });
                                                        let _ = w.update(cx, |this, cx| {
                                                            this.selected_color = key_owned.clone();
                                                            cx.notify();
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
                                                                        div()
                                                                            .w(px(10.0))
                                                                            .h(px(10.0))
                                                                            .rounded_full()
                                                                            .bg(swatch),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_size(px(13.))
                                                                            .text_color(
                                                                                t.foreground,
                                                                            )
                                                                            .child(*label),
                                                                    ),
                                                            )
                                                            .when(checked, |row| {
                                                                row.child(
                                                                    Icon::new(IconName::Check)
                                                                        .size_3()
                                                                        .text_color(t.foreground),
                                                                )
                                                            }),
                                                    )
                                            },
                                        ))
                                        .into_any_element()
                                },
                            )),
                    )
            })
    }

    pub(super) fn render_ssh_presets(
        &self,
        envs: &[EnvironmentEntry],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let presets = self.ssh_presets.clone();
        let selected = self.selected_preset.clone();
        let envs_snapshot = envs.to_vec();
        let trigger_label = selected
            .clone()
            .unwrap_or_else(|| "Select from ~/.ssh/config…".to_string());

        v_flex()
            .gap(px(4.0))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Existing SSH connections (~/.ssh/config)"),
            )
            .child(
                h_flex()
                    .gap(px(8.0))
                    .items_center()
                    .child(
                        Popover::new("ssh-preset-popover")
                            .p(px(6.0))
                            .anchor(Anchor::TopLeft)
                            .trigger(
                                Button::new("ssh-preset-dropdown")
                                    .sm()
                                    .cursor_pointer()
                                    .icon(IconName::Server)
                                    .label(trigger_label)
                                    .dropdown_caret(true),
                            )
                            .content(bellona_components::motion::menu_content(
                                "ssh-preset-popover-in",
                                false,
                                move |_, _window, cx| {
                                    let t = cx.theme();
                                    let pop_state = cx.entity().clone();
                                    if presets.is_empty() {
                                        return div()
                                            .min_w(px(240.0))
                                            .px(px(8.0))
                                            .py(px(6.0))
                                            .text_xs()
                                            .text_color(t.muted_foreground)
                                            .child("No hosts found in ~/.ssh/config")
                                            .into_any_element();
                                    }
                                    v_flex()
                                        .min_w(px(280.0))
                                        .max_h(px(300.0))
                                        .overflow_y_scrollbar()
                                        .gap(px(2.0))
                                        .children(presets.iter().enumerate().map(|(ix, preset)| {
                                            let already_added =
                                                envs_snapshot.iter().any(|e| match &e.kind {
                                                    EnvironmentKind::Ssh { host, .. } => {
                                                        host.eq_ignore_ascii_case(&preset.alias)
                                                            || preset
                                                                .host_name
                                                                .as_deref()
                                                                .is_some_and(|hn| {
                                                                    host.eq_ignore_ascii_case(hn)
                                                                })
                                                    }
                                                    _ => false,
                                                });
                                            let detail = format!(
                                                "{}{}{}",
                                                preset
                                                    .user
                                                    .as_deref()
                                                    .map(|u| format!("{u}@"))
                                                    .unwrap_or_default(),
                                                preset
                                                    .host_name
                                                    .as_deref()
                                                    .unwrap_or(&preset.alias),
                                                preset
                                                    .port
                                                    .map(|p| format!(":{p}"))
                                                    .unwrap_or_default()
                                            );
                                            let w = weak.clone();
                                            let st = pop_state.clone();
                                            let preset_clone = preset.clone();
                                            let checked =
                                                selected.as_deref() == Some(&preset.alias);
                                            ListItem::new(("ssh-preset-opt", ix))
                                            .w_full()
                                            .px(px(10.0))
                                            .py(px(8.0))
                                            .rounded(radius::CONTROL)
                                            .selected(checked)
                                            .cursor_pointer()
                                            .on_click(move |_, window, cx| {
                                                st.update(cx, |s, cx| s.dismiss(window, cx));
                                                let _ = w.update(cx, |this, cx| {
                                                    this.apply_ssh_preset(
                                                        &preset_clone,
                                                        window,
                                                        cx,
                                                    );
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
                                                            .child(
                                                                Icon::new(IconName::Server)
                                                                    .size(px(13.0))
                                                                    .text_color(t.muted_foreground),
                                                            )
                                                            .child(
                                                                v_flex()
                                                                    .gap(px(1.0))
                                                                    .child(
                                                                        div()
                                                                            .text_size(px(13.))
                                                                            .font_weight(
                                                                                FontWeight::MEDIUM,
                                                                            )
                                                                            .text_color(
                                                                                t.foreground,
                                                                            )
                                                                            .child(
                                                                                preset
                                                                                    .alias
                                                                                    .clone(),
                                                                            ),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_size(px(12.))
                                                                            .text_color(
                                                                                t.muted_foreground,
                                                                            )
                                                                            .child(detail),
                                                                    ),
                                                            ),
                                                    )
                                                    .child(
                                                        h_flex()
                                                            .items_center()
                                                            .gap(px(6.0))
                                                            .when(already_added, |el| {
                                                                el.child(
                                                                    div()
                                                                        .text_size(px(12.))
                                                                        .text_color(
                                                                            t.muted_foreground,
                                                                        )
                                                                        .child("Added"),
                                                                )
                                                            })
                                                            .when(checked, |el| {
                                                                el.child(
                                                                    Icon::new(IconName::Check)
                                                                        .size_3()
                                                                        .text_color(t.foreground),
                                                                )
                                                            }),
                                                    ),
                                            )
                                        }))
                                        .into_any_element()
                                },
                            )),
                    )
                    .child(
                        Button::new("ssh-rescan")
                            .sm()
                            .quiet()
                            .ghost()
                            .cursor_pointer()
                            .label(if self.scanning_ssh {
                                "Scanning…"
                            } else {
                                "Rescan"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_ssh_presets(cx);
                            })),
                    ),
            )
    }
}

pub(super) const ENVIRONMENT_ICONS: &[(&str, &str, IconName)] = &[
    ("terminal", "Terminal", IconName::Terminal),
    ("server", "Server", IconName::Server),
    ("cloud", "Cloud", IconName::Cloud),
    ("globe", "Globe", IconName::Globe),
    ("code", "Code", IconName::Code),
    ("bot", "Agent", IconName::Bot),
    ("sparkles", "Sparkles", IconName::Sparkles),
    ("shield", "Shield", IconName::ShieldCheck),
    ("folder", "Workspace", IconName::Folder),
    ("palette", "Studio", IconName::Palette),
    ("settings", "System", IconName::Settings),
];

pub(super) fn icon_for_key(key: &str) -> IconName {
    ENVIRONMENT_ICONS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map(|(_, _, icon)| *icon)
        .unwrap_or(IconName::Server)
}

pub(super) fn icon_label_for_key(key: &str) -> &'static str {
    ENVIRONMENT_ICONS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map(|(_, label, _)| *label)
        .unwrap_or("Server")
}

pub(super) const ENVIRONMENT_COLORS: &[(&str, &str)] = &[
    ("primary", "Theme Primary"),
    ("blue", "Blue"),
    ("green", "Green"),
    ("amber", "Amber"),
    ("purple", "Purple"),
    ("pink", "Pink"),
    ("red", "Red"),
    ("cyan", "Cyan"),
    ("muted", "Neutral"),
];

pub(super) fn color_for_key(key: Option<&str>, theme: &Theme) -> Hsla {
    match key.unwrap_or("primary") {
        "blue" => rgb(0x3b82f6).into(),
        "green" => rgb(0x22c55e).into(),
        "amber" => rgb(0xf59e0b).into(),
        "purple" => rgb(0xa855f7).into(),
        "pink" => rgb(0xec4899).into(),
        "red" => rgb(0xef4444).into(),
        "cyan" => rgb(0x06b6d4).into(),
        "muted" => theme.muted_foreground,
        _ => theme.primary,
    }
}

pub(super) fn color_label_for_key(key: &str) -> &'static str {
    ENVIRONMENT_COLORS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, label)| *label)
        .unwrap_or("Theme Primary")
}
