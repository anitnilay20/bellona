//! The pages inside each integration's settings, listed under it in Bellona's settings
//! sidebar. The settings views show one page at a time, without a sidebar of their own.

use gpui_kit::component::setting::{SelectIndex, Settings as SettingsView, SettingsState};
use gpui_kit::*;

use super::Settings;
use crate::router::SettingRoutes;

/// The pages of [`super::terminal_settings`] and [`super::chat_settings`], in order.
const TERMINAL_PAGES: [&str; 3] = ["Appearance", "Shell & Input", "Agent Control"];
const CHAT_PAGES: [&str; 2] = ["New Chats", "Notifications"];

/// `view` without its sidebar: no width, nothing drawn, no search.
pub(crate) fn without_sidebar(view: SettingsView) -> AnyElement {
    let hidden = StyleRefinement {
        display: Some(Display::None),
        ..Default::default()
    };
    let view = view
        .searchable(false)
        .sidebar_width(px(0.))
        .sidebar_size_range(px(0.)..px(0.))
        .sidebar_style(&hidden);
    // The sidebar's resize handle still draws a hairline at the page's left edge.
    div()
        .size_full()
        .overflow_hidden()
        .child(div().size_full().ml(px(-2.)).child(view))
        .into_any_element()
}

fn select(state: &Entity<SettingsState>, page_ix: usize, cx: &mut App) {
    state.update(cx, |state, cx| {
        state.set_selected_index(
            SelectIndex {
                page_ix,
                group_ix: None,
            },
            cx,
        )
    });
}

impl Settings {
    /// The page titles of an integration's settings, empty for a route without any.
    pub fn sub_pages(route: SettingRoutes) -> Vec<&'static str> {
        match route {
            SettingRoutes::Browser => browser_ui::SETTINGS_PAGES.into(),
            SettingRoutes::Terminal => TERMINAL_PAGES.into(),
            SettingRoutes::Chat => CHAT_PAGES.into(),
            SettingRoutes::Rules => orchestrator_ui::RULE_SECTIONS.into(),
            SettingRoutes::Ide => ide_ui::SettingsSection::ALL
                .iter()
                .map(|s| s.title())
                .collect(),
            SettingRoutes::AgentOnboarding
            | SettingRoutes::ProjectOnboarding
            | SettingRoutes::Environments
            | SettingRoutes::Skills
            | SettingRoutes::McpRegistry
            | SettingRoutes::Automations
            | SettingRoutes::Migration
            | SettingRoutes::Appearance => Vec::new(),
        }
    }

    /// The index in [`Self::sub_pages`] of the page on display.
    pub fn selected_sub_page(&self, route: SettingRoutes, cx: &App) -> usize {
        let state_page = |state: &Entity<SettingsState>| state.read(cx).selected_index().page_ix;
        match route {
            SettingRoutes::Browser => self.browser_settings.read(cx).selected_page(cx),
            SettingRoutes::Terminal => state_page(self.terminal_settings.read(cx).state()),
            SettingRoutes::Chat => state_page(self.chat_settings.read(cx).state()),
            SettingRoutes::Rules => self.rules.read(cx).section(),
            SettingRoutes::Ide => {
                let section = self.ide_settings.read(cx).section();
                ide_ui::SettingsSection::ALL
                    .iter()
                    .position(|s| Some(*s) == section)
                    .unwrap_or_default()
            }
            SettingRoutes::AgentOnboarding
            | SettingRoutes::ProjectOnboarding
            | SettingRoutes::Environments
            | SettingRoutes::Skills
            | SettingRoutes::McpRegistry
            | SettingRoutes::Automations
            | SettingRoutes::Migration
            | SettingRoutes::Appearance => 0,
        }
    }

    /// Show page `page_ix` of [`Self::sub_pages`].
    pub fn select_sub_page(&self, route: SettingRoutes, page_ix: usize, cx: &mut App) {
        match route {
            SettingRoutes::Browser => {
                self.browser_settings
                    .update(cx, |page, cx| page.select_page(page_ix, cx));
            }
            SettingRoutes::Terminal => {
                let state = self.terminal_settings.read(cx).state().clone();
                select(&state, page_ix, cx);
            }
            SettingRoutes::Chat => {
                let state = self.chat_settings.read(cx).state().clone();
                select(&state, page_ix, cx);
            }
            SettingRoutes::Rules => {
                self.rules
                    .update(cx, |view, cx| view.select_section(page_ix, cx));
            }
            SettingRoutes::Ide => {
                let section = ide_ui::SettingsSection::ALL.get(page_ix).copied();
                self.ide_settings
                    .update(cx, |view, cx| view.set_section(section, cx));
            }
            SettingRoutes::AgentOnboarding
            | SettingRoutes::ProjectOnboarding
            | SettingRoutes::Environments
            | SettingRoutes::Skills
            | SettingRoutes::McpRegistry
            | SettingRoutes::Automations
            | SettingRoutes::Migration
            | SettingRoutes::Appearance => {}
        }
    }
}
