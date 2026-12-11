use std::collections::HashMap;
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command as StdCommand, Stdio};
use std::time::{Duration, Instant};

use bellona_core::{
    AI_DOMAIN_SCAN_PROMPT, DiscoveredDomain, ProjectConfig, RoleNames, RoleSvgPaths, RoutingRule,
    ai_discover_workspace_domains_streaming, discover_workspace_domains,
    generate_rule_suggestions_streaming, restyle_svg_with_ai_streaming,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::components::{IconButton, SquircleCard, colors, radius};
use crate::orchestrator::IsoGridCanvas;

pub struct OnboardingCompletedEvent(pub ProjectConfig);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OnboardingStep {
    InitialProvider,
    ProjectScan,
    AgentRules,
    SecurityCompression,
    RolesAndIcons,
    ReviewLaunch,
}

impl OnboardingStep {
    pub fn all() -> &'static [OnboardingStep] {
        &[
            OnboardingStep::InitialProvider,
            OnboardingStep::ProjectScan,
            OnboardingStep::AgentRules,
            OnboardingStep::SecurityCompression,
            OnboardingStep::RolesAndIcons,
            OnboardingStep::ReviewLaunch,
        ]
    }

    pub fn index(self) -> usize {
        match self {
            OnboardingStep::InitialProvider => 0,
            OnboardingStep::ProjectScan => 1,
            OnboardingStep::AgentRules => 2,
            OnboardingStep::SecurityCompression => 3,
            OnboardingStep::RolesAndIcons => 4,
            OnboardingStep::ReviewLaunch => 5,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            OnboardingStep::InitialProvider => "1. Initial AI",
            OnboardingStep::ProjectScan => "2. Project Scan",
            OnboardingStep::AgentRules => "3. Agent Rules",
            OnboardingStep::SecurityCompression => "4. Compression",
            OnboardingStep::RolesAndIcons => "5. Roles & SVG",
            OnboardingStep::ReviewLaunch => "6. Map & Launch",
        }
    }
}

#[derive(Clone, Copy)]
struct ProviderInfo {
    id: &'static str,
    name: &'static str,
    short: &'static str,
}

const PROVIDERS: &[ProviderInfo] = &[
    ProviderInfo { id: "anthropic", name: "Claude (Anthropic)", short: "Claude" },
    ProviderInfo { id: "openai", name: "Codex / GPT (OpenAI)", short: "Codex" },
    ProviderInfo { id: "gemini", name: "Gemini (Google)", short: "Gemini" },
    ProviderInfo { id: "coderabbit", name: "CodeRabbit Cloud", short: "CodeRabbit" },
    ProviderInfo { id: "ollama", name: "Ollama (Local)", short: "Ollama" },
];

fn provider_short(id: &str) -> &'static str {
    PROVIDERS
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.short)
        .unwrap_or("Claude")
}

fn provider_accent(id: &str) -> Rgba {
    match id {
        "anthropic" => colors::signal_amber(),
        "openai" => colors::accent_blue(),
        "coderabbit" => colors::signal_crimson_fg(),
        "gemini" => colors::signal_green(),
        _ => rgb(0xa78bfa),
    }
}

pub struct OnboardingView {
    step: OnboardingStep,
    initial_provider: &'static str,
    connected: Vec<String>,
    detected_providers: HashMap<&'static str, (bool, SharedString)>,
    detecting_providers: bool,
    conn_test_ok: Option<bool>,
    conn_test_status: SharedString,

    project_path_input: Entity<InputState>,
    scan_prompt_input: Entity<TextareaState>,
    show_prompt_editor: bool,
    domains: Vec<DiscoveredDomain>,
    scan_status: SharedString,
    scanning: bool,
    show_terminal: bool,
    terminal_logs: Vec<SharedString>,
    terminal_task_started: Option<Instant>,
    terminal_scroll: ScrollHandle,

    routing_rules: Vec<RoutingRule>,
    suggested_rules: Vec<RoutingRule>,
    suggesting_rules: bool,
    suggest_status: Option<SharedString>,
    rule_input: Entity<InputState>,
    new_rule_provider: String,
    rule_provider_dropdown_open: bool,

    compression_enabled: bool,
    seatbelt_enabled: bool,
    cow_enabled: bool,
    show_raw_example: bool,

    role_orch_input: Entity<InputState>,
    role_coord_input: Entity<InputState>,
    role_worker_input: Entity<InputState>,
    role_orch_name: String,
    role_coord_name: String,
    role_worker_name: String,
    svg_paths: RoleSvgPaths,
    svg_restyled: [bool; 3],
    svg_restyling: [bool; 3],
    svg_restyle_note: Option<SharedString>,

