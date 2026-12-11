mod components;
mod ide;
mod orchestrator;

use std::sync::Arc;
use std::time::{Duration, Instant};

use bellona_core::{CoreEngine, WorkerEvent};
use components::{
    ActionCard, DomainHeader, DotGridCanvas, PillChip, RailButton, SidebarRow, SquircleCard,
    colors, radius,
};
use gpui_kit::assets::{AllAssets, IconName};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Theme, ThemeMode, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ide::IdeWorkspace;
use orchestrator::{
    DragMode, HoveredUnit, IsoGridCanvas, OrchestratorState, UnitAvatar, render_iso_plate,
    render_minimap,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum RailTab {
    Command,
    Orchestrator,
    Editor,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MainView {
    Home,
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
    conflict_resolved: bool,
    fps_frames: u32,
    fps_window_start: Instant,
}

impl EventEmitter<OpenWorkerEvent> for OrchestratorView {}
impl EventEmitter<FpsUpdatedEvent> for OrchestratorView {}

impl OrchestratorView {
    fn new(workers: Arc<Vec<WorkerItem>>, cx: &mut Context<Self>) -> Self {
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
            orch: OrchestratorState::new(),
            workers,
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
    prompt_input: Entity<InputState>,
    orch_view: Entity<OrchestratorView>,
    ide_view: Entity<IdeWorkspace>,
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

        let prompt_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Describe a task to route across Coordinators...")
        });

        let sub = cx.subscribe_in(&prompt_input, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.dispatch_prompt(window, cx);
            }
        });

        let mut workers = vec![
            WorkerItem {
                code: "worker-001".into(),
                title: "Implement APFS clonefile() CoW worktree isolation",
                domain: "CORE ENGINE",
                backend: "Claude Code",
                avatar: UnitAvatar::Shield,
                is_conflict: false,
                is_ready: true,
                lease: Some("fs:lease:Cargo.toml"),
                diff_file: "crates/bellona-core/src/worktree.rs",
                additions: 148,
                deletions: 31,
                diff_lines: vec![
                    (false, false, "pub fn provision_worker_worktree(base: &str, task_id: &str) -> Result<PathBuf> {"),
                    (false, true, "-   let repo = git2::Repository::open(\".\")?;"),
                    (false, true, "-   symlink_shared_target_dir(&worktree_path)?;"),
                    (true, false, "+   Command::new(\"git\").args([\"worktree\", \"add\", \"--detach\", &wt_str, base]).status()?;"),
                    (true, false, "+   clone_build_cache_cow(Path::new(\"target\"), &worktree_path.join(\"target\"))?;"),
                    (true, false, "+   enforce_glob_scope(&worktree_path, &coordinator.domain_glob_scope)?;"),
                    (false, false, "    Ok(worktree_path)"),
                    (false, false, "}"),
                ],
                pty_lines: vec![
                    "$ cargo test -p bellona-core worktree::tests -- --nocapture",
                    "running 4 tests",
                    "test worktree::tests::apfs_clonefile_zero_lock ... ok (11ms)",
                    "test worktree::tests::glob_diff_gate_blocks_out_of_scope ... ok (4ms)",
                    "test worktree::tests::merge_tree_dry_run_clean ... ok (8ms)",
                    "test worktree::tests::seatbelt_profile_restricts_home ... ok (6ms)",
                    "test result: ok. 4 passed; 0 failed; finished in 0.29s",
                    "[bellona-mcp] Emitted EvidenceCard #04 -> Verify Coordinator",
                ],
                evidence_summary: "All 14 unit + Seatbelt sandbox tests passed. Zero out-of-glob writes. Ready to dock onto bellona/epic/cow-worktrees.",
            },
            WorkerItem {
                code: "worker-002".into(),
                title: "Materialize SQLite WAL token/cost rollups",
                domain: "CORE ENGINE",
                backend: "Rust Loop",
                avatar: UnitAvatar::Bot,
                is_conflict: false,
                is_ready: false,
                lease: None,
                diff_file: "crates/bellona-core/src/state.rs",
                additions: 94,
                deletions: 12,
                diff_lines: vec![
                    (false, false, "pub fn query_epic_spend_usd(&self, epic_id: Uuid) -> Result<f64> {"),
                    (true, false, "+   self.conn.query_row("),
                    (true, false, "+       \"SELECT COALESCE(SUM(cost_usd), 0.0) FROM token_ledger WHERE epic_id = ?1\","),
                    (true, false, "+       [epic_id.to_string()], |row| row.get(0)"),
                    (true, false, "+   )"),
                    (false, false, "}"),
                ],
                pty_lines: vec![
                    "$ cargo test -p bellona-core state::wal_recovery",
                    "test state::wal_recovery::resumes_interrupted_dag ... ok",
                    "test state::wal_recovery::json_each_cost_rollup_under_2ms ... ok",
                    "test state::wal_recovery::lease_expiry_reclaims_lock ... running...",
                ],
                evidence_summary: "SQLite WAL rollup queries executing in 1.4ms; idle RSS at 54.2 MB (target < 80 MB).",
            },
            WorkerItem {
                code: "worker-003".into(),
                title: "Add Epic Merge Rail & HierarchyEvent::MergeTreePreview",
                domain: "UI SHELL",
                backend: "Codex CLI",
                avatar: UnitAvatar::Terminal,
                is_conflict: false,
                is_ready: false,
                lease: Some("ContractProposal #12"),
                diff_file: "crates/bellona-ui/src/epic_rail.rs",
                additions: 210,
                deletions: 64,
                diff_lines: vec![
                    (false, false, "pub fn render_epic_rail(epic: &EpicState, cx: &mut Context<Self>) -> impl IntoElement {"),
                    (true, false, "+   let clean = epic.merge_tree_clean;"),
                    (true, false, "+   h_flex().gap_2().px_3().py_1p5().border_b_1()"),
                    (true, false, "+       .child(epic.branch_name.clone())"),
                    (false, false, "}"),
                ],
                pty_lines: vec![
                    "[codex] Inspecting crates/bellona-ui/src/epic_rail.rs",
                    "[bellona-mcp] Raised DependencyRequest -> UI Shell Coordinator",
                    "[broker] ContractProposal #12 ACKed — rebasing onto worker-01 stub...",
                ],
                evidence_summary: "ContractProposal #12 acknowledged between UI Shell Coordinator and Core Engine Coordinator.",
            },
            WorkerItem {
                code: "worker-004".into(),
                title: "macOS Menu Bar background lifecycle & close hook",
                domain: "UI SHELL",
                backend: "Claude Code",
                avatar: UnitAvatar::Sword,
                is_conflict: true,
                is_ready: false,
                lease: None,
                diff_file: "crates/bellona-ui/src/main.rs",
                additions: 116,
                deletions: 19,
                diff_lines: vec![
                    (false, false, "pub fn install_macos_close_hook(window: &mut Window, cx: &mut App) {"),
                    (true, false, "+   // Hide window to macOS NSStatusItem menu bar; keep tokio::sync bus alive"),
                    (true, false, "+   window.on_should_close(|_, cx| { cx.hide(); false });"),
                    (false, false, "}"),
                ],
                pty_lines: vec![
                    "$ cargo check -p bellona-ui",
                    "    Finished `dev` profile target(s) in 0.84s",
                    "[merge-tree] Dry-run against bellona/epic/cow-worktrees detected overlap:",
                    "  crates/bellona-ui/src/main.rs (lines 24-31: window close lifecycle)",
                    "[orchestrator] Queued REBASE_ONTO directive after worker-03 lands",
                ],
                evidence_summary: "git merge-tree --write-tree flagged symbol overlap in main.rs with worker-03. Orchestrator proposes REBASE_ONTO.",
            },
        ];

        // Populate 461 additional workers (total 465 workers: 30-32 per Coordinator across 15 Coordinators)
        let backends = ["Claude Code", "Codex CLI", "Gemini CLI", "Rust Loop"];
        let avatars = [
            UnitAvatar::Shield,
            UnitAvatar::Sword,
            UnitAvatar::Terminal,
            UnitAvatar::Bot,
            UnitAvatar::Zap,
        ];
        for i in 4..465 {
            let code: SharedString = format!("worker-{:03}", i + 1).into();
            workers.push(WorkerItem {
                code,
                title: "Isolated CoW worktree subtask streaming telemetry",
                domain: "COORDINATOR",
                backend: backends[i % backends.len()],
                avatar: avatars[i % avatars.len()],
                is_conflict: false,
                is_ready: i % 3 == 0,
                lease: None,
                diff_file: "crates/bellona-core/src/lib.rs",
                additions: 24 + (i * 7) % 80,
                deletions: 4 + (i * 3) % 20,
                diff_lines: vec![
                    (false, false, "pub async fn emit_worker_telemetry(bus: &HierarchyBus) -> Result<()> {"),
                    (true, false, "+   bus.publish(HierarchyEvent::WorkerStatusChanged { task_id, status });"),
                    (false, false, "}"),
                ],
                pty_lines: vec![
                    "$ cargo test --lib",
                    "test result: ok. 6 passed; 0 failed",
                    "[bellona-mcp] Heartbeat + diff stats sent upward to Coordinator",
                ],
                evidence_summary: "Isolated Seatbelt worktree checks passed; reporting telemetry upward to Coordinator.",
            });
        }

        let domains: Vec<DomainGroup> = engine
            .domains
            .iter()
            .enumerate()
            .map(|(idx, d)| {
                let worker_indices = match idx {
                    0 => vec![0, 1],
                    1 => vec![2, 3],
                    _ => vec![],
                };
                DomainGroup {
                    name: format!("{} — {}", d.name.to_uppercase(), d.glob_scope).into(),
                    count_label: format!("{}", worker_indices.len()).into(),
                    worker_indices,
                }
            })
            .collect();

        let app_icon = Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/bellona-icon.png").to_vec(),
        ));

        let workers = Arc::new(workers);
        let orch_view = cx.new(|cx| OrchestratorView::new(workers.clone(), cx));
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
            active_rail: RailTab::Command,
            sidebar_collapsed: false,
            main_view: MainView::Home,
            detail_tab: DetailTab::Diff,
            expanded_domains: vec![true; domains.len()],
            workers,
            domains,
            prompt_input,
            orch_view,
            ide_view,
            current_fps: 60,
            live_pty_log: Vec::new(),
            live_tokens_saved: None,
            live_running: false,
            conflict_resolved: false,
            evidence_approved: false,
            _subscriptions: vec![sub, orch_sub, fps_sub],
        }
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

    fn dispatch_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.prompt_input.read(cx).value().trim().to_string();
        if !text.is_empty() {
            let _ = self.engine.dispatch_epic(&text);
            self.prompt_input.update(cx, |input, cx| {
                input.set_value("", window, cx);
            });
            self.active_rail = RailTab::Orchestrator;
            self.main_view = MainView::OrchestratorMap;
            cx.notify();
        }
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
                            .child(
                                img(self.app_icon.clone())
                                    .size_full()
                                    .object_fit(ObjectFit::Cover),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_rail = RailTab::Command;
                                this.main_view = MainView::Home;
                                cx.notify();
                            })),
                    )
                    .child(div().h(px(4.0)))
                    .child(
                        RailButton::new("rail-command", IconName::CodeXml)
                            .active(self.active_rail == RailTab::Command)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_rail = RailTab::Command;
                                this.main_view = MainView::Home;
                                cx.notify();
                            })),
                    )
                    .child(
                        RailButton::new("rail-orchestrator", IconName::GitMerge)
                            .active(self.active_rail == RailTab::Orchestrator)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_rail = RailTab::Orchestrator;
                                this.main_view = MainView::OrchestratorMap;
                                cx.notify();
                            })),
                    )
                    .child(
                        RailButton::new("rail-editor", IconName::Code)
                            .active(self.active_rail == RailTab::Editor)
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
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_rail = RailTab::Settings;
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w(px(264.0))
            .h_full()
            .flex_shrink_0()
            .rounded(radius::PANEL)
            .bg(colors::bg_sidebar())
            .border_1()
            .border_color(colors::border_subtle())
            .overflow_hidden()
            .justify_between()
            .child(
                v_flex()
                    .w_full()
                    .px(px(12.0))
                    .pt(px(12.0))
                    .gap(px(4.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .pb(px(8.0))
                            .px(px(4.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors::text_primary())
                                    .child("Command"),
                            )
                            .child(
                                h_flex()
                                    .gap(px(4.0))
                                    .items_center()
                                    .child(
                                        div()
                                            .id("sb-new")
                                            .p(px(5.0))
                                            .rounded(radius::PILL)
                                            .cursor_pointer()
                                            .text_color(colors::text_muted())
                                            .text_size(px(14.0))
                                            .hover(|s| s.bg(colors::bg_hover()).text_color(colors::text_primary()))
                                            .child(IconName::Plus)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.active_rail = RailTab::Command;
                                                this.main_view = MainView::Home;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id("sb-collapse")
                                            .p(px(5.0))
                                            .rounded(radius::PILL)
                                            .cursor_pointer()
                                            .text_color(colors::text_muted())
                                            .text_size(px(14.0))
                                            .hover(|s| s.bg(colors::bg_hover()).text_color(colors::text_primary()))
                                            .child(IconName::PanelLeft)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.sidebar_collapsed = true;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        SidebarRow::new("sb-running", IconName::Zap, "Running")
                            .icon_color(colors::signal_green())
                            .trailing("465"),
                    )
                    .child(SidebarRow::new("sb-worktrees", IconName::GitBranch, "CoW Worktrees").trailing("465"))
                    .child(
                        div()
                            .pt(px(12.0))
                            .px(px(6.0))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors::text_dim())
                            .child("WORKSPACE"),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(radius::PILL)
                            .bg(colors::bg_card())
                            .border_1()
                            .border_color(colors::border_subtle())
                            .child(
                                h_flex()
                                    .gap(px(8.0))
                                    .items_center()
                                    .child(div().text_color(colors::text_muted()).text_size(px(13.0)).child(IconName::Folder))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(colors::text_primary())
                                            .child("bellona"),
                                    ),
                            )
                            .child(div().text_xs().text_color(colors::text_muted()).child("main")),
                    )
                    .child(
                        div()
                            .pt(px(12.0))
                            .px(px(6.0))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors::text_dim())
                            .child("COORDINATORS"),
                    )
                    .children(self.domains.iter().enumerate().map(|(d_idx, dom)| {
                        let expanded = self.expanded_domains.get(d_idx).copied().unwrap_or(false);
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
                                    if let Some(v) = this.expanded_domains.get_mut(d_idx) {
                                        *v = !*v;
                                    }
                                    cx.notify();
                                })),
                            )
                            .when(expanded, |col| {
                                col.children(dom.worker_indices.iter().map(|&w_idx| {
                                    let s = &self.workers[w_idx];
                                    let selected = self.main_view == MainView::WorkerDetail(w_idx);
                                    let dot_color = if s.is_conflict && !self.conflict_resolved {
                                        colors::signal_crimson_fg()
                                    } else if s.is_ready {
                                        colors::signal_green()
                                    } else {
                                        colors::signal_amber()
                                    };
                                    h_flex()
                                        .id(("sb-worker", w_idx))
                                        .w_full()
                                        .items_center()
                                        .gap(px(8.0))
                                        .pl(px(22.0))
                                        .pr(px(8.0))
                                        .py(px(5.0))
                                        .rounded(radius::PILL)
                                        .cursor_pointer()
                                        .when(selected, |this| this.bg(colors::bg_elevated()))
                                        .hover(|st| st.bg(colors::bg_hover()))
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
                                                .child(format!("{} · {}", s.code, s.backend)),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.active_rail = RailTab::Orchestrator;
                                            this.main_view = MainView::WorkerDetail(w_idx);
                                            cx.notify();
                                        }))
                                }))
                            })
                    })),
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
                    .child(div().text_xs().text_color(colors::text_muted()).child("epic/cow-worktrees"))
                    .child(div().text_xs().text_color(colors::text_dim()).child("54 MB RSS")),
            )
    }

    fn render_home_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .px(px(28.0))
            .py(px(24.0))
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(660.0))
                    .gap(px(18.0))
                    .child(
                        v_flex()
                            .w_full()
                            .items_center()
                            .gap(px(14.0))
                            .child(
                                div()
                                    .text_size(px(28.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors::text_primary())
                                    .child("What do you want to build, Anit?"),
                            )
                            .child(
                                h_flex()
                                    .gap(px(8.0))
                                    .items_center()
                                    .child(div().text_xs().text_color(colors::text_muted()).mr(px(4.0)).child("Start with"))
                                    .child(PillChip::new("pill-gh", "GitHub Issue").icon(IconName::GitPullRequest))
                                    .child(PillChip::new("pill-spec", "Local Spec...").icon(IconName::FileText)),
                            ),
                    )
                    // Dictator Prompt Composer (Apple squircle outer radius 16px)
                    .child(
                        SquircleCard::new()
                            .corner(radius::ISLAND)
                            .padding(px(16.0))
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(16.0))
                                    .child(
                                        div()
                                            .w_full()
                                            .min_h(px(40.0))
                                            .child(Input::new(&self.prompt_input).appearance(false)),
                                    )
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .justify_between()
                                            .items_center()
                                            .child(
                                                h_flex()
                                                    .gap(px(10.0))
                                                    .items_center()
                                                    .child(div().text_color(colors::text_muted()).text_size(px(15.0)).child(IconName::Plus))
                                                    .child(
                                                        PillChip::new("scope-chip", "Auto-discovered domains")
                                                            .icon(IconName::Lock)
                                                            .trailing(IconName::ChevronDown),
                                                    ),
                                            )
                                            .child(
                                                h_flex()
                                                    .gap(px(8.0))
                                                    .items_center()
                                                    .child(PillChip::new("repo-chip", "bellona").elevated().icon(IconName::Folder))
                                                    .child(PillChip::new("branch-chip", "main").elevated().icon(IconName::GitBranch))
                                                    .child(
                                                        div()
                                                            .id("send-epic-btn")
                                                            .w(px(30.0))
                                                            .h(px(30.0))
                                                            .rounded(radius::PILL)
                                                            .bg(rgb(0x71717a))
                                                            .hover(|s| s.bg(rgb(0xa1a1aa)))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .cursor_pointer()
                                                            .text_color(colors::bg_base())
                                                            .text_size(px(14.0))
                                                            .child(IconName::ArrowUp)
                                                            .on_click(cx.listener(|this, _, window, cx| {
                                                                this.dispatch_prompt(window, cx);
                                                            })),
                                                    ),
                                            ),
                                    ),
                            ),
                    )
                    // Sandbox Info Banner
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(10.0))
                            .items_center()
                            .px(px(14.0))
                            .py(px(10.0))
                            .rounded(radius::CONTROL)
                            .bg(rgb(0x16161a))
                            .border_1()
                            .border_color(colors::border_subtle())
                            .child(div().text_color(colors::text_muted()).text_size(px(14.0)).child(IconName::ShieldCheck))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(colors::text_muted())
                                    .child("macOS Seatbelt sandbox & APFS clonefile() CoW worktrees active."),
                            ),
                    )
                    // START HERE Section
                    .child(
                        v_flex()
                            .w_full()
                            .gap(px(10.0))
                            .pt(px(4.0))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors::text_muted())
                                    .child("START HERE"),
                            )
                            .child(
                                ActionCard::new(
                                    "card-conflict",
                                    if self.conflict_resolved {
                                        "Rebased worker-04 onto bellona/epic/cow-worktrees"
                                    } else {
                                        "Resolve the symbol overlap in crates/bellona-ui/src/main.rs"
                                    },
                                    "worker-04 (Claude Code) · git merge-tree flagged overlap with worker-03",
                                    if self.conflict_resolved { "Inspect" } else { "Resolve" },
                                    if self.conflict_resolved { IconName::Check } else { IconName::GitBranch },
                                )
                                .icon_tone(
                                    if self.conflict_resolved { colors::signal_green_bg() } else { colors::signal_crimson_bg() },
                                    if self.conflict_resolved { colors::signal_green() } else { colors::signal_crimson_fg() },
                                )
                                .button_primary(!self.conflict_resolved)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.active_rail = RailTab::Orchestrator;
                                    this.main_view = MainView::WorkerDetail(3);
                                    this.detail_tab = DetailTab::Diff;
                                    cx.notify();
                                })),
                            )
                            .child(
                                ActionCard::new(
                                    "card-evidence",
                                    "Review Verify Evidence Card #04: APFS clonefile() CoW worktrees",
                                    "worker-01 · 14/14 tests passed · fs:lease:Cargo.toml",
                                    if self.evidence_approved { "Merged" } else { "Review" },
                                    IconName::ShieldCheck,
                                )
                                .icon_tone(colors::bg_elevated(), colors::signal_green())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.active_rail = RailTab::Orchestrator;
                                    this.main_view = MainView::WorkerDetail(0);
                                    this.detail_tab = DetailTab::Evidence;
                                    cx.notify();
                                })),
                            ),
                    ),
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
        let overlay_h = 92.0 * s;
        let (dx, dy) = self.orch.world_to_screen(self.orch.root_x, self.orch.root_y);
        let sprite_normal = self.orch.sprites.normal.clone();
        let sprite_selected = self.orch.sprites.selected.clone();
        let sprite_dimmed = self.orch.sprites.dimmed.clone();
        let pulse_t = self.orch.pulse_phase;
        let hov_t = self.orch.hover_progress;

        // Snapshot visible geometry (Viewport Culling: skip off-screen Coordinators/Workers)
        let mut cmd_edges: Vec<(f32, f32, f32, f32, Rgba, bool)> = Vec::with_capacity(self.orch.clusters.len());
        let mut cmd_diamonds: Vec<(f32, f32, Rgba, bool, bool, bool)> = Vec::with_capacity(self.orch.clusters.len());
        let mut visible_cmds: Vec<usize> = Vec::with_capacity(self.orch.clusters.len());
        for (i, c) in self.orch.clusters.iter().enumerate() {
            let (cx_s, cy_s) = self.orch.world_to_screen(c.x, c.y);
            let is_exp = self.orch.expanded_cluster == Some(i);
            let dimmed = self.orch.expanded_cluster.is_some() && !is_exp;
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
                            let mut pb = PathBuilder::stroke(px(1.6));
                            let sx = ox + *x1;
                            let sy = oy + *y1;
                            let ex = ox + *x2;
                            let ey = oy + *y2;
                            let mid_y = (sy + ey) * 0.5;
                            pb.move_to(point(px(sx), px(sy)));
                            pb.cubic_bezier_to(
                                point(px(ex), px(ey)),
                                point(px(sx), px(mid_y)),
                                point(px(ex), px(mid_y)),
                            );
                            if let Ok(path) = pb.build() {
                                let col: Hsla = if *dimmed {
                                    hsla(0.0, 0.0, 1.0, 0.10)
                                } else {
                                    let mut h: Hsla = (*accent).into();
                                    h.a = 0.42;
                                    h
                                };
                                window.paint_path(path, col);
                            }

                            if !*dimmed {
                                let t_dn = (pulse_t + (idx_e as f32) * 0.19) % 1.0;
                                let u = 1.0 - t_dn;
                                let px_dn = u * u * u * sx
                                    + 3.0 * u * u * t_dn * sx
                                    + 3.0 * u * t_dn * t_dn * ex
                                    + t_dn * t_dn * t_dn * ex;
                                let py_dn = u * u * u * sy
                                    + 3.0 * u * u * t_dn * mid_y
                                    + 3.0 * u * t_dn * t_dn * mid_y
                                    + t_dn * t_dn * t_dn * ey;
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
                                let v = 1.0 - t_up;
                                let px_up = v * v * v * sx
                                    + 3.0 * v * v * t_up * sx
                                    + 3.0 * v * t_up * t_up * ex
                                    + t_up * t_up * t_up * ex;
                                let py_up = v * v * v * sy
                                    + 3.0 * v * v * t_up * mid_y
                                    + 3.0 * v * t_up * t_up * mid_y
                                    + t_up * t_up * t_up * ey;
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

                        if root_visible {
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

                        for (_, sx, sy, _accent, is_hov) in &worker_diamonds {
                            let mul = if *is_hov { 1.0 + 0.10 * hov_t } else { 1.0 };
                            let sp = if *is_hov { &sprite_selected } else { &sprite_normal };
                            stamp_plate(window, ox + *sx, oy + *sy, 114.0 * s * mul, 75.0 * s * mul, sp);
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
                        .top(px(dy - overlay_h * 0.5))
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
                                "Orchestrator",
                                "Root",
                                self.orch.root_avatar,
                                colors::signal_amber(),
                                root_dimmed,
                                scale * if root_hov { 1.0 + 0.08 * hov_t } else { 1.0 },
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
                let dimmed = self.orch.expanded_cluster.is_some() && !is_exp;
                let is_hov = self.orch.hovered == Some(HoveredUnit::Coordinator(c_idx));
                let orig_x = c.x;
                let orig_y = c.y;

                div()
                    .absolute()
                    .left(px(cx_s - overlay_w * 0.5))
                    .top(px(cy_s - overlay_h * 0.5))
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
                            c.name,
                            c.count_badge.clone(),
                            c.avatar,
                            c.accent,
                            dimmed,
                            scale * if is_hov { 1.0 + 0.08 * hov_t } else { 1.0 },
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
                    .top(px(sy - overlay_h * 0.5))
                    .child(
                        render_iso_plate(
                            ("iso-worker", w_idx),
                            s.code.clone(),
                            s.backend,
                            s.avatar,
                            accent,
                            false,
                            scale * 0.9 * if is_hov { 1.0 + 0.09 * hov_t } else { 1.0 },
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
                        "Coordinating 15 Coordinators & 465 Workers on bellona/epic/cow-worktrees".to_string(),
                        colors::signal_amber(),
                    ),
                    HoveredUnit::Coordinator(idx) => {
                        let c = &self.orch.clusters[idx];
                        let (cx_s, cy_s) = self.orch.world_to_screen(c.x, c.y);
                        let msg = match idx {
                            0 => "Running APFS clonefile() CoW & SQLite WAL rollups (14/14 tests ok)",
                            1 => "1 symbol overlap in main.rs · ContractProposal #12 ACKed",
                            2 => "Seatbelt sandbox enforced · Evidence Card #04 ready to merge",
                            _ => "Streaming isolated CoW worktree diffs & bidirectional heartbeats",
                        };
                        (
                            cx_s,
                            cy_s - 56.0 * s,
                            format!("{} · {} workers", c.name, c.worker_indices.len()),
                            msg.to_string(),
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
                            let name = self.orch.clusters[exp_idx].name;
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
        let title_text = match self.main_view {
            MainView::Home => "New Epic".to_string(),
            MainView::OrchestratorMap => "Orchestrator · bellona/epic/cow-worktrees".to_string(),
            MainView::WorkerDetail(i) => format!("{} — {}", self.workers[i].code, self.workers[i].domain),
            MainView::Ide => "IDE · bellona (main)".to_string(),
        };

        v_flex()
            .size_full()
            .bg(colors::bg_frame())
            .text_color(colors::text_primary())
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
                                            div()
                                                .id("expand-sb")
                                                .p(px(5.0))
                                                .rounded(radius::PILL)
                                                .cursor_pointer()
                                                .text_color(colors::text_secondary())
                                                .text_size(px(14.0))
                                                .hover(|s| s.bg(colors::bg_hover()))
                                                .child(IconName::PanelLeft)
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
                                    .child(div().text_xs().text_color(colors::text_muted()).child("Orchestrator: claude-opus"))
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
                    .when(!self.sidebar_collapsed && self.main_view != MainView::Ide, |this| {
                        this.child(self.render_sidebar(cx))
                    })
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
                            .child(DotGridCanvas)
                            .child(match self.main_view {
                                MainView::Home => self.render_home_view(cx).into_any_element(),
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
                cx.new(|cx| BellonaApp::new(engine_for_win, window, cx))
            })
            .expect("failed to open Bellona window");
        });
}
