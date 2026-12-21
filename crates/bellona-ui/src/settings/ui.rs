use gpui_kit::component::v_flex;
use gpui_kit::{Context, IntoElement, ParentElement, Render, Styled, Window, div};

use super::Settings;
use crate::router::SettingRoutes;

impl Render for Settings {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().size_full().min_h_0().child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(self.render_setting_pane()),
        )
    }
}

impl Settings {
    fn render_setting_pane(&self) -> impl IntoElement {
        match self.active {
            SettingRoutes::AgentOnboarding => self.agent_onboarding.clone().into_any_element(),
            SettingRoutes::ProjectOnboarding => self.project_onboarding.clone().into_any_element(),
            SettingRoutes::Rules => self.rules.clone().into_any_element(),
            SettingRoutes::Environments => self.environments_settings.clone().into_any_element(),
            SettingRoutes::Skills => self.skills_settings.clone().into_any_element(),
            SettingRoutes::McpRegistry => self.mcp_registry_settings.clone().into_any_element(),
            SettingRoutes::Automations => self.automations_settings.clone().into_any_element(),
            SettingRoutes::Migration => self.migration_settings.clone().into_any_element(),
            SettingRoutes::Appearance => self.appearance_settings.clone().into_any_element(),
            SettingRoutes::Browser => self.browser_settings.clone().into_any_element(),
            SettingRoutes::Terminal => self.terminal_settings.clone().into_any_element(),
            SettingRoutes::Chat => self.chat_settings.clone().into_any_element(),
            SettingRoutes::Ide => self.ide_settings.clone().into_any_element(),
        }
    }
}
