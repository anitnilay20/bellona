mod chat;
mod components;
mod ide;
mod onboarding;
mod orchestrator;
mod theme;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bellona_core::{CoreEngine, ProjectConfig, ProjectRegistry, RoleNames, RoleSvgPaths, WorkerEvent};
use chat::{ChatEvent, ChatWorkspace, ThreadStatus};
use components::{
    DomainHeader, DotGridCanvas, IconButton, RailButton, SidebarRow, SquircleCard, colors, radius,
};
use gpui_kit::assets::{AllAssets, IconName};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Root, Theme, ThemeMode, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ide::IdeWorkspace;
use onboarding::{OnboardingCompletedEvent, OnboardingView};
use orchestrator::{
    DragMode, HoveredUnit, IsoGridCanvas, OrchestratorState, UnitAvatar, render_iso_plate,
    render_minimap,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum RailTab {
    Chat,
    Orchestrator,
    Editor,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MainView {
    Onboarding,
    Chat,
    OrchestratorMap,
    WorkerDetail(usize),
    Ide,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DetailTab {
    Diff,
    Pty,
    Evidence,
}

#[derive(Clone)]
struct WorkerItem {
    code: SharedString,
    title: &'static str,
    domain: &'static str,
    backend: &'static str,
    avatar: UnitAvatar,
    is_conflict: bool,
    is_ready: bool,
    lease: Option<&'static str>,
    diff_file: &'static str,
    additions: usize,
    deletions: usize,
    diff_lines: Vec<(bool, bool, &'static str)>,
    pty_lines: Vec<&'static str>,
    evidence_summary: &'static str,
}

#[derive(Clone)]
struct DomainGroup {
    name: SharedString,
    count_label: SharedString,
    worker_indices: Vec<usize>,
}

struct OpenWorkerEvent(usize);
struct FpsUpdatedEvent(u32);

struct OrchestratorView {
    orch: OrchestratorState,
    workers: Arc<Vec<WorkerItem>>,
    role_names: RoleNames,
    custom_svg_paths: RoleSvgPaths,
    conflict_resolved: bool,
    fps_frames: u32,
    fps_window_start: Instant,
}

impl EventEmitter<OpenWorkerEvent> for OrchestratorView {}
impl EventEmitter<FpsUpdatedEvent> for OrchestratorView {}

impl OrchestratorView {
    fn new(
        workers: Arc<Vec<WorkerItem>>,
        domains: &[bellona_core::DiscoveredDomain],
        config: Option<&ProjectConfig>,
        cx: &mut Context<Self>,
    ) -> Self {
        // Adaptive ticker: 120fps (8ms) during active camera/hover/fan-out transitions,
        // 30fps (33ms) for ambient bidirectional edge pulses when idle.
        cx.spawn(async move |this, cx| {
            loop {
                let is_fast = this
                    .read_with(cx, |view, _| view.orch.is_transitioning())
                    .unwrap_or(false);
                cx.background_executor()
                    .timer(Duration::from_millis(if is_fast { 8 } else { 16 }))
                    .await;
                let alive = this
                    .update(cx, |view, cx| {
                        view.orch.tick_ambient();
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();

        Self {
            orch: OrchestratorState::from_domains(domains),
            workers,
            role_names: config.map(|c| c.roles.clone()).unwrap_or_default(),
            custom_svg_paths: config.map(|c| c.custom_svg_paths.clone()).unwrap_or_default(),
            conflict_resolved: false,
            fps_frames: 0,
            fps_window_start: Instant::now(),
        }
    }

    fn run_camera_anim(&self, anim_id: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(8))
                    .await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        if view.orch.anim_gen != anim_id {
                            return false;
                        }
                        let more = view.orch.tick_anim();
                        cx.notify();
                        more
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }
}

struct BellonaApp {
    engine: Arc<CoreEngine>,
    app_icon: Arc<Image>,
    active_rail: RailTab,
    sidebar_collapsed: bool,
    main_view: MainView,
    detail_tab: DetailTab,
    expanded_domains: Vec<bool>,
    workers: Arc<Vec<WorkerItem>>,
    domains: Vec<DomainGroup>,
    onboarding_view: Entity<OnboardingView>,
    chat_view: Entity<ChatWorkspace>,
    orch_view: Entity<OrchestratorView>,
    ide_view: Entity<IdeWorkspace>,
    active_project_path: PathBuf,
    registered_projects: Vec<PathBuf>,
    projects_section_open: bool,
    threads_section_open: bool,
    coordinators_section_open: bool,
    project_config: Option<ProjectConfig>,
    current_fps: u32,
    live_pty_log: Vec<SharedString>,
    live_tokens_saved: Option<u64>,
    live_running: bool,
    conflict_resolved: bool,
    evidence_approved: bool,
    _subscriptions: Vec<Subscription>,
}

impl BellonaApp {
    fn new(engine: Arc<CoreEngine>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.on_window_should_close(cx, |_window, cx| {
            cx.hide();
            false
        });

        let workers: Vec<WorkerItem> = Vec::new();
        let active_project_path = engine.repo_root.clone();
        let project_config = ProjectConfig::load(&active_project_path).ok();
        if project_config.is_some() {
            let _ = ProjectRegistry::register(&active_project_path);
        }
        let mut registered_projects = ProjectRegistry::load().projects;
        if !registered_projects.contains(&active_project_path) {
            registered_projects.insert(0, active_project_path.clone());
        }
        let start_in_onboarding = project_config.is_none();
        let initial_domains: Vec<bellona_core::DiscoveredDomain> = project_config
            .as_ref()
            .map(|c| c.domains.clone())
            .unwrap_or_default();

        let domains: Vec<DomainGroup> = initial_domains
            .iter()
            .map(|d| DomainGroup {
                name: format!("{} — {}", d.name.to_uppercase(), d.glob_scope).into(),
                count_label: "0".into(),
                worker_indices: Vec::new(),
            })
            .collect();

        let app_icon = Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/bellona-icon.png").to_vec(),
        ));

        let workers = Arc::new(workers);
        let orch_view = cx.new(|cx| {
            OrchestratorView::new(workers.clone(), &initial_domains, project_config.as_ref(), cx)
        });
        let chat_view = cx.new(|cx| {
            ChatWorkspace::new(active_project_path.clone(), project_config.as_ref(), window, cx)
        });
        let onboarding_view =
            cx.new(|cx| OnboardingView::new(active_project_path.clone(), window, cx));
        let ob_sub = cx.subscribe(&onboarding_view, |this, _, ev: &OnboardingCompletedEvent, cx| {
            this.apply_project_config(ev.0.project_path.clone(), Some(ev.0.clone()), cx);
            this.active_rail = RailTab::Orchestrator;
            this.main_view = MainView::OrchestratorMap;
            cx.notify();
        });
        let chat_sub = cx.subscribe(&chat_view, |this, _, ev: &ChatEvent, cx| {
            match ev {
                ChatEvent::ThreadsChanged => {}
                ChatEvent::OpenMap => {
                    this.active_rail = RailTab::Orchestrator;
                    this.main_view = MainView::OrchestratorMap;
                }
                ChatEvent::OpenIde => {
                    this.active_rail = RailTab::Editor;
                    this.main_view = MainView::Ide;
                }
            }
            cx.notify();
        });

        let ide_view = cx.new(|cx| IdeWorkspace::new(engine.clone(), window, cx));
        let orch_sub = cx.subscribe(&orch_view, |this, _, ev: &OpenWorkerEvent, cx| {
            this.active_rail = RailTab::Orchestrator;
            this.main_view = MainView::WorkerDetail(ev.0);
            cx.notify();
        });

        let fps_sub = cx.subscribe(&orch_view, |this, _, ev: &FpsUpdatedEvent, cx| {
            if this.current_fps != ev.0 {
                this.current_fps = ev.0;
                cx.notify();
            }
        });

        Self {
            engine,
            app_icon,
            active_rail: if start_in_onboarding {
                RailTab::Settings
            } else {
                RailTab::Orchestrator
            },
            sidebar_collapsed: false,
            main_view: if start_in_onboarding {
                MainView::Onboarding
            } else {
                MainView::OrchestratorMap
            },
            detail_tab: DetailTab::Diff,
            expanded_domains: vec![true; domains.len()],
            workers,
            domains,
            onboarding_view,
            chat_view,
            orch_view,
            ide_view,
            active_project_path,
            registered_projects,
            projects_section_open: true,
            threads_section_open: true,
            coordinators_section_open: true,
            project_config,
            current_fps: 60,
            live_pty_log: Vec::new(),
            live_tokens_saved: None,
            live_running: false,
            conflict_resolved: false,
            evidence_approved: false,
            _subscriptions: vec![orch_sub, fps_sub, ob_sub, chat_sub],
        }
    }

    fn apply_project_config(
        &mut self,
        project_path: PathBuf,
        cfg: Option<ProjectConfig>,
        cx: &mut Context<Self>,
    ) {
        if !self.registered_projects.contains(&project_path) {
            self.registered_projects.push(project_path.clone());
        }
        self.active_project_path = project_path.clone();
        let raw_domains = cfg.as_ref().map(|c| c.domains.clone()).unwrap_or_default();
        self.domains = raw_domains
            .iter()
            .map(|d| DomainGroup {
                name: format!("{} — {}", d.name.to_uppercase(), d.glob_scope).into(),
                count_label: "0".into(),
                worker_indices: Vec::new(),
            })
            .collect();
        self.expanded_domains = vec![true; self.domains.len()];
        self.orch_view.update(cx, |view, cx| {
            view.orch = OrchestratorState::from_domains(&raw_domains);
            view.role_names = cfg.as_ref().map(|c| c.roles.clone()).unwrap_or_default();
            view.custom_svg_paths = cfg
                .as_ref()
                .map(|c| c.custom_svg_paths.clone())
                .unwrap_or_default();
            cx.notify();
        });
        self.chat_view.update(cx, |chat, cx| {
            chat.set_project(project_path, cfg.as_ref(), cx);
        });
        self.project_config = cfg;
        cx.notify();
    }

    fn switch_project(&mut self, project_path: PathBuf, cx: &mut Context<Self>) {
        let cfg = ProjectConfig::load(&project_path).ok();
        self.apply_project_config(project_path, cfg, cx);
    }

    fn run_live_worker_check(&mut self, worker_code: String, cx: &mut Context<Self>) {
        if self.live_running {
            return;
        }
        self.live_running = true;
        self.detail_tab = DetailTab::Pty;
        self.live_pty_log.clear();
        self.live_pty_log
            .push(format!("$ cargo test -p bellona-core  # [{worker_code}]").into());
        self.live_tokens_saved = None;
        cx.notify();

        let engine = self.engine.clone();
        cx.spawn(async move |this, cx| {
            let (tx, mut rx) = tokio::sync::mpsc::channel::<WorkerEvent>(64);
            let eng_task = engine.clone();
            let code_clone = worker_code.clone();
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("tokio rt");
                let _ = rt.block_on(eng_task.run_live_check(
                    &code_clone,
                    vec![
                        "cargo".into(),
                        "test".into(),
                        "-p".into(),
                        "bellona-core".into(),
                    ],
                    tx,
                ));
            });

            while let Some(ev) = rx.recv().await {
                let cont = this
                    .update(cx, |app, cx| {
                        match ev {
                            WorkerEvent::PtyLine(line) => {
                                app.live_pty_log.push(line.into());
                            }
                            WorkerEvent::CompressedSummary { tokens_saved, .. } => {
                                app.live_tokens_saved = Some(tokens_saved);
                                let _ = app.engine.store.record_token_usage(
                                    &app.engine.active_epic_id,
                                    &worker_code,
                                    "local-cli",
                                    0,
                                    0,
                                    tokens_saved,
                                    0.0,
                                );
                            }
                            WorkerEvent::Completed { summary } => {
                                app.live_pty_log.push(format!("[done] {summary}").into());
                                app.live_running = false;
                            }
                            WorkerEvent::Failed { error } => {
                                app.live_pty_log.push(format!("[err] {error}").into());
                                app.live_running = false;
                            }
                            _ => {}
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !cont {
                    break;
                }
            }
            let _ = this.update(cx, |app, cx| {
                app.live_running = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w(px(50.0))
            .h_full()
            .flex_shrink_0()
            .bg(colors::bg_frame())
            .items_center()
            .justify_between()
            .py(px(6.0))
            .child(
                v_flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("rail-logo")
                            .w(px(36.0))
                            .h(px(36.0))
                            .rounded(radius::CONTROL)
                            .overflow_hidden()
                            .border_1()
                            .border_color(colors::border_card())
                            .cursor_pointer()
                            .tooltip(|_, cx| cx.new(|_| Tooltip::new("Bellona — Home")).into())
                            .child(
                                img(self.app_icon.clone())
                                    .size_full()
                                    .object_fit(ObjectFit::Cover),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_rail = RailTab::Orchestrator;
                                this.main_view = MainView::OrchestratorMap;
                                cx.notify();
                            })),
                    )
                    .child(div().h(px(4.0)))
                    .child(
                        RailButton::new("rail-chat", IconName::Bot)
                            .active(self.active_rail == RailTab::Chat)
                            .tooltip("Chat & Threads")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_rail = RailTab::Chat;
                                this.main_view = MainView::Chat;
                                cx.notify();
                            })),
                    )
                    .child(
                        RailButton::new("rail-orchestrator", IconName::Globe)
                            .active(self.active_rail == RailTab::Orchestrator)
                            .tooltip("Home · Command Map")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_rail = RailTab::Orchestrator;
                                this.main_view = MainView::OrchestratorMap;
                                cx.notify();
                            })),
                    )
                    .child(
                        RailButton::new("rail-editor", IconName::Code)
                            .active(self.active_rail == RailTab::Editor)
                            .tooltip("Workspace IDE")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_rail = RailTab::Editor;
                                this.main_view = MainView::Ide;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                v_flex()
                    .items_center()
                    .child(
                        RailButton::new("rail-settings", IconName::Settings)
                            .active(self.active_rail == RailTab::Settings)
                            .tooltip("Project Onboarding & Setup")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_rail = RailTab::Settings;
                                this.main_view = MainView::Onboarding;
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let threads = self.chat_view.read(cx).threads_summary();
        let active_thread_id = self
            .chat_view
            .read(cx)
            .active_thread_id()
            .map(|s| s.to_string());
        let active_proj_name = self
            .active_project_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "workspace".into());

        v_flex()
            .w(px(272.0))
            .h_full()
            .flex_shrink_0()
            .rounded(radius::PANEL)
            .bg(colors::bg_sidebar())
            .border_1()
            .border_color(colors::border_subtle())
            .overflow_hidden()
            .justify_between()
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .px(px(14.0))
                    .pt(px(12.0))
                    .pb(px(8.0))
                    .border_b_1()
                    .border_color(colors::border_subtle())
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors::text_primary())
                            .child("Bellona"),
                    )
                    .child(
                        h_flex()
                            .gap(px(4.0))
                            .items_center()
                            .child(
                                IconButton::new("sb-new-thread", IconName::Plus, "New Chat Thread")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.chat_view.update(cx, |chat, cx| {
                                            chat.create_thread(None, cx);
                                        });
                                        this.active_rail = RailTab::Chat;
                                        this.main_view = MainView::Chat;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                IconButton::new("sb-new-project", IconName::Folder, "Onboard Project")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_rail = RailTab::Settings;
                                        this.main_view = MainView::Onboarding;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                IconButton::new("sb-collapse", IconName::PanelLeft, "Collapse Sidebar (Cmd+B)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sidebar_collapsed = true;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .px(px(10.0))
                    .py(px(10.0))
                    .gap(px(4.0))
                    // SECTIONS
                    .child(
                        div()
                            .px(px(6.0))
                            .pb(px(2.0))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors::text_dim())
                            .child("SECTIONS"),
                    )
                    .child(
                        SidebarRow::new("sec-chat", IconName::Bot, "Chat Threads")
                            .active(self.main_view == MainView::Chat)
                            .trailing(format!("{}", threads.len()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_rail = RailTab::Chat;
                                this.main_view = MainView::Chat;
                                cx.notify();
                            })),
                    )
                    .child(
                        SidebarRow::new("sec-map", IconName::Globe, "Command Map")
                            .active(self.main_view == MainView::OrchestratorMap)
                            .trailing(format!("{}", self.domains.len()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_rail = RailTab::Orchestrator;
                                this.main_view = MainView::OrchestratorMap;
                                cx.notify();
                            })),
                    )
                    .child(
                        SidebarRow::new("sec-ide", IconName::Code, "Workspace IDE")
                            .active(self.main_view == MainView::Ide)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_rail = RailTab::Editor;
                                this.main_view = MainView::Ide;
                                cx.notify();
                            })),
                    )
                    .child(
                        SidebarRow::new("sec-setup", IconName::Settings, "Project Setup")
                            .active(self.main_view == MainView::Onboarding)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_rail = RailTab::Settings;
                                this.main_view = MainView::Onboarding;
                                cx.notify();
                            })),
                    )
                    // PROJECTS
                    .child(
                        h_flex()
                            .id("sec-hdr-projects")
                            .w_full()
                            .justify_between()
                            .items_center()
                            .pt(px(12.0))
                            .px(px(6.0))
                            .cursor_pointer()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors::text_dim())
                                    .child("PROJECTS"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(colors::text_dim())
                                    .child(if self.projects_section_open {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    }),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.projects_section_open = !this.projects_section_open;
                                cx.notify();
                            })),
                    )
                    .when(self.projects_section_open, |col| {
                        col.children(self.registered_projects.iter().enumerate().map(|(p_idx, path)| {
                            let is_active = *path == self.active_project_path;
                            let name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| path.display().to_string());
                            let path_clone = path.clone();
                            SidebarRow::new(("sb-proj", p_idx), IconName::Folder, name)
                                .active(is_active)
                                .trailing(if is_active { "active".to_string() } else { String::new() })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.switch_project(path_clone.clone(), cx);
                                }))
                        }))
                        .child(
                            SidebarRow::new("sb-add-project", IconName::Plus, "Add Project")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.active_rail = RailTab::Settings;
                                    this.main_view = MainView::Onboarding;
                                    cx.notify();
                                })),
                        )
                    })
                    // THREADS
                    .child(
                        h_flex()
                            .id("sec-hdr-threads")
                            .w_full()
                            .justify_between()
                            .items_center()
                            .pt(px(12.0))
                            .px(px(6.0))
                            .cursor_pointer()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors::text_dim())
                                    .child("THREADS"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(colors::text_dim())
                                    .child(if self.threads_section_open {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    }),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.threads_section_open = !this.threads_section_open;
                                cx.notify();
                            })),
                    )
                    .when(self.threads_section_open, |col| {
                        col.when(threads.is_empty(), |c| {
                            c.child(
                                div()
                                    .id("sb-empty-new-thread")
                                    .cursor_pointer()
                                    .px(px(8.0))
                                    .py(px(6.0))
                                    .rounded(radius::CONTROL)
                                    .text_xs()
                                    .text_color(colors::text_muted())
                                    .hover(|s| s.bg(colors::bg_hover()).text_color(colors::text_primary()))
                                    .child("+ Start first thread")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.chat_view.update(cx, |chat, cx| {
                                            chat.create_thread(None, cx);
                                        });
                                        this.active_rail = RailTab::Chat;
                                        this.main_view = MainView::Chat;
                                        cx.notify();
                                    })),
                            )
                        })
                        .children(threads.into_iter().enumerate().map(|(t_idx, thr)| {
                            let selected = self.main_view == MainView::Chat
                                && active_thread_id.as_deref() == Some(thr.id.as_str());
                            let dot_color = match thr.status {
                                ThreadStatus::Running => colors::signal_amber(),
                                ThreadStatus::Done => colors::signal_green(),
                                ThreadStatus::Error => colors::signal_crimson_fg(),
                                ThreadStatus::Waiting => colors::signal_amber(),
                                ThreadStatus::Idle => colors::text_dim(),
                            };
                            let tid = thr.id.clone();
                            h_flex()
                                .id(("sb-thread", t_idx))
                                .w_full()
                                .justify_between()
                                .items_center()
                                .gap(px(8.0))
                                .px(px(8.0))
                                .py(px(6.0))
                                .rounded(radius::PILL)
                                .cursor_pointer()
                                .when(selected, |this| this.bg(colors::bg_elevated()))
                                .hover(|st| st.bg(colors::bg_hover()))
                                .child(
                                    h_flex()
                                        .gap(px(8.0))
                                        .items_center()
                                        .min_w_0()
                                        .flex_1()
                                        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_color).flex_shrink_0())
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(if selected {
                                                    colors::text_primary()
                                                } else {
                                                    colors::text_secondary()
                                                })
                                                .truncate()
                                                .child(thr.title),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(colors::text_dim())
                                        .child(thr.provider),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.chat_view.update(cx, |chat, cx| {
                                        chat.select_thread(&tid, cx);
                                    });
                                    this.active_rail = RailTab::Chat;
                                    this.main_view = MainView::Chat;
                                    cx.notify();
                                }))
                        }))
                    })
                    // COORDINATORS
                    .child(
                        h_flex()
                            .id("sec-hdr-coordinators")
                            .w_full()
                            .justify_between()
                            .items_center()
                            .pt(px(12.0))
                            .px(px(6.0))
                            .cursor_pointer()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors::text_dim())
                                    .child(format!("COORDINATORS ({})", self.domains.len())),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(colors::text_dim())
                                    .child(if self.coordinators_section_open {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    }),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.coordinators_section_open = !this.coordinators_section_open;
                                cx.notify();
                            })),
                    )
                    .when(self.coordinators_section_open, |col| {
                        col.children(self.domains.iter().enumerate().map(|(d_idx, dom)| {
                            let expanded = self.expanded_domains.get(d_idx).copied().unwrap_or(false);
                            let dom_label = dom.name.clone();
                            v_flex()
                                .w_full()
                                .gap(px(2.0))
                                .child(
                                    DomainHeader::new(
                                        ("dom-row", d_idx),
                                        dom.name.clone(),
                                        dom.count_label.clone(),
                                        expanded,
                                        if expanded { IconName::ChevronDown } else { IconName::ChevronRight },
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.chat_view.update(cx, |chat, cx| {
                                            chat.create_thread(Some(dom_label.to_string()), cx);
                                        });
                                        this.active_rail = RailTab::Chat;
                                        this.main_view = MainView::Chat;
                                        cx.notify();
                                    })),
                                )
                        }))
                    }),
            )
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .px(px(14.0))
                    .py(px(10.0))
                    .border_t_1()
                    .border_color(colors::border_subtle())
                    .child(div().text_xs().text_color(colors::text_muted()).child(active_proj_name))
                    .child(div().text_xs().text_color(colors::text_dim()).child(format!("{} domains", self.domains.len()))),
            )
    }

}

