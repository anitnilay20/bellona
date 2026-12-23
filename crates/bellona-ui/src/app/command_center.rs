//! The Command Center on the Orchestrator route: the store and runtime over the onboarded
//! projects (`orchestrator.rs`), the view, its events, and reloads from disk.

use std::sync::Arc;
use std::time::Duration;

use bellona_core::settings::{AgentConnectionType, BellonaSettings};
use gpui_kit::{App as GpuiApp, AppContext, BorrowAppContext, Context, Entity, Window};
use orchestrator_ui::{Clock, CommandCenter, CommandCenterEvent, Store, store};

use super::orchestrator::{self, AccountRef, CoreRuntime, ProjectRef};
use crate::router::{Route, Router, SettingRoutes};
use crate::settings::SettingsStore;

/// How often the Command Center rereads the projects' state stores while it's showing.
const RELOAD_EVERY: Duration = Duration::from_secs(10);
/// How often unrouted tasks are checked against the "pick a coordinator for me" wait.
const ROUTE_CHECK_EVERY: Duration = Duration::from_secs(30);

/// The onboarded projects and agents, as the adapter needs them.
/// Tells the Command Center's input which agents the user onboarded, each with the models
/// the chat box offers for it.
fn set_agent_choices(cx: &mut gpui_kit::App) {
    let settings = &cx.global::<SettingsStore>().settings;
    let (_, accounts) = refs(settings);
    let mut choices: Vec<orchestrator_ui::AgentChoice> = Vec::new();
    for account in accounts {
        if choices.iter().any(|c| c.id == account.agent) {
            continue;
        }
        let Ok(options) = account.run else { continue };
        let models = chat_ui::default_models_for(&options)
            .into_iter()
            .map(|m| orchestrator_ui::ModelChoice {
                value: m.value,
                name: m.display_name,
                description: m.description,
                efforts: m.efforts,
            })
            .collect();
        choices.push(orchestrator_ui::AgentChoice {
            id: account.agent,
            name: account.label,
            models,
        });
    }
    orchestrator_ui::set_agent_choices(choices, cx);
}

