pub mod about;
pub mod appearance_settings;
pub mod automations;
pub mod chat_settings;
pub mod environments;
mod hinted;
pub mod mcp_roles;
pub mod skills;
pub mod store;
mod sub_pages;
pub mod terminal_settings;
pub mod ui;

pub use store::SettingsStore;
pub(crate) use sub_pages::without_sidebar;

use gpui_kit::{AppContext, Context, Entity, EventEmitter, Window};
use onboarding_ui::host::SetupEvent;
use onboarding_ui::settings_agents::AgentsSettings;
use onboarding_ui::settings_projects::ProjectsSettings;

use crate::router::{Route, Router, SettingRoutes};
use crate::settings::appearance_settings::AppearanceSettingsPage;
use crate::settings::automations::AutomationsSettingsPage;
use crate::settings::chat_settings::ChatSettingsPage;
use crate::settings::environments::EnvironmentsSettingsPage;
use crate::settings::mcp_roles::McpRegistrySettingsPage;
use crate::settings::skills::SkillsSettingsPage;
use crate::settings::terminal_settings::TerminalSettingsPage;

pub struct Settings {
    pub active: SettingRoutes,
    /// Connected agents (from setup).
    pub agents: Entity<AgentsSettings>,
    /// Every onboarded project.
    pub projects: Entity<ProjectsSettings>,
    pub environments_settings: Entity<EnvironmentsSettingsPage>,
    pub skills_settings: Entity<SkillsSettingsPage>,
    pub mcp_registry_settings: Entity<McpRegistrySettingsPage>,
    pub automations_settings: Entity<AutomationsSettingsPage>,
    pub appearance_settings: Entity<AppearanceSettingsPage>,
    pub browser_settings: Entity<browser_ui::SettingsPage>,
    pub terminal_settings: Entity<TerminalSettingsPage>,
    pub chat_settings: Entity<ChatSettingsPage>,
    /// The IDE's own settings (language servers, its agent server). Its "Edit JSON" and
    /// install buttons are passed on as [`ide_ui::SettingsEvent`]s for the app's IDE.
    pub ide_settings: Entity<ide_ui::SettingsView>,
    /// The Command Center's rules for the active project; its sections are listed under
    /// "Project Rules" in the sidebar.
    pub rules: Entity<orchestrator_ui::RulesView>,
    pub about: Entity<about::AboutPage>,
}

impl EventEmitter<ide_ui::SettingsEvent> for Settings {}
/// The Agents and Projects pages' requests (open setup, a terminal…), for the app.
impl EventEmitter<SetupEvent> for Settings {}

impl Settings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let active = match cx.global::<Router>().active_route() {
            Route::Settings(tab) => tab,
            _ => SettingRoutes::Agents,
        };
        cx.observe_global::<Router>(|this, cx| {
            if let Route::Settings(tab) = cx.global::<Router>().active_route() {
                this.set_active(tab, cx);
            }
        })
        .detach();

        let agents = cx.new(|cx| AgentsSettings::new(window, cx));
        let projects = cx.new(|cx| ProjectsSettings::new(window, cx));
        for sub in [
            cx.subscribe(&agents, |_, _, e: &SetupEvent, cx| cx.emit(e.clone())),
            cx.subscribe(&projects, |_, _, e: &SetupEvent, cx| cx.emit(e.clone())),
        ] {
            sub.detach();
        }

        // The pages of each integration are listed in Bellona's settings sidebar.
        let environments_settings = EnvironmentsSettingsPage::new(window, cx);
        let skills_settings = SkillsSettingsPage::new(window, cx);
        let mcp_registry_settings = McpRegistrySettingsPage::new(window, cx);
        let automations_settings = AutomationsSettingsPage::new(window, cx);
        let appearance_settings = AppearanceSettingsPage::new(cx);
        let browser_settings = browser_ui::SettingsPage::new(window, cx);
        browser_settings.update(cx, |page, cx| page.set_embedded(true, cx));
        let terminal_settings = TerminalSettingsPage::new(window, cx);
        let chat_settings = ChatSettingsPage::new(window, cx);
        let ide_settings = cx.new(|cx| {
            let mut view = ide_ui::SettingsView::new(window, cx);
            view.set_section(Some(ide_ui::SettingsSection::LanguageServers), cx);
            view
        });
        cx.subscribe(&ide_settings, |_, _, event: &ide_ui::SettingsEvent, cx| {
            cx.emit(event.clone())
        })
        .detach();
        let rules = cx.new(|cx| {
            let mut view = orchestrator_ui::RulesView::new(window, cx);
            view.set_embedded(true, cx);
            view
        });
        cx.observe_global::<SettingsStore>(|this: &mut Self, cx| this.sync_rules_project(cx))
            .detach();

        Self {
            active,
            agents,
            projects,
            environments_settings,
            skills_settings,
            mcp_registry_settings,
            automations_settings,
            appearance_settings,
            browser_settings,
            terminal_settings,
            chat_settings,
            ide_settings,
            rules,
            about: cx.new(|cx| about::AboutPage::new(window, cx)),
        }
    }

    /// Shows the rules of the project picked in the top bar.
    fn sync_rules_project(&mut self, cx: &mut Context<Self>) {
        let project = crate::app::active_project_slug(cx);
        self.rules
            .update(cx, |view, cx| view.set_project(project, cx));
    }

    pub fn set_active(&mut self, active: SettingRoutes, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            match active {
                SettingRoutes::Rules => self.sync_rules_project(cx),
                SettingRoutes::Skills => {
                    self.skills_settings
                        .update(cx, |page, cx| page.refresh_skills(cx));
                }
                SettingRoutes::McpRegistry => {
                    self.mcp_registry_settings
                        .update(cx, |page, cx| page.refresh(cx));
                }
                SettingRoutes::Automations => {
                    self.automations_settings
                        .update(cx, |page, cx| page.reload(cx));
                }
                SettingRoutes::Agents => self.agents.update(cx, |page, cx| page.refresh(cx)),
                SettingRoutes::Projects => self.projects.update(cx, |page, cx| page.refresh(cx)),
                _ => {}
            }
            cx.notify();
        }
    }
}
