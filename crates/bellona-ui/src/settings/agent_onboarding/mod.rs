pub mod ui;

use std::collections::HashMap;
use std::rc::Rc;

use bellona_core::settings::{
    AgentCommand, AgentConnection, AgentConnectionType, ApiDialect, DetectedCli, RpcTransport,
    detect_local_clis,
};
use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::{App, AppContext, Context, Entity, Window};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct TestBannerState {
    pub ok: bool,
    pub title: String,
    pub detail: String,
}

pub type SaveAgentCallback = Rc<dyn Fn(&AgentConnection, &mut Window, &mut App)>;
pub type RemoveAgentCallback = Rc<dyn Fn(Uuid, &mut Window, &mut App)>;
pub type ContinueCallback = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct AgentOnboarding {
    pub active_type: AgentConnectionType,
    pub detected_clis: Vec<DetectedCli>,
    pub name_input: Entity<InputState>,

    // LocalCli fields
    pub binary_input: Entity<InputState>,
    pub args_input: Entity<InputState>,
    pub env_input: Entity<InputState>,
    pub command_template_input: Entity<InputState>,

    // HttpApi fields
    pub dialect: ApiDialect,
    pub base_url_input: Entity<InputState>,
    pub model_input: Entity<InputState>,
    pub secret_ref_input: Entity<InputState>,
    pub custom_headers_input: Entity<InputState>,
    pub model_aliases_input: Entity<InputState>,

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

    // Chat commands (any connection type)
    /// `name: prompt` lines.
    pub commands_input: Entity<TextareaState>,
    /// Comma-separated skill folders.
    pub skill_dirs_input: Entity<InputState>,

    pub test_status: Option<TestBannerState>,
    pub onboarded_agents: Vec<AgentConnection>,
    /// The onboarded agent the form is editing (saving replaces it).
    pub editing: Option<Uuid>,

    pub on_save_agent: Option<SaveAgentCallback>,
    pub on_remove_agent: Option<RemoveAgentCallback>,
    pub on_continue: Option<ContinueCallback>,
}

