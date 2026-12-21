pub mod ui;

use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::time::{Duration, Instant};

use bellona_core::settings::{
    AgentConnection, AgentConnectionType, ApiDialect, BellonaSettings, ProjectSettings,
    RpcTransport, project_icons_dir,
};
use bellona_core::{
    AI_DOMAIN_SCAN_PROMPT, DiscoveredDomain, RoleNames, RoleSvgPaths, RoutingRule,
    ai_discover_workspace_domains_streaming_with_binary, build_ai_scan_command,
    discover_workspace_domains, parse_ai_scan_output, restyle_svg_with_ai_streaming_with_binary,
};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::*;
use terminal_ui::terminal_core::RunError;
use uuid::Uuid;

use crate::app::{TerminalLogSink, TerminalTaskSink};
use crate::settings::SettingsStore;

pub struct OnboardingCompletedEvent {
    pub project: ProjectSettings,
    pub domains: Vec<DiscoveredDomain>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OnboardingStep {
    ProjectScan,
    AgentRules,
    SecurityCompression,
    RolesAndIcons,
    ReviewLaunch,
}

impl OnboardingStep {
    pub fn all() -> &'static [OnboardingStep] {
        &[
            OnboardingStep::ProjectScan,
            OnboardingStep::AgentRules,
            OnboardingStep::SecurityCompression,
            OnboardingStep::RolesAndIcons,
            OnboardingStep::ReviewLaunch,
        ]
    }

    pub fn index(self) -> usize {
        match self {
            OnboardingStep::ProjectScan => 0,
            OnboardingStep::AgentRules => 1,
            OnboardingStep::SecurityCompression => 2,
            OnboardingStep::RolesAndIcons => 3,
            OnboardingStep::ReviewLaunch => 4,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            OnboardingStep::ProjectScan => "1. Project Scan",
            OnboardingStep::AgentRules => "2. Agent Rules",
            OnboardingStep::SecurityCompression => "3. Compression",
            OnboardingStep::RolesAndIcons => "4. Roles & SVG",
            OnboardingStep::ReviewLaunch => "5. Map & Launch",
        }
    }
}

// Chat uses ACP, but a domain scan needs a one-shot run with a private output file.
struct RovoScan {
    binary: String,
}

impl RovoScan {
    fn for_agent(agent: &AgentConnection) -> Option<Self> {
        let binary = match &agent.agent_type {
            AgentConnectionType::LocalCli { binary, .. } => binary.trim().to_owned(),
            AgentConnectionType::Protocol {
                transport: RpcTransport::Stdio,
                endpoint,
            } => crate::app::split_command(endpoint).into_iter().next()?,
            _ => return None,
        };
        (Path::new(&binary).file_name()? == "rovo").then_some(Self { binary })
    }

    fn run(
        &self,
        path: &Path,
        prompt: &str,
        log: impl FnMut(&str),
    ) -> (Vec<DiscoveredDomain>, String) {
        ai_discover_workspace_domains_streaming_with_binary(
            path,
            "rovo",
            Some(&self.binary),
            Some(prompt),
            log,
        )
    }
}

pub fn agent_provider_key(agent: &AgentConnection) -> &'static str {
    if RovoScan::for_agent(agent).is_some() {
        return "rovo";
    }
    let lower = agent.name.to_ascii_lowercase();
    if lower.contains("claude") || lower.contains("anthropic") {
        return "anthropic";
    }
    if lower.contains("codex") || lower.contains("openai") || lower.contains("gpt") {
        return "openai";
    }
    if lower.contains("antigravity") || lower.contains("agy") {
        return "antigravity";
    }
    if lower.contains("gemini") {
        return "gemini";
    }
    if lower.contains("coderabbit") {
        return "coderabbit";
    }
    if lower.contains("ollama") {
        return "ollama";
    }
    match &agent.agent_type {
        AgentConnectionType::LocalCli { binary, .. } => {
            let b = binary.to_ascii_lowercase();
            if b.contains("claude") {
                "anthropic"
            } else if b.contains("codex") {
                "openai"
            } else if b.contains("agy") || b.contains("antigravity") {
                "antigravity"
            } else if b.contains("gemini") {
                "gemini"
            } else if b.contains("coderabbit") {
                "coderabbit"
            } else if b.contains("ollama") {
                "ollama"
            } else {
                "anthropic"
            }
        }
        AgentConnectionType::HttpApi { dialect, .. } => match dialect {
            ApiDialect::Anthropic => "anthropic",
            ApiDialect::OpenAi => "openai",
            ApiDialect::Gemini => "gemini",
            ApiDialect::Custom => "anthropic",
        },
        _ => "anthropic",
    }
}

