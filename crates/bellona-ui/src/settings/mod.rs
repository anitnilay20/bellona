pub mod agent_onboarding;
pub mod appearance_settings;
pub mod automations;
pub mod chat_settings;
pub mod environments;
pub mod mcp_roles;
pub mod migration;
pub mod project_onboarding;
pub mod skills;
pub mod store;
mod sub_pages;
pub mod terminal_settings;
pub mod ui;

pub use store::SettingsStore;
pub(crate) use sub_pages::without_sidebar;

use std::rc::Rc;

use bellona_core::settings::save_project_domains;
use gpui_kit::{AppContext, BorrowAppContext, Context, Entity, EventEmitter, Window};

use crate::router::{Route, Router, SettingRoutes};
use crate::settings::agent_onboarding::AgentOnboarding;
use crate::settings::appearance_settings::AppearanceSettingsPage;
use crate::settings::automations::AutomationsSettingsPage;
use crate::settings::chat_settings::ChatSettingsPage;
use crate::settings::environments::EnvironmentsSettingsPage;
use crate::settings::mcp_roles::McpRegistrySettingsPage;
use crate::settings::migration::MigrationSettingsPage;
use crate::settings::project_onboarding::{OnboardingCompletedEvent, OnboardingView};
use crate::settings::skills::SkillsSettingsPage;
use crate::settings::terminal_settings::TerminalSettingsPage;

pub struct Settings {
    pub active: SettingRoutes,
    pub agent_onboarding: Entity<AgentOnboarding>,
    pub project_onboarding: Entity<OnboardingView>,
    pub environments_settings: Entity<EnvironmentsSettingsPage>,
    pub skills_settings: Entity<SkillsSettingsPage>,
    pub mcp_registry_settings: Entity<McpRegistrySettingsPage>,
    pub automations_settings: Entity<AutomationsSettingsPage>,
    pub migration_settings: Entity<MigrationSettingsPage>,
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
}

impl EventEmitter<ide_ui::SettingsEvent> for Settings {}

impl Settings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let active = match cx.global::<Router>().active_route() {
            Route::Settings(tab) => tab,
            _ => SettingRoutes::AgentOnboarding,
        };
        let existing_agents: Vec<_> = cx
            .global::<SettingsStore>()
            .settings
            .agents
            .values()
            .cloned()
            .collect();

        cx.observe_global::<Router>(|this, cx| {
            if let Route::Settings(tab) = cx.global::<Router>().active_route() {
                this.set_active(tab, cx);
            }
        })
        .detach();

        let agent_onboarding = cx.new(|cx| {
            let mut view = AgentOnboarding::new(window, cx).with_agents(existing_agents);
            view.on_save_agent = Some(Rc::new(|agent, _window, cx| {
                let agent = agent.clone();
                cx.update_global::<SettingsStore, _>(|store, _| {
                    store.update(|s| {
                        s.agents.insert(agent.id, agent);
                    });
                });
            }));
            view.on_remove_agent = Some(Rc::new(|id, _window, cx| {
                cx.update_global::<SettingsStore, _>(|store, _| {
                    store.update(|s| {
                        s.agents.remove(&id);
                    });
                });
            }));
            view.on_continue = Some(Rc::new(|_window, cx| {
                cx.update_global::<Router, _>(|router, _| {
                    router.push(Route::Settings(SettingRoutes::ProjectOnboarding));
                });
            }));
            view
        });

        let repo_root = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let project_onboarding = cx.new(|cx| OnboardingView::new(repo_root, window, cx));
        cx.subscribe(
            &project_onboarding,
            |_, _, event: &OnboardingCompletedEvent, cx| {
                let project = event.project.clone();
                let proj_id = project.id;
                if let Err(err) = save_project_domains(proj_id, &event.domains) {
                    tracing::error!(
                        project_id = %proj_id,
                        error = %err,
                        "Failed to save project domains"
                    );
                }
                cx.update_global::<SettingsStore, _>(|store, _| {
                    store.update(|s| {
                        s.projects.push(project);
                        s.active_project = Some(proj_id);
                    });
                });
                cx.update_global::<Router, _>(|router, _| {
                    router.replace(Route::Orchestrator);
                });
            },
        )
        .detach();

        // The pages of each integration are listed in Bellona's settings sidebar.
        let environments_settings = EnvironmentsSettingsPage::new(window, cx);
        let skills_settings = SkillsSettingsPage::new(window, cx);
        let mcp_registry_settings = McpRegistrySettingsPage::new(window, cx);
        let automations_settings = AutomationsSettingsPage::new(window, cx);
        let migration_settings = MigrationSettingsPage::new(cx);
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
            agent_onboarding,
            project_onboarding,
            environments_settings,
            skills_settings,
            mcp_registry_settings,
            automations_settings,
            migration_settings,
            appearance_settings,
            browser_settings,
            terminal_settings,
            chat_settings,
            ide_settings,
            rules,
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
                SettingRoutes::Migration => {
                    self.migration_settings
                        .update(cx, |page, cx| page.rescan(cx));
                }
                _ => {}
            }
            cx.notify();
        }
    }
}