fn refs(settings: &BellonaSettings) -> (Vec<ProjectRef>, Vec<AccountRef>) {
    let agent_of = |id: &uuid::Uuid| {
        settings.agents.get(id).map(|a| match &a.agent_type {
            AgentConnectionType::LocalCli { binary, .. } => orchestrator::agent_id(binary),
            _ => orchestrator::agent_id(&a.name),
        })
    };
    let mut accounts: Vec<AccountRef> = settings
        .agents
        .values()
        .filter_map(|a| {
            Some(AccountRef {
                id: a.id.to_string(),
                agent: agent_of(&a.id)?,
                label: a.name.clone(),
                run: super::agents::chat_options(a),
            })
        })
        .collect();
    accounts.sort_by(|a, b| a.label.cmp(&b.label));
    // Readable project ids: the Command Center shows them in asker paths.
    let mut taken: Vec<String> = Vec::new();
    let mut slug = |name: &str| {
        let base: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .to_string();
        let base = if base.is_empty() {
            "project".to_string()
        } else {
            base
        };
        let mut id = base.clone();
        let mut n = 2;
        while taken.contains(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        taken.push(id.clone());
        id
    };
    let projects = settings
        .projects
        .iter()
        .filter_map(|p| {
            p.project_locations.first()?;
            Some(ProjectRef {
                id: slug(&p.name),
                name: p.name.clone(),
                root: p.project_locations.first()?.clone(),
                saved_domains: bellona_core::settings::load_project_domains(p.id)
                    .unwrap_or_default(),
                account: p
                    .default_agent
                    .or_else(|| p.available_agents.first().copied())
                    .and_then(|id| Some((id.to_string(), agent_of(&id)?))),
                settings_id: Some(p.id),
                personal: p.orchestrator.clone(),
            })
        })
        .collect();
    (projects, accounts)
}

/// Saves the user's own parts of Rules-editor changes in their settings.
fn save_personal_rules(
    events: &[orchestrator_ui::orchestrator_core::runtime::Event],
    cx: &mut GpuiApp,
) {
    use orchestrator_ui::orchestrator_core::runtime::Event;
    let edits: Vec<&Event> = events
        .iter()
        .filter(|e| matches!(e, Event::RulesChanged { .. } | Event::PolicyChanged(_)))
        .collect();
    if edits.is_empty() {
        return;
    }
    let (projects, _) = refs(&cx.global::<SettingsStore>().settings);
    cx.update_global::<SettingsStore, _>(|store, _| {
        store.update(|s| {
            for event in &edits {
                let project = match event {
                    Event::RulesChanged { project, .. } => project.as_str(),
                    Event::PolicyChanged(p) => p.project.as_str(),
                    _ => continue,
                };
                let Some(id) = projects
                    .iter()
                    .find(|p| p.id == project)
                    .and_then(|p| p.settings_id)
                else {
                    continue;
                };
                if let Some(p) = s.projects.iter_mut().find(|p| p.id == id) {
                    orchestrator::apply_personal(&mut p.orchestrator, event);
                }
            }
        })
    });
}

/// The Command Center id of the project picked in the top bar.
pub(crate) fn active_project_slug(cx: &GpuiApp) -> Option<String> {
    let settings = &cx.global::<SettingsStore>().settings;
    let active = settings.active_project?;
    refs(settings)
        .0
        .into_iter()
        .find(|p| p.settings_id == Some(active))
        .map(|p| p.id)
}

impl super::App {
    /// Installs the store with Bellona's runtime, once. Done at start so the unified MCP
    /// server and the Command Center share each project's engine (and its event bus).
    pub(crate) fn ensure_core_runtime(&mut self, cx: &mut Context<Self>) -> Arc<CoreRuntime> {
        if let Some(runtime) = &self.core_runtime {
            return runtime.clone();
        }
        let (projects, accounts) = refs(&cx.global::<SettingsStore>().settings);
        let unonboarded = orchestrator::unonboarded(&projects);
        let (snapshot, index) =
            orchestrator::load(&projects, &accounts, unonboarded, Clock::System.now());
        let store = Store::new(snapshot, Clock::System);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let runtime = Arc::new(CoreRuntime::new(
            store.shared(),
            index,
            tx,
            super::mcp::runtime(),
        ));
        runtime.keep_handle();
        // Workers get the browser too, with the built-in browser skill's guide unless the
        // user turned that skill off.
        let browser = browser_ui::agent_dispatch(cx);
        let guide_off = cx
            .global::<crate::settings::SettingsStore>()
            .settings
            .disabled_skills
            .iter()
            .any(|d| d.eq_ignore_ascii_case("browser"));
        store::install(store.with_runtime(runtime.clone()), cx);
        runtime.set_worker_tools(orchestrator::WorkerTools {
            browser_guide: (browser.is_some() && !guide_off).then(|| {
                bellona_core::skills::browser_mcp_instructions(
                    &bellona_core::skills::builtin_skill_path("browser"),
                )
            }),
            browser,
            // Setup coordinators' workers change Bellona's setup with them.
            orchestrator: orchestrator_ui::agent::dispatch(cx),
        });
        self.core_runtime = Some(runtime.clone());
        // Where workers can run, kept up to date with the Environments settings.
        runtime.set_environments(&cx.global::<SettingsStore>().settings);
        // Every project has a coordinator for Bellona's own setup.
        runtime.keep_setup_coordinators();
        // Machines the user agreed to add (a setup worker asked): saved to settings here,
        // where the settings live.
        let (env_tx, mut env_rx) = tokio::sync::mpsc::unbounded_channel();
        runtime.set_environment_sink(env_tx);
        cx.spawn(async move |_, cx| {
            while let Some(entry) = env_rx.recv().await {
                cx.update(|cx| {
                    cx.update_global::<SettingsStore, _>(|store, _| {
                        store.update(|s| s.environments.push(entry));
                    });
                });
            }
        })
        .detach();
        set_agent_choices(cx);
        cx.observe_global::<SettingsStore>(|this, cx| {
            if let Some(runtime) = &this.core_runtime {
                runtime.set_environments(&cx.global::<SettingsStore>().settings);
            }
            set_agent_choices(cx);
        })
        .detach();

        // Events that arrive later: the engines' buses and the merge gate.
        cx.spawn(async move |_, cx| {
            while let Some(events) = rx.recv().await {
                cx.update(|cx| {
                    save_personal_rules(&events, cx);
                    store::apply(events, cx)
                });
            }
        })
        .detach();
        // Tasks nobody routed in time go to the orchestrator's best guess (checked in the
        // Inbox), whatever the window shows.
        let overdue = runtime.clone();
        cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor().timer(ROUTE_CHECK_EVERY).await;
                let after = cx.update(|cx| {
                    orchestrator_ui::settings::OrchestratorSettings::get(cx).auto_route_after_min
                });
                let after = (after > 0).then(|| i64::from(after) * 60);
                overdue.route_overdue(Clock::System.now(), after);
            }
        })
        .detach();
        // Workers also write straight to the state stores: reread them while showing.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RELOAD_EVERY).await;
                let alive = this.update(cx, |this, cx| {
                    let showing = cx.global::<Router>().active_route() == Route::Orchestrator;
                    if showing {
                        this.reload_command_center(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        runtime
    }

    /// Rereads every project's state from disk, keeping what only the Command Center
    /// knows (snoozes, pauses, answers).
    pub(crate) fn reload_command_center(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = self.core_runtime.clone() else {
            return;
        };
        let (projects, accounts) = refs(&cx.global::<SettingsStore>().settings);
        cx.spawn(async move |_, cx| {
            let loaded = cx
                .background_spawn(async move {
                    let unonboarded = orchestrator::unonboarded(&projects);
                    orchestrator::load(&projects, &accounts, unonboarded, Clock::System.now())
                })
                .await;
            let (mut next, index) = loaded;
            cx.update(|cx| {
                if let Some(prev) = Store::global(cx).map(|s| s.read().clone()) {
                    orchestrator::carry_over(&prev, &mut next);
                }
                runtime.set_index(index);
                store::set_snapshot(next, cx);
                // A project onboarded since gets its Bellona coordinator too.
                runtime.keep_setup_coordinators();
            });
        })
        .detach();
    }

    /// The chat's agent reported its usage window: the Command Center's account for that
    /// agent shows it, with a `limit` item when it's nearly used up.
    pub(crate) fn record_usage(&mut self, reading: &serde_json::Value) {
        let (Some(runtime), Some(agent)) = (&self.core_runtime, &self.chat_agent) else {
            return;
        };
        runtime.record_usage(&agent.id.to_string(), reading);
    }

    /// Shows the Command Center's home screen (the rail logo, clicked again).
    pub(crate) fn command_center_home(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.command_center.clone() {
            view.update(cx, |cc, cx| cc.navigate(orchestrator_ui::Screen::Home, cx));
        }
        cx.notify();
    }

    /// ⌘⇧I when no view handles it (nothing focused yet, for example).
    pub(crate) fn handle_inbox_globally(window: &mut Window, cx: &mut Context<Self>) {
        let app = cx.entity().downgrade();
        let win = window.window_handle();
        GpuiApp::on_action(cx, move |_: &orchestrator_ui::actions::OpenInbox, cx| {
            let app = app.clone();
            let _ = win.update(cx, move |_, window, cx| {
                let _ = app.update(cx, |this, cx| this.open_inbox(window, cx));
            });
        });
    }

    /// Shows the Command Center's inbox (⌘⇧I anywhere in the app).
    pub(crate) fn open_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.update_global::<Router, _>(|r, _| r.push(Route::Orchestrator));
        let view = self.ensure_command_center(window, cx);
        view.update(cx, |cc, cx| cc.open_inbox_page(cx));
        cx.notify();
    }

    /// The Command Center (the Orchestrator route), created on first use.
    pub(crate) fn ensure_command_center(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<CommandCenter> {
        if let Some(view) = &self.command_center {
            return view.clone();
        }
        self.ensure_core_runtime(cx);
        let view = orchestrator_ui::command_center(window, cx);
        // Pasted images go with Bellona's data, where workers can read them later.
        if let Some(root) = bellona_core::config_dir::config_root() {
            view.update(cx, |cc, _| cc.set_attachments_dir(root.join("attachments")));
        }
        cx.subscribe_in(
            &view,
            window,
            |this, view, event: &CommandCenterEvent, window, cx| match event {
                CommandCenterEvent::OpenSettings => orchestrator_ui::open_settings_window(cx),
                // The worker's screen shows its chat.
                CommandCenterEvent::OpenWorkerChat {
                    coordinator,
                    worker,
                } => this.open_worker_chat(view, coordinator, worker, window, cx),
                CommandCenterEvent::NeedsCountChanged(count) => {
                    this.needs_count = *count;
                    // The Dock badge is the open waiting-item count.
                    let label = (*count > 0).then(|| count.to_string());
                    chat_ui::chat_core::notify::set_badge(label.as_deref());
                    cx.notify();
                }
                CommandCenterEvent::Navigated(_) => cx.notify(),
                CommandCenterEvent::OpenRules => cx.update_global::<Router, _>(|r, _| {
                    r.push(Route::Settings(SettingRoutes::Rules))
                }),
                CommandCenterEvent::OpenProjectOnboarding => {
                    crate::setup_route::open_setup(crate::setup_route::SetupStart::NewProject, cx)
                }
                CommandCenterEvent::ScanProject { project } => {
                    let (projects, _) = refs(&cx.global::<SettingsStore>().settings);
                    match projects.into_iter().find(|p| &p.id == project) {
                        Some(p) if p.settings_id.is_some() => crate::setup_route::open_setup(
                            crate::setup_route::SetupStart::EditProject {
                                id: p.settings_id.map(|u| u.to_string()).unwrap_or_default(),
                                path: p.root,
                                step: onboarding_core::model::ProjectStep::Domains,
                            },
                            cx,
                        ),
                        _ => crate::setup_route::open_setup(
                            crate::setup_route::SetupStart::NewProject,
                            cx,
                        ),
                    }
                }
                CommandCenterEvent::SplitCoordinator { project, title, .. } => {
                    let (projects, _) = refs(&cx.global::<SettingsStore>().settings);
                    match projects.into_iter().find(|p| &p.id == project) {
                        Some(p) if p.settings_id.is_some() => crate::setup_route::open_setup(
                            crate::setup_route::SetupStart::SplitDomain {
                                id: p.settings_id.map(|u| u.to_string()).unwrap_or_default(),
                                path: p.root,
                                domain: title.clone(),
                            },
                            cx,
                        ),
                        _ => view.update(cx, |cc, cx| {
                            cc.show_toast(
                                format!("Can't split here: {project} isn't a project of this app"),
                                cx,
                            )
                        }),
                    }
                }
                CommandCenterEvent::LinkOrchestrator => this.link_orchestrator(view, window, cx),
                CommandCenterEvent::RequestLink { project } => {
                    let saved = request_link(project);
                    view.update(cx, |cc, cx| {
                        cc.show_toast(
                            match saved {
                                Ok(()) => format!("Link request for {project} saved as pending"),
                                Err(err) => format!("Couldn't save the link request: {err}"),
                            },
                            cx,
                        )
                    });
                }
                // Only while Bellona is in the background; the toast covers the rest.
                CommandCenterEvent::Notify { title, body } => {
                    if !window.is_window_active() {
                        chat_ui::chat_core::notify::notify(title, body);
                    }
                }
            },
        )
        .detach();
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        // The chat clears the Dock badge it set when the window comes back; put the
        // waiting-item count back after it.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                let count = this.needs_count;
                cx.defer(move |_| {
                    let label = (count > 0).then(|| count.to_string());
                    chat_ui::chat_core::notify::set_badge(label.as_deref());
                });
            }
        })
        .detach();
        self.command_center = Some(view.clone());
        view
    }
}

