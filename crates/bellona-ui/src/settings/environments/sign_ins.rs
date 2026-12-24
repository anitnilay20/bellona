//! Which agents are signed in on a remote environment. Bellona only checks; the
//! user signs in themselves.

use super::*;
use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;

/// Agents signed in on each SSH computer, and signing them in there with one click: the
/// agent's own sign-in runs there and the user approves it in their browser
/// (`crate::app::orchestrator::signin`).
impl EnvironmentsSettingsPage {
    /// The onboarded agents whose sign-in Bellona can check: program name and display name.
    pub(super) fn checkable_agents(cx: &App) -> Vec<(String, String)> {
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
    pub(super) fn ssh_target(env: &EnvironmentEntry) -> Option<String> {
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
    pub(super) fn check_sign_ins(&mut self, envs: Vec<EnvironmentEntry>, cx: &mut Context<Self>) {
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
    pub(super) fn sign_in(&mut self, env: &EnvironmentEntry, agent: &str, cx: &mut Context<Self>) {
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
    pub(super) fn watch_sign_ins(&mut self, cx: &mut Context<Self>) {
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
    pub(super) fn render_sign_ins(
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
                        .sm()
                        .strong()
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
                    .sm()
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
                            .sm()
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
                        .sm()
                        .quiet()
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
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&self.code_input).field_sm().small()),
                                )
                                .child(
                                    Button::new(("env-sign-in-send", id))
                                        .sm()
                                        .strong()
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
