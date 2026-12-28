mod form;
mod pickers;
mod sign_ins;

use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;
use pickers::{color_for_key, icon_for_key};

use bellona_core::settings::{
    CloudEnvironmentProvider, EnvironmentEntry, EnvironmentKind, SshHostPreset,
    discover_ssh_presets,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, Theme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;

use crate::app::orchestrator::signin;
use crate::components::{IconButton, SquircleCard, radius};
use crate::settings::SettingsStore;

#[derive(Clone, Copy, PartialEq, Eq)]
enum EnvFormTab {
    Ssh,
    Cloud,
}

pub struct EnvironmentsSettingsPage {
    form_tab: EnvFormTab,
    editing_id: Option<Uuid>,
    selected_icon: String,
    selected_color: String,
    name_input: Entity<InputState>,
    host_input: Entity<InputState>,
    user_input: Entity<InputState>,
    port_input: Entity<InputState>,
    identity_input: Entity<InputState>,
    cloud_provider: CloudEnvironmentProvider,
    org_input: Entity<InputState>,
    env_id_input: Entity<InputState>,
    ssh_presets: Vec<SshHostPreset>,
    selected_preset: Option<String>,
    scanning_ssh: bool,
    testing: bool,
    status_banner: Option<(bool, String)>,
    /// The code a sign-in page gives back, for an agent that asks for it pasted.
    code_input: Entity<InputState>,
    /// SSH environments whose agents' sign-ins are being checked.
    checking: std::collections::HashSet<Uuid>,
    checked_once: bool,
    /// Redrawing while checks and sign-ins are under way.
    watching: bool,
}

impl EnvironmentsSettingsPage {
    pub fn new(window: &mut Window, cx: &mut App) -> Entity<Self> {
        let make = |window: &mut Window, cx: &mut App, ph: &str, val: &str| {
            let val = val.to_string();
            let ph = ph.to_string();
            cx.new(|cx| {
                let mut st = InputState::new(window, cx).placeholder(ph);
                if !val.is_empty() {
                    st.set_value(val, window, cx);
                }
                st
            })
        };
        cx.new(|cx| {
            let mut page = Self {
                form_tab: EnvFormTab::Ssh,
                editing_id: None,
                selected_icon: "server".to_string(),
                selected_color: "primary".to_string(),
                name_input: make(window, cx, "My Dev Server", ""),
                host_input: make(window, cx, "devbox.internal", ""),
                user_input: make(window, cx, "ubuntu", ""),
                port_input: make(window, cx, "22", "22"),
                identity_input: make(window, cx, "~/.ssh/id_ed25519 (optional)", ""),
                cloud_provider: CloudEnvironmentProvider::ClaudeCloud,
                org_input: make(window, cx, "org / workspace (optional)", ""),
                env_id_input: make(window, cx, "environment ID (optional)", ""),
                ssh_presets: Vec::new(),
                selected_preset: None,
                scanning_ssh: false,
                testing: false,
                status_banner: None,
                code_input: make(window, cx, "Paste the code from the sign-in page", ""),
                checking: std::collections::HashSet::new(),
                checked_once: false,
                watching: false,
            };
            page.refresh_ssh_presets(cx);
            page
        })
    }
}

impl Render for EnvironmentsSettingsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let envs = cx.global::<SettingsStore>().settings.environments.clone();
        let active_env = cx.global::<SettingsStore>().settings.active_environment;
        let preview_entry = self.build_entry(cx);
        let is_editing = self.editing_id.is_some();
        // Whether each SSH computer's agents are signed in, asked once the page shows.
        if !self.checked_once {
            self.checked_once = true;
            self.check_sign_ins(envs.clone(), cx);
        }
        let rows: Vec<Option<AnyElement>> = envs
            .iter()
            .enumerate()
            .map(|(ix, env)| self.render_sign_ins(ix, env, &theme, cx))
            .collect();
        let mut sign_in_rows = rows.into_iter();

        v_flex()
            .size_full()
            .gap(px(16.0))
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .gap(px(4.0))
                    .child(
                        bellona_components::hint_label(
                            "hint-environments",
                            "Environments",
                            "Your local PC is onboarded by default. Import existing ~/.ssh/config hosts, add custom SSH remotes, or connect Claude / Codex Cloud agent environments.",
                            cx,
                        )
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(8.0))
                    .children(envs.iter().cloned().enumerate().map(|(ix, env)| {
                        let is_default = active_env == Some(env.id);
                        let is_local = env.is_local();
                        let env_id = env.id;
                        let subtitle = environment_subtitle(&env);
                        let icon = icon_for_key(env.effective_icon_key());
                        let icon_color = color_for_key(env.icon_color.as_deref(), &theme);
                        let env_for_test = env.clone();
                        let env_for_edit = env.clone();
                        let sign_ins = sign_in_rows.next().flatten();
                        SquircleCard::new()
                            .padding(px(12.0))
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        h_flex()
                                            .gap(px(10.0))
                                            .items_center()
                                            .child(
                                                div()
                                                    .w(px(30.0))
                                                    .h(px(30.0))
                                                    .rounded(radius::CONTROL)
                                                    .bg(theme.secondary)
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(
                                                        Icon::new(icon)
                                                            .size(px(16.0))
                                                            .text_color(icon_color),
                                                    ),
                                            )
                                            .child(
                                                v_flex()
                                                    .gap(px(2.0))
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .child(env.name),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme.muted_foreground)
                                                            .child(subtitle),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .gap(px(6.0))
                                            .items_center()
                                            .child(
                                                Button::new(("env-test-card", ix)).sm().quiet()
                                                    .ghost()
                                                    .cursor_pointer()
                                                    .label("Test")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.check_sign_ins(
                                                            vec![env_for_test.clone()],
                                                            cx,
                                                        );
                                                        this.run_connection_test(
                                                            env_for_test.clone(),
                                                            false,
                                                            cx,
                                                        );
                                                    })),
                                            )
                                            .when(!is_local, |row| {
                                                row.child(
                                                    Button::new(("env-edit-card", ix)).sm().quiet()
                                                        .ghost()
                                                        .cursor_pointer()
                                                        .label("Edit")
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.load_for_edit(
                                                                    &env_for_edit,
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                            })
                                            .child(
                                                Button::new(("env-default", ix)).sm()
                                                    .when(is_default, |b| b.primary())
                                                    .when(!is_default, |b| b.outline())
                                                    .cursor_pointer()
                                                    .label(if is_default {
                                                        "Default"
                                                    } else {
                                                        "Set Default"
                                                    })
                                                    .on_click(move |_, _, cx| {
                                                        cx.update_global::<SettingsStore, _>(
                                                            |store, _| {
                                                                store.update(|s| {
                                                                    s.active_environment =
                                                                        Some(env_id);
                                                                });
                                                            },
                                                        );
                                                    }),
                                            )
                                            .when(!is_local, |row| {
                                                row.child(
                                                    IconButton::new(
                                                        ("env-del", ix),
                                                        IconName::Trash,
                                                        "Remove environment",
                                                    )
                                                    .on_click(move |_, _, cx| {
                                                        cx.update_global::<SettingsStore, _>(
                                                            |store, _| {
                                                                store.update(|s| {
                                                                    s.environments
                                                                        .retain(|e| e.id != env_id);
                                                                    s.ensure_local_environment();
                                                                });
                                                            },
                                                        );
                                                    }),
                                                )
                                            }),
                                    ),
                            )
                            .when_some(sign_ins, |card, rows| card.child(rows))
                    })),
            )
            .child(
                SquircleCard::new()
                    .padding(px(16.0))
                    .child(
                        v_flex()
                            .gap(px(12.0))
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(if is_editing {
                                                "Edit Environment"
                                            } else {
                                                "Onboard Environment"
                                            }),
                                    )
                                    .child(
                                        h_flex()
                                            .gap(px(6.0))
                                            .child(
                                                Button::new("env-tab-ssh").sm()
                                                    .when(self.form_tab == EnvFormTab::Ssh, |b| {
                                                        b.primary()
                                                    })
                                                    .when(self.form_tab != EnvFormTab::Ssh, |b| {
                                                        b.outline()
                                                    })
                                                    .cursor_pointer()
                                                    .label("SSH Remote")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.form_tab = EnvFormTab::Ssh;
                                                        if !this.editing_id.is_some() {
                                                            this.selected_icon = "server".into();
                                                        }
                                                        this.status_banner = None;
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("env-tab-cloud").sm()
                                                    .when(self.form_tab == EnvFormTab::Cloud, |b| {
                                                        b.primary()
                                                    })
                                                    .when(self.form_tab != EnvFormTab::Cloud, |b| {
                                                        b.outline()
                                                    })
                                                    .cursor_pointer()
                                                    .label("Cloud Agent")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.form_tab = EnvFormTab::Cloud;
                                                        if !this.editing_id.is_some() {
                                                            this.selected_icon = "cloud".into();
                                                        }
                                                        this.status_banner = None;
                                                        cx.notify();
                                                    })),
                                            ),
                                    ),
                            )
                            .when(self.form_tab == EnvFormTab::Ssh, |col| {
                                col.child(self.render_ssh_presets(&envs, &theme, cx))
                            })
                            .child(self.render_icon_picker(&theme, cx))
                            .child(labeled("Display Name", &self.name_input, theme.muted_foreground))
                            .when(self.form_tab == EnvFormTab::Ssh, |col| {
                                col.child(
                                    h_flex()
                                        .gap(px(10.0))
                                        .child(div().flex_1().child(labeled(
                                            "Host",
                                            &self.host_input,
                                            theme.muted_foreground,
                                        )))
                                        .child(div().flex_1().child(labeled(
                                            "User",
                                            &self.user_input,
                                            theme.muted_foreground,
                                        )))
                                        .child(div().w(px(90.0)).child(labeled(
                                            "Port",
                                            &self.port_input,
                                            theme.muted_foreground,
                                        ))),
                                )
                                .child(labeled(
                                    "Identity File",
                                    &self.identity_input,
                                    theme.muted_foreground,
                                ))
                            })
                            .when(self.form_tab == EnvFormTab::Cloud, |col| {
                                col.child(
                                    h_flex()
                                        .gap(px(6.0))
                                        .children(CloudEnvironmentProvider::ALL.into_iter().enumerate().map(
                                            |(ix, prov)| {
                                                let active = self.cloud_provider == prov;
                                                Button::new(("cloud-prov", ix)).sm()
                                                    .when(active, |b| b.primary())
                                                    .when(!active, |b| b.outline())
                                                    .cursor_pointer()
                                                    .label(prov.label())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.cloud_provider = prov;
                                                        this.status_banner = None;
                                                        cx.notify();
                                                    }))
                                            },
                                        )),
                                )
                                .child(
                                    h_flex()
                                        .gap(px(10.0))
                                        .child(div().flex_1().child(labeled(
                                            "Organization / Workspace",
                                            &self.org_input,
                                            theme.muted_foreground,
                                        )))
                                        .child(div().flex_1().child(labeled(
                                            "Cloud Environment ID",
                                            &self.env_id_input,
                                            theme.muted_foreground,
                                        ))),
                                )
                            })
                            .child(
                                h_flex()
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .rounded(radius::CONTROL)
                                    .bg(theme.secondary)
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        Icon::new(icon_for_key(&self.selected_icon))
                                            .size(px(14.0))
                                            .text_color(color_for_key(
                                                Some(&self.selected_color),
                                                &theme,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(preview_entry.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(format!("· {}", environment_subtitle(&preview_entry))),
                                    ),
                            )
                            .when_some(self.status_banner.clone(), |col, (ok, msg)| {
                                col.child(
                                    div()
                                        .px(px(10.0))
                                        .py(px(6.0))
                                        .rounded(radius::CONTROL)
                                        .bg(if ok { theme.success } else { theme.danger })
                                        .text_xs()
                                        .text_color(if ok {
                                            theme.success_foreground
                                        } else {
                                            theme.danger_foreground
                                        })
                                        .child(msg),
                                )
                            })
                            .child(
                                h_flex()
                                    .justify_end()
                                    .gap(px(8.0))
                                    .when(is_editing, |row| {
                                        row.child(
                                            Button::new("env-cancel-edit").sm().quiet()
                                                .ghost()
                                                .cursor_pointer()
                                                .label("Cancel")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.reset_form(window, cx);
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new("env-test").sm()
                                            .cursor_pointer()
                                            .label(if self.testing {
                                                "Testing…"
                                            } else {
                                                "Test Connection"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let entry = this.build_entry(cx);
                                                this.run_connection_test(entry, false, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("env-save").sm().strong()
                                            .primary()
                                            .cursor_pointer()
                                            .label(if is_editing {
                                                "Save Changes"
                                            } else {
                                                "Add Environment"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let entry = this.build_entry(cx);
                                                this.run_connection_test(entry, true, cx);
                                            })),
                                    ),
                            ),
                    ),
            )
    }
}

/// What a button on a sign-in under way does.
type CardAction = dyn Fn(&mut EnvironmentsSettingsPage, &mut Context<EnvironmentsSettingsPage>);

/// A status color that reads as text: themes differ in whether the base or its
/// `*_foreground` is the vivid one, so take whichever stands out from the background.
fn readable(base: Hsla, foreground: Hsla, theme: &Theme) -> Hsla {
    let bg = theme.background.l;
    if foreground.s > 0.3 && (foreground.l - bg).abs() > (base.l - bg).abs() {
        foreground
    } else {
        base
    }
}

fn environment_subtitle(env: &EnvironmentEntry) -> String {
    match &env.kind {
        EnvironmentKind::Local => "Local machine (always available)".to_string(),
        EnvironmentKind::Ssh {
            host, user, port, ..
        } => {
            if user.is_empty() {
                format!("SSH · {host}:{port}")
            } else {
                format!("SSH · {user}@{host}:{port}")
            }
        }
        EnvironmentKind::Cloud { provider, org, .. } => match org {
            Some(o) => format!("{} · {o}", provider.label()),
            None => provider.label().to_string(),
        },
    }
}

fn labeled(label: &'static str, state: &Entity<InputState>, label_color: Hsla) -> impl IntoElement {
    v_flex()
        .gap(px(4.0))
        .child(div().text_xs().text_color(label_color).child(label))
        .child(Input::new(state).field())
}
