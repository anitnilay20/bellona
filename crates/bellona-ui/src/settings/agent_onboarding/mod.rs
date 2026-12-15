pub mod ui;

use std::collections::HashMap;
use std::rc::Rc;

use bellona_core::settings::{
    AgentConnection, AgentConnectionType, ApiDialect, DetectedCli, RpcTransport, detect_local_clis,
};
use gpui_kit::component::input::InputState;
use gpui_kit::{App, AppContext, Context, Entity, Window};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct TestBannerState {
    pub ok: bool,
    pub title: String,
    pub detail: String,
}

pub struct AgentOnboarding {
    pub active_type: AgentConnectionType,
    pub detected_clis: Vec<DetectedCli>,
    pub name_input: Entity<InputState>,

    // LocalCli fields
    pub binary_input: Entity<InputState>,
    pub args_input: Entity<InputState>,
    pub env_input: Entity<InputState>,

    // HttpApi fields
    pub dialect: ApiDialect,
    pub base_url_input: Entity<InputState>,
    pub model_input: Entity<InputState>,
    pub secret_ref_input: Entity<InputState>,

    // SshRemote fields
    pub host_input: Entity<InputState>,
    pub user_input: Entity<InputState>,
    pub port_input: Entity<InputState>,
    pub remote_binary_input: Entity<InputState>,

    // CloudAgent fields
    pub provider_input: Entity<InputState>,
    pub org_input: Entity<InputState>,
    pub access_mode_input: Entity<InputState>,

    // Protocol fields
    pub transport: RpcTransport,
    pub endpoint_input: Entity<InputState>,

    pub test_status: Option<TestBannerState>,
    pub onboarded_agents: Vec<AgentConnection>,

    pub on_save_agent: Option<Rc<dyn Fn(&AgentConnection, &mut Window, &mut App)>>,
    pub on_remove_agent: Option<Rc<dyn Fn(Uuid, &mut Window, &mut App)>>,
    pub on_continue: Option<Rc<dyn Fn(&mut Window, &mut App)>>,
}