    pulse_phase: f32,
    last_tick: Instant,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<OnboardingCompletedEvent> for OnboardingView {}

impl OnboardingView {
    pub fn new(repo_root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial_domains = discover_workspace_domains(&repo_root);
        let project_path_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("/path/to/your/project");
            st.set_value(repo_root.display().to_string(), window, cx);
            st
        });
        let scan_prompt_input = cx.new(|cx| {
            let mut st = TextareaState::new(window, cx)
                .auto_grow(4, 7)
                .placeholder("Enter repository mapping prompt...");
            st.set_value(AI_DOMAIN_SCAN_PROMPT, window, cx);
            st
        });
        let rule_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("e.g. UI-only tasks -> Claude")
        });
        let role_orch_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Orchestrator");
            st.set_value("Orchestrator", window, cx);
            st
        });
        let role_coord_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Coordinator");
            st.set_value("Coordinator", window, cx);
            st
        });
        let role_worker_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Worker");
            st.set_value("Worker", window, cx);
            st
        });

        let sub_orch = cx.subscribe(&role_orch_input, |this, ent, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let val = ent.read(cx).value().to_string();
                this.role_orch_name = if val.trim().is_empty() {
                    "Orchestrator".into()
                } else {
                    val
                };
                cx.notify();
            }
        });
        let sub_coord = cx.subscribe(&role_coord_input, |this, ent, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let val = ent.read(cx).value().to_string();
                this.role_coord_name = if val.trim().is_empty() {
                    "Coordinator".into()
                } else {
                    val
                };
                cx.notify();
            }
        });
        let sub_worker = cx.subscribe(&role_worker_input, |this, ent, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let val = ent.read(cx).value().to_string();
                this.role_worker_name = if val.trim().is_empty() {
                    "Worker".into()
                } else {
                    val
                };
                cx.notify();
            }
        });

        // Subtle 30fps ambient pulse ticker for the live 2.5D preview map
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;
                let alive = this
                    .update(cx, |view, cx| {
                        let dt = view.last_tick.elapsed().as_secs_f32().min(0.1);
                        view.last_tick = Instant::now();
                        view.pulse_phase = (view.pulse_phase + dt * 0.45) % 1.0;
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

        let scan_status: SharedString =
            format!("Discovered {} domains in workspace", initial_domains.len()).into();

        let mut view = Self {
            step: OnboardingStep::InitialProvider,
            initial_provider: "anthropic",
            connected: vec!["anthropic".into()],
            detected_providers: HashMap::new(),
            detecting_providers: true,
            conn_test_ok: None,
            conn_test_status: "Detecting installed providers...".into(),
            project_path_input,
            scan_prompt_input,
            show_prompt_editor: false,
            domains: initial_domains,
            scan_status,
            scanning: false,
            show_terminal: false,
            terminal_logs: Vec::new(),
            terminal_task_started: None,
            terminal_scroll: ScrollHandle::new(),
            routing_rules: Vec::new(),
            suggested_rules: vec![
                RoutingRule {
                    tag: "UI & Layout".into(),
                    instruction: "All UI-only tasks (components, styling, animations) -> Claude".into(),
                    provider: "anthropic".into(),
                },
                RoutingRule {
                    tag: "Architecture".into(),
                    instruction: "Deep thinking, concurrency, state & merge-tree logic -> Codex".into(),
                    provider: "openai".into(),
                },
                RoutingRule {
                    tag: "Easy / Review".into(),
                    instruction: "Easy tasks, boilerplate & PR review gates -> CodeRabbit".into(),
                    provider: "coderabbit".into(),
                },
            ],
            suggesting_rules: false,
            suggest_status: None,
            rule_input,
            new_rule_provider: "anthropic".into(),
            rule_provider_dropdown_open: false,
            compression_enabled: true,
            seatbelt_enabled: true,
            cow_enabled: true,
            show_raw_example: false,
            role_orch_input,
            role_coord_input,
            role_worker_input,
            role_orch_name: "Orchestrator".into(),
            role_coord_name: "Coordinator".into(),
            role_worker_name: "Worker".into(),
            svg_paths: RoleSvgPaths::default(),
            svg_restyled: [false, false, false],
            svg_restyling: [false, false, false],
            svg_restyle_note: None,
            pulse_phase: 0.0,
            last_tick: Instant::now(),
            _subscriptions: vec![sub_orch, sub_coord, sub_worker],
        };
        view.detect_providers(cx);
        view
    }

    fn detect_providers(&mut self, cx: &mut Context<Self>) {
        self.detecting_providers = true;
        self.conn_test_status = "Detecting local CLIs and endpoints...".into();
        cx.spawn(async move |this, cx| {
            let results = cx
                .background_executor()
                .spawn(async move {
                    let mut map = HashMap::new();
                    for pid in ["anthropic", "openai", "gemini", "coderabbit", "ollama"] {
                        map.insert(pid, probe_provider(pid));
                    }
                    map
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let first_detected = ["anthropic", "openai", "gemini", "ollama"]
                    .into_iter()
                    .find(|p| results.get(p).map(|(ok, _)| *ok).unwrap_or(false));
                view.detected_providers = results;
                view.detecting_providers = false;
                if let Some(pid) = first_detected {
                    view.initial_provider = pid;
                    if !view.connected.iter().any(|p| p == pid) {
                        view.connected.push(pid.to_string());
                    }
                }
                if let Some((ok, msg)) = view.detected_providers.get(view.initial_provider) {
                    view.conn_test_ok = Some(*ok);
                    view.conn_test_status = msg.clone();
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn test_connection(&mut self, pid: &'static str, cx: &mut Context<Self>) {
        self.conn_test_ok = None;
        self.conn_test_status = format!("Testing {} connection...", provider_short(pid)).into();
        cx.spawn(async move |this, cx| {
            let (ok, msg) = cx
                .background_executor()
                .spawn(async move { probe_provider(pid) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.detected_providers.insert(pid, (ok, msg.clone()));
                view.conn_test_ok = Some(ok);
                view.conn_test_status = msg;
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_project_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut async_cx = cx.to_async();
        let win_handle = window.window_handle();
        let weak_self = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let out = StdCommand::new("osascript")
                        .args([
                            "-e",
                            "POSIX path of (choose folder with prompt \"Select project repository\")",
                        ])
                        .output()
                        .ok()?;
                    if out.status.success() {
                        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                        if !s.is_empty() {
                            return Some(s);
                        }
                    }
                    None
                })
                .await;
            if let Some(path_str) = picked {
                let _ = async_cx.update_window(win_handle, |_, window, cx| {
                    let _ = weak_self.update(cx, |view, cx| {
                        view.project_path_input
                            .update(cx, |st, cx| st.set_value(path_str, window, cx));
                        view.scan_project(cx);
                        cx.notify();
                    });
                });
            }
        })
        .detach();
    }

    fn toggle_connected(&mut self, id: &str) {
        if id == self.initial_provider && self.connected.iter().any(|p| p == id) {
            return;
        }
        if let Some(pos) = self.connected.iter().position(|p| p == id) {
            self.connected.remove(pos);
            if self.new_rule_provider == id {
                self.new_rule_provider = self
                    .connected
                    .first()
                    .cloned()
                    .unwrap_or_else(|| self.initial_provider.to_string());
            }
        } else {
            self.connected.push(id.to_string());
        }
    }

    fn push_terminal_line(&mut self, line: impl Into<SharedString>) {
        self.terminal_logs.push(line.into());
        if self.terminal_logs.len() > 400 {
            self.terminal_logs.remove(0);
        }
        self.terminal_scroll.scroll_to_bottom();
    }

    fn scan_project(&mut self, cx: &mut Context<Self>) {
        if self.scanning {
            self.show_terminal = true;
            return;
        }
        let path_str = self.project_path_input.read(cx).value().to_string();
        let custom_prompt = self.scan_prompt_input.read(cx).value().to_string();
        let path = PathBuf::from(path_str.trim());
        let prov = self.initial_provider;
        self.scanning = true;
        self.show_terminal = true;
        self.terminal_task_started = Some(Instant::now());
        self.push_terminal_line(format!("── Scan Project ({}) ──", provider_short(prov)));
        self.scan_status = format!(
            "Scanning {} with {}...",
            path.display(),
            provider_short(prov)
        )
        .into();

        enum ScanMsg {
            Line(String),
            Done(Vec<DiscoveredDomain>, String),
        }

        let (tx, rx) = std::sync::mpsc::channel::<ScanMsg>();
        std::thread::spawn(move || {
            let (domains, source) = ai_discover_workspace_domains_streaming(
                &path,
                prov,
                Some(&custom_prompt),
                |line| {
                    let _ = tx.send(ScanMsg::Line(line.to_string()));
                },
            );
            let _ = tx.send(ScanMsg::Done(domains, source));
        });

        cx.spawn(async move |this, cx| {
            let mut last_tick = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let mut finished = false;
                let tick_elapsed = last_tick.elapsed() >= Duration::from_secs(1);
                if tick_elapsed {
                    last_tick = Instant::now();
                }
                let alive = this
                    .update(cx, |view, cx| {
                        let mut changed = tick_elapsed;
                        while let Ok(msg) = rx.try_recv() {
                            changed = true;
                            match msg {
                                ScanMsg::Line(l) => {
                                    view.push_terminal_line(l);
                                }
                                ScanMsg::Done(domains, source) => {
                                    let via = if source.starts_with("ai:") {
                                        provider_short(prov)
                                    } else {
                                        "Manifest scan"
                                    };
                                    view.scanning = false;
                                    if !view.suggesting_rules && !view.svg_restyling.iter().any(|&b| b) {
                                        view.terminal_task_started = None;
                                    }
                                    view.scan_status = format!(
                                        "Scan complete ({via}) · {} domains discovered",
                                        domains.len()
                                    )
                                    .into();
                                    view.domains = domains;
                                    finished = true;
                                }
                            }
                        }
                        if changed {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !alive || finished {
                    break;
                }
            }
        })
        .detach();
    }

    fn pick_svg_for_role(&mut self, role_idx: usize, cx: &mut Context<Self>) {
        let path_str = self.project_path_input.read(cx).value().to_string();
        let repo_root = PathBuf::from(path_str.trim());
        let role_key = match role_idx {
            0 => "orchestrator",
            1 => "coordinator",
            _ => "worker",
        };
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let out = std::process::Command::new("osascript")
                        .args([
                            "-e",
                            "POSIX path of (choose file of type {\"public.svg-image\"} with prompt \"Select unit SVG icon\")",
                        ])
                        .output()
                        .ok()?;
                    if out.status.success() {
                        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                        if !s.is_empty() {
                            return Some(copy_svg_to_project(&repo_root, role_key, &PathBuf::from(s)));
                        }
                    }
                    None
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    match role_idx {
                        0 => view.svg_paths.orchestrator = Some(path),
                        1 => view.svg_paths.coordinator = Some(path),
                        _ => view.svg_paths.worker = Some(path),
                    }
                    view.svg_restyled[role_idx] = false;
                    view.svg_restyle_note = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn restyle_svg_for_role(&mut self, role_idx: usize, cx: &mut Context<Self>) {
        if self.svg_restyling[role_idx] {
            return;
        }
        let src_path = match role_idx {
            0 => self.svg_paths.orchestrator.clone(),
            1 => self.svg_paths.coordinator.clone(),
            _ => self.svg_paths.worker.clone(),
        };
        let Some(src) = src_path else { return };
        let (role_key, role_name) = match role_idx {
            0 => ("orchestrator", self.role_orch_name.clone()),
            1 => ("coordinator", self.role_coord_name.clone()),
            _ => ("worker", self.role_worker_name.clone()),
        };
        let prov = self.initial_provider;
        let path_str = self.project_path_input.read(cx).value().to_string();
        let out_dir = ProjectConfig::icons_dir(path_str.trim());

        self.svg_restyling[role_idx] = true;
        self.show_terminal = true;
        self.terminal_task_started = Some(Instant::now());
        self.push_terminal_line(format!(
            "── Restyle {} SVG ({}) ──",
            role_name,
            provider_short(prov)
        ));
        self.svg_restyle_note = Some(format!("Restyling {role_name} icon via {}...", provider_short(prov)).into());

        enum RestyleMsg {
            Line(String),
            Done(Result<PathBuf, String>),
        }

        let (tx, rx) = std::sync::mpsc::channel::<RestyleMsg>();
        let role_name_for_task = role_name.clone();
        std::thread::spawn(move || {
            let res = restyle_svg_with_ai_streaming(
                &src,
                role_key,
                &role_name_for_task,
                prov,
                &out_dir,
                |line| {
                    let _ = tx.send(RestyleMsg::Line(line.to_string()));
                },
            )
            .map_err(|e| e.to_string());
            let _ = tx.send(RestyleMsg::Done(res));
        });

        cx.spawn(async move |this, cx| {
            let mut last_tick = Instant::now();
            loop {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let mut finished = false;
                let tick_elapsed = last_tick.elapsed() >= Duration::from_secs(1);
                if tick_elapsed {
                    last_tick = Instant::now();
                }
                let alive = this
                    .update(cx, |view, cx| {
                        let mut changed = tick_elapsed;
                        while let Ok(msg) = rx.try_recv() {
                            changed = true;
                            match msg {
                                RestyleMsg::Line(l) => view.push_terminal_line(l),
                                RestyleMsg::Done(res) => {
                                    view.svg_restyling[role_idx] = false;
                                    if !view.scanning && !view.suggesting_rules && !view.svg_restyling.iter().any(|&b| b) {
                                        view.terminal_task_started = None;
                                    }
                                    match res {
                                        Ok(dest) => {
                                            match role_idx {
                                                0 => view.svg_paths.orchestrator = Some(dest),
                                                1 => view.svg_paths.coordinator = Some(dest),
                                                _ => view.svg_paths.worker = Some(dest),
                                            }
                                            view.svg_restyled[role_idx] = true;
                                            view.svg_restyle_note = Some(
                                                format!("Restyled {role_name} SVG via {} ✓", provider_short(prov)).into(),
                                            );
                                        }
                                        Err(e) => {
                                            view.push_terminal_line(format!("error: {e}"));
                                            view.svg_restyle_note = Some(format!("Restyle failed: {e}").into());
                                        }
                                    }
                                    finished = true;
                                }
                            }
                        }
                        if changed {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !alive || finished {
                    break;
                }
            }
        })
        .detach();
    }

    fn finish_and_launch(&mut self, cx: &mut Context<Self>) {
        let path_str = self.project_path_input.read(cx).value().to_string();
        let repo_root = PathBuf::from(path_str.trim());
        let custom_svg_paths = RoleSvgPaths {
            orchestrator: self
                .svg_paths
                .orchestrator
                .as_ref()
                .map(|p| copy_svg_to_project(&repo_root, "orchestrator", p)),
            coordinator: self
                .svg_paths
                .coordinator
                .as_ref()
                .map(|p| copy_svg_to_project(&repo_root, "coordinator", p)),
            worker: self
                .svg_paths
                .worker
                .as_ref()
                .map(|p| copy_svg_to_project(&repo_root, "worker", p)),
        };
        let cfg = ProjectConfig {
            project_path: repo_root.clone(),
            initial_provider: self.initial_provider.to_string(),
            connected_providers: self.connected.clone(),
            domains: self.domains.clone(),
            routing_rules: self.routing_rules.clone(),
            compression_enabled: self.compression_enabled,
            seatbelt_enabled: self.seatbelt_enabled,
            cow_worktrees_enabled: self.cow_enabled,
            roles: RoleNames {
                orchestrator: self.role_orch_name.clone(),
                coordinator: self.role_coord_name.clone(),
                worker: self.role_worker_name.clone(),
            },
            custom_svg_paths,
        };
        let _ = cfg.save(&repo_root);
        cx.emit(OnboardingCompletedEvent(cfg));
    }

    fn render_step_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        match self.step {
            OnboardingStep::InitialProvider => self.render_step_1(cx).into_any_element(),
            OnboardingStep::ProjectScan => self.render_step_2(cx).into_any_element(),
            OnboardingStep::AgentRules => self.render_step_3(cx).into_any_element(),
            OnboardingStep::SecurityCompression => self.render_step_4(cx).into_any_element(),
            OnboardingStep::RolesAndIcons => self.render_step_5(cx).into_any_element(),
            OnboardingStep::ReviewLaunch => self.render_step_6(cx).into_any_element(),
        }
    }

    fn ob_pill(id: (&'static str, usize), label: impl Into<SharedString>, active: bool, dot: Option<Rgba>) -> Stateful<Div> {
        div()
            .id(id)
            .cursor_pointer()
            .px(px(10.0))
            .py(px(5.0))
            .rounded(radius::PILL)
            .bg(if active { colors::bg_elevated() } else { colors::bg_base() })
            .border_1()
            .border_color(if active { colors::text_primary() } else { colors::border_subtle() })
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_xs()
            .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
            .text_color(if active { colors::text_primary() } else { colors::text_secondary() })
            .when_some(dot, |this, d| {
                this.child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(d))
            })
            .child(label.into())
    }

    fn render_step_1(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let initial_choices = ["anthropic", "openai", "gemini", "ollama"];
        SquircleCard::new()
            .padding(px(18.0))
            .child(
                v_flex()
                    .gap(px(14.0))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_start()
                            .gap(px(8.0))
                            .child(
                                v_flex()
                                    .gap(px(4.0))
                                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(colors::text_primary()).child("Connect Your Initial AI Provider"))
                                    .child(div().text_xs().text_color(colors::text_muted()).child("Auto-detected from your local CLIs and endpoints. Select one to test connection and power project scan.")),
                            )
                            .child(
                                IconButton::new("redetect-providers", IconName::RefreshCw, "Re-detect Local Providers")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.detect_providers(cx);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .grid()
                            .grid_cols(2)
                            .gap(px(10.0))
                            .children(initial_choices.into_iter().enumerate().map(|(idx, pid)| {
                                let active = self.initial_provider == pid;
                                let accent = provider_accent(pid);
                                let label = PROVIDERS.iter().find(|p| p.id == pid).map(|p| p.name).unwrap_or(pid);
                                let (detected, detail) = self
                                    .detected_providers
                                    .get(pid)
                                    .cloned()
                                    .unwrap_or((false, if self.detecting_providers { "Detecting...".into() } else { "Not checked".into() }));
                                div()
                                    .id(("init-prov", idx))
                                    .cursor_pointer()
                                    .p(px(12.0))
                                    .rounded(radius::CONTROL)
                                    .bg(colors::bg_base())
                                    .border_1()
                                    .border_color(if active { accent } else { colors::border_subtle() })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.initial_provider = pid;
                                        if !this.connected.iter().any(|p| p == pid) {
                                            this.connected.push(pid.to_string());
                                        }
                                        this.test_connection(pid, cx);
                                        cx.notify();
                                    }))
                                    .child(
                                        v_flex()
                                            .gap(px(4.0))
                                            .child(
                                                h_flex()
                                                    .justify_between()
                                                    .items_center()
                                                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(colors::text_primary()).child(label))
                                                    .child(div().w(px(8.0)).h(px(8.0)).rounded_full().bg(if detected { colors::signal_green() } else { accent })),
                                            )
                                            .child(div().text_size(px(11.0)).text_color(if detected { colors::signal_green() } else { colors::text_muted() }).child(detail)),
                                    )
                            })),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .p(px(10.0))
                            .rounded(radius::CONTROL)
                            .bg(colors::bg_base())
                            .border_1()
                            .border_color(colors::border_subtle())
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(match self.conn_test_ok {
                                        Some(true) => colors::signal_green(),
                                        Some(false) => colors::signal_amber(),
                                        None => colors::text_muted(),
                                    })
                                    .child(self.conn_test_status.clone()),
                            )
                            .child(
                                div()
                                    .id("test-conn-btn")
                                    .cursor_pointer()
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(radius::PILL)
                                    .bg(colors::bg_elevated())
                                    .border_1()
                                    .border_color(colors::border_card())
                                    .text_xs()
                                    .text_color(colors::text_primary())
                                    .child("Test Connection")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let pid = this.initial_provider;
                                        this.test_connection(pid, cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    fn render_step_2(&self, cx: &mut Context<Self>) -> impl IntoElement {
        SquircleCard::new()
            .padding(px(18.0))
            .child(
                v_flex()
                    .gap(px(14.0))
                    .child(
                        v_flex()
                            .gap(px(4.0))
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(colors::text_primary()).child("Project Location & AI Domain Scan"))
                            .child(div().text_xs().text_color(colors::text_muted()).child(format!("{} inspects your repository manifests and modules to propose Coordinator domains.", provider_short(self.initial_provider)))),
                    )
                    .child(
                        h_flex()
                            .gap(px(8.0))
                            .items_center()
                            .child(div().flex_1().child(Input::new(&self.project_path_input)))
                            .child(
                                IconButton::new("pick-project-folder", IconName::Folder, "Browse Project Folder")
                                    .padding(px(8.0))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.pick_project_folder(window, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id("scan-project-btn")
                                    .cursor_pointer()
                                    .px(px(14.0))
                                    .py(px(8.0))
                                    .rounded(radius::CONTROL)
                                    .bg(colors::text_primary())
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors::bg_frame())
                                    .child("Scan Project")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.scan_project(cx);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().text_xs().text_color(colors::signal_green()).child(self.scan_status.clone()))
                            .child(
                                h_flex()
                                    .gap(px(6.0))
                                    .items_center()
                                    .when(!self.terminal_logs.is_empty(), |this| {
                                        this.child(
                                            div()
                                                .id("open-scan-log-btn")
                                                .cursor_pointer()
                                                .px(px(8.0))
                                                .py(px(4.0))
                                                .rounded(radius::PILL)
                                                .bg(colors::bg_base())
                                                .border_1()
                                                .border_color(colors::border_subtle())
                                                .text_size(px(11.0))
                                                .text_color(colors::text_secondary())
                                                .child("View Output")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.show_terminal = true;
                                                    cx.notify();
                                                })),
                                        )
                                    })
                                    .when(self.show_prompt_editor, |this| {
                                        this.child(
                                            div()
                                                .id("reset-scan-prompt")
                                                .cursor_pointer()
                                                .px(px(8.0))
                                                .py(px(4.0))
                                                .rounded(radius::PILL)
                                                .bg(colors::bg_base())
                                                .border_1()
                                                .border_color(colors::border_subtle())
                                                .text_size(px(11.0))
                                                .text_color(colors::text_muted())
                                                .child("Reset")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.scan_prompt_input.update(cx, |st, cx| {
                                                        st.set_value(AI_DOMAIN_SCAN_PROMPT, window, cx);
                                                    });
                                                    cx.notify();
                                                })),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id("toggle-scan-prompt")
                                            .cursor_pointer()
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(radius::PILL)
                                            .bg(colors::bg_base())
                                            .border_1()
                                            .border_color(if self.show_prompt_editor { colors::text_primary() } else { colors::border_subtle() })
                                            .text_size(px(11.0))
                                            .text_color(colors::text_secondary())
                                            .child(if self.show_prompt_editor { "Hide Prompt" } else { "Edit Scan Prompt" })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_prompt_editor = !this.show_prompt_editor;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .when(self.show_prompt_editor, |this| {
                        this.child(
                            v_flex()
                                .w_full()
                                .flex_shrink_0()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(148.0))
                                        .overflow_hidden()
                                        .rounded(radius::CONTROL)
                                        .child(Textarea::new(&self.scan_prompt_input).h_full()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(colors::text_muted())
                                        .child("+ Structured JSON output instruction is appended automatically at scan time."),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id("ob-domains-scroll")
                            .max_h(px(250.0))
                            .overflow_y_scroll()
                            .grid()
                            .grid_cols(2)
                            .gap(px(8.0))
                            .children(self.domains.iter().map(|d| {
                                v_flex()
                                    .p(px(10.0))
                                    .rounded(radius::CONTROL)
                                    .bg(colors::bg_base())
                                    .border_1()
                                    .border_color(colors::border_subtle())
                                    .gap(px(2.0))
                                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(colors::text_primary()).child(d.name.clone()))
                                    .child(div().text_size(px(11.0)).text_color(colors::text_muted()).child(d.glob_scope.clone()))
                            })),
                    ),
            )
    }

    fn suggest_rules_with_ai(&mut self, cx: &mut Context<Self>) {
        if self.suggesting_rules {
            self.show_terminal = true;
            return;
        }
        self.suggesting_rules = true;
        self.show_terminal = true;
        self.terminal_task_started = Some(Instant::now());
        let prov = self.initial_provider;
        self.push_terminal_line(format!(
            "── Suggest Routing Rules ({}) ──",
            provider_short(prov)
        ));
        self.suggest_status = Some(format!("Generating suggestions via {}...", provider_short(prov)).into());
        let connected = self.connected.clone();
        let domain_list: Vec<String> = self
            .domains
            .iter()
            .take(25)
            .map(|d| format!("{} ({})", d.name, d.glob_scope))
            .collect();

        enum SuggestMsg {
            Line(String),
            Done(Result<Vec<RoutingRule>, String>),
        }

        let (tx, rx) = std::sync::mpsc::channel::<SuggestMsg>();
        std::thread::spawn(move || {
            let res = generate_rule_suggestions_streaming(prov, &connected, &domain_list, |line| {
                let _ = tx.send(SuggestMsg::Line(line.to_string()));
            })
            .map_err(|e| e.to_string());
            let _ = tx.send(SuggestMsg::Done(res));
        });

        cx.spawn(async move |this, cx| {
            let mut last_tick = Instant::now();
            loop {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let mut finished = false;
                let tick_elapsed = last_tick.elapsed() >= Duration::from_secs(1);
                if tick_elapsed {
                    last_tick = Instant::now();
                }
                let alive = this
                    .update(cx, |view, cx| {
                        let mut changed = tick_elapsed;
                        while let Ok(msg) = rx.try_recv() {
                            changed = true;
                            match msg {
                                SuggestMsg::Line(l) => view.push_terminal_line(l),
                                SuggestMsg::Done(res) => {
                                    view.suggesting_rules = false;
                                    if !view.scanning && !view.svg_restyling.iter().any(|&b| b) {
                                        view.terminal_task_started = None;
                                    }
                                    match res {
                                        Ok(generated) if !generated.is_empty() => {
                                            view.suggest_status = Some(
                                                format!("Generated {} suggestions ✓", generated.len()).into(),
                                            );
                                            view.suggested_rules = generated;
                                        }
                                        Ok(_) => {
                                            view.suggest_status = Some("AI returned 0 suggestions".into());
                                        }
                                        Err(e) => {
                                            view.push_terminal_line(format!("error: {e}"));
                                            view.suggest_status = Some(format!("Suggest failed: {e}").into());
                                        }
                                    }
                                    finished = true;
                                }
                            }
                        }
                        if changed {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !alive || finished {
                    break;
                }
            }
        })
        .detach();
    }

    fn render_step_3(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let available_suggestions: Vec<(usize, RoutingRule)> = self
            .suggested_rules
            .iter()
            .enumerate()
            .filter(|(_, sug)| {
                let is_conn = self.connected.iter().any(|c| c == &sug.provider);
                let already_added = self
                    .routing_rules
                    .iter()
                    .any(|r| r.instruction == sug.instruction);
                is_conn && !already_added
            })
            .map(|(i, s)| (i, s.clone()))
            .collect();

        SquircleCard::new()
            .padding(px(18.0))
            .child(
                v_flex()
                    .gap(px(12.0))
                    .child(
                        v_flex()
                            .gap(px(4.0))
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(colors::text_primary()).child("Connect Providers & Routing Instructions"))
                            .child(div().text_xs().text_color(colors::text_muted()).child("Instructions here sit directly on each Coordinator as its dispatch prompt.")),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(px(6.0))
                            .children(PROVIDERS.iter().enumerate().map(|(idx, p)| {
                                let available = self
                                    .detected_providers
                                    .get(p.id)
                                    .map(|(ok, _)| *ok)
                                    .unwrap_or(false);
                                let on = available && self.connected.iter().any(|c| c == p.id);
                                let pid = p.id;
                                Self::ob_pill(
                                    ("conn-prov", idx),
                                    format!("{} {}", p.short, if on { "✓" } else if available { "+" } else { "· unavailable" }),
                                    on,
                                    Some(if available { provider_accent(p.id) } else { colors::text_dim() }),
                                )
                                .when(!available, |el| el.opacity(0.38).cursor_default())
                                .when(available, |el| {
                                    el.on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_connected(pid);
                                        cx.notify();
                                    }))
                                })
                            })),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id("ai-suggest-rules")
                                    .cursor_pointer()
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(radius::PILL)
                                    .bg(colors::bg_elevated())
                                    .border_1()
                                    .border_color(colors::border_card())
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(colors::signal_amber())
                                    .child(IconName::Sparkles)
                                    .child(if self.suggesting_rules {
                                        "Suggesting..."
                                    } else {
                                        "Suggest with AI"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.suggest_rules_with_ai(cx);
                                        cx.notify();
                                    })),
                            )
                            .children(available_suggestions.into_iter().map(|(idx, sug)| {
                                let tag = sug.tag.clone();
                                let prov_short = provider_short(&sug.provider);
                                div()
                                    .id(("preset-rule", idx))
                                    .cursor_pointer()
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(radius::PILL)
                                    .bg(colors::bg_base())
                                    .border_1()
                                    .border_color(colors::border_subtle())
                                    .text_size(px(11.0))
                                    .text_color(colors::text_secondary())
                                    .hover(|s| s.border_color(colors::border_card()).text_color(colors::text_primary()))
                                    .child(format!("+ {tag} → {prov_short}"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this
                                            .routing_rules
                                            .iter()
                                            .any(|r| r.instruction == sug.instruction)
                                        {
                                            this.routing_rules.push(sug.clone());
                                            cx.notify();
                                        }
                                    }))
                            })),
                    )
                    .when_some(self.suggest_status.clone(), |this, status| {
                        this.child(div().text_size(px(11.0)).text_color(colors::text_muted()).child(status))
                    })
                    .child(
                        v_flex()
                            .id("rules-scroll")
                            .max_h(px(190.0))
                            .overflow_y_scroll()
                            .gap(px(6.0))
                            .children(self.routing_rules.iter().enumerate().map(|(idx, r)| {
                                h_flex()
                                    .justify_between()
                                    .items_center()
                                    .p(px(10.0))
                                    .rounded(radius::CONTROL)
                                    .bg(colors::bg_base())
                                    .border_1()
                                    .border_color(colors::border_subtle())
                                    .gap(px(8.0))
                                    .child(
                                        h_flex()
                                            .gap(px(8.0))
                                            .items_center()
                                            .flex_1()
                                            .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(provider_accent(&r.provider)))
                                            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(colors::text_primary()).child(provider_short(&r.provider)))
                                            .child(div().text_xs().text_color(colors::text_secondary()).child(r.instruction.clone())),
                                    )
                                    .child(
                                        div()
                                            .id(("del-rule", idx))
                                            .cursor_pointer()
                                            .px(px(6.0))
                                            .text_xs()
                                            .text_color(colors::text_muted())
                                            .hover(|s| s.text_color(colors::signal_crimson_fg()))
                                            .child("✕")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if idx < this.routing_rules.len() {
                                                    this.routing_rules.remove(idx);
                                                    cx.notify();
                                                }
                                            })),
                                    )
                            })),
                    )
                    .child(
                        h_flex()
                            .gap(px(8.0))
                            .items_center()
                            .child(div().flex_1().child(Input::new(&self.rule_input)))
                            .child(
                                div()
                                    .relative()
                                    .child(
                                        h_flex()
                                            .id("rule-prov-dropdown")
                                            .cursor_pointer()
                                            .gap(px(6.0))
                                            .items_center()
                                            .px(px(10.0))
                                            .py(px(8.0))
                                            .rounded(radius::CONTROL)
                                            .bg(colors::bg_base())
                                            .border_1()
                                            .border_color(if self.rule_provider_dropdown_open {
                                                colors::text_primary()
                                            } else {
                                                colors::border_card()
                                            })
                                            .text_xs()
                                            .text_color(colors::text_primary())
                                            .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(provider_accent(&self.new_rule_provider)))
                                            .child(provider_short(&self.new_rule_provider))
                                            .child(div().text_size(px(12.0)).text_color(colors::text_muted()).child(IconName::ChevronDown))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.rule_provider_dropdown_open = !this.rule_provider_dropdown_open;
                                                cx.notify();
                                            })),
                                    )
                                    .when(self.rule_provider_dropdown_open, |this| {
                                        this.child(
                                            v_flex()
                                                .absolute()
                                                .bottom(px(38.0))
                                                .right(px(0.0))
                                                .min_w(px(150.0))
                                                .p(px(4.0))
                                                .gap(px(2.0))
                                                .rounded(radius::CONTROL)
                                                .bg(colors::bg_elevated())
                                                .border_1()
                                                .border_color(colors::border_card())
                                                .shadow_lg()
                                                .children(self.connected.iter().enumerate().map(|(idx, pid)| {
                                                    let pid_owned = pid.clone();
                                                    let active = self.new_rule_provider == *pid;
                                                    h_flex()
                                                        .id(("rule-prov-opt", idx))
                                                        .cursor_pointer()
                                                        .gap(px(8.0))
                                                        .items_center()
                                                        .px(px(10.0))
                                                        .py(px(6.0))
                                                        .rounded(radius::PILL)
                                                        .when(active, |el| el.bg(colors::bg_card()))
                                                        .hover(|s| s.bg(colors::bg_hover()))
                                                        .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(provider_accent(pid)))
                                                        .child(div().text_xs().text_color(colors::text_primary()).child(provider_short(pid)))
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.new_rule_provider = pid_owned.clone();
                                                            this.rule_provider_dropdown_open = false;
                                                            cx.notify();
                                                        }))
                                                })),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("add-custom-rule")
                                    .cursor_pointer()
                                    .px(px(12.0))
                                    .py(px(8.0))
                                    .rounded(radius::CONTROL)
                                    .bg(colors::text_primary())
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors::bg_frame())
                                    .child("Add")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let txt = this.rule_input.read(cx).value().to_string();
                                        if !txt.trim().is_empty() {
                                            this.routing_rules.push(RoutingRule {
                                                tag: "Custom".into(),
                                                instruction: txt.trim().to_string(),
                                                provider: this.new_rule_provider.clone(),
                                            });
                                            this.rule_input.update(cx, |st, cx| st.set_value("", window, cx));
                                            this.rule_provider_dropdown_open = false;
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            )
    }

    fn render_step_4(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let log_text = if self.show_raw_example {
            "   Compiling bellona-core v0.1.0\n   Compiling bellona-ui v0.1.0\nrunning 14 tests\ntest compressor::tests::compresses_cargo_test_noise ... ok\ntest discovery::tests::discovers_domains ... ok\ntest sandbox::tests::glob_gate_blocks_out_of_scope ... ok\ntest result: ok. 14 passed; 0 failed"
        } else {
            "[tokf-compressed · saved ~68% context tokens]\nrunning 14 tests\ntest result: ok. 14 passed; 0 failed"
        };

        SquircleCard::new()
            .padding(px(18.0))
            .child(
                v_flex()
                    .gap(px(14.0))
                    .child(
                        v_flex()
                            .gap(px(4.0))
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(colors::text_primary()).child("Security & Token Compression"))
                            .child(div().text_xs().text_color(colors::text_muted()).child("Build logs & test runners waste LLM context. Bellona's compressor strips noise before sending output to agents—saving 60–80% tokens while keeping full raw logs in your PTY tab.")),
                    )
                    .child(
                        div()
                            .grid()
                            .grid_cols(3)
                            .gap(px(10.0))
                            .child(self.guardrail_toggle("tog-comp", "Token Compressor", "Saves ~68% output tokens", self.compression_enabled, cx.listener(|this, _, _, cx| {
                                this.compression_enabled = !this.compression_enabled;
                                cx.notify();
                            })))
                            .child(self.guardrail_toggle("tog-seat", "macOS Seatbelt", "Confines writes to worktree", self.seatbelt_enabled, cx.listener(|this, _, _, cx| {
                                this.seatbelt_enabled = !this.seatbelt_enabled;
                                cx.notify();
                            })))
                            .child(self.guardrail_toggle("tog-cow", "APFS CoW Clone", "Zero Cargo/npm lock waits", self.cow_enabled, cx.listener(|this, _, _, cx| {
                                this.cow_enabled = !this.cow_enabled;
                                cx.notify();
                            }))),
                    )
                    .child(
                        v_flex()
                            .gap(px(8.0))
                            .child(
                                h_flex()
                                    .justify_between()
                                    .items_center()
                                    .child(div().text_xs().font_weight(FontWeight::MEDIUM).text_color(colors::text_secondary()).child("Compression Preview"))
                                    .child(
                                        h_flex()
                                            .gap(px(6.0))
                                            .child(Self::ob_pill(("prev-comp", 0), "Compressed (LLM)", !self.show_raw_example, None).on_click(cx.listener(|this, _, _, cx| {
                                                this.show_raw_example = false;
                                                cx.notify();
                                            })))
                                            .child(Self::ob_pill(("prev-raw", 1), "Raw PTY", self.show_raw_example, None).on_click(cx.listener(|this, _, _, cx| {
                                                this.show_raw_example = true;
                                                cx.notify();
                                            }))),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .overflow_hidden()
                                    .p(px(12.0))
                                    .rounded(radius::CONTROL)
                                    .bg(colors::bg_base())
                                    .border_1()
                                    .border_color(colors::border_subtle())
                                    .text_xs()
                                    .font_family("Menlo")
                                    .text_color(colors::text_secondary())
                                    .child(log_text),
                            ),
                    ),
            )
    }

    fn guardrail_toggle(
        &self,
        id: &'static str,
        title: &'static str,
        desc: &'static str,
        on: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .cursor_pointer()
            .p(px(12.0))
            .rounded(radius::CONTROL)
            .bg(colors::bg_base())
            .border_1()
            .border_color(if on { colors::signal_green() } else { colors::border_subtle() })
            .on_click(on_click)
            .child(
                v_flex()
                    .gap(px(4.0))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(colors::text_primary()).child(title))
                            .child(div().text_size(px(11.0)).text_color(if on { colors::signal_green() } else { colors::text_muted() }).child(if on { "ON" } else { "OFF" })),
                    )
                    .child(div().text_size(px(11.0)).text_color(colors::text_muted()).child(desc)),
            )
    }

    fn render_step_5(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = [
            (0usize, "Root Unit", &self.role_orch_input, IconName::Sparkles, self.svg_paths.orchestrator.as_ref()),
            (1usize, "Domain Unit", &self.role_coord_input, IconName::ShieldCheck, self.svg_paths.coordinator.as_ref()),
            (2usize, "Task Unit", &self.role_worker_input, IconName::Bot, self.svg_paths.worker.as_ref()),
        ];

        SquircleCard::new()
            .padding(px(18.0))
            .child(
                v_flex()
                    .gap(px(12.0))
                    .child(
                        v_flex()
                            .gap(px(4.0))
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(colors::text_primary()).child("Name Your Units & Icons"))
                            .child(div().text_xs().text_color(colors::text_muted()).child(format!("Keep defaults or rename each tier, and optionally upload a .svg icon (restyled by {} to match Bellona).", provider_short(self.initial_provider)))),
                    )
                    .child(
                        v_flex()
                            .gap(px(10.0))
                            .children(rows.into_iter().map(|(idx, label, input_ent, icon, svg_path)| {
                                let restyled = self.svg_restyled[idx];
                                let svg_label: SharedString = match svg_path {
                                    Some(p) => p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "custom.svg".into()).into(),
                                    None => "Default icon".into(),
                                };
                                v_flex()
                                    .gap(px(6.0))
                                    .p(px(12.0))
                                    .rounded(radius::CONTROL)
                                    .bg(colors::bg_base())
                                    .border_1()
                                    .border_color(if restyled { colors::signal_amber() } else { colors::border_subtle() })
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .items_center()
                                            .child(div().text_size(px(11.0)).font_weight(FontWeight::MEDIUM).text_color(colors::text_muted()).child(label))
                                            .child(div().text_size(px(11.0)).text_color(if restyled { colors::signal_amber() } else { colors::text_dim() }).child(svg_label)),
                                    )
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(10.0))
                                            .child(
                                                div()
                                                    .w(px(34.0))
                                                    .h(px(34.0))
                                                    .flex_shrink_0()
                                                    .rounded(radius::PILL)
                                                    .bg(colors::bg_card())
                                                    .border_1()
                                                    .border_color(colors::border_card())
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_color(colors::signal_amber())
                                                    .child(match svg_path {
                                                        Some(p) => img(p.to_path_buf())
                                                            .size(px(24.0))
                                                            .object_fit(ObjectFit::Contain)
                                                            .into_any_element(),
                                                        None => icon.into_any_element(),
                                                    }),
                                            )
                                            .child(div().flex_1().min_w_0().child(Input::new(input_ent)))
                                            .child(
                                                div()
                                                    .id(("upload-svg", idx))
                                                    .flex_shrink_0()
                                                    .cursor_pointer()
                                                    .px(px(10.0))
                                                    .py(px(7.0))
                                                    .rounded(radius::CONTROL)
                                                    .bg(colors::bg_card())
                                                    .border_1()
                                                    .border_color(colors::border_card())
                                                    .text_xs()
                                                    .text_color(colors::text_primary())
                                                    .hover(|s| s.bg(colors::bg_hover()))
                                                    .child(if svg_path.is_some() { "Replace .svg" } else { "Upload .svg" })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.pick_svg_for_role(idx, cx);
                                                    })),
                                            )
                                            .when(svg_path.is_some(), |this| {
                                                let busy = self.svg_restyling[idx];
                                                this.child(
                                                    div()
                                                        .id(("restyle-svg", idx))
                                                        .flex_shrink_0()
                                                        .cursor_pointer()
                                                        .px(px(10.0))
                                                        .py(px(7.0))
                                                        .rounded(radius::CONTROL)
                                                        .bg(if restyled { colors::signal_green_bg() } else { colors::text_primary() })
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(if restyled { colors::signal_green() } else { colors::bg_frame() })
                                                        .child(if busy {
                                                            "Restyling..."
                                                        } else if restyled {
                                                            "Restyled ✓"
                                                        } else {
                                                            "Restyle AI"
                                                        })
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.restyle_svg_for_role(idx, cx);
                                                            cx.notify();
                                                        })),
                                                )
                                            }),
                                    )
                            })),
                    )
                    .when_some(self.svg_restyle_note.clone(), |this, note| {
                        this.child(div().text_xs().text_color(colors::text_muted()).child(note))
                    }),
            )
    }

    fn render_step_6(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let path_str = self.project_path_input.read(cx).value().to_string();
        SquircleCard::new()
            .padding(px(18.0))
            .child(
                v_flex()
                    .gap(px(14.0))
                    .child(
                        v_flex()
                            .gap(px(4.0))
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(colors::text_primary()).child("Review & Launch Project"))
                            .child(div().text_xs().text_color(colors::text_muted()).child("Preview your full command topology on the right before initializing .bellona/project.json.")),
                    )
                    .child(
                        div()
                            .grid()
                            .grid_cols(2)
                            .gap(px(10.0))
                            .child(self.summary_box("Workspace", path_str))
                            .child(self.summary_box("Connected Providers", self.connected.iter().map(|p| provider_short(p)).collect::<Vec<_>>().join(" · ")))
                            .child(self.summary_box("Command Hierarchy", format!("{} → {} → {}", self.role_orch_name, self.role_coord_name, self.role_worker_name)))
                            .child(self.summary_box("Domains & Rules", format!("{} domains · {} routing rules", self.domains.len(), self.routing_rules.len()))),
                    ),
            )
    }

    fn summary_box(&self, label: &'static str, value: impl Into<SharedString>) -> impl IntoElement {
        v_flex()
            .p(px(12.0))
            .rounded(radius::CONTROL)
            .bg(colors::bg_base())
            .border_1()
            .border_color(colors::border_subtle())
            .gap(px(4.0))
            .child(div().text_size(px(11.0)).text_color(colors::text_muted()).child(label))
            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(colors::text_primary()).child(value.into()))
    }

    fn render_live_preview(&self) -> impl IntoElement {
        let step_idx = self.step.index();
        let show_domains = step_idx >= 1;
        let show_workers = step_idx >= 2;

        // Preview up to 6 representative Coordinators (2 rows of 3) even on 100+ domain monorepos
        let preview_coords: Vec<(String, Rgba, usize)> = if step_idx == 5 || self.domains.len() < 4 {
            let mut list: Vec<(String, Rgba, usize)> = self
                .domains
                .iter()
                .take(6)
                .enumerate()
                .map(|(i, d)| {
                    let prov = self.connected.get(i % self.connected.len()).map(String::as_str).unwrap_or(self.initial_provider);
                    (d.name.clone(), provider_accent(prov), 2)
                })
                .collect();
            if step_idx == 5 {
                let extra = ["API Layer", "Auth Gate", "Storage", "Verify", "CLI", "Telemetry"];
                for (i, name) in extra.iter().enumerate() {
                    if list.len() >= 6 {
                        break;
                    }
                    let prov = self.connected.get((list.len() + i) % self.connected.len()).map(String::as_str).unwrap_or(self.initial_provider);
                    list.push(((*name).to_string(), provider_accent(prov), 2));
                }
            }
            list
        } else {
            self.domains
                .iter()
                .take(6)
                .enumerate()
                .map(|(i, d)| {
                    let prov = self.connected.get(i % self.connected.len()).map(String::as_str).unwrap_or(self.initial_provider);
                    (d.name.clone(), provider_accent(prov), 2)
                })
                .collect()
        };

        let total_workers: usize = preview_coords.iter().map(|c| c.2).sum();
        let root_accent = provider_accent(self.initial_provider);
        let pulse = self.pulse_phase;
        let coord_count = self.domains.len().max(preview_coords.len());
        let coords_for_canvas = preview_coords.clone();
        let orch_label = self.role_orch_name.clone();
        let worker_label = self.role_worker_name.clone();
        let plate_fill = colors::bg_elevated();
        let orch_svg = self.svg_paths.orchestrator.clone();
        let coord_svg = self.svg_paths.coordinator.clone();
        let worker_svg = self.svg_paths.worker.clone();
        let has_orch_svg = orch_svg.is_some();
        let has_coord_svg = coord_svg.is_some();
        let has_worker_svg = worker_svg.is_some();
        let pluralize = |s: &str| -> String {
            if s.ends_with('s') || s.ends_with('S') {
                s.to_string()
            } else {
                format!("{s}s")
            }
        };

        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(radius::ISLAND)
            .bg(colors::bg_card())
            .border_1()
            .border_color(colors::border_subtle())
            .overflow_hidden()
            .child(
                h_flex()
                    .px(px(14.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(colors::border_subtle())
                    .justify_between()
                    .items_center()
                    .child(
                        h_flex()
                            .gap(px(8.0))
                            .items_center()
                            .child(div().w(px(8.0)).h(px(8.0)).rounded_full().bg(colors::signal_green()))
                            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(colors::text_primary()).child(format!(
                                "Live Preview · {} ({} {} · {} {})",
                                self.role_orch_name,
                                coord_count,
                                pluralize(&self.role_coord_name),
                                if show_workers { total_workers } else { 0 },
                                pluralize(&self.role_worker_name)
                            ))),
                    )
                    .when(self.compression_enabled && step_idx >= 3, |this| {
                        this.child(
                            div()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded(radius::BADGE)
                                .bg(colors::signal_green_bg())
                                .text_size(px(11.0))
                                .text_color(colors::signal_green())
                                .child("~68% token save"),
                        )
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(IsoGridCanvas { cam_x: 0.0, cam_y: 0.0, cam_scale: 1.0 })
                    .child(
                        canvas(
                            move |bounds, _, _| (bounds, coords_for_canvas.clone()),
                            move |bounds, (_, coords), window, _| {
                                let w = f32::from(bounds.size.width);
                                let _h = f32::from(bounds.size.height);
                                let ox = f32::from(bounds.origin.x);
                                let oy = f32::from(bounds.origin.y);
                                let root_x = ox + w * 0.5;
                                let root_y = oy + 68.0;

                                if show_domains && !coords.is_empty() {
                                    let cols = coords.len().clamp(1, 3);
                                    for (i, (_, accent, w_count)) in coords.iter().enumerate() {
                                        let row = i / cols;
                                        let col = i % cols;
                                        let spread = 155.0_f32;
                                        let stagger = if row % 2 == 1 { 22.0 } else { -22.0 };
                                        let cx = root_x + (col as f32 - (cols as f32 - 1.0) * 0.5) * spread + stagger;
                                        let cy = oy + 185.0 + (row as f32) * 125.0;

                                        // Edge Root -> Coordinator
                                        let mut pb = PathBuilder::stroke(px(1.6));
                                        pb.move_to(point(px(root_x), px(root_y + 18.0)));
                                        pb.curve_to(
                                            point(px(cx), px(cy - 20.0)),
                                            point(px(root_x), px((root_y + cy) * 0.5)),
                                        );
                                        if let Ok(path) = pb.build() {
                                            let mut c = *accent;
                                            c.a = 0.45;
                                            window.paint_path(path, c);
                                        }

                                        // Pulse packet
                                        let t = (pulse + i as f32 * 0.17) % 1.0;
                                        let omt = 1.0 - t;
                                        let px_x = omt * omt * root_x + 2.0 * omt * t * root_x + t * t * cx;
                                        let px_y = omt * omt * (root_y + 18.0) + 2.0 * omt * t * ((root_y + cy) * 0.5) + t * t * (cy - 20.0);
                                        window.paint_quad(fill(
                                            Bounds::centered_at(point(px(px_x), px(px_y)), size(px(6.0), px(6.0))),
                                            *accent,
                                        ).corner_radii(px(3.0)));

                                        // Workers under Coordinator
                                        if show_workers {
                                            for wi in 0..*w_count {
                                                let wx = cx + (wi as f32 - (*w_count as f32 - 1.0) * 0.5) * 44.0;
                                                let wy = cy + 52.0;
                                                let mut wpb = PathBuilder::stroke(px(1.2));
                                                wpb.move_to(point(px(cx), px(cy + 14.0)));
                                                wpb.line_to(point(px(wx), px(wy - 10.0)));
                                                if let Ok(wp) = wpb.build() {
                                                    let mut wc = *accent;
                                                    wc.a = 0.35;
                                                    window.paint_path(wp, wc);
                                                }
                                                if !has_worker_svg {
                                                    paint_preview_diamond(window, wx, wy, 15.0, 9.0, plate_fill, *accent);
                                                }
                                            }
                                        }

                                        if !has_coord_svg {
                                            paint_preview_diamond(window, cx, cy, 30.0, 17.0, plate_fill, *accent);
                                        }
                                    }
                                }

                                if !has_orch_svg {
                                    paint_preview_diamond(window, root_x, root_y, 42.0, 23.0, plate_fill, root_accent);
                                }
                            },
                        )
                        .size_full(),
                    )
                    // Unit SVG / Icon overlays for Root, Coordinators, and Workers
                    .child(
                        div()
                            .absolute()
                            .top(px(50.0))
                            .left(relative(0.5))
                            .ml(px(-12.0))
                            .w(px(24.0))
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(match orch_svg.as_ref() {
                                Some(p) => img(p.to_path_buf())
                                    .size(px(24.0))
                                    .object_fit(ObjectFit::Contain)
                                    .into_any_element(),
                                None => div()
                                    .text_size(px(16.0))
                                    .text_color(root_accent)
                                    .child(IconName::Sparkles)
                                    .into_any_element(),
                            }),
                    )
                    .when(show_domains && !preview_coords.is_empty(), |this| {
                        let cols = preview_coords.len().clamp(1, 3);
                        let mut el = this;
                        for (i, (_, accent, w_count)) in preview_coords.iter().enumerate() {
                            let row = i / cols;
                            let col = i % cols;
                            let stagger = if row % 2 == 1 { 22.0 } else { -22.0 };
                            let offset_x = (col as f32 - (cols as f32 - 1.0) * 0.5) * 155.0 + stagger;
                            let cy = 185.0 + (row as f32) * 125.0;
                            let col_accent = *accent;

                            el = el.child(
                                div()
                                    .absolute()
                                    .top(px(cy - 11.0))
                                    .left(relative(0.5))
                                    .ml(px(offset_x - 10.0))
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(match coord_svg.as_ref() {
                                        Some(p) => img(p.to_path_buf())
                                            .size(px(20.0))
                                            .object_fit(ObjectFit::Contain)
                                            .into_any_element(),
                                        None => div()
                                            .text_size(px(13.0))
                                            .text_color(col_accent)
                                            .child(IconName::ShieldCheck)
                                            .into_any_element(),
                                    }),
                            );

                            if show_workers {
                                for wi in 0..*w_count {
                                    let w_off_x = offset_x + (wi as f32 - (*w_count as f32 - 1.0) * 0.5) * 44.0;
                                    let wy = cy + 52.0;
                                    el = el.child(
                                        div()
                                            .absolute()
                                            .top(px(wy - 7.0))
                                            .left(relative(0.5))
                                            .ml(px(w_off_x - 7.0))
                                            .w(px(14.0))
                                            .h(px(14.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(match worker_svg.as_ref() {
                                                Some(p) => img(p.to_path_buf())
                                                    .size(px(14.0))
                                                    .object_fit(ObjectFit::Contain)
                                                    .into_any_element(),
                                                None => div()
                                                    .text_size(px(10.0))
                                                    .text_color(col_accent)
                                                    .child(IconName::Bot)
                                                    .into_any_element(),
                                            }),
                                    );
                                }
                            }
                        }
                        el
                    })
                    // Text label overlay for Root
                    .child(
                        div()
                            .absolute()
                            .top(px(84.0))
                            .left(px(0.0))
                            .right(px(0.0))
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded(radius::BADGE)
                                    .bg(colors::bg_frame())
                                    .border_1()
                                    .border_color(root_accent)
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors::text_primary())
                                    .child(orch_label),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .px(px(14.0))
                    .py(px(9.0))
                    .border_t_1()
                    .border_color(colors::border_subtle())
                    .justify_between()
                    .text_size(px(11.0))
                    .text_color(colors::text_muted())
                    .child(format!("Unit labels: {} / {} / {}", self.role_orch_name, self.role_coord_name, worker_label))
                    .child(if step_idx == 5 { "Full 6-Coordinator topology ready" } else { "Updates live as you configure" }),
            )
    }
}

impl Render for OnboardingView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let idx = self.step.index();
        let is_last = idx == OnboardingStep::all().len() - 1;

        v_flex()
            .relative()
            .size_full()
            .p(px(20.0))
            .gap(px(16.0))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .gap(px(10.0))
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).text_color(colors::text_primary()).child("Project Onboarding"))
                            .child(div().text_xs().text_color(colors::text_muted()).child("Connect AI, scan domains, set routing rules & customize your units")),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.0))
                            .children(OnboardingStep::all().iter().copied().map(|s| {
                                let active = s == self.step;
                                Self::ob_pill(("ob-step", s.index()), s.label(), active, None)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.step = s;
                                        cx.notify();
                                    }))
                            })),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .gap(px(16.0))
                    .items_stretch()
                    .overflow_hidden()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .id("ob-step-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .pr(px(4.0))
                                    .child(self.render_step_body(cx)),
                            )
                            .child(
                                h_flex()
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        div()
                                            .id("ob-back")
                                            .cursor_pointer()
                                            .px(px(14.0))
                                            .py(px(8.0))
                                            .rounded(radius::CONTROL)
                                            .bg(colors::bg_card())
                                            .border_1()
                                            .border_color(colors::border_subtle())
                                            .text_xs()
                                            .text_color(if idx == 0 { colors::text_dim() } else { colors::text_primary() })
                                            .child("Back")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if idx > 0 {
                                                    this.step = OnboardingStep::all()[idx - 1];
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                    .child(
                                        h_flex()
                                            .gap(px(10.0))
                                            .items_center()
                                            .child(div().text_xs().text_color(colors::text_muted()).child(format!("Step {} / 6", idx + 1)))
                                            .child(
                                                div()
                                                    .id("ob-terminal-toggle")
                                                    .cursor_pointer()
                                                    .px(px(10.0))
                                                    .py(px(4.0))
                                                    .rounded(radius::PILL)
                                                    .bg(if self.show_terminal { colors::bg_elevated() } else { colors::bg_card() })
                                                    .border_1()
                                                    .border_color(if self.show_terminal { colors::border_card() } else { colors::border_subtle() })
                                                    .text_size(px(11.0))
                                                    .text_color(colors::text_secondary())
                                                    .child(if self.show_terminal {
                                                        "Hide Terminal".to_string()
                                                    } else if self.terminal_logs.is_empty() {
                                                        "Terminal".to_string()
                                                    } else {
                                                        format!("Terminal ({})", self.terminal_logs.len())
                                                    })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.show_terminal = !this.show_terminal;
                                                        cx.notify();
                                                    })),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("ob-next")
                                            .cursor_pointer()
                                            .px(px(16.0))
                                            .py(px(8.0))
                                            .rounded(radius::CONTROL)
                                            .bg(colors::text_primary())
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(colors::bg_frame())
                                            .child(if is_last { "Launch Project" } else { "Continue" })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if is_last {
                                                    this.finish_and_launch(cx);
                                                } else {
                                                    this.step = OnboardingStep::all()[idx + 1];
                                                    cx.notify();
                                                }
                                            })),
                                    ),
                            ),
                    )
                    .child(self.render_live_preview()),
            )
            .when(self.show_terminal, |this| {
                let is_busy = self.scanning
                    || self.suggesting_rules
                    || self.svg_restyling.iter().any(|&b| b);
                let elapsed_secs = self
                    .terminal_task_started
                    .map(|t| t.elapsed().as_secs())
                    .unwrap_or(0);
                let spinner = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
                    [(elapsed_secs as usize) % 10];
                this.child(
                    v_flex()
                        .id("onboarding-terminal-drawer")
                        .w_full()
                        .h(px(180.0))
                        .flex_shrink_0()
                        .rounded(radius::CARD)
                        .bg(colors::bg_card())
                        .border_1()
                        .border_color(colors::border_card())
                        .p(px(12.0))
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(
                                    h_flex()
                                        .gap(px(8.0))
                                        .items_center()
                                        .child(
                                            div()
                                                .w(px(8.0))
                                                .h(px(8.0))
                                                .rounded_full()
                                                .bg(if is_busy {
                                                    colors::signal_amber()
                                                } else {
                                                    colors::signal_green()
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(colors::text_primary())
                                                .child(if is_busy {
                                                    format!("Agent Terminal · {spinner} Running ({elapsed_secs}s)")
                                                } else {
                                                    "Agent Terminal".to_string()
                                                }),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .gap(px(6.0))
                                        .items_center()
                                        .child(
                                            div()
                                                .id("clear-terminal-btn")
                                                .cursor_pointer()
                                                .px(px(8.0))
                                                .py(px(4.0))
                                                .rounded(radius::CONTROL)
                                                .bg(colors::bg_base())
                                                .border_1()
                                                .border_color(colors::border_subtle())
                                                .text_size(px(11.0))
                                                .text_color(colors::text_muted())
                                                .child("Clear")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.terminal_logs.clear();
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            div()
                                                .id("hide-terminal-btn")
                                                .cursor_pointer()
                                                .px(px(8.0))
                                                .py(px(4.0))
                                                .rounded(radius::CONTROL)
                                                .bg(colors::bg_elevated())
                                                .border_1()
                                                .border_color(colors::border_subtle())
                                                .text_size(px(11.0))
                                                .text_color(colors::text_primary())
                                                .child("Hide")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.show_terminal = false;
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                        .child(
                            v_flex()
                                .id("onboarding-terminal-scroll")
                                .track_scroll(&self.terminal_scroll)
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .overflow_y_scroll()
                                .p(px(10.0))
                                .gap(px(3.0))
                                .rounded(radius::CONTROL)
                                .bg(colors::bg_base())
                                .border_1()
                                .border_color(colors::border_subtle())
                                .when(self.terminal_logs.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .font_family("Menlo")
                                            .text_color(colors::text_dim())
                                            .child("No agent output yet."),
                                    )
                                })
                                .children(self.terminal_logs.iter().map(|line| {
                                    div()
                                        .text_xs()
                                        .font_family("Menlo")
                                        .text_color(colors::text_secondary())
                                        .child(line.clone())
                                }))
                                .when(is_busy, |el| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .font_family("Menlo")
                                            .text_color(colors::signal_amber())
                                            .child(format!(
                                                "{spinner} Working via {}... ({elapsed_secs}s elapsed)",
                                                provider_short(self.initial_provider)
                                            )),
                                    )
                                }),
                        ),
                )
            })
    }
}