#[derive(Clone, Copy)]
struct ProviderInfo {
    id: &'static str,
    #[allow(dead_code)]
    name: &'static str,
    short: &'static str,
}

const PROVIDERS: &[ProviderInfo] = &[
    ProviderInfo {
        id: "rovo",
        name: "Rovo",
        short: "Rovo",
    },
    ProviderInfo {
        id: "anthropic",
        name: "Claude (Anthropic)",
        short: "Claude",
    },
    ProviderInfo {
        id: "openai",
        name: "Codex / GPT (OpenAI)",
        short: "Codex",
    },
    ProviderInfo {
        id: "antigravity",
        name: "Antigravity (agy)",
        short: "Antigravity",
    },
    ProviderInfo {
        id: "gemini",
        name: "Gemini (Google)",
        short: "Gemini",
    },
    ProviderInfo {
        id: "coderabbit",
        name: "CodeRabbit Cloud",
        short: "CodeRabbit",
    },
    ProviderInfo {
        id: "ollama",
        name: "Ollama (Local)",
        short: "Ollama",
    },
];

fn provider_short(id: &str) -> &'static str {
    PROVIDERS
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.short)
        .unwrap_or("Claude")
}

fn provider_accent(id: &str, t: &gpui_kit::component::Theme) -> Rgba {
    match id {
        "anthropic" => t.warning_foreground.into(),
        "openai" | "rovo" => t.info_foreground.into(),
        "coderabbit" => t.danger_foreground.into(),
        "antigravity" | "gemini" => t.success_foreground.into(),
        _ => rgb(0xa78bfa),
    }
}

fn counted_label(count: usize, label: &str) -> String {
    let suffix = if count == 1 || label.ends_with(['s', 'S']) {
        ""
    } else {
        "s"
    };
    format!("{count} {label}{suffix}")
}

#[derive(PartialEq)]
enum ScanState {
    Pending,
    Running,
    Ready(PathBuf),
    InvalidFolder,
}

impl ScanState {
    fn can_launch(&self, path: &Path) -> bool {
        matches!(self, Self::Ready(root) if root == path)
    }
}

pub struct OnboardingView {
    project_id: Uuid,
    step: OnboardingStep,
    initial_provider: &'static str,
    connected: Vec<String>,
    selected_agent_ids: Vec<Uuid>,
    scan_agent_id: Option<Uuid>,
    suggest_agent_id: Option<Uuid>,

    project_path_input: Entity<InputState>,
    scan_prompt_input: Entity<TextareaState>,
    show_prompt_editor: bool,
    domains: Vec<DiscoveredDomain>,
    scan_status: SharedString,
    scan_state: ScanState,
    manifest_task: Option<Task<()>>,

