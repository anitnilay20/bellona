mod ui;

use std::collections::HashMap;
use std::path::PathBuf;

use bellona_core::skills::{DiscoveredSkillItem, discover_all_skills};
use bellona_core::{
    McpServerEntry, ProjectConfig, RoleApprovalPolicy, RoleCapabilityBindings, RoleNames,
    RoleSvgPaths, config_dir::config_root, discover_mcp_servers, discover_workspace_domains,
    save_mcp_server_to_file,
};
use gpui_kit::component::input::InputState;
use gpui_kit::*;

use crate::settings::SettingsStore;
use crate::settings::automations::active_project_root;

pub struct McpRegistrySettingsPage {
    pub(crate) servers: Vec<McpServerEntry>,
    pub(crate) skills: Vec<DiscoveredSkillItem>,
    pub(crate) bindings: RoleCapabilityBindings,
    pub(crate) name_input: Entity<InputState>,
    pub(crate) cmd_input: Entity<InputState>,
    pub(crate) args_input: Entity<InputState>,
    pub(crate) global_target: bool,
    pub(crate) status_banner: Option<(bool, String)>,
}

impl McpRegistrySettingsPage {
    pub fn new(window: &mut Window, cx: &mut App) -> Entity<Self> {
        let mk = |window: &mut Window, cx: &mut App, ph: &str| {
            let ph = ph.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(ph))
        };
        let name_input = mk(window, cx, "Server name (e.g. postgres)");
        let cmd_input = mk(window, cx, "Command (e.g. npx)");
        let args_input = mk(
            window,
            cx,
            "Arguments (space-separated, e.g. -y @modelcontextprotocol/server-postgres)",
        );

        cx.new(|cx| {
            let mut page = Self {
                servers: Vec::new(),
                skills: Vec::new(),
                bindings: RoleCapabilityBindings::default(),
                name_input,
                cmd_input,
                args_input,
                global_target: false,
                status_banner: None,
            };
            page.refresh(cx);
            page
        })
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let s = &cx.global::<SettingsStore>().settings;
        let root = active_project_root(cx);
        self.servers = discover_mcp_servers(root.as_deref(), &s.disabled_mcp_servers);
        self.skills = discover_all_skills(s);
        if let Some(ref r) = root
            && let Ok(cfg) = ProjectConfig::load(r)
        {
            self.bindings = cfg.role_capabilities;
        }
        cx.notify();
    }

    pub(crate) fn add_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name_input.read(cx).value().trim().to_string();
        let cmd = self.cmd_input.read(cx).value().trim().to_string();
        let args: Vec<String> = self
            .args_input
            .read(cx)
            .value()
            .split_whitespace()
            .map(String::from)
            .collect();
        if name.is_empty() || cmd.is_empty() {
            self.status_banner = Some((false, "Server name and command are required.".into()));
            cx.notify();
            return;
        }

        let target: PathBuf = if self.global_target {
            config_root()
                .unwrap_or_else(|| PathBuf::from(".bellona"))
                .join("mcp.json")
        } else if let Some(root) = active_project_root(cx) {
            root.join(".bellona").join("mcp.json")
        } else {
            self.status_banner = Some((false, "No active project folder found.".into()));
            cx.notify();
            return;
        };

        match save_mcp_server_to_file(&target, &name, &cmd, &args, &HashMap::new()) {
            Ok(()) => {
                self.name_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.cmd_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.args_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.status_banner = Some((
                    true,
                    format!("Registered MCP server `{name}` in {}", target.display()),
                ));
                self.refresh(cx);
            }
            Err(e) => {
                self.status_banner = Some((false, format!("Failed to save MCP server: {e}")));
                cx.notify();
            }
        }
    }

    pub(crate) fn toggle_role_item(
        &mut self,
        role: &str,
        is_mcp: bool,
        item_name: &str,
        cx: &mut Context<Self>,
    ) {
        let vec_ref = match (role, is_mcp) {
            ("orchestrator", false) => &mut self.bindings.orchestrator_skills,
            ("orchestrator", true) => &mut self.bindings.orchestrator_mcp,
            ("coordinator", false) => &mut self.bindings.coordinator_skills,
            ("coordinator", true) => &mut self.bindings.coordinator_mcp,
            (_, false) => &mut self.bindings.worker_skills,
            (_, true) => &mut self.bindings.worker_mcp,
        };
        if let Some(pos) = vec_ref.iter().position(|x| x == item_name) {
            vec_ref.remove(pos);
        } else {
            vec_ref.push(item_name.to_string());
        }

        // A config that's there but broken is left alone: never saved over.
        if let Some(root) = active_project_root(cx)
            && let Ok(existing) = ProjectConfig::load_if_present(&root)
        {
            // A new config keeps the domains the project was onboarded with.
            let saved = cx
                .global::<SettingsStore>()
                .settings
                .active_project
                .and_then(|id| bellona_core::settings::load_project_domains(id).ok())
                .filter(|d| !d.is_empty());
            let mut cfg = existing.unwrap_or_else(|| ProjectConfig {
                project_path: root.clone(),
                initial_provider: "anthropic".into(),
                connected_providers: vec!["anthropic".into()],
                domains: saved.unwrap_or_else(|| discover_workspace_domains(&root)),
                routing_rules: Vec::new(),
                compression_enabled: true,
                seatbelt_enabled: true,
                cow_worktrees_enabled: true,
                roles: RoleNames::default(),
                custom_svg_paths: RoleSvgPaths::default(),
                approval_policy: RoleApprovalPolicy::default(),
                role_capabilities: self.bindings.clone(),
                rules: Vec::new(),
                coordinators: Vec::new(),
            });
            cfg.role_capabilities = self.bindings.clone();
            let _ = cfg.save(&root);
        }
        cx.notify();
    }
}