impl AgentOnboarding {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let make_input =
            |window: &mut Window, cx: &mut Context<Self>, placeholder: &str, value: &str| {
                let placeholder = placeholder.to_string();
                let value = value.to_string();
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(placeholder)
                        .default_value(value)
                })
            };

        Self {
            active_type: AgentConnectionType::default_variants()[0].clone(),
            detected_clis: detect_local_clis(),
            name_input: make_input(window, cx, "e.g. Claude Code, Codex CLI", "Claude Code"),
            binary_input: make_input(window, cx, "claude", "claude"),
            args_input: make_input(window, cx, "-p", "-p"),
            env_input: make_input(window, cx, "KEY=VALUE (comma-separated)", ""),
            dialect: ApiDialect::Anthropic,
            base_url_input: make_input(
                window,
                cx,
                "https://api.anthropic.com",
                "https://api.anthropic.com",
            ),
            model_input: make_input(window, cx, "claude-sonnet-4-5", "claude-sonnet-4-5"),
            secret_ref_input: make_input(
                window,
                cx,
                "env:ANTHROPIC_API_KEY",
                "env:ANTHROPIC_API_KEY",
            ),
            host_input: make_input(window, cx, "devbox.internal", ""),
            user_input: make_input(window, cx, "ubuntu", ""),
            port_input: make_input(window, cx, "22", "22"),
            remote_binary_input: make_input(window, cx, "claude", "claude"),
            provider_input: make_input(window, cx, "GitHub Copilot", ""),
            org_input: make_input(window, cx, "my-org (optional)", ""),
            access_mode_input: make_input(window, cx, "oauth", "oauth"),
            transport: RpcTransport::Stdio,
            endpoint_input: make_input(window, cx, "bellona-mcp", "bellona-mcp"),
            test_status: None,
            onboarded_agents: Vec::new(),
            on_save_agent: None,
            on_remove_agent: None,
            on_continue: None,
        }
    }

    pub fn with_agents(mut self, agents: Vec<AgentConnection>) -> Self {
        self.onboarded_agents = agents;
        self
    }

    pub fn rescan_clis(&mut self, cx: &mut Context<Self>) {
        self.detected_clis = detect_local_clis();
        cx.notify();
    }

    pub fn select_detected_cli(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cli) = self.detected_clis.get(idx).cloned() else {
            return;
        };
        self.active_type = AgentConnectionType::default_variants()[0].clone();
        self.name_input
            .update(cx, |s, cx| s.set_value(cli.name, window, cx));
        self.binary_input
            .update(cx, |s, cx| s.set_value(cli.binary, window, cx));
        self.args_input
            .update(cx, |s, cx| s.set_value(cli.default_args, window, cx));
        self.test_status = None;
        cx.notify();
    }

    pub fn set_connection_type(
        &mut self,
        conn_type: AgentConnectionType,
        cx: &mut Context<Self>,
    ) {
        self.active_type = conn_type;
        self.test_status = None;
        cx.notify();
    }

    pub fn build_agent(&self, cx: &App) -> AgentConnection {
        let name = self.name_input.read(cx).value().trim().to_string();
        let name = if name.is_empty() {
            "Unnamed Agent".to_string()
        } else {
            name
        };

        let agent_type = match &self.active_type {
            AgentConnectionType::LocalCli { .. } => {
                let binary = self.binary_input.read(cx).value().trim().to_string();
                let args = self
                    .args_input
                    .read(cx)
                    .value()
                    .split_whitespace()
                    .map(str::to_string)
                    .collect();
                let mut env = HashMap::new();
                for pair in self.env_input.read(cx).value().split(',') {
                    let pair = pair.trim();
                    if let Some((k, v)) = pair.split_once('=') {
                        if !k.trim().is_empty() {
                            env.insert(k.trim().to_string(), v.trim().to_string());
                        }
                    }
                }
                AgentConnectionType::LocalCli { binary, args, env }
            }
            AgentConnectionType::HttpApi { .. } => AgentConnectionType::HttpApi {
                dialect: self.dialect,
                base_url: self.base_url_input.read(cx).value().trim().to_string(),
                model: self.model_input.read(cx).value().trim().to_string(),
                secret_key_ref: self.secret_ref_input.read(cx).value().trim().to_string(),
            },
            AgentConnectionType::SshRemote { .. } => AgentConnectionType::SshRemote {
                host: self.host_input.read(cx).value().trim().to_string(),
                user: self.user_input.read(cx).value().trim().to_string(),
                port: self
                    .port_input
                    .read(cx)
                    .value()
                    .trim()
                    .parse::<u16>()
                    .unwrap_or(22),
                remote_binary: self.remote_binary_input.read(cx).value().trim().to_string(),
            },
            AgentConnectionType::CloudAgent { .. } => {
                let org_val = self.org_input.read(cx).value().trim().to_string();
                AgentConnectionType::CloudAgent {
                    provider: self.provider_input.read(cx).value().trim().to_string(),
                    org: (!org_val.is_empty()).then_some(org_val),
                    access_mode: self.access_mode_input.read(cx).value().trim().to_string(),
                }
            }
            AgentConnectionType::Protocol { .. } => AgentConnectionType::Protocol {
                transport: self.transport,
                endpoint: self.endpoint_input.read(cx).value().trim().to_string(),
            },
        };

        AgentConnection {
            id: Uuid::new_v4(),
            name,
            agent_type,
        }
    }

    pub fn test_connection(&mut self, cx: &mut Context<Self>) {
        let agent = self.build_agent(cx);
        self.test_status = Some(match agent.check_connection() {
            Ok((title, detail)) => TestBannerState {
                ok: true,
                title,
                detail,
            },
            Err((title, detail)) => TestBannerState {
                ok: false,
                title,
                detail,
            },
        });
        cx.notify();
    }

    pub fn is_duplicate_agent(&self, candidate: &AgentConnection) -> Option<&'static str> {
        for existing in &self.onboarded_agents {
            if existing.name.eq_ignore_ascii_case(&candidate.name) {
                return Some("An agent with this name is already onboarded.");
            }
            if existing.agent_type == candidate.agent_type {
                return Some("An agent with this connection is already onboarded.");
            }
        }
        None
    }

    pub fn save_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let agent = self.build_agent(cx);
        if let Some(reason) = self.is_duplicate_agent(&agent) {
            self.test_status = Some(TestBannerState {
                ok: false,
                title: format!("Duplicate agent \"{}\"", agent.name),
                detail: reason.into(),
            });
            cx.notify();
            return;
        }
        self.onboarded_agents.push(agent.clone());
        self.test_status = Some(TestBannerState {
            ok: true,
            title: format!("Saved \"{}\"", agent.name),
            detail: "Agent added. You can add another or continue to Project Onboarding.".into(),
        });
        if let Some(cb) = self.on_save_agent.clone() {
            cb(&agent, window, cx);
        }
        cx.notify();
    }

    pub fn remove_agent(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        self.onboarded_agents.retain(|a| a.id != id);
        if let Some(cb) = self.on_remove_agent.clone() {
            cb(id, window, cx);
        }
        cx.notify();
    }
}