    routing_rules: Vec<RoutingRule>,
    suggested_rules: Vec<RoutingRule>,
    suggesting_rules: bool,
    suggest_status: Option<SharedString>,
    rule_input: Entity<InputState>,
    new_rule_provider: String,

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

// A settings refresh may reorder the agent map when another preset is saved.
fn onboarding_agents(settings: &BellonaSettings, selected: Option<Uuid>) -> Vec<&AgentConnection> {
    let preferred = selected
        .filter(|id| settings.agents.contains_key(id))
        .or_else(|| {
            let id = settings.active_project?;
            settings.projects.iter().find(|p| p.id == id)?.default_agent
        });
    let mut agents: Vec<_> = settings.agents.values().collect();
    agents.sort_by_key(|agent| (Some(agent.id) != preferred, &agent.name, agent.id));
    agents
}

impl OnboardingView {
    pub fn new(repo_root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        let rule_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. UI-only tasks -> Claude"));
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

        // Subtle 30fps ambient pulse ticker only when ReviewLaunch is active.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;
                let alive = this
                    .update(cx, |view, cx| {
                        let is_review = view.step == OnboardingStep::ReviewLaunch
                            && cx.global::<crate::router::Router>().active_route()
                                == crate::router::Route::Settings(
                                    crate::router::SettingRoutes::ProjectOnboarding,
                                );
                        if is_review {
                            let dt = view.last_tick.elapsed().as_secs_f32().min(0.1);
                            view.last_tick = Instant::now();
                            view.pulse_phase = (view.pulse_phase + dt * 0.45) % 1.0;
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();

        let sub_path = cx.subscribe(&project_path_input, |this, _, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            if this.scan_state == ScanState::Running {
                this.domains.clear();
                this.scan_status =
                    "Folder changed. Checking the new folder when the current scan finishes."
                        .into();
                cx.notify();
            } else {
                this.refresh_manifests(cx);
            }
        });

        cx.observe_global::<SettingsStore>(|this, cx| {
            this.sync_agents_from_store(cx);
            cx.notify();
        })
        .detach();

        let mut view = Self {
            project_id: Uuid::new_v4(),
            step: OnboardingStep::ProjectScan,
            initial_provider: "anthropic",
            connected: Vec::new(),
            selected_agent_ids: Vec::new(),
            scan_agent_id: None,
            suggest_agent_id: None,
            project_path_input,
            scan_prompt_input,
            show_prompt_editor: false,
            domains: Vec::new(),
            scan_status: SharedString::default(),
            scan_state: ScanState::Pending,
            manifest_task: None,
            routing_rules: Vec::new(),
            suggested_rules: vec![
                RoutingRule {
                    tag: "UI & Layout".into(),
                    instruction: "All UI-only tasks (components, styling, animations) -> Claude"
                        .into(),
                    provider: "anthropic".into(),
                },
                RoutingRule {
                    tag: "Architecture".into(),
                    instruction: "Deep thinking, concurrency, state & merge-tree logic -> Codex"
                        .into(),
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
            _subscriptions: vec![sub_path, sub_orch, sub_coord, sub_worker],
        };
        view.sync_agents_from_store(cx);
        view.refresh_manifests(cx);
        view
    }

    pub fn sync_agents_from_store(&mut self, cx: &App) {
        let agents = onboarding_agents(
            &cx.global::<SettingsStore>().settings,
            self.selected_agent_ids.first().copied(),
        );
        self.selected_agent_ids = agents.iter().map(|a| a.id).collect();
        let mut connected = Vec::new();
        for a in &agents {
            let key = agent_provider_key(a).to_string();
            if !connected.contains(&key) {
                connected.push(key);
            }
        }
        if let Some(first) = agents.first() {
            self.initial_provider = agent_provider_key(first);
            self.new_rule_provider = self.initial_provider.to_string();
        }
        if !self
            .scan_agent_id
            .is_some_and(|id| agents.iter().any(|a| a.id == id))
        {
            self.scan_agent_id = agents.first().map(|a| a.id);
        }
        if !self
            .suggest_agent_id
            .is_some_and(|id| agents.iter().any(|a| a.id == id))
        {
            self.suggest_agent_id = agents.first().map(|a| a.id);
        }
        self.connected = connected;
    }

    fn selected_agent<'a>(&self, id: Option<Uuid>, cx: &'a App) -> Option<&'a AgentConnection> {
        let agents = &cx.global::<SettingsStore>().settings.agents;
        id.and_then(|aid| agents.get(&aid))
            .or_else(|| agents.values().next())
    }

    pub(super) fn scan_provider(&self, cx: &App) -> &'static str {
        self.selected_agent(self.scan_agent_id, cx)
            .map(agent_provider_key)
            .unwrap_or(self.initial_provider)
    }

    pub(super) fn scan_agent_label(&self, cx: &App) -> String {
        self.selected_agent(self.scan_agent_id, cx)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| provider_short(self.initial_provider).to_string())
    }

