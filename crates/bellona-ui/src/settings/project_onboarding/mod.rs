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

mod finish;
mod role_art;
mod scanning;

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
            let mut st = InputState::new(window, cx).placeholder("Captain");
            st.set_value("Captain", window, cx);
            st
        });
        let role_coord_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Mate");
            st.set_value("Mate", window, cx);
            st
        });
        let role_worker_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Bot");
            st.set_value("Bot", window, cx);
            st
        });

        let sub_orch = cx.subscribe(&role_orch_input, |this, ent, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let val = ent.read(cx).value().to_string();
                this.role_orch_name = if val.trim().is_empty() {
                    "Captain".into()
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
                    "Mate".into()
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
                    "Bot".into()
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
            role_orch_name: "Captain".into(),
            role_coord_name: "Mate".into(),
            role_worker_name: "Bot".into(),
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
}

#[cfg(test)]
mod tests;