/// Saves a pending read + dispatch link request for `project` in the root orchestrator's
/// config, as a cross-repository contract request.
fn request_link(project: &str) -> anyhow::Result<()> {
    let mut root = bellona_core::RootOrchestratorConfig::load();
    root.request_cross_repo_contract("bellona", project, "link: read + dispatch", None);
    root.save()
}

impl super::App {
    /// Picks a folder and links it as another workspace of this orchestrator; its
    /// projects then show up as linked (and can be onboarded from a cross-project card).
    /// Shows a worker's chat on its screen: the normal chat, attached to the worker (its
    /// agent's conversation, and what's typed goes to the worker), in its worktree.
    fn open_worker_chat(
        &mut self,
        view: &Entity<CommandCenter>,
        coordinator: &str,
        worker: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.core_runtime.clone() else {
            return;
        };
        let Some((cwd, attach)) = runtime.worker_chat(coordinator, worker) else {
            return;
        };
        let mut options = chat_ui::ChatOptions::new(cwd);
        options.agent.kind = chat_ui::chat_core::AgentKind::Cli;
        options.agent.name = Some(worker.to_string());
        options.attach = Some(attach);
        options.file_links = true;
        options.conversations = false;
        options.project_picker = false;
        options.show_sidebar = false;
        // The Command Center tells about workers itself.
        options.notifications = false;
        let chat = chat_ui::panel(options, window, cx);
        cx.subscribe_in(
            &chat,
            window,
            |this, _, event: &chat_ui::ChatEvent, window, cx| {
                if let chat_ui::ChatEvent::OpenFile { path, line } = event {
                    this.open_in_ide(path.clone(), *line, window, cx);
                }
            },
        )
        .detach();
        view.update(cx, |cc, cx| {
            cc.set_worker_chat(coordinator, worker, chat.into(), cx)
        });
    }

    fn link_orchestrator(
        &mut self,
        view: &Entity<CommandCenter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Link".into()),
        });
        let view = view.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(picked))) = paths.await else {
                return;
            };
            let Some(root) = picked.into_iter().next() else {
                return;
            };
            let name = root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| root.display().to_string());
            let mut config = bellona_core::RootOrchestratorConfig::load();
            config.link_workspace(name.clone(), &root);
            let message = match config.save() {
                Ok(()) => format!("Linked {name}"),
                Err(err) => format!("Couldn't link {name}: {err}"),
            };
            let _ = view.update(cx, |cc, cx| cc.show_toast(message, cx));
            let _ = this.update(cx, |this, cx| this.reload_command_center(cx));
        })
        .detach();
    }
}

/// The store's current snapshot, for the sidebar.
pub(crate) fn snapshot(
    cx: &GpuiApp,
) -> Option<orchestrator_ui::orchestrator_core::model::Snapshot> {
    Store::global(cx).map(|s| s.read().clone())
}