impl Render for OrchestratorView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fps_frames += 1;
        let elapsed = self.fps_window_start.elapsed().as_secs_f32();
        if elapsed >= 0.5 {
            let fps = ((self.fps_frames as f32) / elapsed).round() as u32;
            self.fps_frames = 0;
            self.fps_window_start = Instant::now();
            cx.emit(FpsUpdatedEvent(fps));
        }

        let scale = self.orch.cam_scale;
        let s = scale.clamp(0.82, 1.28);
        let overlay_w = 136.0 * s;
        let overlay_h = 104.0 * s;
        let (dx, dy) = self.orch.world_to_screen(self.orch.root_x, self.orch.root_y);
        let sprite_normal = self.orch.sprites.normal.clone();
        let sprite_selected = self.orch.sprites.selected.clone();
        let sprite_dimmed = self.orch.sprites.dimmed.clone();
        let has_orch_svg = self.custom_svg_paths.orchestrator.is_some();
        let has_coord_svg = self.custom_svg_paths.coordinator.is_some();
        let has_worker_svg = self.custom_svg_paths.worker.is_some();
        let pulse_t = self.orch.pulse_phase;
        let hov_t = self.orch.hover_progress;

        // Snapshot visible geometry (Viewport Culling: skip off-screen Coordinators/Workers)
        let mut cmd_edges: Vec<(f32, f32, f32, f32, Rgba, bool)> = Vec::with_capacity(self.orch.clusters.len());
        let mut cmd_diamonds: Vec<(f32, f32, Rgba, bool, bool, bool)> = Vec::with_capacity(self.orch.clusters.len());
        let mut visible_cmds: Vec<usize> = Vec::with_capacity(self.orch.clusters.len());
        for (i, c) in self.orch.clusters.iter().enumerate() {
            let (cx_s, cy_s) = self.orch.world_to_screen(c.x, c.y);
            let is_exp = self.orch.expanded_cluster == Some(i);
            let is_inactive = c.worker_indices.is_empty();
            let dimmed = (self.orch.expanded_cluster.is_some() && !is_exp) || (is_inactive && !is_exp);
            cmd_edges.push((dx, dy, cx_s, cy_s, c.accent, dimmed));
            if self.orch.is_visible(cx_s, cy_s, 140.0) {
                let is_hov = self.orch.hovered == Some(HoveredUnit::Coordinator(i));
                cmd_diamonds.push((cx_s, cy_s, c.accent, is_exp, dimmed, is_hov));
                visible_cmds.push(i);
            }
        }

        let mut worker_edges: Vec<(f32, f32, f32, f32, Rgba)> = Vec::new();
        let mut worker_nodes: Vec<(usize, f32, f32, Rgba, bool)> = Vec::new();
        if let Some(exp_idx) = self.orch.expanded_cluster {
            if let Some(c) = self.orch.clusters.get(exp_idx) {
                let (cx_s, cy_s) = self.orch.world_to_screen(c.x, c.y);
                for (w_idx, wx, wy) in self.orch.worker_world_positions(exp_idx) {
                    let (sx, sy) = self.orch.world_to_screen(wx, wy);
                    if !self.orch.is_visible(sx, sy, 140.0) {
                        continue;
                    }
                    let st = &self.workers[w_idx];
                    let accent = if st.is_conflict && !self.conflict_resolved {
                        colors::signal_crimson_fg()
                    } else if st.is_ready {
                        colors::signal_green()
                    } else {
                        colors::signal_amber()
                    };
                    let is_hov = self.orch.hovered == Some(HoveredUnit::Worker(w_idx));
                    worker_edges.push((cx_s, cy_s, sx, sy, accent));
                    worker_nodes.push((w_idx, sx, sy, accent, is_hov));
                }
            }
        }
        let worker_diamonds = worker_nodes.clone();
        let root_dimmed = self.orch.expanded_cluster.is_some();
        let root_selected = self.orch.expanded_cluster.is_none();
        let root_hov = self.orch.hovered == Some(HoveredUnit::Orchestrator);
        let root_visible = self.orch.is_visible(dx, dy, 140.0);

        div()
            .id("orch-canvas")
            .relative()
            .size_full()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, _| {
                    this.orch.cancel_anim();
                    let p: (f32, f32) = (ev.position.x.into(), ev.position.y.into());
                    this.orch.drag = Some(DragMode::Pan {
                        start_x: p.0,
                        start_y: p.1,
                        orig_cam_x: this.orch.cam_x,
                        orig_cam_y: this.orch.cam_y,
                        moved: false,
                    });
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let mx: f32 = ev.position.x.into();
                let my: f32 = ev.position.y.into();
                let scale = this.orch.cam_scale;
                if let Some(mut drag) = this.orch.drag {
                    match drag {
                        DragMode::Pan {
                            start_x,
                            start_y,
                            orig_cam_x,
                            orig_cam_y,
                            ref mut moved,
                        } => {
                            let ddx = mx - start_x;
                            let ddy = my - start_y;
                            if ddx.abs() > 3.0 || ddy.abs() > 3.0 {
                                *moved = true;
                            }
                            this.orch.cam_x = orig_cam_x + ddx;
                            this.orch.cam_y = orig_cam_y + ddy;
                        }
                        DragMode::Orchestrator {
                            start_x,
                            start_y,
                            orig_x,
                            orig_y,
                            ref mut moved,
                        } => {
                            let ddx = mx - start_x;
                            let ddy = my - start_y;
                            if ddx.abs() > 3.0 || ddy.abs() > 3.0 {
                                *moved = true;
                            }
                            this.orch.root_x = orig_x + ddx / scale;
                            this.orch.root_y = orig_y + ddy / scale;
                        }
                        DragMode::Coordinator {
                            idx,
                            start_x,
                            start_y,
                            orig_x,
                            orig_y,
                            ref mut moved,
                        } => {
                            let ddx = mx - start_x;
                            let ddy = my - start_y;
                            if ddx.abs() > 3.0 || ddy.abs() > 3.0 {
                                *moved = true;
                            }
                            if let Some(c) = this.orch.clusters.get_mut(idx) {
                                c.x = orig_x + ddx / scale;
                                c.y = orig_y + ddy / scale;
                            }
                        }
                    }
                    this.orch.drag = Some(drag);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.orch.drag = None;
                }),
            )
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                let dy: f32 = match ev.delta {
                    ScrollDelta::Lines(pt) => pt.y * 12.0,
                    ScrollDelta::Pixels(pt) => pt.y.into(),
                };
                if dy.abs() > 0.1 {
                    let anim_id = this.orch.step_zoom(if dy > 0.0 { 0.08 } else { -0.08 });
                    this.run_camera_anim(anim_id, cx);
                    cx.notify();
                }
            }))
            // Isometric Diamond Terrain Grid
            .child(IsoGridCanvas {
                cam_x: self.orch.cam_x,
                cam_y: self.orch.cam_y,
                cam_scale: self.orch.cam_scale,
            })
            // Vector Edges + Bidirectional Pulses + True 2.5D Isometric Squircle Plates
            .child(
                canvas(
                    |bounds, _win, _cx| bounds,
                    move |bounds, _, window, _cx| {
                        let ox: f32 = bounds.origin.x.into();
                        let oy: f32 = bounds.origin.y.into();

                        for (idx_e, (x1, y1, x2, y2, accent, dimmed)) in cmd_edges.iter().enumerate() {
                            let mut pb = PathBuilder::stroke(if *dimmed { px(1.0) } else { px(1.6) });
                            let sx = ox + *x1;
                            let sy = oy + *y1;
                            let ex = ox + *x2;
                            let ey = oy + *y2;
                            pb.move_to(point(px(sx), px(sy)));
                            pb.line_to(point(px(ex), px(ey)));
                            if let Ok(path) = pb.build() {
                                let col: Hsla = if *dimmed {
                                    hsla(0.0, 0.0, 1.0, 0.06)
                                } else {
                                    let mut h: Hsla = (*accent).into();
                                    h.a = 0.45;
                                    h
                                };
                                window.paint_path(path, col);
                            }

                            // Only animate bidirectional particles on active Coordinator edges
                            if !*dimmed {
                                let t_dn = (pulse_t + (idx_e as f32) * 0.19) % 1.0;
                                let px_dn = sx + (ex - sx) * t_dn;
                                let py_dn = sy + (ey - sy) * t_dn;
                                let mut glow: Hsla = (*accent).into();
                                glow.a = 0.92;
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(px(px_dn - 3.0), px(py_dn - 3.0)),
                                        size(px(6.0), px(6.0)),
                                    ),
                                    glow,
                                ));

                                let t_up = 1.0 - ((pulse_t + 0.5 + (idx_e as f32) * 0.19) % 1.0);
                                let px_up = sx + (ex - sx) * t_up;
                                let py_up = sy + (ey - sy) * t_up;
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(px(px_up - 2.5), px(py_up - 2.5)),
                                        size(px(5.0), px(5.0)),
                                    ),
                                    hsla(0.13, 0.95, 0.78, 0.88),
                                ));
                            }
                        }

                        for (idx_w, (x1, y1, x2, y2, accent)) in worker_edges.iter().enumerate() {
                            let sx = ox + *x1;
                            let sy = oy + *y1;
                            let ex = ox + *x2;
                            let ey = oy + *y2;
                            let mut pb = PathBuilder::stroke(px(1.5)).dash_array(&[px(5.0), px(4.0)]);
                            pb.move_to(point(px(sx), px(sy)));
                            pb.line_to(point(px(ex), px(ey)));
                            if let Ok(path) = pb.build() {
                                let mut h: Hsla = (*accent).into();
                                h.a = 0.58;
                                window.paint_path(path, h);
                            }

                            let t_dn = (pulse_t * 1.4 + (idx_w as f32) * 0.31) % 1.0;
                            let px_dn = sx + (ex - sx) * t_dn;
                            let py_dn = sy + (ey - sy) * t_dn;
                            let mut glow: Hsla = (*accent).into();
                            glow.a = 0.92;
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(px(px_dn - 2.5), px(py_dn - 2.5)),
                                    size(px(5.0), px(5.0)),
                                ),
                                glow,
                            ));

                            let t_up = 1.0 - ((pulse_t * 1.4 + 0.5 + (idx_w as f32) * 0.31) % 1.0);
                            let px_up = sx + (ex - sx) * t_up;
                            let py_up = sy + (ey - sy) * t_up;
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(px(px_up - 2.2), px(py_up - 2.2)),
                                    size(px(4.5), px(4.5)),
                                ),
                                hsla(0.13, 0.95, 0.78, 0.88),
                            ));
                        }

                        // Stamp pre-baked 2.5D Isometric Squircle Sprites on GPU (0 lyon_path calls!)
                        let stamp_plate = |window: &mut Window,
                                           cx_p: f32,
                                           cy_p: f32,
                                           w_p: f32,
                                           h_p: f32,
                                           sprite: &Arc<RenderImage>| {
                            let b = Bounds::new(
                                point(px(cx_p - w_p * 0.5), px(cy_p - h_p * 0.42)),
                                size(px(w_p), px(h_p)),
                            );
                            let _ = window.paint_image(
                                b,
                                b,
                                Corners::default(),
                                sprite.clone(),
                                0,
                                false,
                            );
                        };

                        if root_visible && !has_orch_svg {
                            let d_mul = if root_hov { 1.0 + 0.09 * hov_t } else { 1.0 };
                            let sp = if root_dimmed {
                                &sprite_dimmed
                            } else if root_selected || root_hov {
                                &sprite_selected
                            } else {
                                &sprite_normal
                            };
                            stamp_plate(window, ox + dx, oy + dy, 162.0 * s * d_mul, 106.0 * s * d_mul, sp);
                        }

                        if !has_coord_svg {
                            for (cx_s, cy_s, _accent, is_exp, dimmed, is_hov) in &cmd_diamonds {
                                let mul = if *is_hov { 1.0 + 0.09 * hov_t } else { 1.0 };
                                let sp = if *dimmed {
                                    &sprite_dimmed
                                } else if *is_exp || *is_hov {
                                    &sprite_selected
                                } else {
                                    &sprite_normal
                                };
                                stamp_plate(window, ox + *cx_s, oy + *cy_s, 148.0 * s * mul, 97.0 * s * mul, sp);
                            }
                        }

                        if !has_worker_svg {
                            for (_, sx, sy, _accent, is_hov) in &worker_diamonds {
                                let mul = if *is_hov { 1.0 + 0.10 * hov_t } else { 1.0 };
                                let sp = if *is_hov { &sprite_selected } else { &sprite_normal };
                                stamp_plate(window, ox + *sx, oy + *sy, 114.0 * s * mul, 75.0 * s * mul, sp);
                            }
                        }
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            // Orchestrator Root Overlay (culled if off-screen)
            .when(root_visible, |this| {
                this.child(
                    div()
                        .absolute()
                        .left(px(dx - overlay_w * 0.5))
                        .top(px(dy - overlay_h * 0.58))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.orch.drag = Some(DragMode::Orchestrator {
                                    start_x: ev.position.x.into(),
                                    start_y: ev.position.y.into(),
                                    orig_x: this.orch.root_x,
                                    orig_y: this.orch.root_y,
                                    moved: false,
                                });
                            }),
                        )
                        .child(
                            render_iso_plate(
                                "iso-orchestrator",
                                self.role_names.orchestrator.clone(),
                                "Root",
                                self.orch.root_avatar,
                                colors::signal_amber(),
                                root_dimmed,
                                scale * if root_hov { 1.0 + 0.08 * hov_t } else { 1.0 },
                                self.custom_svg_paths.orchestrator.as_deref(),
                            )
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                this.orch.hovered = if *hovered {
                                    Some(HoveredUnit::Orchestrator)
                                } else if this.orch.hovered == Some(HoveredUnit::Orchestrator) {
                                    None
                                } else {
                                    this.orch.hovered
                                };
                                cx.notify();
                            })),
                        ),
                )
            })
            // Visible Coordinator Clusters Only (Viewport Culled)
            .children(visible_cmds.into_iter().map(|c_idx| {
                let c = &self.orch.clusters[c_idx];
                let (cx_s, cy_s) = self.orch.world_to_screen(c.x, c.y);
                let is_exp = self.orch.expanded_cluster == Some(c_idx);
                let is_inactive = c.worker_indices.is_empty();
                let dimmed = (self.orch.expanded_cluster.is_some() && !is_exp) || (is_inactive && !is_exp);
                let is_hov = self.orch.hovered == Some(HoveredUnit::Coordinator(c_idx));
                let orig_x = c.x;
                let orig_y = c.y;

                div()
                    .absolute()
                    .left(px(cx_s - overlay_w * 0.5))
                    .top(px(cy_s - overlay_h * 0.58))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.orch.drag = Some(DragMode::Coordinator {
                                idx: c_idx,
                                start_x: ev.position.x.into(),
                                start_y: ev.position.y.into(),
                                orig_x,
                                orig_y,
                                moved: false,
                            });
                        }),
                    )
                    .child(
                        render_iso_plate(
                            ("iso-cmd", c_idx),
                            c.name.clone(),
                            c.count_badge.clone(),
                            c.avatar,
                            c.accent,
                            dimmed,
                            scale * if is_hov { 1.0 + 0.08 * hov_t } else { 1.0 },
                            self.custom_svg_paths.coordinator.as_deref(),
                        )
                        .on_hover(cx.listener(move |this, hovered, _, cx| {
                            this.orch.hovered = if *hovered {
                                Some(HoveredUnit::Coordinator(c_idx))
                            } else if this.orch.hovered == Some(HoveredUnit::Coordinator(c_idx)) {
                                None
                            } else {
                                this.orch.hovered
                            };
                            cx.notify();
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let was_dragged = matches!(
                                this.orch.drag,
                                Some(DragMode::Coordinator { moved: true, .. })
                            );
                            if !was_dragged {
                                let anim_id = this.orch.semantic_zoom_to(c_idx);
                                this.run_camera_anim(anim_id, cx);
                                cx.notify();
                            }
                        })),
                    )
            }))
            // Level 1 Progressive Disclosure: Only expanded Coordinator's visible Workers appear!
            .children(worker_nodes.into_iter().map(|(w_idx, sx, sy, accent, is_hov)| {
                let s = &self.workers[w_idx];
                div()
                    .absolute()
                    .left(px(sx - overlay_w * 0.5))
                    .top(px(sy - overlay_h * 0.58))
                    .child(
                        render_iso_plate(
                            ("iso-worker", w_idx),
                            s.code.clone(),
                            s.backend,
                            s.avatar,
                            accent,
                            false,
                            scale * 0.9 * if is_hov { 1.0 + 0.09 * hov_t } else { 1.0 },
                            self.custom_svg_paths.worker.as_deref(),
                        )
                        .on_hover(cx.listener(move |this, hovered, _, cx| {
                            this.orch.hovered = if *hovered {
                                Some(HoveredUnit::Worker(w_idx))
                            } else if this.orch.hovered == Some(HoveredUnit::Worker(w_idx)) {
                                None
                            } else {
                                this.orch.hovered
                            };
                            cx.notify();
                        }))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(OpenWorkerEvent(w_idx));
                        })),
                    )
            }))
            // Compact Hover Status Popover (Info on Ask / Hover)
            .when_some(self.orch.hovered, |this, hov| {
                let (px_x, px_y, title, detail, accent) = match hov {
                    HoveredUnit::Orchestrator => (
                        dx,
                        dy - 58.0 * s,
                        "Orchestrator · Root Consensus".to_string(),
                        format!(
                            "Coordinating {} Coordinators & {} active Workers",
                            self.orch.clusters.len(),
                            self.workers.len()
                        ),
                        colors::signal_amber(),
                    ),
                    HoveredUnit::Coordinator(idx) => {
                        let c = &self.orch.clusters[idx];
                        let (cx_s, cy_s) = self.orch.world_to_screen(c.x, c.y);
                        (
                            cx_s,
                            cy_s - 56.0 * s,
                            format!("{} · {} workers", c.name, c.worker_indices.len()),
                            if c.worker_indices.is_empty() {
                                "Idle domain coordinator ready for dispatch".to_string()
                            } else {
                                format!("{} active workers streaming telemetry", c.worker_indices.len())
                            },
                            c.accent,
                        )
                    }
                    HoveredUnit::Worker(w_idx) => {
                        let st = &self.workers[w_idx];
                        let pos = self
                            .orch
                            .expanded_cluster
                            .and_then(|eid| {
                                self.orch
                                    .worker_world_positions(eid)
                                    .into_iter()
                                    .find(|(id, _, _)| *id == w_idx)
                            });
                        let (sx, sy) = pos
                            .map(|(_, wx, wy)| self.orch.world_to_screen(wx, wy))
                            .unwrap_or((dx, dy));
                        let accent = if st.is_conflict && !self.conflict_resolved {
                            colors::signal_crimson_fg()
                        } else if st.is_ready {
                            colors::signal_green()
                        } else {
                            colors::signal_amber()
                        };
                        (
                            sx,
                            sy - 52.0 * s,
                            format!("{} · {} (+{}/-{})", st.code, st.backend, st.additions, st.deletions),
                            st.title.to_string(),
                            accent,
                        )
                    }
                };

                this.child(
                    v_flex()
                        .absolute()
                        .left(px((px_x - 135.0).max(14.0)))
                        .top(px((px_y - 54.0 - 6.0 * hov_t).max(52.0)))
                        .w(px(270.0))
                        .px(px(12.0))
                        .py(px(9.0))
                        .gap(px(3.0))
                        .rounded(radius::CARD)
                        .bg(rgba(0x18181ef5))
                        .border_1()
                        .border_color(colors::border_card())
                        .shadow_lg()
                        .child(
                            h_flex()
                                .gap(px(6.0))
                                .items_center()
                                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(accent))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(colors::text_primary())
                                        .truncate()
                                        .child(title),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(colors::text_secondary())
                                .child(detail),
                        ),
                )
            })
            // Top-Left Quiet Breadcrumb Pill
            .child(
                div()
                    .absolute()
                    .top(px(14.0))
                    .left(px(14.0))
                    .child(match self.orch.expanded_cluster {
                        Some(exp_idx) => {
                            let name = self.orch.clusters[exp_idx].name.clone();
                            h_flex()
                                .id("orch-back-all")
                                .gap(px(6.0))
                                .items_center()
                                .px(px(12.0))
                                .py(px(6.0))
                                .rounded(radius::CONTROL)
                                .bg(rgba(0x18181de6))
                                .border_1()
                                .border_color(colors::border_card())
                                .cursor_pointer()
                                .hover(|s| s.bg(colors::bg_elevated()))
                                .text_xs()
                                .text_color(colors::text_primary())
                                .child(format!("← All Coordinators  /  {}", name))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.orch.expanded_cluster = None;
                                    let anim_id = this.orch.reset_camera();
                                    this.run_camera_anim(anim_id, cx);
                                    cx.notify();
                                }))
                                .into_any_element()
                        }
                        None => div()
                            .px(px(12.0))
                            .py(px(6.0))
                            .rounded(radius::CONTROL)
                            .bg(rgba(0x18181dd9))
                            .border_1()
                            .border_color(colors::border_subtle())
                            .text_xs()
                            .text_color(colors::text_secondary())
                            .child("Click a Coordinator to zoom in · Drag nodes to arrange")
                            .into_any_element(),
                    }),
            )
            // Bottom-Left Tactical Minimap (Click to reset camera overview)
            .child(
                div()
                    .id("orch-minimap")
                    .absolute()
                    .bottom(px(14.0))
                    .left(px(14.0))
                    .cursor_pointer()
                    .child(render_minimap(&self.orch))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.orch.expanded_cluster = None;
                        let anim_id = this.orch.reset_camera();
                        this.run_camera_anim(anim_id, cx);
                        cx.notify();
                    })),
            )
            // Bottom-Right Canvas Controls (Auto-Align & Zoom)
            .child(
                h_flex()
                    .absolute()
                    .bottom(px(14.0))
                    .right(px(14.0))
                    .gap(px(4.0))
                    .items_center()
                    .p(px(4.0))
                    .rounded(radius::CONTROL)
                    .bg(rgba(0x18181de8))
                    .border_1()
                    .border_color(colors::border_card())
                    .child(
                        div()
                            .id("orch-align")
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(radius::PILL)
                            .cursor_pointer()
                            .hover(|s| s.bg(colors::bg_elevated()))
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(colors::text_primary())
                            .child("Auto-Align")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let anim_id = this.orch.auto_align();
                                this.run_camera_anim(anim_id, cx);
                                cx.notify();
                            })),
                    )
                    .child(div().w(px(1.0)).h(px(16.0)).bg(colors::border_subtle()))
                    .child(
                        div()
                            .id("orch-zoom-out")
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(radius::PILL)
                            .cursor_pointer()
                            .hover(|s| s.bg(colors::bg_elevated()))
                            .text_xs()
                            .text_color(colors::text_secondary())
                            .tooltip(|_, cx| cx.new(|_| Tooltip::new("Zoom Out")).into())
                            .child("−")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let anim_id = this.orch.step_zoom(-0.15);
                                this.run_camera_anim(anim_id, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("orch-zoom-reset")
                            .px(px(6.0))
                            .py(px(5.0))
                            .rounded(radius::PILL)
                            .cursor_pointer()
                            .hover(|s| s.bg(colors::bg_elevated()))
                            .text_xs()
                            .text_color(colors::text_muted())
                            .tooltip(|_, cx| cx.new(|_| Tooltip::new("Reset Zoom")).into())
                            .child(self.orch.zoom_label.clone())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let anim_id = this.orch.reset_camera();
                                this.run_camera_anim(anim_id, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("orch-zoom-in")
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(radius::PILL)
                            .cursor_pointer()
                            .hover(|s| s.bg(colors::bg_elevated()))
                            .text_xs()
                            .text_color(colors::text_secondary())
                            .tooltip(|_, cx| cx.new(|_| Tooltip::new("Zoom In")).into())
                            .child("+")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let anim_id = this.orch.step_zoom(0.15);
                                this.run_camera_anim(anim_id, cx);
                                cx.notify();
                            })),
                    ),
            )
    }
}