fn paint_preview_diamond(
    window: &mut Window,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    fill_color: Rgba,
    stroke_color: Rgba,
) {
    // 2.5D thickness base
    let mut base = PathBuilder::fill();
    base.move_to(point(px(cx - rx), px(cy)));
    base.line_to(point(px(cx), px(cy + ry)));
    base.line_to(point(px(cx + rx), px(cy)));
    base.line_to(point(px(cx + rx), px(cy + 6.0)));
    base.line_to(point(px(cx), px(cy + ry + 6.0)));
    base.line_to(point(px(cx - rx), px(cy + 6.0)));
    base.close();
    if let Ok(p) = base.build() {
        let mut side = stroke_color;
        side.a = 0.28;
        window.paint_path(p, side);
    }

    // Top diamond fill
    let mut top = PathBuilder::fill();
    top.move_to(point(px(cx), px(cy - ry)));
    top.line_to(point(px(cx + rx), px(cy)));
    top.line_to(point(px(cx), px(cy + ry)));
    top.line_to(point(px(cx - rx), px(cy)));
    top.close();
    if let Ok(p) = top.build() {
        window.paint_path(p, fill_color);
    }

    // Top diamond stroke
    let mut border = PathBuilder::stroke(px(1.5));
    border.move_to(point(px(cx), px(cy - ry)));
    border.line_to(point(px(cx + rx), px(cy)));
    border.line_to(point(px(cx), px(cy + ry)));
    border.line_to(point(px(cx - rx), px(cy)));
    border.close();
    if let Ok(p) = border.build() {
        window.paint_path(p, stroke_color);
    }
}