pub(super) fn preset_binary(cli: &DetectedCli) -> &str {
    if cli.id == "rovo" {
        return cli
            .path
            .as_deref()
            .and_then(|p| p.to_str())
            .unwrap_or(cli.binary);
    }
    cli.binary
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
            command_template_input: make_input(
                window,
                cx,
                "{binary} {args} {prompt} (optional)",
                "",
            ),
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
            custom_headers_input: make_input(window, cx, "x-api-key=..., x-org=...", ""),
            model_aliases_input: make_input(window, cx, "fast=haiku, smart=opus", ""),
            host_input: make_input(window, cx, "devbox.internal", ""),
            user_input: make_input(window, cx, "ubuntu", ""),
            port_input: make_input(window, cx, "22", "22"),
            remote_binary_input: make_input(window, cx, "claude", "claude"),
            provider_input: make_input(window, cx, "GitHub Copilot", ""),
            org_input: make_input(window, cx, "my-org (optional)", ""),
            access_mode_input: make_input(window, cx, "oauth", "oauth"),
            transport: RpcTransport::Stdio,
            endpoint_input: make_input(window, cx, "bellona-mcp", "bellona-mcp"),
            commands_input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 6)
                    .placeholder("One per line: name: prompt ($ARGUMENTS = what follows)")
            }),
            skill_dirs_input: make_input(
                window,
                cx,
                ".agents/skills, ~/.agents/skills (comma-separated)",
                "",
            ),
            test_status: None,
            onboarded_agents: Vec::new(),
            editing: None,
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
        let binary = preset_binary(&cli).to_owned();
        if cli.id == "rovo" {
            // A new preset must not inherit another connection's ID or custom options.
            self.editing = None;
            for input in [
                &self.env_input,
                &self.command_template_input,
                &self.skill_dirs_input,
            ] {
                input.update(cx, |s, cx| s.set_value("", window, cx));
            }
            self.commands_input
                .update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.active_type = AgentConnectionType::default_variants()[0].clone();
        self.name_input
            .update(cx, |s, cx| s.set_value(cli.name, window, cx));
        self.binary_input
            .update(cx, |s, cx| s.set_value(binary, window, cx));
        self.args_input
            .update(cx, |s, cx| s.set_value(cli.default_args, window, cx));
        self.test_status = None;
        cx.notify();
    }

    pub fn set_connection_type(&mut self, conn_type: AgentConnectionType, cx: &mut Context<Self>) {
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
                    if let Some((k, v)) = pair.split_once('=')
                        && !k.trim().is_empty()
                    {
                        env.insert(k.trim().to_string(), v.trim().to_string());
                    }
                }
                let command_template = {
                    let t = self
                        .command_template_input
                        .read(cx)
                        .value()
                        .trim()
                        .to_string();
                    (!t.is_empty()).then_some(t)
                };
                AgentConnectionType::LocalCli {
                    binary,
                    args,
                    env,
                    command_template,
                }
            }
            AgentConnectionType::HttpApi { .. } => {
                let parse_kv = |raw: &str| {
                    let mut map = HashMap::new();
                    for pair in raw.split(',') {
                        if let Some((k, v)) = pair.trim().split_once('=')
                            && !k.trim().is_empty()
                        {
                            map.insert(k.trim().to_string(), v.trim().to_string());
                        }
                    }
                    map
                };
                AgentConnectionType::HttpApi {
                    dialect: self.dialect,
                    base_url: self.base_url_input.read(cx).value().trim().to_string(),
                    model: self.model_input.read(cx).value().trim().to_string(),
                    secret_key_ref: self.secret_ref_input.read(cx).value().trim().to_string(),
                    custom_headers: parse_kv(&self.custom_headers_input.read(cx).value()),
                    model_aliases: parse_kv(&self.model_aliases_input.read(cx).value()),
                }
            }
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

        let skill_dirs = self
            .skill_dirs_input
            .read(cx)
            .value()
            .split(',')
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty())
            .collect();
        AgentConnection {
            // An edited agent keeps its id: saving replaces it.
            id: self.editing.unwrap_or_else(Uuid::new_v4),
            name,
            agent_type,
            commands: AgentCommand::parse_lines(&self.commands_input.read(cx).value()),
            skill_dirs,
        }
    }

    pub fn test_connection(&mut self, cx: &mut Context<Self>) {
        let agent = self.build_agent(cx);
        self.test_status = Some(TestBannerState {
            ok: true,
            title: "Probing connection…".into(),
            detail: format!("Testing {}", agent.name),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build();
                    match rt {
                        Ok(rt) => rt.block_on(agent.probe_connection_live()),
                        Err(e) => Err(("Probe runtime error".into(), e.to_string())),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.test_status = Some(match res {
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
            });
        })
        .detach();
    }

    pub fn is_duplicate_agent(&self, candidate: &AgentConnection) -> Option<&'static str> {
        for existing in &self.onboarded_agents {
            if existing.id == candidate.id {
                continue;
            }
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
        let edited = self.editing.take().is_some();
        match self.onboarded_agents.iter_mut().find(|a| a.id == agent.id) {
            Some(existing) => *existing = agent.clone(),
            None => self.onboarded_agents.push(agent.clone()),
        }
        self.test_status = Some(if edited {
            TestBannerState {
                ok: true,
                title: format!("Updated \"{}\"", agent.name),
                detail: "Your changes are saved.".into(),
            }
        } else {
            TestBannerState {
                ok: true,
                title: format!("Saved \"{}\"", agent.name),
                detail: "Agent added. You can add another or continue to Project Onboarding."
                    .into(),
            }
        });
        if let Some(cb) = self.on_save_agent.clone() {
            cb(&agent, window, cx);
        }
        cx.notify();
    }

    /// Fills the form with an onboarded agent; saving then updates it.
    pub fn edit_agent(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(agent) = self.onboarded_agents.iter().find(|a| a.id == id).cloned() else {
            return;
        };
        let set = |input: &Entity<InputState>,
                   value: String,
                   window: &mut Window,
                   cx: &mut Context<Self>| {
            input.update(cx, |s, cx| s.set_value(value, window, cx));
        };
        set(&self.name_input, agent.name.clone(), window, cx);
        match &agent.agent_type {
            AgentConnectionType::LocalCli {
                binary,
                args,
                env,
                command_template,
            } => {
                set(&self.binary_input, binary.clone(), window, cx);
                set(&self.args_input, args.join(" "), window, cx);
                let mut pairs: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
                pairs.sort();
                set(&self.env_input, pairs.join(", "), window, cx);
                set(
                    &self.command_template_input,
                    command_template.clone().unwrap_or_default(),
                    window,
                    cx,
                );
            }
            AgentConnectionType::HttpApi {
                dialect,
                base_url,
                model,
                secret_key_ref,
                custom_headers,
                model_aliases,
            } => {
                self.dialect = *dialect;
                set(&self.base_url_input, base_url.clone(), window, cx);
                set(&self.model_input, model.clone(), window, cx);
                set(&self.secret_ref_input, secret_key_ref.clone(), window, cx);
                let mut hdrs: Vec<String> = custom_headers
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect();
                hdrs.sort();
                set(&self.custom_headers_input, hdrs.join(", "), window, cx);
                let mut aliases: Vec<String> = model_aliases
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect();
                aliases.sort();
                set(&self.model_aliases_input, aliases.join(", "), window, cx);
            }
            AgentConnectionType::SshRemote {
                host,
                user,
                port,
                remote_binary,
            } => {
                set(&self.host_input, host.clone(), window, cx);
                set(&self.user_input, user.clone(), window, cx);
                set(&self.port_input, port.to_string(), window, cx);
                set(&self.remote_binary_input, remote_binary.clone(), window, cx);
            }
            AgentConnectionType::CloudAgent {
                provider,
                org,
                access_mode,
            } => {
                set(&self.provider_input, provider.clone(), window, cx);
                set(&self.org_input, org.clone().unwrap_or_default(), window, cx);
                set(&self.access_mode_input, access_mode.clone(), window, cx);
            }
            AgentConnectionType::Protocol {
                transport,
                endpoint,
            } => {
                self.transport = *transport;
                set(&self.endpoint_input, endpoint.clone(), window, cx);
            }
        }
        let commands = AgentCommand::to_lines(&agent.commands);
        self.commands_input
            .update(cx, |s, cx| s.set_value(commands, window, cx));
        set(
            &self.skill_dirs_input,
            agent.skill_dirs.join(", "),
            window,
            cx,
        );
        self.active_type = agent.agent_type;
        self.editing = Some(id);
        self.test_status = None;
        cx.notify();
    }

    /// Stops editing: the next save adds a new agent.
    pub fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.test_status = None;
        cx.notify();
    }

    pub fn remove_agent(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing == Some(id) {
            self.editing = None;
        }
        self.onboarded_agents.retain(|a| a.id != id);
        if let Some(cb) = self.on_remove_agent.clone() {
            cb(id, window, cx);
        }
        cx.notify();
    }
}