impl BellonaApp {
    fn render_worker_detail(&self, idx: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.workers[idx];

        let tab_btn = |id: &'static str, label: &'static str, tab: DetailTab, cx: &mut Context<Self>| {
            let active = self.detail_tab == tab;
            div()
                .id(id)
                .px(px(12.0))
                .py(px(6.0))
                .rounded(radius::PILL)
                .cursor_pointer()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .when(active, |this| this.bg(rgb(0x282830)).text_color(colors::text_primary()))
                .when(!active, |this| {
                    this.text_color(colors::text_muted())
                        .hover(|h| h.text_color(colors::text_primary()))
                })
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.detail_tab = tab;
                    cx.notify();
                }))
        };

        v_flex()
            .size_full()
            .p(px(20.0))
            .gap(px(14.0))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .pb(px(12.0))
                    .border_b_1()
                    .border_color(colors::border_subtle())
                    .child(
                        h_flex()
                            .gap(px(10.0))
                            .items_center()
                            .child(
                                div()
                                    .id("back-home")
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(radius::PILL)
                                    .bg(colors::bg_card())
                                    .border_1()
                                    .border_color(colors::border_card())
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(colors::text_secondary())
                                    .hover(|h| h.bg(colors::bg_elevated()))
                                    .child("← Back to Map")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_rail = RailTab::Orchestrator;
                                        this.main_view = MainView::OrchestratorMap;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                v_flex()
                                    .gap(px(2.0))
                                    .child(
                                        h_flex()
                                            .gap(px(8.0))
                                            .items_center()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(colors::text_primary())
                                                    .child(s.code.clone()),
                                            )
                                            .child(
                                                div()
                                                    .id("cycle-avatar")
                                                    .px(px(7.0))
                                                    .py(px(2.0))
                                                    .rounded(radius::BADGE)
                                                    .bg(colors::bg_elevated())
                                                    .cursor_pointer()
                                                    .hover(|h| h.bg(colors::bg_hover()))
                                                    .text_xs()
                                                    .text_color(colors::text_secondary())
                                                    .child(format!("Unit: {}", s.avatar.label()))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some(worker) = Arc::make_mut(&mut this.workers).get_mut(idx) {
                                                            worker.avatar = worker.avatar.next();
                                                        }
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .px(px(7.0))
                                                    .py(px(2.0))
                                                    .rounded(radius::BADGE)
                                                    .bg(colors::bg_elevated())
                                                    .text_xs()
                                                    .text_color(colors::text_secondary())
                                                    .child(s.backend),
                                            )
                                            .when_some(s.lease, |this, lease| {
                                                this.child(
                                                    div()
                                                        .px(px(7.0))
                                                        .py(px(2.0))
                                                        .rounded(radius::BADGE)
                                                        .bg(rgb(0x2c2416))
                                                        .text_xs()
                                                        .text_color(colors::signal_amber())
                                                        .child(lease),
                                                )
                                            }),
                                    )
                                    .child(div().text_xs().text_color(colors::text_muted()).child(s.title)),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .id("run-live-check")
                                    .px(px(12.0))
                                    .py(px(7.0))
                                    .rounded(radius::PILL)
                                    .bg(colors::bg_elevated())
                                    .border_1()
                                    .border_color(colors::border_card())
                                    .cursor_pointer()
                                    .hover(|h| h.bg(colors::bg_hover()))
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(colors::text_primary())
                                    .child(if self.live_running {
                                        "Running Check..."
                                    } else {
                                        "Run Live Check"
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let code = this.workers[idx].code.to_string();
                                        this.run_live_worker_check(code, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id("action-approve")
                                    .px(px(14.0))
                                    .py(px(7.0))
                                    .rounded(radius::PILL)
                                    .bg(if s.is_conflict && !self.conflict_resolved {
                                        colors::signal_crimson()
                                    } else {
                                        rgb(0x2563eb)
                                    })
                                    .cursor_pointer()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors::text_primary())
                                    .child(if s.is_conflict && !self.conflict_resolved {
                                        "Rebase onto worker-03"
                                    } else {
                                        "Approve & Queue to Epic"
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let code = this.workers[idx].code.to_string();
                                        if idx == 3 {
                                            this.conflict_resolved = true;
                                            let _ = this.engine.resolve_conflict(&code);
                                        } else {
                                            this.evidence_approved = true;
                                            let _ = this.engine.approve_worker(&code);
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                SquircleCard::new()
                    .corner(radius::CARD)
                    .padding(px(0.0))
                    .child(
                        v_flex()
                            .w_full()
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .px(px(14.0))
                                    .py(px(10.0))
                                    .border_b_1()
                                    .border_color(colors::border_subtle())
                                    .bg(colors::bg_sidebar())
                                    .child(
                                        h_flex()
                                            .gap(px(6.0))
                                            .child(tab_btn("tab-diff", "Diff", DetailTab::Diff, cx))
                                            .child(tab_btn("tab-pty", "Live PTY", DetailTab::Pty, cx))
                                            .child(tab_btn("tab-ev", "Evidence Card", DetailTab::Evidence, cx)),
                                    )
                                    .child(
                                        h_flex()
                                            .gap(px(8.0))
                                            .text_xs()
                                            .child(div().text_color(colors::text_muted()).child(s.diff_file))
                                            .child(div().text_color(colors::signal_green()).child(format!("+{}", s.additions)))
                                            .child(div().text_color(colors::signal_crimson_fg()).child(format!("-{}", s.deletions))),
                                    ),
                            )
                            .child(match self.detail_tab {
                                DetailTab::Diff => v_flex()
                                    .w_full()
                                    .p(px(14.0))
                                    .gap(px(4.0))
                                    .children(s.diff_lines.iter().map(|(is_add, is_del, line)| {
                                        let (bg, fg) = if *is_add {
                                            (colors::signal_green_bg(), colors::signal_green())
                                        } else if *is_del {
                                            (colors::signal_crimson_bg(), colors::signal_crimson_fg())
                                        } else {
                                            (colors::bg_card(), colors::text_secondary())
                                        };
                                        div()
                                            .w_full()
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(radius::BADGE)
                                            .bg(bg)
                                            .text_xs()
                                            .text_color(fg)
                                            .child(*line)
                                    }))
                                    .into_any_element(),
                                DetailTab::Pty => {
                                    let lines: Vec<SharedString> = if self.live_pty_log.is_empty() {
                                        s.pty_lines.iter().map(|&l| SharedString::from(l)).collect()
                                    } else {
                                        self.live_pty_log.clone()
                                    };
                                    v_flex()
                                        .w_full()
                                        .p(px(14.0))
                                        .gap(px(5.0))
                                        .when_some(self.live_tokens_saved, |this, saved| {
                                            this.child(
                                                div()
                                                    .px(px(10.0))
                                                    .py(px(5.0))
                                                    .mb(px(4.0))
                                                    .rounded(radius::BADGE)
                                                    .bg(colors::signal_green_bg())
                                                    .text_xs()
                                                    .text_color(colors::signal_green())
                                                    .child(format!(
                                                        "bellona-filter compressed LLM context: ~{} tokens saved",
                                                        saved
                                                    )),
                                            )
                                        })
                                        .children(lines.into_iter().map(|line| {
                                            let fg = if line.contains("ok") || line.contains("[done]") {
                                                colors::signal_green()
                                            } else if line.contains("overlap")
                                                || line.contains("DependencyRequest")
                                                || line.contains("[err]")
                                            {
                                                colors::signal_amber()
                                            } else {
                                                colors::text_secondary()
                                            };
                                            div().text_xs().text_color(fg).child(line)
                                        }))
                                        .into_any_element()
                                }
                                DetailTab::Evidence => v_flex()
                                    .w_full()
                                    .p(px(16.0))
                                    .gap(px(12.0))
                                    .child(
                                        div()
                                            .p(px(12.0))
                                            .rounded(radius::CONTROL)
                                            .bg(colors::bg_elevated())
                                            .border_1()
                                            .border_color(colors::border_subtle())
                                            .text_xs()
                                            .text_color(colors::text_primary())
                                            .child(s.evidence_summary),
                                    )
                                    .child(
                                        h_flex()
                                            .gap(px(10.0))
                                            .child(
                                                v_flex()
                                                    .flex_1()
                                                    .p(px(12.0))
                                                    .rounded(radius::CONTROL)
                                                    .bg(colors::bg_sidebar())
                                                    .border_1()
                                                    .border_color(colors::border_subtle())
                                                    .child(div().text_xs().text_color(colors::text_muted()).child("OS Sandbox"))
                                                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(colors::signal_green()).child("Seatbelt Enforced")),
                                            )
                                            .child(
                                                v_flex()
                                                    .flex_1()
                                                    .p(px(12.0))
                                                    .rounded(radius::CONTROL)
                                                    .bg(colors::bg_sidebar())
                                                    .border_1()
                                                    .border_color(colors::border_subtle())
                                                    .child(div().text_xs().text_color(colors::text_muted()).child("Epic Integration"))
                                                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(colors::text_primary()).child("bellona/epic/cow-worktrees")),
                                            ),
                                    )
                                    .into_any_element(),
                            }),
                    ),
            )
    }
}

