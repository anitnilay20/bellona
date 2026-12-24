#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingRoutes {
    /// Connected agents.
    Agents,
    /// Every onboarded project.
    Projects,
    /// The Command Center's rules for the active project.
    Rules,
    Environments,
    Skills,
    McpRegistry,
    Automations,
    Appearance,
    Browser,
    Terminal,
    Chat,
    Ide,
    /// About Bellona: the icon, name and version.
    About,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Route {
    #[default]
    Chats,
    Orchestrator,
    Ide,
    /// The full-screen setup flow (agents, then a project, then a first task).
    Setup,
    Settings(SettingRoutes),
}

impl Route {
    pub fn title(self) -> &'static str {
        match self {
            Self::Chats => "Chat & Threads",
            Self::Orchestrator => "Command Center",
            Self::Ide => "Workspace IDE",
            Self::Setup => "Setup",
            Self::Settings(SettingRoutes::Agents) => "Agents",
            Self::Settings(SettingRoutes::Projects) => "Projects",
            Self::Settings(SettingRoutes::Rules) => "Project Rules",
            Self::Settings(SettingRoutes::Environments) => "Environments",
            Self::Settings(SettingRoutes::Skills) => "Skills",
            Self::Settings(SettingRoutes::McpRegistry) => "MCP & Role Bindings",
            Self::Settings(SettingRoutes::Automations) => "Automations",
            Self::Settings(SettingRoutes::Appearance) => "Appearance",
            Self::Settings(SettingRoutes::Browser) => "Browser Settings",
            Self::Settings(SettingRoutes::Terminal) => "Terminal Settings",
            Self::Settings(SettingRoutes::Chat) => "Chat Settings",
            Self::Settings(SettingRoutes::Ide) => "IDE Settings",
            Self::Settings(SettingRoutes::About) => "About Bellona",
        }
    }

    pub fn to_path(self) -> &'static str {
        match self {
            Self::Chats => "chats",
            Self::Orchestrator => "orchestrator",
            Self::Ide => "ide",
            Self::Setup => "setup",
            Self::Settings(SettingRoutes::Agents) => "settings/agents",
            Self::Settings(SettingRoutes::Projects) => "settings/projects",
            Self::Settings(SettingRoutes::Rules) => "settings/project-rules",
            Self::Settings(SettingRoutes::Environments) => "settings/environments",
            Self::Settings(SettingRoutes::Skills) => "settings/skills",
            Self::Settings(SettingRoutes::McpRegistry) => "settings/mcp-registry",
            Self::Settings(SettingRoutes::Automations) => "settings/automations",
            Self::Settings(SettingRoutes::Appearance) => "settings/appearance",
            Self::Settings(SettingRoutes::Browser) => "settings/browser",
            Self::Settings(SettingRoutes::Terminal) => "settings/terminal",
            Self::Settings(SettingRoutes::Chat) => "settings/chat",
            Self::Settings(SettingRoutes::Ide) => "settings/ide",
            Self::Settings(SettingRoutes::About) => "settings/about",
        }
    }

    pub fn from_path(path: &str) -> Self {
        match path {
            // "command-map" is the old name.
            "orchestrator" | "command-center" | "command-map" => Self::Orchestrator,
            "ide" => Self::Ide,
            "setup" => Self::Setup,
            // The old onboarding pages became the Agents and Projects lists.
            "settings/agents" | "settings/agent-onboarding" => {
                Self::Settings(SettingRoutes::Agents)
            }
            "settings/projects" | "settings/project-onboarding" => {
                Self::Settings(SettingRoutes::Projects)
            }
            "settings/project-rules" => Self::Settings(SettingRoutes::Rules),
            "settings/environments" => Self::Settings(SettingRoutes::Environments),
            "settings/skills" => Self::Settings(SettingRoutes::Skills),
            "settings/mcp-registry" => Self::Settings(SettingRoutes::McpRegistry),
            "settings/automations" => Self::Settings(SettingRoutes::Automations),
            "settings/appearance" => Self::Settings(SettingRoutes::Appearance),
            "settings/browser" => Self::Settings(SettingRoutes::Browser),
            "settings/terminal" => Self::Settings(SettingRoutes::Terminal),
            "settings/chat" => Self::Settings(SettingRoutes::Chat),
            "settings/ide" => Self::Settings(SettingRoutes::Ide),
            "settings/about" => Self::Settings(SettingRoutes::About),
            _ => Self::Chats,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Router {
    history_stack: Vec<Route>,
    forward_stack: Vec<Route>,
}

impl gpui_kit::Global for Router {}

impl Default for Router {
    fn default() -> Self {
        Self::new(Route::default())
    }
}

impl Router {
    pub fn new(initial: Route) -> Self {
        Self {
            history_stack: vec![initial],
            forward_stack: Vec::new(),
        }
    }

    pub fn active_route(&self) -> Route {
        self.history_stack.last().copied().unwrap_or_default()
    }

    pub fn can_back(&self) -> bool {
        self.history_stack.len() > 1
    }

    pub fn can_forward(&self) -> bool {
        !self.forward_stack.is_empty()
    }

    pub fn push(&mut self, route: Route) {
        if self.active_route() == route {
            return;
        }
        self.history_stack.push(route);
        self.forward_stack.clear();
    }

    pub fn replace(&mut self, route: Route) {
        if let Some(top) = self.history_stack.last_mut() {
            *top = route;
        } else {
            self.history_stack.push(route);
        }
        self.forward_stack.clear();
    }

    pub fn back(&mut self) -> Option<Route> {
        if self.history_stack.len() <= 1 {
            return None;
        }
        let popped = self.history_stack.pop()?;
        self.forward_stack.push(popped);
        Some(self.active_route())
    }

    pub fn forward(&mut self) -> Option<Route> {
        let next = self.forward_stack.pop()?;
        self.history_stack.push(next);
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_back_forward_and_replace() {
        let mut router = Router::new(Route::Chats);
        assert_eq!(router.active_route(), Route::Chats);
        assert!(!router.can_back());
        assert!(!router.can_forward());

        // Duplicate push is a no-op
        router.push(Route::Chats);
        assert!(!router.can_back());

        router.push(Route::Orchestrator);
        router.push(Route::Ide);
        assert_eq!(router.active_route(), Route::Ide);
        assert!(router.can_back());

        assert_eq!(router.back(), Some(Route::Orchestrator));
        assert!(router.can_forward());
        assert_eq!(router.forward(), Some(Route::Ide));
        assert!(!router.can_forward());

        // Pushing after back clears forward stack
        assert_eq!(router.back(), Some(Route::Orchestrator));
        router.push(Route::Settings(SettingRoutes::Agents));
        assert!(!router.can_forward());

        // Replace swaps top without adding history
        router.replace(Route::Chats);
        assert_eq!(router.active_route(), Route::Chats);
        assert_eq!(router.back(), Some(Route::Orchestrator));
    }

    #[test]
    fn path_roundtrip_and_fallback() {
        for route in [
            Route::Chats,
            Route::Orchestrator,
            Route::Ide,
            Route::Setup,
            Route::Settings(SettingRoutes::Agents),
            Route::Settings(SettingRoutes::Projects),
            Route::Settings(SettingRoutes::Browser),
            Route::Settings(SettingRoutes::Terminal),
            Route::Settings(SettingRoutes::Chat),
            Route::Settings(SettingRoutes::Ide),
        ] {
            assert_eq!(Route::from_path(route.to_path()), route);
        }
        assert_eq!(Route::from_path("unknown/route"), Route::Chats);
        assert_eq!(Route::from_path("command-map"), Route::Orchestrator);
        assert_eq!(
            Route::from_path("settings/agent-onboarding"),
            Route::Settings(SettingRoutes::Agents)
        );
        assert_eq!(Route::Orchestrator.title(), "Command Center");
    }
}