fn probe_provider(pid: &str) -> (bool, SharedString) {
    match pid {
        "anthropic" => probe_model_cmd(
            "claude",
            &["-p", "Reply OK", "--output-format", "text"],
            "ANTHROPIC_API_KEY",
            "Claude",
        ),
        "openai" => probe_model_cmd("codex", &["login", "status"], "OPENAI_API_KEY", "Codex"),
        "gemini" => probe_model_cmd("gemini", &["-p", "Reply OK"], "GEMINI_API_KEY", "Gemini"),
        "coderabbit" => probe_model_cmd(
            "coderabbit",
            &["auth", "status", "--agent"],
            "CODERABBIT_API_KEY",
            "CodeRabbit",
        ),
        "ollama" => {
            let addr: SocketAddr = "127.0.0.1:11434".parse().unwrap();
            if TcpStream::connect_timeout(&addr, Duration::from_millis(350)).is_ok() {
                (true, "Ollama running on :11434 ✓".into())
            } else {
                (false, "Ollama not running on :11434".into())
            }
        }
        _ => (false, "Unknown provider".into()),
    }
}

fn probe_model_cmd(
    bin: &str,
    args: &[&str],
    env_var: &str,
    label: &str,
) -> (bool, SharedString) {
    let path_env = format!(
        "{}/.local/bin:/opt/homebrew/bin:/usr/local/bin:{}",
        std::env::var("HOME").unwrap_or_default(),
        std::env::var("PATH").unwrap_or_default()
    );
    match StdCommand::new(bin)
        .args(args)
        .env("PATH", path_env)
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if bin == "coderabbit" && stdout.contains("\"authenticated\":false") {
                return (false, "CodeRabbit not authenticated".into());
            }
            let summary = stdout.lines().next().unwrap_or("").trim();
            if bin == "codex" && !summary.is_empty() {
                (true, format!("{summary} ✓").into())
            } else {
                (true, format!("{label} ready ✓").into())
            }
        }
        Ok(out) => {
            if std::env::var(env_var).map(|v| !v.trim().is_empty()).unwrap_or(false) {
                return (true, format!("{env_var} set ✓").into());
            }
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let detail = if !stderr.is_empty() { stderr } else { stdout };
            let short: String = detail.lines().next().unwrap_or("Auth required").chars().take(48).collect();
            (false, short.into())
        }
        Err(_) => {
            if std::env::var(env_var).map(|v| !v.trim().is_empty()).unwrap_or(false) {
                (true, format!("{env_var} set ✓").into())
            } else {
                (false, format!("{label} CLI not installed").into())
            }
        }
    }
}

fn copy_svg_to_project(repo_root: &std::path::Path, role_key: &str, src: &std::path::Path) -> PathBuf {
    let icons_dir = ProjectConfig::icons_dir(repo_root);
    if src.starts_with(&icons_dir) && src.is_file() {
        return src.to_path_buf();
    }
    if std::fs::create_dir_all(&icons_dir).is_ok() {
        let file_name = if src
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.contains("_restyled"))
        {
            format!("{role_key}_restyled.svg")
        } else {
            format!("{role_key}.svg")
        };
        let dest = icons_dir.join(file_name);
        if std::fs::copy(src, &dest).is_ok() {
            return dest;
        }
    }
    src.to_path_buf()
}
