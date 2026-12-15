pub mod agent_onboarding;
pub mod project_onboarding;
pub mod store;
pub mod terminal_settings;
pub mod ui;

pub use store::SettingsStore;

use std::rc::Rc;

use bellona_core::settings::save_project_domains;
use gpui_kit::{AppContext, BorrowAppContext, Context, Entity, Window};

use crate::router::{Route, Router, SettingRoutes};
use crate::settings::agent_onboarding::AgentOnboarding;
use crate::settings::project_onboarding::{OnboardingCompletedEvent, OnboardingView};
use crate::settings::terminal_settings::TerminalSettingsPage;

pub struct Settings {
    pub active: SettingRoutes,
    pub agent_onboarding: Entity<AgentOnboarding>,
    pub project_onboarding: Entity<OnboardingView>,
    pub browser_settings: Entity<browser_ui::SettingsPage>,
    pub terminal_settings: Entity<TerminalSettingsPage>,
}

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

        let browser_settings = browser_ui::SettingsPage::new(window, cx);
        let terminal_settings = TerminalSettingsPage::new(window, cx);

        Self {
            active,
            agent_onboarding,
            project_onboarding,
            browser_settings,
            terminal_settings,
        }
    }

    pub fn set_active(&mut self, active: SettingRoutes, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            cx.notify();
        }
    }
}
