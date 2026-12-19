mod ui;

use std::path::PathBuf;
use std::time::Duration;
use uuid::Uuid;

use bellona_core::{
    AutomationSchedule, ProjectAutomationsFile, ScheduleSpec, execute_automation_sync,
    is_schedule_due, now_epoch_secs,
};
use gpui_kit::component::input::InputState;
use gpui_kit::*;

use crate::settings::SettingsStore;

pub const AUTOMATION_PROVIDERS: &[(&str, &str)] = &[
    ("anthropic", "Claude Code"),
    ("openai", "Codex CLI"),
    ("antigravity", "Antigravity CLI"),
    ("coderabbit", "CodeRabbit CLI"),
    ("shell", "Shell Command (sh -c)"),
];

pub struct AutomationsSettingsPage {
    pub(crate) file: ProjectAutomationsFile,
    pub(crate) name_input: Entity<InputState>,
    pub(crate) domain_input: Entity<InputState>,
    pub(crate) cron_input: Entity<InputState>,
    pub(crate) prompt_input: Entity<InputState>,
    pub(crate) selected_provider: String,
    pub(crate) one_shot: bool,
    pub(crate) is_shell: bool,
    pub(crate) running_id: Option<Uuid>,
    pub(crate) expanded_run: Option<Uuid>,
    pub(crate) status_banner: Option<(bool, String)>,
}

impl AutomationsSettingsPage {
    pub fn new(window: &mut Window, cx: &mut App) -> Entity<Self> {
        let mk = |window: &mut Window, cx: &mut App, ph: &str, val: &str| {
            let ph = ph.to_string();
            let val = val.to_string();
            cx.new(|cx| {
                let mut st = InputState::new(window, cx).placeholder(ph);
                if !val.is_empty() {
                    st.set_value(val, window, cx);
                }
                st
            })
        };
        let name_input = mk(window, cx, "e.g. Nightly Test Sweep", "");
        let domain_input = mk(window, cx, "e.g. core", "workspace");
        let cron_input = mk(window, cx, "5-field cron (e.g. 0 2 * * *)", "0 2 * * *");
        let prompt_input = mk(
            window,
            cx,
            "Agent prompt or shell command (e.g. cargo test --workspace)",
            "",
        );

        cx.new(|cx| {
            let repo = active_project_root(cx);
            let file = repo
                .as_deref()
                .map(ProjectAutomationsFile::load)
                .unwrap_or_default();

            // Background cron/one-shot ticker checking due schedules every 30s
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_secs(30))
                        .await;
                    let due_info: Option<(PathBuf, Uuid)> = this
                        .read_with(cx, |page: &AutomationsSettingsPage, cx| {
                            if page.running_id.is_some() {
                                return None;
                            }
                            let root = active_project_root(cx)?;
                            let now = now_epoch_secs();
                            let due = page
                                .file
                                .schedules
                                .iter()
                                .find(|s| is_schedule_due(s, now))?;
                            Some((root, due.id))
                        })
                        .ok()
                        .flatten();

                    if let Some((root, sched_id)) = due_info {
                        let _ = this.update(cx, |p, cx| {
                            p.running_id = Some(sched_id);
                            cx.notify();
                        });
                        let _ = cx
                            .background_spawn(
                                async move { execute_automation_sync(&root, sched_id) },
                            )
                            .await;
                        let alive = this
                            .update(cx, |p, cx| {
                                p.running_id = None;
                                p.reload(cx);
                            })
                            .is_ok();
                        if !alive {
                            break;
                        }
                    }
                }
            })
            .detach();

            Self {
                file,
                name_input,
                domain_input,
                cron_input,
                prompt_input,
                selected_provider: "anthropic".into(),
                one_shot: false,
                is_shell: false,
                running_id: None,
                expanded_run: None,
                status_banner: None,
            }
        })
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if let Some(root) = active_project_root(cx) {
            self.file = ProjectAutomationsFile::load(&root);
        }
        cx.notify();
    }

    pub(crate) fn add_schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = active_project_root(cx) else {
            self.status_banner = Some((false, "Select or onboard a project first.".into()));
            cx.notify();
            return;
        };
        let name = self.name_input.read(cx).value().trim().to_string();
        let prompt = self.prompt_input.read(cx).value().trim().to_string();
        let expr = self.cron_input.read(cx).value().trim().to_string();
        let domain = {
            let d = self.domain_input.read(cx).value().trim().to_string();
            if d.is_empty() { "workspace".into() } else { d }
        };
        if name.is_empty() || prompt.is_empty() {
            self.status_banner = Some((false, "Name and task prompt/command are required.".into()));
            cx.notify();
            return;
        }
        let schedule = if self.one_shot {
            let offset_secs = expr.parse::<u64>().unwrap_or(60);
            ScheduleSpec::OneShot {
                run_at_epoch_secs: now_epoch_secs().saturating_add(offset_secs),
            }
        } else {
            if expr.split_whitespace().count() != 5 {
                self.status_banner = Some((
                    false,
                    "Cron schedule must be a 5-field expression (e.g. `0 2 * * *`).".into(),
                ));
                cx.notify();
                return;
            }
            ScheduleSpec::Cron { expression: expr }
        };

        let is_shell = self.is_shell || self.selected_provider == "shell";
        self.file.schedules.push(AutomationSchedule {
            id: Uuid::new_v4(),
            name: name.clone(),
            domain,
            provider: self.selected_provider.clone(),
            prompt_or_command: prompt,
            is_shell_command: is_shell,
            schedule,
            enabled: true,
            last_run_epoch: None,
            last_status: None,
        });
        match self.file.save(&root) {
            Ok(()) => {
                self.name_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.prompt_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.status_banner = Some((true, format!("Saved schedule `{name}`")));
            }
            Err(e) => {
                self.status_banner = Some((false, format!("Failed to save schedule: {e}")));
            }
        }
        cx.notify();
    }

    pub(crate) fn run_now(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(root) = active_project_root(cx) else {
            return;
        };
        if self.running_id.is_some() {
            return;
        }
        self.running_id = Some(id);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { execute_automation_sync(&root, id) })
                .await;
            let _ = this.update(cx, |page, cx| {
                page.running_id = None;
                match res {
                    Ok(rec) => {
                        page.status_banner = Some((
                            rec.status == "succeeded",
                            format!("Run `{}` finished: {}", rec.automation_name, rec.status),
                        ));
                    }
                    Err(e) => {
                        page.status_banner = Some((false, format!("Automation failed: {e}")));
                    }
                }
                page.reload(cx);
            });
        })
        .detach();
    }
}

pub(crate) fn active_project_root(cx: &App) -> Option<PathBuf> {
    let s = &cx.global::<SettingsStore>().settings;
    let active = s.active_project?;
    s.projects
        .iter()
        .find(|p| p.id == active)
        .and_then(|p| p.project_locations.first().cloned())
        .or_else(|| std::env::current_dir().ok())
}