    fn scan_agent_binary(&self, cx: &App) -> Option<String> {
        match &self.selected_agent(self.scan_agent_id, cx)?.agent_type {
            AgentConnectionType::LocalCli { binary, .. } if !binary.trim().is_empty() => {
                Some(binary.clone())
            }
            _ => None,
        }
    }

    pub(super) fn suggest_provider(&self, cx: &App) -> &'static str {
        self.selected_agent(self.suggest_agent_id, cx)
            .map(agent_provider_key)
            .unwrap_or(self.initial_provider)
    }

    pub(super) fn suggest_agent_label(&self, cx: &App) -> String {
        self.selected_agent(self.suggest_agent_id, cx)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| provider_short(self.initial_provider).to_string())
    }

    pub(super) fn suggest_agent_binary(&self, cx: &App) -> Option<String> {
        match &self.selected_agent(self.suggest_agent_id, cx)?.agent_type {
            AgentConnectionType::LocalCli { binary, .. } if !binary.trim().is_empty() => {
                Some(binary.clone())
            }
            _ => None,
        }
    }

    fn toggle_project_agent(&mut self, id: Uuid, provider_key: &str) {
        if let Some(pos) = self.selected_agent_ids.iter().position(|x| *x == id) {
            if self.selected_agent_ids.len() > 1 {
                self.selected_agent_ids.remove(pos);
            }
        } else {
            self.selected_agent_ids.push(id);
            if !self.connected.iter().any(|p| p == provider_key) {
                self.connected.push(provider_key.to_string());
            }
        }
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
                        view.scan_project(window, cx);
                        cx.notify();
                    });
                });
            }
        })
        .detach();
    }

    #[allow(dead_code)]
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

    pub fn open_output_terminal(&self, cx: &mut App) {
        if let Some(sink) = cx.try_global::<TerminalLogSink>().map(|s| s.0.clone()) {
            sink(None, cx);
        }
    }

    pub fn push_terminal_line(&self, line: impl Into<String>, cx: &mut App) {
        let line = line.into();
        if let Some(sink) = cx.try_global::<TerminalLogSink>().map(|s| s.0.clone()) {
            sink(Some(line), cx);
        }
    }

    fn project_path(&self, cx: &App) -> PathBuf {
        PathBuf::from(self.project_path_input.read(cx).value().trim())
    }

    // Replacing the task cancels a pending refresh when typing or starting an AI scan.
    fn refresh_manifests(&mut self, cx: &mut Context<Self>) {
        self.domains.clear();
        self.scan_state = ScanState::Pending;
        self.scan_status = "Checking project folder...".into();
        let path = self.project_path(cx);
        self.manifest_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let (path, domains) = cx
                .background_executor()
                .spawn(async move {
                    let domains = path.is_dir().then(|| discover_workspace_domains(&path));
                    (path, domains)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Some(domains) = domains {
                    view.complete_scan(path, domains, "Manifest scan", cx);
                } else {
                    view.scan_state = ScanState::InvalidFolder;
                    view.scan_status = "Choose an existing project folder.".into();
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn complete_scan(
        &mut self,
        path: PathBuf,
        domains: Vec<DiscoveredDomain>,
        via: &str,
        cx: &mut Context<Self>,
    ) {
        if self.project_path(cx) != path {
            self.refresh_manifests(cx);
            return;
        }
        self.scan_state = ScanState::Ready(path);
        self.scan_status = format!(
            "Scan complete ({via}) · {} discovered",
            counted_label(domains.len(), "domain")
        )
        .into();
        self.domains = domains;
        cx.notify();
    }

    fn scan_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scan_state == ScanState::Running {
            return;
        }
        let path = self.project_path(cx);
        if !path.is_dir() {
            self.refresh_manifests(cx);
            return;
        }
        let custom_prompt = self.scan_prompt_input.read(cx).value().to_string();
        let label = self.scan_agent_label(cx);
        if let Some(scan) = self
            .selected_agent(self.scan_agent_id, cx)
            .and_then(RovoScan::for_agent)
        {
            self.manifest_task = None;
            self.scan_state = ScanState::Running;
            self.scan_status = format!("Scanning {} with {label}...", path.display()).into();
            self.push_terminal_line(format!("Scanning with {}", scan.binary), cx);
            cx.notify();
            let task = cx.background_executor().spawn(async move {
                let mut lines = Vec::new();
                let (domains, source) =
                    scan.run(&path, &custom_prompt, |line| lines.push(line.to_owned()));
                (path, domains, source, lines)
            });
            cx.spawn(async move |this, cx| {
                let (path, domains, source, lines) = task.await;
                let _ = this.update(cx, |view, cx| {
                    for line in lines {
                        view.push_terminal_line(line, cx);
                    }
                    let via = if source == "ai:rovo" {
                        &label
                    } else {
                        "Manifest fallback"
                    };
                    view.complete_scan(path, domains, via, cx);
                });
            })
            .detach();
            return;
        }
        let prov = self.scan_provider(cx);
        if prov == "rovo" {
            self.scan_status = "Rovo connection unavailable. Choose a scan agent.".into();
            cx.notify();
            return;
        }
        let bin_override = self.scan_agent_binary(cx);
        let cmd = build_ai_scan_command(&path, prov, bin_override.as_deref(), Some(&custom_prompt));

        let Some(term_view) = cx
            .try_global::<TerminalTaskSink>()
            .map(|s| s.0.clone())
            .and_then(|cb| {
                cx.update_global::<TerminalTaskSink, _>(|_, cx| cb(path.clone(), window, cx))
            })
        else {
            self.refresh_manifests(cx);
            return;
        };

        self.manifest_task = None;
        self.scan_state = ScanState::Running;
        self.scan_status = format!("Scanning {} with {label}...", path.display()).into();

        cx.spawn(async move |this, cx| {
            // Wait for the newly spawned shell prompt to become ready (max ~10s).
            let mut receiver = None;
            for _ in 0..200 {
                let attempt = term_view.update(cx, |v, cx| v.run(&cmd, cx));
                match attempt {
                    Ok(rx) => {
                        receiver = Some(rx);
                        break;
                    }
                    Err(RunError::Starting) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(50))
                            .await;
                    }
                    Err(_) => break,
                }
            }

            let parsed_domains = if let Some(rx) = receiver {
                match rx.await {
                    Ok(res) => parse_ai_scan_output(&res.output, prov)
                        .ok()
                        .filter(|d| !d.is_empty()),
                    Err(_) => None,
                }
            } else {
                None
            };

            let (domains, via) = match parsed_domains {
                Some(d) => (d, label.as_str()),
                None => {
                    let scan_path = path.clone();
                    let fallback = cx
                        .background_executor()
                        .spawn(async move { discover_workspace_domains(&scan_path) })
                        .await;
                    (fallback, "Manifest scan")
                }
            };

            let _ = this.update(cx, |view, cx| {
                view.complete_scan(path, domains, via, cx);
            });
        })
        .detach();
    }

    fn pick_svg_for_role(&mut self, role_idx: usize, cx: &mut Context<Self>) {
        let icons_dir = project_icons_dir(self.project_id);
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
                            return Some(copy_svg_to_dir(&icons_dir, role_key, &PathBuf::from(s)));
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
        let prov = self.suggest_provider(cx);
        if prov == "rovo" || self.svg_restyling[role_idx] {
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
        // Restyle the upload again, not the last restyle: redrawing a redraw drifts.
        let src = match src.with_file_name(format!("{role_key}.svg")) {
            original if src.ends_with(format!("{role_key}_restyled.svg")) && original.is_file() => {
                original
            }
            _ => src,
        };
        let bin_override = self.suggest_agent_binary(cx);
        let agent_label = self.suggest_agent_label(cx);
        let out_dir = project_icons_dir(self.project_id);

        self.svg_restyling[role_idx] = true;
        self.open_output_terminal(cx);
        self.push_terminal_line(format!("── Restyle {role_name} SVG ({agent_label}) ──"), cx);
        self.svg_restyle_note =
            Some(format!("Restyling the {role_name} piece with {agent_label}...").into());

        enum RestyleMsg {
            Line(String),
            Done(Result<PathBuf, String>),
        }

        let (tx, rx) = std::sync::mpsc::channel::<RestyleMsg>();
        let role_name_for_task = role_name.clone();
        std::thread::spawn(move || {
            let res = restyle_svg_with_ai_streaming_with_binary(
                &src,
                role_key,
                &role_name_for_task,
                prov,
                bin_override.as_deref(),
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
                                RestyleMsg::Line(l) => view.push_terminal_line(l, cx),
                                RestyleMsg::Done(res) => {
                                    view.svg_restyling[role_idx] = false;
                                    match res {
                                        Ok(dest) => {
                                            match role_idx {
                                                0 => view.svg_paths.orchestrator = Some(dest),
                                                1 => view.svg_paths.coordinator = Some(dest),
                                                _ => view.svg_paths.worker = Some(dest),
                                            }
                                            view.svg_restyled[role_idx] = true;
                                            view.svg_restyle_note = Some(
                                                format!(
                                                    "Restyled the {role_name} piece with {agent_label} ✓"
                                                )
                                                .into(),
                                            );
                                        }
                                        Err(e) => {
                                            view.push_terminal_line(format!("error: {e}"), cx);
                                            view.svg_restyle_note =
                                                Some(format!("Restyle failed: {e}").into());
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
        let repo_root = self.project_path(cx);
        if !self.scan_state.can_launch(&repo_root) {
            return;
        }
        if !repo_root.is_dir() {
            self.step = OnboardingStep::ProjectScan;
            self.refresh_manifests(cx);
            return;
        }
        // A relative entry must reopen in the same folder after an app restart.
        let repo_root = std::path::absolute(&repo_root).unwrap_or(repo_root);
        let icons_dir = project_icons_dir(self.project_id);
        let custom_svg_paths = RoleSvgPaths {
            orchestrator: self
                .svg_paths
                .orchestrator
                .as_ref()
                .map(|p| copy_svg_to_dir(&icons_dir, "orchestrator", p)),
            coordinator: self
                .svg_paths
                .coordinator
                .as_ref()
                .map(|p| copy_svg_to_dir(&icons_dir, "coordinator", p)),
            worker: self
                .svg_paths
                .worker
                .as_ref()
                .map(|p| copy_svg_to_dir(&icons_dir, "worker", p)),
        };
        let name = repo_root
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Project")
            .to_string();
        let project = ProjectSettings {
            id: self.project_id,
            name,
            default_agent: self.selected_agent_ids.first().copied(),
            available_agents: self.selected_agent_ids.clone(),
            project_locations: vec![repo_root],
            plugins: Vec::new(),
            skills: Vec::new(),
            rules: self
                .routing_rules
                .iter()
                .map(|r| r.instruction.clone())
                .collect(),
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
            orchestrator: Default::default(),
        };
        // The wizard is reused for subsequent projects. Keep their domain files separate.
        self.project_id = Uuid::new_v4();
        self.step = OnboardingStep::ProjectScan;
        cx.emit(OnboardingCompletedEvent {
            project,
            domains: self.domains.clone(),
        });
    }
}

fn copy_svg_to_dir(icons_dir: &std::path::Path, role_key: &str, src: &std::path::Path) -> PathBuf {
    if src.starts_with(icons_dir) && src.is_file() {
        return src.to_path_buf();
    }
    if std::fs::create_dir_all(icons_dir).is_ok() {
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

#[cfg(test)]
mod tests {
    use super::{
        AgentConnection, AgentConnectionType, RovoScan, RpcTransport, Uuid, agent_provider_key,
        provider_short,
    };

    fn local(binary: &str) -> AgentConnection {
        serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(),
            "name": "My Claude alternative",
            "agent_type": {"type": "local_cli", "binary": binary, "args": ["acp"]}
        }))
        .unwrap()
    }

    #[test]
    fn launch_requires_a_completed_scan_of_the_current_folder() {
        use super::ScanState;
        let root = std::path::Path::new("/project");
        assert!(!ScanState::Running.can_launch(root));
        assert!(!ScanState::Pending.can_launch(root));
        assert!(!ScanState::InvalidFolder.can_launch(root));
        let ready = ScanState::Ready(root.into());
        assert!(ready.can_launch(root));
        assert!(!ready.can_launch(std::path::Path::new("/changed")));
    }

    #[test]
    fn saved_rovo_is_identified_by_executable_before_display_name() {
        let agent = local("/opt/custom tools/rovo");
        assert_eq!(agent_provider_key(&agent), "rovo");
        assert_eq!(provider_short("rovo"), "Rovo");
        let mut unrelated = local("/opt/rovo/codex");
        unrelated.name = "Rovo".into();
        assert_eq!(agent_provider_key(&unrelated), "openai");
        assert_ne!(agent_provider_key(&local("my-rovo")), "rovo");
        assert!(RovoScan::for_agent(&unrelated).is_none());
    }

    #[test]
    fn adding_rovo_preserves_the_project_default_and_current_choice() {
        let mut original = local("codex");
        original.name = "Work".into();
        let rovo = local("/opt/tools/rovo");
        let project = Uuid::new_v4();
        let mut settings: super::BellonaSettings = serde_json::from_value(serde_json::json!({
            "active_project": project,
            "projects": [{"id": project, "name": "Example", "default_agent": original.id}]
        }))
        .unwrap();
        settings.agents.insert(original.id, original.clone());
        settings.agents.insert(rovo.id, rovo.clone());
        let agents = super::onboarding_agents(&settings, None);
        assert_eq!(agents, [&original, &rovo]);
        assert_eq!(super::onboarding_agents(&settings, Some(rovo.id))[0], &rovo);
        assert_eq!(settings.projects[0].default_agent, Some(original.id));
    }

    #[test]
    fn stdio_rovo_preserves_a_quoted_program_path() {
        let mut agent = local("codex");
        agent.agent_type = AgentConnectionType::Protocol {
            transport: RpcTransport::Stdio,
            endpoint: r#""/opt/my tools/rovo" acp"#.into(),
        };
        assert_eq!(agent_provider_key(&agent), "rovo");
        assert_eq!(
            RovoScan::for_agent(&agent).unwrap().binary,
            "/opt/my tools/rovo"
        );
    }

    #[cfg(unix)]
    #[test]
    fn wizard_runs_the_selected_rovo_and_reports_manifest_fallback() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let tools = root.join("custom tools");
        fs::create_dir(&tools).unwrap();
        let binary = tools.join("rovo");
        fs::write(&binary, r#"#!/bin/sh
set -eu
test "$1" = run && test "$2" = --output-file || exit 1
case "$7" in *"Map the weather CLI"*) ;; *) exit 2 ;; esac
echo "$0" > invoked
echo '{"domains":[{"id":"weather","name":"Weather","glob_scope":"tools/weather/**","evidence":"tools/weather/Cargo.toml"}]}' > "$3"
"#).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        let preset = bellona_core::settings::DetectedCli {
            id: "rovo",
            name: "Rovo",
            binary: "rovo",
            default_args: "acp",
            path: Some(binary.clone()),
        };
        let agent = local(crate::settings::agent_onboarding::preset_binary(&preset));
        let scan = RovoScan::for_agent(&agent).unwrap();
        assert_eq!(scan.binary, binary.to_str().unwrap());
        let (domains, source) = scan.run(root, "Map the weather CLI", |_| {});
        assert_eq!(source, "ai:rovo");
        assert_eq!(domains[0].glob_scope, "tools/weather/**");
        assert_eq!(
            fs::read_to_string(root.join("invoked")).unwrap().trim(),
            scan.binary
        );

        fs::write(&binary, "#!/bin/sh\necho offline >&2\nexit 1\n").unwrap();
        let mut log = String::new();
        let (_, source) = scan.run(root, "", |line| log.push_str(line));
        assert_eq!(source, "manifest-fallback");
        assert!(log.contains("offline"));
        fs::remove_file(binary).unwrap();
        assert_eq!(scan.run(root, "", |_| {}).1, "manifest-fallback");
    }
}
