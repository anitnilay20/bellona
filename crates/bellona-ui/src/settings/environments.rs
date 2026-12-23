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

const ENVIRONMENT_ICONS: &[(&str, &str, IconName)] = &[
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

fn icon_for_key(key: &str) -> IconName {
    ENVIRONMENT_ICONS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map(|(_, _, icon)| *icon)
        .unwrap_or(IconName::Server)
}

fn icon_label_for_key(key: &str) -> &'static str {
    ENVIRONMENT_ICONS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map(|(_, label, _)| *label)
        .unwrap_or("Server")
}

const ENVIRONMENT_COLORS: &[(&str, &str)] = &[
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

fn color_for_key(key: Option<&str>, theme: &Theme) -> Hsla {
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

fn color_label_for_key(key: &str) -> &'static str {
    ENVIRONMENT_COLORS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, label)| *label)
        .unwrap_or("Theme Primary")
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

    fn refresh_ssh_presets(&mut self, cx: &mut Context<Self>) {
        if self.scanning_ssh {
            return;
        }
        self.scanning_ssh = true;
        cx.spawn(async move |this, cx| {
            let presets = cx
                .background_spawn(async move { discover_ssh_presets() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.ssh_presets = presets;
                this.scanning_ssh = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_ssh_preset(
        &mut self,
        preset: &SshHostPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.form_tab = EnvFormTab::Ssh;
        self.selected_preset = Some(preset.alias.clone());
        self.selected_icon = "server".to_string();
        self.name_input.update(cx, |st, cx| {
            st.set_value(preset.alias.clone(), window, cx);
        });
        self.host_input.update(cx, |st, cx| {
            st.set_value(preset.alias.clone(), window, cx);
        });
        self.user_input.update(cx, |st, cx| {
            st.set_value(preset.user.clone().unwrap_or_default(), window, cx);
        });
        self.port_input.update(cx, |st, cx| {
            st.set_value(
                preset
                    .port
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| "22".into()),
                window,
                cx,
            );
        });
        self.identity_input.update(cx, |st, cx| {
            st.set_value(preset.identity_file.clone().unwrap_or_default(), window, cx);
        });
        self.status_banner = Some((
            true,
            format!(
                "Loaded SSH config for `{}` — customize or test connection below.",
                preset.alias
            ),
        ));
        cx.notify();
    }

    fn load_for_edit(
        &mut self,
        env: &EnvironmentEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if env.is_local() {
            return;
        }
        self.editing_id = Some(env.id);
        self.selected_preset = None;
        self.selected_icon = env.effective_icon_key().to_string();
        self.selected_color = env
            .icon_color
            .clone()
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| "primary".to_string());
        self.name_input.update(cx, |st, cx| {
            st.set_value(env.name.clone(), window, cx);
        });
        match &env.kind {
            EnvironmentKind::Local => {}
            EnvironmentKind::Ssh {
                host,
                user,
                port,
                identity_file,
            } => {
                self.form_tab = EnvFormTab::Ssh;
                self.host_input
                    .update(cx, |st, cx| st.set_value(host.clone(), window, cx));
                self.user_input
                    .update(cx, |st, cx| st.set_value(user.clone(), window, cx));
                self.port_input
                    .update(cx, |st, cx| st.set_value(port.to_string(), window, cx));
                self.identity_input.update(cx, |st, cx| {
                    st.set_value(identity_file.clone().unwrap_or_default(), window, cx);
                });
            }
            EnvironmentKind::Cloud {
                provider,
                org,
                env_id,
            } => {
                self.form_tab = EnvFormTab::Cloud;
                self.cloud_provider = *provider;
                self.org_input.update(cx, |st, cx| {
                    st.set_value(org.clone().unwrap_or_default(), window, cx);
                });
                self.env_id_input.update(cx, |st, cx| {
                    st.set_value(env_id.clone().unwrap_or_default(), window, cx);
                });
            }
        }
        self.status_banner = Some((true, format!("Editing `{}`", env.name)));
        cx.notify();
    }

    fn reset_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_id = None;
        self.selected_preset = None;
        self.selected_icon = match self.form_tab {
            EnvFormTab::Ssh => "server".to_string(),
            EnvFormTab::Cloud => "cloud".to_string(),
        };
        self.selected_color = "primary".to_string();
        for input in [
            &self.name_input,
            &self.host_input,
            &self.user_input,
            &self.identity_input,
            &self.org_input,
            &self.env_id_input,
        ] {
            input.update(cx, |st, cx| st.set_value(String::new(), window, cx));
        }
        self.port_input
            .update(cx, |st, cx| st.set_value("22".to_string(), window, cx));
        self.status_banner = None;
        cx.notify();
    }

    fn build_entry(&self, cx: &App) -> EnvironmentEntry {
        let raw_name = self.name_input.read(cx).value().trim().to_string();
        let id = self.editing_id.unwrap_or_else(Uuid::new_v4);
        let icon = Some(self.selected_icon.clone());
        let icon_color = (self.selected_color != "primary").then(|| self.selected_color.clone());
        match self.form_tab {
            EnvFormTab::Ssh => {
                let host = self.host_input.read(cx).value().trim().to_string();
                let user = self.user_input.read(cx).value().trim().to_string();
                let port = self
                    .port_input
                    .read(cx)
                    .value()
                    .trim()
                    .parse::<u16>()
                    .unwrap_or(22);
                let identity = self.identity_input.read(cx).value().trim().to_string();
                let name = if raw_name.is_empty() {
                    if host.is_empty() {
                        "SSH Environment".into()
                    } else {
                        format!("{host} (SSH)")
                    }
                } else {
                    raw_name
                };
                EnvironmentEntry {
                    id,
                    name,
                    kind: EnvironmentKind::Ssh {
                        host,
                        user,
                        port,
                        identity_file: (!identity.is_empty()).then_some(identity),
                    },
                    icon,
                    icon_color: icon_color.clone(),
                }
            }
            EnvFormTab::Cloud => {
                let org = self.org_input.read(cx).value().trim().to_string();
                let env_id = self.env_id_input.read(cx).value().trim().to_string();
                let name = if raw_name.is_empty() {
                    self.cloud_provider.label().to_string()
                } else {
                    raw_name
                };
                EnvironmentEntry {
                    id,
                    name,
                    kind: EnvironmentKind::Cloud {
                        provider: self.cloud_provider,
                        org: (!org.is_empty()).then_some(org),
                        env_id: (!env_id.is_empty()).then_some(env_id),
                    },
                    icon,
                    icon_color,
                }
            }
        }
    }

    fn run_connection_test(
        &mut self,
        entry: EnvironmentEntry,
        save_on_success: bool,
        cx: &mut Context<Self>,
    ) {
        if self.testing {
            return;
        }
        self.testing = true;
        self.status_banner = Some((true, format!("Checking `{}`…", entry.name)));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let entry_for_check = entry.clone();
            let result = cx
                .background_spawn(async move { entry_for_check.check_connection() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.testing = false;
                match result {
                    Ok((title, detail)) => {
                        if save_on_success {
                            let name = entry.name.clone();
                            let editing = this.editing_id.is_some();
                            cx.update_global::<SettingsStore, _>(|store, _| {
                                store.update(|s| {
                                    if let Some(existing) =
                                        s.environments.iter_mut().find(|e| e.id == entry.id)
                                    {
                                        *existing = entry.clone();
                                    } else {
                                        s.environments.push(entry.clone());
                                    }
                                });
                            });
                            this.editing_id = None;
                            this.selected_preset = None;
                            this.status_banner = Some((
                                true,
                                if editing {
                                    format!("Updated {name} — {title}")
                                } else {
                                    format!("Added {name} — {title}")
                                },
                            ));
                        } else {
                            this.status_banner = Some((true, format!("{title} — {detail}")));
                        }
                    }
                    Err((title, detail)) => {
                        this.status_banner = Some((false, format!("{title}: {detail}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// Agents signed in on each SSH computer, and signing them in there with one click: the
/// agent's own sign-in runs there and the user approves it in their browser
/// (`crate::app::orchestrator::signin`).
impl EnvironmentsSettingsPage {
    /// The onboarded agents whose sign-in Bellona can check: program name and display name.
    fn checkable_agents(cx: &App) -> Vec<(String, String)> {
        use bellona_core::settings::AgentConnectionType;
        let mut agents: Vec<(String, String)> = cx
            .global::<SettingsStore>()
            .settings
            .agents
            .values()
            .filter_map(|a| match &a.agent_type {
                AgentConnectionType::LocalCli { binary, .. } => Some(signin::binary(binary)),
                _ => None,
            })
            .filter_map(|bin| {
                onboarding_core::providers::for_binary(&bin)
                    .filter(|p| !p.status_args.is_empty())
                    .map(|p| (bin, p.name.clone()))
            })
            .collect();
        agents.sort();
        agents.dedup();
        agents
    }

    /// What `ssh` connects to for `env`, when it's an SSH computer.
    fn ssh_target(env: &EnvironmentEntry) -> Option<String> {
        match &env.kind {
            EnvironmentKind::Ssh { host, user, .. } if !host.trim().is_empty() => {
                Some(match user.trim() {
                    "" => host.trim().to_string(),
                    user => format!("{user}@{}", host.trim()),
                })
            }
            _ => None,
        }
    }

    /// Asks each agent on these SSH computers whether it's signed in there.
    fn check_sign_ins(&mut self, envs: Vec<EnvironmentEntry>, cx: &mut Context<Self>) {
        let agents = Self::checkable_agents(cx);
        let places: Vec<(Uuid, String, String)> = envs
            .iter()
            .filter_map(|e| Self::ssh_target(e).map(|t| (e.id, e.name.trim().to_string(), t)))
            .filter(|(id, _, _)| !self.checking.contains(id))
            .collect();
        if agents.is_empty() || places.is_empty() {
            return;
        }
        for (id, _, _) in &places {
            self.checking.insert(*id);
        }
        self.watch_sign_ins(cx);
        cx.spawn(async move |this, cx| {
            let ids: Vec<Uuid> = places.iter().map(|(id, _, _)| *id).collect();
            cx.background_spawn(async move {
                for (_, name, target) in &places {
                    let there = signin::reach(name, target);
                    for (bin, _) in &agents {
                        signin::check(&there, bin);
                    }
                }
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                for id in ids {
                    this.checking.remove(&id);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Signs `agent` in on `env`: its page opens in the browser, and the card follows it.
    fn sign_in(&mut self, env: &EnvironmentEntry, agent: &str, cx: &mut Context<Self>) {
        let Some(target) = Self::ssh_target(env) else {
            return;
        };
        let there = signin::reach(env.name.trim(), &target);
        if let Err(e) = signin::start(
            &there,
            agent,
            signin::Ask::default(),
            std::sync::Arc::new(|_| {}),
        ) {
            self.status_banner = Some((false, e.to_string()));
        }
        self.watch_sign_ins(cx);
        cx.notify();
    }

    /// Redraws while checks or sign-ins are under way; a sign-in started here is let go
    /// once it's done (its agent shows signed in).
    fn watch_sign_ins(&mut self, cx: &mut Context<Self>) {
        if self.watching {
            return;
        }
        self.watching = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(400))
                    .await;
                let busy = this.update(cx, |this, cx| {
                    for (machine, agent, ask, p) in signin::all() {
                        if ask.task.is_empty() && p.done == Some(Ok(())) {
                            signin::stop(&machine, &agent);
                        }
                    }
                    cx.notify();
                    let busy = !this.checking.is_empty()
                        || signin::all().iter().any(|(_, _, _, p)| p.done.is_none());
                    if !busy {
                        this.watching = false;
                    }
                    busy
                });
                if !matches!(busy, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The agents of SSH computer `env` and whether each is signed in there, with Sign in
    /// buttons, and any sign-in under way there.
    fn render_sign_ins(
        &self,
        ix: usize,
        env: &EnvironmentEntry,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use onboarding_core::model::SignIn;
        use orchestrator_ui::orchestrator_core::talk::{
            SIGN_IN_AGAIN, SIGN_IN_REOPEN, SIGN_IN_STOP, copied, sign_in_status,
        };
        Self::ssh_target(env)?;
        let agents = Self::checkable_agents(cx);
        if agents.is_empty() {
            return None;
        }
        let machine = env.name.trim().to_string();
        let checking = self.checking.contains(&env.id);
        // Status colors that read as text in every theme.
        let ok = readable(theme.success, theme.success_foreground, theme);
        let warn = readable(theme.warning, theme.warning_foreground, theme);
        let mut chips = h_flex().flex_wrap().items_center().gap(px(6.0)).child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("Agents here"),
        );
        let mut sessions = Vec::new();
        let mut signed_out = Vec::new();
        for (jx, (bin, name)) in agents.iter().enumerate() {
            let progress = signin::progress(&machine, bin);
            let (text, color) = match (&progress, signin::known(&machine, bin)) {
                (Some(p), _) if p.done.is_none() => {
                    (format!("{name} · signing in…"), theme.foreground)
                }
                _ if checking => (format!("{name} · checking…"), theme.muted_foreground),
                (_, Some(SignIn::SignedIn)) => (format!("{name} ✓ signed in"), ok),
                (_, Some(SignIn::NeedsSignIn)) => {
                    signed_out.push(bin.clone());
                    (format!("{name} · not signed in"), warn)
                }
                (_, Some(SignIn::Unknown)) => {
                    (format!("{name} · couldn't tell"), theme.muted_foreground)
                }
                (_, None) => (format!("{name} · not checked"), theme.muted_foreground),
            };
            chips = chips.child(
                div()
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(radius::PILL)
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(color)
                    .child(text),
            );
            if signin::known(&machine, bin) == Some(SignIn::NeedsSignIn)
                && progress.as_ref().is_none_or(|p| p.done.is_some())
                && !checking
            {
                let (env, bin) = (env.clone(), bin.clone());
                chips = chips.child(
                    Button::new(("env-sign-in", ix * 100 + jx))
                        .xsmall()
                        .primary()
                        .cursor_pointer()
                        .label(format!("Sign in {name}"))
                        .on_click(cx.listener(move |this, _, _, cx| this.sign_in(&env, &bin, cx))),
                );
            }
            if let Some(p) = progress {
                sessions.push((bin.clone(), p));
            }
        }
        if signed_out.len() > 1 {
            let env = env.clone();
            chips = chips.child(
                Button::new(("env-sign-in-all", ix))
                    .xsmall()
                    .outline()
                    .cursor_pointer()
                    .label("Sign in all")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        for bin in &signed_out {
                            this.sign_in(&env, bin, cx);
                        }
                    })),
            );
        }
        let mut rows = v_flex().gap(px(8.0)).pt(px(10.0)).child(chips);
        for (kx, (bin, p)) in sessions.into_iter().enumerate() {
            let (said, options) = sign_in_status(
                &bin,
                &machine,
                p.url.is_some(),
                p.code.as_deref(),
                p.paste,
                p.pasted,
                p.done
                    .as_ref()
                    .map(|d| d.as_ref().map(|_| ()).map_err(String::as_str)),
            );
            let id = ix * 100 + kx;
            let mut buttons = h_flex().gap(px(6.0)).items_center();
            for (ox, option) in options.into_iter().enumerate() {
                let (m, b, env) = (machine.clone(), bin.clone(), env.clone());
                let copy = copied(&option).map(str::to_string);
                let action: Option<Box<CardAction>> = match option.as_str() {
                    _ if copy.is_some() => Some(Box::new(move |_, cx| {
                        if let Some(code) = &copy {
                            cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                        }
                    })),
                    SIGN_IN_REOPEN => Some(Box::new(move |_, _| signin::reopen(&m, &b))),
                    SIGN_IN_STOP => Some(Box::new(move |_, _| signin::cancel(&m, &b))),
                    SIGN_IN_AGAIN => Some(Box::new(move |this, cx| this.sign_in(&env, &b, cx))),
                    // Running a worker here or cancelling its task are the Inbox's.
                    _ => None,
                };
                if let Some(action) = action {
                    buttons = buttons.child(
                        Button::new(("env-sign-in-option", id * 10 + ox))
                            .xsmall()
                            .outline()
                            .cursor_pointer()
                            .label(option)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                action(this, cx);
                                cx.notify();
                            })),
                    );
                }
            }
            if p.done.as_ref().is_some_and(Result::is_err) {
                let (m, b) = (machine.clone(), bin.clone());
                buttons = buttons.child(
                    Button::new(("env-sign-in-dismiss", id))
                        .xsmall()
                        .ghost()
                        .cursor_pointer()
                        .label("Dismiss")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            signin::stop(&m, &b);
                            cx.notify();
                        })),
                );
            }
            let paste = p.paste && !p.pasted && p.done.is_none();
            let (m, b) = (machine.clone(), bin.clone());
            rows = rows.child(
                v_flex()
                    .gap(px(8.0))
                    .p(px(10.0))
                    .rounded(radius::CONTROL)
                    .bg(theme.secondary)
                    .child(div().text_sm().child(said.replace('`', "")))
                    .when(paste, |col| {
                        col.child(
                            h_flex()
                                .gap(px(6.0))
                                .child(div().flex_1().child(Input::new(&self.code_input).xsmall()))
                                .child(
                                    Button::new(("env-sign-in-send", id))
                                        .xsmall()
                                        .primary()
                                        .cursor_pointer()
                                        .label("Send")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let code = this.code_input.read(cx).value().to_string();
                                            match signin::paste(&m, &b, &code) {
                                                Ok(()) => {
                                                    this.code_input.update(cx, |input, cx| {
                                                        input.set_value("", window, cx)
                                                    })
                                                }
                                                Err(e) => {
                                                    this.status_banner =
                                                        Some((false, e.to_string()))
                                                }
                                            }
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .child(buttons),
            );
        }
        Some(rows.into_any_element())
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
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Environments"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("Your local PC is onboarded by default. Import existing ~/.ssh/config hosts, add custom SSH remotes, or connect Claude / Codex Cloud agent environments."),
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
                                                Button::new(("env-test-card", ix))
                                                    .xsmall()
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
                                                    Button::new(("env-edit-card", ix))
                                                        .xsmall()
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
                                                Button::new(("env-default", ix))
                                                    .xsmall()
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
                                                Button::new("env-tab-ssh")
                                                    .xsmall()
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
                                                Button::new("env-tab-cloud")
                                                    .xsmall()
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
                                                Button::new(("cloud-prov", ix))
                                                    .xsmall()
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
                                            Button::new("env-cancel-edit")
                                                .small()
                                                .ghost()
                                                .cursor_pointer()
                                                .label("Cancel")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.reset_form(window, cx);
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new("env-test")
                                            .small()
                                            .outline()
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
                                        Button::new("env-save")
                                            .small()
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

impl EnvironmentsSettingsPage {
    fn render_icon_picker(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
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
                                    .small()
                                    .outline()
                                    .cursor_pointer()
                                    .icon(icon_for_key(&current_icon))
                                    .label(icon_label_for_key(&current_icon))
                                    .dropdown_caret(true),
                            )
                            .content(move |_, _window, cx| {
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
                                                .px(px(8.0))
                                                .py(px(6.0))
                                                .rounded(radius::CONTROL)
                                                .selected(checked)
                                                .cursor_pointer()
                                                .on_click(move |_, window, cx| {
                                                    st.update(cx, |s, cx| s.dismiss(window, cx));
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
                                                                        .text_color(t.foreground),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .text_color(t.foreground)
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
                            }),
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
                                    .small()
                                    .outline()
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
                            .content(move |_, _window, cx| {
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
                                                .px(px(8.0))
                                                .py(px(6.0))
                                                .rounded(radius::CONTROL)
                                                .selected(checked)
                                                .cursor_pointer()
                                                .on_click(move |_, window, cx| {
                                                    st.update(cx, |s, cx| s.dismiss(window, cx));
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
                                                                        .text_xs()
                                                                        .text_color(t.foreground)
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
                            }),
                    )
            })
    }

    fn render_ssh_presets(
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
                                    .small()
                                    .outline()
                                    .cursor_pointer()
                                    .icon(IconName::Server)
                                    .label(trigger_label)
                                    .dropdown_caret(true),
                            )
                            .content(move |_, _window, cx| {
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
                                                        || preset.host_name.as_deref().is_some_and(
                                                            |hn| host.eq_ignore_ascii_case(hn),
                                                        )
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
                                            preset.host_name.as_deref().unwrap_or(&preset.alias),
                                            preset
                                                .port
                                                .map(|p| format!(":{p}"))
                                                .unwrap_or_default()
                                        );
                                        let w = weak.clone();
                                        let st = pop_state.clone();
                                        let preset_clone = preset.clone();
                                        let checked = selected.as_deref() == Some(&preset.alias);
                                        ListItem::new(("ssh-preset-opt", ix))
                                            .w_full()
                                            .px(px(8.0))
                                            .py(px(6.0))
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
                                                                            .text_xs()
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
                                                                            .text_xs()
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
                                                                        .text_xs()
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
                            }),
                    )
                    .child(
                        Button::new("ssh-rescan")
                            .small()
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
        .child(Input::new(state))
}