impl Render for BellonaApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let proj_name = self
            .active_project_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "workspace".into());
        let title_text = match self.main_view {
            MainView::Onboarding => format!("{proj_name} / Project Setup"),
            MainView::Chat => {
                if let Some(t) = self.chat_view.read(cx).active_thread_title() {
                    format!("{proj_name} / Chat / {t}")
                } else {
                    format!("{proj_name} / Chat")
                }
            }
            MainView::OrchestratorMap => {
                let role = self
                    .project_config
                    .as_ref()
                    .map(|c| c.roles.orchestrator.as_str())
                    .unwrap_or("Orchestrator");
                format!("{proj_name} / {role}")
            }
            MainView::WorkerDetail(i) => self
                .workers
                .get(i)
                .map(|w| format!("{proj_name} / {} — {}", w.code, w.domain))
                .unwrap_or_else(|| format!("{proj_name} / Worker")),
            MainView::Ide => format!("{proj_name} / IDE"),
        };

        v_flex()
            .size_full()
            .bg(colors::bg_frame())
            .text_color(colors::text_primary())
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.modifiers.platform && ev.keystroke.key == "b" {
                    this.sidebar_collapsed = !this.sidebar_collapsed;
                    cx.notify();
                }
            }))
            .child(
                TitleBar::new()
                    .bg(colors::bg_frame())
                    .border_b_0()
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .pr(px(14.0))
                            .child(
                                h_flex()
                                    .gap(px(10.0))
                                    .items_center()
                                    .when(self.sidebar_collapsed, |this| {
                                        this.child(
                                            IconButton::new("expand-sb", IconName::PanelLeft, "Expand Sidebar")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.sidebar_collapsed = false;
                                                    cx.notify();
                                                })),
                                        )
                                    })
                                    .child(div().text_xs().font_weight(FontWeight::MEDIUM).text_color(colors::text_secondary()).child(title_text))
                                    .child(
                                        div()
                                            .px(px(7.0))
                                            .py(px(2.0))
                                            .rounded(radius::BADGE)
                                            .bg(colors::bg_card())
                                            .border_1()
                                            .border_color(colors::border_subtle())
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if self.current_fps >= 55 {
                                                colors::signal_green()
                                            } else if self.current_fps >= 25 {
                                                colors::signal_amber()
                                            } else {
                                                colors::signal_crimson_fg()
                                            })
                                            .child(format!("{} FPS", self.current_fps)),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .id("theme-cycle-btn")
                                            .cursor_pointer()
                                            .px(px(8.0))
                                            .py(px(2.0))
                                            .rounded(radius::BADGE)
                                            .bg(colors::bg_card())
                                            .border_1()
                                            .border_color(colors::border_subtle())
                                            .text_size(px(11.0))
                                            .text_color(colors::text_secondary())
                                            .hover(|s| s.bg(colors::bg_hover()).text_color(colors::text_primary()))
                                            .child(format!("Theme: {}", theme::active_theme().label()))
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                theme::set_theme(theme::active_theme().next());
                                                theme::sync_gpui_kit_theme(cx);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id("open-onboarding-btn")
                                            .cursor_pointer()
                                            .px(px(8.0))
                                            .py(px(2.0))
                                            .rounded(radius::BADGE)
                                            .bg(colors::bg_card())
                                            .border_1()
                                            .border_color(colors::border_subtle())
                                            .text_size(px(11.0))
                                            .text_color(colors::text_secondary())
                                            .hover(|s| s.bg(colors::bg_hover()).text_color(colors::text_primary()))
                                            .child("Setup")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.main_view = MainView::Onboarding;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id("quit-bellona-btn")
                                            .cursor_pointer()
                                            .px(px(8.0))
                                            .py(px(2.0))
                                            .rounded(radius::BADGE)
                                            .bg(colors::bg_card())
                                            .border_1()
                                            .border_color(colors::border_subtle())
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(colors::text_secondary())
                                            .hover(|s| s.bg(colors::bg_hover()).text_color(colors::text_primary()))
                                            .child("Quit")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let _ = this.engine.store.checkpoint_wal();
                                                cx.quit();
                                            })),
                                    ),
                            ),
                    ),
            )
            // Floating Squircle Islands Layout (CodeRabbit-style)
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .gap(px(8.0))
                    .pr(px(8.0))
                    .pb(px(8.0))
                    .overflow_hidden()
                    .child(self.render_rail(cx))
                    .when(
                        !self.sidebar_collapsed
                            && self.main_view != MainView::Ide
                            && self.main_view != MainView::Onboarding,
                        |this| this.child(self.render_sidebar(cx)),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .h_full()
                            .rounded(radius::ISLAND)
                            .bg(colors::bg_base())
                            .border_1()
                            .border_color(colors::border_subtle())
                            .overflow_hidden()
                            .when(self.main_view != MainView::Chat, |el| el.child(DotGridCanvas))
                            .child(match self.main_view {
                                MainView::Onboarding => self.onboarding_view.clone().into_any_element(),
                                MainView::Chat => self.chat_view.clone().into_any_element(),
                                MainView::OrchestratorMap => self.orch_view.clone().into_any_element(),
                                MainView::WorkerDetail(i) => self.render_worker_detail(i, cx).into_any_element(),
                                MainView::Ide => self.ide_view.clone().into_any_element(),
                            }),
                    ),
            )
    }
}

fn main() {
    let repo_root = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let engine = Arc::new(
        CoreEngine::open_workspace(&repo_root).expect("failed to initialize bellona-core engine"),
    );

    gpui_kit::application()
        .with_assets(AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            theme::sync_gpui_kit_theme(cx);

            let mut opts = WindowOptions {
                titlebar: Some(TitleBar::title_bar_options()),
                ..WindowOptions::default()
            };
            opts.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1280.0), px(820.0)),
                cx,
            )));

            let engine_for_win = engine.clone();
            gpui_kit::open_window(opts, cx, |window, cx| {
                let app = cx.new(|cx| BellonaApp::new(engine_for_win, window, cx));
                cx.new(|cx| Root::new(app, window, cx))
            })
            .expect("failed to open Bellona window");
        });
}
