//! The add/edit form: SSH presets, loading an environment to edit, building the
//! entry and testing the connection.

use super::*;

impl EnvironmentsSettingsPage {
    pub(super) fn refresh_ssh_presets(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn apply_ssh_preset(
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

    pub(super) fn load_for_edit(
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

    pub(super) fn reset_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn build_entry(&self, cx: &App) -> EnvironmentEntry {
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

    pub(super) fn run_connection_test(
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
