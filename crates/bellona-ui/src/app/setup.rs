//! The setup flow (`Route::Setup`) inside the shell, and what its screens and the
//! Agents/Projects settings pages ask the app to do.

use std::path::Path;

use gpui_kit::{AppContext, BorrowAppContext, Context, Entity, Window};
use onboarding_ui::host::SetupEvent;
use onboarding_ui::setup::{Screen, SetupView};

use super::App;
use crate::router::{Route, Router, SettingRoutes};
use crate::settings::SettingsStore;
use crate::setup_route::{SetupStart, open_setup, take_pending};

impl App {
    /// The setup view, created on first use, showing any screen asked for since.
    pub(crate) fn ensure_setup(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SetupView> {
        let view = match &self.setup {
            Some(view) => view.clone(),
            None => {
                let view = cx.new(|cx| SetupView::new(window, cx));
                cx.subscribe_in(&view, window, |this, _, event: &SetupEvent, window, cx| {
                    this.on_setup_event(event, window, cx)
                })
                .detach();
                self.setup = Some(view.clone());
                view
            }
        };
        if let Some(start) = take_pending(cx) {
            view.update(cx, |v, cx| match start {
                SetupStart::Resume => v.refresh(cx),
                SetupStart::Agents { manual } => {
                    let screen = if manual {
                        Screen::AgentManual
                    } else {
                        Screen::Agents
                    };
                    v.refresh(cx);
                    v.show(screen, window, cx);
                }
                SetupStart::NewProject => v.new_project(window, cx),
                SetupStart::EditProject { id, path, step } => {
                    v.edit_project(&id, path, step, window, cx)
                }
                SetupStart::SplitDomain { id, path, domain } => {
                    v.split_domain(&id, path, &domain, window, cx)
                }
            });
        }
        view
    }

    /// What setup, Settings › Agents and Settings › Projects ask for.
    pub(crate) fn on_setup_event(
        &mut self,
        event: &SetupEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SetupEvent::OpenTerminal { cwd, command } => {
                let cwd = cwd
                    .clone()
                    .or_else(|| std::env::var_os("HOME").map(Into::into))
                    .unwrap_or_else(|| "/".into());
                let view = self.open_terminal_task_tab(cwd, window, cx);
                if let Some(command) = command.clone() {
                    // Typed, not run: the user presses Return. Wait for the shell to
                    // start: typing into a shell still loading its config can be lost.
                    let view = view.downgrade();
                    cx.spawn(async move |_, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(700))
                            .await;
                        let _ = view.update(cx, |v, cx| v.send_text(&command, cx));
                    })
                    .detach();
                }
            }
            SetupEvent::OpenLog { title, cwd, lines } => {
                self.terminal_open = true;
                self.terminal_anim = 1.0;
                self.terminal_anim_task = None;
                self.terminal_reset_on_close = false;
                let cwd = cwd.clone().unwrap_or_else(|| self.active_cwd(cx));
                let panel = self.ensure_terminal_panel(window, cx);
                let view = panel.update(cx, |p, cx| {
                    p.open_log_tab(title.clone(), Some(cwd), window, cx)
                });
                view.update(cx, |v, cx| {
                    // A reused tab starts over: clear the screen and its scrollback.
                    v.append_log("\x1b[3J\x1b[2J\x1b[H", cx);
                    for line in lines {
                        v.append_log(line, cx);
                    }
                });
                self.setup_log = Some(view);
                cx.notify();
            }
            SetupEvent::LogLine(line) => {
                if let Some(view) = &self.setup_log {
                    view.update(cx, |v, cx| v.append_log(line, cx));
                }
            }
            SetupEvent::OpenCommandCenter { path, first_task } => {
                self.activate_project_at(path, cx);
                cx.update_global::<Router, _>(|r, _| r.push(Route::Orchestrator));
                let view = self.ensure_command_center(window, cx);
                if *first_task {
                    view.update(cx, |cc, cx| cc.focus_composer(window, cx));
                }
            }
            SetupEvent::OpenIde { path } => {
                self.activate_project_at(path, cx);
                cx.update_global::<Router, _>(|r, _| r.push(Route::Ide));
            }
            SetupEvent::OpenEnvironments => cx.update_global::<Router, _>(|r, _| {
                r.push(Route::Settings(SettingRoutes::Environments))
            }),
            SetupEvent::Quit => {
                // Back to where the user was, or the chat.
                cx.update_global::<Router, _>(|r, _| {
                    if r.back().is_none() || r.active_route() == Route::Setup {
                        r.replace(Route::Chats);
                    }
                });
            }
            SetupEvent::AgentsChanged | SetupEvent::ProjectsChanged => {
                let settings = self.settings_view.clone();
                settings.update(cx, |s, cx| {
                    s.agents.update(cx, |p, cx| p.refresh(cx));
                    s.projects.update(cx, |p, cx| p.refresh(cx));
                });
                if let Some(setup) = self.setup.clone() {
                    setup.update(cx, |v, cx| v.refresh(cx));
                }
                cx.notify();
            }
            SetupEvent::AddAgent { manual } => {
                open_setup(SetupStart::Agents { manual: *manual }, cx)
            }
            SetupEvent::AddProject => open_setup(SetupStart::NewProject, cx),
            SetupEvent::EditProject { id, step } => {
                let path = uuid::Uuid::parse_str(id)
                    .ok()
                    .and_then(|u| {
                        cx.global::<SettingsStore>()
                            .settings
                            .projects
                            .iter()
                            .find(|p| p.id == u)
                            .and_then(|p| p.project_locations.first().cloned())
                    })
                    .unwrap_or_default();
                open_setup(
                    SetupStart::EditProject {
                        id: id.clone(),
                        path,
                        step: *step,
                    },
                    cx,
                );
            }
        }
    }

    /// Saves the route on display, so the next launch opens on it (setup excepted).
    pub(crate) fn remember_last_route(cx: &mut Context<Self>) {
        cx.observe_global::<Router>(|_, cx| {
            let route = cx.global::<Router>().active_route();
            if route == Route::Setup {
                return;
            }
            let path = route.to_path();
            cx.update_global::<SettingsStore, _>(|store, _| {
                if store.settings.last_active_tab != path {
                    store.update(|s| s.last_active_tab = path.to_string());
                }
            });
        })
        .detach();
    }

    /// Makes the onboarded project at `path` the active one (the top bar's pick).
    fn activate_project_at(&mut self, path: &Path, cx: &mut Context<Self>) {
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let want = canon(path);
        let id = cx
            .global::<SettingsStore>()
            .settings
            .projects
            .iter()
            .find(|p| p.project_locations.iter().any(|l| canon(l) == want))
            .map(|p| p.id);
        if let Some(id) = id {
            cx.update_global::<SettingsStore, _>(|store, _| {
                if store.settings.active_project != Some(id) {
                    store.update(|s| s.active_project = Some(id));
                }
            });
        }
    }
}
