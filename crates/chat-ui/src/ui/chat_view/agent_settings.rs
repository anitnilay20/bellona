//! The chat's working folder, permission mode, model and effort, and restarting the
//! agent when they change.

use super::*;

impl ChatView {
    /// Opens the chat on another folder (a new conversation).
    pub fn set_cwd(&mut self, cwd: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.environment.is_local() {
            self.local_cwd = cwd.clone();
        }
        self.add_dirs.clear();
        self.cwd = cwd;
        self.sessions.clear();
        self.refresh_sessions(cx);
        self.new_chat(window, cx);
    }

    /// A new chat starts in the settings' mode and effort, when they're set and the agent
    /// (and model) has them.
    pub(super) fn apply_defaults(&mut self, cx: &mut Context<Self>) {
        let settings = ChatSettings::get(cx);
        let capabilities = self.capabilities();
        if capabilities.permission_modes
            && let Some(mode) = &settings.permission_mode
        {
            self.mode = mode.clone();
        }
        if capabilities.effort
            && let Some(effort) = &settings.effort
            && self.model_has_effort(effort)
        {
            self.effort = Some(effort.clone());
        }
    }

    /// Whether the current model takes this effort level (true when unknown).
    pub(super) fn model_has_effort(&self, effort: &str) -> bool {
        let model = self.model.as_deref().unwrap_or("default");
        self.models
            .iter()
            .find(|m| m.value == model)
            .is_none_or(|m| m.efforts.iter().any(|e| e == effort))
    }

    /// The settings changed: notifications follow at once; a changed start mode or effort
    /// applies to this chat now if nothing has been said yet, else from the next new chat.
    pub(super) fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let settings = ChatSettings::get(cx).clone();
        self.notifications = self.host_notifications && settings.notifications;
        let defaults = (settings.permission_mode, settings.effort);
        if defaults == self.defaults {
            cx.notify();
            return;
        }
        let (mode_changed, effort_changed) =
            (defaults.0 != self.defaults.0, defaults.1 != self.defaults.1);
        self.defaults = defaults.clone();
        if self.transcript.entries().is_empty() {
            if mode_changed {
                self.set_mode(defaults.0.as_deref().unwrap_or("default"), cx);
            }
            if effort_changed {
                let effort = defaults.1.filter(|e| self.model_has_effort(e));
                self.set_effort(effort, cx);
            }
        }
        cx.notify();
    }

    pub fn set_mode(&mut self, mode: &str, cx: &mut Context<Self>) {
        if !self.capabilities().permission_modes {
            return;
        }
        self.mode = mode.to_string();
        if let Some(process) = &self.process {
            drop(process.set_permission_mode(mode));
        }
        cx.notify();
    }

    pub fn cycle_mode(&mut self, cx: &mut Context<Self>) {
        if !self.capabilities().permission_modes {
            return;
        }
        let current = self.current_mode();
        let next = MODES
            .iter()
            .position(|m| *m == current)
            .map_or(0, |i| (i + 1) % MODES.len());
        self.set_mode(MODES[next], cx);
    }

    /// The permission mode in effect.
    pub fn current_mode(&self) -> String {
        let reported = &self.transcript.info().permission_mode;
        if reported.is_empty() {
            self.mode.clone()
        } else {
            reported.clone()
        }
    }

    pub fn set_model(&mut self, model: &str, cx: &mut Context<Self>) {
        if !self.capabilities().models {
            return;
        }
        self.model = Some(model.to_string());
        if let Some(process) = &self.process {
            drop(process.set_model(model));
        }
        // Effort levels differ between models.
        if let Some(effort) = &self.effort
            && let Some(m) = self.models.iter().find(|m| m.value == model)
            && !m.efforts.contains(effort)
        {
            self.effort = None;
        }
        cx.notify();
    }

    /// Effort is a start-up flag: the process restarts (continuing the session) when idle.
    pub fn set_effort(&mut self, effort: Option<String>, cx: &mut Context<Self>) {
        if !self.capabilities().effort {
            return;
        }
        if self.effort == effort {
            return;
        }
        self.effort = effort;
        self.restart_when_idle(cx);
        cx.notify();
    }

    /// Restarts the process (continuing the conversation) for new start-up flags: now
    /// when idle, else when the turn ends.
    pub(super) fn restart_when_idle(&mut self, cx: &mut Context<Self>) {
        if self.transcript.is_busy() {
            self.restart_pending = true;
        } else if self.process.is_some() || self.starting {
            self.restart(cx);
        }
    }

    pub(super) fn restart(&mut self, cx: &mut Context<Self>) {
        let resume = self.session_id.clone().filter(|_| {
            self.transcript
                .entries()
                .iter()
                .any(|e| matches!(e, Entry::User { .. }))
        });
        self.start(resume, cx);
    }

    pub(crate) fn current_model(&self) -> Option<&ModelChoice> {
        let chosen = self.model.as_deref().unwrap_or("default");
        self.models
            .iter()
            .find(|m| m.value == chosen)
            .or_else(|| {
                let running = &self.transcript.info().init.model;
                self.models
                    .iter()
                    .find(|m| m.resolved.as_deref() == Some(running.as_str()))
            })
            .or_else(|| self.models.first())
    }
}
